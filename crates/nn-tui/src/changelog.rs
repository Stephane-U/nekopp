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

//! The change history, as a docked list of rows.
//!
//! The window's panel, in cells: the undo stack of the active document, oldest
//! at the top, newest at the bottom, with the cursor standing on a row and Enter
//! reverting the document to the state it was in after that change. The rows and
//! their wording are `nn_shared::changelog`'s, so a row says the same thing in
//! both front-ends; what is here is the list -- where the cursor stands, how it
//! moves, and what it draws.
//!
//! The panel does not own the history. The shell builds the rows from the
//! editor's stack and hands them over, and the panel reports which row was
//! picked. That is the same division the results list has, and it is what makes
//! this testable without a document.

use nn_shared::changelog::{header, row_text, truncate, Row, VISIBLE_ROWS};

/// The margin's rows and states, re-exported beside the list's.
///
/// The panel and the column are one feature in Notepad++ and are one module
/// here: the same undo stack, read two ways. What the shell keeps is where to
/// draw it.
pub use nn_shared::changelog::{Margin, Status};

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::Grid;

/// What a key meant to the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The cursor moved, and the frame has to say so.
    Moved,
    /// A row was picked: revert to its `keep` count of steps.
    Chosen(usize),
    /// The list was put away.
    Closed,
    /// Not a key this list uses.
    No,
}

/// The docked change-history list.
pub struct ChangeHistory {
    rows: Vec<Row>,
    /// Index of the first visible row.
    scroll: usize,
    /// Index of the row the cursor stands on, counted from zero.
    selected: usize,
    open: bool,
    /// The rows the last frame had, which is what a page is worth here.
    visible: usize,
}

impl ChangeHistory {
    /// An empty list, closed.
    pub fn new() -> Self {
        ChangeHistory {
            rows: Vec::new(),
            scroll: 0,
            selected: 0,
            open: false,
            visible: VISIBLE_ROWS,
        }
    }

    /// Whether the list is on screen.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The rows, oldest first.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The row the cursor is standing on.
    pub fn selected(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }

    /// Replaces the rows, keeping the list open and the cursor on the newest
    /// change.
    ///
    /// The newest is where a reader wants to be: it is the change they just made
    /// and the one they are most likely to take back. A list that kept the cursor
    /// where it was would slide the row out from under them with every keystroke,
    /// because every keystroke is a row.
    pub fn set_rows(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.selected = self.rows.len().saturating_sub(1);
        self.reveal();
    }

    /// Shows the list with these rows.
    pub fn show(&mut self, rows: Vec<Row>) {
        self.set_rows(rows);
        self.open = true;
    }

    /// Puts the list away, keeping its rows.
    ///
    /// Keeping them is what lets the next `Change History` press come back to
    /// the same list rather than building it again on the press.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// The rows the list wants, given how many the screen can spare.
    ///
    /// A header plus the rows it can show, and never every row: the reader asked
    /// to see the changes, not to lose the file.
    pub fn screen_rows(&self, room: usize) -> usize {
        if !self.open {
            return 0;
        }
        (self.rows.len().min(VISIBLE_ROWS) + 1).min(room)
    }

    /// Handles a key, answering what it meant.
    pub fn handle(&mut self, key: Key) -> Step {
        match key {
            Key::Up => self.step(-1),
            Key::Down => self.step(1),
            Key::PageUp => self.step(-(self.visible as isize)),
            Key::PageDown => self.step(self.visible as isize),
            Key::LineStart => {
                self.selected = 0;
                self.reveal();
                Step::Moved
            }
            Key::LineEnd => {
                self.selected = self.rows.len().saturating_sub(1);
                self.reveal();
                Step::Moved
            }
            // Enter takes the row the cursor stands on. A list with nothing in
            // it has nothing to take, and Escape puts the list away.
            Key::Enter => match self.selected() {
                Some(row) => Step::Chosen(row.keep),
                None => Step::No,
            },
            Key::Escape => {
                self.close();
                Step::Closed
            }
            _ => Step::No,
        }
    }

    /// Moves the cursor by `delta` rows, and keeps it on the screen.
    fn step(&mut self, delta: isize) -> Step {
        if self.rows.is_empty() {
            return Step::No;
        }
        let last = self.rows.len() - 1;
        let next = (self.selected as isize + delta).clamp(0, last as isize);
        self.selected = next as usize;
        self.reveal();
        Step::Moved
    }

    /// Scrolls the least that puts the cursor back on the screen.
    fn reveal(&mut self) {
        let rows = self.visible.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
        if self.selected >= self.scroll + rows {
            self.scroll = self.selected + 1 - rows;
        }
        let most = self.rows.len().saturating_sub(rows);
        self.scroll = self.scroll.min(most);
    }

    /// Draws the list over the `rows` starting at `top`.
    ///
    /// The rows the frame gives are also what a page is worth, so they are kept:
    /// `Page Up` has to move by what the reader can see, and only the frame knows
    /// what that was.
    pub fn draw(&mut self, grid: &mut Grid, top: usize, rows: usize, width: usize) {
        if !self.open || rows == 0 {
            return;
        }
        self.visible = rows.saturating_sub(1).max(1);
        self.reveal();
        for row in top..top + rows {
            for column in 0..width {
                grid.put(row, column, ' ', Tone::Menu);
            }
        }
        let title = format!(" {}", header(self.rows().len()));
        grid.text(top, 0, &truncate(&title, width), Tone::Menu);
        for offset in 0..rows.saturating_sub(1) {
            let index = self.scroll + offset;
            if index >= self.rows.len() {
                break;
            }
            let tone = if index == self.selected {
                Tone::MenuHover
            } else {
                Tone::Menu
            };
            let at = top + 1 + offset;
            for column in 0..width {
                grid.put(at, column, ' ', tone);
            }
            let text = row_text(&self.rows[index], width.saturating_sub(1));
            grid.text(at, 0, &format!(" {text}"), tone);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::undo::{Edit, Step as UndoStep};
    use nn_shared::changelog::rows;

    fn step(line: usize, at: u64) -> UndoStep {
        UndoStep {
            edit: Edit {
                range: 0..0,
                removed: String::new(),
                inserted: "x".to_string(),
                caret_before: 0,
                caret_after: 1,
            },
            at,
            line,
        }
    }

    fn panel(count: usize) -> ChangeHistory {
        let mut panel = ChangeHistory::new();
        let history: Vec<UndoStep> = (1..=count).map(|line| step(line, 0)).collect();
        panel.show(rows(&history));
        panel
    }

    /// The panel's cells as text, one string per row.
    fn drawn(panel: &mut ChangeHistory, screen: usize, width: usize) -> Vec<String> {
        let mut grid = Grid::new(width, screen);
        panel.draw(&mut grid, 0, screen, width);
        (0..screen)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn the_list_opens_on_the_newest_change() {
        let panel = panel(3);
        assert!(panel.is_open());
        // The cursor is on the last row, which is the change just made.
        assert_eq!(panel.selected().map(|row| row.keep), Some(3));
        assert_eq!(panel.rows().len(), 3);
    }

    #[test]
    fn a_row_says_the_line_and_what_changed() {
        let mut panel = panel(1);
        let rows = drawn(&mut panel, 3, 40);
        assert!(rows[0].starts_with(" 1 change"), "{:?}", rows);
        assert!(rows[1].contains("Insert 1 char"), "{:?}", rows);
    }

    #[test]
    fn enter_takes_the_row_the_cursor_stands_on() {
        let mut list = panel(3);
        assert_eq!(list.handle(Key::Up), Step::Moved);
        // Two rows up from the newest is the first change, which leaves one
        // step behind when the document is reverted to it.
        assert_eq!(list.handle(Key::Enter), Step::Chosen(2));
        // Page Up is worth the rows the last frame had.
        let mut list = panel(5);
        list.handle(Key::PageUp);
        assert_eq!(list.selected().map(|row| row.keep), Some(1));
        // And Escape puts the list away rather than picking anything.
        assert_eq!(list.handle(Key::Escape), Step::Closed);
        assert!(!list.is_open());
    }

    #[test]
    fn the_list_takes_no_more_rows_than_it_has_and_some_screen() {
        let panel = panel(2);
        // A header and the two rows, since both fit in eight.
        assert_eq!(panel.screen_rows(20), 3);
        // But never more than the screen can spare.
        assert_eq!(panel.screen_rows(2), 2);
        let mut closed = panel;
        closed.close();
        assert_eq!(closed.screen_rows(20), 0);
    }

    #[test]
    fn a_long_list_scrolls_the_least_that_shows_the_cursor() {
        let mut panel = panel(20);
        // Fourteen of the twenty rows are off the top, so the newest change is
        // the last visible row rather than below it.
        let rows = drawn(&mut panel, 6, 30);
        // A header and five rows, so rows sixteen to twenty are what is shown.
        assert!(rows[1].contains("    16"), "{:?}", rows);
        assert!(rows[5].contains("    20  "), "{:?}", rows);
        panel.handle(Key::LineStart);
        let rows = drawn(&mut panel, 6, 30);
        assert!(rows[1].contains("     1"), "{:?}", rows);
    }
}
