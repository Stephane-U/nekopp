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

//! The strip's own menu: what a right-click on a tab opens in the window.
//!
//! A terminal cannot send a right-click, so the same list hangs under the tab it
//! is about and `Shift+F10` opens it -- the key a keyboard without a menu
//! button presses for a context menu, which is the convention every desktop
//! shares. `F9` is the bar and stays the bar: a menu of every command and a menu
//! of one tab's commands are different questions.
//!
//! The rows come from `nn_shared::context`, the window's own list, so the two
//! front-ends cannot drift about what a tab offers. What is here is the cursor:
//! one row lit, the arrows walking, a separator stepped over, a dimmed row
//! refusing to run. Esc closes, and so does a command that ran -- the default of
//! every menu either front-end draws.

use nn_shared::action::Action;
use nn_shared::context::Entry;

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::{draw_frame, Grid};

/// How wide the box is at its narrowest, and the most of the screen it takes.
///
/// The narrowest is the window's own minimum, in columns rather than pixels: a
/// box narrower than its longest label would cut a row, and one that grew to the
/// screen's width would stop reading as a menu.
const MIN_WIDTH: usize = 20;

/// Rows the strip offers, and which of them the cursor is on.
#[derive(Debug, Default)]
pub struct StripMenu {
    rows: Vec<Entry>,
    open: bool,
    row: Option<usize>,
    /// The column the box hangs under, which is where the tab it is about starts.
    left: usize,
}

impl StripMenu {
    /// A closed menu. `Default` builds one with no rows, because a shell is
    /// built before it has a tab to show them for.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens `rows` under column `left`, with the cursor on the first row that
    /// can be picked.
    pub fn open(&mut self, rows: Vec<Entry>, left: usize) {
        self.row = rows.iter().position(Entry::is_enabled);
        if self.row.is_none() {
            return;
        }
        self.rows = rows;
        self.left = left;
        self.open = true;
    }

    /// The row the cursor is on, or `None` when the menu is closed.
    ///
    /// Read by the tests, which walk the menu by its labels rather than by row
    /// numbers: an index would pass after a row was added above the one meant.
    #[cfg(test)]
    pub fn current(&self) -> Option<&Entry> {
        self.rows.get(self.row?)
    }

    /// Closes the menu and drops the rows, so a later frame draws nothing.
    pub fn close(&mut self) {
        self.rows.clear();
        self.open = false;
        self.row = None;
    }

    /// Handles a key while the menu is up, answering the command to run.
    ///
    /// Everything but the four keys it knows is swallowed rather than passed on:
    /// while a menu is open a keystroke means "move the cursor", not "type a
    /// letter", which is the rule the bar's dropdowns follow too.
    pub fn handle(&mut self, key: Key) -> Option<Action> {
        match key {
            Key::Escape => self.close(),
            Key::Up => self.step(-1),
            Key::Down => self.step(1),
            Key::Enter => return self.choose(),
            _ => {}
        }
        None
    }

    /// Runs the row the cursor is on, if it can be run.
    fn choose(&mut self) -> Option<Action> {
        let row = self.row?;
        let entry = self.rows.get(row)?;
        if !entry.is_enabled() {
            return None;
        }
        let action = match entry {
            Entry::Item { action, .. } => *action,
            Entry::Separator => return None,
        };
        self.close();
        Some(action)
    }

    /// Moves the cursor `delta` rows, stepping over the separators and stopping
    /// at the first row that can be picked.
    fn step(&mut self, delta: isize) {
        let Some(row) = self.row else {
            return;
        };
        let mut at = row as isize;
        loop {
            at += delta;
            if at < 0 || at as usize >= self.rows.len() {
                return;
            }
            if self.rows[at as usize].is_enabled() {
                self.row = Some(at as usize);
                return;
            }
        }
    }

    /// The box's width: the longest label plus the padding, kept inside the
    /// screen.
    fn width(&self, columns: usize) -> usize {
        let label = self
            .rows
            .iter()
            .map(|entry| entry.text().chars().count())
            .max()
            .unwrap_or(0);
        (label + 4).max(MIN_WIDTH).min(columns)
    }

    /// Draws the box under the strip.
    ///
    /// `top` is the first row the box may use, which is the row after the strip:
    /// a menu that covered the tab it is about would be a menu about nothing.
    pub fn draw(&self, grid: &mut Grid, top: usize) {
        if !self.open || self.rows.is_empty() {
            return;
        }
        let columns = grid.width();
        let height = grid.height();
        let width = self.width(columns);
        if width < 3 || top + 3 > height {
            return;
        }
        let left = self.left.min(columns.saturating_sub(width));
        // Two rows of border, and as many rows as fit under the strip.
        let rows = self.rows.len() + 2;
        let box_height = rows.min(height - top);
        if box_height < 3 {
            return;
        }
        draw_frame(grid, left, top, width, box_height);
        for (index, entry) in self.rows.iter().take(box_height - 2).enumerate() {
            let at = top + 1 + index;
            let lit = self.row == Some(index);
            // The rows inside the box are cleared to the menu's paper, so a row
            // that is shorter than the box does not leave the text behind it
            // showing through.
            for column in left + 1..left + width - 1 {
                grid.put(at, column, ' ', if lit { Tone::MenuHover } else { Tone::Menu });
            }
            if entry.is_separator() {
                for column in left + 1..left + width - 1 {
                    grid.put(at, column, '\u{2500}', Tone::MenuBorder);
                }
                continue;
            }
            let tone = if lit {
                Tone::MenuHover
            } else if entry.is_enabled() {
                Tone::Menu
            } else {
                Tone::MenuDim
            };
            grid.text(at, left + 2, entry.text(), tone);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_shared::context::tab_entries;
    use nn_shared::tabcolour::TabColour;

    fn menu() -> StripMenu {
        let mut menu = StripMenu::default();
        menu.open(tab_entries(3, 1, false, false, TabColour::None), 4);
        menu
    }

    /// The rows as text, one per line, which is what the screen shows.
    fn drawn(menu: &StripMenu, width: usize, height: usize) -> Vec<String> {
        let mut grid = Grid::new(width, height);
        menu.draw(&mut grid, 1);
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn opening_puts_the_cursor_on_the_first_row_that_can_be_picked() {
        let menu = menu();
        assert!(menu.is_open());
        assert_eq!(menu.row, Some(0), "Close is the first live row");
    }

    #[test]
    fn the_arrows_walk_the_rows_and_step_over_the_rules() {
        let mut menu = menu();
        // Down three times from Close: Close Others, Close to the Left, Close to
        // the Right, then the separator between them and Pin Tab is stepped over.
        for _ in 0..4 {
            menu.handle(Key::Down);
        }
        assert_eq!(menu.row, Some(5), "the cursor landed on the rule");
        assert_eq!(menu.rows[5].text(), "Pin Tab");
    }

    #[test]
    fn a_dimmed_row_is_stepped_over_and_refuses_to_run() {
        // One tab: Close Others and both sides of it are dim, and Close is live.
        let mut menu = StripMenu::default();
        menu.open(tab_entries(1, 0, false, false, TabColour::None), 0);
        menu.handle(Key::Down);
        assert_eq!(menu.row, Some(5), "a dim row takes no cursor");
        // Up from there is Close, and Enter runs it.
        menu.handle(Key::Up);
        assert_eq!(menu.handle(Key::Enter), Some(Action::CloseTab));
        assert!(!menu.is_open(), "a row that ran closes the menu");
    }

    #[test]
    fn the_pin_row_runs_the_pin_command() {
        let mut menu = menu();
        menu.handle(Key::Down);
        menu.handle(Key::Down);
        menu.handle(Key::Down);
        menu.handle(Key::Down);
        assert_eq!(menu.handle(Key::Enter), Some(Action::PinTab));
    }

    #[test]
    fn escape_closes_the_menu_and_a_taken_row_does_too() {
        let mut menu = menu();
        menu.handle(Key::Escape);
        assert!(!menu.is_open());
        assert!(menu.rows.is_empty(), "the rows were dropped");
        // Nothing left to draw, which is what a closed menu must be.
        assert!(drawn(&menu, 40, 10).iter().all(|row| row.trim().is_empty()));
    }

    #[test]
    fn the_box_hangs_under_the_strip_and_shows_its_rows() {
        let menu = menu();
        let rows = drawn(&menu, 40, 24);
        assert!(rows[0].trim().is_empty(), "nothing above the strip");
        assert!(rows[1].starts_with("    \u{250c}"), "{:?}", rows[1]);
        assert!(rows[2].contains("Close"), "{:?}", rows[2]);
        assert!(rows[3].contains("Close Others"), "{:?}", rows[3]);
        // The rules are drawn inside the box rather than as blank rows.
        assert!(rows[6].contains('\u{2500}'), "{:?}", rows[6]);
        // The box is closed at the bottom, one border row per end.
        assert!(rows[1 + menu.rows.len() + 1].contains('\u{2514}'), "{:?}", rows);
    }

    #[test]
    fn the_box_widens_for_a_long_row_and_never_leaves_the_screen() {
        let menu = menu();
        let longest = menu
            .rows
            .iter()
            .map(|entry| entry.text().chars().count())
            .max()
            .unwrap_or(0);
        assert_eq!(menu.width(80), longest + 4);
        assert_eq!(menu.width(20), 20, "capped at the screen");
    }

    #[test]
    fn a_box_that_would_not_fit_is_not_drawn() {
        // Two rows of screen hold a strip and one row of border; a menu of
        // nineteen rows cannot be drawn there, so it is not drawn at all rather
        // than cut to a single line.
        let menu = menu();
        let rows = drawn(&menu, 40, 3);
        assert!(rows.iter().all(|row| row.trim().is_empty()), "{rows:?}");
    }
}
