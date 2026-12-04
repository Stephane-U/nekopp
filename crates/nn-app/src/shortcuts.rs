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

//! The shortcut editor.
//!
//! A scrollable list of every command the keymap can bind, one chord each. The
//! dialog edits a *copy* of the keymap and hands it back, the same contract the
//! preferences dialog uses for the settings: the widget never touches the disk.
//!
//! Capture is a mode rather than a field. Pressing Enter on a row puts the row
//! into capture and the next chord that arrives is bound to it, whatever it is.
//! That is the only way to bind a chord the dialog itself would otherwise
//! swallow — `Ctrl+N` has to be capturable while the dialog is open, and it is
//! also the chord that would open a new tab.
//!
//! Like the function list and the preferences dialog, the rows are one text
//! area rather than one per row.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics};
use glyphon::{TextArea, TextBounds};
use nn_shared::shortcuts::{List, CAPTURE_HINT, HINT};

use crate::keymap::{Chord, Keymap};
use crate::menu::Action;
use crate::quad::QuadRenderer;
use crate::text::shaping_for;
use crate::theme::{Theme, ToGpu};

/// The width of the dialog, in pixels.
///
/// Wide enough for the longest command label and the longest chord
/// (`Ctrl+Alt+Shift+F`) with a gap between them.
const WIDTH: f32 = 520.0;
/// Padding inside the frame.
const PADDING: f32 = 14.0;

/// The modal shortcut list.
pub struct Shortcuts {
    /// The rows, the cursor and the rule that binds a chord: everything the dialog
    /// decides, which `nn_shared::shortcuts` decides for the terminal too.
    list: List,
    title: Buffer,
    title_shaped: bool,
    body: Buffer,
    body_shaped: String,
    hint: Buffer,
    hint_shaped: String,
    family: Family<'static>,
    /// The metrics the widget was last built with, so a density change can
    /// be told from the size already in hand.
    metrics: Metrics,
    char_width: f32,
    /// Window size, so the dialog can centre itself.
    viewport: (f32, f32),
}

impl Shortcuts {
    /// Builds a closed dialog.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        Self {
            list: List::new(),
            title: Buffer::new_empty(metrics),
            title_shaped: false,
            body: Buffer::new_empty(metrics),
            body_shaped: String::new(),
            hint: Buffer::new_empty(metrics),
            hint_shaped: String::new(),
            family,
            metrics,
            char_width,
            viewport: (0.0, 0.0),
        }
    }

    /// Rebuilds the dialog at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        // Lengths counted in characters -- a row's column, the box around a
        // label, the width a tab wants -- are measured with `char_width`, so the
        // width grows with the text instead of staying at the size the window
        // opened with.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.title.set_metrics(metrics);
        self.body.set_metrics(metrics);
        self.hint.set_metrics(metrics);
    }

    /// The line height the widget was built with.
    ///
    /// Read from the metrics rather than kept beside them: a second copy is what
    /// left the rows and their highlight at the size the window opened at while
    /// the text around them grew.
    fn line_height(&self) -> f32 {
        self.metrics.line_height
    }

    /// Opens the dialog on a copy of `keymap`.
    pub fn open(&mut self, keymap: &Keymap) {
        self.list.open(keymap);
    }

    /// Opens the dialog with the saved macros, the run commands and the plugin
    /// commands after the fixed rows, so a chord can be given to any of them.
    pub fn open_with(
        &mut self,
        keymap: &Keymap,
        saved: &[Action],
        plugins: &[(String, Vec<String>)],
    ) {
        self.list.open_with(keymap, saved, plugins);
    }

    /// Closes the dialog, discarding nothing: the caller already has the edits.
    pub fn close(&mut self) {
        self.list.close();
    }

    /// Whether the dialog is showing.
    pub fn is_open(&self) -> bool {
        self.list.is_open()
    }

    /// The keymap as edited so far.
    pub fn keymap(&self) -> &Keymap {
        self.list.keymap()
    }

    /// Whether the next chord will be bound to the selected row.
    pub fn is_capturing(&self) -> bool {
        self.list.is_capturing()
    }

    /// The highlighted command.
    pub fn selected(&self) -> nn_shared::shortcuts::Row {
        self.list.selected().clone()
    }

    /// The highlighted index.
    pub fn selected_index(&self) -> usize {
        self.list.selected_index()
    }

    /// Records the window size, so the dialog can centre itself.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width, height);
    }

    /// How many rows are on screen at once.
    pub fn visible_rows(&self) -> usize {
        self.list.visible_rows()
    }

    /// The first visible index.
    pub fn scroll(&self) -> usize {
        self.list.scroll()
    }

    /// Moves the highlight by `delta`, clamping at both ends and scrolling to
    /// keep it on screen.
    ///
    /// Clamping rather than wrapping, for the same reason the preferences list
    /// clamps: a list with a first and a last row should stop at them.
    pub fn move_selection(&mut self, delta: isize) {
        self.list.move_selection(delta);
    }

    /// Highlights `index`, for a click.
    pub fn set_selected(&mut self, index: usize) {
        self.list.set_selected(index);
    }

    /// Starts waiting for a chord.
    pub fn begin_capture(&mut self) {
        self.list.begin_capture();
    }

    /// Stops waiting for a chord without binding anything.
    pub fn cancel_capture(&mut self) {
        self.list.cancel_capture();
    }

    /// Binds `chord` to the selected command.
    ///
    /// Returns whether the keymap changed. A chord already held by another
    /// command moves to this one: a chord means one thing, and silently
    /// refusing the rebind would leave the user with no way to take a chord
    /// back from a command they no longer use.
    pub fn capture(&mut self, chord: Chord) -> bool {
        self.list.capture(chord)
    }

    /// Removes the selected command's chord.
    ///
    /// Returns whether the keymap changed, so a command that was already
    /// unbound does not trigger a write.
    pub fn unbind_selected(&mut self) -> bool {
        self.list.unbind_selected()
    }

    /// The chord drawn on the right of `row`, or a dash when it has none.
    pub fn value(&self, row: &nn_shared::shortcuts::Row) -> String {
        self.list.value(row)
    }

    /// The width the dialog occupies.
    ///
    /// `WIDTH` is the width at the plain density; a display that asks for twice
    /// the text asks for twice the box, or the chords in the second column run
    /// past its right edge.
    pub fn width(&self) -> f32 {
        WIDTH * crate::renderer::scale_of(self.metrics)
    }

    /// The height the dialog occupies.
    ///
    /// Title, a gap, the column header, the rows, a gap, and the hint, plus the
    /// padding above and below.
    pub fn height(&self) -> f32 {
        PADDING * 2.0 + (self.visible_rows() as f32 + 5.0) * self.line_height()
    }

    /// The top-left corner, centred in the window.
    fn origin(&self) -> (f32, f32) {
        let (width, height) = self.viewport;
        let left = ((width - self.width()) / 2.0).max(0.0);
        let top = ((height - self.height()) / 2.0).max(0.0);
        (left, top)
    }

    /// The y pixel where the first row starts.
    fn rows_top(&self) -> f32 {
        self.origin().1 + PADDING + self.line_height() * 3.0
    }

    /// The row index under `(x, y)` in window pixels.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.list.is_open() {
            return None;
        }
        let (left, top) = self.origin();
        if x < left || x > left + self.width() {
            return None;
        }
        let rows_top = self.rows_top();
        if y < rows_top || y > top + self.height() {
            return None;
        }
        let row = ((y - rows_top) / self.line_height()) as usize;
        if row >= self.visible_rows() {
            return None;
        }
        let index = self.list.scroll() + row;
        (index < self.list.rows().len()).then_some(index)
    }

    /// Shapes the title, the rows, and the hint if they changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem) {
        if !self.list.is_open() {
            return;
        }
        // The title is a constant, so it is shaped once and never again.
        if !self.title_shaped {
            self.title.set_text(
                self.title_text(),
                &Attrs::new().family(self.family),
                shaping_for(self.title_text()),
                None,
            );
            self.title.shape_until_scroll(font_system, false);
            self.title_shaped = true;
        }

        // The heading and the rows are the shared list's text, so the two shells
        // show the same table: the window shapes it and the terminal writes cells.
        let text = self.list.lines().join("\n");
        if text != self.body_shaped {
            self.body.set_text(
                &text,
                &Attrs::new().family(self.family),
                shaping_for(&text),
                None,
            );
            self.body.shape_until_scroll(font_system, false);
            self.body_shaped = text;
        }

        if self.hint_shaped != self.hint() {
            self.hint.set_text(
                self.hint(),
                &Attrs::new().family(self.family),
                shaping_for(self.hint()),
                None,
            );
            self.hint.shape_until_scroll(font_system, false);
            self.hint_shaped = self.hint().to_string();
        }
    }

    /// Queues the frame, the selected row, and the capture marker.
    pub fn push_quads(&self, quads: &mut QuadRenderer, theme: &Theme) {
        if !self.list.is_open() {
            return;
        }
        let (left, top) = self.origin();
        let width = self.width();
        let height = self.height();

        quads.push(left, top, width, height, theme.menu_background.to_linear());
        let border = theme.menu_border.to_linear();
        quads.push(left, top, width, 1.0, border);
        quads.push(left, top + height - 1.0, width, 1.0, border);
        quads.push(left, top, 1.0, height, border);
        quads.push(left + width - 1.0, top, 1.0, height, border);

        let row = (self.list.selected_index() - self.list.scroll()) as f32;
        let row_top = self.rows_top() + row * self.line_height();
        quads.push(
            left + 1.0,
            row_top,
            width - 2.0,
            self.line_height(),
            theme.menu_hover.to_linear(),
        );
        // A capture in progress gets a caret-coloured edge, so the row that is
        // waiting for a key is not just the row that happens to be highlighted.
        if self.list.is_capturing() {
            quads.push(left + 1.0, row_top, 3.0, self.line_height(), theme.caret.to_linear());
        }
    }

    /// The text areas: the title, the rows, and the hint.
    pub fn text_areas<'a>(&'a self, theme: &Theme) -> Vec<TextArea<'a>> {
        if !self.list.is_open() {
            return Vec::new();
        }
        let (left, top) = self.origin();
        let bounds = TextBounds {
            left: left as i32,
            top: top as i32,
            right: (left + self.width()) as i32,
            bottom: (top + self.height()) as i32,
        };
        vec![
            TextArea {
                buffer: &self.title,
                left: left + PADDING,
                top: top + PADDING,
                scale: 1.0,
                bounds,
                default_color: theme.bar_label.to_cosmic(),
                custom_glyphs: &[],
            },
            TextArea {
                buffer: &self.body,
                left: left + PADDING,
                top: top + PADDING + self.line_height() * 2.0,
                scale: 1.0,
                bounds,
                default_color: theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            },
            TextArea {
                buffer: &self.hint,
                left: left + PADDING,
                top: top + PADDING + self.line_height() * (self.visible_rows() as f32 + 3.0),
                scale: 1.0,
                bounds,
                default_color: theme.bar_label.to_cosmic(),
                custom_glyphs: &[],
            },
        ]
    }

    /// The title, drawn separately so it can use the label colour.
    pub fn title_text(&self) -> &'static str {
        "Shortcuts"
    }

    /// The hint line under the rows.
    pub fn hint(&self) -> &'static str {
        if self.list.is_capturing() {
            CAPTURE_HINT
        } else {
            HINT
        }
    }

    /// The character width the dialog was built with.
    pub fn char_width(&self) -> f32 {
        self.char_width
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog() -> Shortcuts {
        Shortcuts::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    #[test]
    fn a_click_selects_a_row() {
        let mut shortcuts = dialog();
        shortcuts.open(&Keymap::default());
        shortcuts.set_viewport(1000.0, 800.0);
        let (left, _) = shortcuts.origin();
        let rows_top = shortcuts.rows_top();
        assert_eq!(shortcuts.row_at(left + 20.0, rows_top + 5.0), Some(0));
        assert_eq!(
            shortcuts.row_at(left + 20.0, rows_top + shortcuts.line_height() + 5.0),
            Some(1)
        );
        assert_eq!(shortcuts.row_at(left - 5.0, rows_top + 5.0), None);
    }

    #[test]
    fn a_new_density_moves_the_mapper_rows_with_the_highlight() {
        let mut shortcuts = dialog();
        shortcuts.open(&Keymap::default());
        shortcuts.set_viewport(1000.0, 900.0);
        // The row pitch is the metrics' line height, and the highlight over a
        // row is the same number. Kept beside the metrics it stayed at the size
        // the window opened at, and a display change left the highlight short
        // and over the wrong row.
        shortcuts.set_metrics(Metrics::new(30.0, 40.0));
        assert_eq!(shortcuts.line_height(), 40.0);
        let (left, _) = shortcuts.origin();
        let rows_top = shortcuts.rows_top();
        assert_eq!(shortcuts.row_at(left + 20.0, rows_top + 45.0), Some(1));
        assert_eq!(shortcuts.row_at(left + 20.0, rows_top + 85.0), Some(2));
    }

    #[test]
    fn a_click_past_the_last_visible_row_is_none() {
        let mut shortcuts = dialog();
        shortcuts.open(&Keymap::default());
        shortcuts.set_viewport(1000.0, 800.0);
        let (left, _) = shortcuts.origin();
        let y = shortcuts.rows_top() + shortcuts.visible_rows() as f32 * shortcuts.line_height() + 5.0;
        assert_eq!(shortcuts.row_at(left + 20.0, y), None);
    }

    #[test]
    fn a_closed_dialog_has_no_rows() {
        assert_eq!(dialog().row_at(10.0, 10.0), None);
    }

    #[test]
    fn the_dialog_is_centred_in_the_window() {
        let mut shortcuts = dialog();
        shortcuts.set_viewport(1000.0, 800.0);
        let (left, top) = shortcuts.origin();
        assert_eq!(left, (1000.0 - WIDTH) / 2.0);
        assert_eq!(top, (800.0 - shortcuts.height()) / 2.0);
    }

    #[test]
    fn a_window_smaller_than_the_dialog_pins_it_to_the_corner() {
        let mut shortcuts = dialog();
        shortcuts.set_viewport(100.0, 100.0);
        assert_eq!(shortcuts.origin(), (0.0, 0.0));
    }

    #[test]
    fn the_hint_changes_while_capturing() {
        let mut shortcuts = dialog();
        shortcuts.open(&Keymap::default());
        assert!(shortcuts.hint().contains("rebind"));
        shortcuts.begin_capture();
        assert!(shortcuts.hint().contains("Press a key"));
    }
}
