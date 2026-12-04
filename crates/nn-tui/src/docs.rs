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

//! The Document List panel, as the terminal draws it.
//!
//! A panel rather than a picker: it stays where it is put, follows the tab strip
//! -- a document opened or closed behind it appears or goes -- and `Enter`
//! switches to the row under the cursor without taking the list away. The
//! window's half is the same list in the same place, drawn with quads; what a
//! row says, how wide each column is and the order a header click puts them in
//! are [`nn_shared::doclist`]'s, so the two front-ends draw the same grid.
//!
//! The columns and the order are the reader's: `Left` and `Right` sort by the
//! column to either side, a space turns the order round, and `Tab` puts the
//! `Path` column on and off -- the manual's header right-click, which a terminal
//! has no right click for. Every change is handed back to the shell, which writes
//! it to the settings file, because a list that forgets its order at the next
//! start undoes an arrangement the reader made on purpose.



use nn_shared::doclist::{self, Column, Doc, Row, Sort};

use crate::keys::Key;
use crate::palette::Tone;
use crate::results::Step;
use crate::screen::Grid;

/// How many documents the panel shows at once, before it scrolls.
const VISIBLE_ROWS: usize = 8;

/// What the panel's first line says.
pub const HEADER: &str = "Document List";

/// The widest a single column gets, in characters.
///
/// A path can be a hundred characters, and a column that wide would push every
/// other one off the screen. Fifteen is enough for a folder's last two levels
/// and leaves the name column the room it needs.
const MAX_COLUMN: usize = 15;

/// The open documents, the cursor, the columns and the order.
pub struct Docs {
    /// One row per document, in the strip's order; the sort decides what is
    /// drawn where.
    rows: Vec<Row>,
    /// The strip's indices in the order on screen.
    order: Vec<usize>,
    /// Index of the first visible row of `order`.
    scroll: usize,
    /// Index into `order` of the row the cursor is standing on.
    selected: usize,
    columns: Vec<Column>,
    sort: Sort,
    open: bool,
    /// The rows the last frame had, which is what a page is worth here.
    visible: usize,
    /// Whether a column or the order changed under the reader, so the shell can
    /// write it down.
    edited: bool,
}

impl Docs {
    /// An empty list, closed.
    pub fn new() -> Self {
        Docs {
            rows: Vec::new(),
            order: Vec::new(),
            scroll: 0,
            selected: 0,
            columns: vec![Column::Name],
            sort: Sort::default(),
            open: false,
            visible: VISIBLE_ROWS,
            edited: false,
        }
    }

    /// Whether the list is on screen.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The columns on show, left to right.
    #[cfg(test)]
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// The order in force.
    #[cfg(test)]
    pub fn sort(&self) -> Sort {
        self.sort
    }

    /// The columns and the order, and `None` while neither has changed.
    ///
    /// Read once, like the prompt's answer: the shell saves on the drag of a
    /// `Space` and cannot save the same arrangement twice.
    pub fn take_edit(&mut self) -> Option<(Vec<Column>, Sort)> {
        std::mem::take(&mut self.edited).then(|| (self.columns.clone(), self.sort))
    }

    /// Shows the list with the columns and the order the settings name.
    pub fn set_view(&mut self, columns: Vec<Column>, sort: Sort) {
        self.columns = if columns.is_empty() {
            vec![Column::Name]
        } else {
            columns
        };
        // A column that is no longer on show cannot be the one sorted by: the
        // list would keep an order its own header could not explain.
        self.sort = if self.columns.contains(&sort.column) {
            sort
        } else {
            Sort {
                column: Column::Name,
                ascending: sort.ascending,
            }
        };
        self.resort();
    }

    /// Opens the list.
    ///
    /// A shell always has a document open, so an empty list is a list taken
    /// before there was a strip to read: it stays shut rather than showing an
    /// empty box over the document.
    pub fn open(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        self.open = true;
        // The cursor starts on the document in front, wherever the sort put it:
        // a list that opened with its cursor on the first row would make the
        // reader look for the file they were already in.
        self.selected = self
            .order
            .iter()
            .position(|at| self.rows[*at].active)
            .unwrap_or(0);
        self.reveal();
    }

    /// Puts the list away, keeping the rows it had.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Takes the strip as it now stands, keeping the cursor on the tab it was
    /// on.
    ///
    /// Called on every frame the panel is up, which is what makes it a panel
    /// rather than a snapshot: opening a file, closing one, saving one -- the
    /// list is the strip, not a picture of it.
    pub fn refresh(&mut self, rows: Vec<Row>) {
        let holding = self
            .order
            .get(self.selected)
            .and_then(|at| self.rows.get(*at))
            .map(|row| row.tab);
        self.rows = rows;
        self.resort();
        if !self.open {
            return;
        }
        self.selected = holding
            .and_then(|tab| self.order.iter().position(|at| self.rows[*at].tab == tab))
            .unwrap_or(0);
        self.reveal();
    }

    /// Sorts the strip's indices into the order on screen.
    fn resort(&mut self) {
        let docs: Vec<Doc> = self.rows.iter().map(Row::doc).collect();
        self.order = doclist::order(self.sort, &docs);
        if self.selected >= self.order.len() {
            self.selected = self.order.len().saturating_sub(1);
        }
    }

    /// The rows the panel wants, given how many the screen can spare.
    ///
    /// The title line and the header line, plus the rows it can show.
    pub fn screen_rows(&self, room: usize) -> usize {
        if !self.open {
            return 0;
        }
        (self.rows.len().min(VISIBLE_ROWS) + 2).min(room)
    }

    /// The widths of the columns as the last frame had room for them.
    fn widths(&self, width: usize) -> Vec<usize> {
        let docs: Vec<Doc> = self.rows.iter().map(Row::doc).collect();
        // The grid shares the line with two spaces of padding on the left.
        let cap = MAX_COLUMN.min(width.saturating_sub(2));
        doclist::widths(&docs, &self.columns, cap)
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
                self.selected = self.order.len().saturating_sub(1);
                self.reveal();
                Step::Moved
            }
            // The tab the row stands for, not the row: the two are different
            // numbers as soon as the list is sorted. The panel stays up, which is
            // the whole difference between a panel and the picker it used to be.
            Key::Enter => match self.order.get(self.selected) {
                Some(at) => Step::Chosen(self.rows[*at].tab),
                None => Step::No,
            },
            Key::Escape => {
                self.close();
                Step::Closed
            }
            // The sort: a column to either side, the order turned round, and the
            // path column on and off. Each is the manual's header, which a
            // terminal reaches with a key because it has no pointer.
            Key::Left => self.resort_by(-1),
            Key::Right => self.resort_by(1),
            Key::Char(' ') => {
                self.sort.ascending = !self.sort.ascending;
                self.edited = true;
                self.resort();
                Step::Moved
            }
            Key::Tab => {
                self.toggle_path();
                Step::Moved
            }
            // A letter walks to the next document that starts with it, which is
            // the manual's type-to-find. The rows are asked in the order they are
            // drawn on screen, because that is the list the reader is reading.
            Key::Char(ch) => {
                let names: Vec<String> = self
                    .order
                    .iter()
                    .map(|at| self.rows[*at].title.clone())
                    .collect();
                match doclist::jump(&names, ch, self.selected) {
                    Some(at) => {
                        self.selected = at;
                        self.reveal();
                        Step::Moved
                    }
                    None => Step::No,
                }
            }
            _ => Step::No,
        }
    }

    /// Sorts by the column `step` places to either side of the one in force.
    ///
    /// Only the columns on show: a header cannot sort by a column it does not
    /// draw, and a list sorted by a column nobody can see is a list with no arrow
    /// on it anywhere.
    fn resort_by(&mut self, step: isize) -> Step {
        let all = &self.columns;
        let at = all
            .iter()
            .position(|column| *column == self.sort.column)
            .unwrap_or(0) as isize;
        let next = (at + step).rem_euclid(all.len() as isize) as usize;
        self.sort.column = all[next];
        self.edited = true;
        self.resort();
        Step::Moved
    }

    /// Puts the `Path` column on, or takes it off.
    ///
    /// The name column stays whatever happens: a list of paths with no names is
    /// a list nobody can read.
    fn toggle_path(&mut self) {
        if self.columns.contains(&Column::Path) {
            self.columns.retain(|column| *column != Column::Path);
            if self.sort.column == Column::Path {
                self.sort.column = Column::Name;
                self.resort();
            }
        } else {
            self.columns.push(Column::Path);
        }
        self.edited = true;
    }

    /// Moves the cursor by `delta` rows, and keeps it on the screen.
    fn step(&mut self, delta: isize) -> Step {
        if self.order.is_empty() {
            return Step::No;
        }
        let last = self.order.len() - 1;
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
        let most = self.order.len().saturating_sub(rows);
        self.scroll = self.scroll.min(most);
    }

    /// Draws the panel over the `rows` starting at `top`.
    ///
    /// The rows the frame gives are also what a page is worth, so they are kept:
    /// `Page Down` has to move by what the reader can see, and only the frame
    /// knows what that was.
    pub fn draw(&mut self, grid: &mut Grid, top: usize, rows: usize, width: usize) {
        if !self.open || rows == 0 {
            return;
        }
        self.visible = rows.saturating_sub(2).max(1);
        for row in top..top + rows {
            for column in 0..width {
                grid.put(row, column, ' ', Tone::Menu);
            }
        }
        grid.text(top, 0, &format!(" {HEADER}"), Tone::Menu);
        // The header line: the columns in the order they are drawn, with the
        // arrow on the one the list is sorted by.
        let widths = self.widths(width);
        let header = doclist::header(&self.columns, &widths, self.sort);
        let header: String = header.chars().take(width.saturating_sub(1)).collect();
        grid.text(top + 1, 0, &format!(" {header}"), Tone::Menu);
        let room = width.saturating_sub(2);
        for offset in 0..rows.saturating_sub(2) {
            let at = self.scroll + offset;
            if at >= self.order.len() {
                break;
            }
            let tone = if at == self.selected {
                Tone::MenuHover
            } else {
                Tone::Menu
            };
            let row = top + 2 + offset;
            for column in 0..width {
                grid.put(row, column, ' ', tone);
            }
            let doc = &self.rows[self.order[at]];
            let text = doclist::row(&doc.doc(), &self.columns, &widths, room);
            grid.text(row, 0, &format!(" {text}"), tone);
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
                title: format!("doc{index:02}.txt"),
                path: None,
                language: "Normal".to_string(),
                lines: 10,
                modified: None,
                tab: index,
                active: index == 0,
            })
            .collect()
    }

    /// A list opened on the rows, with the document in tab `active` in front.
    fn list(count: usize) -> Docs {
        let mut docs = Docs::new();
        docs.refresh(rows(count));
        docs.open();
        // The cursor starts on the document in front, as the shell leaves it.
        if let Some(at) = docs.order.iter().position(|at| docs.rows[*at].active) {
            docs.selected = at;
        }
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
    fn the_panel_stays_shut_until_there_is_a_document_to_list() {
        let mut docs = Docs::new();
        assert_eq!(docs.screen_rows(20), 0);
        docs.open();
        assert!(!docs.is_open(), "an empty list opened");
        // Two lines of its own -- the title and the header -- and the names.
        docs.refresh(rows(2));
        docs.open();
        assert!(docs.is_open());
        assert_eq!(docs.screen_rows(20), 4);
        assert_eq!(docs.screen_rows(3), 3, "a short screen gets three rows");
    }

    #[test]
    fn the_title_the_header_and_the_names_are_drawn_in_that_order() {
        let mut docs = list(2);
        let rows = drawn(&mut docs, 4, 40);
        assert_eq!(rows[0].trim(), HEADER);
        assert!(rows[1].starts_with(" Name"), "{:?}", rows[1]);
        // Sorted by name, so `doc0` is first and carries the mark for the
        // document in front.
        assert!(rows[2].contains("doc00.txt *"), "{:?}", rows[2]);
        assert!(rows[3].contains("doc01.txt"), "{:?}", rows[3]);
    }

    #[test]
    fn the_cursor_walks_the_list_and_enter_chooses_without_taking_it_away() {
        let mut docs = list(3);
        assert_eq!(docs.handle(Key::Down), Step::Moved);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(1));
        assert!(docs.is_open(), "a panel closed on the row it chose");
        assert_eq!(docs.handle(Key::Escape), Step::Closed);
        assert!(!docs.is_open());
        // The ends are the ends, not one past them.
        let mut docs = list(20);
        assert_eq!(docs.handle(Key::Up), Step::Moved);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(0));
        docs.handle(Key::LineEnd);
        docs.handle(Key::Down);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(19));
    }

    #[test]
    fn a_row_answers_with_the_tab_it_stands_for_and_not_with_its_own_number() {
        // The strip opened in one order and the sort puts the rows in another:
        // the first row on screen is the last tab.
        let entries = vec![
            Row {
                title: "third.txt".to_string(),
                path: None,
                language: "Normal".to_string(),
                lines: 1,
                modified: None,
                tab: 0,
                active: false,
            },
            Row {
                title: "alpha.txt".to_string(),
                path: None,
                language: "Normal".to_string(),
                lines: 1,
                modified: None,
                tab: 2,
                active: false,
            },
        ];
        let mut docs = Docs::new();
        docs.refresh(entries);
        docs.open();
        // `alpha` sorts before `third`, and the tab it stands for is 2.
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(2));
        docs.handle(Key::Down);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(0));
    }

    #[test]
    fn a_letter_walks_to_the_next_document_that_starts_with_it() {
        let mut docs = list(4);
        // The rows are `doc0`..`doc3`, so every one of them starts with `d`:
        // pressing the letter walks rather than staying.
        assert_eq!(docs.handle(Key::Char('d')), Step::Moved);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(1));
        assert_eq!(docs.handle(Key::Char('z')), Step::No);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(1));
        // A letter belongs to the list now, which is what type-to-find means: it
        // used to be handed to the document behind it.
        assert_eq!(docs.handle(Key::Char('x')), Step::No);
    }

    #[test]
    fn the_sort_walks_the_columns_turns_round_and_is_handed_back() {
        let mut docs = list(3);
        // Nothing has been changed yet, so there is nothing to save.
        assert_eq!(docs.take_edit(), None);
        assert_eq!(docs.sort().column, Column::Name);
        // Only the columns on show can be sorted by, so the walk here is one
        // column long until a second one is put up.
        assert_eq!(docs.handle(Key::Right), Step::Moved);
        assert_eq!(docs.sort().column, Column::Name, "one column to walk");
        assert_eq!(docs.handle(Key::Char(' ')), Step::Moved);
        assert!(!docs.sort().ascending);
        docs.handle(Key::Char(' '));
        assert!(docs.sort().ascending);
        // With `Ext.` and `Path` up, the walk visits the three and wraps.
        docs.handle(Key::Tab);
        docs.set_view(
            vec![Column::Name, Column::Extension, Column::Path],
            docs.sort(),
        );
        docs.handle(Key::Right);
        assert_eq!(docs.sort().column, Column::Extension);
        docs.handle(Key::Right);
        assert_eq!(docs.sort().column, Column::Path);
        docs.handle(Key::Right);
        assert_eq!(docs.sort().column, Column::Name, "wrapped round");
        docs.handle(Key::Left);
        assert_eq!(docs.sort().column, Column::Path, "and back the other way");
        // The change is read once, and it is what the shell writes down.
        let (columns, sort) = docs.take_edit().expect("an edit");
        assert_eq!(columns, vec![Column::Name, Column::Extension, Column::Path]);
        assert_eq!(sort.column, Column::Path);
        assert_eq!(docs.take_edit(), None);
        // And the settings it is given are the ones it draws with.
        docs.set_view(vec![Column::Name, Column::Lines], Sort::default());
        assert_eq!(docs.columns(), &[Column::Name, Column::Lines]);
        assert_eq!(docs.sort(), Sort::default());
        assert_eq!(docs.take_edit(), None, "reading the settings is not an edit");
    }

    #[test]
    fn the_path_column_goes_on_and_comes_off_again() {
        let mut docs = list(2);
        assert_eq!(docs.columns(), &[Column::Name]);
        assert_eq!(docs.handle(Key::Tab), Step::Moved);
        assert_eq!(docs.columns(), &[Column::Name, Column::Path]);
        let rows = drawn(&mut docs, 4, 60);
        assert!(rows[2].contains("doc00.txt *"), "{:?}", rows[2]);
        assert_eq!(docs.handle(Key::Tab), Step::Moved);
        assert_eq!(docs.columns(), &[Column::Name]);
    }

    #[test]
    fn the_list_follows_the_strip_and_keeps_the_cursor_on_its_tab() {
        let mut docs = list(2);
        docs.handle(Key::Down);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(1));
        // A third document is opened behind it: the row appears and the cursor
        // stays on the tab it was on.
        let mut fresh = rows(2);
        fresh[0].active = true;
        fresh.push(Row {
            title: "added.txt".to_string(),
            path: None,
            language: "Normal".to_string(),
            lines: 3,
            modified: None,
            tab: 2,
            active: false,
        });
        docs.refresh(fresh);
        let rows = drawn(&mut docs, 5, 40);
        assert!(rows[4].contains("doc01.txt"), "{rows:?}");
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(1));
    }

    #[test]
    fn the_cursor_stays_on_screen_while_the_list_scrolls_under_it() {
        let mut docs = list(20);
        let mut grid = Grid::new(40, 10);
        docs.draw(&mut grid, 0, 10, 40);
        for _ in 0..VISIBLE_ROWS {
            docs.handle(Key::Down);
        }
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(VISIBLE_ROWS));
        assert_eq!(docs.scroll, 1);
        docs.handle(Key::LineEnd);
        assert_eq!(docs.scroll, 20 - VISIBLE_ROWS);
        docs.handle(Key::LineStart);
        assert_eq!(docs.scroll, 0);
    }

    #[test]
    fn a_page_moves_by_what_the_screen_showed() {
        let mut docs = list(30);
        // The frame is what says how tall the list is: eight rows of names under
        // the title and the header.
        let mut grid = Grid::new(40, 10);
        docs.draw(&mut grid, 0, 10, 40);
        docs.handle(Key::PageDown);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(8));
        docs.handle(Key::PageDown);
        assert_eq!(docs.handle(Key::Enter), Step::Chosen(16));
    }

    #[test]
    fn a_long_name_is_cut_with_a_mark_rather_than_spilling() {
        let mut docs = Docs::new();
        docs.refresh(vec![Row {
            title: "x".repeat(200),
            path: None,
            language: "Normal".to_string(),
            lines: 1,
            modified: None,
            tab: 0,
            active: false,
        }]);
        docs.open();
        let rows = drawn(&mut docs, 3, 20);
        assert_eq!(rows[2].chars().count(), 20);
        assert!(rows[2].contains('\u{2026}'), "{:?}", rows[2]);
    }
}
