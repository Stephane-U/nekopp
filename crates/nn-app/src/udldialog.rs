// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, version 3.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
// FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for
// more details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! The Define Your Language dialog.
//!
//! Notepad++'s version is a dropdown of the languages an installation has, an
//! `Ext.:` field beside it and four buttons -- `Create New...`, `Save as...`,
//! `Rename`, `Remove` -- over a tabbed form that edits one definition's
//! keywords, colours and folding words. This is the top half of it: the list,
//! the two fields and the four buttons. What the tabs edit is the definition
//! file's business, and the reference keeps the Styler as a row of its own.
//!
//! The rules live in [`nn_shared::udlform`], so the terminal offers the same
//! five operations with the same refusals in the same words. What is here is
//! the drawing and the keys: a list of rows with the highlighted one lit, two
//! editable fields with a shared caret, and four buttons whose boxes answer the
//! pointer.
//!
//! A row that stands for XML that could not be read is listed and is not
//! pickable. It is drawn like the others because the list is one column of
//! names and a second style would need a second buffer; the words of the row
//! already say what happened, and the highlight refuses to land on it.
//!
//! The list is paged rather than scrolled: a window of `MAX_ROWS` rows around
//! the selection, because a box measured by its list would grow past the bottom
//! of the window on an installation with thirty languages. The same paging the
//! Preferences panel uses, for the same reason.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics};
use glyphon::{TextArea, TextBounds};
use nn_core::udl::UdlSet;
use nn_shared::udlform::{self, Form, Row};
use winit::keyboard::{Key, NamedKey};

use crate::findbar::TextField;
use crate::quad::QuadRenderer;
use crate::text::shaping_for;
use crate::theme::{Rgb, Theme, ToGpu};

/// The width of the dialog, in pixels, before the rows make it wider.
const WIDTH: f32 = 520.0;
/// Padding inside the frame, on all four sides.
const PADDING: f32 = 14.0;
/// The column the extensions start at, in characters.
const EXT_COLUMN: usize = 26;
/// How many rows of the list fit before it is paged.
const MAX_ROWS: usize = 12;
/// The column the two fields start at, in characters.
const FIELD_COLUMN: usize = 7;
/// The button's size, in pixels.
const BUTTON_WIDTH: f32 = 92.0;
const BUTTON_HEIGHT: f32 = 26.0;
/// The gap between the fields and the buttons, and between the buttons and the
/// hint.
const BUTTON_GAP: f32 = 12.0;

/// Which of the two fields the typing goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// The language's name.
    Name,
    /// The extensions it claims.
    Extensions,
}

impl Field {
    /// The other one, for `Tab`.
    pub fn next(self) -> Field {
        match self {
            Field::Name => Field::Extensions,
            Field::Extensions => Field::Name,
        }
    }

    /// The label drawn beside it.
    pub fn label(self) -> &'static str {
        match self {
            Field::Name => udlform::NAME_LABEL,
            Field::Extensions => udlform::EXT_LABEL,
        }
    }
}

/// One of the four buttons, in the order [`udlform::BUTTONS`] lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Create,
    SaveAs,
    Rename,
    Remove,
}

impl Button {
    /// The four, in the order the row draws them.
    pub const ALL: [Button; 4] = [
        Button::Create,
        Button::SaveAs,
        Button::Rename,
        Button::Remove,
    ];

    /// Where the button stands in [`Button::ALL`].
    pub fn index(self) -> usize {
        match self {
            Button::Create => 0,
            Button::SaveAs => 1,
            Button::Rename => 2,
            Button::Remove => 3,
        }
    }

    /// The button at that place.
    pub fn at(index: usize) -> Option<Button> {
        Button::ALL.get(index).copied()
    }

    /// The word on it, which is the manual's own.
    pub fn label(self) -> &'static str {
        udlform::BUTTONS[self.index()]
    }
}

/// What one key press asks of the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Up,
    Down,
    /// Move the typing to the other field.
    NextField,
    /// Put this character in the lit field.
    Insert(char),
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    /// Apply the two fields to the language in front: `Enter`, and `Rename`.
    Apply,
    /// Add a language from the fields.
    Create,
    /// Copy the language in front under the fields' name.
    SaveAs,
    /// Remove the language in front.
    Remove,
    /// Save, if anything changed, and close.
    Close,
    /// A key the dialog has no answer for; it is consumed all the same.
    Ignore,
}

/// What `key` asks of the dialog.
///
/// The vocabulary is here rather than in the window's event loop because it is
/// the dialog's own, and a copy of it in the loop is a copy that goes stale. A
/// letter typed into a field is `Insert`, so the four operations are chords:
/// `Ctrl+N`, `Ctrl+S`, `Ctrl+R` and `Ctrl+X`.
pub fn command_for(key: &Key, ctrl: bool) -> Command {
    match key {
        Key::Named(NamedKey::ArrowUp) => Command::Up,
        Key::Named(NamedKey::ArrowDown) => Command::Down,
        Key::Named(NamedKey::Tab) => Command::NextField,
        Key::Named(NamedKey::Enter) => Command::Apply,
        Key::Named(NamedKey::Escape) => Command::Close,
        Key::Named(NamedKey::Backspace) => Command::Backspace,
        Key::Named(NamedKey::Delete) => Command::Delete,
        Key::Named(NamedKey::ArrowLeft) => Command::Left,
        Key::Named(NamedKey::ArrowRight) => Command::Right,
        Key::Named(NamedKey::Home) => Command::Home,
        Key::Named(NamedKey::End) => Command::End,
        Key::Character(letter) if ctrl => match letter.to_ascii_lowercase().as_str() {
            "n" => Command::Create,
            "s" => Command::SaveAs,
            "r" => Command::Apply,
            "x" => Command::Remove,
            _ => Command::Ignore,
        },
        Key::Character(text) => match text.chars().next() {
            Some(ch) if !ch.is_control() => Command::Insert(ch),
            _ => Command::Ignore,
        },
        _ => Command::Ignore,
    }
}

/// The modal Define Your Language dialog.
pub struct UdlDialog {
    open: bool,
    /// The list and its operations.
    form: Form,
    /// The two fields, always editable; [`Field`] says which one takes a
    /// character.
    name: TextField,
    extensions: TextField,
    field: Field,
    /// The last answer or refusal, drawn under the list.
    message: Option<String>,
    title: Buffer,
    title_shaped: String,
    body: Buffer,
    body_shaped: String,
    /// One buffer per button, so each word can be centred in its own box.
    labels: Vec<Buffer>,
    labels_shaped: Vec<String>,
    hint_buffer: Buffer,
    hint_shaped: String,
    family: Family<'static>,
    metrics: Metrics,
    char_width: f32,
    viewport: (f32, f32),
    /// The colours the body was shaped with, so a theme change reshapes it.
    shaped: Option<(Rgb, Rgb)>,
}

impl UdlDialog {
    /// Builds a closed dialog.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        Self {
            open: false,
            form: Form::default(),
            name: TextField::new(metrics, family),
            extensions: TextField::new(metrics, family),
            field: Field::Name,
            message: None,
            title: Buffer::new_empty(metrics),
            title_shaped: String::new(),
            body: Buffer::new_empty(metrics),
            body_shaped: String::new(),
            labels: Button::ALL
                .iter()
                .map(|_| Buffer::new_empty(metrics))
                .collect(),
            labels_shaped: vec![String::new(); Button::ALL.len()],
            hint_buffer: Buffer::new_empty(metrics),
            hint_shaped: String::new(),
            family,
            metrics,
            char_width,
            viewport: (0.0, 0.0),
            shaped: None,
        }
    }

    /// Rebuilds the dialog at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.title.set_metrics(metrics);
        self.body.set_metrics(metrics);
        self.hint_buffer.set_metrics(metrics);
        for label in &mut self.labels {
            label.set_metrics(metrics);
        }
    }

    /// Opens the dialog on a copy of `set`.
    pub fn open(&mut self, set: &UdlSet) {
        self.form = Form::new(set);
        self.field = Field::Name;
        self.message = None;
        self.open = true;
        self.refill();
    }

    /// Closes the dialog, answering the set to write when it changed.
    ///
    /// The answer is taken before the flag is cleared, and it is `None` when
    /// nothing was edited: rewriting a file a reader only looked at would drop
    /// the lines a Notepad++ definition carries beyond what this build reads.
    pub fn close(&mut self) -> Option<UdlSet> {
        self.open = false;
        if self.form.changed() {
            Some(self.form.to_set())
        } else {
            None
        }
    }

    /// Whether the dialog is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The list as it stands.
    pub fn form(&self) -> &Form {
        &self.form
    }

    /// The last answer or refusal.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// The rows, languages and greyed lines together.
    pub fn rows(&self) -> Vec<Row> {
        self.form.rows()
    }

    /// How many rows there are.
    pub fn row_count(&self) -> usize {
        self.form.len()
    }

    /// Which language is in front.
    pub fn selected(&self) -> usize {
        self.form.selected()
    }

    /// Moves the highlight, refilling the two fields.
    pub fn move_selection(&mut self, delta: isize) {
        let before = self.form.selected();
        self.form.move_by(delta);
        if self.form.selected() != before {
            self.refill();
        }
    }

    /// Highlights `index`, when it names a language.
    pub fn set_selected(&mut self, index: usize) {
        let before = self.form.selected();
        self.form.select(index);
        if self.form.selected() != before {
            self.refill();
        }
    }

    /// Which field the typing goes to.
    pub fn field(&self) -> Field {
        self.field
    }

    /// Moves the typing to the other field, for `Tab`.
    pub fn next_field(&mut self) {
        self.field = self.field.next();
    }

    /// The name field's text.
    pub fn name(&self) -> &str {
        self.name.text()
    }

    /// The extensions field's text.
    pub fn extensions(&self) -> &str {
        self.extensions.text()
    }

    /// Puts the language in front's two values in the fields.
    fn refill(&mut self) {
        let name = self.form.name().to_string();
        let extensions = self.form.extensions();
        self.name.set_text(&name);
        self.extensions.set_text(&extensions);
    }

    /// The field that a character goes to.
    fn field_mut(&mut self) -> &mut TextField {
        match self.field {
            Field::Name => &mut self.name,
            Field::Extensions => &mut self.extensions,
        }
    }

    /// Inserts a character in the lit field.
    pub fn insert_char(&mut self, ch: char) {
        self.field_mut().insert(ch);
    }

    pub fn backspace(&mut self) {
        self.field_mut().backspace();
    }

    pub fn delete(&mut self) {
        self.field_mut().delete();
    }

    pub fn left(&mut self) {
        self.field_mut().left();
    }

    pub fn right(&mut self) {
        self.field_mut().right();
    }

    pub fn home(&mut self) {
        self.field_mut().home();
    }

    pub fn end(&mut self) {
        self.field_mut().end();
    }

    /// Carries out a key's command, answering the sentence to show.
    ///
    /// `Close` is not here: whether the box shuts and what happens to the set
    /// is the window's, since the file is the window's to write.
    pub fn command(&mut self, command: Command) -> Option<String> {
        match command {
            Command::Up => {
                self.move_selection(-1);
                None
            }
            Command::Down => {
                self.move_selection(1);
                None
            }
            Command::NextField => {
                self.next_field();
                None
            }
            Command::Insert(ch) => {
                self.insert_char(ch);
                None
            }
            Command::Backspace => {
                self.backspace();
                None
            }
            Command::Delete => {
                self.delete();
                None
            }
            Command::Left => {
                self.left();
                None
            }
            Command::Right => {
                self.right();
                None
            }
            Command::Home => {
                self.home();
                None
            }
            Command::End => {
                self.end();
                None
            }
            Command::Apply => Some(self.apply()),
            Command::Create => Some(self.press(Button::Create)),
            Command::SaveAs => Some(self.press(Button::SaveAs)),
            Command::Remove => Some(self.press(Button::Remove)),
            Command::Close | Command::Ignore => None,
        }
    }

    /// Applies the two fields to the language in front, as `Enter` does.
    pub fn apply(&mut self) -> String {
        let before = self.form.name().to_string();
        let name = self.name.text().to_string();
        let extensions = self.extensions.text().to_string();
        let said = match self.form.apply(&name, &extensions) {
            Ok(()) => udlform::renamed(&before, self.form.name()),
            Err(refused) => refused,
        };
        self.message = Some(said.clone());
        said
    }

    /// Carries out one of the four buttons, answering the sentence to show.
    pub fn press(&mut self, button: Button) -> String {
        let name = self.name.text().to_string();
        let extensions = self.extensions.text().to_string();
        let said = match button {
            Button::Create => match self.form.create(&name, &extensions) {
                Ok(_) => {
                    self.refill();
                    udlform::created(&name.trim().to_string())
                }
                Err(refused) => refused,
            },
            Button::SaveAs => match self.form.save_as(&name, &extensions) {
                Ok(_) => {
                    self.refill();
                    udlform::saved_as(&name.trim().to_string())
                }
                Err(refused) => refused,
            },
            Button::Rename => return self.apply(),
            Button::Remove => match self.form.remove() {
                Ok(gone) => {
                    self.refill();
                    udlform::removed(&gone)
                }
                Err(refused) => refused,
            },
        };
        self.message = Some(said.clone());
        said
    }

    /// Records the window size, so the box can centre itself.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width, height);
    }

    /// The index of the first row on screen.
    ///
    /// The selection is kept at the bottom edge while the list is longer than
    /// the box, so a `Down` that runs past the window moves the window with it.
    fn first(&self) -> usize {
        let visible = self.visible();
        if self.row_count() <= visible || self.form.selected() < visible {
            return 0;
        }
        self.form.selected() + 1 - visible
    }

    /// How many rows are drawn.
    fn visible(&self) -> usize {
        self.row_count().min(MAX_ROWS)
    }

    /// The width the dialog occupies.
    pub fn width(&self) -> f32 {
        let longest = self
            .rows()
            .iter()
            .map(|row| row.name.chars().count() + 1 + row.extensions.chars().count())
            .chain(std::iter::once(self.hint().chars().count()))
            .max()
            .unwrap_or(0);
        (longest as f32 * self.char_width + PADDING * 2.0)
            .max(WIDTH * crate::renderer::scale_of(self.metrics))
    }

    /// The height the dialog occupies.
    pub fn height(&self) -> f32 {
        if !self.open {
            return 0.0;
        }
        let line = self.metrics.line_height;
        let button = BUTTON_HEIGHT * crate::renderer::scale_of(self.metrics);
        PADDING
            + line * 2.0
            + self.visible() as f32 * line
            + line
            + line * 2.0
            + BUTTON_GAP
            + button
            + BUTTON_GAP
            + line
            + PADDING
    }

    /// The left edge, centred.
    pub fn box_left(&self) -> f32 {
        ((self.viewport.0 - self.width()) / 2.0).max(0.0)
    }

    /// The top edge, centred.
    pub fn box_top(&self) -> f32 {
        ((self.viewport.1 - self.height()) / 2.0).max(0.0)
    }

    /// The y of the first row of the list.
    fn list_top(&self) -> f32 {
        self.box_top() + PADDING + self.metrics.line_height * 2.0
    }

    /// The y of the `Name:` line.
    fn fields_top(&self) -> f32 {
        self.list_top() + self.visible() as f32 * self.metrics.line_height + self.metrics.line_height
    }

    /// The y of the button row.
    fn buttons_top(&self) -> f32 {
        self.fields_top() + self.metrics.line_height * 2.0 + BUTTON_GAP
    }

    /// The y of the hint.
    fn hint_top(&self) -> f32 {
        self.buttons_top()
            + BUTTON_HEIGHT * crate::renderer::scale_of(self.metrics)
            + BUTTON_GAP
    }

    /// The visible row index under `(x, y)`.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.open {
            return None;
        }
        let left = self.box_left();
        let top = self.list_top();
        let bottom = top + self.visible() as f32 * self.metrics.line_height;
        if x < left || x > left + self.width() || y < top || y >= bottom {
            return None;
        }
        let row = self.first() + ((y - top) / self.metrics.line_height) as usize;
        (row < self.row_count()).then_some(row)
    }

    /// The field under `(x, y)`, for a click into one.
    pub fn field_at(&self, x: f32, y: f32) -> Option<Field> {
        if !self.open {
            return None;
        }
        let left = self.box_left() + PADDING;
        let right = left + self.width() - PADDING;
        let top = self.fields_top();
        let line = self.metrics.line_height;
        if x < left || x > right {
            return None;
        }
        if y >= top && y < top + line {
            Some(Field::Name)
        } else if y >= top + line && y < top + line * 2.0 {
            Some(Field::Extensions)
        } else {
            None
        }
    }

    /// Puts the typing in `field`, for a click.
    pub fn set_field(&mut self, field: Field) {
        self.field = field;
    }

    /// One button's box as `(left, top, width, height)`.
    pub fn button_rect(&self, index: usize) -> (f32, f32, f32, f32) {
        let width = BUTTON_WIDTH * crate::renderer::scale_of(self.metrics);
        let height = BUTTON_HEIGHT * crate::renderer::scale_of(self.metrics);
        let gap = 8.0 * crate::renderer::scale_of(self.metrics);
        let left = self.box_left() + self.width() - PADDING - width
            - index as f32 * (width + gap);
        (left, self.buttons_top(), width, height)
    }

    /// The button under `(x, y)`.
    pub fn button_at(&self, x: f32, y: f32) -> Option<Button> {
        if !self.open {
            return None;
        }
        for (index, button) in Button::ALL.iter().enumerate() {
            let (left, top, width, height) = self.button_rect(index);
            if x >= left && x < left + width && y >= top && y < top + height {
                return Some(*button);
            }
        }
        None
    }

    /// Whether `(x, y)` is anywhere on the box.
    ///
    /// A press outside it is a press aimed at the window behind, which a modal
    /// only ever gets wrong by answering it as a button.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        if !self.open {
            return false;
        }
        let left = self.box_left();
        let top = self.box_top();
        x >= left && x < left + self.width() && y >= top && y < top + self.height()
    }

    /// The lit field's caret as `(left, top, width, height)`.
    fn caret_rect(&self) -> (f32, f32, f32, f32) {
        let (field, top) = match self.field {
            Field::Name => (&self.name, self.fields_top()),
            Field::Extensions => (&self.extensions, self.fields_top() + self.metrics.line_height),
        };
        let left = self.box_left()
            + PADDING
            + FIELD_COLUMN as f32 * self.char_width
            + field.caret() as f32 * self.char_width;
        (left, top + 2.0, 1.0, self.metrics.line_height - 4.0)
    }

    /// The hint under the buttons.
    pub fn hint(&self) -> &'static str {
        "Ctrl+N create   Ctrl+S save as   Ctrl+R rename   Ctrl+X remove   Tab field   Esc save & close"
    }

    /// The text of the list and the two field labels.
    ///
    /// The fields themselves are their own buffers, because each carries a caret
    /// and the list does not.
    fn body_text(&self) -> String {
        let mut text = String::new();
        let rows = self.rows();
        let first = self.first();
        for (drawn, row) in rows.iter().skip(first).take(self.visible()).enumerate() {
            if drawn > 0 {
                text.push('\n');
            }
            let name: String = row.name.chars().take(EXT_COLUMN - 1).collect();
            text.push_str(&name);
            if row.extensions.is_empty() {
                continue;
            }
            for _ in name.chars().count()..EXT_COLUMN {
                text.push(' ');
            }
            text.push_str(&row.extensions);
        }
        if rows.is_empty() {
            text.push_str("(no languages yet)");
        }
        text.push_str("\n\n");
        text.push_str(Field::Name.label());
        text.push('\n');
        text.push_str(Field::Extensions.label());
        text
    }

    /// Shapes the title, the list and the button labels if they changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem, theme: &Theme) {
        if !self.open {
            return;
        }
        self.name.refresh(font_system, self.family);
        self.extensions.refresh(font_system, self.family);

        let title = udlform::TITLE.to_string();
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

        let body = self.body_text();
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

        let hint = self.said();
        if self.hint_shaped != hint {
            self.hint_buffer.set_text(
                &hint,
                &Attrs::new()
                    .family(self.family)
                    .color(theme.link.to_cosmic()),
                shaping_for(&hint),
                None,
            );
            self.hint_buffer.shape_until_scroll(font_system, false);
            self.hint_shaped = hint;
        }

        for (index, button) in Button::ALL.iter().enumerate() {
            let label = button.label().to_string();
            if self.labels_shaped.get(index) == Some(&label) {
                continue;
            }
            let buffer = &mut self.labels[index];
            buffer.set_text(
                &label,
                &Attrs::new().family(self.family),
                shaping_for(&label),
                None,
            );
            buffer.shape_until_scroll(font_system, false);
            self.labels_shaped[index] = label;
        }
    }

    /// Queues the frame, the lit row, the buttons and the caret.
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

        // The lit row, which is measured from the drawn index rather than from
        // the row's place in the whole list.
        let drawn = self.form.selected().saturating_sub(self.first());
        if drawn < self.visible() {
            quads.push(
                left + 1.0,
                self.list_top() + drawn as f32 * self.metrics.line_height,
                width - 2.0,
                self.metrics.line_height,
                theme.menu_hover.to_linear(),
            );
        }

        // The two field boxes, so a line a reader types into looks like one.
        let field_left = left + PADDING + FIELD_COLUMN as f32 * self.char_width;
        for line in 0..2 {
            quads.push(
                field_left - 4.0,
                self.fields_top() + line as f32 * self.metrics.line_height,
                (width - (field_left - left) - PADDING + 2.0).max(0.0),
                self.metrics.line_height,
                theme.bar_background.to_linear(),
            );
        }

        for index in 0..Button::ALL.len() {
            let (bx, by, bw, bh) = self.button_rect(index);
            quads.push(bx, by, bw, bh, theme.menu_hover.to_linear());
            quads.push(bx, by, bw, 1.0, border);
            quads.push(bx, by + bh - 1.0, bw, 1.0, border);
            quads.push(bx, by, 1.0, bh, border);
            quads.push(bx + bw - 1.0, by, 1.0, bh, border);
        }

        let (cx, cy, cw, ch) = self.caret_rect();
        quads.push(cx, cy, cw, ch, theme.caret.to_linear());
    }

    /// The text areas: the title, the list with its labels, the two fields, the
    /// four button labels and the hint.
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
        let field_left = left + PADDING + FIELD_COLUMN as f32 * self.char_width;
        let mut areas = vec![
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
                top: self.list_top(),
                scale: 1.0,
                bounds,
                default_color: theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            },
            TextArea {
                buffer: self.name.buffer(),
                left: field_left,
                top: self.fields_top(),
                scale: 1.0,
                bounds,
                default_color: theme.menu_text.to_cosmic(),
                custom_glyphs: &[],
            },
            TextArea {
                buffer: self.extensions.buffer(),
                left: field_left,
                top: self.fields_top() + self.metrics.line_height,
                scale: 1.0,
                bounds,
                default_color: theme.menu_text.to_cosmic(),
                custom_glyphs: &[],
            },
        ];
        for (index, button) in Button::ALL.iter().enumerate() {
            let (bx, by, bw, bh) = self.button_rect(index);
            let label = button.label();
            let text_width = label.chars().count() as f32 * self.char_width;
            areas.push(TextArea {
                buffer: &self.labels[index],
                left: bx + (bw - text_width) / 2.0,
                top: by + (bh - self.metrics.line_height) / 2.0,
                scale: 1.0,
                bounds,
                default_color: theme.menu_text.to_cosmic(),
                custom_glyphs: &[],
            });
        }
        areas.push(TextArea {
            buffer: &self.hint_buffer,
            left: left + PADDING,
            top: self.hint_top(),
            scale: 1.0,
            bounds,
            default_color: theme.link.to_cosmic(),
            custom_glyphs: &[],
        });
        areas
    }

    /// The hint line, for the accessibility tree and for tests.
    pub fn said(&self) -> String {
        match &self.message {
            Some(said) => said.clone(),
            None => self.hint().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::FontSystem;
    use nn_core::udl::UdlSet;

    /// A dialog with the font it needs to shape anything.
    fn opened(set: &UdlSet) -> (UdlDialog, FontSystem) {
        let mut font_system = FontSystem::new();
        let metrics = Metrics::new(15.0, 20.0);
        let family = Family::Name("DejaVu Sans");
        let mut dialog = UdlDialog::new(metrics, family, 8.0);
        dialog.set_viewport(1200.0, 800.0);
        dialog.open(set);
        dialog
            .prepare(&mut font_system, &Theme::DARK);
        (dialog, font_system)
    }

    fn two() -> UdlSet {
        UdlSet::parse(
            "<NotepadPlus>
    <UserLang name=\"Logfile\" ext=\"log txt\" udlVersion=\"2.1\">
        <KeywordLists><Keywords name=\"Keywords1\">ERROR</Keywords></KeywordLists>
    </UserLang>
    <UserLang name=\"Notes\" ext=\"note\" udlVersion=\"2.1\" />
    <UserLang ext=\"orphan\" udlVersion=\"2.1\" />
</NotepadPlus>",
        )
    }

    #[test]
    fn the_list_opens_on_the_first_language_and_its_fields() {
        let (dialog, _fonts) = opened(&two());
        assert!(dialog.is_open());
        assert_eq!(dialog.selected(), 0);
        assert_eq!(dialog.name(), "Logfile");
        assert_eq!(dialog.extensions(), "log txt");
        assert_eq!(dialog.field(), Field::Name);
        assert_eq!(dialog.row_count(), 3, "two languages and a greyed line");
        assert_eq!(dialog.form().languages(), 2);
    }

    #[test]
    fn moving_the_selection_refills_the_fields() {
        let (mut dialog, _fonts) = opened(&two());
        dialog.move_selection(1);
        assert_eq!(dialog.selected(), 1);
        assert_eq!(dialog.name(), "Notes");
        assert_eq!(dialog.extensions(), "note");
        dialog.move_selection(5);
        assert_eq!(dialog.selected(), 1, "the greyed line is not a language");
        dialog.move_selection(-2);
        assert_eq!(dialog.name(), "Logfile");
    }

    #[test]
    fn typing_goes_into_the_lit_field() {
        let (mut dialog, _fonts) = opened(&two());
        // Start from an empty name so the characters are the whole of it.
        dialog.name.set_text("");
        for ch in "Server".chars() {
            dialog.insert_char(ch);
        }
        assert_eq!(dialog.name(), "Server");
        dialog.backspace();
        assert_eq!(dialog.name(), "Serve");
        dialog.next_field();
        assert_eq!(dialog.field(), Field::Extensions);
        dialog.extensions.set_text("");
        dialog.insert_char('s');
        assert_eq!(dialog.extensions(), "s");
        assert_eq!(dialog.name(), "Serve", "the other field did not move");
    }

    #[test]
    fn enter_applies_the_two_fields_and_says_so() {
        let (mut dialog, _fonts) = opened(&two());
        dialog.name.set_text("Server log");
        dialog.extensions.set_text(".SLG");
        let said = dialog.command(Command::Apply).expect("a sentence");
        assert_eq!(said, "Renamed `Logfile` to `Server log`");
        assert_eq!(dialog.message(), Some(said.as_str()));
        assert_eq!(dialog.form().name(), "Server log");
        assert_eq!(dialog.form().selected_lang().unwrap().extensions, vec!["slg".to_string()]);
    }

    #[test]
    fn create_adds_a_language_and_lights_it() {
        let (mut dialog, _fonts) = opened(&two());
        dialog.name.set_text("Server log");
        dialog.extensions.set_text("svlog");
        let said = dialog.press(Button::Create);
        assert_eq!(said, "Language `Server log` created");
        assert_eq!(dialog.form().languages(), 3);
        assert_eq!(dialog.selected(), 2);
        assert_eq!(dialog.name(), "Server log", "the fields follow the new row");
        assert_eq!(dialog.form().name(), "Server log");
    }

    #[test]
    fn save_as_copies_and_lights_the_copy() {
        let (mut dialog, _fonts) = opened(&two());
        dialog.name.set_text("Logfile copy");
        let said = dialog.press(Button::SaveAs);
        assert_eq!(said, "Saved as `Logfile copy`");
        assert_eq!(dialog.selected(), 2);
        let copy = dialog.form().selected_lang().unwrap();
        assert_eq!(copy.keywords[0][0].parts, vec!["ERROR".to_string()]);
    }

    #[test]
    fn remove_drops_one_and_keeps_the_fields_in_step() {
        let (mut dialog, _fonts) = opened(&two());
        dialog.set_selected(1);
        let said = dialog.press(Button::Remove);
        assert_eq!(said, "Language `Notes` removed");
        assert_eq!(dialog.form().languages(), 1);
        assert_eq!(dialog.name(), "Logfile");
        // The last one is removable too; what is left is the greyed line, and
        // that is not a language to remove.
        dialog.press(Button::Remove);
        assert_eq!(dialog.form().languages(), 0);
        assert_eq!(dialog.row_count(), 1, "the greyed line stays");
        assert_eq!(dialog.press(Button::Remove), udlform::NO_LANGUAGE);
    }

    #[test]
    fn a_refusal_is_the_message_and_the_set_is_untouched() {
        let (mut dialog, _fonts) = opened(&two());
        dialog.name.set_text("Notes");
        let said = dialog.press(Button::Create);
        assert_eq!(said, "There is already a language called `Notes`.");
        assert_eq!(dialog.message(), Some(said.as_str()));
        assert_eq!(dialog.form().languages(), 2);
        assert!(!dialog.form().changed());
    }

    #[test]
    fn closing_answers_the_set_only_when_something_changed() {
        let (mut dialog, _fonts) = opened(&two());
        assert!(dialog.close().is_none(), "an untouched set writes nothing");
        let (mut dialog, _fonts) = opened(&two());
        dialog.name.set_text("Server log");
        dialog.apply();
        let set = dialog.close().expect("a changed set is written");
        assert_eq!(set.len(), 2);
        assert_eq!(set.get(0).unwrap().name, "Server log");
        assert!(!dialog.is_open());
    }

    #[test]
    fn the_four_buttons_are_the_manuals_and_a_press_finds_its_box() {
        let (dialog, _fonts) = opened(&two());
        assert_eq!(
            Button::ALL.iter().map(|b| b.label()).collect::<Vec<_>>(),
            vec!["Create", "Save as", "Rename", "Remove"]
        );
        let (left, top, width, height) = dialog.button_rect(0);
        assert_eq!(
            dialog.button_at(left + width / 2.0, top + height / 2.0),
            Some(Button::Create)
        );
        let (left, top, width, height) = dialog.button_rect(3);
        assert_eq!(
            dialog.button_at(left + width / 2.0, top + height / 2.0),
            Some(Button::Remove)
        );
        assert_eq!(dialog.button_at(1.0, 1.0), None);
        assert_eq!(Button::at(9), None);
    }

    #[test]
    fn a_click_on_a_row_lights_it_and_one_on_a_greyed_row_does_not() {
        let (mut dialog, _fonts) = opened(&two());
        let left = dialog.box_left() + 4.0;
        let top = dialog.list_top();
        let line = dialog.metrics.line_height;
        assert_eq!(dialog.row_at(left, top + line * 1.5), Some(1));
        dialog.set_selected(1);
        assert_eq!(dialog.selected(), 1);
        // The greyed row maps to an index, and `select` refuses it.
        assert_eq!(dialog.row_at(left, top + line * 2.5), Some(2));
        dialog.set_selected(2);
        assert_eq!(dialog.selected(), 1);
        assert_eq!(dialog.row_at(left, top + line * 9.0), None);
    }

    #[test]
    fn a_click_into_a_field_puts_the_typing_there() {
        let (mut dialog, _fonts) = opened(&two());
        let x = dialog.box_left() + 30.0;
        let top = dialog.fields_top();
        let line = dialog.metrics.line_height;
        assert_eq!(dialog.field_at(x, top + 2.0), Some(Field::Name));
        assert_eq!(
            dialog.field_at(x, top + line + 2.0),
            Some(Field::Extensions)
        );
        assert_eq!(dialog.field_at(x, top - line), None);
        dialog.set_field(Field::Extensions);
        assert_eq!(dialog.field(), Field::Extensions);
    }

    #[test]
    fn the_keys_are_the_dialogs_own() {
        use winit::keyboard::NamedKey;
        assert_eq!(
            command_for(&Key::Named(NamedKey::ArrowUp), false),
            Command::Up
        );
        assert_eq!(
            command_for(&Key::Named(NamedKey::ArrowDown), false),
            Command::Down
        );
        assert_eq!(
            command_for(&Key::Named(NamedKey::Enter), false),
            Command::Apply
        );
        assert_eq!(
            command_for(&Key::Named(NamedKey::Escape), false),
            Command::Close
        );
        assert_eq!(
            command_for(&Key::Named(NamedKey::Tab), false),
            Command::NextField
        );
        // A letter is the field's; the four operations are chords.
        assert_eq!(
            command_for(&Key::Character("n".into()), false),
            Command::Insert('n')
        );
        assert_eq!(
            command_for(&Key::Character("n".into()), true),
            Command::Create
        );
        assert_eq!(
            command_for(&Key::Character("S".into()), true),
            Command::SaveAs
        );
        assert_eq!(
            command_for(&Key::Character("x".into()), true),
            Command::Remove
        );
    }

    #[test]
    fn the_list_is_paged_so_the_light_stays_visible() {
        let mut set = UdlSet::new();
        for index in 0..20 {
            set.add(nn_core::udl::Udl {
                name: format!("Language {index}"),
                extensions: vec![format!("l{index}")],
                ..Default::default()
            });
        }
        let (mut dialog, _fonts) = opened(&set);
        assert_eq!(dialog.visible(), MAX_ROWS);
        assert_eq!(dialog.first(), 0);
        dialog.set_selected(19);
        assert_eq!(dialog.first(), 20 - MAX_ROWS);
        // The bottom row of the box is the lit one.
        let (left, top) = (dialog.box_left() + 4.0, dialog.list_top());
        let line = dialog.metrics.line_height;
        assert_eq!(
            dialog.row_at(left, top + (MAX_ROWS as f32 - 0.5) * line),
            Some(19)
        );
        assert_eq!(dialog.row_at(left, top + 0.5 * line), Some(8));
    }
}
