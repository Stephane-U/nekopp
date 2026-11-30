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

//! Where the Help menu goes.
//!
//! The addresses moved to [`nn_shared::links`] when the terminal's Help menu
//! began opening them too: the window and the terminal draw the same menu, and two
//! lists of five addresses would be two chances to publish the wrong page. What is
//! left here is the name the window calls them by, so the four `open_page` calls in
//! `main.rs` and the About box keep reading the way they did.

pub use nn_shared::links::{community, HOME, ISSUES, LICENCE, MANUAL};

#[cfg(test)]
mod tests {
    use super::*;
    use nn_shared::action::Action;

    #[test]
    fn the_window_opens_the_pages_the_terminal_opens() {
        // A re-export that named a copy would be the second list this module was
        // folded away to avoid; comparing them is the only way to see it is not.
        assert_eq!(HOME, nn_shared::links::page_of(Action::HomePage).unwrap());
        assert_eq!(
            ISSUES,
            nn_shared::links::page_of(Action::ProjectPage).unwrap()
        );
        assert_eq!(
            MANUAL,
            nn_shared::links::page_of(Action::OnlineManual).unwrap()
        );
        assert_eq!(community(), nn_shared::links::page_of(Action::Forum).unwrap());
        assert_eq!(
            LICENCE,
            nn_shared::links::page_of(Action::License).unwrap()
        );
    }
}
