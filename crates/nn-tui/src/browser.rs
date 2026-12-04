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

//! The file browser, as the terminal draws it.
//!
//! `Open` used to ask for a path to be typed blind, which is fine for a reader
//! who knows where the file is and useless for one who does not. The window had
//! the same problem and answered it with a modal list of the folder; this is
//! that list in cells.
//!
//! The answers -- what the folder holds, in what order, which rows are marked,
//! what `Enter` does with them -- are `nn_shared::browse`, the same ones the
//! window uses, so the two lists cannot drift. What is here is only what a
//! terminal adds: a box, a row of cells per entry, and the keys.
//!
//! One box serves both questions. `Open` walks to a file; *Folder as
//! Workspace* walks to a folder, so `Enter` there names the folder instead of
//! walking into it -- the same list with the one key answered differently,
//! which is why the mode is a field rather than a second widget.

use std::path::{Path, PathBuf};

use nn_shared::browse::{State, PARENT};

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::{draw_frame, Grid};

/// The caption of the box, and what its rows mean.
const TITLE_FILES: &str = " Open File ";
const TITLE_FOLDER: &str = " Folder as Workspace ";
/// The Run field's `...`: the same list, asked which program to run.
const TITLE_PROGRAM: &str = " Program to Run ";
/// The widest the box gets: a path and a name, without covering the screen.
const MAX_WIDTH: usize = 72;
/// The narrowest, so a frame still fits round a name.
const MIN_WIDTH: usize = 24;
/// The most rows the box asks for. The screen may give fewer.
const MAX_VISIBLE: usize = 18;
/// What the bottom line says when nothing is typed.
const HINT_FILES: &str = "Enter opens  Space marks  Esc closes";
const HINT_FOLDER: &str = "Enter chooses the folder  Esc closes";
/// The program job takes one file rather than a set, so there is no marking.
const HINT_PROGRAM: &str = "Enter picks the program  Esc closes";

/// Which of the two questions the box was opened to answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// Pick files to open as tabs.
    Files,
    /// Pick a folder to show as the workspace tree.
    Folder,
    /// Pick the program the Run field's command line starts with.
    Program,
}

/// What a key did to the box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Not one of the box's keys.
    Passed,
    /// The listing or the cursor moved; the screen has to be drawn again.
    Moved,
    /// The key was the box's, and it changed nothing worth a redraw.
    No,
    /// `Enter` on one or more files: these are to be opened.
    Open(Vec<PathBuf>),
    /// `Enter` in the program job: this is the file the Run field was asking
    /// for, and the box has closed itself.
    Program(PathBuf),
    /// `Enter` in the folder job: this folder is to be shown.
    Folder(PathBuf),
    /// `Escape` on an empty filter: the box is to go away.
    Closed,
}

/// The floating list of a folder's contents.
pub struct Browser {
    open: bool,
    job: Job,
    /// The listing, the cursor in it and the marks, shared with the window.
    state: State,
    /// The rows the last frame had room for.
    visible: usize,
}

impl Browser {
    /// A closed browser, listing nothing.
    pub fn new() -> Self {
        Browser {
            open: false,
            job: Job::Files,
            state: State::new(std::env::current_dir().unwrap_or_default()),
            visible: MAX_VISIBLE,
        }
    }

    /// Whether the box is on screen.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The folder being listed.
    pub fn dir(&self) -> &Path {
        self.state.dir()
    }

    /// What the box is asking for, as the caption says it.
    pub fn caption(&self) -> &'static str {
        match self.job {
            Job::Files => TITLE_FILES,
            Job::Folder => TITLE_FOLDER,
            Job::Program => TITLE_PROGRAM,
        }
    }


    /// Opens the box on `dir`, to pick files.
    pub fn open_files(&mut self, dir: &Path) {
        self.open(Job::Files, dir);
    }

    /// Opens the box on `dir`, to pick a folder.
    pub fn open_folder(&mut self, dir: &Path) {
        self.open(Job::Folder, dir);
    }

    /// Opens the box on `dir`, to pick the program the Run field will start.
    ///
    /// The same listing as `File > Open`, because there is no desktop file
    /// chooser to borrow and a folder is how a path is found in this editor: the
    /// difference is only what `Enter` answers.
    pub fn open_program(&mut self, dir: &Path) {
        self.open(Job::Program, dir);
    }

    /// Opens the box on `dir`, or on the nearest folder above it.
    fn open(&mut self, job: Job, dir: &Path) {
        self.job = job;
        self.state.open(dir);
        self.open = true;
    }

    /// Puts the box away.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Handles one key.
    ///
    /// The keys are the window's, as far as a terminal can carry them: the
    /// arrows walk, typing filters, `Enter` opens, `Space` marks and moves on
    /// as every file manager's does, `Ctrl+A` marks every file, and `Backspace`
    /// goes up a folder when there is no filter to take back.
    ///
    /// `Escape` takes the filter back before it closes anything, which is this
    /// shell's rule everywhere a box has a filter: a reader who typed two
    /// letters and wants the whole list again should not have to reopen it.
    pub fn handle(&mut self, key: Key) -> Step {
        if !self.open {
            return Step::Passed;
        }
        match key {
            Key::Up => self.step(-1),
            Key::Down => self.step(1),
            Key::PageUp => self.step(-(self.visible.max(1) as isize)),
            Key::PageDown => self.step(self.visible.max(1) as isize),
            Key::LineStart => self.to(0),
            Key::LineEnd => self.to(usize::MAX),
            Key::Ctrl('a') => {
                self.state.mark_all();
                Step::Moved
            }
            // A mark is the gesture of a file manager rather than of a text
            // box, so the cursor moves on: marking six files in a row is one
            // held `Space`, not six presses and six `Down`s.
            Key::Char(' ') => {
                let row = self.state.selected();
                self.state.toggle_mark(row);
                self.state.advance(1);
                Step::Moved
            }
            Key::Enter => self.enter(),
            Key::Backspace => {
                if self.state.filter().is_empty() {
                    self.state.up();
                } else {
                    self.state.backspace();
                }
                Step::Moved
            }
            Key::Escape => {
                if !self.state.filter().is_empty() {
                    self.state.set_filter("");
                    return Step::Moved;
                }
                self.close();
                Step::Closed
            }
            Key::Char(ch) if !ch.is_control() => {
                self.state.insert_char(ch);
                Step::Moved
            }
            _ => Step::Passed,
        }
    }

    /// Acts on the row under the cursor.
    fn enter(&mut self) -> Step {
        if self.job == Job::Program {
            // A file, and only a file: a folder is walked into, which is what
            // `state.enter` already does, and the box stays up so the reader can
            // keep walking rather than having to open it again.
            let paths = self.state.enter();
            if paths.is_empty() {
                return Step::Moved;
            }
            self.close();
            // One program, not a set: the field takes one word, so the first row
            // of a marked group is the one the line gets.
            return Step::Program(paths[0].clone());
        }
        if self.job == Job::Folder {
            // A folder named outright wins over the list, as a file does in the
            // other job: a reader who knows where the folder is should not have
            // to walk to it. What is *not* a folder is still handed back, so the
            // shell refuses it in words rather than the box swallowing the key.
            let typed = PathBuf::from(self.state.filter().trim());
            if !self.state.filter().trim().is_empty() && typed.is_absolute() {
                return Step::Folder(typed);
            }
            let Some(entry) = self.state.selected_entry().cloned() else {
                return Step::No;
            };
            if entry.name == PARENT {
                self.state.up();
                return Step::Moved;
            }
            if entry.is_dir {
                return Step::Folder(self.state.dir().join(&entry.name));
            }
            // A file is not a folder: the box stays, and the reader sees the
            // row lit where they pressed.
            return Step::No;
        }
        let paths = self.state.enter();
        if paths.is_empty() {
            // The answer was moving: into a folder, or up out of one.
            Step::Moved
        } else {
            self.close();
            Step::Open(paths)
        }
    }

    /// Moves the cursor by `delta` rows, keeping the marks.
    fn step(&mut self, delta: isize) -> Step {
        if self.state.entries().is_empty() {
            return Step::No;
        }
        self.state.advance(delta);
        Step::Moved
    }

    /// Puts the cursor on `index`, clamped to the listing, keeping the marks.
    fn to(&mut self, index: usize) -> Step {
        if self.state.entries().is_empty() {
            return Step::No;
        }
        let at = self.state.selected() as isize;
        let last = self.state.entries().len().saturating_sub(1);
        let wanted = index.min(last) as isize;
        self.step(wanted - at)
    }

    /// How many rows the box shows, given the screen it has to fit on.
    fn rows_for(height: usize) -> usize {
        // A frame, the path, the bottom line, and one row of air above and
        // below the box.
        height.saturating_sub(6).clamp(1, MAX_VISIBLE)
    }

    /// Draws the box over whatever is on the grid.
    pub fn draw(&mut self, grid: &mut Grid) {
        if !self.open {
            return;
        }
        let width = (grid.width().saturating_sub(4)).clamp(MIN_WIDTH, MAX_WIDTH).min(grid.width());
        let visible = Self::rows_for(grid.height());
        // The frame the box is drawn in is the only thing that knows what the
        // screen had room for, so it is also the thing that tells the listing
        // how many rows a page is worth.
        self.visible = visible;
        self.state.set_visible(visible);
        self.state.reveal(visible);
        let height = visible + 4;
        if grid.width() < width || grid.height() < height {
            return;
        }
        let left = (grid.width() - width) / 2;
        let top = (grid.height() - height) / 2;
        draw_frame(grid, left, top, width, height);
        let caption: String = self.caption().chars().take(width - 2).collect();
        grid.text(top, left + 1, &caption, Tone::MenuHover);

        // The folder, on the row under the frame.
        let room = width - 4;
        let path: String = self.dir().display().to_string().chars().take(room).collect();
        for column in left + 1..left + width - 1 {
            grid.put(top + 1, column, ' ', Tone::Menu);
        }
        grid.text(top + 1, left + 2, &path, Tone::Menu);

        // The rows: a mark, then the name, the cursor's own tone over it.
        let scroll = self.state.scroll();
        for offset in 0..visible {
            let row = top + 2 + offset;
            for column in left + 1..left + width - 1 {
                grid.put(row, column, ' ', Tone::Menu);
            }
            let index = scroll + offset;
            let Some(entry) = self.state.entries().get(index) else {
                continue;
            };
            let tone = if index == self.state.selected() {
                Tone::MenuHover
            } else if self.state.is_marked(index) {
                Tone::Selection
            } else {
                Tone::Menu
            };
            let mark = if self.state.is_marked(index) { '*' } else { ' ' };
            grid.put(row, left + 2, mark, tone);
            let label: String = entry.label().chars().take(room - 2).collect();
            grid.text(row, left + 4, &label, tone);
        }

        // The bottom line: the filter while there is one, and what the keys do
        // while there is not. One line with two uses, because a box of a
        // terminal has no room for a second.
        let line = top + 3 + visible;
        for column in left + 1..left + width - 1 {
            grid.put(line, column, ' ', Tone::Menu);
        }
        if self.state.filter().is_empty() {
            let hint = match self.job {
                Job::Files => HINT_FILES,
                Job::Folder => HINT_FOLDER,
                Job::Program => HINT_PROGRAM,
            };
            let hint: String = hint.chars().take(room).collect();
            grid.text(line, left + 2, &hint, Tone::Menu);
        } else {
            let text = format!("Filter: {}", self.state.filter());
            let text: String = text.chars().take(room).collect();
            grid.text(line, left + 2, &text, Tone::Menu);
        }
        if let Some(error) = self.state.error() {
            let text: String = error.chars().take(room).collect();
            grid.text(top + 1, left + 2, &text, Tone::Alert);
        }
    }
}

impl Default for Browser {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with one file under it and two files in it, of the test's own.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nn-browser-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).expect("mkdir");
        std::fs::write(dir.join("one.txt"), "one\n").expect("write");
        std::fs::write(dir.join("two.txt"), "two\n").expect("write");
        dir
    }

    /// The box's cells as text, one string per row.
    fn drawn(browser: &mut Browser, width: usize, height: usize) -> Vec<String> {
        let mut grid = Grid::new(width, height);
        browser.draw(&mut grid);
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn the_box_lists_the_folder_with_the_parent_first() {
        let dir = folder("listing");
        let mut browser = Browser::new();
        browser.open_files(&dir);
        let rows = drawn(&mut browser, 60, 14);
        let text = rows.join("\n");
        assert!(text.contains("Open File"), "{text}");
        assert!(text.contains("../"), "{text}");
        assert!(text.contains("sub/"), "{text}");
        assert!(text.contains("one.txt"), "{text}");
        // The folder's own path stands on the row under the caption.
        assert!(rows[2].contains("nn-browser-"), "{rows:?}");
        // And the bottom line says what the keys do while nothing is typed.
        assert!(text.contains("Enter opens"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_opens_the_file_under_the_cursor() {
        let dir = folder("enter");
        let mut browser = Browser::new();
        browser.open_files(&dir);
        // `..`, `sub`, `one.txt`: two downs from the parent row.
        browser.handle(Key::Down);
        browser.handle(Key::Down);
        assert_eq!(
            browser.handle(Key::Enter),
            Step::Open(vec![dir.join("one.txt")])
        );
        assert!(!browser.is_open(), "the box stayed up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn space_marks_a_row_and_moves_on_so_a_run_of_marks_is_one_held_key() {
        let dir = folder("marks");
        let mut browser = Browser::new();
        browser.open_files(&dir);
        browser.handle(Key::Down);
        browser.handle(Key::Down);
        browser.handle(Key::Char(' '));
        // The cursor moved on by itself, so the next press marks the next row.
        let rows = drawn(&mut browser, 60, 14);
        let text = rows.join("\n");
        assert!(text.contains("* one.txt"), "{text}");
        browser.handle(Key::Char(' '));
        let rows = drawn(&mut browser, 60, 14);
        let text = rows.join("\n");
        assert!(text.contains("* two.txt"), "{text}");
        // Both open, in the order they were marked.
        assert_eq!(
            browser.handle(Key::Enter),
            Step::Open(vec![dir.join("one.txt"), dir.join("two.txt")])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn typing_narrows_the_list_and_escape_takes_the_filter_back_first() {
        let dir = folder("filter");
        let mut browser = Browser::new();
        browser.open_files(&dir);
        for ch in "two".chars() {
            browser.handle(Key::Char(ch));
        }
        let rows = drawn(&mut browser, 60, 14);
        let text = rows.join("\n");
        assert!(text.contains("Filter: two"), "{text}");
        assert!(text.contains("two.txt"), "{text}");
        assert!(!text.contains("one.txt"), "{text}");
        // The first `Escape` is the filter's, and the second is the box's.
        assert_eq!(browser.handle(Key::Escape), Step::Moved);
        assert!(browser.is_open(), "the box closed on the first press");
        let rows = drawn(&mut browser, 60, 14);
        assert!(rows.join("\n").contains("one.txt"), "{rows:?}");
        assert_eq!(browser.handle(Key::Escape), Step::Closed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_program_job_answers_with_one_file_and_walks_into_a_folder() {
        let dir = folder("program");
        let mut browser = Browser::new();
        browser.open_program(&dir);
        // The caption says which question is being asked, and the hint says what
        // `Enter` will do, because the two jobs answer `Enter` differently.
        let rows = drawn(&mut browser, 60, 14);
        let text = rows.join("\n");
        assert!(text.contains("Program to Run"), "{text}");
        assert!(text.contains("Enter picks the program"), "{text}");
        // A folder is walked into, and the box stays up for the walk.
        browser.handle(Key::Down);
        assert_eq!(browser.handle(Key::Enter), Step::Moved);
        assert!(browser.is_open());
        assert_eq!(browser.dir(), dir.join("sub"));
        assert_eq!(browser.handle(Key::Escape), Step::Closed);
        // The file itself is the answer, and one path rather than a set: the Run
        // field takes one program.
        browser.open_program(&dir);
        browser.handle(Key::Down);
        browser.handle(Key::Down);
        assert_eq!(
            browser.handle(Key::Enter),
            Step::Program(dir.join("one.txt"))
        );
        assert!(!browser.is_open(), "the box stayed up over its answer");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backspace_goes_up_a_folder_when_there_is_no_filter_to_take_back() {
        let dir = folder("walk");
        let mut browser = Browser::new();
        browser.open_files(&dir);
        browser.handle(Key::Down);
        browser.handle(Key::Enter);
        assert_eq!(browser.dir(), dir.join("sub"));
        browser.handle(Key::Char('x'));
        assert_eq!(browser.handle(Key::Backspace), Step::Moved);
        assert_eq!(browser.dir(), dir.join("sub"), "the filter was not popped");
        assert_eq!(browser.handle(Key::Backspace), Step::Moved);
        assert_eq!(browser.dir(), dir, "the box did not go up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_folder_job_hands_the_folder_back_instead_of_walking_into_it() {
        let dir = folder("folder-job");
        let mut browser = Browser::new();
        browser.open_folder(&dir);
        // The caption is the other question, and so is the hint.
        let rows = drawn(&mut browser, 60, 14);
        let text = rows.join("\n");
        assert!(text.contains("Folder as Workspace"), "{text}");
        assert!(text.contains("Enter chooses the folder"), "{text}");
        // The row under the cursor is `..`; one down is the folder.
        browser.handle(Key::Down);
        assert_eq!(browser.handle(Key::Enter), Step::Folder(dir.join("sub")));
        assert!(browser.is_open(), "choosing is the shell's job, not a close");
        // A file is not a folder: the box keeps it and says nothing.
        browser.handle(Key::Down);
        assert_eq!(browser.handle(Key::Enter), Step::No);
        // A folder named outright is handed back without being walked to.
        for ch in "/tmp".chars() {
            browser.handle(Key::Char(ch));
        }
        assert_eq!(
            browser.handle(Key::Enter),
            Step::Folder(PathBuf::from("/tmp"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
