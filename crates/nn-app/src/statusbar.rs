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

//! The status bar.
//!
//! Notepad++ puts the caret position, the selection size, the document length,
//! the encoding, and the line-ending mode along the bottom edge. It is the one
//! place where the editor tells you what it thinks the file is, so it is worth
//! having even though nothing on it is clickable yet.
//!
//! Two shaped buffers, one left-aligned and one right-aligned. Rebuilding them
//! only when the text changes keeps the bar free on the frames where nothing
//! moved, which is most of them.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use glyphon::{TextArea, TextBounds};
use nn_core::Editor;

use crate::i18n::Catalog;
use crate::quad::QuadRenderer;
use crate::text::shaping_for;
use crate::theme::{Theme, ToGpu};

/// A label of the right-hand run that a click can land on.
///
/// Three, because they are the three a reader points at to change something:
/// the encoding, the line ending and the insert/overwrite mode. The message
/// that takes their place is not one of them -- it is a sentence, and pressing
/// it would mean nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// The document's encoding, which opens the Encoding menu.
    Encoding,
    /// The line ending, which opens the menu holding EOL Conversion.
    Eol,
    /// `INS` or `OVR`, which switches the mode.
    Mode,
}

/// The bottom status strip.
pub struct StatusBar {
    left: Buffer,
    right: Buffer,
    left_text: String,
    right_text: String,
    /// The text currently shaped into each buffer, so a reshape is skipped when
    /// nothing changed.
    left_shaped: String,
    right_shaped: String,
    metrics: Metrics,
    family: Family<'static>,
    char_width: f32,
    /// Steps recorded so far, while a macro is being recorded.
    recording: Option<usize>,
    /// A one-off message that takes the place of the right-hand labels.
    message: Option<String>,
    /// The plugin's field, which stands in front of the labels until the plugin
    /// takes it back.
    ///
    /// Its own slot rather than a message: a message belongs to the editor and
    /// goes when the next one arrives, and a plugin saying `3 of 12 replaced`
    /// means it to stay while the reader looks at the lines it changed.
    plugin: Option<String>,
    /// Where each clickable field sits in `right_text`, as character offsets.
    ///
    /// Recorded while the text is built rather than searched for afterwards: the
    /// fields are the encoding, the ending and the mode, and a search for them
    /// would have to guess which `    ` run is a separator and which is part of
    /// a message.
    spans: Vec<(Field, usize, usize)>,
    /// The localization the labels are drawn from.
    ///
    /// `None` draws English. The labels are words -- "Ln", "length", "LARGE" --
    /// so a bar left in English under a translated menu bar is a second
    /// language on screen, which is the thing this prevents.
    catalog: Option<Catalog>,
}

impl StatusBar {
    /// Builds an empty bar.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        let mut left = Buffer::new_empty(metrics);
        left.set_size(None, None);
        left.set_text("", &Attrs::new().family(family), Shaping::Basic, None);
        let mut right = Buffer::new_empty(metrics);
        right.set_size(None, None);
        right.set_text("", &Attrs::new().family(family), Shaping::Basic, None);
        Self {
            left,
            right,
            left_text: String::new(),
            right_text: String::new(),
            left_shaped: String::new(),
            right_shaped: String::new(),
            metrics,
            family,
            char_width,
            recording: None,
            message: None,
            plugin: None,
            spans: Vec::new(),
            catalog: None,
        }
    }

    /// Rebuilds the bar at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        // Everything in this widget that is counted in characters -- a tab's
        // width, the column a value starts in, the box around a row -- is
        // measured with `char_width`, so the width has to grow with the text or
        // the box stays the size the window opened at and the labels run out of
        // it.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.left.set_metrics(metrics);
        self.right.set_metrics(metrics);
        // A label is shaped only when its text changes, so the texts these
        // buffers are holding have to look like they changed.
        self.left_shaped.clear();
        self.right_shaped.clear();
    }

    /// Swaps in a localization, or clears it with `None`.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
    }

    /// The translation of `english`, or `english` itself.
    fn tr<'a>(&'a self, english: &'a str) -> &'a str {
        match &self.catalog {
            Some(catalog) => catalog.tr(english),
            None => english,
        }
    }

    /// Shows a one-off message in place of the right-hand labels.
    ///
    /// The caller clears it; there is no timer here, so a message stays until
    /// the next keystroke rather than disappearing mid-read.
    pub fn set_message(&mut self, message: Option<String>) {
        self.message = message;
    }

    /// The message the bar is showing, if it is showing one.
    ///
    /// Read after the reports that write it: a sentence written after the frame
    /// that would show it needs one more frame, and this is how the caller knows
    /// to ask for one.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Sets or clears the plugin's field.
    ///
    /// `None` is a bar with no plugin in it, and `Some("")` is the same thing:
    /// a plugin that has taken its field back leaves no gap where it stood.
    pub fn set_plugin(&mut self, text: Option<String>) {
        self.plugin = text.filter(|text| !text.is_empty());
    }

    /// Shows or hides the recording indicator.
    ///
    /// `None` hides it; `Some(n)` shows the step count, which is the only
    /// feedback a recorder can give while it is running.
    pub fn set_recording(&mut self, steps: Option<usize>) {
        self.recording = steps;
    }

    /// Every label this bar can draw, for the coverage test.
    ///
    /// `INS` and `OVR` are absent on purpose: they are abbreviations rather than
    /// words, the same four glyphs in every language.
    pub fn labels() -> Vec<&'static str> {
        vec!["Ln:", "Col:", "Sel:", "length:", "lines:", "LARGE", "REC"]
    }

    /// The bar's text, as one line.
    ///
    /// The accessibility tree is the caller: a screen reader reads the status
    /// bar as a single label, and the two halves are only separate because they
    /// are drawn at opposite ends of the window.
    pub fn text(&self) -> String {
        match (&self.left_text, &self.right_text) {
            (left, right) if left.is_empty() => right.clone(),
            (left, right) if right.is_empty() => left.clone(),
            (left, right) => format!("{left}  {right}"),
        }
    }

    /// The field at `x`, with the bar drawn `width` wide and padded by
    /// `padding` at each end.
    ///
    /// The right-hand run is drawn as one shaped buffer, so a press is answered
    /// by arithmetic on the character offsets the run was built with rather than
    /// by measuring glyphs: the bar is monospaced, and a cell is `char_width`.
    pub fn field_at(&self, x: f32, width: f32, padding: f32) -> Option<Field> {
        if self.spans.is_empty() {
            return None;
        }
        let char = self.char_width.max(1.0);
        let right_width = self.right_text.chars().count() as f32 * char;
        let right_left = (width - padding - right_width).max(padding);
        let column = ((x - right_left) / char).floor();
        if column < 0.0 {
            return None;
        }
        let column = column as usize;
        self.spans
            .iter()
            .find(|(_, start, end)| *start <= column && column < *end)
            .map(|(field, _, _)| *field)
    }

    /// The height the bar occupies.
    pub fn height(&self, line_height: f32) -> f32 {
        line_height + 4.0
    }

    /// Recomputes the labels from the editor.
    pub fn update(&mut self, editor: &Editor) {
        let doc = &editor.doc;
        let caret = editor.caret();
        let line = doc.char_to_line(caret);
        let column = caret - doc.line_to_char(line);
        let selection = editor.selection_len();

        let (ln, col, sel, length, lines) = (
            self.tr("Ln:").to_string(),
            self.tr("Col:").to_string(),
            self.tr("Sel:").to_string(),
            self.tr("length:").to_string(),
            self.tr("lines:").to_string(),
        );
        self.left_text = format!(
            "{ln} {}, {col} {}    {sel} {}    {length} {}    {lines} {}",
            line + 1,
            column + 1,
            selection,
            doc.len_chars(),
            doc.len_lines(),
        );
        // The mode label is the document's, not the window's: Notepad++ keeps
        // insert/overwrite with the buffer, and a status bar that disagreed with
        // what the next keystroke does would be worse than no label at all.
        // Two-and-three-letter abbreviations, not words: `INS` and `OVR` are the
        // same four glyphs in every language the editor speaks, and translating
        // them would be inventing abbreviations rather than translating.
        let mode = if editor.overwrite() { "OVR" } else { "INS" };
        // A large file is unhighlighted and unfolded, and a user who does not
        // know that will think the editor is broken rather than thrifty.
        let large = if editor.is_large() {
            format!("    {}", self.tr("LARGE"))
        } else {
            String::new()
        };
        let rec = self.tr("REC").to_string();
        if let Some(message) = &self.message {
            self.right_text.clone_from(message);
            self.spans.clear();
            return;
        }
        // Built field by field rather than from one format string, because a
        // press on a label has to know where the label is: the offsets are
        // counted as the text is written, so the two can never drift.
        let mut parts: Vec<(Option<Field>, String)> = Vec::new();
        if let Some(plugin) = &self.plugin {
            parts.push((None, plugin.clone()));
        }
        if let Some(steps) = self.recording {
            parts.push((None, format!("{rec} {steps}")));
        }
        parts.push((Some(Field::Encoding), doc.encoding().name().to_string()));
        parts.push((Some(Field::Eol), doc.eol().name().to_string()));
        parts.push((Some(Field::Mode), format!("{mode}{large}")));
        self.right_text.clear();
        self.spans.clear();
        for (field, text) in parts {
            if !self.right_text.is_empty() {
                self.right_text.push_str("    ");
            }
            let start = self.right_text.chars().count();
            self.right_text.push_str(&text);
            if let Some(field) = field {
                self.spans.push((field, start, start + text.chars().count()));
            }
        }
    }

    /// Reshapes the labels if they changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem) {
        if self.left_text != self.left_shaped {
            self.left.set_text(
                &self.left_text,
                &Attrs::new().family(self.family),
                shaping_for(&self.left_text),
                None,
            );
            self.left.shape_until_scroll(font_system, false);
            self.left_shaped.clone_from(&self.left_text);
        }
        if self.right_text != self.right_shaped {
            self.right.set_text(
                &self.right_text,
                &Attrs::new().family(self.family),
                shaping_for(&self.right_text),
                None,
            );
            self.right.shape_until_scroll(font_system, false);
            self.right_shaped.clone_from(&self.right_text);
        }
    }

    /// Queues the bar background and its top border.
    pub fn push_quads(
        &self,
        quads: &mut QuadRenderer,
        width: f32,
        top: f32,
        line_height: f32,
        theme: &Theme,
    ) {
        let height = self.height(line_height);
        quads.push(
            0.0,
            top,
            width,
            height,
            theme.bar_background.to_linear(),
        );
        quads.push(0.0, top, width, 1.0, theme.bar_border.to_linear());
    }

    /// The text areas of the two labels.
    pub fn text_areas<'a>(
        &'a self,
        width: f32,
        top: f32,
        line_height: f32,
        padding: f32,
        theme: &Theme,
    ) -> Vec<TextArea<'a>> {
        let height = self.height(line_height);
        let bounds = TextBounds {
            left: 0,
            top: top as i32,
            right: width as i32,
            bottom: (top + height) as i32,
        };
        let right_width = self.right_text.chars().count() as f32 * self.char_width;
        let right_left = (width - padding - right_width).max(padding);
        // The left half stops where the right half starts rather than running to
        // the window's edge. A narrow window at a large scale would otherwise
        // draw the two runs on top of each other, and a number landing in the
        // middle of a label reads as neither. The cut falls on a whole character
        // because a boundary halfway through a glyph leaves half of it drawn,
        // which reads as one more label.
        let char = self.char_width.max(1.0);
        let cells = ((right_left - 2.0 * padding) / char).floor().max(0.0);
        let left_bounds = TextBounds {
            left: 0,
            top: top as i32,
            right: (padding + cells * char) as i32,
            bottom: (top + height) as i32,
        };
        let right = TextArea {
            buffer: &self.right,
            left: right_left,
            top: top + 2.0,
            scale: 1.0,
            bounds,
            default_color: theme.bar_label.to_cosmic(),
            custom_glyphs: &[],
        };
        // A message takes the whole bar. The labels it would otherwise sit
        // beside are a caret position and a length, and a sentence that had to
        // squeeze past them reads as one more label: `Ln: 1, Col: No Such
        // Face`. They come back on the keystroke that clears the message, which
        // is the next thing the reader does.
        if self.message.is_some() {
            return vec![right];
        }
        vec![
            TextArea {
                buffer: &self.left,
                left: padding,
                top: top + 2.0,
                scale: 1.0,
                bounds: left_bounds,
                default_color: theme.bar_label.to_cosmic(),
                custom_glyphs: &[],
            },
            right,
        ]
    }

    /// The metrics the bar was built with.
    pub fn metrics(&self) -> Metrics {
        self.metrics
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::Document;

    fn bar() -> StatusBar {
        StatusBar::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    fn editor() -> Editor {
        Editor::new(Document::from_text("hello\n"))
    }

    #[test]
    fn the_right_side_reports_the_encoding_and_line_ending() {
        let mut bar = bar();
        bar.update(&editor());
        assert!(bar.right_text.contains("UTF-8"));
        assert!(bar.right_text.contains("INS"));
    }

    #[test]
    fn a_press_on_a_label_lands_on_the_field_it_names() {
        let mut bar = bar();
        bar.update(&editor());
        // The run is right-aligned and monospaced, so a column is a position in
        // the text: the test reads the offsets out of the text itself rather
        // than counting characters by hand.
        let width = 400.0;
        let padding = 10.0;
        let char = 8.0;
        let text = bar.right_text.clone();
        let cells = text.chars().count() as f32;
        let left = width - padding - cells * char;
        let column = |needle: &str| text.find(needle).expect("a label") as f32;
        let at = |cell: f32| bar.field_at(left + cell * char, width, padding);
        assert_eq!(at(column("UTF-8")), Some(Field::Encoding));
        assert_eq!(at(column("UTF-8") + 4.0), Some(Field::Encoding));
        assert_eq!(at(column("LF")), Some(Field::Eol));
        assert_eq!(at(column("INS")), Some(Field::Mode));
        assert_eq!(at(cells - 1.0), Some(Field::Mode), "the last cell");
        // A separator column is not a field, and neither is the space to the
        // left of the run.
        assert_eq!(at(column("UTF-8") + 5.0), None, "the four spaces");
        assert_eq!(bar.field_at(left - char, width, padding), None);
        // A message takes the labels' place, so there is nothing to press.
        bar.set_message(Some("saved".to_string()));
        bar.update(&editor());
        assert_eq!(bar.field_at(left, width, padding), None);
    }

    #[test]
    fn a_message_takes_the_whole_bar() {
        // Two runs normally: the caret's position on the left, the document's
        // encoding on the right. A message replaces the right run's text, and
        // the left one steps aside rather than being read as its first words.
        let mut bar = bar();
        bar.update(&editor());
        let theme = Theme::DARK;
        assert_eq!(bar.text_areas(400.0, 0.0, 20.0, 10.0, &theme).len(), 2);
        bar.set_message(Some("saved".to_string()));
        bar.update(&editor());
        assert_eq!(bar.text_areas(400.0, 0.0, 20.0, 10.0, &theme).len(), 1);
    }

    #[test]
    fn a_message_can_be_read_back_and_cleared() {
        // The application asks after the reports whether anything was said: a
        // sentence written after the frame that would show it needs one more
        // frame, and this is the question that asks for it.
        let mut bar = bar();
        assert_eq!(bar.message(), None);
        bar.set_message(Some("saved".to_string()));
        assert_eq!(bar.message(), Some("saved"));
        bar.set_message(None);
        assert_eq!(bar.message(), None);
    }

    #[test]
    fn a_plugin_writes_a_field_in_front_of_the_labels() {
        let mut bar = bar();
        bar.set_plugin(Some("3 of 12 replaced".to_string()));
        bar.update(&editor());
        // In front of the labels, which keep the far end for themselves.
        assert!(
            bar.right_text.starts_with("3 of 12 replaced    UTF-8"),
            "{:?}",
            bar.right_text
        );
        // Its own field rather than a label: a press there lands on nothing.
        assert!(
            bar.spans.iter().all(|(_, start, _)| *start > 0),
            "{:?}",
            bar.spans
        );
        // An empty string is the plugin taking its field back: the bar starts
        // where it did before, with no gap left where the text stood.
        bar.set_plugin(Some(String::new()));
        bar.update(&editor());
        assert!(bar.right_text.starts_with("UTF-8"), "{:?}", bar.right_text);
        // A message is still the whole right side while it is up, and the
        // plugin's field comes back afterwards rather than being spent.
        bar.set_plugin(Some("busy".to_string()));
        bar.set_message(Some("saved".to_string()));
        bar.update(&editor());
        assert_eq!(bar.right_text, "saved");
        bar.set_message(None);
        bar.update(&editor());
        assert!(bar.right_text.starts_with("busy"), "{:?}", bar.right_text);
    }

    #[test]
    fn the_mode_label_follows_the_document() {
        let mut bar = bar();
        let mut ed = editor();
        bar.update(&ed);
        assert!(bar.right_text.ends_with("INS"));
        ed.set_overwrite(true);
        bar.update(&ed);
        assert!(bar.right_text.ends_with("OVR"));
    }

    #[test]
    fn a_large_file_says_so() {
        let mut bar = bar();
        let text = "a".repeat(nn_core::LARGE_FILE_CHARS + 1);
        let ed = Editor::new(Document::from_text(&text));
        bar.update(&ed);
        assert!(bar.right_text.ends_with("LARGE"), "{}", bar.right_text);
    }

    #[test]
    fn a_message_takes_the_place_of_the_right_side() {
        let mut bar = bar();
        bar.set_message(Some("Imported 3 shortcuts".into()));
        bar.update(&editor());
        assert_eq!(bar.right_text, "Imported 3 shortcuts");
    }

    #[test]
    fn clearing_the_message_brings_the_labels_back() {
        let mut bar = bar();
        bar.set_message(Some("Imported 3 shortcuts".into()));
        bar.update(&editor());
        bar.set_message(None);
        bar.update(&editor());
        assert!(bar.right_text.contains("UTF-8"));
    }

    #[test]
    fn the_recording_indicator_outranks_the_labels_but_not_a_message() {
        let mut bar = bar();
        bar.set_recording(Some(4));
        bar.update(&editor());
        assert!(bar.right_text.starts_with("REC 4"));
        bar.set_message(Some("Imported".into()));
        bar.update(&editor());
        assert_eq!(bar.right_text, "Imported");
    }

    #[test]
    fn the_two_halves_do_not_draw_over_each_other() {
        let mut bar = bar();
        bar.update(&editor());
        let theme = Theme::default();
        // A window narrow enough that the two runs would meet at eight pixels a
        // character: the left half is clipped where the right half begins.
        let areas = bar.text_areas(240.0, 0.0, 20.0, 8.0, &theme);
        assert_eq!(areas.len(), 2);
        assert!(
            (areas[0].bounds.right as f32) <= areas[1].left,
            "left ends at {} and right starts at {}",
            areas[0].bounds.right,
            areas[1].left
        );
        // A window wide enough for both gives the left half the room back.
        let wide = bar.text_areas(1200.0, 0.0, 20.0, 8.0, &theme);
        assert!(wide[0].bounds.right > 600, "{}", wide[0].bounds.right);
        assert!(wide[1].left > wide[0].bounds.right as f32);
    }
}
