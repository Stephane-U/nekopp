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

//! The file browser's decisions: what a folder lists, which rows are marked,
//! and what Enter does with them.
//!
//! The window had this first, in a widget that also shapes glyphs and pushes
//! quads. The terminal needs the same answers -- the same order, the same
//! parent row, the same filter, the same marks -- and two copies of that would
//! drift at the first change to either. So the answers live here, over plain
//! data, and each front-end keeps only what it draws.
//!
//! Nothing here touches a screen: [`State`] reads the disk, remembers where the
//! cursor is, and hands back paths. What a path then means -- a tab, a folder,
//! both -- is the caller's decision, and it is the one thing the two front-ends
//! are allowed to answer differently.

use std::path::{Path, PathBuf};

use nn_core::UdlSet;

use crate::filetype::FileType;

/// The row that walks up a folder, as it is written.
///
/// Spelled once, because three places test for it: the listing that puts it
/// first, the marks that skip it, and Enter that goes up rather than opening.
pub const PARENT: &str = "..";

/// One line of the listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The file name, or [`PARENT`] for the folder above.
    pub name: String,
    /// Whether the entry is a directory.
    pub is_dir: bool,
}

impl Entry {
    /// The text drawn for this entry.
    ///
    /// Directories carry a trailing slash so they are distinguishable without a
    /// second colour: the window's font is monospace and its list is one text
    /// area, and the terminal has one ink per cell, so a glyph is cheaper than
    /// a per-row style on both.
    pub fn label(&self) -> String {
        if self.is_dir {
            format!("{}/", self.name)
        } else {
            self.name.clone()
        }
    }
}

/// A folder's listing, the cursor in it, and the rows marked for opening.
pub struct State {
    /// The directory being listed.
    dir: PathBuf,
    /// The visible entries, parent first, then directories, then files.
    entries: Vec<Entry>,
    /// Why the directory could not be read, if it could not.
    error: Option<String>,
    /// The filter, which doubles as a path field for an absolute path.
    filter: String,
    /// The highlighted index.
    selected: usize,
    /// The rows marked for opening, as indices into `entries`, in the order
    /// they were marked.
    ///
    /// Indices rather than paths, because a mark is a statement about a row on
    /// screen. Every filter keystroke and every directory change rebuilds the
    /// listing, and [`State::refresh`] drops the marks with it: an index that
    /// outlived its listing would open whatever now sits at that number.
    ///
    /// Ordered rather than sorted, because the order is what the editor opens
    /// them in: the last row marked becomes the last document opened, and the
    /// last document opened is the one left in front. A set would answer in row
    /// order, so a user who marked the top row last would be shown the bottom
    /// one.
    marked: Vec<usize>,
    /// The row a range mark measures from.
    anchor: usize,
    /// The first visible index, so a long list can scroll.
    ///
    /// How many rows fit is the one thing only a front-end knows -- eighteen in
    /// the window, the height of a box in the terminal -- so it is passed to
    /// [`State::reveal`] rather than stored.
    scroll: usize,
    /// The type the listing is narrowed to, `All files` by default.
    kind: FileType,
    /// The language table a row is asked whether a file belongs to it.
    langs: UdlSet,
    /// How many rows fit on screen, as the front-end drawing the list last said.
    ///
    /// How many that is belongs to the drawing side -- eighteen in the window,
    /// the height of a box in the terminal -- so it is told to [`State::reveal`]
    /// rather than computed, and remembered here so that a listing rebuilt
    /// between two frames still scrolls to its cursor rather than to the top.
    visible: usize,
}

impl State {
    /// A browser on `dir`, with nothing read yet.
    pub fn new(dir: PathBuf) -> Self {
        State {
            dir,
            entries: Vec::new(),
            error: None,
            filter: String::new(),
            selected: 0,
            marked: Vec::new(),
            anchor: 0,
            scroll: 0,
            kind: FileType::any(),
            langs: UdlSet::new(),
            visible: 0,
        }
    }

    /// Reads `dir`, or the nearest folder above it, and clears the filter.
    ///
    /// Clearing the filter is `open`'s own decision: it is what the user asked
    /// to look at, not a search they left behind in the last dialog.
    pub fn open(&mut self, dir: &Path) {
        self.dir = if dir.is_dir() {
            dir.to_path_buf()
        } else {
            dir.parent().map(|p| p.to_path_buf()).unwrap_or_default()
        };
        self.filter.clear();
        self.selected = 0;
        self.scroll = 0;
        self.refresh();
    }

    /// The directory being listed.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The visible entries.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Why the directory could not be read, if it could not.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The filter text.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// The highlighted index.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The highlighted entry.
    pub fn selected_entry(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    /// The first visible index.
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// Whether the row at `index` is marked for opening.
    pub fn is_marked(&self, index: usize) -> bool {
        self.marked.contains(&index)
    }

    /// How many rows are marked.
    pub fn marked_count(&self) -> usize {
        self.marked.len()
    }

    /// The marked rows, in the order they were marked.
    pub fn marked(&self) -> &[usize] {
        &self.marked
    }

    /// The type the listing is narrowed to.
    pub fn kind(&self) -> &FileType {
        &self.kind
    }

    /// Narrows the listing to `kind` and re-reads it.
    ///
    /// The cursor keeps its number rather than jumping to the first answer,
    /// because a dialog that opens on a narrower type is still a dialog that
    /// opens at the top of the list. [`State::first_match`] is the other half,
    /// for a user who chose the type while looking at the list.
    pub fn set_kind(&mut self, kind: FileType) {
        self.kind = kind;
        self.refresh();
    }

    /// Puts the highlight on the first entry that is not the parent.
    ///
    /// Typing a filter or choosing a type is a search, and the answer is never
    /// `..`: leaving the highlight there means Enter walks up the tree instead
    /// of opening the one thing the search matched.
    pub fn first_match(&mut self) {
        self.select_first_match();
    }

    /// The language table a type row is asked about a file name.
    ///
    /// Set when the dialog opens, because the table holds user-defined
    /// languages and those can be re-read while the editor is running.
    pub fn set_langs(&mut self, langs: &UdlSet) {
        self.langs = langs.clone();
    }

    /// Replaces the filter and re-reads the listing.
    ///
    /// The window's field owns its own caret, so it hands the whole string over
    /// rather than a keypress; the terminal appends a character at a time
    /// through [`State::insert_char`]. Both end here, which is what keeps the
    /// two listings the same list.
    pub fn set_filter(&mut self, filter: &str) {
        self.filter.clear();
        self.filter.push_str(filter);
        self.refresh();
        self.select_first_match();
    }

    /// Inserts a character into the filter and re-reads the listing.
    pub fn insert_char(&mut self, c: char) {
        self.filter.push(c);
        self.refresh();
        self.select_first_match();
    }

    /// Deletes the character before the filter's end and re-reads the listing.
    pub fn backspace(&mut self) {
        self.filter.pop();
        self.refresh();
        self.select_first_match();
    }

    /// Reads the directory into the listing.
    ///
    /// A directory that cannot be read is not an error the caller has to handle:
    /// the message goes in the list, where the user is already looking.
    ///
    /// The marks do not survive: a rebuilt listing is a different set of rows, so
    /// an index that outlived it would open whatever now sits at that number.
    pub fn refresh(&mut self) {
        self.entries.clear();
        self.error = None;
        // A filter that starts with a dot is asking for the hidden files, which
        // is the only way to reach them without a separate toggle.
        let show_hidden = self.filter.starts_with('.');
        let filter = self.filter.to_lowercase();
        let mut dirs: Vec<String> = Vec::new();
        let mut files: Vec<String> = Vec::new();
        match std::fs::read_dir(&self.dir) {
            Ok(read) => {
                for entry in read.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') && !show_hidden {
                        continue;
                    }
                    if !filter.is_empty() && !name.to_lowercase().contains(&filter) {
                        continue;
                    }
                    let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    if is_dir {
                        // A directory is never filtered out by the type: the file
                        // the dialog is looking for is usually further down, and a
                        // list that hid every way of getting there would be a
                        // filter with no answer.
                        dirs.push(name);
                    } else if self.kind.matches(&self.langs, &name) {
                        files.push(name);
                    }
                }
            }
            Err(err) => self.error = Some(err.to_string()),
        }
        dirs.sort_by_key(|name| name.to_lowercase());
        files.sort_by_key(|name| name.to_lowercase());
        // The parent is a navigation affordance rather than a file, so it is
        // never filtered out: a filter that matches nothing still has to leave a
        // way back up.
        if self.dir.parent().is_some() {
            self.entries.push(Entry {
                name: PARENT.to_string(),
                is_dir: true,
            });
        }
        self.entries.extend(dirs.into_iter().map(|name| Entry {
            name,
            is_dir: true,
        }));
        self.entries.extend(files.into_iter().map(|name| Entry {
            name,
            is_dir: false,
        }));
        self.selected = self.selected.min(self.entries.len().saturating_sub(1));
        // Nothing survives a rebuilt listing but the cursor.
        self.select_only(self.selected);
        self.reveal(self.visible);
    }

    /// Reads `path` and clears the filter.
    pub fn set_dir(&mut self, path: PathBuf) {
        self.dir = path;
        self.filter.clear();
        self.selected = 0;
        self.scroll = 0;
        self.refresh();
    }

    /// Says how many rows the front-end has room for, without moving anything.
    ///
    /// Called by the drawing side when its box changes size -- a terminal
    /// resized under the dialog, a window whose density changed -- so that the
    /// next move scrolls against the room there is now.
    pub fn set_visible(&mut self, visible: usize) {
        self.visible = visible;
    }

    /// Moves the highlight by `delta`, clamping at both ends and scrolling to
    /// keep it on screen.
    ///
    /// Clamping rather than wrapping, for the same reason the preferences list
    /// clamps: a list with a first and a last row should stop at them.
    pub fn move_selection(&mut self, delta: isize) {
        let last = self.entries.len().saturating_sub(1) as isize;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
        self.select_only(self.selected);
        self.reveal(self.visible);
    }

    /// Moves the highlight by `delta` and keeps every mark.
    ///
    /// The keyboard's move, as against [`State::move_selection`]'s pointer one:
    /// a click in the window names one row, so a mark on another is a statement
    /// the click contradicts, while an arrow key in a terminal is only where
    /// the cursor stands. Without this a `Space` and a `Down` would undo each
    /// other, and a list with no pointer would have no way to mark six files.
    pub fn advance(&mut self, delta: isize) {
        let last = self.entries.len().saturating_sub(1) as isize;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
        self.reveal(self.visible);
    }

    /// Highlights `index`, for a click.
    pub fn set_selected(&mut self, index: usize) {
        if index < self.entries.len() {
            self.selected = index;
            self.select_only(index);
            self.reveal(self.visible);
        }
    }

    /// Marks `index`, or unmarks it when it is already marked, and leaves the
    /// cursor on it.
    ///
    /// Unmarking is the half that makes a mistake recoverable without closing
    /// the dialog, which is the same reason every file manager toggles.
    pub fn toggle_mark(&mut self, index: usize) {
        if index >= self.entries.len() || self.is_parent(index) {
            return;
        }
        if let Some(at) = self.marked.iter().position(|row| *row == index) {
            self.marked.remove(at);
        } else {
            self.marked.push(index);
        }
        self.selected = index;
        self.anchor = index;
        self.reveal(self.visible);
    }

    /// Marks every row between the anchor and `index`.
    ///
    /// The anchor is the row of the last mark, so repeated range marks grow one
    /// range rather than accumulating ranges nobody asked for. `extend` keeps
    /// what is already marked; a plain one replaces the selection.
    pub fn mark_range(&mut self, index: usize, extend: bool) {
        if index >= self.entries.len() {
            return;
        }
        if !extend {
            self.marked.clear();
        }
        let (low, high) = if self.anchor <= index {
            (self.anchor, index)
        } else {
            (index, self.anchor)
        };
        for row in low..=high {
            if !self.is_parent(row) && !self.marked.contains(&row) {
                self.marked.push(row);
            }
        }
        self.selected = index;
        self.reveal(self.visible);
    }

    /// Marks every file in the listing.
    ///
    /// Directories and the parent row are left alone: a mark says "open this",
    /// and there is nothing in a directory to open.
    pub fn mark_all(&mut self) {
        self.marked = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.is_dir)
            .map(|(index, _)| index)
            .collect();
    }

    /// Makes `index` the whole selection.
    ///
    /// Every way of moving the cursor goes through here, because the row under
    /// the cursor is what an arrow key selects: a highlight the user moved away
    /// from is not something to open, and a mark is how the selection grows past
    /// it.
    ///
    /// The parent row selects nothing: it is navigation, and a highlighted row
    /// means "this will open".
    fn select_only(&mut self, index: usize) {
        self.marked.clear();
        if index < self.entries.len() && !self.is_parent(index) {
            self.marked.push(index);
        }
        self.anchor = index;
    }

    /// Whether `index` is the parent row, which is a way out rather than a file.
    fn is_parent(&self, index: usize) -> bool {
        self.entries
            .get(index)
            .is_some_and(|entry| entry.name == PARENT)
    }

    /// Scrolls the minimum amount that puts the selection back on screen.
    ///
    /// `visible` is how many rows fit, which only the drawing front-end knows;
    /// the answer is kept so that a listing rebuilt between two frames still
    /// scrolls to its cursor rather than to the top.
    pub fn reveal(&mut self, visible: usize) {
        self.visible = visible;
        self.clamp_scroll();
    }

    /// Keeps the first visible row one that has rows after it.
    fn clamp_scroll(&mut self) {
        let visible = self.visible;
        if visible == 0 {
            return;
        }
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
    }

    /// Goes up one directory, highlighting the one just left.
    ///
    /// Landing on the directory you came out of is what every file manager does,
    /// and it is the difference between walking back up a tree and hunting for
    /// your place at each step.
    pub fn up(&mut self) {
        let Some(parent) = self.dir.parent().map(|p| p.to_path_buf()) else {
            return;
        };
        let came_from = self.dir.file_name().map(|n| n.to_string_lossy().to_string());
        self.dir = parent;
        self.filter.clear();
        self.refresh();
        if let Some(name) = came_from {
            if let Some(index) = self.entries.iter().position(|entry| entry.name == name) {
                self.selected = index;
                self.select_only(index);
                self.reveal(self.visible);
            }
        }
    }

    /// Acts on the highlighted entry.
    ///
    /// Returns the files to open. That is one path for the ordinary case -- the
    /// highlighted file -- and every marked path when rows are marked, because a
    /// mark is the user naming the files they mean. A directory is descended
    /// into and [`PARENT`] goes up rather than being returned, so a navigation
    /// answers with an empty list: the browser has already done the moving.
    ///
    /// A typed absolute path wins over the list, so a user who knows where they
    /// are going does not have to walk there.
    pub fn enter(&mut self) -> Vec<PathBuf> {
        let typed = self.filter.trim().to_string();
        if !typed.is_empty() {
            let path = PathBuf::from(&typed);
            if path.is_absolute() && path.is_file() {
                return vec![path];
            }
        }
        // The selection is what opens. It normally holds the cursor row too, so
        // this is the ordinary case rather than a special one; a directory in it
        // is dropped, because there is nothing in one to open. When it holds no
        // file at all -- it is empty, or it is one directory -- the cursor below
        // decides, and that is what descends, walks up, or opens the row it is
        // sitting on.
        if !self.marked.is_empty() {
            let paths: Vec<PathBuf> = self
                .marked
                .iter()
                .filter_map(|index| self.entries.get(*index))
                .filter(|entry| !entry.is_dir)
                .map(|entry| self.dir.join(&entry.name))
                .collect();
            if !paths.is_empty() {
                return paths;
            }
        }
        let Some(entry) = self.entries.get(self.selected).cloned() else {
            return Vec::new();
        };
        // `..` goes through `up` rather than `dir.join("..")`: joining leaves
        // the path unnormalised, so the next `parent()` would walk back into the
        // directory just left.
        if entry.name == PARENT {
            self.up();
            return Vec::new();
        }
        let path = self.dir.join(&entry.name);
        if entry.is_dir {
            self.set_dir(path);
            Vec::new()
        } else {
            vec![path]
        }
    }

    /// Puts the highlight on the first entry that is not the parent.
    ///
    /// Typing a filter is a search, and the answer is never `..`: leaving the
    /// highlight there means Enter walks up the tree instead of opening the one
    /// thing the filter matched.
    fn select_first_match(&mut self) {
        self.selected = self
            .entries
            .iter()
            .position(|entry| entry.name != PARENT)
            .unwrap_or(0);
        self.select_only(self.selected);
        self.scroll = 0;
        self.reveal(self.visible);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the test's own, with one file under it and one hidden.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nn-browse-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).expect("mkdir");
        std::fs::create_dir_all(dir.join("alpha")).expect("mkdir");
        std::fs::write(dir.join("zeta.txt"), "z").expect("write");
        std::fs::write(dir.join("Beta.txt"), "b").expect("write");
        std::fs::write(dir.join(".hidden"), "h").expect("write");
        dir
    }

    fn names(state: &State) -> Vec<String> {
        state
            .entries()
            .iter()
            .map(|entry| entry.label())
            .collect()
    }

    #[test]
    fn the_listing_is_the_parent_then_folders_then_files_ignoring_case() {
        let dir = folder("order");
        let mut state = State::new(dir.clone());
        state.open(&dir);
        assert_eq!(
            names(&state),
            vec!["../", "alpha/", "sub/", "Beta.txt", "zeta.txt"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_filter_is_a_search_that_never_hides_the_way_up() {
        let dir = folder("filter");
        let mut state = State::new(dir.clone());
        state.open(&dir);
        state.set_filter("et");
        // The name filter is a search, and `..` is not an answer: the way back
        // up is never hidden, so a filter that matches nothing still has one.
        assert_eq!(names(&state), vec!["../", "Beta.txt", "zeta.txt"]);
        // And the cursor lands on the first answer rather than on `..`.
        assert_eq!(state.selected_entry().expect("a row").name, "Beta.txt");
        // A filter that starts with a dot asks for the hidden files.
        state.set_filter(".hid");
        assert_eq!(names(&state), vec!["../", ".hidden"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn typing_narrows_the_list_and_backspace_widens_it_again() {
        let dir = folder("typing");
        let mut state = State::new(dir.clone());
        state.open(&dir);
        for ch in "zeta".chars() {
            state.insert_char(ch);
        }
        assert_eq!(state.filter(), "zeta");
        assert_eq!(names(&state), vec!["../", "zeta.txt"]);
        state.backspace();
        assert_eq!(state.filter(), "zet");
        assert_eq!(names(&state), vec!["../", "zeta.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_walks_into_a_folder_and_up_out_of_it() {
        let dir = folder("walk");
        let mut state = State::new(dir.clone());
        state.open(&dir);
        state.set_selected(1);
        // `alpha` first, then its own parent row takes the way back.
        assert!(state.enter().is_empty());
        assert_eq!(state.dir(), dir.join("alpha"));
        let rows = names(&state);
        assert_eq!(rows.first().map(String::as_str), Some("../"));
        assert!(state.enter().is_empty());
        assert_eq!(state.dir(), dir);
        // The folder just left is under the cursor again.
        assert_eq!(state.selected_entry().expect("a row").name, "alpha");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_opens_the_marked_files_in_the_order_they_were_marked() {
        let dir = folder("marks");
        let mut state = State::new(dir.clone());
        state.open(&dir);
        let zeta = state
            .entries()
            .iter()
            .position(|entry| entry.name == "zeta.txt")
            .expect("a row");
        let beta = state
            .entries()
            .iter()
            .position(|entry| entry.name == "Beta.txt")
            .expect("a row");
        state.toggle_mark(zeta);
        state.toggle_mark(beta);
        assert_eq!(state.marked_count(), 2);
        // The last row marked is the last one opened.
        assert_eq!(state.enter(), vec![dir.join("zeta.txt"), dir.join("Beta.txt")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_parent_row_is_never_marked() {
        let dir = folder("parent");
        let mut state = State::new(dir.clone());
        state.open(&dir);
        state.toggle_mark(0);
        assert_eq!(state.marked_count(), 0);
        state.mark_all();
        assert!(!state.is_marked(0));
        assert_eq!(state.marked_count(), 2, "the two files, not the folders");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_typed_absolute_path_wins_over_the_list() {
        let dir = folder("absolute");
        let mut state = State::new(dir.clone());
        state.open(&dir);
        let typed = dir.join("Beta.txt");
        state.set_filter(&typed.display().to_string());
        assert_eq!(state.enter(), vec![typed]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_that_cannot_be_read_says_so_in_the_list() {
        let dir = folder("missing");
        let mut state = State::new(dir.clone());
        state.open(&dir);
        let gone = dir.join("nowhere");
        state.set_dir(gone);
        assert!(state.error().is_some(), "no message");
        assert_eq!(names(&state), vec!["../"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
