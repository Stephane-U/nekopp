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

//! Taking one caret back off a multi-caret set.
//!
//! Notepad++'s gesture is a toggle: `Ctrl+Click` puts a caret where there is
//! none and takes away the one standing there, so a caret placed by mistake is
//! undone by pointing at it again. The window has had that since pass 292 and
//! needs nothing from here.
//!
//! A cell grid has no pointer, and the set grows from the outside inwards:
//! `Add Caret Above` walks up from the topmost caret and `Add Caret Below` down
//! from the bottom one. The same toggle applied to the outer edge is therefore
//! the keyboard's removal -- the caret the last press added is the one the next
//! press takes away -- and the outer caret is the only one a keyboard can name
//! without counting lines. That rule is here rather than in either shell
//! because both offer the row, and a second copy of it would be a second answer
//! to which caret leaves.
//!
//! The one caret that never goes is the last. A document with no caret has
//! nowhere to type, which is the sentence the terminal has said since it could
//! grow a set at all.

use nn_core::Editor;

/// Where the outer edge of the set stands.
///
/// `above` picks the topmost caret and `above == false` the bottommost. `None`
/// only for an editor with no caret at all, which its constructor makes
/// impossible: the `Option` is here so that a caller need not know that.
pub fn outer(editor: &Editor, above: bool) -> Option<usize> {
    let carets = editor.selections.iter().map(|selection| selection.caret);
    if above {
        carets.min()
    } else {
        carets.max()
    }
}

/// What one press of `Remove Caret Above` or `Below` left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A caret left the set; this many are still standing.
    Caret(usize),
    /// One caret only, so nothing could go.
    Last,
}

impl Outcome {
    /// Whether the set changed, which is what a bar colours the sentence by.
    pub fn went(self) -> bool {
        matches!(self, Outcome::Caret(_))
    }
}

/// Takes the outer caret away and leaves the rest where they stand.
///
/// The toggle is asked rather than a `remove` of its own because it is the same
/// rule the window's click runs: the position handed to it is a caret's own, so
/// it takes that one away instead of adding another.
pub fn remove_outer(editor: &mut Editor, above: bool) -> Outcome {
    if editor.caret_count() <= 1 {
        return Outcome::Last;
    }
    let Some(pos) = outer(editor, above) else {
        return Outcome::Last;
    };
    let added = editor.toggle_caret_at(pos);
    debug_assert!(!added, "the outer caret is a caret's own position");
    Outcome::Caret(editor.caret_count())
}

/// How the bar counts the set, in the words both shells use.
///
/// One caret is said in the singular: a reader who has just taken the second
/// one back is told what is left, and `1 carets` reads like a bug.
pub fn counted(carets: usize) -> String {
    if carets == 1 {
        "1 caret".to_string()
    } else {
        format!("{carets} carets")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::document::Document;

    fn editor(text: &str) -> Editor {
        Editor::new(Document::from_text(text))
    }

    #[test]
    fn a_press_takes_away_the_caret_the_last_one_added() {
        let mut ed = editor("aaa\nbbb\nccc\n");
        ed.add_caret_below();
        ed.add_caret_below();
        assert_eq!(ed.caret_count(), 3);
        // The bottom of the block goes first: that is the caret `Add Caret
        // Below` made last, and the toggle finds it by its own position.
        let outcome = remove_outer(&mut ed, false);
        assert_eq!(outcome, Outcome::Caret(2));
        assert!(outcome.went());
        let bottom = ed.doc.line_to_char(2);
        assert_eq!(outer(&ed, false), Some(ed.doc.line_to_char(1)));
        assert!(ed.selections.iter().all(|selection| selection.caret != bottom));
        // And the other edge, which is the top one.
        let top = ed.doc.line_to_char(0);
        assert_eq!(remove_outer(&mut ed, true), Outcome::Caret(1));
        assert!(ed.selections.iter().all(|selection| selection.caret != top));
    }

    #[test]
    fn the_last_caret_stays_because_a_document_without_one_has_nowhere_to_type() {
        let mut ed = editor("one\ntwo\n");
        let outcome = remove_outer(&mut ed, true);
        assert_eq!(outcome, Outcome::Last);
        assert!(!outcome.went());
        assert_eq!(ed.caret_count(), 1);
        // Both directions refuse alike: there is no edge to take away.
        assert_eq!(remove_outer(&mut ed, false), Outcome::Last);
        assert_eq!(ed.caret_count(), 1);
    }

    #[test]
    fn the_count_is_said_in_the_singular_for_one_caret() {
        assert_eq!(counted(1), "1 caret");
        assert_eq!(counted(2), "2 carets");
        assert_eq!(counted(11), "11 carets");
    }
}
