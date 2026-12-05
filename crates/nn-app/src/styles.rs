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

//! The Style Configurator.
//!
//! Notepad++'s version is a two-pane dialog: a language list on the left, a style
//! list on the right, and a font and colour picker under both. This is one list
//! with two panes behind it -- `Tab` walks them -- because a flat list is what
//! this dialog has always been and the second pane is one key away.
//!
//! The first pane is the sixteen colours the theme itself holds. The others are
//! the per-language tables a `stylers.xml` carries: one pane per table the file
//! names, and the set's own named default as the first of the sixteen -- the
//! name `Normal Text` is the pane's title, not a row. A table's pane is its nine
//! categories, which are the theme's first nine slots in the same order, so the
//! two panes cannot disagree about what a category is called.
//!
//! A category has three attributes the theme's slots do not: bold, italic and
//! underline. They are letters beside the hex value -- `#569CD6 B i u` -- and
//! `B`, `I` and `U` on the keyboard toggle the lit one of the row in front.
//!
//! What a key means is [`command_for`]'s, and the window's event loop asks it
//! rather than matching on the key itself: the mapping is the dialog's
//! vocabulary, the same letters the rows print, so a copy of it in the loop is
//! a copy that can go stale.
//!
//! Colours are chosen from a fixed palette rather than a full picker. A picker
//! means a hue wheel or three sliders and a hex field, which is a dialog of its
//! own; a palette is one row of swatches and covers every colour a syntax theme
//! actually uses. The palette is the one thing here that is a deliberate subset,
//! and it is written down rather than hidden.
//!
//! What the dialog edits and what it writes are two different moments. A theme
//! slot goes into the settings file the moment it changes, as it always has. A
//! table is held in the dialog until it closes, and written then, and only if
//! something changed: `Stylers::save` writes the model back, and a file a reader
//! only opened to look at has to come out the way it went in.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use glyphon::{TextArea, TextBounds};
use winit::keyboard::{Key, NamedKey};

use nn_core::stylers::Stylers;

use crate::quad::QuadRenderer;
use crate::theme::{step, step_colour, Rgb, Theme, ToGpu};

/// The width of the dialog, in pixels.
const WIDTH: f32 = 460.0;
/// Padding inside the frame.
const PADDING: f32 = 14.0;
/// The column the swatch starts at, in characters.
const SWATCH_COLUMN: usize = 16;
/// The column the hex value starts at, in characters. Far enough right that the
/// swatch sits in the gap rather than under the digits.
const VALUE_COLUMN: usize = 22;
/// The width of a swatch, in pixels.
const SWATCH_WIDTH: f32 = 34.0;

// `Slot`, the record of overrides and the theme they build moved to `nn-shared`
// in the hundred-and-seventeenth pass: which colours a user may change, what each
// is called and how an override is written into a theme are the same questions in
// a terminal, and the answer is the same `Theme`. The palette followed in the
// hundred-and-fifty-fourth, when the terminal's own configurator was written: two
// dialogs offering twenty-four colours have to offer the same twenty-four. What is
// left in this file is the dialog -- glyphs, a swatch grid, a caret -- which is the
// window's alone.
pub use nn_shared::theme::{effective_theme, record, Slot};

// The panes, the rows and the three attributes are `nn-shared`'s: a terminal
// offering a different set of tables from a window would be two answers to one
// question, and which panes a set has is a fact about the set.
pub use nn_shared::styles::{Attribute, Pane, Row};

/// What one key press asks of the dialog.
///
/// The vocabulary is here rather than in the window's event loop because it is
/// the dialog's own: `B`, `I` and `U` are the three letters the rows print,
/// `Tab` walks the panes the title names, and `Escape` is the box's one way
/// out. A handler that spelled them itself would be a second copy of that
/// list, and the copy is the one that goes stale when a row gains a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// The row above the lit one.
    Up,
    /// The row below it.
    Down,
    /// The colour before this one in the palette.
    Earlier,
    /// The colour after it.
    Later,
    /// The pane before the one in front.
    PreviousPane,
    /// The pane after it.
    NextPane,
    /// Flip one attribute of the row in front.
    Toggle(Attribute),
    /// Close the box, writing what it holds.
    Close,
    /// A key the dialog has no answer for.
    ///
    /// Still the dialog's: it is modal, so the key is consumed and goes no
    /// further. `Ignore` says "consumed", not "let it through".
    Ignore,
}

/// What `key` asks of the dialog; `shift` decides which way `Tab` walks.
///
/// Only `Tab` reads the modifier. `Left` and `Right` are a colour either way,
/// because a pane has one step in each direction and no second meaning to
/// give a held Shift.
pub fn command_for(key: &Key, shift: bool) -> Command {
    match key {
        Key::Named(NamedKey::ArrowUp) => Command::Up,
        Key::Named(NamedKey::ArrowDown) => Command::Down,
        Key::Named(NamedKey::ArrowLeft) => Command::Earlier,
        Key::Named(NamedKey::ArrowRight) => Command::Later,
        Key::Named(NamedKey::Tab) if shift => Command::PreviousPane,
        Key::Named(NamedKey::Tab) => Command::NextPane,
        Key::Named(NamedKey::Escape) => Command::Close,
        Key::Character(letter) => match letter.as_str() {
            "b" | "B" => Command::Toggle(Attribute::Bold),
            "i" | "I" => Command::Toggle(Attribute::Italic),
            "u" | "U" => Command::Toggle(Attribute::Underline),
            _ => Command::Ignore,
        },
        _ => Command::Ignore,
    }
}

/// The modal style list.
pub struct StyleConfigurator {
    open: bool,
    /// Which row of the pane in front is lit.
    selected: usize,
    /// Which pane is in front.
    pane: usize,
    /// The panes: the theme's colours first, then the set's tables.
    panes: Vec<Pane>,
    /// The theme being edited, so the dialog can show live colours.
    theme: Theme,
    /// The style tables being edited.
    ///
    /// A copy, held from the moment the dialog opens: the window applies it to
    /// both panes on every change so the text behind the box moves with it, and
    /// writes it to the file when the box closes.
    set: Stylers,
    /// Whether anything in the set has changed, which is what decides whether
    /// closing the dialog writes the file.
    dirty: bool,
    title: Buffer,
    title_shaped: String,
    body: Buffer,
    body_shaped: String,
    family: Family<'static>,
    /// The metrics the widget was last built with, so a density change can
    /// be told from the size already in hand.
    metrics: Metrics,
    char_width: f32,
    /// Window size, so the dialog can centre itself.
    viewport: (f32, f32),
}

impl StyleConfigurator {
    /// Builds a closed dialog.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        Self {
            open: false,
            selected: 0,
            pane: 0,
            panes: vec![Pane::Theme],
            theme: Theme::DARK,
            set: Stylers::new(nn_shared::styles::DEFAULT_STEM),
            dirty: false,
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
        // Lengths counted in characters -- a row's column, the box around a
        // label, the width a tab wants -- are measured with `char_width`, so the
        // width grows with the text instead of staying at the size the window
        // opened with.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.title.set_metrics(metrics);
        self.body.set_metrics(metrics);
    }

    /// The line height the widget was built with.
    ///
    /// Read from the metrics rather than kept beside them: a second copy is what
    /// left the rows and their highlight at the size the window opened at while
    /// the text around them grew.
    fn line_height(&self) -> f32 {
        self.metrics.line_height
    }

    /// Opens the dialog on a copy of `theme` and `set`.
    ///
    /// `language` is the document in front's language, and opening on that
    /// table when the set has one is what makes the dialog an answer to the
    /// question a reader came in with. A language the file does not name opens
    /// on the theme's own colours, because there is nothing of its own to edit.
    pub fn open(&mut self, theme: Theme, set: Stylers, language: Option<&str>) {
        self.theme = theme;
        self.selected = 0;
        self.dirty = false;
        let (panes, wanted) = nn_shared::styles::panes(&set, language);
        self.panes = panes;
        self.pane = wanted;
        self.set = set;
        self.open = true;
    }

    /// Closes the dialog, answering whether the set needs writing.
    ///
    /// The answer is taken before the flag is cleared so a caller cannot read it
    /// after: a dialog that closed over an unchanged file has nothing to save,
    /// and rewriting it would drop the rows a Notepad++ file carries beyond this
    /// model's nine categories.
    pub fn close(&mut self) -> bool {
        self.open = false;
        std::mem::take(&mut self.dirty)
    }

    /// Whether the dialog is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The theme as edited so far.
    pub fn theme(&self) -> Theme {
        self.theme
    }

    /// The style tables as edited so far.
    pub fn set(&self) -> &Stylers {
        &self.set
    }

    /// Whether the set has an edit the file does not have yet.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The pane in front.
    pub fn pane(&self) -> &Pane {
        self.panes.get(self.pane).unwrap_or(&Pane::Theme)
    }

    /// The pane's name, as the title shows it.
    pub fn pane_name(&self) -> String {
        nn_shared::styles::pane_name(&self.set, self.pane())
    }

    /// How many rows the pane in front has.
    pub fn row_count(&self) -> usize {
        nn_shared::styles::rows_in(self.pane())
    }

    /// The row in front.
    ///
    /// `None` for a closed dialog, and for a row past the end of a pane whose
    /// highlight outlived a `Tab`.
    pub fn row(&self, index: usize) -> Option<Row> {
        if !self.open {
            return None;
        }
        nn_shared::styles::row_at(self.pane(), index)
    }

    /// The highlighted row.
    pub fn selected_row(&self) -> Option<Row> {
        self.row(self.selected)
    }

    /// The highlighted row of the theme pane, for the one command that writes a
    /// slot straight into the settings file.
    pub fn selected_slot(&self) -> Option<Slot> {
        match self.selected_row() {
            Some(Row::Slot(slot)) => Some(slot),
            _ => None,
        }
    }

    /// The label a row is drawn with.
    ///
    /// The two panes share one list of names: a category is one of the theme's
    /// first nine slots, so `Keyword` means the same thing in both.
    pub fn label(&self, row: Row) -> &'static str {
        nn_shared::styles::label(row)
    }

    /// Records the window size, so the dialog can centre itself.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width, height);
    }

    /// Moves the highlight by `delta`, clamping inside the pane in front.
    pub fn move_selection(&mut self, delta: isize) {
        let last = self.row_count() as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, last.max(0)) as usize;
    }

    /// Highlights row `index`, for a click.
    pub fn set_selected(&mut self, index: usize) {
        if index < self.row_count() {
            self.selected = index;
        }
    }

    /// Steps to the next pane, wrapping at both ends, and lights the row that
    /// was lit when the dialog opened.
    pub fn step_pane(&mut self, delta: isize) -> bool {
        if self.panes.len() < 2 {
            return false;
        }
        let last = self.panes.len() as isize;
        self.pane = (((self.pane as isize + delta) % last + last) % last) as usize;
        let rows = self.row_count();
        if self.selected >= rows {
            self.selected = rows.saturating_sub(1);
        }
        true
    }

    /// The colour a row is drawn with: the theme's, or the set's for that
    /// language resolved against the theme.
    pub fn colour(&self, row: Row) -> Rgb {
        nn_shared::styles::colour(&self.set, self.pane(), row, &self.theme)
    }

    /// The attributes a category row carries.
    pub fn attributes(&self, row: Row) -> [bool; 3] {
        nn_shared::styles::attributes(&self.set, self.pane(), row)
    }

    /// The value drawn on the right of a row: the hex, and for a category the
    /// three attribute letters.
    pub fn value(&self, row: Row) -> String {
        nn_shared::styles::value(&self.set, self.pane(), row, &self.theme)
    }

    /// Steps the highlighted row's colour through the palette.
    ///
    /// Returns whether anything changed, so the caller can skip a redraw and a
    /// disk write when the colour is already at the end of the palette.
    pub fn adjust(&mut self, delta: i32) -> bool {
        let Some(row) = self.selected_row() else {
            return false;
        };
        match row {
            Row::Slot(slot) => match step(slot, &self.theme, delta) {
                Some(next) => {
                    slot.set(&mut self.theme, next);
                    true
                }
                // A colour at the end of the palette has nowhere to step, which
                // is also what `step` says when the answer would be where it
                // started.
                None => false,
            },
            Row::Category(_) => {
                let Some(next) = step_colour(self.colour(row), delta) else {
                    return false;
                };
                self.write_category(row, Some(next), None);
                true
            }
        }
    }

    /// Flips one attribute of the highlighted row.
    ///
    /// Nothing happens on the theme pane: a theme colour has no bold face, and
    /// the checkboxes belong to the table's own rows.
    pub fn toggle_attribute(&mut self, attribute: Attribute) -> bool {
        let Some(row @ Row::Category(_)) = self.selected_row() else {
            return false;
        };
        let old = nn_shared::styles::attributes(&self.set, self.pane(), row);
        let mut code = 0;
        for (index, kind) in [Attribute::Bold, Attribute::Italic, Attribute::Underline]
            .into_iter()
            .enumerate()
        {
            if old[index] {
                code |= kind.bit();
            }
        }
        let code = code ^ attribute.bit();
        self.write_category(row, None, Some(code));
        true
    }

    /// Records one category of the table in front.
    ///
    /// A row that had no entry is created with the colour the dialog is showing
    /// for it, so setting bold on an unnamed category does not lose the colour
    /// the reader was looking at. A colour is written with the attributes that
    /// were already there, and the other way round.
    fn write_category(&mut self, row: Row, colour: Option<Rgb>, code: Option<u8>) {
        let pane = self.pane().clone();
        if nn_shared::styles::write(&mut self.set, &pane, row, colour, code, &self.theme) {
            self.dirty = true;
        }
    }

    /// The width the dialog occupies.
    ///
    /// `WIDTH` is the width at the plain density; a display that asks for twice
    /// the text asks for twice the box, or the swatches and the hex values run
    /// past its right edge.
    pub fn width(&self) -> f32 {
        WIDTH * crate::renderer::scale_of(self.metrics)
    }

    /// The height the dialog occupies.
    pub fn height(&self) -> f32 {
        PADDING * 2.0 + (self.row_count() as f32 + 4.0) * self.line_height()
    }

    /// The top-left corner, centred in the window.
    fn origin(&self) -> (f32, f32) {
        let (width, height) = self.viewport;
        let left = ((width - self.width()) / 2.0).max(0.0);
        let top = ((height - self.height()) / 2.0).max(0.0);
        (left, top)
    }

    /// The row index under `(x, y)` in window pixels.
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
        let row = ((y - rows_top) / self.line_height()) as usize;
        (row < self.row_count()).then_some(row)
    }

    /// Shapes the title and the body if they changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem) {
        if !self.open {
            return;
        }
        let title = self.title_text();
        if self.title_shaped != title {
            self.title.set_text(
                &title,
                &Attrs::new().family(self.family),
                Shaping::Basic,
                None,
            );
            self.title.shape_until_scroll(font_system, false);
            self.title_shaped = title;
        }

        let mut text = String::new();
        for index in 0..self.row_count() {
            if index > 0 {
                text.push('\n');
            }
            let Some(row) = self.row(index) else {
                continue;
            };
            let label = self.label(row);
            text.push_str(label);
            for _ in label.chars().count()..VALUE_COLUMN {
                text.push(' ');
            }
            text.push_str(&self.value(row));
        }
        text.push_str("\n\n");
        text.push_str(self.hint());
        if text == self.body_shaped {
            return;
        }
        self.body.set_text(
            &text,
            &Attrs::new().family(self.family),
            Shaping::Basic,
            None,
        );
        self.body.shape_until_scroll(font_system, false);
        self.body_shaped = text;
    }

    /// Queues the frame, the selected row, and a swatch per row.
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

        let rows_top = top + PADDING + self.line_height() * 2.0;
        quads.push(
            left + 1.0,
            rows_top + self.selected as f32 * self.line_height(),
            width - 2.0,
            self.line_height(),
            theme.menu_hover.to_linear(),
        );

        // A swatch of the colour itself, left of the hex value. The hex is what
        // you copy; the swatch is what you read.
        let swatch_left = left + PADDING + SWATCH_COLUMN as f32 * self.char_width();
        for index in 0..self.row_count() {
            let Some(row) = self.row(index) else {
                continue;
            };
            let y = rows_top + index as f32 * self.line_height() + 3.0;
            quads.push(
                swatch_left,
                y,
                SWATCH_WIDTH,
                self.line_height() - 6.0,
                self.colour(row).to_linear(),
            );
        }
    }

    /// The text areas: the title, the rows, and the hint.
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

    /// The title, drawn separately so it can use the label colour.
    ///
    /// The pane's name is part of it, because the rows under it are a different
    /// list from one press of `Tab` to the next.
    pub fn title_text(&self) -> String {
        format!("Style Configurator -- {}", self.pane_name())
    }

    /// The hint line under the rows.
    pub fn hint(&self) -> &'static str {
        match self.pane() {
            Pane::Theme => "Up/Down select   Left/Right change   Tab tables   Esc save & close",
            Pane::Language(_) => "Left/Right colour   B I U attributes   Tab tables   Esc save & close",
        }
    }

    /// The hint line from the set's own words, for a caller that wants the
    /// shared sentence rather than the window's.
    pub fn shared_hint(&self) -> &'static str {
        nn_shared::styles::hint(self.pane())
    }

    /// The character width the dialog was built with.
    pub fn char_width(&self) -> f32 {
        self.char_width
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Rgb, PALETTE};
    use nn_core::stylers::{Category, LangStyles};
    use nn_core::{Rgb8, Style};

    fn dialog() -> StyleConfigurator {
        StyleConfigurator::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    /// A set with one table for Python, whose keyword colour is `colour`.
    fn python(colour: Rgb) -> Stylers {
        let mut set = Stylers::new("stylers");
        let mut table = LangStyles::new("python", "Python");
        table.set(
            nn_core::style::KEYWORD,
            Some(Category::new(
                Some(Rgb8::new(colour.0, colour.1, colour.2)),
                None,
            )),
        );
        set.tables.push(table);
        set
    }

    /// The dialog opened on the theme pane of the dark theme.
    fn opened() -> StyleConfigurator {
        let mut d = dialog();
        d.open(Theme::DARK, Stylers::new("stylers"), None);
        d
    }

    #[test]
    fn a_new_dialog_is_closed() {
        assert!(!dialog().is_open());
    }

    #[test]
    fn opening_copies_the_theme() {
        let mut d = dialog();
        d.open(Theme::LIGHT, Stylers::new("stylers"), None);
        assert!(d.is_open());
        assert_eq!(d.theme().background, Theme::LIGHT.background);
    }

    #[test]
    fn the_first_row_of_the_theme_pane_is_the_default_text_colour() {
        assert_eq!(dialog().selected_row(), None, "a closed dialog has no rows");
        let d = opened();
        assert_eq!(d.selected_row(), Some(Row::Slot(Slot::Default)));
        assert_eq!(d.pane(), &Pane::Theme);
        assert_eq!(d.pane_name(), "Theme colours");
    }

    #[test]
    fn selection_clamps_at_both_ends() {
        let mut d = opened();
        d.move_selection(-1);
        assert_eq!(d.selected_row(), Some(Row::Slot(Slot::Default)));
        d.move_selection(100);
        assert_eq!(d.selected_row(), Some(Row::Slot(Slot::LineNumber)));
    }

    #[test]
    fn adjusting_steps_through_the_palette() {
        let mut d = opened();
        d.set_selected(1); // Keyword
        let start = PALETTE
            .iter()
            .position(|&c| c == Slot::Keyword.get(&Theme::DARK))
            .expect("the dark keyword colour is in the palette");
        assert!(d.adjust(1));
        assert_eq!(Slot::Keyword.get(&d.theme()), PALETTE[start + 1]);
        assert!(d.adjust(1));
        assert_eq!(Slot::Keyword.get(&d.theme()), PALETTE[start + 2]);
        // A theme slot writes itself at once, so the dialog has nothing to save.
        assert!(!d.is_dirty());
    }

    #[test]
    fn adjusting_clamps_at_the_ends_of_the_palette() {
        let mut d = opened();
        d.set_selected(1);
        for _ in 0..PALETTE.len() {
            d.adjust(1);
        }
        assert_eq!(Slot::Keyword.get(&d.theme()), PALETTE[PALETTE.len() - 1]);
        assert!(!d.adjust(1));
    }

    #[test]
    fn a_colour_outside_the_palette_steps_to_an_end() {
        let mut d = dialog();
        let mut theme = Theme::DARK;
        Slot::Keyword.set(&mut theme, Rgb::new(1, 1, 1));
        d.open(theme, Stylers::new("stylers"), None);
        d.set_selected(1);
        assert!(d.adjust(1));
        assert_eq!(Slot::Keyword.get(&d.theme()), PALETTE[0]);
    }

    #[test]
    fn the_value_is_a_hex_triplet() {
        let mut d = dialog();
        let mut theme = Theme::DARK;
        Slot::Keyword.set(&mut theme, Rgb::new(0x56, 0x9C, 0xD6));
        d.open(theme, Stylers::new("stylers"), None);
        assert_eq!(d.value(Row::Slot(Slot::Keyword)), "#569CD6");
    }

    #[test]
    fn the_dialog_is_centred_in_the_window() {
        let mut d = opened();
        d.set_viewport(1000.0, 800.0);
        let (left, top) = d.origin();
        assert_eq!(left, (1000.0 - WIDTH) / 2.0);
        assert_eq!(top, (800.0 - d.height()) / 2.0);
    }

    #[test]
    fn row_at_maps_a_click_to_a_row() {
        let mut d = opened();
        d.set_viewport(1000.0, 800.0);
        let (left, top) = d.origin();
        let rows_top = top + PADDING + d.line_height() * 2.0;
        assert_eq!(d.row_at(left + 20.0, rows_top + 5.0), Some(0));
        assert_eq!(d.row_at(left + 20.0, rows_top + d.line_height() + 5.0), Some(1));
        assert_eq!(d.row_at(left + 20.0, rows_top - 5.0), None);
    }

    #[test]
    fn a_closed_dialog_has_no_rows() {
        assert_eq!(dialog().row_at(10.0, 10.0), None);
    }

    #[test]
    fn the_panes_are_the_theme_then_one_per_table() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        assert_eq!(d.pane(), &Pane::Theme);
        assert!(d.step_pane(1));
        assert_eq!(d.pane(), &Pane::Language("python".to_string()));
        assert_eq!(d.pane_name(), "Python");
        // Wrapping, both ways, and a set with nothing in it has one pane.
        assert!(d.step_pane(1));
        assert_eq!(d.pane(), &Pane::Theme);
        assert!(d.step_pane(-1));
        assert_eq!(d.pane(), &Pane::Language("python".to_string()));
        let mut empty = dialog();
        empty.open(Theme::DARK, Stylers::new("stylers"), None);
        assert!(!empty.step_pane(1));
    }

    #[test]
    fn the_dialog_opens_on_the_document_s_language_when_the_set_has_it() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(1, 2, 3)), Some("Python"));
        assert_eq!(d.pane(), &Pane::Language("python".to_string()));
        // A language the file does not name opens on the theme's own colours.
        let mut other = dialog();
        other.open(Theme::DARK, python(Rgb::new(1, 2, 3)), Some("Rust"));
        assert_eq!(other.pane(), &Pane::Theme);
    }

    #[test]
    fn a_table_pane_is_the_nine_categories_with_the_theme_s_names() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        assert_eq!(d.row_count(), nn_core::stylers::COUNT);
        for index in 0..d.row_count() {
            let row = d.row(index).expect("a row");
            assert_eq!(row, Row::Category(index as Style));
            // The label is the theme slot's, so the two panes agree.
            assert_eq!(d.label(row), Slot::ALL[index].label());
        }
        // And the keyword row shows the colour the file names.
        let keyword = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(d.value(keyword), "#112233 b i u");
        assert_eq!(d.colour(keyword), Rgb::new(0x11, 0x22, 0x33));
    }

    #[test]
    fn a_category_with_no_colour_is_drawn_with_the_theme_s_slot() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(1, 2, 3)), None);
        d.step_pane(1);
        let string = Row::Category(nn_core::style::STRING);
        assert_eq!(d.colour(string), Slot::String.get(&Theme::DARK));
    }

    #[test]
    fn a_language_row_changes_the_set_and_marks_it_dirty() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        d.set_selected(nn_core::style::KEYWORD as usize);
        assert!(!d.is_dirty());
        assert!(d.adjust(1));
        assert!(d.is_dirty());
        assert_ne!(
            d.set().own("python").and_then(|t| t.colour(nn_core::style::KEYWORD)),
            Some(Rgb8::new(0x11, 0x22, 0x33))
        );
        // The theme is untouched: a table's colour is not a theme slot.
        assert_eq!(d.theme(), Theme::DARK);
    }

    #[test]
    fn the_three_letters_toggle_the_attributes_of_a_language_row() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        d.set_selected(nn_core::style::KEYWORD as usize);
        let row = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(d.attributes(row), [false, false, false]);
        assert!(d.toggle_attribute(Attribute::Bold));
        assert_eq!(d.attributes(row), [true, false, false]);
        assert!(d.toggle_attribute(Attribute::Underline));
        assert_eq!(d.attributes(row), [true, false, true]);
        assert!(d.toggle_attribute(Attribute::Bold));
        assert_eq!(d.attributes(row), [false, false, true]);
        // The value column spells them out, lit and unlit.
        assert!(d.value(row).ends_with("b i U"));
        // And the colour the file named survived the toggles.
        assert_eq!(d.colour(row), Rgb::new(0x11, 0x22, 0x33));
        // A theme slot has no attributes at all.
        d.step_pane(1);
        d.set_selected(1);
        assert!(!d.toggle_attribute(Attribute::Bold));
    }

    #[test]
    fn an_unset_category_gains_the_colour_the_dialog_was_showing() {
        // Toggling bold on a category the file does not name has to keep the
        // colour the reader was looking at, or the row would jump to black.
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        d.set_selected(nn_core::style::COMMENT as usize);
        let shown = d.colour(Row::Category(nn_core::style::COMMENT));
        assert!(d.toggle_attribute(Attribute::Italic));
        let category = d
            .set()
            .own("python")
            .and_then(|t| t.category(nn_core::style::COMMENT))
            .expect("a category");
        assert_eq!(category.foreground, Some(Rgb8::new(shown.0, shown.1, shown.2)));
        assert_eq!(category.font_style(), Attribute::Italic.bit());
    }

    #[test]
    fn closing_answers_whether_the_file_needs_writing() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(1, 2, 3)), None);
        d.step_pane(1);
        assert!(!d.close(), "an untouched set has nothing to save");
        let mut changed = dialog();
        changed.open(Theme::DARK, python(Rgb::new(1, 2, 3)), None);
        changed.step_pane(1);
        changed.set_selected(1);
        assert!(changed.adjust(1));
        assert!(changed.close());
        // And the answer is given once: a second close has nothing to save.
        assert!(!changed.close());
    }

    #[test]
    fn a_table_written_back_reads_as_the_rows_the_dialog_showed() {
        // The whole loop the dialog promises: open, change a category, close,
        // and the rendered file is a set with that change in it.
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        d.set_selected(nn_core::style::KEYWORD as usize);
        d.toggle_attribute(Attribute::Bold);
        let rendered = d.set().render();
        let read_back = Stylers::parse(&rendered, "stylers");
        let table = read_back.own("Python").expect("the Python table");
        assert_eq!(table.label, "Python");
        let keyword = table
            .category(nn_core::style::KEYWORD)
            .expect("the keyword row");
        assert!(keyword.bold);
        assert_eq!(keyword.foreground, Some(Rgb8::new(0x11, 0x22, 0x33)));
    }

    /// A key the dialog is asked about, as an event's logical key.
    fn key(name: &str) -> Key {
        Key::Character(name.into())
    }

    #[test]
    fn the_arrows_step_the_row_and_the_colour() {
        let up = Key::Named(NamedKey::ArrowUp);
        let down = Key::Named(NamedKey::ArrowDown);
        let left = Key::Named(NamedKey::ArrowLeft);
        let right = Key::Named(NamedKey::ArrowRight);
        assert_eq!(command_for(&up, false), Command::Up);
        assert_eq!(command_for(&down, false), Command::Down);
        assert_eq!(command_for(&left, false), Command::Earlier);
        assert_eq!(command_for(&right, false), Command::Later);
        // Shift means nothing to any of the four: a row is up or down, and a
        // colour one step either way.
        assert_eq!(command_for(&up, true), Command::Up);
        assert_eq!(command_for(&right, true), Command::Later);
    }

    #[test]
    fn tab_walks_the_panes_and_shift_walks_them_back() {
        let tab = Key::Named(NamedKey::Tab);
        assert_eq!(command_for(&tab, false), Command::NextPane);
        assert_eq!(command_for(&tab, true), Command::PreviousPane);
    }

    #[test]
    fn the_three_letters_name_the_three_attributes() {
        // Both cases of each letter, because a reader who holds Shift to type a
        // capital gets the same light.
        assert_eq!(command_for(&key("b"), false), Command::Toggle(Attribute::Bold));
        assert_eq!(command_for(&key("B"), false), Command::Toggle(Attribute::Bold));
        assert_eq!(
            command_for(&key("i"), false),
            Command::Toggle(Attribute::Italic)
        );
        assert_eq!(
            command_for(&key("I"), false),
            Command::Toggle(Attribute::Italic)
        );
        assert_eq!(
            command_for(&key("u"), false),
            Command::Toggle(Attribute::Underline)
        );
        assert_eq!(
            command_for(&key("U"), false),
            Command::Toggle(Attribute::Underline)
        );
        // Three letters, three answers: a letter that flipped two bits would be
        // the bug this test exists for.
        for attribute in [Attribute::Bold, Attribute::Italic, Attribute::Underline] {
            let letter = attribute.letter(true);
            assert_eq!(Attribute::from_letter(letter), Some(attribute));
        }
    }

    #[test]
    fn escape_is_the_one_way_out() {
        assert_eq!(
            command_for(&Key::Named(NamedKey::Escape), false),
            Command::Close
        );
        // And it does not depend on the modifier either: there is nowhere to go
        // but out.
        assert_eq!(
            command_for(&Key::Named(NamedKey::Escape), true),
            Command::Close
        );
    }

    #[test]
    fn a_key_the_dialog_has_no_row_for_is_consumed_and_ignored() {
        // Modal: the dialog is still the one that answers, so `Ignore` means
        // "consumed", not "let the document behind have it".
        for ignored in [
            key("x"),
            key(" "),
            Key::Named(NamedKey::Enter),
            Key::Named(NamedKey::F1),
            Key::Named(NamedKey::Home),
        ] {
            assert_eq!(command_for(&ignored, false), Command::Ignore);
        }
    }

    #[test]
    fn a_run_of_keys_reaches_the_dialog_they_describe() {
        // The mapping and the dialog together: `Tab` to the table, `Down` to
        // the keyword row, `I` to its italic bit, and `Escape` to close owing
        // the file a write.
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        let keys = [
            (Key::Named(NamedKey::Tab), false),
            (Key::Named(NamedKey::ArrowDown), false),
            (key("i"), false),
        ];
        for (pressed, shift) in keys {
            match command_for(&pressed, shift) {
                Command::NextPane => {
                    d.step_pane(1);
                }
                Command::Down => d.move_selection(1),
                Command::Toggle(attribute) => {
                    d.toggle_attribute(attribute);
                }
                other => panic!("unexpected command {other:?}"),
            }
        }
        assert_eq!(d.pane(), &Pane::Language("python".to_string()));
        let row = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(d.selected_row(), Some(row));
        assert_eq!(d.attributes(row), [false, true, false]);
        assert!(matches!(command_for(&Key::Named(NamedKey::Escape), false), Command::Close));
        assert!(d.close(), "a toggle is an edit the file does not have");
    }
}
