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

//! The rows of a right-click menu, and which of them are live.
//!
//! The window opens these at the pointer; the terminal opens the tab's list
//! under the strip, because a mouse click is not something it can receive. What
//! the two must not do is disagree about what a tab offers, so the list is here
//! rather than in either shell, and both read the same rows in the same order
//! with the same rule for greying one out.
//!
//! A row is data: a label, the command it runs, and whether it can be picked.
//! Drawing it, hit-testing it and following the pointer are each shell's own --
//! the window shapes text into a buffer, the terminal writes characters into a
//! grid -- and neither of those belongs in a crate that has no frame to draw on.

use crate::action::Action;
use crate::tabcolour::TabColour;

/// One line of a context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A command. `enabled` false draws it dimmed and refuses the click.
    Item {
        /// What the row says.
        label: String,
        /// What picking it runs.
        action: Action,
        /// Whether it can be picked at all.
        enabled: bool,
    },
    /// A rule between two groups.
    Separator,
}

impl Entry {
    /// A command that can be picked.
    pub fn item(label: &str, action: Action, enabled: bool) -> Self {
        Self::Item {
            label: label.to_string(),
            action,
            enabled,
        }
    }

    /// An item whose label is built at the call site.
    ///
    /// Separate from `item` rather than taking `impl Into<String>`: the two
    /// callers differ in whether the label is a constant, and a signature that
    /// accepted both would hide which one a given row is.
    pub fn labelled(label: String, action: Action, enabled: bool) -> Self {
        Self::Item {
            label,
            action,
            enabled,
        }
    }

    /// A rule between two groups.
    pub fn separator() -> Self {
        Self::Separator
    }

    /// The label, or an empty string for a separator.
    pub fn text(&self) -> &str {
        match self {
            Self::Item { label, .. } => label,
            Self::Separator => "",
        }
    }

    /// Whether this entry is a command the user can pick.
    pub fn is_enabled(&self) -> bool {
        matches!(self, Self::Item { enabled: true, .. })
    }

    /// Whether this entry is a rule rather than a command.
    pub fn is_separator(&self) -> bool {
        matches!(self, Self::Separator)
    }
}

/// The commands offered by a right-click on a tab.
pub fn tab_entries(
    tabs: usize,
    active: usize,
    read_only: bool,
    pinned: bool,
    colour: TabColour,
) -> Vec<Entry> {
    vec![
        // A pinned tab cannot be closed, so the row says so rather than
        // offering a click that would be refused.
        Entry::item("Close", Action::CloseTab, !pinned),
        Entry::item("Close Others", Action::CloseOthers, tabs > 1),
        Entry::item("Close to the Left", Action::CloseToLeft, active > 0),
        Entry::item("Close to the Right", Action::CloseToRight, active + 1 < tabs),
        Entry::separator(),
        // The label says what the click will do, so a pinned tab offers Unpin.
        Entry::item(
            if pinned { "Unpin Tab" } else { "Pin Tab" },
            Action::PinTab,
            true,
        ),
        // One row that cycles rather than six that each set a colour: the menu
        // is already long, and a submenu is a second widget this does not have.
        Entry::labelled(
            format!("Tab Colour: {}", colour.label()),
            Action::TabColour,
            true,
        ),
        Entry::separator(),
        Entry::item("Save", Action::Save, true),
        Entry::item("Save As...", Action::SaveAs, true),
        Entry::item("Reload from Disk", Action::Reload, true),
        Entry::separator(),
        Entry::item("Copy Path", Action::CopyPath, true),
        Entry::item("Open Containing Folder", Action::OpenContainingFolder, true),
        Entry::separator(),
        // Always live. With one view these rows are how a user makes the second
        // one -- Notepad++ works the same way -- so greying them out until the
        // window is already split leaves the command reachable only by knowing
        // the keyboard chord, which is not a way to find a menu row.
        Entry::item("Move to Other View", Action::MoveToOtherView, true),
        Entry::item("Clone to Other View", Action::CloneToOtherView, true),
        Entry::separator(),
        // The label says what the click will do, not what the state is: a row
        // reading "Read-Only" on a read-only buffer would be a statement of fact
        // where the user is looking for an action.
        Entry::item(
            if read_only { "Make Writable" } else { "Read-Only" },
            Action::ReadOnly,
            true,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the row `label` can be picked, or `None` if there is no such row.
    fn enabled(entries: &[Entry], label: &str) -> Option<bool> {
        entries.iter().find_map(|entry| match entry {
            Entry::Item {
                label: text,
                enabled,
                ..
            } if text == label => Some(*enabled),
            _ => None,
        })
    }

    #[test]
    fn the_tab_menu_greys_close_others_with_one_tab() {
        let entries = tab_entries(1, 0, false, false, TabColour::None);
        assert_eq!(enabled(&entries, "Close Others"), Some(false));
        assert_eq!(enabled(&entries, "Close"), Some(true));
    }

    #[test]
    fn the_tab_menu_greys_close_to_the_left_on_the_first_tab() {
        let entries = tab_entries(3, 0, false, false, TabColour::None);
        assert_eq!(enabled(&entries, "Close to the Left"), Some(false));
        assert_eq!(enabled(&entries, "Close to the Right"), Some(true));
    }

    #[test]
    fn the_tab_menu_greys_close_to_the_right_on_the_last_tab() {
        let entries = tab_entries(3, 2, false, false, TabColour::None);
        assert_eq!(enabled(&entries, "Close to the Left"), Some(true));
        assert_eq!(enabled(&entries, "Close to the Right"), Some(false));
    }

    #[test]
    fn the_tab_menu_offers_the_split_commands_without_a_split() {
        // These rows make the second view, so they are live on a window that
        // has none. A user with one view who opens this menu is exactly the user
        // looking for this command.
        let entries = tab_entries(2, 0, false, false, TabColour::None);
        assert_eq!(enabled(&entries, "Move to Other View"), Some(true));
        assert_eq!(enabled(&entries, "Clone to Other View"), Some(true));
    }

    #[test]
    fn a_pinned_tab_offers_unpin_and_refuses_close() {
        let entries = tab_entries(2, 0, false, true, TabColour::None);
        assert_eq!(enabled(&entries, "Close"), Some(false));
        assert_eq!(enabled(&entries, "Unpin Tab"), Some(true));
        assert_eq!(enabled(&entries, "Pin Tab"), None);
        // Unpinned, the same two rows read the other way round.
        let entries = tab_entries(2, 0, false, false, TabColour::None);
        assert_eq!(enabled(&entries, "Close"), Some(true));
        assert_eq!(enabled(&entries, "Pin Tab"), Some(true));
        assert_eq!(enabled(&entries, "Unpin Tab"), None);
    }

    #[test]
    fn the_colour_row_names_the_colour_the_tab_has() {
        let entries = tab_entries(1, 0, false, false, TabColour::Blue);
        assert_eq!(enabled(&entries, "Tab Colour: Blue"), Some(true));
        let entries = tab_entries(1, 0, false, false, TabColour::None);
        assert_eq!(enabled(&entries, "Tab Colour: No Colour"), Some(true));
    }

    #[test]
    fn the_read_only_row_names_the_opposite_state() {
        // A row that said "Read-Only" on a read-only buffer would be a fact where
        // the user is looking for an action, so the label is what the click does.
        let entries = tab_entries(1, 0, true, false, TabColour::None);
        assert_eq!(enabled(&entries, "Make Writable"), Some(true));
        assert_eq!(enabled(&entries, "Read-Only"), None);
    }

    #[test]
    fn a_separator_carries_no_label_and_no_command() {
        let entries = tab_entries(2, 0, false, false, TabColour::None);
        let separators = entries.iter().filter(|entry| entry.is_separator()).count();
        assert_eq!(separators, 5, "the window rules the groups five times");
        // And every command has one, since a row the pointer cannot name is a
        // row the user cannot read.
        for entry in &entries {
            if let Entry::Item { label, .. } = entry {
                assert!(!label.is_empty(), "a row with no label: {entry:?}");
            }
        }
    }
}
