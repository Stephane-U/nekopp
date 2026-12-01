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

//! The list of open documents, as the terminal draws it.
//!
//! The window shows the same list at the caret, as a menu built out of the tab
//! strip: each tab's title, the one in front marked `(active)`, and a press
//! switches to it. A terminal has no pointer, so this is a list you walk --
//! `Enter` switches to the document under the cursor and takes the list away,
//! `Escape` puts it away -- and it lives in the slot above the status bar where
//! the other two pickers are drawn, because that is where a list goes here.
//!
//! The rows are a snapshot taken when the command ran, which is the results
//! list's rule and its reason: keeping a list of names in step with the tabs on
//! every keystroke would spend the typing's time on a box, and opening it again
//! is one visit to the menu. A name that has gone in the meantime is not an
//! error -- [`Step::Chosen`] carries the index, and the shell knows the tabs.
//!
//! The order is the one the window shows: the documents as they were last in
//! front, [`nn_shared::mru`]'s answer, and the first row is the document the
//! shell is in now. So a row is not the tab of the same number, which is why each
//! one carries its own [`Row::tab`] and why the answer of `Enter` is that tab
//! rather than the row the cursor stood on.
//!
//! A keystroke is answered in the four ways the results list answers one,
//! [`Step`] is that list's, because the shell handles all three lists the same
//! way and three enums saying the same four things would drift apart.

use crate::keys::Key;
use crate::palette::Tone;
use crate::results::Step;
use crate::screen::Grid;

/// How many documents the list shows at once, before it starts scrolling.
///
/// The same eight the other two lists show: a strip of names is a thing to pick
/// from, and the document underneath is what the reader came for.
const VISIBLE_ROWS: usize = 8;

/// What the list's header says, which is the name of the row that opened it.
pub const HEADER: &str = "Document List";

/// One document as the list draws it.
pub struct Row {
    /// The name, with the markers the strip puts on it and the one the window
    /// adds to the document in front.
    pub label: String,
    /// The tab this row stands for, as an index into the shell's strip.
    ///
    /// Not the row's own number: the rows are in the order the documents were
    /// last in front, and the strip is in the order they were opened.
    pub tab: usize,
}

/// The open documents, the cursor, and whether the list is on screen.
pub struct Docs {
    /// One row per document, in the order the docs list shows them.
    rows: Vec<Row>,
    /// Index of the first visible name.
    scroll: usize,
    /// Index of the document the cursor is standing on.
    selected: usize,
    open: bool,
    /// The rows the last frame had, which is what a page is worth here.
    visible: usize,
}

impl Docs {
    /// An empty list, closed.
    pub fn new() -> Self {
        Docs {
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

    /// Opens the list on `rows`, with the cursor on the document in tab
    /// `selected`.
    ///
    /// `selected` is the tab rather than the row because that is what the shell
    /// knows: which document is in front. The row is found from it, and a
    /// document that is not in the rows at all -- a list taken before it opened
    /// -- puts the cursor on the first row. An empty list stays shut: a shell
    /// always has a document open, so no rows means the command was run before
    /// there was a strip to read.
    pub fn show(&mut self, rows: Vec<Row>, selected: usize) {
        self.open = !rows.is_empty();
        self.selected = rows
            .iter()
            .position(|row| row.tab == selected)
            .unwrap_or(0);
        self.rows = rows;
        self.scroll = 0;
        self.reveal();
    }

    /// Puts the list away, keeping the rows it had.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// The rows the list wants, given how many the screen can spare.
    ///
    /// A header plus the rows it can show, and never a row of the document's
    /// last: the strip over the text already says which tab is in front, and
    /// this is the list of them all.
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
            // The tab the row stands for, not the row: the two are different
            // numbers as soon as the list is in the order documents were used.
            Key::Enter => match self.rows.get(self.selected) {
                Some(row) => Step::Chosen(row.tab),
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
    /// `Page Down` has to move by what the reader can see, and only the frame
    /// knows what that was.
    pub fn draw(&mut self, grid: &mut Grid, top: usize, rows: usize, width: usize) {
        if !self.open || rows == 0 {
            return;
        }
        self.visible = rows.saturating_sub(1).max(1);
        for row in top..top + rows {
            for column in 0..width {
                grid.put(row, column, ' ', Tone::Menu);
            }
        }
        grid.text(top, 0, &format!(" {HEADER}"), Tone::Menu);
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
            // One column of padding, then the name cut to what the row holds:
            // a name longer than the screen is cut with a mark rather than
            // spilling, which `nn_shared`'s `truncate` does for the other lists.
            let text = nn_shared::results::truncate(
                &self.rows[index].label,
                width.saturating_sub(1),
            );
            grid.text(at, 0, &format!(" {text}"), tone);
        }
    }
}

impl Default for Docs {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `count` rows in strip order, each standing for the tab of its number.
    fn rows(count: usize) -> Vec<Row> {
        (0..count)
            .map(|index| Row {
                label: format!("doc{index}.txt"),
                tab: index,
            })
            .collect()
    }

    fn list(count: usize) -> Docs {
        let mut docs = Docs::new();
        docs.show(rows(count), 0);
        docs
    }

    /// The list's cells as text, one string per row.
    fn drawn(docs: &mut Docs, rows: usize, width: usize) -> Vec<String> {
        let mut grid = Grid::new(width, rows);
        docs.draw(&mut grid, 0, rows, width);
        (0..rows)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn opening_on_no_documents_leaves_the_list_shut() {
        let mut docs = Docs::new();
        assert_eq!(docs.screen_rows(20), 0);
        docs.show(Vec::new(), 0);
        assert!(!docs.is_open());
        assert_eq!(docs.screen_rows(20), 0);
        docs.show(rows(2), 0);
        assert!(docs.is_open());
        // A header and the two names.
        assert_eq!(docs.screen_rows(20), 3);
    }

    #[test]
    fn the_header_names_the_list_and_the_names_are_drawn_under_it() {
        let mut docs = Docs::new();
        let entries = vec![
            Row {
                label: "one.txt".to_string(),
                tab: 0,
            },
            Row {
                label: "two.txt  (active)".to_string(),
                tab: 1,
            },
        ];
        docs.show(entries, 1);
        let rows = drawn(&mut docs, 4, 40);
        assert_eq!(rows[0].trim(), HEADER);
        assert_eq!(rows[1].trim_end(), " one.txt");
        assert_eq!(rows[2].trim_end(), " two.txt  (active)");
        // And the cursor starts on the document in front.
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(1));
        let mut grid = Grid::new(40, 4);
        docs.draw(&mut grid, 0, 4, 40);
        assert_eq!(grid.get(2, 3).tone, Tone::MenuHover);
        assert_eq!(grid.get(1, 3).tone, Tone::Menu);
    }

    #[test]
    fn the_cursor_walks_the_list_and_enter_chooses_escape_closes() {
        let mut docs = list(3);
        assert_eq!(docs.handle(Key::Down), Step::Moved);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(1));
        assert_eq!(docs.handle(Key::Escape), Step::Closed);
        assert!(!docs.is_open());
        // The ends are the ends, not one past them.
        let mut docs = list(20);
        assert_eq!(docs.handle(Key::Up), Step::Moved);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(0));
        docs.handle(Key::LineEnd);
        // Stepping past the last row stays on it, so the choice is the last one.
        docs.handle(Key::Down);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(19));
        docs.handle(Key::LineStart);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(0));
        // A letter belongs to the document behind the list.
        assert_eq!(docs.handle(Key::Char('j')), Step::No);
    }

    #[test]
    fn a_tab_missing_from_the_rows_puts_the_cursor_on_the_first_one() {
        let mut docs = Docs::new();
        assert_eq!(docs.handle(Key::Enter), Step::No);
        assert_eq!(docs.handle(Key::Down), Step::No);
        // The shell names a tab the list was not built with -- a list taken
        // before that document opened. The first row is the document in front,
        // so that is where a reader's cursor belongs.
        docs.show(rows(2), 9);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(0));
    }

    #[test]
    fn a_row_answers_with_the_tab_it_stands_for_and_not_with_its_own_number() {
        // The documents the reader was in last, in that order, and the tab
        // strip still where it was opened: the rows and the tabs disagree.
        let entries = vec![
            Row {
                label: "third.txt  (active)".to_string(),
                tab: 2,
            },
            Row {
                label: "first.txt".to_string(),
                tab: 0,
            },
            Row {
                label: "second.txt".to_string(),
                tab: 1,
            },
        ];
        let mut docs = Docs::new();
        docs.show(entries, 2);
        // The cursor starts on the tab the shell named, which is the first row
        // here rather than the third.
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(2));
        docs.handle(Key::Down);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(0));
        docs.handle(Key::Down);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(1));
    }

    #[test]
    fn the_list_never_takes_more_than_the_screen_can_spare() {
        let docs = list(30);
        assert_eq!(docs.screen_rows(3), 3, "a short screen gets three rows");
        assert_eq!(docs.screen_rows(20), VISIBLE_ROWS + 1);
    }

    #[test]
    fn the_cursor_stays_on_screen_while_the_list_scrolls_under_it() {
        let mut docs = list(20);
        for _ in 0..VISIBLE_ROWS {
            docs.handle(Key::Down);
        }
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(VISIBLE_ROWS));
        // Which is the last row the frame had, so the list has scrolled by one
        // and the cursor is still the bottom row of it.
        assert_eq!(docs.scroll, 1);
        docs.handle(Key::LineEnd);
        assert_eq!(docs.scroll, 20 - VISIBLE_ROWS);
        docs.handle(Key::LineStart);
        assert_eq!(docs.scroll, 0);
    }

    #[test]
    fn a_page_moves_by_what_the_screen_showed() {
        let mut docs = list(30);
        // The frame is what says how tall the list is: three rows of names.
        let mut grid = Grid::new(40, 4);
        docs.draw(&mut grid, 0, 4, 40);
        docs.handle(Key::PageDown);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(3));
        docs.handle(Key::PageDown);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(6));
    }

    #[test]
    fn a_long_name_is_cut_with_a_mark_rather_than_spilling() {
        let mut docs = Docs::new();
        docs.show(
            vec![Row {
                label: "x".repeat(200),
                tab: 0,
            }],
            0,
        );
        let rows = drawn(&mut docs, 3, 20);
        assert_eq!(rows[1].chars().count(), 20);
        assert!(rows[1].contains('\u{2026}'), "{:?}", rows[1]);
    }
}
