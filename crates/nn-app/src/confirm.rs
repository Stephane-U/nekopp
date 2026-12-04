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

//! The question box: one sentence, two or three buttons, no text field.
//!
//! Notepad++ asks "Save file?" in a Win32 message box. There is no message box
//! here, so this is the same centred overlay the About box draws -- a frame, a
//! sentence that wraps, and a row of buttons -- with the one difference that
//! matters: the answer is the box's whole purpose, so the buttons are reachable
//! from the keyboard as well as the pointer, and Escape is always the cancel.
//!
//! The labels come in with the question rather than being fixed here, because
//! the box is asked about closing a file today and would be asked about
//! overwriting one tomorrow; a widget that knew the words would need a variant
//! per question. The first letter of each label is its accelerator, which is
//! what `Alt`-less message boxes have taught people to type.
//!
//! The narrowest box is `MIN_WIDTH`, and a sentence longer than `WRAP` columns
//! is wrapped rather than widening the box: a path can be three lines long, and
//! a dialog as wide as the screen is worse than a tall one.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics};
use glyphon::{TextArea, TextBounds};

use crate::i18n::Catalog;
use crate::quad::QuadRenderer;
use crate::text::shaping_for;
use crate::theme::{Rgb, Theme, ToGpu};

/// Padding inside the frame, on all four sides.
const PADDING: f32 = 14.0;
/// The gap between the last line of the sentence and the buttons.
const BUTTON_GAP: f32 = 14.0;
/// The narrowest a button gets, so "Save" and "Don't Save" look like buttons.
const BUTTON_WIDTH: f32 = 88.0;
const BUTTON_HEIGHT: f32 = 26.0;
/// The gap between two buttons.
const BUTTON_GAP_X: f32 = 8.0;
/// The narrowest the box gets, so a short question still looks like a box.
const MIN_WIDTH: f32 = 380.0;
/// How many columns a sentence is wrapped to.
const WRAP: usize = 64;

/// The centred question box.
pub struct Confirm {
    /// Window size, so the box can be centred.
    viewport: (f32, f32),
    open: bool,
    /// The sentence, one entry per line it takes.
    message: Vec<String>,
    /// The labels as they were asked for, and as they are drawn: the second is
    /// the first through the catalog, and it is kept because a box that is open
    /// when the language changes has to be laid out in the new one.
    asked: Vec<String>,
    labels: Vec<String>,
    /// Which button the keyboard is on.
    chosen: usize,
    /// The answer Escape gives, which is the last button unless a caller says
    /// otherwise.
    cancel: usize,
    body: Buffer,
    buttons: Vec<Buffer>,
    /// The colours the buffers were shaped with, or `None` before they were.
    shaped: Option<(Rgb, Rgb)>,
    family: Family<'static>,
    /// The metrics the widget was last built with, so a density change can be
    /// told from the size already in hand.
    metrics: Metrics,
    char_width: f32,
    /// The localization the box's words come from.
    catalog: Option<Catalog>,
}

impl Confirm {
    /// Builds a closed question box.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        Self {
            viewport: (0.0, 0.0),
            open: false,
            message: Vec::new(),
            asked: Vec::new(),
            labels: Vec::new(),
            chosen: 0,
            cancel: 0,
            body: Buffer::new_empty(metrics),
            buttons: Vec::new(),
            shaped: None,
            family,
            metrics,
            char_width,
            catalog: None,
        }
    }

    /// Rebuilds the box at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        // Lengths counted in characters -- a row's column, the width a label
        // wants -- are measured with `char_width`, so the box grows with the
        // text instead of staying at the size the window opened with.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.body.set_metrics(metrics);
        for button in &mut self.buttons {
            button.set_metrics(metrics);
        }
        self.shaped = None;
    }

    /// Swaps in a localization, or clears it with `None`.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
        if self.open {
            self.translate();
            self.shaped = None;
        }
    }

    /// Puts `asked` through the catalog into `labels`.
    fn translate(&mut self) {
        self.labels = self
            .asked
            .iter()
            .map(|label| match &self.catalog {
                Some(catalog) => catalog.tr(label).to_string(),
                None => label.clone(),
            })
            .collect();
    }

    /// Asks `message`, answered by the buttons `answers`.
    ///
    /// The first answer is the chosen one, which is the one a dialog usually
    /// puts first: a reader who presses Enter has said yes, and a reader who did
    /// not read the box has said it too, so the safe answer has to be the one
    /// that is *not* chosen. Every caller here passes the destructive answer
    /// second for that reason.
    pub fn ask(&mut self, message: &str, answers: &[&str]) {
        self.ask_cancelling(message, answers, answers.len().saturating_sub(1));
    }

    /// The same question, with `cancel` as the answer Escape gives.
    ///
    /// The last answer is the way out for every box of three, which is why
    /// [`Confirm::ask`] means exactly that. A box of two where neither answer is
    /// Cancel has to say so: asking whether to reload a file that changed under
    /// an open buffer, Escape must mean `Keep`, and the answer that loses the
    /// buffer must not be the one a key pressed to dismiss things gives.
    pub fn ask_cancelling(&mut self, message: &str, answers: &[&str], cancel: usize) {
        self.cancel = cancel.min(answers.len().saturating_sub(1));
        self.message = wrap(message, WRAP);
        self.asked = answers.iter().map(|answer| answer.to_string()).collect();
        self.translate();
        self.buttons = (0..self.labels.len())
            .map(|_| Buffer::new_empty(self.metrics))
            .collect();
        self.chosen = 0;
        self.open = true;
        self.shaped = None;
    }

    /// Hides the box without answering it.
    pub fn close(&mut self) {
        self.open = false;
        self.labels.clear();
        self.asked.clear();
        self.message.clear();
        self.buttons.clear();
        self.chosen = 0;
        self.cancel = 0;
    }

    /// Whether the box is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The sentence, one entry per line.
    pub fn message(&self) -> &[String] {
        &self.message
    }

    /// The buttons as they are drawn, in order.
    pub fn answers(&self) -> &[String] {
        &self.labels
    }

    /// Which button the keyboard is on.
    pub fn chosen(&self) -> usize {
        self.chosen
    }

    /// Moves the keyboard to another button, wrapping at both ends.
    ///
    /// Wrapping rather than stopping: a three-button row is short enough that
    /// Tab through it should come round again, which is what every dialog of
    /// this shape does.
    pub fn move_chosen(&mut self, delta: isize) {
        if self.labels.is_empty() {
            return;
        }
        let count = self.labels.len() as isize;
        let at = (self.chosen as isize + delta).rem_euclid(count);
        self.chosen = at as usize;
    }

    /// The button a letter names, if one of them starts with it.
    ///
    /// The first letter is the accelerator, and it is read off the label rather
    /// than fixed here: "Save", "Sauvegarder" and "Speichern" are all `S`, and a
    /// table of letters would have to be translated with them. A letter no label
    /// starts with is looked for at the start of the words after the first, which
    /// is what gives `Yes to All` a letter of its own where `Yes` has taken `Y`.
    pub fn answer_for(&self, letter: char) -> Option<usize> {
        let letter = letter.to_lowercase().next()?;
        let starts = |word: &str| {
            word.chars()
                .next()
                .is_some_and(|first| first.to_lowercase().eq([letter]))
        };
        self.labels
            .iter()
            .position(|label| label.split_whitespace().next().is_some_and(starts))
            .or_else(|| {
                self.labels
                    .iter()
                    .position(|label| label.split_whitespace().skip(1).any(starts))
            })
    }

    /// The last answer, which Escape gives: Cancel, by the callers' ordering.
    pub fn cancel_index(&self) -> usize {
        self.cancel.min(self.labels.len().saturating_sub(1))
    }

    /// Records the window size, so the box can be centred in it.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width, height);
    }

    /// The width the box occupies.
    fn width(&self) -> f32 {
        let longest = self
            .message
            .iter()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        let buttons = self.total_button_width() + PADDING * 2.0;
        (longest as f32 * self.char_width + PADDING * 2.0)
            .max(buttons)
            .max(MIN_WIDTH * crate::renderer::scale_of(self.metrics))
    }

    /// The row of buttons, left to right, as `(left, width)` inside the box.
    fn button_row(&self) -> Vec<(f32, f32)> {
        let mut row = Vec::with_capacity(self.labels.len());
        let mut left = self.width() - PADDING;
        for label in self.labels.iter().rev() {
            let width = self.button_width(label);
            left -= width;
            row.push((left, width));
            left -= BUTTON_GAP_X * crate::renderer::scale_of(self.metrics);
        }
        row.reverse();
        row
    }

    /// Every button's width, plus the gaps between them.
    fn total_button_width(&self) -> f32 {
        let gaps = BUTTON_GAP_X * crate::renderer::scale_of(self.metrics)
            * self.labels.len().saturating_sub(1) as f32;
        self.labels
            .iter()
            .map(|label| self.button_width(label))
            .sum::<f32>()
            + gaps
    }

    /// One button's width: its label plus the padding on both sides.
    fn button_width(&self, label: &str) -> f32 {
        let text = label.chars().count() as f32 * self.char_width;
        (text + PADDING * 2.0).max(BUTTON_WIDTH * crate::renderer::scale_of(self.metrics))
    }

    /// The height the box occupies.
    fn height(&self, line_height: f32) -> f32 {
        if !self.open {
            return 0.0;
        }
        let rows = self.message.len() as f32;
        let button = BUTTON_HEIGHT * crate::renderer::scale_of(self.metrics);
        PADDING + rows * line_height + BUTTON_GAP + button + PADDING
    }

    /// The left edge: centred, and pinned to zero when the window is narrower
    /// than the box.
    fn left(&self) -> f32 {
        ((self.viewport.0 - self.width()) / 2.0).max(0.0)
    }

    /// The top edge: centred, and pinned to zero when the window is shorter
    /// than the box.
    fn top(&self, line_height: f32) -> f32 {
        ((self.viewport.1 - self.height(line_height)) / 2.0).max(0.0)
    }

    /// Button `index` as `(left, top, width, height)`, in window coordinates.
    ///
    /// The row is laid out inside the box, so the box's own left edge is added
    /// here: the frame is centred in the window, and a button placed at its
    /// box-relative offset would be drawn at the left edge of the window with
    /// the question somewhere out in the middle of it.
    pub fn button_rect(&self, index: usize, line_height: f32) -> Option<(f32, f32, f32, f32)> {
        let (left, width) = *self.button_row().get(index)?;
        let height = BUTTON_HEIGHT * crate::renderer::scale_of(self.metrics);
        let top = self.top(line_height) + self.height(line_height) - PADDING - height;
        Some((self.left() + left, top, width, height))
    }

    /// Which button `(x, y)` is on, if any.
    pub fn hit(&self, x: f32, y: f32, line_height: f32) -> Option<usize> {
        if !self.open {
            return None;
        }
        (0..self.labels.len()).find(|&index| {
            self.button_rect(index, line_height)
                .is_some_and(|(left, top, width, height)| {
                    x >= left && x < left + width && y >= top && y < top + height
                })
        })
    }

    /// Rebuilds the shaped buffers if the content or the theme changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem, theme: &Theme) {
        if !self.open {
            return;
        }
        let key = (theme.menu_text, theme.menu_hover);
        if self.shaped == Some(key) {
            return;
        }
        self.shaped = Some(key);
        let attrs = Attrs::new()
            .family(self.family)
            .color(theme.menu_text.to_cosmic());
        self.body.set_text(
            &self.message.join("\n"),
            &attrs,
            shaping_for(&self.message.join("\n")),
            None,
        );
        self.body.shape_until_scroll(font_system, false);
        for (button, label) in self.buttons.iter_mut().zip(&self.labels) {
            button.set_text(label, &attrs, shaping_for(label), None);
            button.shape_until_scroll(font_system, false);
        }
    }

    /// Queues the frame, and a filled box behind the button the keyboard is on.
    pub fn push_quads(&self, quads: &mut QuadRenderer, line_height: f32, theme: &Theme) {
        if !self.open {
            return;
        }
        let left = self.left();
        let top = self.top(line_height);
        let width = self.width();
        let height = self.height(line_height);
        quads.push(
            left,
            top,
            width,
            height,
            theme.menu_background.to_linear(),
        );
        let border = theme.menu_border.to_linear();
        quads.push(left, top, width, 1.0, border);
        quads.push(left, top + height - 1.0, width, 1.0, border);
        quads.push(left, top, 1.0, height, border);
        quads.push(left + width - 1.0, top, 1.0, height, border);
        for index in 0..self.labels.len() {
            let Some((bx, by, bw, bh)) = self.button_rect(index, line_height) else {
                continue;
            };
            // The chosen button is filled, so the row says which one Enter
            // takes without a second mark beside it.
            if index == self.chosen {
                quads.push(bx, by, bw, bh, theme.menu_hover.to_linear());
            }
            quads.push(bx, by, bw, 1.0, border);
            quads.push(bx, by + bh - 1.0, bw, 1.0, border);
            quads.push(bx, by, 1.0, bh, border);
            quads.push(bx + bw - 1.0, by, 1.0, bh, border);
        }
    }

    /// The text areas: the sentence, and each button's label centred in it.
    pub fn text_areas<'a>(&'a self, line_height: f32, theme: &Theme) -> Vec<TextArea<'a>> {
        if !self.open {
            return Vec::new();
        }
        let left = self.left();
        let top = self.top(line_height);
        let bounds = TextBounds {
            left: left as i32,
            top: top as i32,
            right: (left + self.width()) as i32,
            bottom: (top + self.height(line_height)) as i32,
        };
        let mut areas = vec![TextArea {
            buffer: &self.body,
            left: left + PADDING,
            top: top + PADDING,
            scale: 1.0,
            bounds,
            default_color: theme.menu_text.to_cosmic(),
            custom_glyphs: &[],
        }];
        for (index, buffer) in self.buttons.iter().enumerate() {
            let Some((bx, by, bw, bh)) = self.button_rect(index, line_height) else {
                continue;
            };
            // Centred by measurement rather than by padding the string with
            // spaces: the family is monospaced today, but a proportional one
            // would make the spaces the wrong width.
            let label_width = self.labels[index].chars().count() as f32 * self.char_width;
            areas.push(TextArea {
                buffer,
                left: bx + (bw - label_width) / 2.0,
                top: by + (bh - line_height) / 2.0,
                scale: 1.0,
                bounds,
                default_color: theme.menu_text.to_cosmic(),
                custom_glyphs: &[],
            });
        }
        areas
    }
}

/// `text` split into lines of at most `columns` characters, cut between words.
///
/// A word longer than the whole line -- a path, usually -- is left long rather
/// than broken: a path cut in the middle is a path the reader has to reassemble
/// in their head, and the box is measured from the longest line anyway.
fn wrap(text: &str, columns: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if line.is_empty() {
            line.push_str(word);
            continue;
        }
        if line.chars().count() + 1 + word.chars().count() <= columns {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(std::mem::take(&mut line));
            line.push_str(word);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: f32 = 20.0;
    const W: f32 = 1000.0;
    const H: f32 = 700.0;

    fn boxed() -> Confirm {
        let mut confirm = Confirm::new(Metrics::new(15.0, LINE), Family::Monospace, 8.0);
        confirm.set_viewport(W, H);
        confirm.ask(
            "Save changes to notes.txt?",
            &["Save", "Don't Save", "Cancel"],
        );
        confirm
    }

    #[test]
    fn the_question_wraps_between_words() {
        let lines = wrap("the quick brown fox jumps over the lazy dog", 12);
        assert_eq!(
            lines,
            vec![
                "the quick".to_string(),
                "brown fox".to_string(),
                "jumps over".to_string(),
                "the lazy dog".to_string(),
            ]
        );
        // A word longer than the line is left whole.
        assert_eq!(wrap("0123456789abcdef", 4), vec!["0123456789abcdef".to_string()]);
    }

    #[test]
    fn the_box_is_centred_and_its_buttons_sit_inside_the_frame() {
        let confirm = boxed();
        assert!(confirm.is_open());
        let height = confirm.height(LINE);
        assert!(confirm.left() > 0.0 && confirm.left() + confirm.width() < W);
        assert!(confirm.top(LINE) > 0.0 && confirm.top(LINE) + height < H);
        // Three buttons, left to right, each inside the frame, none overlapping.
        let mut previous = confirm.left() + PADDING - 1.0;
        for index in 0..3 {
            let (left, top, width, height) = confirm.button_rect(index, LINE).expect("a button");
            assert!(
                left >= confirm.left() + PADDING - 1.0,
                "button {index} is drawn left of the frame's padding"
            );
            assert!(left > previous, "button {index} overlaps the one before it");
            assert!(left + width <= confirm.left() + confirm.width() - PADDING + 1.0);
            assert!(top >= confirm.top(LINE) + confirm.height(LINE) - PADDING - height - 1.0);
            assert!(top + height <= confirm.top(LINE) + confirm.height(LINE) - PADDING + 1.0);
            previous = left + width;
        }
    }

    #[test]
    fn a_click_names_the_button_under_it_and_anywhere_else_names_none() {
        let confirm = boxed();
        for index in 0..3 {
            let (left, top, width, height) = confirm.button_rect(index, LINE).expect("a button");
            let hit = confirm.hit(left + width / 2.0, top + height / 2.0, LINE);
            assert_eq!(hit, Some(index));
        }
        assert_eq!(confirm.hit(2.0, 2.0, LINE), None, "outside the box");
    }

    #[test]
    fn the_keyboard_walks_the_row_and_the_first_letter_reaches_a_button() {
        let mut confirm = boxed();
        assert_eq!(confirm.chosen(), 0);
        confirm.move_chosen(1);
        assert_eq!(confirm.chosen(), 1);
        confirm.move_chosen(1);
        assert_eq!(confirm.chosen(), 2);
        // Past the end comes round to the start, and before it to the end.
        confirm.move_chosen(1);
        assert_eq!(confirm.chosen(), 0);
        confirm.move_chosen(-1);
        assert_eq!(confirm.chosen(), 2);
        assert_eq!(confirm.answer_for('s'), Some(0));
        assert_eq!(confirm.answer_for('D'), Some(1));
        assert_eq!(confirm.answer_for('c'), Some(2));
        assert_eq!(confirm.answer_for('z'), None);
        assert_eq!(confirm.cancel_index(), 2, "Cancel is the last answer");
    }

    #[test]
    fn a_later_word_gives_the_fourth_answer_a_letter_of_its_own() {
        // The bulk close's box: `Yes` and `Yes to All` share their first letter,
        // so the long label is reached by the `A` in the words after the first.
        let mut confirm = boxed();
        confirm.ask(
            "Save changes to notes.txt?",
            &["Yes", "No", "Cancel", "Yes to All"],
        );
        assert_eq!(confirm.answer_for('y'), Some(0), "`Y` is `Yes`");
        assert_eq!(confirm.answer_for('n'), Some(1));
        assert_eq!(confirm.answer_for('c'), Some(2));
        assert_eq!(confirm.answer_for('A'), Some(3), "`A` is `Yes to All`");
        // A letter no word of any label starts with still names nothing.
        assert_eq!(confirm.answer_for('z'), None);
    }

    #[test]
    fn a_box_with_no_cancel_answer_names_its_own_way_out() {
        // The reload question: `Keep` and `Reload`, and neither of them is the
        // way out of a box. Escape must give `Keep`, because the other answer
        // throws the buffer away and Escape is the key pressed to dismiss things.
        let mut confirm = boxed();
        confirm.ask_cancelling(
            "asked.txt changed on disk. Reload it?",
            &["Keep", "Reload"],
            0,
        );
        assert_eq!(confirm.cancel_index(), 0);
        assert_eq!(confirm.chosen(), 0, "Enter answers the first button");
        // A box that asks the ordinary way keeps the last answer for Escape.
        confirm.ask("Close it?", &["Save", "Don't Save", "Cancel"]);
        assert_eq!(confirm.cancel_index(), 2);
        // A cancel index past the row is clamped rather than panicking.
        confirm.ask_cancelling("Close it?", &["Save", "Cancel"], 9);
        assert_eq!(confirm.cancel_index(), 1);
    }

    #[test]
    fn closing_the_box_forgets_the_question() {
        let mut confirm = boxed();
        confirm.close();
        assert!(!confirm.is_open());
        assert!(confirm.answers().is_empty());
        assert!(confirm.message().is_empty());
        assert_eq!(confirm.hit(500.0, 350.0, LINE), None);
    }
}
