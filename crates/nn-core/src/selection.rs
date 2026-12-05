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

//! Carets and selections.
//!
//! A selection is an anchor plus a caret. The anchor is where the selection
//! started, the caret is where it ends — so `anchor > caret` means the user
//! dragged backwards, which matters for extending a selection with shift+arrow.
//!
//! `Selections` holds one or more of them. Column editing is the reason: a
//! rectangular block is one selection per line, and typing into it has to reach
//! every one of them.
//!
//! A caret can also stand past the end of its line, which is what virtual space
//! is: the index is then the line's last character, because an index cannot name
//! a character that is not there, and [`Selection::virtual_column`] says how many
//! columns beyond it the caret is drawn. Nothing else has to know: every command
//! that edits text works on the index, and the padding that turns a virtual
//! column into real spaces is [`crate::editor::Editor::insert`]'s.

use std::ops::Range;

/// A single caret, optionally with a selected span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    /// Where the selection began.
    pub anchor: usize,
    /// Where the caret sits.
    pub caret: usize,
    /// How many columns past the end of its line the caret stands.
    ///
    /// Zero everywhere a caret is on text, which is almost everywhere: a caret
    /// past the end of a line has no character to sit on, so `caret` names the
    /// line's last character and this says the rest of the way. Only meaningful
    /// for a collapsed selection at a line's end -- a span cannot reach past the
    /// text -- and only ever set when the editor's virtual space is on.
    pub virtual_column: usize,
}

impl Selection {
    /// A collapsed selection at `caret`.
    pub const fn caret(caret: usize) -> Self {
        Self {
            anchor: caret,
            caret,
            virtual_column: 0,
        }
    }

    /// A selection from `anchor` to `caret`.
    pub const fn new(anchor: usize, caret: usize) -> Self {
        Self {
            anchor,
            caret,
            virtual_column: 0,
        }
    }

    /// A collapsed caret at `caret`, standing `columns` past its line's end.
    ///
    /// `caret` is the index of the line's last character and `columns` is what
    /// the caret is drawn beyond it; zero columns is an ordinary caret and is
    /// kept rather than turned into something else, so a caller need not test.
    pub const fn standing(caret: usize, columns: usize) -> Self {
        Self {
            anchor: caret,
            caret,
            virtual_column: columns,
        }
    }

    /// The same selection, standing `columns` past its line's end.
    pub const fn with_virtual_column(mut self, columns: usize) -> Self {
        self.virtual_column = columns;
        self
    }

    /// The lower bound of the selected span.
    pub fn start(&self) -> usize {
        self.anchor.min(self.caret)
    }

    /// The upper bound of the selected span.
    pub fn end(&self) -> usize {
        self.anchor.max(self.caret)
    }

    /// The selected span.
    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }

    /// Whether nothing is selected.
    pub fn is_empty(&self) -> bool {
        self.anchor == self.caret
    }

    /// The number of characters selected.
    pub fn len(&self) -> usize {
        self.end() - self.start()
    }

    /// Collapses the selection to `pos`.
    pub fn collapse_to(&mut self, pos: usize) {
        self.anchor = pos;
        self.caret = pos;
    }

    /// Moves the caret to `pos`, keeping the anchor so the span grows or shrinks.
    pub fn extend_to(&mut self, pos: usize) {
        self.caret = pos;
    }
}

/// An ordered, non-overlapping set of selections with one designated as primary.
#[derive(Debug, Clone, Default)]
pub struct Selections {
    items: Vec<Selection>,
    main: usize,
}

impl Selections {
    /// A single collapsed caret.
    pub fn single(caret: usize) -> Self {
        Self {
            items: vec![Selection::caret(caret)],
            main: 0,
        }
    }

    /// A single selection spanning `anchor..caret`.
    pub fn from_range(anchor: usize, caret: usize) -> Self {
        Self {
            items: vec![Selection::new(anchor, caret)],
            main: 0,
        }
    }

    /// The selection the UI draws a caret for.
    pub fn primary(&self) -> Selection {
        self.items[self.main]
    }

    /// Which of the selections is the primary one.
    ///
    /// Needed by anything that has to remove the primary from the set, which
    /// cannot be done through `primary_mut` because the index is what matters.
    pub fn primary_index(&self) -> usize {
        self.main
    }

    /// Mutable access to the primary selection.
    pub fn primary_mut(&mut self) -> &mut Selection {
        &mut self.items[self.main]
    }

    /// Replaces the whole set with one collapsed caret.
    pub fn set_caret(&mut self, caret: usize) {
        self.items.clear();
        self.items.push(Selection::caret(caret));
        self.main = 0;
    }

    /// Replaces the whole set with one selection.
    pub fn set_single(&mut self, sel: Selection) {
        self.items.clear();
        self.items.push(sel);
        self.main = 0;
    }

    /// Replaces the whole set, naming which one is primary.
    pub fn set_selections(&mut self, sels: Vec<Selection>, main: usize) {
        if sels.is_empty() {
            self.set_caret(0);
            return;
        }
        self.main = main.min(sels.len() - 1);
        self.items = sels;
    }

    /// Replaces the whole set with collapsed carets, naming which one is primary.
    pub fn set_carets(&mut self, carets: Vec<usize>, main: usize) {
        let sels = carets.into_iter().map(Selection::caret).collect();
        self.set_selections(sels, main);
    }

    /// Every selection, primary included.
    pub fn iter(&self) -> impl Iterator<Item = Selection> + '_ {
        self.items.iter().copied()
    }

    /// The index of the primary selection within `iter`.
    ///
    /// Callers that rebuild the set from `iter` need this to name the same
    /// selection as primary afterwards, since the primary is an index and not a
    /// property of the selection itself.
    pub fn main_index(&self) -> usize {
        self.main
    }

    /// Number of selections.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the set is empty. Never true in practice; present for clippy.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Sorts by position, merges overlaps, and keeps the primary selection
    /// pointing at the same caret it did before.
    pub fn normalize(&mut self) {
        if self.items.len() <= 1 {
            return;
        }
        let main_caret = self.primary().caret;
        self.items.sort_by_key(|s| (s.start(), s.end()));

        let mut merged: Vec<Selection> = Vec::with_capacity(self.items.len());
        for sel in self.items.drain(..) {
            match merged.last_mut() {
                Some(last) if sel.start() <= last.end() => {
                    if sel.end() > last.end() {
                        last.caret = sel.caret;
                        // The virtual column belongs to the caret that won, not
                        // to the selection that lost.
                        last.virtual_column = sel.virtual_column;
                    }
                }
                _ => merged.push(sel),
            }
        }

        self.main = merged
            .iter()
            .position(|s| s.caret == main_caret)
            .unwrap_or(merged.len() - 1);
        self.items = merged;
    }

    /// Pulls every caret that stands past its line's end back onto the text.
    ///
    /// What turning virtual space off does: the caret keeps its index, which is
    /// the line's last character, and loses the columns it was drawn beyond it.
    pub fn clear_virtual_columns(&mut self) {
        for sel in &mut self.items {
            sel.virtual_column = 0;
        }
    }

    /// Remaps every position through `f`, then normalises.
    ///
    /// Used after an edit to keep carets attached to the text they were next to.
    pub fn map(&mut self, f: impl Fn(usize) -> usize) {
        for sel in &mut self.items {
            sel.anchor = f(sel.anchor);
            sel.caret = f(sel.caret);
        }
        self.normalize();
    }
}

/// Remaps a single position across an edit that replaced `range` with `new_len`
/// characters.
pub fn map_position(pos: usize, range: &Range<usize>, new_len: usize) -> usize {
    if pos <= range.start {
        pos
    } else if pos >= range.end {
        pos - (range.end - range.start) + new_len
    } else {
        range.start + new_len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_is_ordered() {
        let sel = Selection::new(9, 3);
        assert_eq!(sel.start(), 3);
        assert_eq!(sel.end(), 9);
        assert_eq!(sel.range(), 3..9);
        assert_eq!(sel.len(), 6);
        assert!(!sel.is_empty());
    }

    #[test]
    fn collapsed_selection_is_empty() {
        let sel = Selection::caret(5);
        assert!(sel.is_empty());
        assert_eq!(sel.len(), 0);
    }

    #[test]
    fn extend_keeps_anchor() {
        let mut sel = Selection::caret(5);
        sel.extend_to(9);
        assert_eq!(sel.anchor, 5);
        assert_eq!(sel.caret, 9);
        sel.extend_to(2);
        assert_eq!(sel.anchor, 5);
        assert_eq!(sel.caret, 2);
        assert_eq!(sel.range(), 2..5);
    }

    #[test]
    fn map_position_before_edit() {
        assert_eq!(map_position(2, &(5..8), 1), 2);
    }

    #[test]
    fn map_position_after_edit() {
        // Replacing 5..8 (3 chars) with 1 char shifts everything after by -2.
        assert_eq!(map_position(10, &(5..8), 1), 8);
    }

    #[test]
    fn map_position_inside_edit() {
        assert_eq!(map_position(6, &(5..8), 1), 6);
        assert_eq!(map_position(6, &(5..8), 4), 9);
    }

    #[test]
    fn a_caret_can_stand_past_the_end_of_its_line() {
        // The index is the line's last character and the column is the rest of
        // the way; a caret on text carries none of it.
        let standing = Selection::standing(3, 4);
        assert_eq!(standing.caret, 3);
        assert_eq!(standing.anchor, 3);
        assert_eq!(standing.virtual_column, 4);
        assert!(standing.is_empty(), "it is still a collapsed caret");
        assert_eq!(Selection::caret(3).virtual_column, 0);
        assert_eq!(Selection::new(1, 3).virtual_column, 0);
        // Zero columns is kept rather than turned into something else, so a
        // caller need not test before handing one over.
        assert_eq!(Selection::standing(3, 0), Selection::caret(3));
        assert_eq!(Selection::caret(3).with_virtual_column(2).virtual_column, 2);
        // Turning the feature off takes the standing away, and the index -- the
        // line's last character -- stays where it was.
        let mut sels = Selections::from_range(0, 0);
        sels.set_single(Selection::standing(3, 4));
        sels.clear_virtual_columns();
        assert_eq!(sels.primary(), Selection::caret(3));
    }

    #[test]
    fn normalize_merges_overlaps() {
        let mut sels = Selections {
            items: vec![
                Selection::new(0, 5),
                Selection::new(3, 9),
                Selection::new(20, 22),
            ],
            main: 1,
        };
        sels.normalize();
        assert_eq!(sels.len(), 2);
        assert_eq!(sels.iter().next().unwrap().range(), 0..9);
    }

    #[test]
    fn normalize_keeps_primary_caret() {
        let mut sels = Selections {
            items: vec![Selection::new(0, 5), Selection::new(3, 9)],
            main: 1,
        };
        sels.normalize();
        assert_eq!(sels.primary().caret, 9);
    }

    #[test]
    fn map_shifts_carets() {
        let mut sels = Selections::single(10);
        sels.map(|p| map_position(p, &(0..3), 0));
        assert_eq!(sels.primary().caret, 7);
    }
}
