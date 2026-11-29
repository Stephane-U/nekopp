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

//! The number that makes two tabs one document.
//!
//! Notepad++ puts one buffer in both views: type in either and the other
//! follows. This editor gives every tab a `Document` of its own, so a tab cloned
//! into the other view is a second document that joins the source's *group*, and
//! the group is what keeps the two texts equal -- each front-end copies from
//! whichever member changed before it draws.
//!
//! One tab is one group; a clone shares its source's. The number is handed out
//! here rather than in either front-end because both of them open documents, and
//! two counters would be two answers to the same question -- the drift this crate
//! exists to prevent.
//!
//! It is not saved with a session: a group says which tabs are twins *now*, and
//! the group a closed editor wrote down names tabs that will be separate
//! documents when they come back.

use std::sync::atomic::{AtomicU64, Ordering};

/// The next group the editor hands out.
///
/// Process-wide rather than a field of either shell, because opening a document
/// is the thing that needs one and it happens in paths that hold no shell state:
/// a session restore, a test, a command that starts a blank page.
static NEXT_GROUP: AtomicU64 = AtomicU64::new(1);

/// A group id no tab has yet.
///
/// Counting from one means zero is never a real group, which is what lets `0`
/// stay a harmless default for a tab that has not been given one.
pub fn fresh_group() -> u64 {
    NEXT_GROUP.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_is_a_number_no_tab_has_had() {
        let first = fresh_group();
        let second = fresh_group();
        // The counter only ever goes up, so a later call is a greater number
        // whatever the other tests in this process have taken in between.
        assert!(second > first, "{second} follows {first}");
        assert!(first > 0, "zero is the default, not a group");
    }
}
