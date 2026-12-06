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

//! The About box, as the terminal draws it.
//!
//! The lines are `nn-shared`'s, so the two programs name the same version and
//! carry the same notice; what differs is the box. The window's has a `Close`
//! button and a clickable link, and a terminal has neither, so this one says in
//! its last row which key puts it away and shows the LinkedIn address as text.
//!
//! It is modal, like the preference dialog and the plugin manager: while it is up
//! every key belongs to it, which is what stops a letter typed at an About box
//! from landing in the document behind it.

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::{draw_frame, Grid};

/// The word the About box's frame says.
const ABOUT: &str = "About";

/// What the box's last row says, which is the whole of what a key can do here.
pub const HINT: &str = "Enter or Esc closes";

/// The narrowest the box gets, so a short About text still looks like a box.
const MIN_WIDTH: usize = 40;

/// The lines, the word the frame is titled with, and whether it is on screen.
///
/// One box rather than two because the Summary sheet is a list of rows and a way
/// out, which is exactly what this is: the title is the only thing that changes,
/// and giving the sheet a second box would give it a second dismissal to get
/// wrong.
pub struct About {
    lines: Vec<String>,
    /// What the frame's top edge says.
    title: String,
    open: bool,
}

impl About {
    /// A closed box with no lines read yet.
    pub fn new() -> Self {
        About {
            lines: Vec::new(),
            title: ABOUT.to_string(),
            open: false,
        }
    }

    /// Whether the box is on screen.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the box, reading the lines now rather than at startup.
    ///
    /// Read on opening for the reason the recent list is: the version and the
    /// notice cannot change while the program runs, but a box that read them once
    /// could be built before a test replaced them, and there is no gain in it.
    pub fn show(&mut self) {
        self.lines = nn_shared::about::lines();
        self.title = ABOUT.to_string();
        self.open = true;
    }

    /// Opens the box on lines the caller built, under a title of its own.
    ///
    /// The Summary sheet is the caller: the labels arrive translated, because
    /// the command that asked for them is the one that knows their language.
    pub fn show_sheet(&mut self, title: &str, lines: Vec<String>) {
        self.lines = lines;
        self.title = title.to_string();
        self.open = true;
    }

    /// What the frame's top edge says, for tests.
    #[cfg(test)]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Puts the box away.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Handles a key, answering whether it took it.
    ///
    /// Every key is taken while the box is up -- it owns the keyboard -- and the
    /// three that close it are the two a dialog is dismissed with and `q`, which
    /// is what a reader who has met a pager expects.
    pub fn handle(&mut self, key: Key) -> bool {
        if !self.open {
            return false;
        }
        if matches!(key, Key::Enter | Key::Escape | Key::Char('q')) {
            self.close();
        }
        true
    }

    /// Draws the box over whatever is on the grid.
    pub fn draw(&self, grid: &mut Grid) {
        if !self.open {
            return;
        }
        let widest = self
            .lines
            .iter()
            .map(|line| line.chars().count())
            .chain(std::iter::once(HINT.chars().count()))
            .max()
            .unwrap_or(0);
        // One column of padding each side, and the frame's own two.
        let wanted = (widest + 4).max(MIN_WIDTH);
        let width = wanted.min(grid.width().saturating_sub(2));
        // The lines, a blank row above them, the hint and the two edges.
        let wanted_height = self.lines.len() + 4;
        let height = wanted_height.min(grid.height().saturating_sub(2));
        if width < 12 || height < 5 {
            return;
        }
        let left = (grid.width() - width) / 2;
        let top = (grid.height() - height) / 2;
        draw_frame(grid, left, top, width, height);
        let title = format!(" {} ", self.title);
        grid.text(top, left + 1, &title, Tone::MenuHover);
        let hint_row = top + height - 1;
        grid.text(hint_row, left + 2, HINT, Tone::Menu);
        for (offset, line) in self.lines.iter().enumerate() {
            let row = top + 1 + offset;
            if row >= hint_row {
                break;
            }
            // The blank lines of the text are blank rows here, which is what the
            // paragraph breaks are for. The row is painted first so the frame's
            // paper reaches the edges rather than only the characters.
            for column in left + 1..left + width - 1 {
                grid.put(row, column, ' ', Tone::Menu);
            }
            let cut = nn_shared::results::truncate(line, width.saturating_sub(4));
            grid.text(row, left + 2, &cut, Tone::Menu);
        }
    }
}

impl Default for About {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The box's cells as text, one string per row.
    fn drawn(about: &About, rows: usize, width: usize) -> Vec<String> {
        let mut grid = Grid::new(width, rows);
        about.draw(&mut grid);
        (0..rows)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn the_box_is_closed_until_it_is_shown_and_a_key_puts_it_away() {
        let mut about = About::new();
        assert!(!about.is_open());
        // Nothing draws while it is shut.
        assert!(drawn(&about, 24, 100).iter().all(|row| row.trim().is_empty()));
        about.show();
        assert!(about.is_open());
        // The lines are the shared ones: the version first, then the notice the
        // licence asks for, then the one link.
        let rows = drawn(&about, 24, 100).join("\n");
        let version = format!("Neko++ {}", env!("CARGO_PKG_VERSION"));
        assert!(rows.contains(&version), "{rows}");
        assert!(rows.contains(nn_shared::about::COPYRIGHT), "{rows}");
        assert!(rows.contains(nn_shared::about::LICENCE), "{rows}");
        assert!(rows.contains("ABSOLUTELY NO WARRANTY"), "{rows}");
        assert!(rows.contains(nn_shared::about::LINK_URL), "{rows}");
        assert!(about.handle(Key::Escape));
        assert!(!about.is_open());
        // Enter and `q` are the other two, and a letter that is not one of them
        // is taken without closing: the box owns the keyboard while it is up.
        about.show();
        assert!(about.handle(Key::Char('x')));
        assert!(about.is_open());
        about.handle(Key::Char('q'));
        assert!(!about.is_open());
        about.show();
        about.handle(Key::Enter);
        assert!(!about.is_open());
        // And a closed box takes nothing, so the document gets its keys back.
        assert!(!about.handle(Key::Char('x')));
    }

    #[test]
    fn the_box_is_centred_and_says_which_key_closes_it() {
        let mut about = About::new();
        about.show();
        let rows = drawn(&about, 24, 100);
        let top = rows
            .iter()
            .position(|row| row.contains(" About "))
            .unwrap_or_else(|| panic!("no box: {rows:?}"));
        let bottom = rows
            .iter()
            .rposition(|row| row.contains('\u{2518}'))
            .unwrap_or_else(|| panic!("no box: {rows:?}"));
        // Nothing above the top edge and nothing below the bottom one: the box is
        // drawn where it was centred, not over the whole screen.
        assert!(rows[..top].iter().all(|row| row.trim().is_empty()));
        assert!(rows[bottom + 1..].iter().all(|row| row.trim().is_empty()));
        assert!(rows[bottom].contains(HINT), "{rows:?}");
        // One rectangle: the two corners of the top edge are the columns the
        // sides stand in, on every row between them. Columns, not byte offsets:
        // the border is three bytes a character.
        let cells: Vec<char> = rows[top].chars().collect();
        let left = cells.iter().position(|&ch| ch == '\u{250c}').expect("a left corner");
        let right = cells.iter().rposition(|&ch| ch == '\u{2510}').expect("a right corner");
        for row in &rows[top + 1..bottom] {
            let cells: Vec<char> = row.chars().collect();
            assert_eq!(cells[left], '\u{2502}', "{row:?}");
            assert_eq!(cells[right], '\u{2502}', "{row:?}");
        }
        // The first line of the text is the version, and it is inside the frame.
        let version = format!("Neko++ {}", env!("CARGO_PKG_VERSION"));
        assert!(rows[top + 1].contains(&version), "{:?}", rows[top + 1]);
        // Centred: the two margins are as equal as an odd column leaves them.
        let margin = left;
        let after = cells.len() - right - 1;
        assert!(margin.abs_diff(after) <= 1, "{margin} and {after}");
    }

    #[test]
    fn a_narrow_screen_cuts_the_long_lines_rather_than_wrapping_them() {
        let mut about = About::new();
        about.show();
        let rows = drawn(&about, 24, 30);
        // The box keeps a column of paper each side of it, which is the whole of
        // what "a box on a narrow screen" means, and the long lines are cut
        // rather than wrapped into the row below.
        let top = rows
            .iter()
            .position(|row| row.contains(" About "))
            .unwrap_or_else(|| panic!("no box: {rows:?}"));
        let cells: Vec<char> = rows[top].chars().collect();
        let left = cells.iter().position(|&ch| ch == '\u{250c}').expect("a left corner");
        let right = cells.iter().rposition(|&ch| ch == '\u{2510}').expect("a right corner");
        assert!(left >= 1 && right <= 28, "{left} and {right} of {}", cells.len());
        assert!(rows.iter().any(|row| row.contains('\u{2026}')), "{rows:?}");
        // And the address, which is longer than a narrow box, is cut like the rest.
        assert!(!rows.iter().any(|row| row.contains("05b2729")), "{rows:?}");
        // A screen too small for a box draws nothing rather than a broken one.
        let tiny = drawn(&about, 4, 10);
        assert!(tiny.iter().all(|row| row.trim().is_empty()), "{tiny:?}");
    }
}
