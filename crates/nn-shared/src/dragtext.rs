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

//! Carrying a selection with the pointer.
//!
//! Notepad++'s "Drag-and-Drop Move or Copy" is one gesture with two answers: a
//! selection dragged and dropped somewhere else is moved, and the same drag with
//! `Ctrl` held copies it. Neither answer is a clipboard operation -- the text
//! never leaves the document, the move is one undo step, and the selection ends
//! up on what was written, so a second drag takes hold of the result.
//!
//! The rule lives here rather than in the window because it is a rule about the
//! document, not about a pointer: which press picks a selection up, which drop
//! lands it, and where the caret goes afterwards are all questions a test can
//! ask without a window. The terminal cannot carry anything with a pointer, so
//! it is the window alone that calls this -- but the edit it produces is an
//! editor call, which is the same one both shells use for everything else.

use std::ops::Range;

use nn_core::Editor;

/// What a press picked up: the text, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carry {
    /// The characters the selection covered when the press landed.
    pub from: Range<usize>,
    /// The text itself, held so a move does not have to re-read a document its
    /// own edit is about to change.
    pub text: String,
}

impl Carry {
    /// How many characters were picked up.
    pub fn len(&self) -> usize {
        self.from.end - self.from.start
    }

    /// Whether nothing was picked up. Never true from [`pick`], which is the
    /// only constructor both shells use; present for clippy.
    pub fn is_empty(&self) -> bool {
        self.from.is_empty()
    }
}

/// What a drop did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landed {
    /// The text left where it stood and arrived where it was dropped.
    Moved,
    /// The text stayed and a copy arrived, which is the `Ctrl` answer.
    Copied,
    /// The drop was on the selection itself, or beside it: the text is already
    /// there and the document is left alone.
    Unchanged,
}

impl Landed {
    /// Whether the document changed, which is what a caller needs to know to
    /// decide whether to repaint.
    pub fn wrote(self) -> bool {
        !matches!(self, Landed::Unchanged)
    }
}

/// The selection a press at `pos` picks up, or `None` when there is nothing to
/// pick.
///
/// A press *inside* the selection carries it; a press on either edge, or
/// outside it, is an ordinary click that moves the caret. That is the one
/// distinction the gesture needs, and it is why the test is written with
/// `<=`/`>=` rather than with `contains`: a drop at either end would be a drop
/// where the text already is.
pub fn pick(editor: &Editor, pos: usize) -> Option<Carry> {
    let from = editor.selections.primary().range();
    if from.is_empty() || pos <= from.start || pos >= from.end {
        return None;
    }
    Some(Carry {
        text: editor.doc.slice(from.clone()),
        from,
    })
}

/// Whether a drop at `to` is somewhere other than where the text stands.
pub fn lands(from: &Range<usize>, to: usize) -> bool {
    to < from.start || to > from.end
}

/// Drops what `carry` holds at `to`, moving it or copying it.
///
/// A move is one `replace_ranges` call with two edits, so one undo takes the
/// whole gesture back -- not a delete that a second undo would have to find.
/// The selection then covers what arrived, which is what makes the gesture
/// repeatable.
pub fn land(editor: &mut Editor, carry: &Carry, to: usize, copy: bool) -> Landed {
    let to = to.min(editor.doc.len_chars());
    if !lands(&carry.from, to) {
        return Landed::Unchanged;
    }
    let len = carry.len();
    let edits = if copy {
        vec![(to..to, carry.text.clone())]
    } else if to <= carry.from.start {
        vec![(to..to, carry.text.clone()), (carry.from.clone(), String::new())]
    } else {
        vec![(carry.from.clone(), String::new()), (to..to, carry.text.clone())]
    };
    editor.replace_ranges(&edits);
    // Where the text ended up, in the document the edit has already reshaped:
    // a drop before the hole it left moves the arrival back by the hole's
    // width, and a drop after it does not.
    let at = if copy || to <= carry.from.start {
        to
    } else {
        to - len
    };
    editor.select_range(at..at + len);
    if copy {
        Landed::Copied
    } else {
        Landed::Moved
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
    fn a_press_inside_a_selection_picks_it_up_and_one_on_its_edge_does_not() {
        let mut ed = editor("alpha beta gamma\n");
        ed.select_range(6..10);
        // Inside: the pointer landed on the text it is about to carry.
        assert!(pick(&ed, 7).is_some());
        // On either edge, and outside: an ordinary click.
        assert!(pick(&ed, 6).is_none());
        assert!(pick(&ed, 10).is_none());
        assert!(pick(&ed, 0).is_none());
        // A bare caret carries nothing at all.
        ed.set_caret(3);
        assert!(pick(&ed, 3).is_none());
    }

    #[test]
    fn a_move_leaves_the_text_where_it_was_dropped_and_one_undo_takes_it_back() {
        let mut ed = editor("alpha beta gamma\n");
        ed.select_range(6..10);
        let carry = pick(&ed, 7).expect("the selection was picked up");
        assert_eq!(carry.text, "beta");
        // Dropped at the end of the line, which is past the selection: the text
        // lands against `gamma`, because the drop was after it.
        assert_eq!(land(&mut ed, &carry, 16, false), Landed::Moved);
        assert_eq!(ed.doc.text(), "alpha  gammabeta\n");
        // The arrival is selected, so the next drag takes hold of it.
        assert_eq!(ed.selection_start(), 12);
        assert_eq!(ed.selection_end(), 16);
        ed.undo();
        assert_eq!(ed.doc.text(), "alpha beta gamma\n", "one undo");
    }

    #[test]
    fn a_drop_before_the_text_moves_it_back_without_losing_a_character() {
        let mut ed = editor("alpha beta gamma\n");
        ed.select_range(6..10);
        let carry = pick(&ed, 7).expect("the selection was picked up");
        // Before the hole: the arrival is at the drop, not at the drop minus
        // the hole, which is the arithmetic the other direction needs.
        assert_eq!(land(&mut ed, &carry, 0, false), Landed::Moved);
        assert_eq!(ed.doc.text(), "betaalpha  gamma\n");
        assert_eq!((ed.selection_start(), ed.selection_end()), (0, 4));
    }

    #[test]
    fn the_ctrl_answer_copies_and_leaves_the_original_alone() {
        let mut ed = editor("alpha beta gamma\n");
        ed.select_range(6..10);
        let carry = pick(&ed, 7).expect("the selection was picked up");
        assert_eq!(land(&mut ed, &carry, 16, true), Landed::Copied);
        assert_eq!(ed.doc.text(), "alpha beta gammabeta\n");
        assert_eq!((ed.selection_start(), ed.selection_end()), (16, 20));
    }

    #[test]
    fn a_drop_on_the_selection_or_beside_it_changes_nothing() {
        let mut ed = editor("alpha beta gamma\n");
        ed.select_range(6..10);
        let carry = pick(&ed, 7).expect("the selection was picked up");
        for to in [6, 8, 10, 9] {
            assert_eq!(land(&mut ed, &carry, to, false), Landed::Unchanged, "{to}");
            assert_eq!(ed.doc.text(), "alpha beta gamma\n");
        }
        assert!(!Landed::Unchanged.wrote());
        assert!(Landed::Moved.wrote());
    }
}
