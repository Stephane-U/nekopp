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

//! What `On Selection > Redact Selection` writes over what it was given.
//!
//! One rule, in one place, because both front-ends redact and a mask that
//! counted something other than characters came out wider than the text it
//! replaced: the first version of this repeated the block once per *byte*, so a
//! line holding `é` grew a column for every accented character it carried and a
//! line holding an emoji grew three. A selection that is meant to keep its width
//! is the whole point of the command -- a field of fixed width in a log stays a
//! field of fixed width, and the value cannot be read back out of it.
//!
//! A line ending is a character like any other here: a mask that left them alone
//! would leave the number of lines, and therefore the shape of what was
//! redacted, for anyone reading the file afterwards. The manual says the
//! selection is replaced with blocks, and that is what this does.

/// The character a redacted field is drawn with.
///
/// The full block, which is one cell wide in every monospace font this editor
/// ships a fallback for, so a redacted field of ASCII keeps its exact width.
pub const BLOCK: char = '\u{2588}';

/// `text` with every character replaced by [`BLOCK`], one block each.
pub fn mask(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    for _ in text.chars() {
        masked.push(BLOCK);
    }
    masked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mask_is_as_wide_as_the_text_it_hides() {
        assert_eq!(mask("hunter2"), "\u{2588}".repeat(7));
        // Nothing to hide, nothing written.
        assert_eq!(mask(""), "");
        // A space is a character and keeps its place.
        assert_eq!(mask("a b"), "\u{2588}\u{2588}\u{2588}");
    }

    #[test]
    fn a_wide_character_is_one_block_not_three() {
        // Counting bytes is what this test exists to keep from coming back: `é`
        // is two bytes, an emoji is four, and a block is one cell.
        assert_eq!(mask("café"), "\u{2588}".repeat(4));
        assert_eq!(mask("héllo"), "\u{2588}".repeat(5));
        assert_eq!(mask("\u{1F642}"), "\u{2588}");
        assert_eq!(mask("a\u{1F642}b"), "\u{2588}\u{2588}\u{2588}");
        // A tab is one character too, even though it draws as several cells.
        assert_eq!(mask("\t"), "\u{2588}");
    }

    #[test]
    fn a_selection_that_spans_lines_comes_back_as_one_line() {
        // Deliberate: the line endings go with the rest, because a mask that
        // kept them would keep the number of lines of the thing it hid.
        assert_eq!(mask("a\nb\n"), "\u{2588}".repeat(4));
    }
}
