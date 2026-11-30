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

//! The list that picks one of the clipboard's entries.
//!
//! The window shows the history as a popup at the caret; this shell shows it as a
//! box in the middle of the screen, which is where its other boxes go. The rows are
//! the entries' labels -- the first line of each copy, cut to fit -- and the entry
//! the cursor stands on is lit, so the list reads as a list with a cursor rather
//! than as ten lines of text with no way to tell which will be pasted.
//!
//! Only the four keys that move it, take a row and put it away are taken, for the
//! reason the character palette gives: a reader who opened the list and then kept
//! typing should be typing into the document. `Enter` is the pick and `Escape` the
//! way out, which is what every other dialog of this shell does.

use nn_shared::clipboard::{label, LABEL_WIDTH};

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::{draw_frame, Grid};

/// The caption, with a cell of air each side, as the other boxes write theirs.
const TITLE: &str = " Clipboard History ";

/// What a key did to the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Not one of the list's keys: it belongs to whoever asks next.
    Passed,
    /// The cursor moved to another row.
    Moved,
    /// `Enter`: row `index` is to be pasted.
    Chosen(usize),
    /// `Escape`: the list is put away.
    Closed,
}

/// The floating list and where its cursor stands.
pub struct Picker {
    open: bool,
    /// The row under the cursor, counted from the newest entry.
    selected: usize,
}

impl Picker {
    /// A closed list with its cursor on the newest entry.
    pub fn new() -> Self {
        Picker {
            open: false,
            selected: 0,
        }
    }

    /// Whether the list is on screen.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the list with its cursor on the newest entry.
    ///
    /// The newest rather than the oldest: the entry a reader wants is almost always
    /// the one they have just copied, and it is at the top of the window's popup
    /// too.
    pub fn open(&mut self) {
        self.open = true;
        self.selected = 0;
    }

    /// Puts the list away.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Handles one key, over a list of `rows` entries.
    ///
    /// `rows` is passed in rather than kept here because the entries live with the
    /// shell: the list knows where its cursor is, not what it is standing on.
    pub fn handle(&mut self, key: Key, rows: usize) -> Step {
        if !self.open {
            return Step::Passed;
        }
        let last = rows.saturating_sub(1);
        match key {
            Key::Up => {
                self.selected = self.selected.saturating_sub(1);
                Step::Moved
            }
            // Stopping at the ends rather than wrapping: ten rows fit on the screen
            // at once, so there is no far side worth reaching by going past the near
            // one, and a `Down` that jumped from the last row to the first would
            // paste the wrong entry for anyone holding the key.
            Key::Down => {
                self.selected = (self.selected + 1).min(last);
                Step::Moved
            }
            Key::DocStart => {
                self.selected = 0;
                Step::Moved
            }
            Key::DocEnd => {
                self.selected = last;
                Step::Moved
            }
            Key::Enter => Step::Chosen(self.selected.min(last)),
            Key::Escape => {
                self.close();
                Step::Closed
            }
            _ => Step::Passed,
        }
    }

    /// Draws the box over whatever is on the grid.
    pub fn draw(&self, grid: &mut Grid, entries: &[String]) {
        if !self.open || entries.is_empty() {
            return;
        }
        let widest = entries
            .iter()
            .map(|text| label(text).chars().count())
            .max()
            .unwrap_or(0)
            .max(TITLE.chars().count())
            .min(LABEL_WIDTH);
        // One column of padding each side, and the frame's two.
        let width = widest + 4;
        let height = entries.len() + 2;
        if grid.width() < width + 2 || grid.height() < height + 2 {
            return;
        }
        let left = (grid.width() - width) / 2;
        let top = (grid.height() - height) / 2;
        draw_frame(grid, left, top, width, height);
        let caption: String = TITLE.chars().take(width - 2).collect();
        let centred = left + 1 + (width - 2 - caption.chars().count()) / 2;
        grid.text(top, centred, &caption, Tone::MenuHover);
        for (row, text) in entries.iter().enumerate() {
            let at = top + 1 + row;
            let lit = row == self.selected;
            let tone = if lit { Tone::MenuHover } else { Tone::Menu };
            // The whole row is painted, not just the text: a lit row whose blanks
            // were left alone would stop at the end of its label and read as a
            // marker rather than as a row.
            for column in left + 1..left + width - 1 {
                grid.put(at, column, ' ', tone);
            }
            let cut = label(text);
            let cut = nn_shared::results::truncate(&cut, width - 4);
            grid.text(at, left + 2, &cut, tone);
        }
    }
}

impl Default for Picker {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The box's cells as text, one string per row.
    fn drawn(picker: &Picker, entries: &[String], rows: usize, width: usize) -> Vec<String> {
        let mut grid = Grid::new(width, rows);
        picker.draw(&mut grid, entries);
        (0..rows)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    fn entries() -> Vec<String> {
        vec![
            "two".to_string(),
            "one\nthe rest of it".to_string(),
            // Longer than a label may be, so the row has to be cut.
            "a row far too long to fit in a box of any width a terminal has".to_string(),
        ]
    }

    #[test]
    fn the_list_is_closed_until_it_is_opened_and_escape_puts_it_away() {
        let mut picker = Picker::new();
        assert!(!picker.is_open());
        assert!(drawn(&picker, &entries(), 20, 60)
            .iter()
            .all(|row| row.trim().is_empty()));
        // Closed, it takes nothing: the document gets every key back.
        assert_eq!(picker.handle(Key::Down, 3), Step::Passed);
        picker.open();
        assert!(picker.is_open());
        // The cursor starts on the newest entry, which is the one a reader has
        // just copied and the one the window's popup puts under it.
        assert_eq!(picker.handle(Key::Enter, 3), Step::Chosen(0));
        assert_eq!(picker.handle(Key::Escape, 3), Step::Closed);
        assert!(!picker.is_open());
    }

    #[test]
    fn the_cursor_stops_at_the_ends_and_enter_names_the_row() {
        let mut picker = Picker::new();
        picker.open();
        assert_eq!(picker.handle(Key::Down, 3), Step::Moved);
        assert_eq!(picker.handle(Key::Enter, 3), Step::Chosen(1));
        assert_eq!(picker.handle(Key::DocEnd, 3), Step::Moved);
        assert_eq!(picker.handle(Key::Enter, 3), Step::Chosen(2));
        // A further `Down` stays on the last row rather than wrapping onto the
        // newest one, which a held key would paste by accident.
        assert_eq!(picker.handle(Key::Down, 3), Step::Moved);
        assert_eq!(picker.handle(Key::Enter, 3), Step::Chosen(2));
        assert_eq!(picker.handle(Key::DocStart, 3), Step::Moved);
        assert_eq!(picker.handle(Key::Enter, 3), Step::Chosen(0));
        assert_eq!(picker.handle(Key::Up, 3), Step::Moved);
        assert_eq!(picker.handle(Key::Enter, 3), Step::Chosen(0), "the first row");
        // Every other key is the document's, and the list stays up for it.
        assert_eq!(picker.handle(Key::Char('x'), 3), Step::Passed);
        assert!(picker.is_open());
    }

    #[test]
    fn a_row_is_one_lit_line_of_the_first_line_and_the_lit_one_is_the_whole_row() {
        let mut picker = Picker::new();
        picker.open();
        let rows = drawn(&picker, &entries(), 14, 90);
        // The box is centred, so the caption is found rather than placed.
        assert!(rows.iter().any(|row| row.contains("Clipboard History")));
        assert!(rows.iter().any(|row| row.contains("two")));
        // The second entry's label is its first line alone.
        assert!(rows.iter().any(|row| row.contains("one")), "{rows:?}");
        assert!(!rows.iter().any(|row| row.contains("the rest of it")));
        // A label wider than the box is cut rather than wrapped.
        assert!(rows.iter().any(|row| row.contains('\u{2026}')), "{rows:?}");
        // The lit row is painted to the box's edge, so the highlight reads as a row
        // and not as a mark under a word: the first entry is the one under the
        // cursor, and the cells after its label are lit too.
        let mut grid = Grid::new(90, 14);
        picker.draw(&mut grid, &entries());
        let lit_row = rows
            .iter()
            .position(|row| row.contains("two"))
            .expect("the newest row is drawn");
        let box_left = rows[lit_row].find('\u{2502}').unwrap_or(0);
        assert_eq!(grid.get(lit_row, box_left + 1).tone, Tone::MenuHover);
        assert_eq!(grid.get(lit_row, box_left + 2).tone, Tone::MenuHover);
    }
}
