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

//! The toolbar customizer: every button of the bar, and whether it is shown.
//!
//! Notepad++'s Customize Toolbar dialog, reached from the `Toolbar Buttons`
//! row of the preferences panel. A centred modal list drawn in the overlay pass
//! the menu and the plugin manager already share: one row per button of
//! [`crate::toolbar::BUTTONS`], in the bar's own order and with its own labels,
//! a state word beside it, and Space to flip the one that is lit.
//!
//! The dialog edits a *copy* of the hidden set and the window writes it back,
//! which is the same split the plugin manager uses and for the same reason: a
//! modal that owns the settings file is a modal that has to be trusted with it.
//! It therefore reports rather than applies -- [`ToolbarList::hidden`] is the
//! window's answer, read after every flip.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics};
use glyphon::{TextArea, TextBounds};

use crate::i18n::Catalog;
use crate::quad::QuadRenderer;
use crate::text::shaping_for;
use crate::theme::{Theme, ToGpu};
use crate::toolbar::BUTTONS;

/// The narrowest the dialog gets, in pixels.
const WIDTH: f32 = 420.0;
/// Padding inside the frame.
const PADDING: f32 = 14.0;
/// The column the state word starts at, in characters.
///
/// A column rather than a second layout: the font is monospace, so padding the
/// labels lines the states up for free. Measured from the longest label the bar
/// has, so a wider bar than this one still lines up.
const STATE_GAP: usize = 4;
/// The most rows shown at once, before the list scrolls.
///
/// The bar has thirty-two buttons and a window cannot show them all beside the
/// document: past this the list keeps the highlight in view.
const MAX_ROWS: usize = 14;
/// The keys, drawn under the list.
const HINT: &str = "Space shows or hides, Esc closes";
/// The title, drawn above it. The preferences row that opens this dialog says
/// the same words, so a language that translates one translates both.
const TITLE: &str = "Toolbar Buttons";
/// The two words a row can end in.
const SHOWN: &str = "Shown";
const HIDDEN: &str = "Hidden";

/// The modal list.
pub struct ToolbarList {
    open: bool,
    /// Whether each button of the bar is shown, one flag per entry of
    /// [`BUTTONS`] and in its order.
    shown: Vec<bool>,
    selected: usize,
    /// The first row drawn, which is what a list longer than [`MAX_ROWS`]
    /// scrolls.
    first: usize,
    /// The localization the dialog's own words come from. `None` draws English.
    catalog: Option<Catalog>,
    title: Buffer,
    title_shaped: String,
    body: Buffer,
    body_shaped: String,
    family: Family<'static>,
    /// The metrics the widget was last built with, so a density change can be
    /// told from the size already in hand.
    metrics: Metrics,
    char_width: f32,
    /// Window size, so the dialog can centre itself and know how many rows fit.
    viewport: (f32, f32),
}

impl ToolbarList {
    /// Builds a closed dialog.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        Self {
            open: false,
            shown: vec![true; BUTTONS.len()],
            selected: 0,
            first: 0,
            catalog: None,
            title: Buffer::new_empty(metrics),
            title_shaped: String::new(),
            body: Buffer::new_empty(metrics),
            body_shaped: String::new(),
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
        // Lengths counted in characters -- a row's column, the width a tab
        // wants -- are measured with `char_width`, so the width grows with the
        // text instead of staying at the size the window opened with.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.title.set_metrics(metrics);
        self.body.set_metrics(metrics);
    }

    /// The line height the widget was built with.
    fn line_height(&self) -> f32 {
        self.metrics.line_height
    }

    /// Opens the dialog on the buttons behind `hidden`, with the first lit.
    ///
    /// Seeded from the settings rather than from the bar, so the dialog is the
    /// whole truth even when the bar itself was told something different: this
    /// is the list the reader is about to edit.
    pub fn open(&mut self, hidden: &[String]) {
        self.open = true;
        self.shown = BUTTONS
            .iter()
            .map(|button| !hidden.iter().any(|label| label == button.label))
            .collect();
        self.selected = 0;
        self.first = 0;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The labels of the buttons this dialog has hidden, in the bar's order.
    ///
    /// The English labels, because that is what the settings file carries: a
    /// language changes what a button says under the pointer, not which button
    /// it is.
    pub fn hidden(&self) -> Vec<String> {
        BUTTONS
            .iter()
            .zip(&self.shown)
            .filter(|(_, shown)| !**shown)
            .map(|(button, _)| button.label.to_string())
            .collect()
    }

    /// How many buttons are still on the bar.
    pub fn shown_count(&self) -> usize {
        self.shown.iter().filter(|shown| **shown).count()
    }

    /// Which row is highlighted.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Whether row `index` is shown; `false` past the end.
    pub fn is_shown(&self, index: usize) -> bool {
        self.shown.get(index).copied().unwrap_or(false)
    }

    /// Flips the highlighted row.
    ///
    /// Unlike the plugin manager this needs no second step: nothing outside the
    /// dialog can refuse a button, so the flip is immediate and the window reads
    /// [`hidden`](Self::hidden) after it. The last button cannot be hidden --
    /// a bar with nothing on it is the `Toolbar` switch turned off, which is a
    /// row of its own, and a reader who lands there by pressing Space six times
    /// would be looking at an empty strip with no way back but this dialog.
    pub fn toggle(&mut self) {
        let Some(shown) = self.shown.get(self.selected).copied() else {
            return;
        };
        if shown && self.shown_count() <= 1 {
            return;
        }
        if let Some(row) = self.shown.get_mut(self.selected) {
            *row = !shown;
        }
    }

    /// Moves the highlight by `delta`, clamping at both ends.
    ///
    /// Clamping rather than wrapping, as everywhere else in this window: a list
    /// with a first and a last row should stop at them.
    pub fn move_selection(&mut self, delta: isize) {
        if self.shown.is_empty() {
            return;
        }
        let last = self.shown.len() - 1;
        self.selected = (self.selected as isize + delta).clamp(0, last as isize) as usize;
        self.clamp();
    }

    /// Moves the highlight by a screenful, for PageUp and PageDown.
    pub fn page(&mut self, pages: isize) {
        self.move_selection(pages * self.visible() as isize);
    }

    pub fn home(&mut self) {
        self.selected = 0;
        self.clamp();
    }

    pub fn end(&mut self) {
        self.selected = self.shown.len().saturating_sub(1);
        self.clamp();
    }

    /// Highlights `index`, for a click.
    pub fn set_selected(&mut self, index: usize) {
        if index < self.shown.len() {
            self.selected = index;
            self.clamp();
        }
    }

    /// Records the window size.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width, height);
        self.clamp();
    }

    /// Sets the localization the dialog's own words come from.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
    }

    /// How many rows are on screen at once.
    fn visible(&self) -> usize {
        if self.shown.is_empty() {
            return 0;
        }
        let screen = ((self.viewport.1 - 80.0) / self.line_height()) as usize;
        self.shown.len().min(MAX_ROWS).min(screen.max(1))
    }

    /// Keeps the highlight inside the drawn window, and the window inside the
    /// rows.
    fn clamp(&mut self) {
        let visible = self.visible();
        if visible == 0 {
            self.first = 0;
            self.selected = 0;
            return;
        }
        if self.selected < self.first {
            self.first = self.selected;
        }
        if self.selected >= self.first + visible {
            self.first = self.selected + 1 - visible;
        }
        self.first = self.first.min(self.shown.len().saturating_sub(visible));
    }

    /// The dialog's own translation of `text`.
    fn tr<'a>(&'a self, text: &'a str) -> &'a str {
        match &self.catalog {
            Some(catalog) => catalog.tr(text),
            None => text,
        }
    }

    /// The title, drawn on its own so it can use the label colour.
    pub fn title(&self) -> String {
        self.tr(TITLE).to_string()
    }

    /// The hint under the list.
    pub fn hint(&self) -> String {
        self.tr(HINT).to_string()
    }

    /// Every label this dialog can draw, for the coverage test.
    pub fn labels() -> Vec<&'static str> {
        vec![TITLE, HINT, SHOWN, HIDDEN]
    }

    /// The column the state word starts at.
    ///
    /// From the longest label of the bar rather than from this build's own list,
    /// so a button with a longer name than the rest does not push its state into
    /// the row below it.
    fn state_column(&self) -> usize {
        BUTTONS
            .iter()
            .map(|button| button.label.chars().count())
            .max()
            .unwrap_or(0)
            + STATE_GAP
    }

    /// The width the dialog occupies.
    pub fn width(&self) -> f32 {
        let widest = self
            .state_column()
            .saturating_add(self.tr(SHOWN).chars().count().max(6))
            .max(self.title().chars().count())
            .max(self.hint().chars().count());
        (widest as f32 * self.char_width + PADDING * 2.0)
            .max(WIDTH * crate::renderer::scale_of(self.metrics))
    }

    /// The height the dialog occupies: title, gap, rows, gap, hint.
    pub fn height(&self) -> f32 {
        let rows = self.visible().max(1) as f32;
        PADDING * 2.0 + (rows + 4.0) * self.line_height()
    }

    /// The top-left corner, centred in the window.
    fn origin(&self) -> (f32, f32) {
        let (width, height) = self.viewport;
        let left = ((width - self.width()) / 2.0).max(0.0);
        let top = ((height - self.height()) / 2.0).max(0.0);
        (left, top)
    }

    /// The row under `(x, y)` in window pixels.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.open {
            return None;
        }
        let (left, top) = self.origin();
        if x < left || x > left + self.width() {
            return None;
        }
        let rows_top = top + PADDING + self.line_height() * 2.0;
        if y < rows_top {
            return None;
        }
        let drawn = ((y - rows_top) / self.line_height()) as usize;
        if drawn >= self.visible() {
            return None;
        }
        let index = self.first + drawn;
        (index < self.shown.len()).then_some(index)
    }

    /// Shapes the title and the rows if they changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem) {
        if !self.open {
            return;
        }
        self.clamp();

        let title = self.title();
        if self.title_shaped != title {
            self.title.set_text(
                &title,
                &Attrs::new().family(self.family),
                shaping_for(&title),
                None,
            );
            self.title.shape_until_scroll(font_system, false);
            self.title_shaped = title;
        }

        let mut text = String::new();
        let column = self.state_column();
        let visible = self.visible();
        for (drawn, index) in (self.first..self.first + visible).enumerate() {
            if drawn > 0 {
                text.push('\n');
            }
            let Some(button) = BUTTONS.get(index) else {
                continue;
            };
            text.push_str(button.label);
            for _ in button.label.chars().count()..column {
                text.push(' ');
            }
            text.push_str(self.tr(if self.is_shown(index) { SHOWN } else { HIDDEN }));
        }
        // A blank line, then the hint, so the keys are always on screen.
        text.push_str("\n\n");
        text.push_str(&self.hint());
        if self.body_shaped != text {
            self.body.set_text(
                &text,
                &Attrs::new().family(self.family),
                shaping_for(&text),
                None,
            );
            self.body.shape_until_scroll(font_system, false);
            self.body_shaped = text;
        }
    }

    /// Queues the frame and the highlighted row.
    pub fn push_quads(&self, quads: &mut QuadRenderer, theme: &Theme) {
        if !self.open {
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

        if !self.shown.is_empty() {
            let rows_top = top + PADDING + self.line_height() * 2.0;
            let drawn = (self.selected.saturating_sub(self.first)) as f32;
            quads.push(
                left + 1.0,
                rows_top + drawn * self.line_height(),
                width - 2.0,
                self.line_height(),
                theme.menu_hover.to_linear(),
            );
        }
    }

    /// The text areas: the title, the rows and the hint.
    pub fn text_areas<'a>(&'a self, theme: &Theme) -> Vec<TextArea<'a>> {
        if !self.open {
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
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog() -> ToolbarList {
        ToolbarList::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    #[test]
    fn every_button_starts_shown() {
        let mut list = dialog();
        list.open(&[]);
        assert!(list.is_open());
        assert_eq!(list.shown_count(), BUTTONS.len());
        assert!(list.hidden().is_empty());
    }

    #[test]
    fn the_list_is_seeded_from_the_hidden_set() {
        let mut list = dialog();
        list.open(&["Find".to_string(), "Print".to_string()]);
        assert_eq!(list.shown_count(), BUTTONS.len() - 2);
        // In the bar's order, not the order the file happened to write.
        assert_eq!(list.hidden(), ["Print".to_string(), "Find".to_string()]);
        let find = BUTTONS
            .iter()
            .position(|button| button.label == "Find")
            .expect("Find");
        assert!(!list.is_shown(find));
        // A label the bar does not have is not an error: a file from a build
        // with more buttons than this one loses nothing but that button.
        list.open(&["No Such Button".to_string()]);
        assert!(list.hidden().is_empty());
    }

    #[test]
    fn space_flips_the_lit_row_and_answers_the_new_set() {
        let mut list = dialog();
        list.open(&[]);
        assert!(list.is_shown(0));
        list.toggle();
        assert!(!list.is_shown(0));
        assert_eq!(list.hidden(), [BUTTONS[0].label.to_string()]);
        list.toggle();
        assert!(list.is_shown(0));
        assert!(list.hidden().is_empty());
    }

    #[test]
    fn the_last_button_on_the_bar_cannot_be_hidden() {
        let mut list = dialog();
        list.open(&[]);
        // Hide every button but the first, then try to hide that one too.
        for _ in 1..BUTTONS.len() {
            list.move_selection(1);
            list.toggle();
        }
        assert_eq!(list.shown_count(), 1);
        list.home();
        assert!(list.is_shown(0));
        assert!(list.selected() == 0);
        list.toggle();
        // Refused: an empty bar is the Toolbar switch turned off, which is a
        // different row, and this dialog would be the only way back.
        assert!(list.is_shown(0));
        assert_eq!(list.shown_count(), 1);
    }

    #[test]
    fn the_highlight_stops_at_both_ends() {
        let mut list = dialog();
        list.open(&[]);
        list.move_selection(-1);
        assert_eq!(list.selected(), 0);
        list.end();
        assert_eq!(list.selected(), BUTTONS.len() - 1);
        list.move_selection(1);
        assert_eq!(list.selected(), BUTTONS.len() - 1);
        list.home();
        assert_eq!(list.selected(), 0);
    }

    #[test]
    fn a_list_longer_than_the_window_scrolls_the_highlight_into_view() {
        let mut list = dialog();
        list.open(&[]);
        list.set_viewport(1200.0, 800.0);
        list.end();
        assert_eq!(list.selected(), BUTTONS.len() - 1);
        let visible = list.visible();
        assert_eq!(list.first, BUTTONS.len() - visible);
    }

    #[test]
    fn a_click_lands_on_the_row_it_is_over() {
        let mut list = dialog();
        list.open(&[]);
        list.set_viewport(1200.0, 800.0);
        let (left, top) = list.origin();
        let rows_top = top + PADDING + list.line_height() * 2.0;
        let hit = list.row_at(left + 20.0, rows_top + list.line_height() * 1.5);
        assert_eq!(hit, Some(1));
        // Outside the frame, and below the last row, there is nothing to hit.
        assert_eq!(list.row_at(left - 5.0, rows_top + 4.0), None);
        assert_eq!(list.row_at(left + 20.0, rows_top + list.line_height() * 40.0), None);
    }

    #[test]
    fn the_two_state_words_follow_the_language() {
        let mut list = dialog();
        list.open(&[]);
        list.set_catalog(Some(
            crate::i18n::Catalog::load(&[nn_shared::i18n::source_localization()], "french.xml").expect("french"),
        ));
        assert_eq!(list.title(), "Boutons de la barre d'outils");
        assert_eq!(list.hint(), "Espace affiche ou masque, Échap ferme");
        // The buttons keep their English names: an icon has no label on it, and
        // the tooltip under the pointer is where a translated one shows.
        assert!(list.shown.len() == BUTTONS.len());
    }
}
