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

//! What a paste can put into a field one line tall.
//!
//! A pattern is copied from somewhere else -- a file, a terminal, another
//! editor -- and it arrives with the newline that ended its line, sometimes with
//! a tab indenting it. The find field is one line and has no way to show either,
//! so they are dropped; the rest is flattened and still worth searching for.
//!
//! What was dropped is counted rather than swallowed. A pattern that ran without
//! the newline in it is not the pattern the reader copied, and a search for the
//! wrong text is worse than a search that was refused, so both front-ends say
//! the count out loud -- the window in its status bar, the terminal on its
//! message line. One rule and one wording, here, because two copies of "3
//! characters were left out" would become two different sentences.

/// What a paste put into a one-line field, and what it could not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pasted {
    /// Whether anything went into the field.
    pub inserted: bool,
    /// How many characters the field could not take, because they are control
    /// characters and a one-line field has nowhere to put them.
    pub dropped: usize,
}

/// The characters of `text` a one-line field can hold, and how many it cannot.
///
/// The two travel together because the count is useless without the text, and
/// the text without the count would lose a newline in silence.
pub fn accepted(text: &str) -> (String, usize) {
    let mut kept = String::with_capacity(text.len());
    let mut dropped = 0;
    for ch in text.chars() {
        if ch.is_control() {
            dropped += 1;
            continue;
        }
        kept.push(ch);
    }
    (kept, dropped)
}

/// The sentence for a paste that lost `dropped` characters.
///
/// Said only when something was lost: a paste that arrived whole is no news.
pub fn left_out(dropped: usize) -> String {
    if dropped == 1 {
        "1 character the find field cannot show was left out".to_string()
    } else {
        format!("{dropped} characters the find field cannot show were left out")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_break_is_what_a_one_line_field_cannot_hold() {
        let (kept, dropped) = accepted("alpha\nbeta\r\ngamma");
        assert_eq!(kept, "alphabetagamma");
        // Two newlines and one carriage return: three characters, not one line
        // break counted three ways.
        assert_eq!(dropped, 3);
        // A tab too, since the field has no column to move the caret to.
        assert_eq!(accepted("\ta\t"), ("a".to_string(), 2));
    }

    #[test]
    fn text_that_fits_arrives_whole() {
        let (kept, dropped) = accepted("plain words");
        assert_eq!(kept, "plain words");
        assert_eq!(dropped, 0);
        // An empty paste is nothing to say either: the callers say the count
        // only when it is above zero.
        assert_eq!(accepted(""), (String::new(), 0));
    }

    #[test]
    fn the_count_is_the_sentence() {
        assert_eq!(
            left_out(1),
            "1 character the find field cannot show was left out"
        );
        assert_eq!(
            left_out(3),
            "3 characters the find field cannot show were left out"
        );
    }
}
