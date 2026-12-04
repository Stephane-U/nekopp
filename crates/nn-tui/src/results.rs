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

//! The find-in-files results list, as the terminal draws it.
//!
//! The window docks the same list along the bottom edge, and the rows say the
//! same thing -- `name:line: text`, under a header counting results and files --
//! because both come from `nn_shared::results`. What differs is what a terminal
//! can afford: the list is a picker there, not a fixture, so `Enter` opens the
//! hit and puts the list away and `Search Results Window` brings it back from the
//! menu. The hits are kept while it is down, which is what makes the second half
//! of that true.
//!
//! The cursor is one row and the keys are the four arrows plus the two paging
//! ones. `j` and `k` are not bound here on purpose: the list is not modal -- a
//! letter it does not want belongs to the document behind it, as it does for the
//! find bar -- so binding a letter would mean swallowing it. What a pointer
//! right-clicks on in the window is a menu row here instead: copy the row, copy
//! the list, narrow the list, replace one row. Those four are `nn_shared`'s
//! `Action`s and reach this shell through the Search menu.
//!
//! The rows are a tree, [`nn_shared::results::tree`]'s: a file's own row, then
//! one row per line it matched. `Enter` on a file row folds the rows under it
//! away and `Enter` again brings them back, which is the one gesture a cell grid
//! has for the triangle both front-ends draw.

use std::collections::BTreeSet;
use std::path::PathBuf;

use nn_core::{Hit, Search};
use nn_shared::results::{
    copy_all, copy_text, narrow, node_text, summary, tree, truncate, Node,
};

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::Grid;

/// How many hits the list shows at once, before it starts scrolling.
///
/// The window's panel is this tall for the same reason: eight rows is enough to
/// see whether the search found the right thing, and the document underneath is
/// what the reader came for.
const VISIBLE_ROWS: usize = 8;

/// What the list made of a keystroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Not a key the list has a use for.
    No,
    /// The cursor moved.
    Moved,
    /// Enter was pressed on the hit at this index.
    Chosen(usize),
    /// Enter was pressed on a file's own row: the rows under it were folded or
    /// unfolded, and nothing is to be opened.
    Folded,
    /// Escape: the list is closed, and the hits are kept.
    Closed,
}

/// The list of hits, its cursor, and whether it is on screen.
pub struct Results {
    hits: Vec<Hit>,
    /// The files whose rows are closed up, by path.
    folded: BTreeSet<PathBuf>,
    /// The rows the tree makes of `hits` and `folded`, kept because the frame
    /// draws them and a rebuild per frame would allocate a list per frame.
    nodes: Vec<Node>,
    /// Index of the first visible row.
    scroll: usize,
    /// Index of the row the cursor is standing on.
    selected: usize,
    /// Whether a hit has been stepped to yet.
    ///
    /// What the first `Next Search Result` means depends on it: the window opens
    /// the first hit going forward and the last going back, and only then starts
    /// counting from where it landed.
    walked: bool,
    /// Which hit the walk last landed on, counted in hits rather than in rows:
    /// the cursor stands on rows, and a file's own row is one of them, so the
    /// node index is not a hit index.
    last_hit: usize,
    open: bool,
    /// The hit rows the last frame had, which is what a page is worth here.
    visible: usize,
}

impl Results {
    /// An empty list, closed.
    pub fn new() -> Self {
        Results {
            hits: Vec::new(),
            folded: BTreeSet::new(),
            nodes: Vec::new(),
            scroll: 0,
            selected: 0,
            walked: false,
            last_hit: 0,
            open: false,
            visible: VISIBLE_ROWS,
        }
    }

    /// Whether the list is on screen.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The hits, in the order the search found them.
    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    /// The hit at `index`, if the list is that long.
    pub fn hit(&self, index: usize) -> Option<&Hit> {
        self.hits.get(index)
    }

    /// Which match the cursor is standing on, counted from one for a reader.
    ///
    /// The hits' own number rather than the row's, because that is what the bar
    /// says when a hit is opened -- `notes.txt:12 (3/40)` -- and the tree has a
    /// file row between two of them. A file's own row is no match at all, so it
    /// answers zero and the caller has nothing to say.
    pub fn position(&self) -> usize {
        match self.node() {
            Some(Node::Hit { hit }) => hit + 1,
            _ => 0,
        }
    }

    /// Replaces the list with a new search, and opens it.
    ///
    /// A new search is a new tree, so the folds a previous one was read with go:
    /// they name files this search may not have found, and a fold nobody can see
    /// the reason for is a row that will not open.
    pub fn set_hits(&mut self, hits: Vec<Hit>) {
        self.hits = hits;
        self.folded.clear();
        self.rebuild();
        self.scroll = 0;
        self.selected = 0;
        self.walked = false;
        self.last_hit = 0;
        self.open = true;
    }

    /// Rebuilds the tree over the hits and the folds.
    fn rebuild(&mut self) {
        self.nodes = tree(&self.hits, &self.folded);
    }

    /// The row the cursor is standing on.
    pub fn node(&self) -> Option<&Node> {
        self.nodes.get(self.selected)
    }

    /// What "Copy Result Row" puts on the clipboard: the row under the cursor.
    pub fn copy_current(&self) -> Option<String> {
        self.node().map(|node| copy_text(node, &self.hits))
    }

    /// What "Copy All Results" puts on the clipboard: the tree as it stands.
    pub fn copy_all(&self) -> String {
        copy_all(&self.nodes, &self.hits)
    }

    /// Narrows the list to the rows whose line `search` also matches, and says
    /// how many are left.
    ///
    /// The folds survive: a narrower list is the same search read again, and a
    /// file the reader closed is still one they closed.
    pub fn narrow(&mut self, search: &Search) -> usize {
        self.hits = narrow(&self.hits, search);
        self.rebuild();
        self.selected = self.selected.min(self.nodes.len().saturating_sub(1));
        self.scroll = 0;
        self.hits.len()
    }

    /// Folds the file `path`'s rows up, or unfolds them, and answers whether it
    /// was a file the list knows.
    pub fn toggle_fold(&mut self, path: &std::path::Path) -> bool {
        if !self.hits.iter().any(|hit| hit.path == path) {
            return false;
        }
        if !self.folded.remove(path) {
            self.folded.insert(path.to_path_buf());
        }
        self.rebuild();
        self.selected = self.selected.min(self.nodes.len().saturating_sub(1));
        true
    }

    /// Puts the list away, keeping its hits.
    ///
    /// Keeping them is the whole reason `Search Results Window` has something to
    /// show: the list leaves the screen when a hit is opened, and the reader who
    /// wants it back wants the same search, not a new one.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Opens the list again, answering whether there was anything to show.
    pub fn reopen(&mut self) -> bool {
        if self.hits.is_empty() {
            return false;
        }
        self.open = true;
        true
    }

    /// The rows the list wants, given how many the screen can spare.
    ///
    /// A header plus the hits it can show, and never a row of the document's
    /// last: the reader asked to see the matches, not to lose the file.
    pub fn screen_rows(&self, room: usize) -> usize {
        if !self.open {
            return 0;
        }
        (self.nodes.len().min(VISIBLE_ROWS) + 1).min(room)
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
                self.selected = self.nodes.len().saturating_sub(1);
                self.reveal();
                Step::Moved
            }
            // `Enter` on a file's own row is the fold; on a line it is the open.
            // `Space` does the same for the fold, because a reader walking a long
            // list of files is pressing whichever key is under the thumb.
            Key::Enter | Key::Char(' ') if !self.nodes.is_empty() => {
                match self.node().cloned() {
                    Some(Node::File { path, .. }) => {
                        self.toggle_fold(&path);
                        Step::Folded
                    }
                    Some(Node::Hit { hit }) => {
                        self.walked = true;
                        self.last_hit = hit;
                        Step::Chosen(hit)
                    }
                    None => Step::No,
                }
            }
            Key::Escape => {
                self.close();
                Step::Closed
            }
            _ => Step::No,
        }
    }

    /// Moves to the hit `Next Search Result` means, or `Previous`, and answers
    /// where it landed.
    ///
    /// The window's arithmetic, one for one: a list nobody has stepped through
    /// answers with its first hit going forward and its last going back, and the
    /// walk wraps at both ends. Stepping also moves the cursor the list draws, so
    /// reopening it shows where the reader is rather than where they started.
    pub fn advance(&mut self, forward: bool) -> Option<usize> {
        let count = self.hits.len();
        if count == 0 {
            return None;
        }
        let next = if !self.walked {
            if forward {
                0
            } else {
                count - 1
            }
        } else if forward {
            (self.last_hit + 1) % count
        } else {
            (self.last_hit + count - 1) % count
        };
        self.walked = true;
        self.last_hit = next;
        // The cursor walks rows, and a hit inside a fold has no row: opening the
        // fold is what makes `Next Search Result` able to show where it landed.
        let path = self.hits[next].path.clone();
        if self.folded.remove(&path) {
            self.rebuild();
        }
        self.selected = self
            .nodes
            .iter()
            .position(|node| matches!(node, Node::Hit { hit } if *hit == next))
            .unwrap_or(0);
        self.reveal();
        self.open = false;
        Some(next)
    }

    /// Moves the cursor by `delta` rows, and keeps it on the screen.
    fn step(&mut self, delta: isize) -> Step {
        if self.nodes.is_empty() {
            return Step::No;
        }
        let last = self.nodes.len() - 1;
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
        let most = self.nodes.len().saturating_sub(rows);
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
        let header = format!(" {}", summary(&self.hits));
        grid.text(top, 0, &truncate(&header, width), Tone::Menu);
        for offset in 0..rows.saturating_sub(1) {
            let index = self.scroll + offset;
            if index >= self.nodes.len() {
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
            let text = node_text(&self.nodes[index], &self.hits, width.saturating_sub(1));
            grid.text(at, 0, &format!(" {text}"), tone);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::Grid;

    /// A hit on line `line` of the one file every test here searches.
    fn hit(line: usize) -> Hit {
        Hit {
            path: PathBuf::from("/tmp/notes.txt"),
            line,
            column: 0,
            text: format!("line {line}"),
            tab: None,
        }
    }

    /// The same, in another file, so a tree of two of them can be built.
    fn other(line: usize) -> Hit {
        Hit {
            path: PathBuf::from("/tmp/other.txt"),
            ..hit(line)
        }
    }

    fn list(count: usize) -> Results {
        let mut results = Results::new();
        results.set_hits((0..count).map(hit).collect());
        results
    }

    /// The panel's cells as text, one string per row.
    fn drawn(results: &mut Results, rows: usize, width: usize) -> Vec<String> {
        let mut grid = Grid::new(width, rows);
        results.draw(&mut grid, 0, rows, width);
        (0..rows)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn a_closed_list_takes_no_room_and_opens_on_a_search() {
        let mut results = Results::new();
        assert_eq!(results.screen_rows(20), 0);
        results.set_hits(vec![hit(1), hit(2)]);
        assert!(results.is_open());
        // A header, the file's own row, and the two lines under it.
        assert_eq!(results.screen_rows(20), 4);
    }

    #[test]
    fn the_header_counts_the_results_and_the_files() {
        let mut results = list(2);
        assert_eq!(drawn(&mut results, 5, 40)[0].trim(), "2 results in 1 file");
        // No hits is a sentence rather than a list of nothing.
        let mut empty = Results::new();
        empty.set_hits(Vec::new());
        assert_eq!(drawn(&mut empty, 5, 40)[0].trim(), "No results");
    }

    #[test]
    fn a_file_row_says_its_count_and_its_lines_are_indented_under_it() {
        let mut results = list(2);
        let rows = drawn(&mut results, 5, 40);
        assert_eq!(rows[1].trim_end(), " ▾ notes.txt (2 lines)");
        assert_eq!(rows[2].trim_end(), "   1: line 0");
        assert_eq!(rows[3].trim_end(), "   2: line 1");
    }

    #[test]
    fn two_files_make_two_branches_of_the_tree() {
        let mut results = Results::new();
        results.set_hits(vec![hit(0), other(4), hit(2)]);
        let rows = drawn(&mut results, 6, 40);
        assert_eq!(rows[0].trim(), "3 results in 2 files");
        assert_eq!(rows[1].trim_end(), " ▾ notes.txt (2 lines)");
        assert_eq!(rows[2].trim_end(), "   1: line 0");
        assert_eq!(rows[3].trim_end(), "   3: line 2");
        assert_eq!(rows[4].trim_end(), " ▾ other.txt (1 line)");
        assert_eq!(rows[5].trim_end(), "   5: line 4");
    }

    #[test]
    fn enter_on_a_file_row_folds_it_and_on_a_line_chooses_it() {
        let mut results = list(2);
        // The cursor starts on the file's own row, so the first `Enter` folds.
        assert_eq!(results.position(), 0, "a file row is not a match");
        assert_eq!(results.handle(Key::Enter), Step::Folded);
        let rows = drawn(&mut results, 5, 40);
        assert_eq!(rows[1].trim_end(), " ▸ notes.txt (2 lines)");
        assert_eq!(rows[2].trim_end(), "");
        // Unfolded again, and the line under it is a match to open.
        assert_eq!(results.handle(Key::Enter), Step::Folded);
        results.handle(Key::Down);
        assert_eq!(results.handle(Key::Enter), Step::Chosen(0));
        assert_eq!(results.position(), 1);
        assert_eq!(results.handle(Key::Escape), Step::Closed);
        assert!(!results.is_open());
        // The hits outlive the close, so the menu can bring the list back.
        assert_eq!(results.hits().len(), 2);
        assert!(results.reopen());
        assert!(results.is_open());
        // A space folds too, which is the key a reader's thumb finds.
        results.handle(Key::LineStart);
        assert_eq!(results.handle(Key::Char(' ')), Step::Folded);
        // With nothing to show there is nothing to reopen, and Enter on an empty
        // list is not a choice.
        let mut empty = Results::new();
        assert_eq!(empty.handle(Key::Enter), Step::No);
        empty.close();
        assert!(!empty.reopen());
    }

    #[test]
    fn the_list_never_takes_more_than_the_screen_can_spare() {
        let results = list(30);
        assert_eq!(results.screen_rows(4), 4, "a short screen gets four rows");
        assert_eq!(results.screen_rows(20), VISIBLE_ROWS + 1);
        // An empty list is its header and nothing else.
        let mut empty = Results::new();
        empty.set_hits(Vec::new());
        assert_eq!(empty.screen_rows(20), 1);
    }

    #[test]
    fn the_cursor_walks_the_tree_and_takes_a_page() {
        // Twenty lines in one file: the first row is the file and the rest are
        // its lines.
        let mut results = list(20);
        assert_eq!(results.handle(Key::Down), Step::Moved);
        assert_eq!(results.position(), 1, "the first line is the match");
        assert_eq!(results.handle(Key::Up), Step::Moved);
        assert_eq!(results.handle(Key::Up), Step::Moved);
        assert_eq!(results.position(), 0, "back on the file's own row");
        results.handle(Key::LineEnd);
        assert_eq!(results.position(), 20);
        results.handle(Key::Down);
        assert_eq!(results.position(), 20);
        results.handle(Key::LineStart);
        assert_eq!(results.position(), 0);
        assert_eq!(results.handle(Key::Char('j')), Step::No);
    }

    #[test]
    fn the_cursor_stays_on_screen_while_the_list_scrolls_under_it() {
        let mut results = list(20);
        // Eight rows show at once, so the ninth move scrolls by one.
        for _ in 0..VISIBLE_ROWS {
            results.handle(Key::Down);
        }
        assert_eq!(results.position(), VISIBLE_ROWS);
        assert_eq!(results.scroll, 1);
        results.handle(Key::LineEnd);
        assert_eq!(results.scroll, 21 - VISIBLE_ROWS);
        results.handle(Key::LineStart);
        assert_eq!(results.scroll, 0);
    }

    #[test]
    fn a_page_moves_by_what_the_screen_showed() {
        let mut results = list(30);
        // The frame is what says how tall the list is: three rows of lines.
        let mut grid = Grid::new(40, 4);
        results.draw(&mut grid, 0, 4, 40);
        results.handle(Key::PageDown);
        assert_eq!(results.position(), 3);
        results.handle(Key::PageDown);
        assert_eq!(results.position(), 6);
    }

    #[test]
    fn next_result_opens_the_fold_it_lands_in() {
        let mut results = Results::new();
        results.set_hits(vec![hit(0), other(1)]);
        // Fold the second file away, then walk to its line: the row has to come
        // back, or `Next Search Result` would open a document the list cannot
        // show the row of.
        assert!(results.toggle_fold(std::path::Path::new("/tmp/other.txt")));
        let rows = drawn(&mut results, 6, 40);
        assert_eq!(rows[3].trim_end(), " ▸ other.txt (1 line)");
        // Back to the first file's line, then forward past it.
        assert_eq!(results.advance(true), Some(0));
        results.reopen();
        assert_eq!(results.advance(true), Some(1));
        results.reopen();
        let rows = drawn(&mut results, 6, 40);
        assert_eq!(rows[3].trim_end(), " ▾ other.txt (1 line)");
        assert_eq!(rows[4].trim_end(), "   2: line 1");
        assert_eq!(results.position(), 2);
    }

    #[test]
    fn the_cursor_row_is_the_lit_one() {
        let mut results = list(3);
        results.handle(Key::Down);
        let rows = drawn(&mut results, 6, 30);
        let mut grid = Grid::new(30, 6);
        results.draw(&mut grid, 0, 6, 30);
        // Row one is the header and row two the file, so the lit row is the
        // first line under it.
        assert_eq!(grid.get(2, 5).tone, Tone::MenuHover);
        assert_eq!(grid.get(1, 5).tone, Tone::Menu);
        assert!(rows[2].starts_with("   1: line 0"), "{:?}", rows[2]);
    }

    #[test]
    fn a_long_line_is_cut_with_a_mark_rather_than_spilling() {
        let mut results = Results::new();
        results.set_hits(vec![Hit {
            text: "x".repeat(200),
            ..hit(0)
        }]);
        let rows = drawn(&mut results, 4, 20);
        assert_eq!(rows[2].chars().count(), 20);
        assert!(rows[2].contains('…'), "{:?}", rows[2]);
    }

    #[test]
    fn copy_takes_the_row_under_the_cursor_and_the_whole_tree() {
        let mut results = Results::new();
        results.set_hits(vec![hit(0), hit(1), other(7)]);
        // The cursor starts on the first file's row, which copies its name.
        assert_eq!(results.copy_current().as_deref(), Some("notes.txt"));
        results.handle(Key::Down);
        assert_eq!(
            results.copy_current().as_deref(),
            Some("notes.txt:1: line 0")
        );
        assert_eq!(
            results.copy_all(),
            "notes.txt\n  1: line 0\n  2: line 1\nother.txt\n  8: line 7"
        );
        // A folded branch is copied as it stands, which is what the reader is
        // looking at.
        assert!(results.toggle_fold(std::path::Path::new("/tmp/other.txt")));
        assert_eq!(
            results.copy_all(),
            "notes.txt\n  1: line 0\n  2: line 1\nother.txt"
        );
        // An empty list has nothing to copy and says so rather than pretending.
        let empty = Results::new();
        assert_eq!(empty.copy_current(), None);
    }

    #[test]
    fn narrowing_keeps_the_rows_that_match_and_says_how_many_are_left() {
        let mut results = Results::new();
        results.set_hits(vec![
            hit(0),
            Hit {
                text: "a needle here".to_string(),
                ..hit(1)
            },
            other(2),
        ]);
        let search = Search::new("needle", nn_core::SearchOptions::default()).expect("pattern");
        assert_eq!(results.narrow(&search), 1);
        let rows = drawn(&mut results, 5, 40);
        assert_eq!(rows[0].trim(), "1 result in 1 file");
        assert_eq!(rows[1].trim_end(), " ▾ notes.txt (1 line)");
        assert_eq!(rows[2].trim_end(), "   2: a needle here");
        assert_eq!(rows[3].trim_end(), "");
    }
}
