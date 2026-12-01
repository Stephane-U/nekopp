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

//! The order the open documents were last worked in.
//!
//! Notepad++'s Document List is the one list whose rows are the tabs, and it
//! offers the order a reader reaches for when the strip has grown past the names
//! they can see: the document they were in a moment ago, then the one before it.
//! That order is not the strip's, and it cannot be read out of the strip -- it is
//! something only the shell knows, because only the shell sees which tab was in
//! front.
//!
//! So the shell tells this module which document it is looking at, and asks for
//! the order back. The answer is a list of indices, the rule [`crate::windoworder`]
//! follows and for the same reason: a `Tab` owns an editor, a highlighter and a
//! fold tree, and this module has no business moving those.
//!
//! A document is named here by a *stamp*, not by its position. Positions move --
//! a tab is closed, the strip is sorted, a tab is dragged to the front -- and an
//! order kept in positions would then be an order of different documents. A
//! stamp is handed out once, when the tab opens, and outlives every reordering.
//! A tab that has none -- one restored from a session written before this
//! existed -- simply sorts after the ones that do, in strip order, which is what
//! the list showed before.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// The next stamp the editor hands out.
///
/// Process-wide rather than a field of either shell, the way
/// [`crate::group::fresh_group`] is: opening a document is the thing that needs
/// one, and it happens in paths that hold no shell state -- a session restore, a
/// test, a command that starts a blank page.
static NEXT_STAMP: AtomicU64 = AtomicU64::new(1);

/// An identity for a tab that no other tab of this process has.
///
/// Counting from one means zero is never a real stamp, which is what lets a tab
/// that was never given one stay a harmless default.
pub fn stamp() -> u64 {
    NEXT_STAMP.fetch_add(1, Ordering::Relaxed)
}

/// The documents in the order they were last in front, most recent first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mru {
    /// The stamps, the one in front first. Holds stamps of documents that may
    /// have been closed since; [`Mru::order`] is what drops those.
    used: Vec<u64>,
}

impl Mru {
    /// No document has been looked at yet.
    pub fn new() -> Self {
        Mru { used: Vec::new() }
    }

    /// The document that was in front last, if one ever was.
    ///
    /// What a shell compares its active tab with before calling [`Mru::touch`]:
    /// a frame that changes nothing should not rewrite the list.
    pub fn front(&self) -> Option<u64> {
        self.used.first().copied()
    }

    /// Puts `stamp` in front, taking it out of wherever it stood.
    ///
    /// Cheap, and meant to be: a shell calls this once per frame with the tab it
    /// is showing, so the list follows the reader without anything having to
    /// remember to tell it. Moving the stamp rather than adding a second one is
    /// what keeps [`Mru::front`] the only place a document appears.
    pub fn touch(&mut self, stamp: u64) {
        if self.used.first() == Some(&stamp) {
            return;
        }
        self.used.retain(|&held| held != stamp);
        self.used.insert(0, stamp);
    }

    /// Forgets `stamp`, for a document that has been closed.
    ///
    /// Not required for correctness -- [`Mru::order`] drops what it is not given
    /// -- but a session that opens and closes a thousand files would otherwise
    /// keep a thousand numbers for documents nobody has.
    pub fn forget(&mut self, stamp: u64) {
        self.used.retain(|&held| held != stamp);
    }

    /// How many documents have been in front, closed ones included.
    pub fn len(&self) -> usize {
        self.used.len()
    }

    /// Whether no document has been in front yet.
    pub fn is_empty(&self) -> bool {
        self.used.is_empty()
    }

    /// The indices of `stamps`, in the order they were last in front.
    ///
    /// A document that has never been in front comes after every one that has,
    /// in the order `stamps` gives them, which is the strip's. Every index comes
    /// back exactly once, so the answer is a permutation of the tabs and is safe
    /// to index with.
    pub fn order(&mut self, stamps: &[u64]) -> Vec<usize> {
        let place: HashMap<u64, usize> = stamps
            .iter()
            .enumerate()
            .map(|(at, &stamp)| (stamp, at))
            .collect();
        self.used.retain(|stamp| place.contains_key(stamp));
        let mut order: Vec<usize> = self
            .used
            .iter()
            .filter_map(|stamp| place.get(stamp).copied())
            .collect();
        let listed: HashSet<usize> = order.iter().copied().collect();
        order.extend((0..stamps.len()).filter(|at| !listed.contains(at)));
        order
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three documents, stamped 10, 20 and 30.
    const STAMPS: [u64; 3] = [10, 20, 30];

    #[test]
    fn every_stamp_is_a_number_no_tab_has_had() {
        let first = stamp();
        let second = stamp();
        assert!(second > first, "{second} follows {first}");
        assert!(first > 0, "zero is the default, not a stamp");
    }

    #[test]
    fn the_document_touched_last_comes_first() {
        let mut mru = Mru::new();
        assert_eq!(mru.front(), None);
        mru.touch(20);
        assert_eq!(mru.front(), Some(20));
        mru.touch(30);
        mru.touch(10);
        // The stamp 10 is the first of the three, and it is the one in front.
        assert_eq!(mru.order(&STAMPS), vec![0, 2, 1]);
        // Touching the one already in front changes nothing, which is what
        // makes it safe to call once a frame.
        let before = mru.clone();
        mru.touch(10);
        assert_eq!(mru, before);
    }

    #[test]
    fn touching_again_moves_a_document_rather_than_listing_it_twice() {
        let mut mru = Mru::new();
        mru.touch(10);
        mru.touch(20);
        mru.touch(10);
        assert_eq!(mru.len(), 2);
        assert_eq!(mru.order(&STAMPS), vec![0, 1, 2]);
    }

    #[test]
    fn a_document_never_in_front_comes_after_the_ones_that_were() {
        let mut mru = Mru::new();
        mru.touch(30);
        // The other two keep the strip's order among themselves.
        assert_eq!(mru.order(&STAMPS), vec![2, 0, 1]);
        // And with nothing used at all, the strip's order is the answer.
        assert_eq!(Mru::new().order(&STAMPS), vec![0, 1, 2]);
    }

    #[test]
    fn a_closed_document_leaves_the_order_and_the_list_shrinks() {
        let mut mru = Mru::new();
        mru.touch(10);
        mru.touch(20);
        mru.touch(30);
        // The document stamped 20 is closed: its stamp is no longer handed in.
        let rest = [10u64, 30];
        // The stamp 30 was in front of the one stamped 10, and both moved down a
        // place when the closed one left.
        assert_eq!(mru.order(&rest), vec![1, 0]);
        // And `order` forgets it, so the list does not grow into a history.
        assert_eq!(mru.len(), 2);
        assert_eq!(mru, {
            let mut expected = Mru::new();
            expected.touch(10);
            expected.touch(30);
            expected
        });
    }

    #[test]
    fn forgetting_a_document_takes_it_out_and_forgetting_twice_is_nothing() {
        let mut mru = Mru::new();
        mru.touch(10);
        mru.touch(20);
        mru.forget(10);
        assert_eq!(mru.order(&STAMPS), vec![1, 0, 2]);
        mru.forget(10);
        mru.forget(99);
        assert_eq!(mru.len(), 1);
    }

    #[test]
    fn one_document_and_none_at_all_are_lists_too() {
        let mut mru = Mru::new();
        assert_eq!(mru.order(&[]), Vec::<usize>::new());
        mru.touch(7);
        assert_eq!(mru.order(&[7]), vec![0]);
    }
}
