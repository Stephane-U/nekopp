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

//! What the Summary command says about the document in front.
//!
//! One sentence, and the same one in both programs: the window puts it on its
//! status line, the terminal on the line below the text. It is written here
//! because a count spelled twice is two counts, and the second one is the one
//! nobody re-reads when a line terminator changes what a line is.

use nn_core::editor::Editor;

/// How many lines, words and characters the document has, and what the
/// selection covers when there is one.
///
/// The words are counted by `split_whitespace`, which is what the window has
/// always done: a run of spaces is one gap, not four, and a document of blank
/// lines has no words in it.
pub fn of(editor: &Editor) -> String {
    let doc = &editor.doc;
    let chars = doc.len_chars();
    let lines = doc.len_lines();
    let words = doc.slice(0..chars).split_whitespace().count();
    let selected = editor.selection_len();
    if selected > 0 {
        let selected_words = editor.selected_text().split_whitespace().count();
        format!(
            "{lines} lines, {words} words, {chars} characters; selection: \
             {selected} characters, {selected_words} words"
        )
    } else {
        format!("{lines} lines, {words} words, {chars} characters")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::document::Document;
    use nn_core::selection::Selection;

    fn editor(text: &str) -> Editor {
        Editor::new(Document::from_text(text))
    }

    #[test]
    fn a_document_with_no_selection_is_three_counts() {
        // Three lines, four words, and the terminator after `b` counts as a
        // character of its own -- which is why the sentence is written once.
        let ed = editor("a b\nc\n");
        assert_eq!(of(&ed), "3 lines, 3 words, 6 characters");
    }

    #[test]
    fn a_selection_adds_what_it_covers() {
        let mut ed = editor("one two\nthree\n");
        ed.selections.set_single(Selection::new(0, 7));
        assert_eq!(
            of(&ed),
            "3 lines, 3 words, 14 characters; selection: 7 characters, 2 words"
        );
    }

    #[test]
    fn a_caret_alone_is_not_a_selection() {
        let mut ed = editor("plain");
        ed.set_caret(2);
        assert_eq!(of(&ed), "1 lines, 1 words, 5 characters");
    }
}
