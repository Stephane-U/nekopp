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

//! The Generate dialog of the Tools menu: a text to hash, and its digest.
//!
//! Notepad++'s `Tools > MD5 > Generate...` is a small window with the text on
//! top, the hash under it and a Copy button. This is that window, drawn in the
//! overlay pass every other dialog here uses: a title naming the algorithm, one
//! editable field, the digest under it and one button.
//!
//! An empty field means the document in front. That is not the manual's rule --
//! its field starts empty and its digest starts empty with it -- but it is what
//! this build did before the dialog existed, where `Generate...` hashed the
//! whole buffer and copied it, and a reader who presses the row twice should get
//! the same answer twice. So the field draws the words "the document" while it
//! is empty, and the digest under it is that document's.
//!
//! The dialog never touches the clipboard or the document: the window hands it
//! the text to start from and reads back what to copy, which is the split the
//! preferences panel uses for the settings and for the same reason -- a widget
//! that owns the clipboard is a widget that has to be trusted with it.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics};
use glyphon::{TextArea, TextBounds};
use nn_core::hash::Hash;

use crate::findbar::TextField;
use crate::i18n::Catalog;
use crate::quad::QuadRenderer;
use crate::text::shaping_for;
use crate::theme::{Rgb, Theme, ToGpu};

/// Padding inside the frame, on all four sides.
const PADDING: f32 = 14.0;
/// The gap between the last line of text and the button.
const BUTTON_GAP: f32 = 14.0;
/// The button's size, in pixels.
const BUTTON_WIDTH: f32 = 88.0;
const BUTTON_HEIGHT: f32 = 26.0;
/// The narrowest the box gets, so a short digest still looks like a box.
const MIN_WIDTH: f32 = 320.0;
/// The label on the button.
const COPY: &str = "Copy";
/// What the field says while it is empty: the document is what is hashed.
const DOCUMENT: &str = "the document";
/// The keys, under the digest.
const HINT: &str = "Enter copies, Esc closes";
/// What the hint becomes once the button or Enter has been pressed.
const COPIED: &str = "Copied";

/// The centred Generate dialog.
pub struct HashDialog {
    /// Window size, so the box can be centred.
    viewport: (f32, f32),
    open: bool,
    /// Which digest the title names.
    hash: Hash,
    /// The text to hash, empty meaning the document in front.
    field: TextField,
    /// The digest of that text, computed by the window.
    digest: String,
    /// Whether the last press copied it, so the hint can say so.
    copied: bool,
    title: Buffer,
    title_shaped: String,
    body: Buffer,
    body_shaped: String,
    button: Buffer,
    button_shaped: String,
    family: Family<'static>,
    /// The metrics the widget was last built with, so a density change can
    /// be told from the size already in hand.
    metrics: Metrics,
    char_width: f32,
    /// The colours the body was shaped with, so a theme change reshapes it.
    shaped: Option<(Rgb, Rgb)>,
    catalog: Option<Catalog>,
}

impl HashDialog {
    /// Builds a closed dialog.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        Self {
            viewport: (0.0, 0.0),
            open: false,
            hash: Hash::Md5,
            field: TextField::new(metrics, family),
            digest: String::new(),
            copied: false,
            title: Buffer::new_empty(metrics),
            title_shaped: String::new(),
            body: Buffer::new_empty(metrics),
            body_shaped: String::new(),
            button: Buffer::new_empty(metrics),
            button_shaped: String::new(),
            family,
            metrics,
            char_width,
            shaped: None,
            catalog: None,
        }
    }

    /// Rebuilds the dialog at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        // Lengths counted in characters -- the field's caret, the box around a
        // label -- are measured with `char_width`, so the width grows with the
        // text instead of staying at the size the window opened with.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.title.set_metrics(metrics);
        self.body.set_metrics(metrics);
        self.button.set_metrics(metrics);
    }

    /// Sets the localization the dialog's own words come from.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
    }

    /// Every label this dialog can draw, for the coverage test.
    pub fn labels() -> Vec<&'static str> {
        vec![COPY, DOCUMENT, HINT, COPIED]
    }

    /// Opens the dialog for `hash` with an empty field.
    pub fn open(&mut self, hash: Hash) {
        self.hash = hash;
        self.field.set_text("");
        self.digest.clear();
        self.copied = false;
        self.open = true;
        self.body_shaped.clear();
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Which digest the dialog is about.
    pub fn hash(&self) -> Hash {
        self.hash
    }

    /// The text in the field, empty meaning the document.
    pub fn text(&self) -> &str {
        self.field.text()
    }

    /// The digest the window worked out for that text.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Records the digest the window computed, and starts the hint again.
    pub fn set_digest(&mut self, digest: String) {
        if self.digest != digest {
            self.digest = digest;
            self.copied = false;
        }
    }

    /// Marks the digest as copied, so the hint says so until the next edit.
    pub fn mark_copied(&mut self) {
        self.copied = true;
    }

    /// Whether the last press copied the digest.
    pub fn copied(&self) -> bool {
        self.copied
    }

    /// Inserts a character at the caret.
    pub fn insert_char(&mut self, c: char) {
        self.field.insert(c);
        self.copied = false;
    }

    pub fn backspace(&mut self) {
        self.field.backspace();
        self.copied = false;
    }

    pub fn delete(&mut self) {
        self.field.delete();
        self.copied = false;
    }

    pub fn left(&mut self) {
        self.field.left();
    }

    pub fn right(&mut self) {
        self.field.right();
    }

    pub fn home(&mut self) {
        self.field.home();
    }

    pub fn end(&mut self) {
        self.field.end();
    }

    /// Selects the whole field, so typing over a pasted text is one keystroke.
    pub fn select_all(&mut self) {
        self.field.select_all();
    }

    /// Records the window size, so the box can centre itself.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width, height);
    }

    /// The dialog's own translation of `text`.
    fn tr<'a>(&'a self, text: &'a str) -> &'a str {
        match &self.catalog {
            Some(catalog) => catalog.tr(text),
            None => text,
        }
    }

    /// The title: the algorithm's name, which is not translatable.
    pub fn title(&self) -> String {
        self.hash.name().to_string()
    }

    /// The row the field is drawn on, which is what an empty field says.
    fn field_row(&self) -> String {
        if self.field.text().is_empty() {
            self.tr(DOCUMENT).to_string()
        } else {
            self.field.text().to_string()
        }
    }

    /// The hint under the digest.
    pub fn hint(&self) -> String {
        if self.copied {
            format!("{}  {}", self.tr(COPIED), self.tr(HINT))
        } else {
            self.tr(HINT).to_string()
        }
    }

    /// The width the dialog occupies.
    ///
    /// Measured from the widest line, because a SHA-512 digest is a hundred and
    /// twenty-eight characters and a box sized for MD5 would clip it.
    pub fn width(&self) -> f32 {
        let longest = [
            self.title().chars().count(),
            self.field_row().chars().count(),
            self.digest.len(),
            self.hint().chars().count(),
            self.tr(COPY).chars().count(),
        ]
        .into_iter()
        .max()
        .unwrap_or(0);
        (longest as f32 * self.char_width + PADDING * 2.0)
            .max(MIN_WIDTH * crate::renderer::scale_of(self.metrics))
    }

    /// The height the dialog occupies: title, gap, three body rows, gap,
    /// button.
    pub fn height(&self) -> f32 {
        if !self.open {
            return 0.0;
        }
        let line = self.metrics.line_height;
        let button = BUTTON_HEIGHT * crate::renderer::scale_of(self.metrics);
        PADDING + line * 2.0 + line * 3.0 + BUTTON_GAP + button + PADDING
    }

    /// The left edge: centred, and pinned to zero when the window is narrower
    /// than the box.
    pub fn box_left(&self) -> f32 {
        ((self.viewport.0 - self.width()) / 2.0).max(0.0)
    }

    /// The top edge: centred, and pinned to zero when the window is shorter
    /// than the box.
    pub fn box_top(&self) -> f32 {
        ((self.viewport.1 - self.height()) / 2.0).max(0.0)
    }

    /// The y where the digest's row starts.
    fn digest_top(&self) -> f32 {
        self.box_top() + PADDING + self.metrics.line_height * 3.0
    }

    /// The Copy button as `(left, top, width, height)`.
    pub fn button_rect(&self) -> (f32, f32, f32, f32) {
        let width = self.button_width();
        let height = BUTTON_HEIGHT * crate::renderer::scale_of(self.metrics);
        let left = self.box_left() + self.width() - PADDING - width;
        let top = self.box_top() + self.height() - PADDING - height;
        (left, top, width, height)
    }

    /// The button's width, wider when the translated label is longer.
    fn button_width(&self) -> f32 {
        let text = self.tr(COPY).chars().count() as f32 * self.char_width;
        (text + PADDING * 2.0).max(BUTTON_WIDTH * crate::renderer::scale_of(self.metrics))
    }

    /// Whether `(x, y)` is on the Copy button.
    pub fn copy_hit(&self, x: f32, y: f32) -> bool {
        if !self.open {
            return false;
        }
        let (left, top, width, height) = self.button_rect();
        x >= left && x < left + width && y >= top && y < top + height
    }

    /// Whether `(x, y)` is anywhere on the box.
    ///
    /// A click outside dismisses, which is what every dialog does and what a
    /// user tries first when they cannot find the button.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        if !self.open {
            return false;
        }
        let left = self.box_left();
        let top = self.box_top();
        x >= left && x < left + self.width() && y >= top && y < top + self.height()
    }

    /// The caret as `(left, top, width, height)`, when the field has the caret.
    ///
    /// A rectangle rather than a character, because the theme's caret is a
    /// rectangle in the document and a dialog that drew a `|` would be the only
    /// place in the window where a caret is a glyph.
    pub fn caret_rect(&self) -> (f32, f32, f32, f32) {
        let left = self.box_left()
            + PADDING
            + self.field.caret() as f32 * self.char_width;
        let top = self.box_top() + PADDING + self.metrics.line_height * 2.0;
        (left, top, 1.0, self.metrics.line_height - 2.0)
    }

    /// Shapes the title, the body and the button if they changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem, theme: &Theme) {
        if !self.open {
            return;
        }
        self.field.refresh(font_system, self.family);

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

        let body = format!("{}\n\n{}", self.field_row(), self.digest);
        let key = (theme.menu_text, theme.link);
        if self.body_shaped != body || self.shaped != Some(key) {
            self.body.set_text(
                &body,
                &Attrs::new()
                    .family(self.family)
                    .color(theme.menu_text.to_cosmic()),
                shaping_for(&body),
                None,
            );
            self.body.shape_until_scroll(font_system, false);
            self.body_shaped = body;
            self.shaped = Some(key);
        }

        let hint = self.hint();
        if self.button_shaped != hint {
            self.button.set_text(
                &hint,
                &Attrs::new().family(self.family),
                shaping_for(&hint),
                None,
            );
            self.button.shape_until_scroll(font_system, false);
            self.button_shaped = hint;
        }
    }

    /// Queues the frame, the button, its border and the caret.
    pub fn push_quads(&self, quads: &mut QuadRenderer, theme: &Theme) {
        if !self.open {
            return;
        }
        let left = self.box_left();
        let top = self.box_top();
        let width = self.width();
        let height = self.height();

        quads.push(left, top, width, height, theme.menu_background.to_linear());
        let border = theme.menu_border.to_linear();
        quads.push(left, top, width, 1.0, border);
        quads.push(left, top + height - 1.0, width, 1.0, border);
        quads.push(left, top, 1.0, height, border);
        quads.push(left + width - 1.0, top, 1.0, height, border);

        // The field's own box, so the line a reader types into looks like one.
        let field_top = top + PADDING + self.metrics.line_height * 2.0;
        quads.push(
            left + 1.0,
            field_top,
            width - 2.0,
            self.metrics.line_height,
            theme.bar_background.to_linear(),
        );

        let (bx, by, bw, bh) = self.button_rect();
        quads.push(bx, by, bw, bh, theme.menu_hover.to_linear());
        quads.push(bx, by, bw, 1.0, border);
        quads.push(bx, by + bh - 1.0, bw, 1.0, border);
        quads.push(bx, by, 1.0, bh, border);
        quads.push(bx + bw - 1.0, by, 1.0, bh, border);

        let (cx, cy, cw, ch) = self.caret_rect();
        quads.push(cx, cy, cw, ch, theme.caret.to_linear());
    }

    /// The text areas: the title, the field with the digest, and the button.
    pub fn text_areas<'a>(&'a self, theme: &Theme) -> Vec<TextArea<'a>> {
        if !self.open {
            return Vec::new();
        }
        let left = self.box_left();
        let top = self.box_top();
        let bounds = TextBounds {
            left: left as i32,
            top: top as i32,
            right: (left + self.width()) as i32,
            bottom: (top + self.height()) as i32,
        };
        let (bx, by, bw, bh) = self.button_rect();
        let label_width = self.tr(COPY).chars().count() as f32 * self.char_width;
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
                top: top + PADDING + self.metrics.line_height * 2.0,
                scale: 1.0,
                bounds,
                default_color: theme.menu_text.to_cosmic(),
                custom_glyphs: &[],
            },
            // The button's own label, drawn from a second buffer so it can be
            // centred in its box rather than left-aligned with the text.
            TextArea {
                buffer: &self.button,
                left: bx + (bw - label_width) / 2.0,
                top: by + (bh - self.metrics.line_height) / 2.0,
                scale: 1.0,
                bounds,
                default_color: theme.menu_text.to_cosmic(),
                custom_glyphs: &[],
            },
        ]
    }

    /// The copy button's label, for the accessibility tree and for tests.
    pub fn button_label(&self) -> String {
        self.tr(COPY).to_string()
    }

    /// The y of the digest row, for tests.
    pub fn digest_row_top(&self) -> f32 {
        self.digest_top()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog() -> HashDialog {
        HashDialog::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    /// The font system the shaper needs, built once per test.
    fn shaper() -> FontSystem {
        let mut font_system = FontSystem::new();
        font_system.db_mut().load_system_fonts();
        font_system
    }

    #[test]
    fn a_closed_dialog_takes_no_space() {
        let d = dialog();
        assert!(!d.is_open());
        assert_eq!(d.height(), 0.0);
        assert!(!d.contains(10.0, 10.0));
    }

    #[test]
    fn opening_clears_the_field_and_names_the_algorithm() {
        let mut d = dialog();
        d.open(Hash::Sha256);
        assert!(d.is_open());
        assert_eq!(d.title(), "SHA-256");
        assert_eq!(d.text(), "");
        // An empty field is the document, and it says so rather than drawing a
        // blank line that looks like a bug.
        assert_eq!(d.field_row(), "the document");
        assert_eq!(d.hash(), Hash::Sha256);
    }

    #[test]
    fn typing_fills_the_field_and_the_window_records_the_digest() {
        let mut d = dialog();
        d.open(Hash::Md5);
        for ch in "abc".chars() {
            d.insert_char(ch);
        }
        assert_eq!(d.text(), "abc");
        assert_eq!(d.field_row(), "abc");
        // The digest is the window's answer, not the dialog's computation.
        d.set_digest("900150983cd24fb0d6963f7d28e17f72".to_string());
        assert_eq!(d.digest(), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn editing_after_a_copy_takes_the_word_away() {
        let mut d = dialog();
        d.open(Hash::Md5);
        d.set_digest("d41d8cd98f00b204e9800998ecf8427e".to_string());
        assert_eq!(d.hint(), "Enter copies, Esc closes");
        d.mark_copied();
        assert!(d.copied());
        assert!(d.hint().starts_with("Copied"), "{}", d.hint());
        // A keystroke means the digest under the hint is about to change, so the
        // word would be a lie.
        d.insert_char('a');
        assert!(!d.copied());
        assert_eq!(d.hint(), "Enter copies, Esc closes");
        // And so does a new digest.
        d.mark_copied();
        d.set_digest("0cc175b9c0f1b6a831c399e269772661".to_string());
        assert!(!d.copied());
    }

    #[test]
    fn the_caret_moves_with_the_arrow_keys_and_the_rect_follows() {
        let mut d = dialog();
        d.open(Hash::Md5);
        for ch in "abc".chars() {
            d.insert_char(ch);
        }
        let far = d.caret_rect().0;
        d.home();
        let home = d.caret_rect().0;
        assert!(home < far);
        // One character is one cell of the monospace grid, which is what makes
        // the caret land between two letters rather than on one.
        d.right();
        assert_eq!(d.caret_rect().0, home + 8.0);
        d.end();
        assert_eq!(d.caret_rect().0, far);
        // The field can be cleared in one keystroke, which is how a pasted text
        // makes room for a typed one.
        d.select_all();
        d.insert_char('z');
        assert_eq!(d.text(), "z");
    }

    #[test]
    fn the_box_is_wide_enough_for_the_longest_algorithm() {
        let mut d = dialog();
        d.open(Hash::Md5);
        let short = d.width();
        d.open(Hash::Sha512);
        d.set_digest("a".repeat(128));
        assert!(d.width() > short);
        // The narrowest it gets is the floor, not the MD5 width.
        d.open(Hash::Md5);
        assert!(d.width() >= MIN_WIDTH);
    }

    #[test]
    fn the_copy_button_sits_in_the_bottom_right_corner() {
        let mut d = dialog();
        d.open(Hash::Md5);
        d.set_viewport(1200.0, 800.0);
        let (left, top, width, height) = d.button_rect();
        assert_eq!(left + width, d.box_left() + d.width() - PADDING);
        assert_eq!(top + height, d.box_top() + d.height() - PADDING);
        assert!(d.copy_hit(left + 2.0, top + 2.0));
        assert!(!d.copy_hit(left - 2.0, top + 2.0));
        // A click on the box is not a click on the button, and a click outside
        // the box is neither.
        assert!(d.contains(d.box_left() + 4.0, d.box_top() + 4.0));
        assert!(!d.contains(d.box_left() - 4.0, d.box_top() + 4.0));
    }

    #[test]
    fn a_localization_translates_the_words_it_owns() {
        let mut d = dialog();
        d.open(Hash::Md5);
        d.set_catalog(Some(
            crate::i18n::Catalog::load(&[nn_shared::i18n::source_localization()], "french.xml").expect("french"),
        ));
        assert_eq!(d.button_label(), "Copier");
        assert_eq!(d.field_row(), "le document");
        assert_eq!(d.hint(), "Entrée copie, Échap ferme");
        // The title is the algorithm, which is the same word everywhere.
        assert_eq!(d.title(), "MD5");
    }

    #[test]
    fn prepare_shapes_the_three_buffers() {
        let mut d = dialog();
        d.open(Hash::Md5);
        d.set_digest("900150983cd24fb0d6963f7d28e17f72".to_string());
        d.set_viewport(1200.0, 800.0);
        let theme = Theme::default();
        d.prepare(&mut shaper(), &theme);
        assert_eq!(d.text_areas(&theme).len(), 3);
    }
}
