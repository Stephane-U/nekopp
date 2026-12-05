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

//! The panels plugins open, as a band of rows above the status bar.
//!
//! A cell grid has no dock: the window gives a plugin's panel an edge, a
//! thickness and a float, and this shell gives it rows. The band is the one the
//! lists share -- above the status bar, below the text -- and it draws one
//! section per open panel: the plugin's own title on a row of its own, then the
//! lines under it.
//!
//! The slot rule is `nn_shared::pluginpanels`', the same one the window uses, so
//! a panel that is `plugin_1` in one front-end is `plugin_1` in the other and a
//! `dock`/`float` line written by one means the same in the second. What is here
//! is the drawing: which rows, in what tone, and how far down the panel is
//! scrolled.
//!
//! A plugin panel has no cursor and no Enter -- the plugin put text on screen
//! and that is the whole of the interaction -- so the only key it takes is
//! `PageUp`/`PageDown`, which page every open panel at once. Two panels are
//! read together anyway: one band, one page.

use nn_core::plugin::PluginPanel;
use nn_shared::pluginpanels::Panels;
use nn_shared::results::truncate;

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::Grid;

/// How many lines of one panel the band shows before it is paged.
///
/// The window's number, so a panel that fills half a dock there fills the same
/// half of the rows here.
const VISIBLE_LINES: usize = 8;

/// The panels plugins opened, and how far down each one is paged.
pub struct PluginPanels {
    panels: Panels,
    /// The first line shown, per slot.
    scroll: Vec<usize>,
    /// The lines each slot was given by the last frame, so a page is worth what
    /// the reader can see rather than a constant.
    visible: Vec<usize>,
}

impl PluginPanels {
    /// No panel open.
    pub fn new() -> Self {
        PluginPanels {
            panels: Panels::new(),
            scroll: vec![0; nn_core::plugin::MAX_PANELS],
            visible: vec![VISIBLE_LINES; nn_core::plugin::MAX_PANELS],
        }
    }

    /// Takes the host's answer as the whole truth about which panels are open.
    pub fn set(&mut self, open: &[PluginPanel]) {
        self.panels.set(open);
        for slot in 0..self.scroll.len() {
            let most = self
                .slot_lines(slot as u8)
                .len()
                .saturating_sub(self.visible[slot]);
            self.scroll[slot] = self.scroll[slot].min(most);
        }
    }

    /// Closes every panel, which is what switching the last plugin off does.
    ///
    /// The shell goes through [`PluginPanels::set`] with the host's own empty
    /// list; this is the same answer without a host to ask.
    #[cfg(test)]
    pub fn clear(&mut self) {
        self.set(&[]);
    }

    /// Whether any panel is open, which is what decides whether the band is
    /// there at all.
    pub fn is_open(&self) -> bool {
        self.panels.any_open()
    }

    /// The open slots, lowest first.
    #[cfg(test)]
    pub fn slots(&self) -> Vec<u8> {
        self.panels.open_slots()
    }

    /// The title the panel in `slot` wears.
    #[cfg(test)]
    pub fn title(&self, slot: u8) -> &str {
        self.panels.title(slot)
    }

    /// The first line the panel in `slot` shows.
    #[cfg(test)]
    pub fn scroll(&self, slot: u8) -> usize {
        self.scroll.get(slot as usize).copied().unwrap_or(0)
    }

    /// The rows the band wants, given how many the screen can spare.
    ///
    /// One title row and up to [`VISIBLE_LINES`] of text each, and never more
    /// than the screen has: a band that swallowed the document would be a plugin
    /// that hid the file it had just linted.
    pub fn screen_rows(&self, room: usize) -> usize {
        let mut rows = 0;
        for slot in self.panels.open_slots() {
            if rows >= room {
                break;
            }
            let lines = self.slot_lines(slot).len().min(VISIBLE_LINES);
            rows += 1 + lines;
        }
        rows.min(room)
    }

    /// Handles one key, and says whether the frame has to be redrawn.
    ///
    /// `PageUp`/`PageDown` page every open panel: there is no cursor here and
    /// nothing to select, so a key that moved one panel and not the other would
    /// be a focus this band does not have.
    pub fn handle(&mut self, key: Key) -> bool {
        if !self.is_open() {
            return false;
        }
        let page: isize = match key {
            Key::PageUp => -1,
            Key::PageDown => 1,
            _ => return false,
        };
        for slot in self.panels.open_slots() {
            let index = slot as usize;
            let most = self
                .slot_lines(slot)
                .len()
                .saturating_sub(self.visible[index].max(1));
            let step = self.visible[index].max(1) as isize;
            let next = (self.scroll[index] as isize + page * step).clamp(0, most as isize);
            self.scroll[index] = next as usize;
        }
        true
    }

    /// Draws the band over the `rows` starting at `top`.
    pub fn draw(&mut self, grid: &mut Grid, top: usize, rows: usize, width: usize) {
        if !self.is_open() || rows == 0 {
            return;
        }
        for row in top..top + rows {
            for column in 0..width {
                grid.put(row, column, ' ', Tone::Menu);
            }
        }
        let end = top + rows;
        let mut at = top;
        for slot in self.panels.open_slots() {
            if at >= end {
                break;
            }
            let lines = self.slot_lines(slot);
            let title = format!(" {}", self.panels.title(slot));
            grid.text(at, 0, &truncate(&title, width), Tone::MenuHover);
            at += 1;
            // What is left of the band after the title, never more than a
            // panel shows at once -- the rest is one `Page Down` away -- and
            // never more than the panel has to say, so a two-line panel leaves
            // the rows under it to the one behind it.
            let room = (end - at).min(VISIBLE_LINES).min(lines.len().max(1));
            if room == 0 {
                break;
            }
            let index = slot as usize;
            self.visible[index] = room;
            let most = lines.len().saturating_sub(room);
            self.scroll[index] = self.scroll[index].min(most);
            for offset in 0..room {
                let Some(line) = lines.get(self.scroll[index] + offset) else {
                    break;
                };
                grid.text(at + offset, 0, &format!(" {}", truncate(line, width.saturating_sub(1))), Tone::Menu);
            }
            at += room;
        }
    }

    /// The lines of `slot`, split out of the panel's text.
    fn slot_lines(&self, slot: u8) -> Vec<String> {
        self.panels
            .text(slot)
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .map(str::to_string)
            .collect()
    }
}

impl Default for PluginPanels {
    fn default() -> Self {
        PluginPanels::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(title: &str, text: &str) -> PluginPanel {
        PluginPanel {
            title: title.to_string(),
            text: text.to_string(),
            open: true,
        }
    }

    fn drawn(panels: &mut PluginPanels, screen: usize, width: usize) -> Vec<String> {
        let rows = panels.screen_rows(screen);
        let mut grid = Grid::new(width, screen);
        panels.draw(&mut grid, 0, rows, width);
        (0..screen)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn a_closed_band_takes_no_rows() {
        let panels = PluginPanels::new();
        assert!(!panels.is_open());
        assert_eq!(panels.screen_rows(10), 0);
        assert!(panels.slots().is_empty());
    }

    #[test]
    fn a_panel_is_its_title_and_its_lines() {
        let mut panels = PluginPanels::new();
        panels.set(&[panel("Lint", "one\ntwo")]);
        assert!(panels.is_open());
        assert_eq!(panels.slots(), vec![0]);
        // The title's row and one per line.
        assert_eq!(panels.screen_rows(20), 3);
        let rows = drawn(&mut panels, 6, 20);
        assert!(rows[0].starts_with(" Lint"), "{rows:?}");
        assert!(rows[1].starts_with(" one"), "{rows:?}");
        assert!(rows[2].starts_with(" two"), "{rows:?}");
    }

    #[test]
    fn the_band_never_takes_more_rows_than_it_is_offered() {
        let mut panels = PluginPanels::new();
        let text: Vec<String> = (0..30).map(|line| format!("line {line}")).collect();
        panels.set(&[panel("Output", &text.join("\n"))]);
        // Eight lines and the title is all one panel ever asks for.
        assert_eq!(panels.screen_rows(20), 1 + VISIBLE_LINES);
        // A screen with three rows to spare gets three, and the ones after them
        // are not drawn at all.
        assert_eq!(panels.screen_rows(3), 3);
        let rows = drawn(&mut panels, 3, 20);
        assert!(rows[0].starts_with(" Output"), "{rows:?}");
        assert!(rows[1].starts_with(" line 0"), "{rows:?}");
    }

    #[test]
    fn a_page_down_shows_the_next_eight_lines_and_stops_at_the_end() {
        let mut panels = PluginPanels::new();
        let text: Vec<String> = (0..20).map(|line| format!("line {line:02}")).collect();
        panels.set(&[panel("Output", &text.join("\n"))]);
        let rows = drawn(&mut panels, 10, 20);
        assert!(rows[1].contains("line 00"), "{rows:?}");
        assert!(panels.handle(Key::PageDown));
        let rows = drawn(&mut panels, 10, 20);
        assert!(rows[1].contains("line 08"), "{rows:?}");
        // Twenty lines, eight of them on screen, so the last page starts at
        // twelve rather than at sixteen.
        assert!(panels.handle(Key::PageDown));
        assert_eq!(panels.scroll(0), 20 - VISIBLE_LINES);
        // One page back from the last page is the page before it, not the top.
        assert!(panels.handle(Key::PageUp));
        assert_eq!(panels.scroll(0), 4);
        assert!(panels.handle(Key::PageUp));
        assert_eq!(panels.scroll(0), 0);
        // A key that is not a page is not this band's.
        assert!(!panels.handle(Key::Char('x')));
        // And a closed band takes none of them.
        panels.clear();
        assert!(!panels.handle(Key::PageDown));
    }

    #[test]
    fn two_panels_are_two_sections_on_one_band() {
        let mut panels = PluginPanels::new();
        panels.set(&[panel("Output", "one"), panel("Lint", "two")]);
        assert_eq!(panels.screen_rows(20), 4);
        let rows = drawn(&mut panels, 6, 20);
        assert!(rows[0].starts_with(" Output"), "{rows:?}");
        assert!(rows[1].starts_with(" one"), "{rows:?}");
        assert!(rows[2].starts_with(" Lint"), "{rows:?}");
        assert!(rows[3].starts_with(" two"), "{rows:?}");
        // The slot rule is shared with the window, so the second panel keeps
        // slot one when the first closes.
        panels.set(&[panel("Lint", "two")]);
        assert_eq!(panels.slots(), vec![1]);
        assert_eq!(panels.title(1), "Lint");
    }

    #[test]
    fn a_long_line_is_cut_rather_than_wrapped() {
        let mut panels = PluginPanels::new();
        let long = "word ".repeat(30);
        panels.set(&[panel("Output", &long)]);
        let rows = drawn(&mut panels, 4, 20);
        assert_eq!(rows[1].chars().count(), 20, "{rows:?}");
        assert!(rows[1].ends_with('…'), "{rows:?}");
    }

    #[test]
    fn a_carriage_return_does_not_reach_the_grid() {
        let mut panels = PluginPanels::new();
        panels.set(&[panel("Output", "one\r\ntwo")]);
        let rows = drawn(&mut panels, 4, 20);
        assert!(rows[1].starts_with(" one "), "{rows:?}");
        assert!(!rows[1].contains('\r'), "{rows:?}");
    }
}
