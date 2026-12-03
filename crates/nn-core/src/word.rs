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

//! What counts as part of a word.
//!
//! Four things in this editor ask the same question -- a double click, a word
//! of movement, Smart Highlighting, and the whole-word switch in a search --
//! and until this module existed each of them answered it for itself, in its
//! own copy of `is_alphanumeric() || '_'`. Notepad++ answers it once, in the
//! preferences, and every one of those four reads the answer: Delimiter >
//! Word character list, a string of characters added to the default list.
//!
//! The default list is the Unicode one, which is what every one of those four
//! copies already meant: anything `char::is_alphanumeric` accepts, plus `_`.
//! The addition is a string of characters the reader names.
//!
//! Two tables rather than one set, because of where this is called. A
//! whole-word search of a large file asks this question once per character of
//! the file, so the ASCII answer -- which is nearly every character of nearly
//! every document -- is one indexed load out of 128 flags. Everything outside
//! ASCII falls back to `is_alphanumeric` plus a binary search of what the
//! reader added, which is a handful of characters at most.

/// The characters a document treats as part of a word.
///
/// Cheap to clone, because a front-end hands the same list to every editor and
/// to the search bar, and an `Arc` around it would be a pointer chase for a
/// hundred and twenty-eight flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordChars {
    /// Which ASCII characters are word characters, indexed by their code.
    ascii: [bool; 128],
    /// What the reader added outside ASCII, sorted and without duplicates, so
    /// the answer is a binary search rather than a scan.
    extra: Vec<char>,
}

impl Default for WordChars {
    /// The list every one of the four callers meant before the preference
    /// existed: alphanumerics and the underscore.
    fn default() -> Self {
        Self::new("")
    }
}

impl WordChars {
    /// The default list, plus every character of `added`.
    ///
    /// Whitespace in `added` is dropped: the manual warns that a space in this
    /// field causes trouble, and there is no rule a space could stand for here
    /// -- a run of spaces is already a unit of its own for a double click.
    pub fn new(added: &str) -> Self {
        let mut ascii = [false; 128];
        for (code, flag) in ascii.iter_mut().enumerate() {
            let ch = char::from(code as u8);
            *flag = ch.is_ascii_alphanumeric() || ch == '_';
        }
        let mut extra = Vec::new();
        for ch in added.chars() {
            if ch.is_whitespace() {
                continue;
            }
            if (ch as u32) < 128 {
                ascii[ch as usize] = true;
            } else {
                extra.push(ch);
            }
        }
        extra.sort_unstable();
        extra.dedup();
        Self { ascii, extra }
    }

    /// Whether `ch` is part of a word.
    pub fn is_word(&self, ch: char) -> bool {
        if (ch as u32) < 128 {
            return self.ascii[ch as usize];
        }
        ch.is_alphanumeric() || self.extra.binary_search(&ch).is_ok()
    }

    /// Whether `ch` is one of the characters the reader added.
    ///
    /// The preferences row shows the list it holds; this is what a test and the
    /// documentation ask when they want to know that an addition took.
    pub fn is_added(&self, ch: char) -> bool {
        if (ch as u32) < 128 {
            let default = char::from(ch as u8);
            return self.ascii[ch as usize] && !(default.is_ascii_alphanumeric() || ch == '_');
        }
        self.extra.binary_search(&ch).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_list_is_alphanumerics_and_the_underscore() {
        let words = WordChars::default();
        assert!(words.is_word('a'));
        assert!(words.is_word('Z'));
        assert!(words.is_word('0'));
        assert!(words.is_word('_'));
        // Unicode letters and digits count, which is the point of using the
        // character's own notion rather than a table of Latin ones.
        assert!(words.is_word('é'));
        assert!(words.is_word('日'));
        // Punctuation does not, and neither does space.
        assert!(!words.is_word('.'));
        assert!(!words.is_word('-'));
        assert!(!words.is_word(' '));
        assert!(!words.is_word('\t'));
        assert!(!words.is_word('—'));
    }

    #[test]
    fn an_added_character_becomes_part_of_a_word() {
        let words = WordChars::new(".-");
        assert!(words.is_word('.'));
        assert!(words.is_word('-'));
        assert!(words.is_added('.'));
        assert!(!words.is_added('_'), "the underscore was already one");
        // Nothing outside the addition moved.
        assert!(words.is_word('a'));
        assert!(!words.is_word(','));
        // And a character outside ASCII is added the same way.
        let words = WordChars::new("·—");
        assert!(words.is_word('·'));
        assert!(words.is_word('—'));
        assert!(words.is_added('—'));
        assert_eq!(words.extra.len(), 2);
    }

    #[test]
    fn a_space_is_dropped_because_it_is_a_unit_of_its_own() {
        // The manual warns about spaces in this field, and a run of spaces is
        // already what a double click takes on blank text.
        let words = WordChars::new(" . \t-");
        assert!(!words.is_word(' '));
        assert!(words.is_word('.'));
        assert!(words.is_word('-'));
    }

    #[test]
    fn the_same_list_twice_is_the_same_value() {
        // What a front-end's cache compares: `..` and `..` have to compare
        // equal, and so do two lists built from the same string in a different
        // order, because the extras are sorted.
        assert_eq!(WordChars::new(".-"), WordChars::new("-."));
        assert_eq!(WordChars::new("··"), WordChars::new("·"));
        assert_ne!(WordChars::new("."), WordChars::new(""));
        assert_eq!(WordChars::default(), WordChars::new(" \t"));
    }
}
