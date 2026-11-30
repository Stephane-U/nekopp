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
//! The addresses live here rather than at the five calls that open a page,
//! because a link is the one thing in the program that nothing can check by
//! looking at it: it either opens a browser at the right page or it does not, and
//! the only way to see that it is wrong is to read the string. From a module, a
//! test can.
//!
//! They are shared rather than the window's, because both front-ends draw the
//! same Help menu and a terminal opens a browser as readily as a window does. Two
//! lists of five addresses would be two chances to publish the wrong document,
//! and the second list would be found wrong only by whoever read both.
//!
//! `HOME`, `ISSUES` and `MANUAL` are this project's pages. [`community`] is the
//! About box's LinkedIn address, taken from there rather than copied, so the two
//! cannot drift apart.

use crate::action::Action;

/// The project's home: the repository, whose README says how to build it.
pub const HOME: &str = "https://github.com/Stephane-U/nekopp";
/// Where a bug report or a question goes.
pub const ISSUES: &str = "https://github.com/Stephane-U/nekopp/issues";
/// The reference document, rendered by GitHub from the markdown the PDF is built
/// from.
pub const MANUAL: &str =
    "https://github.com/Stephane-U/nekopp/blob/main/docs/nekopp-features.md";

/// The licence: the GNU project's own page for the GPLv3, which is the text in
/// `LICENSE` and the one an offline copy cannot show.
pub const LICENCE: &str = "https://www.gnu.org/licenses/gpl-3.0.html";

/// The community row: where the author can be reached.
pub fn community() -> &'static str {
    crate::about::LINK_URL
}

/// The address a Help row opens, or `None` when `action` is not one of them.
///
/// One table for the five rows, because the alternative is the same five names
/// spelled out once per front-end: a row whose address was edited in one of them
/// and not the other would open a different page depending on which program the
/// reader happened to start.
pub fn page_of(action: Action) -> Option<&'static str> {
    match action {
        Action::HomePage => Some(HOME),
        Action::ProjectPage => Some(ISSUES),
        Action::OnlineManual => Some(MANUAL),
        Action::Forum => Some(community()),
        Action::License => Some(LICENCE),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu;

    #[test]
    fn every_page_is_https_on_this_project() {
        for url in [HOME, ISSUES, MANUAL] {
            assert!(
                url.starts_with("https://github.com/Stephane-U/nekopp"),
                "{url}"
            );
        }
        assert!(community().starts_with("https://"), "{}", community());
        assert!(LICENCE.starts_with("https://"), "{LICENCE}");
    }

    #[test]
    fn the_licence_row_opens_the_gpl() {
        // The source tree's `LICENSE` is the same document, but a browser cannot
        // be sent to a path it does not know, and a link that pointed at a
        // Notepad++ page would be a copy of somebody else's terms.
        assert_eq!(page_of(Action::License), Some(LICENCE));
        assert_eq!(LICENCE, "https://www.gnu.org/licenses/gpl-3.0.html");
    }

    #[test]
    fn the_manual_is_the_reference_the_pdf_is_built_from() {
        assert!(
            MANUAL.ends_with("/blob/main/docs/nekopp-features.md"),
            "{MANUAL}"
        );
        assert_eq!(page_of(Action::OnlineManual), Some(MANUAL));
    }

    #[test]
    fn the_community_link_is_the_about_box_link() {
        assert_eq!(community(), crate::about::LINK_URL);
        assert_eq!(page_of(Action::Forum), Some(crate::about::LINK_URL));
    }

    #[test]
    fn every_link_row_the_help_menu_carries_has_an_address() {
        // The menu and the table are two lists, and this is the one place they
        // are compared: a row added to Help without an address here would open
        // nothing, and an address here for a row the menu does not carry would
        // never be read. Both are the same mistake -- the two disagreeing.
        let rows: Vec<Action> = menu::help_items()
            .into_iter()
            .filter(|item| page_of(item.action).is_some())
            .map(|item| item.action)
            .collect();
        assert_eq!(
            rows,
            [
                Action::HomePage,
                Action::ProjectPage,
                Action::OnlineManual,
                Action::Forum,
                Action::License,
            ]
        );
        assert_eq!(page_of(Action::About), None, "the About box is not a page");
    }
}
