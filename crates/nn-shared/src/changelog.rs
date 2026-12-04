// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
// FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for
// more details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! The rows of the document change history.
//!
//! Notepad++'s "Document Change History" is a docked list of every change made
//! to the current document, newest at the bottom, where picking a row reverts
//! the document to the state it was in after that change. It is the undo stack
//! made visible: the same steps, in the same order, with the context that makes
//! one recognisable -- when it happened, where, and what it did.
//!
//! Both front-ends draw that list, so the rows and their text are here rather
//! than in either of them: a window row saying `12  09:41:07  Insert 3 chars`
//! and a terminal row saying something else about the same edit would be two
//! answers to one question. What stays with each front-end is the panel itself
//! -- shaping glyphs on one side, cells on the other.
//!
//! The same history also has a second face, and it is the one the manual
//! documents first: a narrow column between the fold margin and the text, one
//! bar per line, saying which lines differ from the file as it was loaded and in
//! what way. [`Margin`] is that column's answer, and it is derived from the undo
//! stack rather than remembered: every step says which line it started on, how
//! many lines it replaced and how many it wrote, so replaying the steps forward
//! says where each of them stands now.
//!
//! The five states are the manual's four colours and no colour, and they follow
//! from where the save point sits among the steps:
//!
//! - a line touched by a step made after the last save is **modified**;
//! - a line touched only by steps the file was saved with is **saved**;
//! - a line still holding an earlier change, because the reader undid a step
//!   made after the save, is **reverted to modified** -- its text is one the
//!   document had before the save, and not the text that was written;
//! - a line whose every change has been undone is **reverted to origin** when
//!   something has been saved since it was loaded;
//! - and a line no step touches carries no bar at all.

use crate::color::Rgb;
use nn_core::clock_stamp;
use nn_core::undo::Step;

/// How many rows the list shows at once.
///
/// Eight, the same as the results list, so the two docked lists are the same
/// height and swapping between them does not move the editor.
pub const VISIBLE_ROWS: usize = 8;

/// One line of the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// How many undo steps remain if the document is reverted to this row.
    ///
    /// A count rather than a step index because the list is rebuilt from the
    /// stack on every change, and an index would go stale the moment a new edit
    /// arrived. A count is stable: "revert to this row" means "undo until this
    /// many steps are left".
    pub keep: usize,
    /// The 1-based line the change happened on.
    pub line: usize,
    /// Wall-clock second the change was recorded at, or 0 when unknown.
    pub at: u64,
    /// What the change did, from [`Step::describe`].
    pub what: String,
}

/// The rows an undo stack makes, oldest first.
pub fn rows(history: &[Step]) -> Vec<Row> {
    history
        .iter()
        .enumerate()
        .map(|(index, step)| Row {
            keep: index + 1,
            line: step.line,
            at: step.at,
            what: step.describe(),
        })
        .collect()
}

/// What the list says above its rows: how many changes there are.
pub fn header(count: usize) -> String {
    match count {
        0 => "No changes".to_string(),
        1 => "1 change".to_string(),
        n => format!("{n} changes"),
    }
}

/// The display text of one row, truncated to `columns`.
///
/// `line`, then the clock, then what happened. The line comes first because it
/// is the column the eye scans when looking for "the change I made in that
/// function"; the clock is second because it is only useful once the row has
/// been found.
pub fn row_text(row: &Row, columns: usize) -> String {
    let clock = if row.at == 0 {
        "--:--:--".to_string()
    } else {
        clock_stamp(row.at as i64)
    };
    let text = format!("{:>6}  {}  {}", row.line, clock, row.what);
    truncate(&text, columns)
}

/// Cuts `text` to `columns` characters, marking the cut with an ellipsis.
pub fn truncate(text: &str, columns: usize) -> String {
    if text.chars().count() <= columns {
        return text.to_string();
    }
    let mut out: String = text.chars().take(columns.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The colour of a line that differs from the file as it was loaded and has not
/// been saved.
///
/// The four colours are Notepad++'s own defaults for the Change History margin,
/// read out of its style configuration rather than chosen here: a reader coming
/// from that editor finds the same orange, green and two pale shades in the same
/// places, and both front-ends of this one find them in one file.
pub const MODIFIED: Rgb = Rgb::new(0xFF, 0x80, 0x00);
/// The colour of a line the save just wrote.
pub const SAVED: Rgb = Rgb::new(0x00, 0xA0, 0x00);
/// The colour of a line holding a change the document had before that save.
pub const REVERTED_MODIFIED: Rgb = Rgb::new(0xA0, 0xC0, 0x00);
/// The colour of a line an undo took back to the text the file was loaded with.
pub const REVERTED_ORIGINAL: Rgb = Rgb::new(0x40, 0xA0, 0xBF);

/// What the change-history margin says about one line.
///
/// `Untouched` is a state rather than an absence so that a front-end can ask
/// about any line it draws and get an answer it can switch on. Only four of the
/// five have a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    /// No change to this line since the document was loaded.
    #[default]
    Untouched,
    /// Changed since the last load or save: the manual's orange.
    Modified,
    /// Changed since the load, and written by the last save: green.
    Saved,
    /// Still changed, but holding a text the document had before the save.
    RevertedToModified,
    /// Back to the text the file was loaded with, at least one change undone.
    RevertedToOriginal,
}

impl Status {
    /// The colour this line's bar is drawn in, or `None` for no bar.
    pub fn swatch(self) -> Option<Rgb> {
        match self {
            Status::Untouched => None,
            Status::Modified => Some(MODIFIED),
            Status::Saved => Some(SAVED),
            Status::RevertedToModified => Some(REVERTED_MODIFIED),
            Status::RevertedToOriginal => Some(REVERTED_ORIGINAL),
        }
    }

    /// Whether this line carries a bar at all.
    pub fn is_marked(self) -> bool {
        self != Status::Untouched
    }
}

/// How many steps the margin reads.
///
/// The derivation is quadratic in the depth of the stack, because each step's
/// line has to be walked forward over the steps that came after it, and it runs
/// on every frame that draws the document. Four hundred steps is a page of the
/// history panel eight times over; beyond that the margin reads the newest four
/// hundred and says so by leaving the older changes unmarked, which is what a
/// margin nobody can scroll has to do anyway.
pub const MAX_STEPS: usize = 400;

/// The bars the change-history margin draws, one per changed line.
///
/// Built afresh from the undo and redo stacks rather than remembered, so it can
/// never describe a document that has moved on: `undo`, `redo` and the save point
/// are the whole of its input, and a document whose text came back to what it was
/// carries no bars again without anything having to clear them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Margin {
    /// One entry per changed line, `(line, status)`, line 1-based and ascending.
    lines: Vec<(usize, Status)>,
}

impl Margin {
    /// The margin of the document `undo` and `redo` describe, saved at `saved`.
    ///
    /// `saved` is the length the undo stack had when the document was last
    /// written -- zero for a file that has not been saved since it was loaded.
    /// The steps below it are the ones the file holds; the ones above it are
    /// changes since. `redo` is the stack in `nn_core`'s own order, newest first,
    /// and is reversed here: the two together are the timeline.
    pub fn of(undo: &[Step], redo: &[Step], saved: usize) -> Margin {
        let mut timeline: Vec<&Step> = undo.iter().collect();
        timeline.extend(redo.iter().rev());

        // The newest steps are the ones worth reading: dropping the oldest keeps
        // every index it does not reach, and a save point that has been dropped
        // from the stack leaves everything above it reading as modified, which is
        // the truth about it.
        let base = timeline.len().saturating_sub(MAX_STEPS);
        let mut marks: Vec<(usize, [bool; 3])> = Vec::new();
        // `[live before the save, live after it, undone but below it]`
        for index in base..timeline.len() {
            let step = timeline[index];
            let at = Self::forward(&timeline, undo.len(), index);
            let span = newlines(&step.edit.inserted);
            let live = index < undo.len();
            let flags = [
                live && index < saved,
                live && index >= saved,
                !live && index < saved,
            ];
            for line in at..=at + span {
                match marks.binary_search_by_key(&line, |(l, _)| *l) {
                    Ok(found) => {
                        for (slot, flag) in marks[found].1.iter_mut().zip(flags) {
                            *slot |= flag;
                        }
                    }
                    Err(empty) => marks.insert(empty, (line, flags)),
                }
            }
        }

        let lines = marks
            .into_iter()
            .filter_map(|(line, [before, after, undone])| {
                let status = match (after, before, undone) {
                    // A change made since the save wins over everything under it:
                    // the line is not the line that was written.
                    (true, _, _) => Status::Modified,
                    // Changed, saved, and nothing undone below the save point.
                    (false, true, false) => Status::Saved,
                    // Changed and saved, but an earlier change on it has been
                    // undone: the text is one the document had before the save.
                    (false, true, true) => Status::RevertedToModified,
                    // Every change undone: the line is the file's own text, and
                    // that is only worth marking when something was saved.
                    (false, false, true) => Status::RevertedToOriginal,
                    (false, false, false) => Status::Untouched,
                };
                status.is_marked().then_some((line, status))
            })
            .collect();
        Margin { lines }
    }

    /// Where step `index`'s line stands among the visible steps.
    ///
    /// A step records the line it started on in the document as it was *then*,
    /// and lines below it moved every time a later step inserted or removed a
    /// line break. Walking the live steps that followed it, each of which records
    /// its own line in its own coordinates, brings it into today's line numbers.
    fn forward(timeline: &[&Step], live: usize, index: usize) -> usize {
        let mut line = timeline[index].line;
        for step in timeline.iter().take(live).skip(index + 1) {
            let start = step.line;
            if line <= start {
                continue;
            }
            let removed = newlines(&step.edit.removed);
            if line <= start + removed {
                // The line was inside what the later step replaced, so it is now
                // part of the line that step started on.
                line = start;
            } else {
                line = (line as isize + newlines(&step.edit.inserted) as isize
                    - removed as isize)
                    .max(start as isize) as usize;
            }
        }
        line.max(1)
    }

    /// What the margin says about `line`, 1-based.
    pub fn status(&self, line: usize) -> Status {
        match self.lines.binary_search_by_key(&line, |(l, _)| *l) {
            Ok(found) => self.lines[found].1,
            Err(_) => Status::Untouched,
        }
    }

    /// The changed lines, ascending.
    pub fn iter(&self) -> impl Iterator<Item = (usize, Status)> + '_ {
        self.lines.iter().copied()
    }

    /// How many lines carry a bar.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether no line carries a bar.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// How many line breaks `text` holds.
fn newlines(text: &str) -> usize {
    text.bytes().filter(|b| *b == b'\n').count()
}


#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::undo::Edit;

    fn step(line: usize, at: u64, inserted: &str, removed: &str) -> Step {
        Step {
            edit: Edit {
                range: 0..removed.len(),
                removed: removed.to_string(),
                inserted: inserted.to_string(),
                caret_before: 0,
                caret_after: 0,
            },
            at,
            line,
        }
    }

    #[test]
    fn a_row_keeps_the_count_of_steps_that_would_remain() {
        let history = vec![
            step(1, 1_700_000_000, "a", ""),
            step(4, 1_700_000_100, "", "bc"),
        ];
        let rows = rows(&history);
        assert_eq!(rows.len(), 2);
        // The first change leaves one step when reverted to; the second, two.
        assert_eq!(rows[0].keep, 1);
        assert_eq!(rows[1].keep, 2);
        assert_eq!(rows[1].line, 4);
        assert_eq!(rows[1].what, "Delete 2 chars");
        assert_eq!(rows[0].what, "Insert 1 char");
    }

    #[test]
    fn a_row_reads_line_then_clock_then_what() {
        let made = rows(&[step(12, 1_700_000_000, "abc", "")]);
        let text = row_text(&made[0], 40);
        assert!(text.starts_with("    12  "), "{text}");
        assert!(text.ends_with("  Insert 3 chars"), "{text}");
        // No clock is a row of dashes rather than a row of zeroes.
        let made = rows(&[step(7, 0, "x", "")]);
        let text = row_text(&made[0], 40);
        assert!(text.starts_with("     7  --:--:--  "), "{text}");
    }

    #[test]
    fn a_row_is_cut_to_the_columns_it_is_given() {
        let made = rows(&[step(3, 0, "abcdef", "")]);
        let text = row_text(&made[0], 20);
        assert_eq!(text.chars().count(), 20);
        assert!(text.ends_with('…'), "{text}");
        // A row that fits is left whole, with no ellipsis.
        assert!(!row_text(&made[0], 60).contains('…'));
    }

    #[test]
    fn the_header_counts_the_changes() {
        assert_eq!(header(0), "No changes");
        assert_eq!(header(1), "1 change");
        assert_eq!(header(3), "3 changes");
    }

    #[test]
    fn a_line_typed_on_is_modified_and_the_rest_say_nothing() {
        let undo = [step(4, 1_700_000_000, "abc", "")];
        let margin = Margin::of(&undo, &[], 0);
        assert_eq!(margin.status(4), Status::Modified);
        // The lines above and below it are the file's own.
        assert_eq!(margin.status(3), Status::Untouched);
        assert_eq!(margin.status(5), Status::Untouched);
        // And the four colours are the manual's, one of them per state.
        assert_eq!(Status::Modified.swatch(), Some(MODIFIED));
        assert_eq!(Status::Saved.swatch(), Some(SAVED));
        assert_eq!(Status::RevertedToModified.swatch(), Some(REVERTED_MODIFIED));
        assert_eq!(Status::RevertedToOriginal.swatch(), Some(REVERTED_ORIGINAL));
        assert_eq!(Status::Untouched.swatch(), None);
        assert!(!Status::Untouched.is_marked());
    }

    #[test]
    fn a_save_turns_the_lines_it_wrote_green() {
        let undo = [step(2, 1, "a", ""), step(7, 2, "b", "")];
        // Both steps were written, so both lines are the file's own now.
        let margin = Margin::of(&undo, &[], 2);
        assert_eq!(margin.status(2), Status::Saved);
        assert_eq!(margin.status(7), Status::Saved);
        // Nothing was typed since, so nothing is orange.
        assert!(margin.iter().all(|(_, status)| status == Status::Saved));
    }

    #[test]
    fn a_step_made_after_the_save_is_the_one_that_reads_modified() {
        let undo = [step(2, 1, "a", ""), step(7, 2, "b", "")];
        // Only the first was written when the file was saved.
        let margin = Margin::of(&undo, &[], 1);
        assert_eq!(margin.status(2), Status::Saved);
        assert_eq!(margin.status(7), Status::Modified);
        // And a new change to the saved line takes it back to orange: it no
        // longer holds the text that was written.
        let undo = [step(2, 1, "a", ""), step(2, 2, "b", ""), step(2, 3, "c", "")];
        let margin = Margin::of(&undo, &[], 2);
        assert_eq!(margin.status(2), Status::Modified);
    }

    #[test]
    fn an_undo_below_the_save_point_leaves_the_line_pale_green() {
        // Two changes on line 5, both written; the second one is then undone, so
        // the line holds the text the document had before the save.
        let undo = [step(5, 1, "ab", "")];
        let redo = [step(5, 2, "c", "")];
        let margin = Margin::of(&undo, &redo, 2);
        assert_eq!(margin.status(5), Status::RevertedToModified);
    }

    #[test]
    fn an_undo_all_the_way_back_leaves_the_line_pale_blue() {
        // The only change to line 3 was written, then undone.
        let redo = [step(3, 1, "a", "")];
        let margin = Margin::of(&[], &redo, 1);
        assert_eq!(margin.status(3), Status::RevertedToOriginal);
        // With nothing ever saved, the same undo leaves no bar: the line is the
        // file's own text and there is nothing to say about it.
        let margin = Margin::of(&[], &redo, 0);
        assert_eq!(margin.status(3), Status::Untouched);
        assert!(margin.is_empty());
        // An undone step made after the save is the same silence: the line went
        // back to the text that was written.
        let undo = [step(3, 1, "a", "")];
        let redo = [step(3, 2, "b", "")];
        let margin = Margin::of(&undo, &redo, 1);
        assert_eq!(margin.status(3), Status::Saved);
    }

    #[test]
    fn a_line_inserted_below_a_bar_moves_it_down() {
        // Line 5 is changed first, then a line break is typed on line 2: the
        // change is on line 6 now, which is the whole reason the margin is read
        // from the steps rather than from the lines they were recorded on.
        let undo = [step(5, 1, "x", ""), step(2, 2, "\n", "")];
        let margin = Margin::of(&undo, &[], 0);
        assert_eq!(margin.status(6), Status::Modified);
        assert_eq!(margin.status(5), Status::Untouched);
    }

    #[test]
    fn a_removed_line_break_pulls_the_bars_below_it_up() {
        // Line 6 is changed, then the break at the end of line 3 is deleted, so
        // the lines below it are one closer to the top.
        let undo = [step(6, 1, "x", ""), step(3, 2, "", "abc\n")];
        let margin = Margin::of(&undo, &[], 0);
        assert_eq!(margin.status(5), Status::Modified);
        assert_eq!(margin.status(6), Status::Untouched);
    }

    #[test]
    fn a_line_a_later_step_swallowed_keeps_its_bar_on_the_merge_point() {
        // Line 9 is changed, then lines 3 to 6 are replaced: line 9 no longer
        // exists, and its change is on the line the replacement ended on.
        let undo = [step(9, 1, "x", ""), step(3, 2, "", "a\nb\nc\n")];
        let margin = Margin::of(&undo, &[], 0);
        assert_eq!(margin.status(3), Status::Modified);
        assert_eq!(margin.status(9), Status::Untouched);
    }

    #[test]
    fn a_bar_is_only_read_for_the_newest_four_hundred_steps() {
        let undo: Vec<_> = (1..=500).map(|i| step(i, i as u64, "x", "")).collect();
        let margin = Margin::of(&undo, &[], 0);
        // The newest four hundred steps are read, so the first hundred lines say
        // nothing and the last one does.
        assert_eq!(margin.status(100), Status::Untouched);
        assert_eq!(margin.status(101), Status::Modified);
        assert_eq!(margin.status(500), Status::Modified);
        assert_eq!(margin.len(), MAX_STEPS);
    }
}
