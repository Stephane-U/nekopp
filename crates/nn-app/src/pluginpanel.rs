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

//! The panels plugins open, as a docked band of text.
//!
//! A plugin asks the host for a panel, writes a title and some text into it, and
//! gets a box on screen. The box is the dock's -- edges, thickness, stacking,
//! floating, all of it -- because the host function that opens a panel says
//! nothing about where it goes and the placement belongs to the reader.
//!
//! What is here is the half that is not the dock's: the slot rule (`which panel
//! is plugin_2?`, `nn_shared::pluginpanels`'s), the shaping, and the drawing.
//! The text is plain: this ABI has no markup and no widgets, so a panel is a
//! title on the strip and lines under it, and the only thing the reader can do
//! with it is scroll it.
//!
//! The title strip is the dock's, drawn by the renderer from
//! [`PluginPanels::title`], so a plugin's own words stand where `Find Results`
//! stands for a panel this build owns.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use glyphon::{TextArea, TextBounds};

use nn_core::plugin::{PluginPanel, MAX_PANELS};
use nn_shared::pluginpanels::Panels;

use crate::layout::Rect;
use crate::quad::QuadRenderer;
use crate::theme::{Theme, ToGpu};

/// How many lines a plugin panel shows before it is scrolled.
///
/// The same eight the other lists ask for: a panel a plugin opened is a peek at
/// what the plugin has to say, and a dock that gave it the window would be a
/// plugin that took the editor.
const VISIBLE_LINES: usize = 8;

/// The space above the first line and below the last, in pixels.
const PADDING: f32 = 6.0;

/// One slot's shaped text.
struct SlotText {
    /// The lines of the panel's text, split once when the text arrives.
    lines: Vec<String>,
    /// The text the lines were split from, so a frame that changed nothing is
    /// not split again.
    text: String,
    /// One shaped buffer for the visible lines, joined by newlines.
    buffer: Buffer,
    /// What the buffer was shaped from: (first line, last line, columns).
    shaped: (usize, usize, usize),
    /// The line at the top of the band.
    scroll: usize,
    /// How many lines the band the dock gave it holds.
    visible: usize,
}

/// The plugin panels, in the slots `nn_core`'s host handed them out in.
pub struct PluginPanels {
    panels: Panels,
    slots: Vec<SlotText>,
    metrics: Metrics,
    family: Family<'static>,
    char_width: f32,
}

impl PluginPanels {
    /// No panel open.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        let slots = (0..MAX_PANELS)
            .map(|_| SlotText {
                lines: Vec::new(),
                text: String::new(),
                buffer: Buffer::new_empty(metrics),
                shaped: (usize::MAX, usize::MAX, usize::MAX),
                scroll: 0,
                visible: VISIBLE_LINES,
            })
            .collect();
        Self {
            panels: Panels::new(),
            slots,
            metrics,
            family,
            char_width,
        }
    }

    /// Rebuilds the text at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        if self.metrics.line_height > 0.0 {
            self.char_width *= metrics.line_height / self.metrics.line_height;
        }
        self.metrics = metrics;
        for slot in &mut self.slots {
            slot.buffer.set_metrics(metrics);
            slot.shaped = (usize::MAX, usize::MAX, usize::MAX);
        }
    }

    /// Takes the host's answer as the whole truth about which panels are open.
    ///
    /// Called after a plugin command, after a plugin is switched on or off, and
    /// once at startup.
    pub fn set(&mut self, open: &[PluginPanel]) {
        self.panels.set(open);
        for (index, slot) in self.slots.iter_mut().enumerate() {
            let text = self.panels.text(index as u8).to_string();
            if slot.text == text {
                continue;
            }
            slot.text = text;
            slot.lines = slot
                .text
                .split('\n')
                .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
                .collect();
            slot.scroll = slot.scroll.min(slot.lines.len().saturating_sub(1));
            slot.shaped = (usize::MAX, usize::MAX, usize::MAX);
        }
    }

    /// Closes every slot, which is what switching the last plugin off does.
    pub fn clear(&mut self) {
        self.set(&[]);
    }

    /// Whether the panel in `slot` is on screen.
    pub fn is_open(&self, slot: u8) -> bool {
        self.panels.is_open(slot)
    }

    /// Whether any plugin panel is open.
    pub fn any_open(&self) -> bool {
        self.panels.any_open()
    }

    /// The slots that hold an open panel, lowest first.
    pub fn open_slots(&self) -> Vec<u8> {
        self.panels.open_slots()
    }

    /// The title the panel in `slot` wears, and empty when it is closed.
    pub fn title(&self, slot: u8) -> &str {
        self.panels.title(slot)
    }

    /// The lines the panel in `slot` holds.
    pub fn lines(&self, slot: u8) -> &[String] {
        self.slots
            .get(slot as usize)
            .map_or(&[] as &[String], |text| text.lines.as_slice())
    }

    /// The line at the top of the panel's band.
    pub fn scroll(&self, slot: u8) -> usize {
        self.slots.get(slot as usize).map_or(0, |text| text.scroll)
    }

    /// How many lines the panel shows at once.
    pub fn visible(&self, slot: u8) -> usize {
        self.slots
            .get(slot as usize)
            .map_or(VISIBLE_LINES, |text| text.visible)
    }

    /// The height the panel asks for when nobody has made it another size.
    ///
    /// A title bar's worth is added by the dock, not here: this is the text.
    pub fn height(&self, slot: u8, line_height: f32) -> f32 {
        if !self.is_open(slot) {
            return 0.0;
        }
        let rows = self.lines(slot).len().min(self.visible(slot)) as f32;
        line_height * rows.max(1.0) + PADDING
    }

    /// Says how tall the rectangle the dock gave the panel is, in lines.
    pub fn fit(&mut self, slot: u8, height: f32) {
        let Some(text) = self.slots.get_mut(slot as usize) else {
            return;
        };
        let rows = (((height - PADDING) / self.metrics.line_height).floor() as usize).max(1);
        if rows == text.visible {
            return;
        }
        text.visible = rows;
        text.shaped = (usize::MAX, usize::MAX, usize::MAX);
        let most = text.lines.len().saturating_sub(text.visible);
        text.scroll = text.scroll.min(most);
    }

    /// Scrolls the panel by `delta` lines.
    pub fn scroll_by(&mut self, slot: u8, delta: isize) {
        let Some(text) = self.slots.get_mut(slot as usize) else {
            return;
        };
        let most = text.lines.len().saturating_sub(text.visible);
        let next = (text.scroll as isize + delta).clamp(0, most as isize);
        text.scroll = next as usize;
    }

    /// Rebuilds the shaped text if anything it depends on changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem, slot: u8, width: f32) {
        if !self.is_open(slot) {
            return;
        }
        let columns = ((width - 16.0) / self.char_width).max(8.0) as usize;
        let Some(text) = self.slots.get_mut(slot as usize) else {
            return;
        };
        let first = text.scroll;
        let last = (first + text.visible).min(text.lines.len());
        if text.shaped == (first, last, columns) {
            return;
        }
        text.shaped = (first, last, columns);
        let joined = text
            .lines
            .get(first..last)
            .unwrap_or(&[])
            .iter()
            .map(|line| cut(line, columns))
            .collect::<Vec<String>>()
            .join("\n");
        text.buffer.set_text(
            &joined,
            &Attrs::new().family(self.family),
            Shaping::Basic,
            None,
        );
        text.buffer.shape_until_scroll(font_system, false);
    }

    /// Queues the panel's background and its top hairline.
    pub fn push_quads(&self, quads: &mut QuadRenderer, slot: u8, area: Rect, theme: &Theme) {
        if !self.is_open(slot) {
            return;
        }
        quads.push(
            area.x,
            area.y,
            area.width,
            area.height,
            theme.bar_background.to_linear(),
        );
        quads.push(area.x, area.y, area.width, 1.0, theme.bar_border.to_linear());
    }

    /// The text areas of the panel's lines.
    pub fn text_areas<'a>(
        &'a self,
        slot: u8,
        area: Rect,
        padding: f32,
        theme: &Theme,
    ) -> Vec<TextArea<'a>> {
        if !self.is_open(slot) {
            return Vec::new();
        }
        let Some(text) = self.slots.get(slot as usize) else {
            return Vec::new();
        };
        vec![TextArea {
            buffer: &text.buffer,
            left: area.x + padding,
            top: area.y + PADDING * 0.5,
            scale: 1.0,
            bounds: TextBounds {
                left: area.x as i32,
                top: area.y as i32,
                right: (area.x + area.width) as i32,
                bottom: (area.y + area.height) as i32,
            },
            default_color: theme.foreground.to_cosmic(),
            custom_glyphs: &[],
        }]
    }
}

/// `line` cut to `columns` characters, with the tail marked so a long line does
/// not look like a short one.
fn cut(line: &str, columns: usize) -> String {
    let count = line.chars().count();
    if count <= columns {
        return line.to_string();
    }
    let mut out: String = line.chars().take(columns.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panels() -> PluginPanels {
        PluginPanels::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    fn panel(title: &str, text: &str) -> PluginPanel {
        PluginPanel {
            title: title.to_string(),
            text: text.to_string(),
            open: true,
        }
    }

    #[test]
    fn a_closed_slot_takes_no_space_and_has_no_text() {
        let p = panels();
        assert!(!p.any_open());
        assert_eq!(p.height(0, 20.0), 0.0);
        assert_eq!(p.title(0), "");
        assert!(p.lines(0).is_empty());
        assert!(!p.is_open(3));
    }

    #[test]
    fn a_panel_is_a_title_on_the_strip_and_its_lines_under_it() {
        let mut p = panels();
        p.set(&[panel("Lint", "one\ntwo")]);
        assert!(p.any_open());
        assert!(p.is_open(0));
        assert_eq!(p.title(0), "Lint");
        assert_eq!(p.lines(0), &["one".to_string(), "two".to_string()]);
        // Two lines of text and the padding around them.
        assert_eq!(p.height(0, 20.0), 20.0 * 2.0 + PADDING);
        // A slot nobody filled is still closed.
        assert_eq!(p.height(1, 20.0), 0.0);
    }

    #[test]
    fn the_text_is_split_once_and_a_carriage_return_does_not_reach_the_grid() {
        let mut p = panels();
        p.set(&[panel("Output", "one\r\ntwo\n")]);
        assert_eq!(
            p.lines(0),
            &["one".to_string(), "two".to_string(), String::new()]
        );
        // The same text again is not a change.
        p.set(&[panel("Output", "one\r\ntwo\n")]);
        assert_eq!(p.lines(0).len(), 3);
    }

    #[test]
    fn a_long_panel_scrolls_and_stops_at_both_ends() {
        let mut p = panels();
        let text: Vec<String> = (0..30).map(|line| format!("line {line}")).collect();
        p.set(&[panel("Output", &text.join("\n"))]);
        assert_eq!(p.visible(0), VISIBLE_LINES);
        p.scroll_by(0, 100);
        assert_eq!(p.scroll(0), 30 - VISIBLE_LINES);
        p.scroll_by(0, -100);
        assert_eq!(p.scroll(0), 0);
        // A shorter band scrolls further, and a scroll past the new end is
        // pulled back rather than left pointing at lines nobody can see.
        p.fit(0, 20.0 * 3.0 + PADDING);
        assert_eq!(p.visible(0), 3);
        p.scroll_by(0, 100);
        assert_eq!(p.scroll(0), 27);
        // A band too thin for a line still shows one, because an empty panel is
        // a panel nothing can be read in.
        p.fit(0, 2.0);
        assert_eq!(p.visible(0), 1);
    }

    #[test]
    fn the_shaped_text_is_the_visible_lines_and_a_wide_line_is_cut() {
        let mut fonts = FontSystem::new();
        let mut p = panels();
        let text: Vec<String> = (0..12).map(|line| format!("line {line:02}")).collect();
        p.set(&[panel("Output", &text.join("\n"))]);
        p.fit(0, 20.0 * 3.0 + PADDING);
        p.scroll_by(0, 4);
        p.prepare(&mut fonts, 0, 400.0);
        let shaped = p.slots[0].buffer.lines.iter()
            .map(|line| line.text().to_string())
            .collect::<Vec<String>>()
            .join("\n");
        assert_eq!(shaped, "line 04\nline 05\nline 06");
        // A line wider than the band is cut, and says so. Eight columns is the
        // floor even in a band narrower than that, because a panel six
        // characters wide is a column of one letter each.
        let mut narrow = panels();
        narrow.set(&[panel("Output", "0123456789")]);
        narrow.prepare(&mut fonts, 0, 16.0 + 8.0 * 4.0);
        let row = narrow.slots[0].buffer.lines[0].text().to_string();
        assert_eq!(row, "0123456…");
        narrow.prepare(&mut fonts, 0, 16.0 + 8.0 * 20.0);
        assert_eq!(narrow.slots[0].buffer.lines[0].text(), "0123456789");
    }

    #[test]
    fn a_panel_that_closes_leaves_the_slot_free_again() {
        let mut p = panels();
        p.set(&[panel("Output", "one"), panel("Lint", "two")]);
        p.set(&[panel("Lint", "two")]);
        assert!(!p.is_open(0));
        assert!(p.is_open(1));
        assert_eq!(p.title(1), "Lint");
        p.set(&[panel("Lint", "two"), panel("Console", "three")]);
        assert_eq!(p.title(0), "Console");
        p.clear();
        assert!(!p.any_open());
        assert_eq!(p.height(0, 20.0), 0.0, "a closed slot asks for nothing");
    }

    #[test]
    fn one_buffer_draws_the_lines_and_a_closed_slot_draws_nothing() {
        let mut p = panels();
        p.set(&[panel("Output", "one\ntwo")]);
        let theme = Theme::default();
        let area = Rect {
            x: 10.0,
            y: 20.0,
            width: 300.0,
            height: 80.0,
        };
        let areas = p.text_areas(0, area, 6.0, &theme);
        assert_eq!(areas.len(), 1, "one buffer, one area");
        assert_eq!(areas[0].left, 16.0);
        assert_eq!(areas[0].top, 23.0);
        // A slot nobody filled answers with nothing at all.
        assert!(p.text_areas(1, area, 6.0, &theme).is_empty());
        // And so does a full one once it is closed.
        p.clear();
        assert!(p.text_areas(0, area, 6.0, &theme).is_empty());
    }
}
