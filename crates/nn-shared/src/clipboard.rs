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

//! The clipboard history: the last ten things this program put on the clipboard.
//!
//! It is not the system clipboard. A clipboard is the program's own list of what
//! it copied, which is why it can be shown at all: the terminal can write to the
//! terminal's clipboard with `OSC 52` but cannot read it back, and a history that
//! depended on reading would be a panel that says nothing in a terminal and
//! everything in a window. Both shells remember what they hand out, in the same
//! order, by the same rule.
//!
//! The rule, in one place because two copies of it would drift: a copy identical
//! to the newest entry is not recorded again -- pressing copy twice on the same
//! line should not fill the list with it -- and the list keeps [`ENTRIES`] of
//! them, newest first.

use nn_core::encoding::Encoding;

/// How many entries the history keeps.
pub const ENTRIES: usize = 10;

/// How wide a row of the list is drawn before the text is cut.
pub const LABEL_WIDTH: usize = 60;

/// The last few things that were copied, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    entries: Vec<String>,
}

impl History {
    /// An empty history.
    pub fn new() -> Self {
        History::default()
    }

    /// Records `text` as the newest entry.
    ///
    /// Nothing is copied twice in a row: the comparison is with the newest entry
    /// rather than with all of them, because copying `a`, then `b`, then `a` again
    /// is three acts and the third is the one the reader wants at the top.
    pub fn remember(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.entries.first().is_some_and(|newest| newest == text) {
            return;
        }
        self.entries.insert(0, text.to_string());
        self.entries.truncate(ENTRIES);
    }

    /// The entries, newest first.
    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Entry `index`, counted from the newest.
    pub fn get(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(String::as_str)
    }

    /// Whether anything has been copied yet.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// How many entries there are.
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// The row an entry is drawn as: its first line, trimmed, cut to fit.
///
/// One line per row rather than the whole block: a multi-line copy would push the
/// list off the screen and hide the entries under it, in a window and in a terminal
/// alike. The text pasted is still the whole block -- the row is a label, not the
/// entry.
pub fn label(text: &str) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    if first.chars().count() > LABEL_WIDTH {
        let cut: String = first.chars().take(LABEL_WIDTH - 1).collect();
        format!("{cut}\u{2026}")
    } else {
        first.to_string()
    }
}

/// The bytes a binary copy puts on the clipboard: the taken text under the
/// document's own encoding.
///
/// A selection is not a file, so the byte-order mark stays out: it is the
/// file's mark, it is not in the document's text, and a paste with the same
/// set reads one when the document it lands in has it. Everything the set can
/// spell goes over unchanged, which is the point -- a table taken out of a
/// Shift-JIS page comes back as the bytes that page had, not as UTF-8 it was
/// converted into on the way.
///
/// One loss is real and happens before this function: `Encoding::decode` turns
/// a high byte its page leaves undefined into `U+FFFD`, because the document
/// has already shown it as one, so the byte comes back as `?`. What the
/// document holds is what a copy can carry.
pub fn binary_bytes(text: &str, encoding: Encoding) -> Vec<u8> {
    let encoded = encoding.encode(text);
    let bom = encoding.bom();
    encoded.strip_prefix(bom).unwrap_or(&encoded).to_vec()
}

/// The text a binary paste makes of `bytes`, read through the same encoding.
///
/// The other half of [`binary_bytes`], and the reason the rule has one home:
/// the window decodes what the terminal wrote, and a shell that guessed at the
/// set would insert the mojibake binary copy exists to avoid. A byte the set
/// leaves undefined still arrives as the replacement character, exactly as it
/// would have from a file.
pub fn binary_text(bytes: &[u8], encoding: Encoding) -> String {
    encoding.decode(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_goes_on_top_and_the_same_one_twice_does_not() {
        let mut history = History::new();
        assert!(history.is_empty());
        history.remember("one");
        history.remember("two");
        // Pressing copy twice on the same text is one act, not two.
        history.remember("two");
        assert_eq!(history.entries(), ["two", "one"]);
        // The same text again after something else is a new entry: it is the one
        // the reader wants at the top.
        history.remember("one");
        assert_eq!(history.entries(), ["one", "two", "one"]);
        assert_eq!(history.get(1), Some("two"));
        assert_eq!(history.get(9), None);
        // An empty copy cannot arrive: there is nothing to paste back.
        history.remember("");
        assert_eq!(history.len(), 3);
    }

    #[test]
    fn the_history_keeps_ten_entries_and_drops_the_oldest() {
        let mut history = History::new();
        for index in 0..12 {
            history.remember(&format!("entry {index}"));
        }
        assert_eq!(history.len(), ENTRIES);
        assert_eq!(history.get(0), Some("entry 11"));
        assert_eq!(history.get(9), Some("entry 2"), "the two oldest are gone");
    }

    #[test]
    fn a_row_is_the_first_line_cut_to_fit() {
        assert_eq!(label("  one\nsecond line  "), "one");
        assert_eq!(label("one"), "one");
        assert_eq!(label(""), "");
        // A row that kept its tenth of the screen would be a list of one entry.
        let long = "x".repeat(LABEL_WIDTH + 20);
        let row = label(&long);
        assert_eq!(row.chars().count(), LABEL_WIDTH);
        assert!(row.ends_with('\u{2026}'), "{row}");
        // A row exactly at the width is whole: the ellipsis says something was
        // dropped, and nothing was.
        let exact = "y".repeat(LABEL_WIDTH);
        assert_eq!(label(&exact), exact);
    }

    #[test]
    fn a_binary_copy_is_the_taken_text_in_the_documents_own_bytes() {
        let cp = Encoding::by_name("Windows-1252").expect("a code page");
        // The accent is the one byte the page has for it, not the two UTF-8
        // would have spent and not a replacement.
        assert_eq!(binary_bytes("café", cp), [0x63, 0x61, 0x66, 0xE9]);
        // A mark belongs to the file, not to a selection out of it.
        assert_eq!(Encoding::Utf8Bom.bom(), [0xEF, 0xBB, 0xBF]);
        assert_eq!(binary_bytes("héllo", Encoding::Utf8Bom), "héllo".as_bytes());
        // And text the page cannot spell arrives as the question mark the
        // encoder has always used for it rather than as a silent nothing.
        assert_eq!(binary_bytes("你好", cp), b"??");
    }

    #[test]
    fn a_binary_copy_pastes_back_as_the_text_it_was_taken_from() {
        let cp = Encoding::by_name("Windows-1252").expect("a code page");
        let cases = [
            (cp, "Grüße, Straße"),
            (Encoding::Utf8, "héllo wörld"),
            (Encoding::Utf16Le, "你好"),
            (Encoding::Utf16Be, "こんにちは"),
        ];
        for (encoding, text) in cases {
            let bytes = binary_bytes(text, encoding);
            assert_eq!(
                binary_text(&bytes, encoding),
                text,
                "{} lost the round trip",
                encoding.name()
            );
        }
    }

    #[test]
    fn a_byte_the_page_leaves_undefined_is_already_lost_before_the_copy() {
        let cp = Encoding::by_name("Windows-1252").expect("a code page");
        // 0x81 is one of the five bytes this page leaves out. The document
        // holds the replacement character for it, so no copy of the text can
        // bring the byte back -- what the document holds is what a copy has.
        let held = binary_text(&[0x81], cp);
        assert_eq!(held, "\u{FFFD}");
        assert_eq!(binary_bytes(&held, cp), b"?");
    }
}
