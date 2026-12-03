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
}
