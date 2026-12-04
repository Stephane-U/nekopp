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

//! The shortcut editor: its rows, its cursor, and the rule that binds a chord.
//!
//! The window draws this dialog as a shaped list and the terminal as a box of
//! cells, and what a reader does with either is the same: walk the commands, press
//! Enter, and press the chord they want. Everything except the drawing lives here,
//! because the rules are not obvious and a second copy of them would drift:
//!
//! * the list is [`Action::BINDABLE`], in that order, then the saved macros and
//!   the saved run commands -- the two rows whose number is part of the command
//!   -- and the cursor clamps at both ends rather than wrapping;
//! * capture is a mode rather than a field, so the chord that would otherwise be a
//!   command -- `Ctrl+N` while the dialog is open -- is bindable;
//! * a chord already held by another command moves to this one, because a chord
//!   means one thing and refusing the rebind would leave the reader unable to take
//!   a chord back from a command they no longer use.
//!
//! The dialog edits a copy of the keymap and hands it back, the same contract the
//! preferences dialog uses for the settings: nothing here writes to disk.

use crate::action::Action;
use crate::keymap::{Chord, Keymap};

/// The numbered rows a shortcut list offers: the saved macros first, then the
/// saved run commands, in the order their menus show them.
///
/// The counts rather than the lists, because all the dialog needs is how many
/// rows there are: what a row *is* stays in the settings, and a macro deleted
/// while the dialog is closed is a smaller count on the next open.
pub fn saved_rows(macros: usize, runs: usize) -> Vec<Action> {
    (0..macros)
        .map(Action::PlaySavedMacro)
        .chain((0..runs).map(Action::RunSaved))
        .collect()
}

/// The column the chords start at.
///
/// Wide enough for the longest command label of the list, so the two columns never
/// touch and a reader reads down either one.
pub const VALUE_COLUMN: usize = 26;

/// How many rows the list shows at once.
///
/// The window's number, kept here so a terminal box and a window box scroll on the
/// same row: a list that showed sixteen in one shell and ten in the other would make
/// the same key press land on different commands.
pub const VISIBLE: usize = 16;

/// The words at the top of the columns.
pub const HEADINGS: (&str, &str) = ("Command", "Shortcut");

/// The hint line while the cursor is looking at the list.
pub const HINT: &str = "Up/Down select   Enter rebind   Del unbind   Esc close";

/// The hint line while a chord is being waited for.
pub const CAPTURE_HINT: &str = "Press a key to bind it   Esc cancel";

/// `text` followed by spaces, up to `column` characters.
///
/// Padding rather than a second layout: a cell and a monospace glyph are both a
/// fixed width, so filling to a column is enough to line the two columns up in
/// either shell. A longer `text` is left alone.
pub fn pad(text: &str, column: usize) -> String {
    let mut out = String::with_capacity(column);
    out.push_str(text);
    for _ in text.chars().count()..column {
        out.push(' ');
    }
    out
}

/// The line above the rows, naming the two columns.
pub fn heading() -> String {
    format!("{}{}", pad(HEADINGS.0, VALUE_COLUMN), HEADINGS.1)
}

/// The row for `action`, with `value` in the chord column.
pub fn row(action: Action, value: &str) -> String {
    format!("{}{}", pad(&action.label(), VALUE_COLUMN), value)
}

/// One row of the editor: a command of this build's, or one a plugin offers.
///
/// A plugin's command has no `Action` -- its identity is the plugin's own two
/// names -- so the list holds both kinds and asks each for its label and its
/// chord. Keeping them apart here, rather than as a second list beside the first,
/// is what makes one cursor walk both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// A command of this editor's.
    Action(Action),
    /// A command a plugin offers.
    Plugin {
        /// The plugin's name, as its menu row names it.
        module: String,
        /// The command's name inside it.
        command: String,
    },
}

impl Row {
    /// The word in the left column.
    pub fn label(&self) -> String {
        match self {
            Row::Action(action) => action.label(),
            Row::Plugin { module, command } => format!("{command} ({module})"),
        }
    }
}

/// The shortcut editor's state.
pub struct List {
    open: bool,
    /// Index into [`rows`](Self::rows).
    selected: usize,
    /// The first visible index, so a long list can scroll.
    scroll: usize,
    /// Whether the next chord is bound to the selected row.
    capturing: bool,
    /// The keymap being edited. The caller reads this back after a change.
    keymap: Keymap,
    /// The rows the list offers: the fixed commands, the saved ones, then the
    /// plugin rows.
    rows: Vec<Row>,
}

impl List {
    /// A closed list with the default keymap in hand.
    pub fn new() -> Self {
        List {
            open: false,
            selected: 0,
            scroll: 0,
            capturing: false,
            keymap: Keymap::default(),
            rows: Action::BINDABLE
                .iter()
                .copied()
                .map(Row::Action)
                .collect(),
        }
    }

    /// Opens the list on a copy of `keymap`.
    ///
    /// A copy, not a reference: leaving the dialog without a change has to leave
    /// the settings alone, and the caller compares the two rather than trusting the
    /// dialog to have told it.
    pub fn open(&mut self, keymap: &Keymap) {
        self.open_with(keymap, &[], &[]);
    }

    /// Opens the list on a copy of `keymap`, with `saved` after the fixed rows.
    ///
    /// The saved rows are passed in rather than read from the settings here,
    /// because their number is all this list needs and the settings are the
    /// caller's: a macro deleted while the dialog is open is a row that stops
    /// existing, and rebuilding the list is how that is said.
    pub fn open_with(
        &mut self,
        keymap: &Keymap,
        saved: &[Action],
        plugins: &[(String, Vec<String>)],
    ) {
        self.keymap = keymap.clone();
        self.rows = Action::BINDABLE
            .iter()
            .copied()
            .map(Row::Action)
            .chain(saved.iter().copied().map(Row::Action))
            .chain(plugins.iter().flat_map(|(module, commands)| {
                commands.iter().map(|command| Row::Plugin {
                    module: module.clone(),
                    command: command.clone(),
                })
            }))
            .collect();
        self.selected = 0;
        self.scroll = 0;
        self.capturing = false;
        self.open = true;
    }

    /// The rows the list offers, in the order it draws them.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Closes the list, discarding nothing: the caller already has the edits.
    pub fn close(&mut self) {
        self.open = false;
        self.capturing = false;
    }

    /// Whether the list is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The keymap as edited so far.
    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// Whether the next chord will be bound to the selected row.
    pub fn is_capturing(&self) -> bool {
        self.capturing
    }

    /// The highlighted row.
    pub fn selected(&self) -> &Row {
        &self.rows[self.selected.min(self.rows.len() - 1)]
    }

    /// The highlighted index.
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// How many rows are on screen at once.
    pub fn visible_rows(&self) -> usize {
        VISIBLE.min(self.rows.len())
    }

    /// The first visible index.
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// Moves the highlight by `delta`, clamping at both ends and scrolling to keep
    /// it on screen.
    ///
    /// Clamping rather than wrapping, for the same reason the preferences list
    /// clamps: a list with a first and a last row should stop at them.
    pub fn move_selection(&mut self, delta: isize) {
        let last = self.rows.len() as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
        self.scroll_to_selection();
    }

    /// Highlights `index`, for a click or a page move.
    pub fn set_selected(&mut self, index: usize) {
        if index < self.rows.len() {
            self.selected = index;
            self.scroll_to_selection();
        }
    }

    /// Scrolls the minimum amount that puts the selection back on screen.
    fn scroll_to_selection(&mut self) {
        let visible = self.visible_rows();
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
    }

    /// Starts waiting for a chord.
    pub fn begin_capture(&mut self) {
        self.capturing = true;
    }

    /// Stops waiting for a chord without binding anything.
    pub fn cancel_capture(&mut self) {
        self.capturing = false;
    }

    /// Binds `chord` to the selected command.
    ///
    /// Returns whether the keymap changed. A chord already held by another command
    /// moves to this one: a chord means one thing, and silently refusing the rebind
    /// would leave the reader with no way to take a chord back from a command they
    /// no longer use.
    pub fn capture(&mut self, chord: Chord) -> bool {
        self.capturing = false;
        match self.selected().clone() {
            Row::Action(action) => {
                if self.keymap.lookup(&chord) == Some(action) {
                    return false;
                }
                self.keymap.set(action, chord);
            }
            Row::Plugin { module, command } => {
                if self.keymap.plugin_chord(&module, &command) == Some(chord) {
                    return false;
                }
                self.keymap.set_plugin(&module, &command, chord);
            }
        }
        true
    }

    /// Removes the selected command's chord.
    ///
    /// Returns whether the keymap changed, so a command that was already unbound
    /// does not trigger a write.
    pub fn unbind_selected(&mut self) -> bool {
        match self.selected().clone() {
            Row::Action(action) => {
                if self.keymap.display(action).is_empty() {
                    return false;
                }
                self.keymap.unbind(action);
            }
            Row::Plugin { module, command } => {
                if self.keymap.plugin_chord(&module, &command).is_none() {
                    return false;
                }
                self.keymap.unbind_plugin(&module, &command);
            }
        }
        true
    }

    /// The chord drawn on the right of `row`, or a dash when it has none.
    pub fn value(&self, row: &Row) -> String {
        let chord = match row {
            Row::Action(action) => self.keymap.display(*action),
            Row::Plugin { module, command } => self.keymap.plugin_display(module, command),
        };
        if chord.is_empty() {
            "-".to_string()
        } else {
            chord
        }
    }

    /// The rows on screen, as text, with the heading above them.
    ///
    /// Built here rather than in each shell because the two columns are the whole of
    /// what the dialog says: a terminal that padded its labels to a different column
    /// would be the same dialog with a different table in it.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![heading()];
        for index in self.scroll..self.scroll + self.visible_rows() {
            let Some(one) = self.rows.get(index) else {
                break;
            };
            out.push(format!(
                "{}{}",
                pad(&one.label(), VALUE_COLUMN),
                self.value(one)
            ));
        }
        out
    }
}

impl Default for List {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(text: &str) -> Chord {
        Chord::parse(text).expect("chord parses")
    }

    fn open() -> List {
        let mut list = List::new();
        list.open(&Keymap::default());
        list
    }

    #[test]
    fn the_saved_rows_come_after_the_fixed_ones_and_keep_their_numbers() {
        let mut list = List::new();
        list.open_with(&Keymap::default(), &saved_rows(2, 1), &[]);
        let rows = list.rows();
        assert_eq!(
            &rows[..Action::BINDABLE.len()],
            Action::BINDABLE
                .iter()
                .copied()
                .map(Row::Action)
                .collect::<Vec<Row>>()
        );
        assert_eq!(
            &rows[Action::BINDABLE.len()..],
            &[
                Row::Action(Action::PlaySavedMacro(0)),
                Row::Action(Action::PlaySavedMacro(1)),
                Row::Action(Action::RunSaved(0))
            ]
        );
        // The last row is reachable by keyboard, which is what makes a chord
        // bindable on it: the list clamps there rather than at the fixed rows.
        for _ in 0..rows.len() + 4 {
            list.move_selection(1);
        }
        assert_eq!(list.selected(), &Row::Action(Action::RunSaved(0)));
        // And binding it writes a name that says which run command it was.
        list.begin_capture();
        assert!(list.capture(chord("Ctrl+Alt+9")));
        assert!(
            list.keymap().render().contains("key run_saved_1 Ctrl+Alt+9"),
            "{}",
            list.keymap().render()
        );
        // What the dialog draws says the number too.
        list.set_selected(Action::BINDABLE.len());
        assert!(list.lines().iter().any(|line| line.starts_with("Play Saved Macro 1")), "{:?}", list.lines());
    }

    #[test]
    fn a_plugin_row_sits_after_the_saved_ones_and_binding_it_writes_a_plugin_line() {
        let mut list = List::new();
        let plugins = vec![
            ("ConTeXt".to_string(), vec!["Show outline".to_string()]),
            ("NppExport".to_string(), vec!["Copy RTF".to_string()]),
        ];
        list.open_with(&Keymap::default(), &saved_rows(1, 0), &plugins);
        let count = list.rows().len();
        let tail = list.rows()[count - 2..].to_vec();
        assert_eq!(
            tail,
            &[
                Row::Plugin {
                    module: "ConTeXt".to_string(),
                    command: "Show outline".to_string(),
                },
                Row::Plugin {
                    module: "NppExport".to_string(),
                    command: "Copy RTF".to_string(),
                },
            ]
        );
        // The label says which plugin the command belongs to, because two plugins
        // may well offer a command of the same name.
        assert_eq!(tail[0].label(), "Show outline (ConTeXt)");
        // A plugin's row has no chord until one is given to it.
        assert_eq!(list.value(&tail[0]), "-");
        list.set_selected(count - 1);
        list.begin_capture();
        assert!(list.capture(chord("Ctrl+Alt+P")));
        assert!(
            list.keymap()
                .render()
                .contains("plugin_key NppExport \"Copy RTF\" Ctrl+Alt+P"),
            "{}",
            list.keymap().render()
        );
        // The row now draws its chord, and taking it back empties the row again.
        assert_eq!(list.value(&tail[1]), "Ctrl+Alt+P");
        assert!(list.unbind_selected());
        assert_eq!(list.value(&tail[1]), "-");
        assert!(!list.keymap().render().contains("plugin_key"));
    }

    #[test]
    fn a_plugin_row_is_not_drawn_when_no_plugin_offers_commands() {
        // The common case: nothing installed, or nothing that declares a command.
        // The list must not grow a heading or a blank row for it.
        let mut list = List::new();
        list.open_with(&Keymap::default(), &[], &[("Idle".to_string(), Vec::new())]);
        assert_eq!(list.rows().len(), Action::BINDABLE.len());
    }

    #[test]
    fn a_list_opened_without_saved_rows_is_the_fixed_list() {
        let list = open();
        assert_eq!(
            list.rows(),
            Action::BINDABLE
                .iter()
                .copied()
                .map(Row::Action)
                .collect::<Vec<Row>>()
        );
        assert_eq!(list.visible_rows(), VISIBLE.min(Action::BINDABLE.len()));
    }

    #[test]
    fn a_new_list_is_closed_and_opening_copies_the_keymap() {
        let mut list = List::new();
        assert!(!list.is_open());
        let keymap = Keymap::default();
        list.open(&keymap);
        assert!(list.is_open());
        assert_eq!(list.keymap(), &keymap);
        // The copy is the point: the settings the caller handed over are untouched.
        list.set_selected(0);
        assert!(list.capture(chord("F7")));
        assert_ne!(list.keymap(), &keymap);
    }

    #[test]
    fn the_first_row_is_the_first_bindable_command_and_the_cursor_clamps() {
        let mut list = open();
        assert_eq!(list.selected(), &Row::Action(Action::BINDABLE[0]));
        list.move_selection(-1);
        assert_eq!(list.selected_index(), 0);
        list.move_selection(1000);
        assert_eq!(list.selected_index(), Action::BINDABLE.len() - 1);
    }

    #[test]
    fn the_cursor_scrolls_into_view_and_stops_at_the_top() {
        let mut list = open();
        let visible = list.visible_rows();
        list.move_selection(visible as isize + 2);
        assert_eq!(list.scroll(), 3);
        list.move_selection(-1000);
        assert_eq!(list.scroll(), 0);
    }

    #[test]
    fn capturing_binds_the_next_chord_and_steals_it_from_its_old_command() {
        let mut list = open();
        list.set_selected(0);
        list.begin_capture();
        assert!(list.is_capturing());
        assert!(list.capture(chord("Ctrl+D")));
        assert!(!list.is_capturing(), "a bound chord ends the capture");
        assert_eq!(
            list.keymap().lookup(&chord("Ctrl+D")),
            Some(Action::BINDABLE[0])
        );
        assert_eq!(
            list.keymap().display(Action::DuplicateLine),
            "",
            "the chord moved rather than being held twice"
        );
    }

    #[test]
    fn binding_the_chord_a_command_already_holds_changes_nothing() {
        let mut list = open();
        list.set_selected(0);
        let held = list.keymap().display(Action::BINDABLE[0]);
        assert!(!list.capture(chord(&held)));
    }

    #[test]
    fn cancelling_capture_binds_nothing() {
        let mut list = open();
        let before = list.keymap().clone();
        list.begin_capture();
        list.cancel_capture();
        assert!(!list.is_capturing());
        assert_eq!(list.keymap(), &before);
    }

    #[test]
    fn unbinding_removes_the_chord_and_the_value_becomes_a_dash() {
        let mut list = open();
        list.set_selected(0);
        assert!(list.unbind_selected());
        assert_eq!(list.keymap().display(Action::BINDABLE[0]), "");
        assert_eq!(list.value(&Row::Action(Action::BINDABLE[0])), "-");
        // Unbinding what is already unbound is not a change, so nothing is written.
        assert!(!list.unbind_selected());
    }

    #[test]
    fn the_rows_are_the_two_columns_and_the_heading_is_over_them() {
        let mut list = open();
        let lines = list.lines();
        assert_eq!(lines[0], format!("Command{}Shortcut", " ".repeat(19)));
        assert_eq!(lines.len(), 1 + list.visible_rows());
        // A row is the command's label padded to the chord column, then the chord --
        // or a dash, which is what an unbound command shows.
        let first = Action::BINDABLE[0];
        list.set_selected(0);
        assert!(list.unbind_selected());
        assert_eq!(list.lines()[1], row(first, "-"));
        let label = first.label();
        assert!(list.lines()[1].starts_with(&label), "{}", list.lines()[1]);
        assert_eq!(
            list.lines()[1].chars().nth(VALUE_COLUMN),
            Some('-'),
            "the chord starts at the column the heading named"
        );
    }

    #[test]
    fn padding_fills_to_the_column_and_leaves_a_long_word_alone() {
        assert_eq!(pad("abc", 6), "abc   ");
        assert_eq!(pad("abcdef", 3), "abcdef");
    }

    #[test]
    fn every_bindable_command_has_a_label_without_underscores() {
        for action in Action::BINDABLE {
            assert!(!action.label().is_empty());
            assert!(!action.label().contains('_'), "{}", action.label());
        }
    }
}
