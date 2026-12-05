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

//! The Define Your Language box, in cells.
//!
//! The window's dialog is a list, a `Name:` field, an `Ext.:` field and four
//! buttons. A cell grid has no pointer, so the four buttons are four chords here
//! -- `Ctrl+N`, `Ctrl+S`, `Ctrl+R`, `Ctrl+X` -- and the list, the fields, the
//! refusals and the sentences are [`nn_shared::udlform`]'s, exactly as they are
//! the window's. What is in this file is the drawing and the key dispatch.
//!
//! A line of XML that could not be read is listed with a `!` in front and cannot
//! be picked: the cursor walks the languages and stops at the last one, which is
//! the menu's greyed row seen from the box. The `!` is the only mark a cell can
//! give it, and the words of the row already say what happened.
//!
//! The list is paged rather than scrolled, as the Style Configurator's is: a box
//! measured by its list would grow past the bottom of a terminal on an
//! installation with thirty languages. The window of rows follows the cursor, so
//! the lit row is always on screen.

use nn_core::udl::UdlSet;
use nn_shared::udlform::{self, Field, Form};

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::Grid;

/// The keys along the bottom edge, in two lines: the operations, then the two
/// that only move something. The window's hint line names the same keys.
const OPERATIONS: &str = "Ctrl+N create  Ctrl+S save as  Ctrl+R rename  Ctrl+X remove";
const MOVING: &str = "Tab field  Enter apply  Esc save & close";

/// One editable line: the text and where the next character goes.
///
/// A dialog field is not the editor's line: there is no selection, no undo and no
/// scrolling, and the whole of it fits the box. Keeping it to two fields is what
/// lets this be twenty lines rather than a second `Editor`.
#[derive(Debug, Clone, Default)]
struct Line {
    text: String,
    caret: usize,
}

impl Line {
    fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.caret = self.text.chars().count();
    }

    fn insert(&mut self, ch: char) {
        let at = self.caret.min(self.text.chars().count());
        let byte = self
            .text
            .char_indices()
            .nth(at)
            .map(|(index, _)| index)
            .unwrap_or(self.text.len());
        self.text.insert(byte, ch);
        self.caret = at + 1;
    }

    fn backspace(&mut self) {
        if self.caret == 0 {
            return;
        }
        let at = self.caret - 1;
        if let Some((index, ch)) = self.text.char_indices().nth(at) {
            self.text.remove(index);
            self.caret = at;
            let _ = ch;
        }
    }

    fn delete(&mut self) {
        if let Some((index, _)) = self.text.char_indices().nth(self.caret) {
            self.text.remove(index);
        }
    }

    fn left(&mut self) {
        self.caret = self.caret.saturating_sub(1);
    }

    fn right(&mut self) {
        self.caret = (self.caret + 1).min(self.text.chars().count());
    }

    fn home(&mut self) {
        self.caret = 0;
    }

    fn end(&mut self) {
        self.caret = self.text.chars().count();
    }
}

/// The modal Define Your Language box.
pub struct Udl {
    open: bool,
    form: Form,
    name: Line,
    extensions: Line,
    field: Field,
    message: Option<String>,
}

impl Udl {
    pub fn new() -> Self {
        Udl {
            open: false,
            form: Form::default(),
            name: Line::default(),
            extensions: Line::default(),
            field: Field::Name,
            message: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the box on a copy of `set`.
    pub fn open(&mut self, set: &UdlSet) {
        self.form = Form::new(set);
        self.field = Field::Name;
        self.message = None;
        self.open = true;
        self.refill();
    }

    /// Closes the box, answering the set to write when it changed.
    ///
    /// Nothing is written for a box that was opened and closed: `UdlSet::render`
    /// drops the lines a definition carries beyond this model, and a reader who
    /// only looked at the list has not asked for that.
    pub fn close(&mut self) -> Option<UdlSet> {
        self.open = false;
        if self.form.changed() {
            Some(self.form.to_set())
        } else {
            None
        }
    }

    /// The list as it stands.
    #[cfg(test)]
    pub fn form(&self) -> &Form {
        &self.form
    }

    /// The last answer or refusal.
    #[cfg(test)]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// The name field's text.
    #[cfg(test)]
    pub fn name(&self) -> &str {
        &self.name.text
    }

    /// The extensions field's text.
    #[cfg(test)]
    pub fn extensions(&self) -> &str {
        &self.extensions.text
    }

    /// Which field the typing goes to.
    #[cfg(test)]
    pub fn field(&self) -> Field {
        self.field
    }

    /// Which language is in front. Only the tests ask.
    #[cfg(test)]
    pub fn selected(&self) -> usize {
        self.form.selected()
    }

    /// Puts the language in front's two values in the fields.
    fn refill(&mut self) {
        let name = self.form.name().to_string();
        let extensions = self.form.extensions();
        self.name.set(&name);
        self.extensions.set(&extensions);
    }

    fn line_mut(&mut self) -> &mut Line {
        match self.field {
            Field::Name => &mut self.name,
            Field::Extensions => &mut self.extensions,
        }
    }

    /// Handles one key.
    ///
    /// The answer is the sentence the last operation produced, or `None`. Closing
    /// is the shell's to finish: it reads [`close`](Self::close) and writes the
    /// set, because a file is the shell's to write.
    pub fn handle(&mut self, key: Key) -> Option<String> {
        if !self.open {
            return None;
        }
        match key {
            // The box goes; whether the file is written is the shell's answer,
            // from `close`, because a file is the shell's to write.
            Key::Escape => {
                self.open = false;
                None
            }
            Key::Enter => Some(self.apply()),
            Key::Up => {
                self.walk(-1);
                None
            }
            Key::Down => {
                self.walk(1);
                None
            }
            Key::Tab => {
                self.field = self.field.next();
                None
            }
            // The four operations, as chords: a letter belongs to the field in
            // front, so an unmodified one must not mean anything but text.
            Key::Ctrl('n') => Some(self.press(Press::Create)),
            Key::Ctrl('s') => Some(self.press(Press::SaveAs)),
            Key::Ctrl('r') => Some(self.press(Press::Rename)),
            Key::Ctrl('x') => Some(self.press(Press::Remove)),
            Key::Char(ch) => {
                self.line_mut().insert(ch);
                None
            }
            Key::Backspace => {
                self.line_mut().backspace();
                None
            }
            Key::Delete => {
                self.line_mut().delete();
                None
            }
            Key::Left => {
                self.line_mut().left();
                None
            }
            Key::Right => {
                self.line_mut().right();
                None
            }
            Key::LineStart => {
                self.line_mut().home();
                None
            }
            Key::LineEnd => {
                self.line_mut().end();
                None
            }
            _ => None,
        }
    }

    /// Moves the cursor by `delta`, refilling the fields.
    fn walk(&mut self, delta: isize) {
        let before = self.form.selected();
        self.form.move_by(delta);
        if self.form.selected() != before {
            self.refill();
        }
    }

    /// Applies the two fields to the language in front.
    pub fn apply(&mut self) -> String {
        let before = self.form.name().to_string();
        let name = self.name.text.clone();
        let extensions = self.extensions.text.clone();
        let said = match self.form.apply(&name, &extensions) {
            Ok(()) => udlform::renamed(&before, self.form.name()),
            Err(refused) => refused,
        };
        self.message = Some(said.clone());
        said
    }

    /// Carries out one of the four operations, answering the sentence to show.
    pub fn press(&mut self, press: Press) -> String {
        let name = self.name.text.clone();
        let extensions = self.extensions.text.clone();
        let said = match press {
            Press::Create => match self.form.create(&name, &extensions) {
                Ok(_) => {
                    self.refill();
                    udlform::created(name.trim())
                }
                Err(refused) => refused,
            },
            Press::SaveAs => match self.form.save_as(&name, &extensions) {
                Ok(_) => {
                    self.refill();
                    udlform::saved_as(name.trim())
                }
                Err(refused) => refused,
            },
            Press::Rename => return self.apply(),
            Press::Remove => match self.form.remove() {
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

    /// The rows, as the box draws them: `(text, claimed)`.
    ///
    /// The name and the extensions share one line, the extensions in a column of
    /// their own, and a row that is not a language wears a `!` where a name
    /// would start.
    fn lines(&self) -> Vec<String> {
        let rows = self.form.rows();
        let names = rows
            .iter()
            .map(|row| row.name.chars().count() + usize::from(!row.claimed))
            .max()
            .unwrap_or(0)
            .max(8);
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut line = if row.claimed {
                row.name.clone()
            } else {
                format!("!{}", row.name)
            };
            if !row.extensions.is_empty() {
                let at = line.chars().count();
                for _ in at..names + 2 {
                    line.push(' ');
                }
                line.push_str(&row.extensions);
            }
            out.push(line);
        }
        if out.is_empty() {
            out.push("(no languages yet)".to_string());
        }
        out
    }

    /// The index of the first row drawn, so the cursor stays on screen.
    fn first(&self, shown: usize) -> usize {
        let selected = self.form.selected();
        if shown == 0 || selected < shown {
            0
        } else {
            selected + 1 - shown
        }
    }

    /// Draws the box, if it is up.
    pub fn draw(&self, grid: &mut Grid, _theme: &nn_shared::theme::Theme) {
        if !self.open {
            return;
        }
        let width = grid.width();
        let height = grid.height();
        let lines = self.lines();
        let field_width = |label: &str, text: &str| label.chars().count() + 1 + text.chars().count();
        let widest = lines
            .iter()
            .map(|line| line.chars().count())
            .chain(std::iter::once(OPERATIONS.chars().count()))
            .chain(std::iter::once(MOVING.chars().count()))
            .chain(std::iter::once(field_width(
                Field::Name.label(),
                &self.name.text,
            )))
            .chain(std::iter::once(field_width(
                Field::Extensions.label(),
                &self.extensions.text,
            )))
            .max()
            .unwrap_or(0);
        // One column of padding, the content, one more, and the border: a box
        // narrower than its own hint would print the keys over the frame.
        let box_width = (widest + 4).min(width.saturating_sub(2)).max(24.min(width));
        let box_height = (lines.len() + 8).min(height.saturating_sub(2));
        if box_height < 8 || box_width < 24 {
            return;
        }
        let left = (width - box_width) / 2;
        let top = (height - box_height) / 2;
        draw_box(grid, left, top, box_width, box_height, udlform::TITLE);

        // The list, between the top border and the fields. Two lines are the
        // fields and one is blank, and three are the hints.
        let shown = box_height.saturating_sub(2 + 2 + 1 + 3);
        let first = self.first(shown);
        let inner = box_width.saturating_sub(2);
        for (offset, line) in lines.iter().enumerate().skip(first).take(shown) {
            let at = top + 1 + offset - first;
            let lit = offset == self.form.selected();
            let tone = if lit { Tone::MenuHover } else { Tone::Menu };
            for column in left + 1..left + box_width - 1 {
                grid.put(at, column, ' ', tone);
            }
            let text: String = line.chars().take(inner).collect();
            grid.text(at, left + 2, &text, tone);
        }

        // The two fields, each with the block where the next character goes.
        let fields_top = top + 1 + shown;
        for (line, field) in [
            (&self.name, Field::Name),
            (&self.extensions, Field::Extensions),
        ] {
            let at = fields_top + usize::from(field == Field::Extensions);
            grid.text(at, left + 2, field.label(), Tone::MenuHover);
            let column = left + 2 + field.label().chars().count() + 1;
            let text: String = line
                .text
                .chars()
                .take(inner.saturating_sub(field.label().chars().count() + 1))
                .collect();
            grid.text(at, column, &text, Tone::Menu);
            if self.field == field {
                let caret = column + line.caret.min(text.chars().count());
                if caret < left + box_width - 1 {
                    grid.put(at, caret, ' ', Tone::Caret);
                }
            }
        }

        // The hints along the bottom, inside the frame.
        let hint_top = top + box_height - 3;
        grid.text(hint_top, left + 2, OPERATIONS, Tone::MenuHover);
        grid.text(hint_top + 1, left + 2, MOVING, Tone::MenuHover);
        if let Some(said) = &self.message {
            let text: String = said.chars().take(inner).collect();
            grid.text(hint_top + 2, left + 2, &text, Tone::Menu);
        }
    }
}

/// The four operations, in the order [`udlform::BUTTONS`] lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Create,
    SaveAs,
    Rename,
    Remove,
}

/// The frame and its title, as every box in this shell draws them.
fn draw_box(grid: &mut Grid, left: usize, top: usize, width: usize, height: usize, title: &str) {
    for column in left..left + width {
        grid.put(top, column, '─', Tone::MenuBorder);
        grid.put(top + height - 1, column, '─', Tone::MenuBorder);
    }
    for row_at in top..top + height {
        grid.put(row_at, left, '│', Tone::MenuBorder);
        grid.put(row_at, left + width - 1, '│', Tone::MenuBorder);
    }
    grid.put(top, left, '┌', Tone::MenuBorder);
    grid.put(top, left + width - 1, '┐', Tone::MenuBorder);
    grid.put(top + height - 1, left, '└', Tone::MenuBorder);
    grid.put(top + height - 1, left + width - 1, '┘', Tone::MenuBorder);
    grid.text(top, left + 1, &format!(" {title} "), Tone::MenuHover);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::Grid;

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

    fn open(set: &UdlSet) -> Udl {
        let mut boxed = Udl::new();
        boxed.open(set);
        boxed
    }

    fn type_in(boxed: &mut Udl, text: &str) {
        for ch in text.chars() {
            boxed.handle(Key::Char(ch));
        }
    }

    #[test]
    fn the_box_opens_on_the_first_language_and_its_fields() {
        let boxed = open(&two());
        assert!(boxed.is_open());
        assert_eq!(boxed.selected(), 0);
        assert_eq!(boxed.name(), "Logfile");
        assert_eq!(boxed.extensions(), "log txt");
        assert_eq!(boxed.field(), Field::Name);
    }

    #[test]
    fn the_cursor_walks_the_languages_and_never_the_greyed_line() {
        let mut boxed = open(&two());
        boxed.handle(Key::Down);
        assert_eq!(boxed.selected(), 1);
        assert_eq!(boxed.name(), "Notes");
        boxed.handle(Key::Down);
        assert_eq!(boxed.selected(), 1, "a broken line is not a language");
        boxed.handle(Key::Up);
        assert_eq!(boxed.name(), "Logfile");
    }

    #[test]
    fn typing_goes_into_the_lit_field_and_tab_moves_it() {
        let mut boxed = open(&two());
        boxed.name.set("");
        type_in(&mut boxed, "Server");
        assert_eq!(boxed.name(), "Server");
        boxed.handle(Key::Backspace);
        assert_eq!(boxed.name(), "Serve");
        boxed.handle(Key::Tab);
        assert_eq!(boxed.field(), Field::Extensions);
        boxed.extensions.set("");
        type_in(&mut boxed, "slg");
        assert_eq!(boxed.extensions(), "slg");
        assert_eq!(boxed.name(), "Serve");
        boxed.handle(Key::Left);
        boxed.handle(Key::LineStart);
        boxed.handle(Key::Char('!'));
        assert_eq!(boxed.extensions(), "!slg");
    }

    #[test]
    fn enter_applies_the_two_fields_and_says_so() {
        let mut boxed = open(&two());
        boxed.name.set("Server log");
        boxed.extensions.set(".SLG");
        let said = boxed.handle(Key::Enter).expect("a sentence");
        assert_eq!(said, "Renamed `Logfile` to `Server log`");
        assert_eq!(boxed.message(), Some(said.as_str()));
        assert_eq!(boxed.form().name(), "Server log");
        assert_eq!(
            boxed.form().selected_lang().unwrap().extensions,
            vec!["slg".to_string()]
        );
    }

    #[test]
    fn the_four_chords_are_the_four_buttons() {
        let mut boxed = open(&two());
        boxed.name.set("Server log");
        boxed.extensions.set("svlog");
        let said = boxed.handle(Key::Ctrl('n')).expect("a sentence");
        assert_eq!(said, "Language `Server log` created");
        assert_eq!(boxed.form().languages(), 3);
        assert_eq!(boxed.selected(), 2);
        boxed.name.set("Server log copy");
        assert_eq!(
            boxed.handle(Key::Ctrl('s')),
            Some("Saved as `Server log copy`".to_string())
        );
        assert_eq!(boxed.selected(), 3);
        assert_eq!(
            boxed.handle(Key::Ctrl('x')),
            Some("Language `Server log copy` removed".to_string())
        );
        assert_eq!(boxed.form().languages(), 3);
    }

    #[test]
    fn a_refusal_is_the_message_and_the_set_is_untouched() {
        let mut boxed = open(&two());
        boxed.name.set("Notes");
        let said = boxed.handle(Key::Ctrl('n')).expect("a sentence");
        assert_eq!(said, "There is already a language called `Notes`.");
        assert_eq!(boxed.form().languages(), 2);
        assert!(!boxed.form().changed());
    }

    #[test]
    fn closing_answers_the_set_only_when_something_changed() {
        let mut boxed = open(&two());
        boxed.handle(Key::Escape);
        assert!(!boxed.is_open());
        assert!(boxed.close().is_none(), "an untouched set writes nothing");
        let mut boxed = open(&two());
        boxed.name.set("Server log");
        boxed.handle(Key::Ctrl('r'));
        boxed.handle(Key::Escape);
        let set = boxed.close().expect("a changed set is written");
        assert_eq!(set.get(0).unwrap().name, "Server log");
    }

    /// What the box puts on an 80 by 24 grid, as text.
    fn screen(boxed: &Udl) -> String {
        let mut grid = Grid::new(80, 24);
        boxed.draw(&mut grid, &nn_shared::theme::Theme::DARK);
        (0..24)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_box_is_drawn_with_its_title_the_list_and_the_hints() {
        let boxed = open(&two());
        let screen = screen(&boxed);
        assert!(screen.contains("Define Your Language"), "{screen}");
        assert!(screen.contains("Logfile"), "{screen}");
        assert!(screen.contains("Notes"), "{screen}");
        assert!(
            screen.contains("!`<UserLang>` number 3 has no name"),
            "{screen}"
        );
        assert!(screen.contains("Name:"), "{screen}");
        assert!(screen.contains("Ext.:"), "{screen}");
        assert!(screen.contains("Ctrl+N create"), "{screen}");
        assert!(screen.contains("Esc save & close"), "{screen}");
    }

    #[test]
    fn a_closed_box_draws_nothing() {
        let boxed = Udl::new();
        assert!(screen(&boxed).trim().is_empty());
    }
}
