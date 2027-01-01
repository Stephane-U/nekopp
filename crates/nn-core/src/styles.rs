//! The style index: the lines of a document that have styles, and nothing else.
//!
//! A style is one byte a character, and the lines of a file are mostly not
//! styled: a page is coloured where it is looked at, the rest of a 200 MB file is
//! as plain as the day it was read, and even a fully coloured file leaves whole
//! lines -- blank ones, a brace alone, a line the lexer has nothing to say about
//! -- without a style of their own.
//!
//! So the store is runs of consecutive lines: a run starts at a line and holds a
//! slot per line after it, and the lines between runs have no slot at all. What
//! that costs is the lines that have styles and a pointer a run -- a page of
//! thirty-six thousand coloured lines is 578 KB, and the six and a half million
//! lines beside it are nothing. A slot a line for the whole document, which is
//! what this replaced, was 109 MB for the same picture.
//!
//! The runs are kept sorted and disjoint. A write extends the run it lands in, or
//! the run just before it when it lands within a window of that run's end -- which
//! is what colouring a page in order does, one grow rather than a run a window --
//! and otherwise opens a window of [`WINDOW`] lines around itself. A splice cuts
//! the runs at both edges of the edit, drops the ones inside it, moves the ones
//! after it by the difference in lines, and joins any that have come to touch. A
//! run that holds no styles is dropped, because a run of `None`s is exactly the
//! memory this store exists to not spend.
//!
//! Nothing here invents an answer: [`StyleIndex::splice_range`] takes the same
//! `(at, remove, items)` a `Vec` splice would, and the tests below compare the two
//! over random edits.

use std::sync::Arc;

use crate::document::Style;

/// How many lines a run covers when a write opens one.
///
/// A write that lands in no run opens a window of this many lines around it, so
/// that a scattered write costs a few kilobytes rather than a run a line. A write
/// that lands just past the end of a run extends it instead, which is the shape
/// colouring a page takes: lines in order, one run.
const WINDOW: usize = 256;

/// One line's styles, or `None` for a line nothing has coloured.
pub type Slot = Option<Arc<[Style]>>;

/// Consecutive lines, all of them holding a slot.
#[derive(Debug, Clone)]
struct Run {
    /// The line the run's first slot belongs to.
    start: usize,
    /// One slot a line, from `start` on.
    slots: Vec<Slot>,
}

impl Run {
    /// One past the last line the run covers.
    fn end(&self) -> usize {
        self.start + self.slots.len()
    }
}

/// The style store: runs of consecutive lines, and nothing between them.
#[derive(Debug, Clone, Default)]
pub struct StyleIndex {
    /// Sorted by `start` and disjoint. Two runs that touch are left touching:
    /// joining them would copy one of them, and a read does not care.
    runs: Vec<Run>,
}

impl StyleIndex {
    /// An index holding nothing, for a document nothing has coloured.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many runs the index holds, for the tests and for a look at memory.
    pub fn runs(&self) -> usize {
        self.runs.len()
    }

    /// How many slots the index holds: the lines it spends memory on.
    pub fn slots(&self) -> usize {
        self.runs.iter().map(|run| run.slots.len()).sum()
    }

    /// The slot of `line`, if a run covers it.
    pub fn get(&self, line: usize) -> Option<&Slot> {
        let at = self.runs.partition_point(|run| run.start <= line);
        let run = self.runs.get(at.checked_sub(1)?)?;
        run.slots.get(line - run.start)
    }

    /// The slot of `line`, opening a run for it if it is in none.
    ///
    /// The caller decides what goes in the slot: a run can hold `None`s -- the
    /// lines of a page a lexer had nothing to say about -- and is trimmed and
    /// dropped when a splice finds it holding no styles.
    pub fn get_mut(&mut self, line: usize) -> &mut Slot {
        let at = self.runs.partition_point(|run| run.start <= line);
        if let Some(index) = at.checked_sub(1) {
            // What the run and its neighbour say, read before anything is borrowed
            // mutably: the answer decides whether this write grows the run, and a
            // write that lands inside it needs no answer at all.
            let run = &self.runs[index];
            let offset = line - run.start;
            if offset < run.slots.len() {
                return &mut self.runs[index].slots[offset];
            }
            // Just past the end of a run and short of the next one: the line
            // belongs to this run, which is how colouring a page in order grows
            // one run instead of opening a window a line.
            let next = self
                .runs
                .get(index + 1)
                .map_or(usize::MAX, |next| next.start);
            let grows = offset < run.slots.len() + WINDOW && line < next;
            if grows {
                let run = &mut self.runs[index];
                run.slots.resize(offset + 1, None);
                return run.slots.last_mut().expect("just resized");
            }
        }
        let start = line / WINDOW * WINDOW;
        // Short enough to stop before the next run: a window that reached into it
        // would put two slots on one line. `at` is the first run that starts after
        // `line`, and a window starts at or before it, so there is always room for
        // the line itself.
        let room = self
            .runs
            .get(at)
            .map_or(WINDOW, |next| next.start - start);
        let run = Run {
            start,
            slots: vec![None; room],
        };
        // Sorted by `start`: `partition_point` has just found where it belongs.
        self.runs.insert(at, run);
        &mut self.runs[at].slots[line - start]
    }

    /// Replaces `remove` lines at `at` with `items`, a slot a line.
    ///
    /// This is the line-count edit an Enter makes: the lines after the edit move
    /// by the difference in length, and only the runs at the edges of the edit
    /// have their content cut.
    pub fn splice_range(&mut self, at: usize, remove: usize, items: Vec<Slot>) {
        #[cfg(debug_assertions)]
        self.check("splice_range on entry");
        let end = at + remove;
        let inserted = items.len();
        // Cut the runs that straddle either edge, so what is left inside the
        // range is whole runs and can be dropped.
        self.split_at(at);
        self.split_at(end);
        self.runs
            .retain(|run| run.end() <= at || run.start >= end);
        // The lines after the edit move by the difference in lines: a run is a
        // start line and its slots, so moving one is one number.
        if inserted >= remove {
            let by = inserted - remove;
            for run in self.runs.iter_mut().filter(|run| run.start >= end) {
                run.start += by;
            }
        } else {
            let by = remove - inserted;
            for run in self.runs.iter_mut().filter(|run| run.start >= end) {
                run.start -= by;
            }
        }
        // The lines the edit put in carry their own slots, and the ones at either
        // end of them are the lines that were there before: one run, trimmed to
        // the styled lines it holds.
        if let Some(run) = trimmed(at, items) {
            let found = self.runs.partition_point(|other| other.start < run.start);
            self.runs.insert(found, run);
        }
        self.join_touching();
        self.drop_empty();
        #[cfg(debug_assertions)]
        self.check("splice_range");
    }

    /// Every run, in order: the line it starts at and its slots.
    pub fn runs_in_order(&self) -> impl Iterator<Item = (usize, &[Slot])> {
        self.runs.iter().map(|run| (run.start, &run.slots[..]))
    }

    /// Cuts a run that straddles `pos` in two, so a run boundary lies on `pos`.
    fn split_at(&mut self, pos: usize) {
        let at = self.runs.partition_point(|run| run.start <= pos);
        let Some(index) = at.checked_sub(1) else {
            return;
        };
        let run = &mut self.runs[index];
        let offset = pos - run.start;
        if offset == 0 || offset >= run.slots.len() {
            return;
        }
        let tail = run.slots.split_off(offset);
        self.runs.insert(index + 1, Run { start: pos, slots: tail });
    }

    /// Joins runs that have come to touch, which is what a removal between two of
    /// them does.
    fn join_touching(&mut self) {
        let mut kept: Vec<Run> = Vec::with_capacity(self.runs.len());
        for run in self.runs.drain(..) {
            match kept.last_mut() {
                Some(last) if last.end() >= run.start => {
                    // Touching rather than overlapping: a removal takes lines from
                    // between two runs and leaves the parts either side of it
                    // adjacent. The merge is written for both -- whatever the left
                    // run does not already cover is appended to it.
                    let covered = last.end();
                    if run.start < covered {
                        last.slots.extend_from_slice(&run.slots[covered - run.start..]);
                    } else {
                        last.slots.extend_from_slice(&run.slots);
                    }
                }
                _ => kept.push(run),
            }
        }
        self.runs = kept;
    }

    /// Drops every run that holds no styles, and trims the ones whose styled
    /// lines are all at one end.
    ///
    /// A run of `None`s is the memory this store exists to not spend: colouring
    /// and then clearing a page would otherwise leave its window behind.
    fn drop_empty(&mut self) {
        let mut kept: Vec<Run> = Vec::with_capacity(self.runs.len());
        for run in self.runs.drain(..) {
            let first = run.slots.iter().position(Option::is_some);
            let last = run.slots.iter().rposition(Option::is_some);
            let (Some(first), Some(last)) = (first, last) else {
                continue;
            };
            if first == 0 && last + 1 == run.slots.len() {
                kept.push(run);
                continue;
            }
            kept.push(Run {
                start: run.start + first,
                slots: run.slots[first..=last].to_vec(),
            });
        }
        self.runs = kept;
    }

    /// Fails a test if the runs are not sorted and disjoint.
    #[cfg(debug_assertions)]
    fn check(&self, from: &str) {
        let mut end = 0;
        for (index, run) in self.runs.iter().enumerate() {
            assert!(!run.slots.is_empty(), "{from}: run {index} is empty");
            if index > 0 {
                assert!(run.start >= end, "{from}: run {index} overlaps the one before");
            }
            end = run.end();
        }
    }
}

/// A run of `items` starting at `at`, trimmed to the lines that have styles.
///
/// The lines of an edit are mostly unstyled -- an inserted character has no
/// styles until the lexer sees it -- so a run holding them all would spend the
/// window this store exists to avoid.
fn trimmed(at: usize, items: Vec<Slot>) -> Option<Run> {
    let first = items.iter().position(Option::is_some)?;
    let last = items.iter().rposition(Option::is_some)?;
    Some(Run {
        start: at + first,
        slots: items[first..=last].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer key: a slot a line, the way the document used to keep it.
    type Model = Vec<Slot>;

    fn styles(seed: u8) -> Option<Arc<[Style]>> {
        Some(Arc::from(vec![seed; 3]))
    }

    fn owns(index: &StyleIndex, line: usize) -> Option<Arc<[Style]>> {
        index.get(line).cloned().flatten()
    }

    fn assert_agrees(index: &StyleIndex, model: &Model, step: usize) {
        for line in 0..model.len().max(1) + 2 {
            let wanted = model.get(line).cloned().flatten();
            assert_eq!(owns(index, line), wanted, "step {step}, line {line}");
        }
    }

    #[test]
    fn ten_thousand_random_edits_agree_with_a_plain_vector() {
        let mut index = StyleIndex::new();
        let mut model: Model = Vec::new();
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound.max(1) as u64) as usize
        };
        for step in 0..10_000 {
            match next(4) {
                // A write into a line that exists.
                0 if !model.is_empty() => {
                    let line = next(model.len());
                    let value = styles((step % 250) as u8 + 1);
                    *index.get_mut(line) = value.clone();
                    model[line] = value;
                }
                // A write into a line that does not exist yet.
                1 if model.len() < 5_000 => {
                    let line = model.len();
                    let value = styles((step % 250) as u8 + 1);
                    *index.get_mut(line) = value.clone();
                    model.push(value);
                }
                2 if !model.is_empty() => {
                    let line = next(model.len());
                    *index.get_mut(line) = None;
                    model[line] = None;
                }
                _ => {
                    let at = next(model.len() + 1);
                    let remove = next((model.len() - at).min(40) + 1).min(model.len() - at);
                    let insert = next((model.len() - at).min(40) + 1);
                    let fresh: Vec<Slot> = (0..insert)
                        .map(|i| {
                            let line = at + i;
                            (line % 3 == 0).then(|| Arc::from(vec![(step % 250) as u8 + 1; 3]))
                        })
                        .collect();
                    index.splice_range(at, remove, fresh.clone());
                    model.splice(at..at + remove, fresh);
                }
            }
            if step % 97 == 0 || model.len() < 64 {
                assert_agrees(&index, &model, step);
                index.check("the random test");
            }
        }
        assert_agrees(&index, &model, 10_000);
    }

    #[test]
    fn a_run_is_opened_where_a_write_lands_and_the_lines_beside_it_have_none() {
        let mut index = StyleIndex::new();
        *index.get_mut(1000) = styles(7);
        assert_eq!(index.runs(), 1);
        assert_eq!(owns(&index, 1000), styles(7));
        assert_eq!(owns(&index, 999), None);
        assert_eq!(owns(&index, 1001), None);
        assert_eq!(owns(&index, 1000 + 4 * WINDOW), None);
    }

    #[test]
    fn a_page_coloured_in_order_grows_one_run_and_spends_a_slot_a_line() {
        let mut index = StyleIndex::new();
        for line in 0..30_000 {
            *index.get_mut(line) = styles((line % 200) as u8 + 1);
        }
        // A page, not a window a line: the run it opens grows with the colouring.
        assert_eq!(index.runs(), 1);
        assert_eq!(index.slots(), 30_000);
        assert_eq!(owns(&index, 0), styles(1));
        assert_eq!(owns(&index, 29_999), styles((29_999 % 200) as u8 + 1));
    }

    #[test]
    fn a_removal_between_two_runs_brings_them_together() {
        let mut index = StyleIndex::new();
        for line in 10..20 {
            *index.get_mut(line) = styles(1);
        }
        for line in 1000..1010 {
            *index.get_mut(line) = styles(2);
        }
        // Two runs, a thousand lines apart.
        assert_eq!(index.runs(), 2);
        // Take the lines in between: the styled lines either side are now
        // adjacent, and a line count has to keep its styles on the same lines.
        index.splice_range(20, 980, Vec::new());
        assert_eq!(owns(&index, 19), styles(1));
        assert_eq!(owns(&index, 20), styles(2));
        assert_eq!(index.runs(), 1, "two runs that touch are one run");
    }

    #[test]
    fn a_run_that_holds_no_styles_is_dropped() {
        let mut index = StyleIndex::new();
        *index.get_mut(5) = styles(3);
        assert_eq!(index.runs(), 1);
        *index.get_mut(5) = None;
        // The window it opened holds one style and then none: the next edit
        // finishes it off, because a run of `None`s is the memory this store
        // exists to save.
        index.splice_range(0, 0, Vec::new());
        assert_eq!(index.runs(), 0);
        assert_eq!(owns(&index, 5), None);
    }

    #[test]
    fn an_edit_that_inserts_lines_moves_the_runs_after_it() {
        let mut index = StyleIndex::new();
        for line in 100..110 {
            *index.get_mut(line) = styles(1);
        }
        // Three lines in at the top: the styled ones are three lines further down
        // and hold what they held.
        index.splice_range(0, 0, vec![None, None, None]);
        assert_eq!(owns(&index, 99), None);
        assert_eq!(owns(&index, 102), None);
        assert_eq!(owns(&index, 103), styles(1));
        assert_eq!(owns(&index, 112), styles(1));
        assert_eq!(owns(&index, 113), None);
    }

    #[test]
    fn an_edit_between_two_runs_keeps_the_styled_line_it_puts_there() {
        let mut index = StyleIndex::new();
        for line in 0..3 {
            *index.get_mut(line) = styles(1);
        }
        for line in 1000..1003 {
            *index.get_mut(line) = styles(2);
        }
        assert_eq!(index.runs(), 2);
        // The lines between them, the middle one styled: one run now, and the
        // styled line in the middle is the one that was put there.
        let fresh: Vec<Slot> = (0..7)
            .map(|i| (i == 3).then(|| Arc::from(vec![9u8; 3])))
            .collect();
        index.splice_range(3, 997, fresh);
        assert_eq!(owns(&index, 6), Some(Arc::from(vec![9u8; 3])));
        assert_eq!(owns(&index, 2), styles(1));
        assert_eq!(owns(&index, 10), styles(2));
        // Three runs: the two that were there, and the one line the edit styled.
        // The `None`s the edit put in between are not slots, because a run of
        // `None`s is the memory this store exists to not spend.
        assert_eq!(index.runs(), 3);
        assert_eq!(index.slots(), 3 + 1 + 3);
    }

    #[test]
    fn a_removal_inside_one_run_keeps_the_rest_of_its_styles_on_their_lines() {
        let mut index = StyleIndex::new();
        for line in 0..100 {
            *index.get_mut(line) = styles((line % 7) as u8 + 1);
        }
        // Five lines out of the middle: what was on line 60 is on line 55, and
        // what was on line 50 has not moved.
        index.splice_range(50, 5, Vec::new());
        assert_eq!(owns(&index, 49), styles((49 % 7) as u8 + 1));
        assert_eq!(owns(&index, 55), styles((60 % 7) as u8 + 1));
        assert_eq!(owns(&index, 94), styles((99 % 7) as u8 + 1));
        assert_eq!(index.slots(), 95);
    }
}
