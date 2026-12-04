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

//! The question box, as the terminal draws it.
//!
//! The window's `confirm` is a centred frame with a sentence and a row of
//! buttons. A terminal has no pointer to press one with, so this one is answered
//! from the keyboard and says so: the buttons are drawn as `[ Save ]` and the
//! one `Enter` takes is lit, which is the same shape the preferences dialog uses
//! for the row the cursor stands on.
//!
//! The sentence is wrapped to the box rather than cut, because the whole point of
//! this box is that it names the file about to go: a question ending in `...` is
//! a question the reader cannot answer. The words themselves come in with the
//! question -- translated by the shell, which holds the catalogue -- so this file
//! knows about layout and keys and nothing about languages.

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::{draw_frame, Grid};

/// The narrowest the box gets, so a short question still looks like a box.
const MIN_WIDTH: usize = 40;

/// The most columns the sentence is given, on a screen wide enough for it.
///
/// A question three lines long is easier to read than one line running the width
/// of an ultrawide terminal, and it is the number the window wraps at.
const WRAP: usize = 60;

/// The air between two buttons.
const GAP: usize = 2;

/// What a key did to the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Not one of the box's keys: it belongs to whoever asks next.
    Passed,
    /// The cursor moved to another answer.
    Moved,
    /// `Enter`, `Escape` or a letter: answer `index` was given.
    Answered(usize),
}

/// The question, its answers, and which one the keyboard is on.
pub struct Confirm {
    open: bool,
    /// The question as one string; it is wrapped when it is drawn, because only
    /// the screen knows how wide the box can be.
    message: String,
    /// The answers, left to right.
    answers: Vec<String>,
    /// The answer `Enter` gives.
    chosen: usize,
    /// The answer `Escape` gives: the last one, unless the caller names another.
    cancel: usize,
}

impl Confirm {
    /// A closed box with no question.
    pub fn new() -> Self {
        Confirm {
            open: false,
            message: String::new(),
            answers: Vec::new(),
            chosen: 0,
            cancel: 0,
        }
    }

    /// Whether the box is on screen.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Asks `message`, answered by `answers`.
    ///
    /// The first answer is the chosen one, which is the one a reader who has not
    /// read the box gives: every caller passes the destructive answer second for
    /// that reason, so a stray `Enter` cannot throw work away.
    pub fn ask(&mut self, message: &str, answers: &[&str]) {
        self.ask_cancelling(message, answers, answers.len().saturating_sub(1));
    }

    /// The same question, with `cancel` as the answer `Escape` gives.
    ///
    /// The last answer is the way out for every box of three, which is why
    /// [`Confirm::ask`] means exactly that. A box of two where neither answer is
    /// Cancel has to say so: asking whether to reload a file that changed under
    /// an open buffer, `Escape` must mean `Keep`, and the answer that loses the
    /// buffer must not be the one a key pressed to dismiss things gives.
    pub fn ask_cancelling(&mut self, message: &str, answers: &[&str], cancel: usize) {
        self.message = message.to_string();
        self.answers = answers.iter().map(|answer| answer.to_string()).collect();
        self.cancel = cancel.min(self.answers.len().saturating_sub(1));
        self.chosen = 0;
        self.open = true;
    }

    /// Puts the box away, forgetting the question.
    pub fn close(&mut self) {
        self.open = false;
        self.message.clear();
        self.answers.clear();
        self.chosen = 0;
        self.cancel = 0;
    }

    /// The question, as it was asked.
    ///
    /// Read by the tests, which check that the shell asked in the words the
    /// window asks in. The box draws from its own fields, so nothing outside a
    /// test needs to see inside it.
    #[cfg(test)]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The answers, as they are drawn.
    #[cfg(test)]
    pub fn answers(&self) -> &[String] {
        &self.answers
    }

    /// Which answer the keyboard is on.
    #[cfg(test)]
    pub fn chosen(&self) -> usize {
        self.chosen
    }

    /// The answer `Escape` gives: the last one, which every caller makes Cancel.
    pub fn cancel_index(&self) -> usize {
        self.cancel.min(self.answers.len().saturating_sub(1))
    }

    /// The answer a letter names, if one does.
    ///
    /// Read off the labels rather than fixed here, for the reason the window
    /// reads them there: `Save`, `Sauvegarder` and `Speichern` are all `S`, and a
    /// table of letters would have to be translated with them. A letter no answer
    /// starts with is looked for at the start of the words after the first, which
    /// is what gives `Yes to All` a letter of its own where `Yes` has taken `Y`.
    pub fn answer_for(&self, letter: char) -> Option<usize> {
        let letter = letter.to_lowercase().next()?;
        let starts = |word: &str| {
            word.chars()
                .next()
                .is_some_and(|first| first.to_lowercase().eq([letter]))
        };
        self.answers
            .iter()
            .position(|answer| answer.split_whitespace().next().is_some_and(starts))
            .or_else(|| {
                self.answers
                    .iter()
                    .position(|answer| answer.split_whitespace().skip(1).any(starts))
            })
    }

    /// Handles one key.
    ///
    /// Every key is taken while the box is up -- it owns the keyboard -- because
    /// a letter aimed at a question must not land in the document behind it, and
    /// `S` is both the accelerator for Save and the first letter of anything the
    /// reader might have been typing.
    pub fn handle(&mut self, key: Key) -> Step {
        if !self.open {
            return Step::Passed;
        }
        match key {
            Key::Escape => Step::Answered(self.cancel_index()),
            Key::Enter => Step::Answered(self.chosen),
            // Tab and the two arrows walk the row, wrapping at both ends: three
            // buttons are short enough that going past the last should come round
            // again rather than stop.
            Key::Tab | Key::Right => {
                self.move_chosen(1);
                Step::Moved
            }
            Key::Left => {
                self.move_chosen(-1);
                Step::Moved
            }
            Key::Char(typed) => match self.answer_for(typed) {
                Some(index) => Step::Answered(index),
                None => Step::Moved,
            },
            _ => Step::Moved,
        }
    }

    /// Moves the cursor by `delta`, wrapping at both ends.
    fn move_chosen(&mut self, delta: isize) {
        if self.answers.is_empty() {
            return;
        }
        let count = self.answers.len() as isize;
        self.chosen = (self.chosen as isize + delta).rem_euclid(count) as usize;
    }

    /// Draws the box over whatever is on the grid.
    pub fn draw(&self, grid: &mut Grid) {
        if !self.open || self.answers.is_empty() {
            return;
        }
        let widest_screen = grid.width().saturating_sub(4);
        if widest_screen < 12 {
            return;
        }
        let columns = WRAP.min(widest_screen.saturating_sub(4)).max(8);
        let lines = wrap(&self.message, columns);
        let buttons = self.button_row();
        // The frame's two edges, plus a column of air each side.
        let wanted = lines
            .iter()
            .map(|line| line.chars().count())
            .chain(std::iter::once(buttons.chars().count()))
            .max()
            .unwrap_or(0)
            + 4;
        let width = wanted.max(MIN_WIDTH).min(widest_screen);
        // The question, a blank row, the buttons, and the two edges.
        let height = lines.len() + 4;
        if width < 12 || height > grid.height() {
            return;
        }
        let left = (grid.width() - width) / 2;
        let top = (grid.height() - height) / 2;
        draw_frame(grid, left, top, width, height);
        for (offset, line) in lines.iter().enumerate() {
            let row = top + 1 + offset;
            fill(grid, row, left, width);
            // Wrapped to the width the box ended up with rather than to the one it
            // asked for: a narrow screen makes a taller box, not a cut question.
            let cut = nn_shared::results::truncate(line, width.saturating_sub(4));
            grid.text(row, left + 2, &cut, Tone::Menu);
        }
        let row = top + height - 2;
        fill(grid, row, left, width);
        let start = left + width.saturating_sub(2 + buttons.chars().count());
        grid.text(row, start, &buttons, Tone::Menu);
        // The chosen answer is lit, which is the only mark on the row: a second
        // one -- an arrow, a dashed frame -- would be a second thing to read.
        let chosen = self.button_span(start).unwrap_or((start, 0));
        for column in chosen.0..chosen.0 + chosen.1 {
            let cell = grid.get(row, column);
            grid.put(row, column, cell.ch, Tone::MenuHover);
        }
    }

    /// The buttons as one row of text, `[ Label ]` each with air between them.
    fn button_row(&self) -> String {
        self.answers
            .iter()
            .map(|answer| format!("[ {answer} ]"))
            .collect::<Vec<String>>()
            .join(&" ".repeat(GAP))
    }

    /// Where the chosen button starts and how wide it is, given where the row
    /// starts.
    fn button_span(&self, row_start: usize) -> Option<(usize, usize)> {
        let mut column = row_start;
        for (index, answer) in self.answers.iter().enumerate() {
            let width = answer.chars().count() + 4;
            if index == self.chosen {
                return Some((column, width));
            }
            column += width + GAP;
        }
        None
    }
}

impl Default for Confirm {
    fn default() -> Self {
        Self::new()
    }
}

/// Paints the box's paper across a row, so the frame reads as one surface
/// rather than as characters floating over the document.
fn fill(grid: &mut Grid, row: usize, left: usize, width: usize) {
    for column in left + 1..left + width.saturating_sub(1) {
        grid.put(row, column, ' ', Tone::Menu);
    }
}

/// `text` split into lines of at most `columns` characters, cut between words.
///
/// A word longer than the line -- a long file name, usually -- is cut rather than
/// left to run past the frame: the box is a box, and a sentence spilling out of
/// it is worse than a name ending in an ellipsis.
fn wrap(text: &str, columns: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let length = word.chars().count();
        if line.is_empty() {
            line = word.to_string();
            continue;
        }
        if line.chars().count() + 1 + length > columns {
            lines.push(std::mem::take(&mut line));
            line = word.to_string();
        } else {
            line.push(' ');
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
        .into_iter()
        .flat_map(|line| {
            if line.chars().count() <= columns {
                vec![line]
            } else {
                // Cut where the box ends, keeping what fits.
                vec![line.chars().take(columns).collect::<String>()]
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWERS: [&str; 3] = ["Save", "Don't Save", "Cancel"];

    /// The box's cells as text, one string per row.
    fn drawn(confirm: &Confirm, rows: usize, width: usize) -> Vec<String> {
        let mut grid = Grid::new(width, rows);
        confirm.draw(&mut grid);
        (0..rows)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    fn boxed() -> Confirm {
        let mut confirm = Confirm::new();
        confirm.ask("Save changes to notes.txt?", &ANSWERS);
        confirm
    }

    #[test]
    fn the_question_wraps_between_words_and_cuts_a_word_too_long_for_the_box() {
        assert_eq!(
            wrap("the quick brown fox jumps over the lazy dog", 12),
            vec![
                "the quick".to_string(),
                "brown fox".to_string(),
                "jumps over".to_string(),
                "the lazy dog".to_string(),
            ]
        );
        // A word longer than the whole line is cut, because the box has an edge.
        assert_eq!(wrap("0123456789abcdef", 4), vec!["0123".to_string()]);
    }

    #[test]
    fn the_box_is_closed_until_it_is_asked_and_shows_the_three_answers() {
        let mut confirm = Confirm::new();
        assert!(!confirm.is_open());
        // Nothing draws while it is shut, and a closed box takes no keys.
        assert!(drawn(&confirm, 24, 100).iter().all(|row| row.trim().is_empty()));
        assert_eq!(confirm.handle(Key::Enter), Step::Passed);
        confirm.ask("Save changes to notes.txt?", &ANSWERS);
        assert!(confirm.is_open());
        let rows = drawn(&confirm, 24, 100);
        let flat = rows.join("\n");
        assert!(flat.contains("Save changes to notes.txt?"), "{flat}");
        // The three buttons, in order, inside the frame.
        let row = rows
            .iter()
            .find(|row| row.contains("[ Save ]"))
            .unwrap_or_else(|| panic!("no button row: {rows:?}"));
        let save = row.find("[ Save ]").expect("Save");
        let dont = row.find("[ Don't Save ]").expect("Don't Save");
        let cancel = row.find("[ Cancel ]").expect("Cancel");
        assert!(save < dont && dont < cancel, "{row}");
        // The chosen answer is lit and the other two are not.
        let mut grid = Grid::new(100, 24);
        confirm.draw(&mut grid);
        let top = rows
            .iter()
            .position(|line| line.contains('\u{250c}'))
            .expect("a frame");
        let button_row = rows
            .iter()
            .position(|line| line.contains("[ Save ]"))
            .expect("a button row");
        let cells: Vec<char> = rows[button_row].chars().collect();
        let save_at = cells
            .windows(8)
            .position(|window| window == ['[', ' ', 'S', 'a', 'v', 'e', ' ', ']'])
            .expect("the Save button");
        // Inside the brackets, which is where a lit cell shows.
        assert_eq!(
            grid.get(button_row, save_at + 2).tone,
            Tone::MenuHover,
            "{}",
            rows[button_row]
        );
        // And the button after it is not lit.
        let dont = ['[', ' ', 'D', 'o', 'n', '\'', 't', ' ', 'S', 'a', 'v', 'e', ' ', ']'];
        let next_at = cells
            .windows(dont.len())
            .position(|window| window == dont)
            .expect("the Don't Save button");
        assert_ne!(grid.get(button_row, next_at + 2).tone, Tone::MenuHover);
        assert!(top < button_row, "{rows:?}");
        // The box is centred: as much air on the left as on the right.
        let cells: Vec<char> = rows[top].chars().collect();
        let left = cells.iter().position(|&ch| ch == '\u{250c}').expect("a corner");
        let right = cells.iter().rposition(|&ch| ch == '\u{2510}').expect("a corner");
        assert!(left.abs_diff(cells.len() - right - 1) <= 1, "{left} and {right}");
    }

    #[test]
    fn the_keyboard_walks_the_row_and_the_letters_reach_the_buttons() {
        let mut confirm = boxed();
        assert_eq!(confirm.chosen(), 0);
        assert_eq!(confirm.handle(Key::Right), Step::Moved);
        assert_eq!(confirm.chosen(), 1);
        assert_eq!(confirm.handle(Key::Tab), Step::Moved);
        assert_eq!(confirm.chosen(), 2);
        // Past the end comes round to the start, and before it to the end.
        assert_eq!(confirm.handle(Key::Right), Step::Moved);
        assert_eq!(confirm.chosen(), 0);
        assert_eq!(confirm.handle(Key::Left), Step::Moved);
        assert_eq!(confirm.chosen(), 2);
        // Enter answers the one the cursor is on, and Escape the last one, which
        // every caller makes Cancel.
        assert_eq!(confirm.handle(Key::Enter), Step::Answered(2));
        assert_eq!(confirm.handle(Key::Escape), Step::Answered(2));
        assert_eq!(confirm.cancel_index(), 2);
        // The first letter of a label reaches it, whatever the layout.
        assert_eq!(confirm.handle(Key::Char('s')), Step::Answered(0));
        assert_eq!(confirm.handle(Key::Char('D')), Step::Answered(1));
        assert_eq!(confirm.handle(Key::Char('c')), Step::Answered(2));
        // A letter that starts no answer is taken without answering, which is
        // what stops it landing in the document behind the box.
        assert_eq!(confirm.handle(Key::Char('z')), Step::Moved);
        assert!(confirm.is_open());
    }

    #[test]
    fn a_later_word_gives_yes_to_all_a_letter_of_its_own() {
        // The bulk close's box. `Yes` and `Yes to All` share their first letter,
        // so the long label is reached by the `A` in the words after the first --
        // which is the only way a keyboard has of naming the fourth answer.
        let mut confirm = Confirm::new();
        confirm.ask(
            "Save changes to notes.txt?",
            &["Yes", "No", "Cancel", "Yes to All"],
        );
        assert_eq!(confirm.handle(Key::Char('y')), Step::Answered(0));
        assert_eq!(confirm.answer_for('n'), Some(1));
        assert_eq!(confirm.answer_for('c'), Some(2));
        assert_eq!(confirm.handle(Key::Char('a')), Step::Answered(3));
        // A letter no word of any label starts with still names nothing.
        assert_eq!(confirm.answer_for('z'), None);
        // And the row of four fits on the screen it is drawn on.
        let flat = drawn(&confirm, 24, 100).join("\n");
        assert!(flat.contains("[ Yes to All ]"), "{flat}");
    }

    #[test]
    fn a_box_with_no_cancel_answer_names_its_own_way_out() {
        // The reload question: `Keep` and `Reload`, and neither of them is the
        // way out of a box. Escape must give `Keep`, because the other answer
        // throws the buffer away and Escape is the key pressed to dismiss things.
        let mut confirm = Confirm::new();
        confirm.ask_cancelling("asked.txt changed on disk. Reload it?", &["Keep", "Reload"], 0);
        assert_eq!(confirm.cancel_index(), 0);
        assert_eq!(confirm.handle(Key::Escape), Step::Answered(0));
        // Enter is still the chosen answer, which is the same one here.
        assert_eq!(confirm.handle(Key::Enter), Step::Answered(0));
        // And a box that asks the ordinary way keeps the last answer for Escape.
        confirm.ask("Close it?", &["Save", "Don't Save", "Cancel"]);
        assert_eq!(confirm.cancel_index(), 2);
        assert_eq!(confirm.handle(Key::Escape), Step::Answered(2));
    }

    #[test]
    fn a_narrow_screen_makes_a_taller_box_rather_than_a_cut_question() {
        let mut confirm = boxed();
        confirm.ask(
            "Save changes to a-very-long-file-name-that-would-not-fit.txt?",
            &ANSWERS,
        );
        let rows = drawn(&confirm, 24, 40);
        let flat = rows.join("\n");
        assert!(flat.contains("a-very-long-file-name"), "{flat}");
        // The box takes what the screen has, never more.
        for row in &rows {
            assert!(row.chars().count() <= 40, "{row:?}");
        }
        // And a screen too small for a box draws nothing rather than a broken one.
        let tiny = drawn(&confirm, 4, 10);
        assert!(tiny.iter().all(|row| row.trim().is_empty()), "{tiny:?}");
        // A screen too short for the sentence draws nothing either.
        let short = drawn(&confirm, 3, 40);
        assert!(short.iter().all(|row| row.trim().is_empty()), "{short:?}");
    }

    #[test]
    fn closing_the_box_forgets_the_question() {
        let mut confirm = boxed();
        confirm.close();
        assert!(!confirm.is_open());
        assert!(confirm.answers().is_empty());
        assert!(confirm.message().is_empty());
        assert_eq!(confirm.handle(Key::Char('s')), Step::Passed);
    }
}
