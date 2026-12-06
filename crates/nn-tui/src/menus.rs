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

//! The menu bar and its dropdowns, in cells.
//!
//! The rows are not written here. They come from `nn_shared::menu`, which is the
//! same tree the windowed front-end shapes glyphs from, so a command added to a
//! menu is on both bars before either program is run -- that is the whole point
//! of that crate. What this module owns is the terminal's share: which menu is
//! open, which row is under the cursor, the chain of submenus, and the drawing of
//! a box with rows in it.
//!
//! The navigation is Midnight Commander's, since the terminal user already knows
//! it: `F9` opens the first title, Down opens its dropdown, Up and Down walk the
//! rows, Enter runs the row and opens a submenu, Esc backs out one level and
//! closes at the top. Left and Right walk the titles and nothing else, with or
//! without a dropdown: Right goes to the next menu and opens its rows at any
//! depth, and Left is one step back, out of a submenu first. So File to Edit is
//! one press, as on a window's menu bar. A key that runs a command the shell does
//! not have yet is not silently ignored: it says so, in the same words the window
//! would use for its label.
//!
//! Every title and every row also carries one letter, drawn in an ink of its own
//! and read off the label by `nn_shared::menu::mnemonics`, so a press reaches a
//! command in one keystroke: `Alt` plus a title's letter opens that menu on its
//! first row, and `Alt` plus a row's letter runs it. Only the letters on screen
//! are claimed -- the bar's thirteen, and the rows of the level that is open --
//! because a menu whose letters reached rows nobody can see would be a keyboard
//! shortcut pretending to be a menu.

use nn_core::plugin::Inventory;
use nn_shared::action::Action;
use nn_shared::i18n::Catalog;
use nn_shared::keymap::{Chord, Keymap};
use nn_shared::menu::{menus, mnemonics, Contents, Item, Menu, Mnemonic};

use crate::keys::{Erase, Key};
use crate::palette::Tone;
use crate::screen::Grid;
use crate::shortcuts::deliverable;

use unicode_width::UnicodeWidthChar;

/// The character drawn on a row that opens a submenu.
const ARROW: char = '▸';

/// One open dropdown: which menu, which row of it is highlighted, and how far
/// down the rows the box has been scrolled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Open {
    /// The submenu's index in the level above it, and its own index in the bar
    /// for the outermost level.
    at: usize,
    /// The highlighted row, or `None` while a submenu is open beside it.
    row: Option<usize>,
    /// The first row of the box, which is not the first row of the menu once the
    /// menu is taller than the screen.
    scroll: usize,
    /// How many rows the box drew, which only the frame knows.
    ///
    /// Written by [`Menus::draw`] and read by the moves, the way
    /// `Results::visible` is: a page of a dropdown is what the terminal had room
    /// to show, and nothing else can answer it.
    visible: usize,
}

impl Open {
    /// A level on `at`, with nothing highlighted and nothing scrolled.
    fn at(at: usize) -> Self {
        Open {
            at,
            row: None,
            scroll: 0,
            visible: 0,
        }
    }
}

/// The bar, the dropdowns, and where the cursor is.
pub struct Menus {
    menus: Vec<Menu>,
    /// The chain of open levels, outermost first. Empty when the bar is closed.
    open: Vec<Open>,
    /// Whether the bar itself has the focus, as opposed to a dropdown.
    bar: bool,
    /// Whether the bar is on screen with no menu open.
    ///
    /// The window's bar is furniture and this is the same setting that decides
    /// it -- `Hide Menu Bar` off is a bar that is always there, on is Midnight
    /// Commander's, which `F9` brings up and `Escape` puts away. The shell reads
    /// the settings and sets it; nothing here decides.
    permanent: bool,
    /// The catalogue the titles and labels are read through, or `None` for
    /// English.
    ///
    /// The tree is the shared one and its labels are written in English; a
    /// translation is a lookup applied where a label is drawn and where it is
    /// measured, which is why this is a field rather than a second tree.
    catalog: Option<Catalog>,
    /// The plugins the bar was last built for, so a plugin row's chord column
    /// can be resolved from the plugin's name and its command's.
    plugins: Vec<nn_shared::menu::PluginMenu>,
    /// The keymap the column was last filled from, kept so a plugin submenu
    /// rebuilt later prints the chords it has now rather than none.
    keymap: Keymap,
}

impl Menus {
    /// The bar, built from the shared tree with the chords from `keymap` and the
    /// recent files from `recent`.
    ///
    /// The recent list and the two saved lists -- the macros and the Run
    /// commands -- are part of the tree rather than something their menus add
    /// when they are opened, because the shared tree is the one place that knows
    /// the rows are in the order Notepad++ puts them. A new recent file, macro
    /// or command therefore means a new tree, which is what the shell rebuilds
    /// when one of the lists changes.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        keymap: &Keymap,
        recent: &[String],
        recent_submenu: bool,
        macros: &[String],
        runs: &[String],
        languages: &[String],
        language_problems: &[String],
        language_plugins: &[(usize, String)],
        erase: Erase,
    ) -> Self {
        // The themes, from the list the Preferences dialog's Theme row shows,
        // so the menu and the row cannot disagree about the names or their
        // order. Read here rather than handed in through an argument: the list
        // is the shared vocabulary's -- the built-in palettes and then the
        // `stylers.xml` files in the themes folder -- not the shell's, and the
        // shell that passes the recent files and the languages has no more
        // claim to it.
        let names = nn_shared::themes::labels();
        let themes: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut menus = menus(Contents {
            recent,
            recent_submenu,
            macros,
            runs,
            languages,
            language_problems,
            language_plugins,
            themes: &themes,
            // The terminal offers no interface-language row: its Preferences
            // dialog has the Language row, and a menu of translations in a
            // terminal would be a second list to keep in step for one shell.
            interface_languages: &[],
        });
        for menu in &mut menus {
            fill_shortcuts(keymap, &[], &mut menu.items, erase);
        }
        let mut menus = Menus {
            menus,
            open: Vec::new(),
            bar: true,
            // The shell sets this from the settings, which is where the window
            // reads the same answer from.
            permanent: false,
            catalog: None,
            plugins: Vec::new(),
            keymap: keymap.clone(),
        };
        menus.add_split_rows();
        menus.add_rows_for_the_chords_a_terminal_cannot_send();
        // The rows above were added after the shared tree was built, so their
        // chord column is filled here: the builder could not fill a row that did
        // not exist yet, and a row whose chord the keymap holds must print it --
        // that is the rule the audit pins, and it is why the caret pair carries
        // `Ctrl+Alt+Up` and `Down` on the Edit menu's rows.
        for menu in &mut menus.menus {
            fill_shortcuts(keymap, &[], &mut menu.items, erase);
        }
        menus
    }

    /// Puts the four rows of the split view into the View menu.
    ///
    /// The shared tree is the window's, and the window reaches these four
    /// commands by chord -- `Ctrl+Alt+Shift+V` and its three neighbours -- and has
    /// never offered them from a menu. A terminal cannot send that chord: a
    /// terminal folds `Ctrl+Shift+V` and `Ctrl+V` into one byte, so the modifier
    /// the window binds is not a key this front-end has. The rows go in beside
    /// `Focus on Another View`, which is where a reader looking for the split
    /// would look, and they are the only rows the terminal adds to the tree: the
    /// chord column stays empty for them, because a chord no terminal can send
    /// would be a promise this front-end cannot keep.
    /// Puts a row in the tree for every command whose chord a terminal cannot
    /// send, because a menu is the only way left to run it.
    ///
    /// The window reaches these three by key and has never needed a row: it hears
    /// `Ctrl+Tab`, `Ctrl+Shift+L` and `Ctrl+Alt` with an arrow. A terminal sends
    /// `0x09` for the first, which is the Tab key, and `Ctrl+L` for the second,
    /// which is the same byte as the line above and would be one command or the
    /// other. The third is the one that moved: an arrow carries its modifiers
    /// inside the sequence, so `Ctrl+Alt+Up` does arrive here and the caret rows
    /// are a reading aid rather than the only way in. Each row goes where the
    /// window keeps its neighbours, not into a menu of the terminal's own, so a
    /// reader who knows where Notepad++ keeps the peeker looks in the same place.
    fn add_rows_for_the_chords_a_terminal_cannot_send(&mut self) {
        self.add_row("Window", None, Action::DocumentList, Action::DocumentPeeker);
        self.add_row(
            "Edit",
            Some("Line Operations"),
            Action::DuplicateLine,
            Action::SelectLine,
        );
        self.add_row(
            "Edit",
            None,
            Action::MultiSelectSkip,
            Action::AddCaretAbove,
        );
        self.add_row(
            "Edit",
            None,
            Action::AddCaretAbove,
            Action::AddCaretBelow,
        );
        // The pair that takes a caret back. Both halves are bound now -- an
        // arrow carries its modifiers inside the sequence -- so these two are
        // for a reader who does not know the chords, which is what a menu is
        // for, and they sit where the window's right-click menu keeps its two.
        self.add_row(
            "Edit",
            None,
            Action::AddCaretBelow,
            Action::RemoveCaretAbove,
        );
        self.add_row(
            "Edit",
            None,
            Action::RemoveCaretAbove,
            Action::RemoveCaretBelow,
        );
    }

    /// One row, after `neighbour`, in `menu`'s dropdown or in the submenu of it
    /// called `under`.
    ///
    /// `after` is an action rather than an index because the rows of these menus
    /// are the shared tree's and their positions are not this file's to count.
    fn add_row(&mut self, menu: &str, under: Option<&str>, after: Action, row: Action) {
        let Some(dropdown) = self
            .menus
            .iter_mut()
            .find(|dropdown| dropdown.english == menu)
        else {
            return;
        };
        let items = match under {
            Some(name) => match dropdown
                .items
                .iter_mut()
                .find(|item| item.english == name && !item.children.is_empty())
            {
                Some(parent) => &mut parent.children,
                None => return,
            },
            None => &mut dropdown.items,
        };
        let at = items
            .iter()
            .position(|item| item.action == after)
            .map_or(items.len(), |index| index + 1);
        items.insert(at, Item::new(row.label(), row));
    }

    fn add_split_rows(&mut self) {
        let Some(view) = self
            .menus
            .iter_mut()
            .find(|menu| menu.english == "View")
        else {
            return;
        };
        let after = view
            .items
            .iter()
            .position(|item| item.action == Action::FocusOtherView)
            .map_or(view.items.len(), |index| index + 1);
        let rows = [
            ("Split Vertically", Action::SplitVertical),
            ("Split Horizontally", Action::SplitHorizontal),
            ("Single View", Action::Unsplit),
            ("Rotate Split", Action::RotateSplit),
        ];
        for (offset, (label, action)) in rows.into_iter().enumerate() {
            view.items.insert(after + offset, Item::new(label, action));
        }
    }

    /// Fills the Plugins menu from what is installed.
    ///
    /// The shared tree leaves this menu empty on purpose: its rows are composed
    /// from a plugin host's inventory, and the tree is the one place that cannot
    /// know whether there is a host at all. This fills it the way the window's
    /// bar does -- the same management rows, one submenu per plugin, the plugin's
    /// own words for its own commands, and a row saying the folder is empty when
    /// it is -- so a user who has read one Plugins menu has read both.
    ///
    /// The rows carry the pair the inventory gave them, and the shell rebuilds
    /// this menu whenever the inventory moves, so an index is never one reload
    /// out of date.
    pub fn set_plugins(&mut self, plugins: &[Inventory]) {
        let Some(menu) = self.menus.iter_mut().find(|menu| menu.english == "Plugins") else {
            return;
        };
        let mut items = vec![
            Item::new("Manage Plugins...", Action::ManagePlugins),
            Item::new("Open Plugins Folder...", Action::OpenPluginsFolder),
            Item::new("Reload Plugins", Action::ReloadPlugins),
        ];
        if plugins.is_empty() {
            items.push(Item::separator());
            items.push(Item::new("No Plugins Installed", Action::NoOp));
        } else {
            for (index, plugin) in plugins.iter().enumerate() {
                // A plugin's name and its command names are the plugin's own
                // text: a catalogue that happened to hold `Cancel` would
                // otherwise rename a row into a command the plugin has not got.
                let children = plugin
                    .commands
                    .iter()
                    .enumerate()
                    .map(|(command, label)| {
                        // A row the plugin has ticked wears the tick, in the
                        // window's own glyph: `check` is how a plugin's command
                        // says it is a setting that is on.
                        let ticked = nn_shared::menu::ticked(
                            label,
                            plugin.checked.get(command).copied().unwrap_or(false),
                        );
                        Item::literal(ticked, Action::Plugin(index, command))
                    })
                    .collect();
                items.push(Item::literal_submenu(plugin.name.clone(), children));
            }
        }
        menu.items = items;
        // The rows were just built, so their chord column is empty: a plugin row
        // that has a chord prints it, which is the same rule the shared tree's
        // rows follow.
        self.plugins = plugins
            .iter()
            .map(|plugin| nn_shared::menu::PluginMenu {
                name: plugin.name.clone(),
                enabled: plugin.enabled,
                commands: plugin.commands.clone(),
                checked: plugin.checked.clone(),
            })
            .collect();
        let keymap = self.keymap.clone();
        let plugins = self.plugins.clone();
        for menu in &mut self.menus {
            fill_shortcuts(&keymap, &plugins, &mut menu.items, crate::keys::Erase::CtrlH);
        }
    }

    /// Swaps in a catalogue, or clears it back to English with `None`.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
    }

    /// The translation of `english`, or `english` itself.
    fn tr<'a>(&'a self, english: &'a str) -> &'a str {
        match &self.catalog {
            Some(catalog) => catalog.tr(english),
            None => english,
        }
    }

    /// Whether a dropdown is open, and therefore whether keys belong to the menu
    /// rather than to the document.
    pub fn is_open(&self) -> bool {
        !self.open.is_empty()
    }

    /// Whether the bar is drawn with no menu open.
    pub fn bar_is_permanent(&self) -> bool {
        self.permanent
    }

    /// Says whether the bar is furniture rather than something `F9` brings up.
    ///
    /// A bar that is already on screen gives its first press to the dropdown
    /// instead of revealing itself, so a menu opened this way arrives where the
    /// second press used to put it.
    pub fn set_permanent(&mut self, permanent: bool) {
        self.permanent = permanent;
    }

    /// Opens the bar with the first title highlighted, or closes everything if
    /// it is already up. `F9` and `F10` both land here.
    ///
    /// When the bar is already on screen the press opens the first title's
    /// dropdown as well, because there is nothing for it to reveal: one press
    /// then reaches the rows, which is where two presses used to get to.
    pub fn toggle(&mut self) {
        if self.open.is_empty() {
            self.open.push(Open::at(0));
            self.bar = true;
            if self.permanent {
                self.open_rows();
            }
        } else {
            self.close();
        }
    }

    /// Closes every level.
    pub fn close(&mut self) {
        self.open.clear();
        self.bar = true;
    }

    /// The titles, left to right, with two spaces between them.
    ///
    /// Read by the drawing code and by the tests, which is why it is a slice of
    /// the tree rather than a string: a caller that wants the bar as text joins
    /// it, and a caller that wants to know how wide a title is asks the tree.
    /// The dropdowns, for the audit that reads the shortcut column.
    #[cfg(test)]
    pub fn tree(&self) -> &[nn_shared::menu::Menu] {
        &self.menus
    }

    pub fn titles(&self) -> Vec<&str> {
        self.menus
            .iter()
            .map(|menu| self.tr(menu.title.as_str()))
            .collect()
    }

    /// Handles a key while the menus are open, answering the command to run if
    /// one was chosen.
    pub fn handle(&mut self, key: Key) -> Option<Action> {
        match key {
            Key::Escape => {
                if self.open.len() > 1 {
                    self.open.pop();
                } else {
                    self.close();
                }
                None
            }
            Key::Left => {
                self.step_title(-1);
                None
            }
            Key::Right => {
                self.step_title(1);
                None
            }
            Key::Up => {
                self.step_row(-1);
                None
            }
            Key::Down => {
                if self.bar {
                    self.open_rows();
                } else {
                    self.step_row(1);
                }
                None
            }
            Key::Enter => self.choose(),
            // A letter is a menu's own shortcut: `Alt` plus the letter drawn on
            // a title opens that menu, and `Alt` plus the letter drawn on a row
            // runs the row. Neither is a chord, so neither is in the keymap.
            Key::Alt(letter) => self.press(letter),
            _ => None,
        }
    }

    /// The title whose letter is `key`, if one is.
    fn title_for(&self, key: char) -> Option<usize> {
        let titles = self.titles();
        mnemonics(&titles)
            .iter()
            .position(|letter| letter.is_some_and(|letter| letter.answers(key)))
    }

    /// The row of the innermost open level whose letter is `key`, if one is.
    ///
    /// Only the level the cursor can walk: a letter reaches what is drawn in the
    /// open dropdown, not every row of every menu.
    fn row_for(&self, key: char) -> Option<usize> {
        let depth = self.open.len().checked_sub(1)?;
        let labels = self.items_at(depth).iter().map(|item| self.tr(&item.label));
        mnemonics(labels)
            .iter()
            .position(|letter| letter.is_some_and(|letter| letter.answers(key)))
    }

    /// Whether `Alt` plus `key` would press something, which is what decides
    /// between opening a menu and the two keys a terminal could not tell apart.
    pub fn claims(&self, key: char) -> bool {
        self.title_for(key).is_some() || self.row_for(key).is_some()
    }

    /// Answers `Alt` plus `key`: runs the command a row's letter names, opens the
    /// menu a title's letter names, or answers nothing when neither does.
    ///
    /// A row of the open level comes before a title, because both letters are on
    /// screen and the cursor is standing in one of them: `New` keeps its `n`
    /// while the File dropdown is open, even though `Encoding` also answers to
    /// `n`. The titles are still there -- Right walks them, and `Escape` puts the
    /// bar back in reach.
    pub fn press(&mut self, key: char) -> Option<Action> {
        if let Some(depth) = self.open.len().checked_sub(1) {
            if let Some(row) = self.row_for(key) {
                self.open[depth].row = Some(row);
                self.reveal(depth);
                return self.choose();
            }
        }
        self.open_menu(self.title_for(key)?);
        None
    }

    /// Opens `menu` with its dropdown on the first row.
    ///
    /// What a press on a title does, and what `F9` then Down does: the letter is
    /// one press, so it arrives where the two would have got to.
    fn open_menu(&mut self, menu: usize) {
        self.open.clear();
        self.open.push(Open::at(menu));
        self.bar = true;
        self.open_rows();
    }

    /// Moves the highlight along the titles, wrapping at both ends.
    ///
    /// Left and Right walk the titles from wherever the cursor is: with only the
    /// bar up they move the highlight, and with a dropdown up they move to that
    /// title and open its rows, which is what a window's menu bar does and what
    /// makes File to Edit one press. The bar is the only thing the arrows move
    /// along, so Right never dives into a submenu -- Enter does that -- and a
    /// submenu the cursor came from closes on the way. Left is one step back: out
    /// of a submenu first, and a menu back only when none is open.
    fn step_title(&mut self, delta: isize) {
        if !self.bar && delta < 0 && self.open.len() > 1 {
            self.open.pop();
            return;
        }
        // The title moves, so every level under it belongs to a menu the reader
        // has left; leaving one open would draw it over the next menu's rows.
        self.open.truncate(1);
        self.walk_title(delta);
        if self.bar {
            return;
        }
        self.open_rows();
    }

    /// Moves the highlight along the titles by `delta`, wrapping at the ends.
    fn walk_title(&mut self, delta: isize) {
        let Some(&Open { at, .. }) = self.open.first() else {
            return;
        };
        let count = self.menus.len();
        if count == 0 {
            return;
        }
        let next = (at as isize + delta).rem_euclid(count as isize) as usize;
        self.open[0] = Open::at(next);
    }

    /// Opens the highlighted title's dropdown.
    fn open_rows(&mut self) {
        if self.open.is_empty() {
            return;
        }
        self.bar = false;
        let items = &self.menus[self.open[0].at].items;
        let first = items.iter().position(|item| !item.separator);
        self.open[0].row = first;
        self.reveal(0);
    }

    /// Moves the highlight through the rows of the innermost open level, skipping
    /// separators, which are not rows a cursor can stand on.
    fn step_row(&mut self, delta: isize) {
        let Some(depth) = self.open.len().checked_sub(1) else {
            return;
        };
        let Some(index) = self.open[depth].row else {
            return;
        };
        let count = self.items_at(depth).len();
        if count == 0 {
            return;
        }
        let mut at = index as isize;
        let mut next = None;
        for _ in 0..count {
            at = (at + delta).rem_euclid(count as isize);
            let item = &self.items_at(depth)[at as usize];
            if !item.separator && item.enabled {
                next = Some(at as usize);
                break;
            }
        }
        if let Some(next) = next {
            self.open[depth].row = Some(next);
            self.reveal(depth);
        }
    }

    /// Keeps the highlighted row inside the box, scrolling it the least it can,
    /// and clamping at both ends.
    ///
    /// `step_row` walks with `rem_euclid`, so a move can leave the last row for
    /// the first: the shift is worked out from where the cursor landed rather
    /// than from the step that carried it there.
    ///
    /// Nothing happens before the first frame, because a level that has not been
    /// drawn has no rows to be inside of, and `visible` is what says so.
    fn reveal(&mut self, depth: usize) {
        let Some(&Open { row: Some(row), .. }) = self.open.get(depth) else {
            return;
        };
        let visible = self.open[depth].visible;
        if visible == 0 {
            return;
        }
        let mut scroll = self.open[depth].scroll;
        if row < scroll {
            scroll = row;
        }
        if row >= scroll + visible {
            scroll = row + 1 - visible;
        }
        // The box stops where the menu stops, even when that leaves the cursor
        // above its bottom edge: scrolling past the last row would draw blank
        // lines under the menu.
        let count = self.items_at(depth).len();
        self.open[depth].scroll = scroll.min(count.saturating_sub(visible));
    }

    /// Opens the submenu on the highlighted row, if it has one.
    fn open_children(&mut self) {
        let Some(&Open { row: Some(row), .. }) = self.open.last() else {
            return;
        };
        let depth = self.open.len() - 1;
        let items = self.items_at(depth);
        let Some(item) = items.get(row) else {
            return;
        };
        if item.children.is_empty() {
            return;
        }
        let first = item.children.iter().position(|child| !child.separator);
        // The parent keeps its highlight but stops being the innermost level, so
        // Enter on it opens rather than runs.
        let mut level = Open::at(row);
        level.row = first;
        self.open.push(level);
        self.bar = false;
    }

    /// Runs the highlighted row: a command answer, a submenu, or nothing when the
    /// row is a separator or a heading.
    fn choose(&mut self) -> Option<Action> {
        if self.bar {
            self.open_rows();
            return None;
        }
        let Some(&Open { row: Some(row), .. }) = self.open.last() else {
            return None;
        };
        let depth = self.open.len() - 1;
        let items = self.items_at(depth);
        let item = items.get(row)?;
        if item.separator {
            return None;
        }
        // A greyed row is a sentence rather than a command: pressing it does
        // nothing and the dropdown stays up, so the reader can move on. The
        // sentence is the row's own label, which is why it is drawn there.
        if !item.enabled {
            return None;
        }
        if !item.children.is_empty() {
            self.open_children();
            return None;
        }
        let action = item.action;
        self.close();
        Some(action)
    }

    /// The rows at `depth`, where depth 0 is the dropdown under the bar.
    fn items_at(&self, depth: usize) -> &[Item] {
        let Some(&Open { at, .. }) = self.open.first() else {
            return &[];
        };
        let mut items: &[Item] = match self.menus.get(at) {
            Some(menu) => &menu.items,
            None => return &[],
        };
        // Each level names a row in the level above it, not a menu in the bar:
        // depth one is a row of the open dropdown, depth two a row of the
        // submenu that row opened, and so on.
        for level in 1..=depth {
            let Some(&Open { at, .. }) = self.open.get(level) else {
                return &[];
            };
            let Some(item) = items.get(at) else {
                return &[];
            };
            items = &item.children;
        }
        items
    }

    /// Draws the bar on row 0 and every open dropdown below it.
    ///
    /// Takes the menus mutably because the frame is the only thing that knows
    /// what the screen had room for, and a dropdown scrolled to its cursor
    /// cannot be drawn by a reader that does not know how many rows fit.
    pub fn draw(&mut self, grid: &mut Grid) {
        if grid.width() == 0 {
            return;
        }
        self.draw_bar(grid);
        for depth in 0..self.open.len() {
            self.draw_level(grid, depth);
        }
    }

    /// Fills row 0 with the titles, the open one lit.
    fn draw_bar(&self, grid: &mut Grid) {
        let width = grid.width();
        for column in 0..width {
            grid.put(0, column, ' ', Tone::Menu);
        }
        let titles = self.titles();
        let letters = mnemonics(&titles);
        let mut column = 1usize;
        for (index, title) in titles.iter().enumerate() {
            let open = !self.open.is_empty() && self.open[0].at == index;
            let tone = if open { Tone::MenuHover } else { Tone::Menu };
            // One space of padding on each side, which is what makes the
            // highlighted title read as a button rather than as a word.
            grid.put(0, column, ' ', tone);
            column += 1;
            let start = column;
            let end = grid.text(0, start, title, tone);
            column = end + 1;
            if column < width {
                grid.put(0, column - 1, ' ', tone);
            }
            if let Some(letter) = letters.get(index).copied().flatten() {
                hot(grid, 0, start, title, letter, open);
            }
            column += 1;
            if column >= width {
                break;
            }
        }
    }

    /// Draws the dropdown at `depth`: a box, its rows, and the shortcut column.
    fn draw_level(&mut self, grid: &mut Grid, depth: usize) {
        let Some(&Open { row, .. }) = self.open.get(depth) else {
            return;
        };
        let Some(box_shape) = self.box_of(depth, grid) else {
            return;
        };
        let (left, top, box_width, box_height, label_width) = box_shape;
        // The frame is the one thing that knows how many rows fit, so it is the
        // one that tells the state -- and it then puts the cursor back in them,
        // which is how the first frame of a menu taller than the screen arrives
        // already scrolled to the row it opens on.
        self.open[depth].visible = box_height - 2;
        self.reveal(depth);
        let scroll = self.open[depth].scroll;

        // The border, as one rectangle.
        crate::screen::draw_frame(grid, left, top, box_width, box_height);

        let items = self.items_at(depth);
        let letters = mnemonics(items.iter().map(|item| self.tr(&item.label)));
        let last = (scroll + box_height - 2).min(items.len());
        for (at_index, index) in (scroll..last).enumerate() {
            let at = top + 1 + at_index;
            let Some(item) = items.get(index) else {
                break;
            };
            let lit = row == Some(index);
            if item.separator {
                for column in left + 1..left + box_width - 1 {
                    grid.put(at, column, '─', Tone::MenuBorder);
                }
                continue;
            }
            // A row this front-end can never run is drawn dim, so a reader sees
            // before pressing that it is not for a terminal -- and a lit row is
            // drawn as a lit row, which is the strip's own rule: the highlight
            // says where the cursor is, and the sentence that comes back on Enter
            // is where the reason is. Everything a refusal does not name is a
            // conversion still to come and keeps the ordinary ink, so the two
            // kinds are told apart without pressing anything.
            let refused = crate::refusal::why(item.action).is_some();
            let tone = if lit {
                Tone::MenuHover
            } else if !item.enabled || refused {
                Tone::MenuDim
            } else {
                Tone::Menu
            };
            let background = if lit { Tone::MenuHover } else { Tone::Menu };
            for column in left + 1..left + box_width - 1 {
                grid.put(at, column, ' ', background);
            }
            let label = self.tr(&item.label);
            grid.text(at, left + 2, label, tone);
            if let Some(letter) = letters.get(index).copied().flatten() {
                hot(grid, at, left + 2, label, letter, lit);
            }
            if !item.children.is_empty() {
                grid.put(at, left + 2 + label_width + 1, ARROW, tone);
            }
            if !item.shortcut.is_empty() {
                let at_column = left + box_width - 2 - item.shortcut.chars().count();
                grid.text(at, at_column, &item.shortcut, tone);
            }
        }

        // A row the box could not show is a mark on the edge above or below it,
        // so the cut reads as "there is more" rather than as the end of the
        // menu.
        if scroll > 0 {
            grid.put(top, left + box_width - 2, '▲', Tone::MenuBorder);
        }
        if last < items.len() {
            let bottom = top + box_height - 1;
            grid.put(bottom, left + box_width - 2, '▼', Tone::MenuBorder);
        }
    }

    /// The box a level is drawn in: where its corners go, how wide it is, and
    /// how many rows of it the screen has room for.
    ///
    /// `None` when there is nothing to draw -- no rows, or no screen left under
    /// the bar for a box with a border and one row in it.
    fn box_of(&self, depth: usize, grid: &Grid) -> Option<(usize, usize, usize, usize, usize)> {
        let items = self.items_at(depth);
        if items.is_empty() {
            return None;
        }
        let width = grid.width();
        let height = grid.height();
        let label_width = items
            .iter()
            .map(|item| {
                self.tr(&item.label).chars().count() + usize::from(!item.children.is_empty()) * 2
            })
            .max()
            .unwrap_or(0);
        let shortcut_width = items
            .iter()
            .map(|item| item.shortcut.chars().count())
            .max()
            .unwrap_or(0);
        // Two columns of padding inside the box, one of border on each side, and
        // a gap between the labels and the chords.
        let inner = label_width + if shortcut_width > 0 { shortcut_width + 3 } else { 0 };
        let box_width = (inner + 4).min(width);
        let left = self.left_of(depth).min(width.saturating_sub(box_width));
        let top = match depth {
            // The first dropdown hangs off the bar; every one after it hangs off
            // the row that opened it.
            0 => 1,
            _ => self.top_of(depth),
        };
        let rows = items.len() + 2;
        let box_height = rows.min(height.saturating_sub(top));
        if box_height < 3 {
            return None;
        }
        Some((left, top, box_width, box_height, label_width))
    }

    /// The column the box at `depth` starts at: under its title for the first
    /// level, and to the right of the row that opened it for the others.
    fn left_of(&self, depth: usize) -> usize {
        if depth == 0 {
            // Under the title, which is one space of padding plus every title
            // before it and its padding.
            let mut column = 1usize;
            for menu in self.menus.iter().take(self.open[0].at) {
                column += self.tr(&menu.title).chars().count() + 3;
            }
            return column;
        }
        let parent = self.left_of(depth - 1);
        let items = self.items_at(depth - 1);
        let width = items
            .iter()
            .map(|item| self.tr(&item.label).chars().count() + usize::from(!item.children.is_empty()) * 2)
            .max()
            .unwrap_or(0);
        let shortcuts = items
            .iter()
            .map(|item| item.shortcut.chars().count())
            .max()
            .unwrap_or(0);
        // The parent's box width, less one column so the child overlaps the
        // border rather than standing a gap away from it.
        parent + width + if shortcuts > 0 { shortcuts + 3 } else { 0 } + 3
    }

    /// The row the box at `depth` starts at, which is the row that opened it.
    fn top_of(&self, depth: usize) -> usize {
        let mut top = 1usize;
        for level in 0..depth {
            let Some(&Open {
                row: Some(row),
                scroll,
                ..
            }) = self.open.get(level)
            else {
                return top;
            };
            // One for the top border, and one for each row above it -- counted
            // from the first row the box is showing, not from the menu's.
            top += 1 + row.saturating_sub(scroll);
        }
        top
    }
}

/// Writes the letter that presses `label`, in the ink a menu letter takes.
///
/// `start` is the column the label was drawn at. The offset is counted in
/// terminal cells rather than in characters, because a translated title can hold
/// a character two cells wide and the letter has to land on a cell of its own.
fn hot(grid: &mut Grid, row: usize, start: usize, label: &str, letter: Mnemonic, lit: bool) {
    let column = start + label.chars().take(letter.at).map(cells_of).sum::<usize>();
    let tone = if lit { Tone::MenuHotHover } else { Tone::MenuHot };
    grid.put(row, column, letter.letter, tone);
}

/// The cells `ch` takes on a terminal, one for anything it cannot measure.
fn cells_of(ch: char) -> usize {
    ch.width().unwrap_or(1)
}

/// Writes each row's chord from the keymap, at every depth.
///
/// A submenu row has no chord of its own: the arrow stands where the shortcut
/// column would be, and a chord beside it would read as the chord for opening
/// the submenu -- the windowed front-end draws it the same way, from the same
/// table.
///
/// A row whose chord this front-end cannot be sent leaves the column empty, for
/// the reason the split rows do: a chord no terminal can send is a promise it
/// cannot keep. `Ctrl+Shift+S` is the clearest of them -- a terminal puts the
/// same byte on the wire for it as for `Ctrl+S`, so printing it beside Save As
/// would promise a user that the press saves a copy when it saves.
fn fill_shortcuts(
    keymap: &Keymap,
    plugins: &[nn_shared::menu::PluginMenu],
    items: &mut [Item],
    erase: Erase,
) {
    for item in items {
        if item.separator || !item.children.is_empty() {
            item.shortcut.clear();
        } else if let Action::Plugin(module, command) = item.action {
            // A plugin's chord is keyed by the plugin's name and the command's,
            // so the row is resolved against the inventory before the keymap is
            // asked -- the one row whose `Action` carries no name of its own.
            item.shortcut = plugins
                .get(module)
                .and_then(|plugin| plugin.commands.get(command).map(|row| (plugin, row)))
                .and_then(|(plugin, row)| keymap.plugin_chord(&plugin.name, row))
                .filter(|chord| deliverable(chord, erase))
                .map(|chord| chord.render())
                .unwrap_or_default();
        } else {
            item.shortcut = match chord_for(keymap, item.action) {
                Some(chord) if deliverable(&chord, erase) => keymap.display(item.action),
                _ => String::new(),
            };
        }
        fill_shortcuts(keymap, plugins, &mut item.children, erase);
    }
}

/// The chord `action` holds, which is the one its row would print.
fn chord_for(keymap: &Keymap, action: Action) -> Option<Chord> {
    keymap
        .bindings()
        .iter()
        .find(|(_, bound)| *bound == action)
        .map(|(chord, _)| *chord)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::Grid;
    use nn_shared::theme::ThemeChoice;

    fn bar() -> Menus {
        Menus::new(&Keymap::default(), &[], false, &[], &[], &[], &[], &[], Erase::CtrlH)
    }

    /// A catalogue written in this editor's own schema: one file, no ids.
    fn french() -> Catalog {
        let xml = concat!(
            "<NotepadPlus><Native-Langue name=\"Francais\" english=\"French\" ",
            "filename=\"french.xml\"><Menu><Main>",
            "<Item id=\"File\" name=\"Fichier\"/>",
            "<Item id=\"New\" name=\"Nouveau\"/>",
            "</Main></Menu></Native-Langue></NotepadPlus>",
        );
        Catalog::parse(None, xml).expect("a catalog")
    }

    #[test]
    fn the_bar_holds_the_thirteen_titles_in_order() {
        let menus = bar();
        assert_eq!(
            menus.titles(),
            [
                "File", "Edit", "Search", "View", "Encoding", "Language", "Settings", "Tools",
                "Macro", "Run", "Plugins", "Window", "Help",
            ]
        );
    }

    #[test]
    fn the_recent_files_stand_in_a_submenu_when_the_row_says_so() {
        let names = ["one.txt".to_string(), "two.txt".to_string()];
        // Inline by default: the rows are the File menu's own, between Open and
        // the next separator.
        let inline = Menus::new(&Keymap::default(), &names, false, &[], &[], &[], &[], &[], Erase::CtrlH);
        let file = &inline.tree()[0].items;
        assert!(file.iter().any(|i| i.action == Action::OpenRecent(0)));
        assert!(file.iter().any(|i| i.action == Action::ClearRecent));
        assert!(!file.iter().any(|i| i.english == "Recent Files"));
        // One level down when it is on: nothing of the list is left at the top,
        // and the submenu holds the entries and the three rows about them.
        let nested = Menus::new(&Keymap::default(), &names, true, &[], &[], &[], &[], &[], Erase::CtrlH);
        let file = &nested.tree()[0].items;
        assert!(!file.iter().any(|i| i.action == Action::OpenRecent(0)));
        let submenu = file
            .iter()
            .find(|i| i.english == "Recent Files")
            .expect("the submenu");
        assert_eq!(submenu.children.len(), 5);
        assert_eq!(submenu.children[0].english, "one.txt");
        assert_eq!(submenu.children[2].action, Action::RestoreRecent);
        assert_eq!(submenu.children[4].action, Action::ClearRecent);
    }

    #[test]
    fn a_language_that_could_not_be_read_is_greyed_and_runs_nothing() {
        let names = ["Logfile".to_string()];
        let problems = ["`<UserLang>` number 2 has no name".to_string()];
        let mut menus = Menus::new(
            &Keymap::default(),
            &[],
            false,
            &[],
            &[],
            &names,
            &problems,
            &[],
            Erase::CtrlH,
        );
        menus.open_menu(nn_shared::menu::LANGUAGE_MENU);
        // Walk into `User-Defined`, which holds the language and then the
        // sentence about the entry that was refused.
        let at = menus.tree()[nn_shared::menu::LANGUAGE_MENU]
            .items
            .iter()
            .position(|item| item.english == "User-Defined")
            .expect("the submenu is always there");
        menus.open.last_mut().unwrap().row = Some(at);
        assert_eq!(menus.handle(Key::Enter), None);
        assert_eq!(menus.open.len(), 2);
        let rows = menus.items_at(1);
        assert_eq!(rows.len(), 2, "the language and the line about the other");
        assert!(rows[0].enabled);
        assert!(!rows[1].enabled);
        // Enter on the sentence does nothing and leaves the dropdown up.
        menus.open.last_mut().unwrap().row = Some(1);
        assert_eq!(menus.handle(Key::Enter), None);
        assert!(menus.is_open());
        // Down from the sentence comes back to the language, so Enter picks it.
        menus.handle(Key::Down);
        assert_eq!(menus.handle(Key::Enter), Some(Action::Language(0)));
    }

    #[test]
    fn a_greyed_row_is_drawn_in_the_dim_ink() {
        let names = ["Logfile".to_string()];
        let problems = ["`<UserLang>` number 2 has no name".to_string()];
        let mut menus = Menus::new(
            &Keymap::default(),
            &[],
            false,
            &[],
            &[],
            &names,
            &problems,
            &[],
            Erase::CtrlH,
        );
        menus.open_menu(nn_shared::menu::LANGUAGE_MENU);
        let at = menus.tree()[nn_shared::menu::LANGUAGE_MENU]
            .items
            .iter()
            .position(|item| item.english == "User-Defined")
            .unwrap();
        menus.open.last_mut().unwrap().row = Some(at);
        menus.handle(Key::Enter);
        // Nothing lit, so the two inks are the only thing that differs: the
        // highlight would otherwise stand in for the row's own ink.
        menus.open.last_mut().unwrap().row = None;
        // Tall enough for the Language dropdown and its submenu both: the box
        // of groups is longer than a screen, so a short grid would cut the
        // second level off before it was drawn.
        let mut grid = Grid::new(120, 40);
        menus.draw(&mut grid);
        // Every cell of both rows, found by their first letter: the working
        // language keeps the menu's ink, and the sentence is the one dim thing
        // in the box. The row's own label is its sentence, which is the point.
        let ink = |first: char| {
            // From row one: row zero is the bar, where the lit title would be
            // read as a row of the box.
            for row in 1..grid.height() {
                for column in 0..grid.width() {
                    if grid.get(row, column).ch == first {
                        return Some(grid.get(row, column).tone);
                    }
                }
            }
            None
        };
        assert_eq!(ink('`'), Some(Tone::MenuDim));
        // The language beside it is not dim whatever the highlight is doing:
        // the cursor's row is drawn lit, and a row that can be run is never
        // drawn as one that cannot.
        assert_ne!(ink('L'), Some(Tone::MenuDim));
    }

    #[test]
    fn the_chords_come_from_the_shared_keymap() {
        let menus = bar();
        let file = &menus.menus[0].items;
        let save = file
            .iter()
            .find(|item| item.action == Action::Save)
            .expect("File has Save");
        assert_eq!(save.shortcut, "Ctrl+S");
        // A submenu row shows no chord even when its command has one.
        let submenu = file
            .iter()
            .find(|item| !item.children.is_empty())
            .expect("File has a submenu");
        assert_eq!(submenu.shortcut, "");
    }

    #[test]
    fn a_chord_the_terminal_cannot_send_is_not_printed_beside_its_row() {
        let menus = bar();
        let file = &menus.menus[0].items;
        let row = |action: Action| {
            file.iter()
                .find(|item| item.action == action)
                .expect("the row is in the File menu")
        };
        // `Ctrl+Shift+S` reaches a terminal as the byte `Ctrl+S` is, so the row
        // keeps its space empty rather than promising a chord that saves.
        assert_eq!(row(Action::SaveAs).shortcut, "");
        assert_eq!(row(Action::Exit).shortcut, "");
        // The chords a terminal does send are still printed, including the two
        // shapes that arrive behind an escape.
        assert_eq!(row(Action::Save).shortcut, "Ctrl+S");
        assert_eq!(row(Action::Reload).shortcut, "Ctrl+Alt+R");
    }

    /// One row of a plugin folder, as the host would report it.
    fn installed(name: &str, commands: &[&str]) -> Inventory {
        Inventory {
            name: name.to_string(),
            file: format!("{name}.wasm"),
            enabled: false,
            commands: commands.iter().map(|one| one.to_string()).collect(),
            checked: commands.iter().map(|_| false).collect(),
        }
    }

    #[test]
    fn the_plugins_menu_says_when_the_folder_is_empty() {
        let mut menus = bar();
        menus.set_plugins(&[]);
        let items = &menus.menus[10].items;
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Manage Plugins...",
                "Open Plugins Folder...",
                "Reload Plugins",
                "",
                "No Plugins Installed",
            ]
        );
        assert_eq!(items[0].action, Action::ManagePlugins);
        assert_eq!(items[2].action, Action::ReloadPlugins);
        assert!(items[3].separator);
    }

    #[test]
    fn the_plugins_menu_lists_each_plugin_and_its_commands() {
        let mut menus = bar();
        menus.set_plugins(&[
            installed("JSON", &["Minify", "Indent"]),
            installed("XML", &["Pretty Print"]),
        ]);
        let items = &menus.menus[10].items;
        assert_eq!(items.len(), 5, "three management rows and two plugins");
        assert_eq!(items[3].label, "JSON");
        assert!(items[3].literal, "a plugin's name is its own text");
        // The pair a row carries is the one the inventory gave it, so a command
        // reaches the plugin it was read from rather than the one beside it.
        assert_eq!(items[3].children[1].action, Action::Plugin(0, 1));
        assert_eq!(items[4].children[0].action, Action::Plugin(1, 0));
        assert!(items[4].children[0].literal, "and so is a command's");
    }

    #[test]
    fn a_plugin_that_appears_after_a_reload_replaces_the_empty_note() {
        let mut menus = bar();
        menus.set_plugins(&[]);
        assert_eq!(menus.menus[10].items.len(), 5);
        menus.set_plugins(&[installed("XML", &["Pretty Print"])]);
        let items = &menus.menus[10].items;
        assert_eq!(items.len(), 4);
        assert!(items.iter().all(|item| item.label != "No Plugins Installed"));
    }

    #[test]
    fn f9_opens_the_bar_and_escape_closes_it() {
        let mut menus = bar();
        menus.toggle();
        assert!(menus.is_open());
        assert_eq!(menus.handle(Key::Escape), None, "escape runs nothing");
        assert!(!menus.is_open());
    }

    #[test]
    fn the_titles_walk_and_wrap() {
        let mut menus = bar();
        menus.toggle();
        menus.handle(Key::Right);
        assert_eq!(menus.open[0].at, 1);
        menus.handle(Key::Left);
        menus.handle(Key::Left);
        assert_eq!(menus.open[0].at, 12, "Left from File wraps to Help");
    }

    #[test]
    fn right_from_a_dropdown_opens_the_next_menus_rows() {
        let mut menus = bar();
        menus.toggle();
        menus.handle(Key::Down);
        assert_eq!(menus.open[0].at, 0, "File, with its rows open");
        // Right on New, which opens nothing, goes to Edit and shows Edit's rows:
        // one press, where the old rule did nothing at all.
        menus.handle(Key::Right);
        assert_eq!(menus.open[0].at, 1, "Right from File reaches Edit");
        assert_eq!(menus.open.len(), 1);
        assert!(!menus.bar, "the dropdown is still the thing in hand");
        let row = menus.open[0].row.expect("a row");
        assert_eq!(menus.items_at(0)[row].english, "Undo");
    }

    #[test]
    fn left_from_a_dropdown_wraps_to_the_last_menu() {
        let mut menus = bar();
        menus.toggle();
        menus.handle(Key::Down);
        menus.handle(Key::Left);
        assert_eq!(menus.open[0].at, 12, "Left from File wraps to Help");
        assert_eq!(menus.open.len(), 1);
        assert!(!menus.bar, "and Help's rows are open");
        assert!(menus.open[0].row.is_some());
    }

    /// Encoding's dropdown, with the cursor on the first row that opens a
    /// submenu -- Character sets.
    fn encoding() -> Menus {
        let mut menus = bar();
        menus.toggle();
        for _ in 0..4 {
            menus.handle(Key::Right);
        }
        assert_eq!(menus.titles()[menus.open[0].at], "Encoding");
        menus.handle(Key::Down);
        while menus
            .items_at(0)
            .get(menus.open[0].row.expect("a row"))
            .is_some_and(|item| item.children.is_empty())
        {
            menus.handle(Key::Down);
        }
        menus
    }

    #[test]
    fn right_on_a_row_with_a_submenu_walks_to_the_next_menu() {
        // The cursor stands on Character sets, which opens a submenu, and Right
        // goes to the menu after this one: the arrows belong to the bar.
        let mut menus = encoding();
        let at = menus.open[0].at;
        assert_eq!(menus.handle(Key::Right), None, "a title walk runs nothing");
        assert_eq!(menus.open.len(), 1, "no submenu opened");
        assert_eq!(
            menus.open[0].at,
            at + 1,
            "Right from Encoding reaches Language"
        );
        assert!(!menus.bar);
        assert!(menus.open[0].row.is_some(), "and Language's rows are open");
    }

    #[test]
    fn enter_on_a_row_with_a_submenu_opens_it_and_leaves_the_title_alone() {
        let mut menus = encoding();
        let at = menus.open[0].at;
        assert_eq!(menus.handle(Key::Enter), None, "a submenu runs nothing");
        assert_eq!(menus.open[0].at, at, "the title did not move");
        assert_eq!(menus.open.len(), 2, "the submenu opened beside its parent");
    }

    #[test]
    fn right_from_inside_a_submenu_lands_on_the_next_title() {
        let mut menus = encoding();
        menus.handle(Key::Enter);
        assert_eq!(menus.open.len(), 2, "the submenu opened");
        menus.handle(Key::Right);
        assert_eq!(menus.open.len(), 1, "the submenu closed on the way");
        assert_eq!(
            menus.titles()[menus.open[0].at],
            "Language",
            "and the next title is where the cursor is"
        );
    }

    #[test]
    fn left_leaves_a_submenu_before_it_leaves_the_menu() {
        let mut menus = encoding();
        let at = menus.open[0].at;
        menus.handle(Key::Enter);
        assert_eq!(menus.open.len(), 2, "the submenu opened");
        menus.handle(Key::Left);
        assert_eq!(menus.open.len(), 1, "the submenu closed");
        assert_eq!(menus.open[0].at, at, "and the title stayed");
        let row = menus.open[0].row.expect("a row");
        assert!(
            !menus.items_at(0)[row].children.is_empty(),
            "the cursor is back on the row that opened it"
        );
        // The dropdown is still in hand, so the next Left walks the titles
        // instead of closing anything.
        menus.handle(Key::Left);
        assert_eq!(menus.open[0].at, at - 1);
        assert!(!menus.bar);
    }

    #[test]
    fn down_opens_the_dropdown_on_its_first_row() {
        let mut menus = bar();
        menus.toggle();
        menus.handle(Key::Down);
        assert_eq!(menus.open[0].row, Some(0));
        // The first row of File is New, and it is not a separator.
        assert!(!menus.items_at(0)[0].separator);
    }

    #[test]
    fn the_cursor_skips_separators() {
        let mut menus = bar();
        menus.toggle();
        // Walk to the Edit menu, whose second row is a separator after Undo and
        // Redo.
        menus.handle(Key::Right);
        menus.handle(Key::Down);
        let count = menus.items_at(0).len();
        for _ in 0..count {
            menus.handle(Key::Down);
            let row = menus.open[0].row.expect("a row");
            assert!(
                !menus.items_at(0)[row].separator,
                "the cursor stood on a separator"
            );
        }
    }

    #[test]
    fn enter_on_a_command_answers_it_and_closes() {
        let mut menus = bar();
        menus.toggle();
        menus.handle(Key::Down);
        let first = menus.items_at(0)[0].action;
        assert_eq!(menus.handle(Key::Enter), Some(first));
        assert!(!menus.is_open());
    }

    #[test]
    fn enter_on_a_submenu_opens_it_instead_of_running_anything() {
        let mut menus = bar();
        menus.toggle();
        // The Encoding menu's Character sets row opens a submenu.
        for _ in 0..4 {
            menus.handle(Key::Right);
        }
        assert_eq!(menus.titles()[menus.open[0].at], "Encoding");
        menus.handle(Key::Down);
        // Walk to the submenu row.
        loop {
            let row = menus.open[0].row.expect("a row");
            if !menus.items_at(0)[row].children.is_empty() {
                break;
            }
            menus.handle(Key::Down);
        }
        assert_eq!(menus.handle(Key::Enter), None);
        assert_eq!(menus.open.len(), 2, "the submenu is open beside its parent");
        // Escape backs out one level rather than closing everything.
        menus.handle(Key::Escape);
        assert_eq!(menus.open.len(), 1);
        assert!(menus.is_open());
    }

    #[test]
    fn a_command_three_levels_down_is_reachable() {
        // Encoding, Character sets, a script, and then a code page: the deepest
        // chain the menus have, and the one that shows a level names a row of the
        // level above rather than a menu of the bar.
        let mut menus = bar();
        menus.toggle();
        let at = menus
            .menus
            .iter()
            .position(|menu| menu.title == "Encoding")
            .expect("Encoding");
        menus.open[0] = Open::at(at);
        menus.handle(Key::Down);
        // The Character sets row is the dropdown's first submenu.
        let sets = (0..menus.items_at(0).len())
            .find(|&index| !menus.items_at(0)[index].children.is_empty())
            .expect("Character sets");
        assert_eq!(menus.items_at(0)[sets].label, "Character sets");
        menus.open[0].row = Some(sets);
        menus.handle(Key::Enter);
        assert_eq!(menus.open.len(), 2);
        // The scripts are the submenus inside Character sets.
        let script = (0..menus.items_at(1).len())
            .find(|&index| !menus.items_at(1)[index].children.is_empty())
            .expect("a script");
        let name = menus.items_at(1)[script].label.clone();
        menus.open[1].row = Some(script);
        menus.handle(Key::Enter);
        assert_eq!(menus.open.len(), 3, "{name} did not open");
        // Every row of a script is a code page, and picking one answers it.
        let first = menus.items_at(2)[0].label.clone();
        let action = menus.handle(Key::Enter).expect("a command");
        assert!(
            matches!(action, Action::EncodingSet(nn_core::Encoding::CodePage(_))),
            "{first} gave {action:?}"
        );
        assert!(!menus.is_open(), "choosing closes the whole chain");
    }

    #[test]
    fn the_dropdown_is_drawn_as_a_box_round_its_rows() {
        let mut menus = bar();
        let mut grid = Grid::new(60, 12);
        menus.toggle();
        menus.handle(Key::Down);
        menus.draw(&mut grid);
        // The bar is row 0 and holds the titles.
        assert_eq!(grid.get(0, 1).ch, ' ');
        assert_eq!(grid.get(0, 2).ch, 'F', "the File title starts at column 2");
        // The box starts on the next row, one column in from the left.
        assert_eq!(grid.get(1, 1).ch, '┌');
        assert_eq!(grid.get(1, 2).ch, '─');
        // The first row inside it is New, with its chord on the right.
        let text = grid_row(&grid, 2);
        assert!(text.starts_with(" │ New"), "{text}");
        assert!(text.contains("Ctrl+N"), "{text}");
    }

    #[test]
    fn a_box_wider_than_the_screen_is_cut_rather_than_wrapped() {
        let mut menus = bar();
        let mut grid = Grid::new(20, 12);
        menus.toggle();
        menus.handle(Key::Down);
        menus.draw(&mut grid);
        // Nothing is written past the last column: a box that wrapped would
        // scroll the whole screen on a real terminal.
        for row in 0..12 {
            for column in 0..20 {
                assert!(grid.get(row, column).ch != '\0');
            }
        }
    }

    fn grid_row(grid: &Grid, row: usize) -> String {
        let mut out = String::new();
        for column in 0..grid.width() {
            out.push(grid.get(row, column).ch);
        }
        out
    }

    #[test]
    fn a_catalogue_translates_the_titles_and_the_rows() {
        let mut menus = bar();
        menus.set_catalog(Some(french()));
        assert_eq!(menus.titles()[0], "Fichier");
        // A title the catalogue does not cover stays English.
        assert_eq!(menus.titles()[1], "Edit");
        menus.toggle();
        menus.handle(Key::Down);
        let mut grid = Grid::new(80, 24);
        menus.draw(&mut grid);
        let drawn: String = (0..24)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(drawn.contains("Fichier"), "{drawn}");
        assert!(drawn.contains("Nouveau"), "{drawn}");
    }

    /// Whether a cell is drawn in one of the inks a menu letter takes.
    fn is_hot(cell: crate::screen::Cell) -> bool {
        matches!(cell.tone, Tone::MenuHot | Tone::MenuHotHover)
    }

    /// The screen row a dropdown draws its cursor on, below the bar.
    fn lit_row(grid: &Grid) -> Option<usize> {
        (1..grid.height()).find(|&row| {
            (0..grid.width()).any(|column| grid.get(row, column).tone == Tone::MenuHover)
        })
    }

    /// The screen row a mark on a box's edge was drawn at, if there is one.
    fn edge_mark(grid: &Grid, mark: char) -> Option<usize> {
        (0..grid.height())
            .find(|&row| (0..grid.width()).any(|column| grid.get(row, column).ch == mark))
    }

    #[test]
    fn the_bar_marks_one_letter_of_every_title() {
        let mut menus = bar();
        // Wide enough for all thirteen titles: an 80-column bar already cuts
        // the last three off, which is not what this test is about.
        let mut grid = Grid::new(200, 12);
        menus.draw(&mut grid);
        let row = grid_row(&grid, 0);
        for title in menus.titles() {
            let start = row.find(title).unwrap_or_else(|| panic!("{title}"));
            let hot: Vec<char> = (0..title.chars().count())
                .map(|offset| grid.get(0, start + offset))
                .filter(|cell| is_hot(*cell))
                .map(|cell| cell.ch)
                .collect();
            assert_eq!(hot.len(), 1, "{title} is marked {hot:?}");
        }
        // `Search` has `S`, so `Settings` is pressed by the `t` of its own name,
        // and the letters around it keep the bar's ink.
        let start = row.find("Settings").expect("Settings");
        let marked = (0.."Settings".len())
            .find(|offset| is_hot(grid.get(0, start + offset)))
            .expect("a letter on Settings");
        assert_eq!(grid.get(0, start + marked).ch, 't', "the `t` of Settings");
        assert_eq!(grid.get(0, start).tone, Tone::Menu);
        // The title of the open menu is lit, and its letter is lit with it.
        menus.toggle();
        let mut grid = Grid::new(200, 12);
        menus.draw(&mut grid);
        assert_eq!(grid.get(0, 2).ch, 'F');
        assert_eq!(grid.get(0, 2).tone, Tone::MenuHotHover);
    }

    #[test]
    fn the_dropdown_marks_the_letter_of_every_row_and_of_no_separator() {
        let mut menus = bar();
        let mut grid = Grid::new(80, 40);
        menus.toggle();
        menus.handle(Key::Down);
        menus.draw(&mut grid);
        // The first row is `New`, lit, so its letter is drawn on the hover paper.
        assert_eq!(grid.get(2, 3).ch, 'N');
        assert_eq!(grid.get(2, 3).tone, Tone::MenuHotHover);
        // The second is `Open...`, unlit, and its letter on the plain paper.
        assert_eq!(grid.get(3, 3).ch, 'O');
        assert_eq!(grid.get(3, 3).tone, Tone::MenuHot);
        // A row carries at most one marked letter, it is one of the row's own
        // characters, and it stands inside the label. A separator carries none:
        // it is drawn as a line across the box and is not a press.
        let mut unmarked = 0usize;
        for (index, item) in menus.items_at(0).iter().enumerate() {
            let label = menus.tr(&item.label).to_string();
            let marked: Vec<char> = (1..79)
                .map(|column| grid.get(2 + index, column))
                .filter(|cell| is_hot(*cell))
                .map(|cell| cell.ch)
                .collect();
            assert!(marked.len() <= 1, "{:?} is marked {marked:?}", item.label);
            if item.separator {
                assert!(marked.is_empty(), "a rule is marked {marked:?}");
                continue;
            }
            match marked.first() {
                Some(letter) => assert!(
                    label.chars().any(|one| one.eq_ignore_ascii_case(letter)),
                    "{:?} is marked {letter:?}, which is not in it",
                    item.label
                ),
                // A row whose every letter is taken is drawn with none, which is
                // the answer `mnemonics` gives rather than a letter it invented.
                None => unmarked += 1,
            }
        }
        assert!(unmarked > 0, "no row of the File menu ran out of letters");
    }

    #[test]
    fn alt_plus_a_title_s_letter_opens_that_menu_on_its_first_row() {
        let mut menus = bar();
        assert!(!menus.is_open());
        assert_eq!(menus.press('f'), None, "opening a menu runs nothing");
        assert!(menus.is_open());
        assert_eq!(menus.titles()[menus.open[0].at], "File");
        assert_eq!(menus.open[0].row, Some(0), "the dropdown is open on New");
        // A capital is the same press, as `Alt` says nothing about case.
        menus.close();
        menus.press('E');
        assert_eq!(menus.titles()[menus.open[0].at], "Edit");
        // A letter no title carries answers nothing and opens nothing.
        menus.close();
        assert_eq!(menus.press('z'), None);
        assert!(!menus.is_open());
    }

    #[test]
    fn alt_plus_a_row_s_letter_runs_it() {
        let mut menus = bar();
        menus.press('f');
        assert_eq!(menus.press('n'), Some(Action::New));
        assert!(!menus.is_open(), "running a row closes the menus");
        // A letter no row of the open level carries leaves it where it was.
        let mut menus = bar();
        menus.press('f');
        assert_eq!(menus.press('z'), None);
        assert!(menus.is_open());
        assert_eq!(menus.open[0].row, Some(0), "the cursor did not move");
    }

    #[test]
    fn a_row_s_letter_wins_over_a_title_s_while_its_menu_is_open() {
        let mut menus = bar();
        assert!(menus.titles().contains(&"Encoding"));
        // `Encoding` and the File menu's `New` both answer to `n`, and the row
        // the cursor is standing in wins.
        menus.press('f');
        assert_eq!(menus.press('n'), Some(Action::New));
        // With the menus shut, the same letter goes to the title again.
        assert_eq!(menus.press('n'), None);
        assert_eq!(menus.titles()[menus.open[0].at], "Encoding");
    }

    #[test]
    fn a_dropdown_taller_than_the_screen_scrolls_to_keep_the_cursor_in_it() {
        // Nine rows fit under the bar, and the File menu is longer than that.
        let mut menus = bar();
        menus.toggle();
        menus.handle(Key::Down);
        assert!(menus.items_at(0).len() > 9, "the File menu grew short");
        for _ in 0..12 {
            menus.handle(Key::Down);
            let mut grid = Grid::new(60, 12);
            menus.draw(&mut grid);
            let row = lit_row(&grid).expect("a lit row");
            assert!((2..=10).contains(&row), "the cursor was drawn at {row}");
        }
        // The box has scrolled, and the edge above says so; there is more below,
        // so the edge below says so too.
        assert!(menus.open[0].scroll > 0, "nothing scrolled");
        let mut grid = Grid::new(60, 12);
        menus.draw(&mut grid);
        assert_eq!(edge_mark(&grid, '▲'), Some(1), "no mark above");
        assert_eq!(edge_mark(&grid, '▼'), Some(11), "no mark below");
        // The last row a cursor can stand on is reachable, and at the end the box
        // stops: the cursor stays inside it and only the mark above is left. The
        // menu's own last row can be a rule, which no cursor stands on.
        let last = (0..menus.items_at(0).len())
            .rev()
            .find(|&index| !menus.items_at(0)[index].separator)
            .expect("a row");
        for _ in 0..menus.items_at(0).len() {
            if menus.open[0].row == Some(last) {
                break;
            }
            menus.handle(Key::Down);
        }
        assert_eq!(menus.open[0].row, Some(last), "the last row is unreachable");
        let mut grid = Grid::new(60, 12);
        menus.draw(&mut grid);
        let row = lit_row(&grid).expect("a lit row");
        assert!((2..=10).contains(&row), "the last row was drawn at {row}");
        assert_eq!(edge_mark(&grid, '▼'), None, "a mark below the last row");
    }

    #[test]
    fn a_menu_that_fits_is_drawn_whole_with_no_marks() {
        let mut menus = bar();
        menus.toggle();
        menus.handle(Key::Down);
        let mut grid = Grid::new(60, 40);
        menus.draw(&mut grid);
        assert_eq!(menus.open[0].scroll, 0);
        assert_eq!(edge_mark(&grid, '▲'), None);
        assert_eq!(edge_mark(&grid, '▼'), None);
        // Every row of the File menu is drawn, and the box closes under the
        // last of them: one row for the bar, one for the top border.
        assert_eq!(edge_mark(&grid, '└'), Some(menus.items_at(0).len() + 2));
    }

    #[test]
    fn another_title_starts_its_dropdown_at_the_top_again() {
        let mut menus = bar();
        menus.toggle();
        menus.handle(Key::Down);
        for _ in 0..12 {
            menus.handle(Key::Down);
        }
        let mut grid = Grid::new(60, 12);
        menus.draw(&mut grid);
        assert!(menus.open[0].scroll > 0);
        // Escape puts the bar away, and the next dropdown opens on its first
        // row rather than where the last one stopped.
        menus.handle(Key::Escape);
        assert!(!menus.is_open());
        menus.toggle();
        menus.handle(Key::Down);
        menus.draw(&mut grid);
        assert_eq!(menus.open[0].scroll, 0, "the new box kept the old scroll");
    }

    #[test]
    fn a_submenu_hangs_off_the_row_the_box_is_showing() {
        // A box that has scrolled draws its rows in different places, and a
        // submenu has to hang off the row it is drawn on rather than off the
        // index it has in the menu.
        let mut menus = bar();
        menus.toggle();
        let at = menus
            .menus
            .iter()
            .position(|menu| menu.title == "Language")
            .expect("Language");
        menus.open[0] = Open::at(at);
        menus.handle(Key::Down);
        // The two submenus are the last rows of that menu, which puts them under
        // the box's bottom edge on a screen this short.
        let last = menus.items_at(0).len() - 1;
        while menus.open[0].row != Some(last) {
            menus.handle(Key::Down);
        }
        assert!(!menus.items_at(0)[last].children.is_empty());
        let mut grid = Grid::new(60, 10);
        menus.draw(&mut grid);
        assert!(menus.open[0].scroll > 0, "the parent never scrolled");
        menus.handle(Key::Enter);
        assert_eq!(menus.open.len(), 2, "the submenu did not open");
        menus.draw(&mut grid);
        let lit = lit_row(&grid).expect("the parent's row is lit");
        // The box hangs off its row: the top border stands on the row that
        // opened it, and its first row is beside the one below.
        assert_eq!(menus.top_of(1), lit, "the submenu missed its row");
    }

    #[test]
    fn a_translated_title_is_pressed_by_its_own_accented_letter() {
        // The real French catalogue, not a fixture: `Édition` is pressed by `É`,
        // which a terminal sends as an escape and the two bytes of `é`.
        let xml = nn_shared::i18n::bundled("french.xml").expect("french");
        let catalog = Catalog::parse(None, xml).expect("a catalogue");
        let mut menus = bar();
        menus.set_catalog(Some(catalog));
        assert_eq!(menus.titles()[1], "Édition");
        let titles: Vec<String> = menus.titles().into_iter().map(str::to_string).collect();
        let letter = mnemonics(&titles)[1].expect("a letter");
        assert_eq!(letter.letter, 'É');
        assert_eq!(menus.press(letter.letter), None);
        assert_eq!(menus.open[0].at, 1, "the press opened {}", titles[1]);
    }

    #[test]
    fn a_translation_gets_letters_of_its_own() {
        let mut menus = bar();
        menus.set_catalog(Some(french()));
        let titles: Vec<String> = menus.titles().into_iter().map(str::to_string).collect();
        let letters = mnemonics(&titles);
        for (index, letter) in letters.iter().enumerate() {
            let letter = letter.expect("a letter");
            menus.close();
            assert_eq!(menus.press(letter.letter), None, "{}", titles[index]);
            assert_eq!(menus.open[0].at, index, "{}", titles[index]);
        }
    }

    #[test]
    fn the_settings_menu_offers_every_theme_the_dialog_steps_through() {
        // The same names in the same order as the Preferences dialog's Theme
        // row, both read from `nn_shared::themes::rows`, so the menu cannot
        // offer a theme the row cannot reach. The built-in palettes come first:
        // a themes folder on this machine lengthens the submenu at the end
        // rather than renumbering it.
        let mut menus = bar();
        let at = menus
            .menus
            .iter()
            .position(|menu| menu.title == "Settings")
            .expect("Settings");
        menus.toggle();
        menus.open[0] = Open::at(at);
        let row = menus
            .items_at(0)
            .iter()
            .position(|item| item.english == "Theme")
            .expect("the Theme row");
        while menus.open[0].row != Some(row) {
            menus.handle(Key::Down);
        }
        {
            let children = &menus.items_at(0)[row].children;
            let labels = nn_shared::themes::labels();
            assert!(children.len() >= ThemeChoice::ALL.len(), "the Theme submenu is short");
            for (index, label) in labels.iter().enumerate() {
                assert_eq!(children[index].english, *label);
                assert_eq!(children[index].action, Action::Theme(index));
            }
        }
        // And it opens. A submenu with no children returns before it puts a box
        // up, which is why the press used to read as ignored.
        assert_eq!(menus.handle(Key::Enter), None, "a submenu runs nothing");
        assert_eq!(menus.open.len(), 2, "the Theme submenu did not open");
        // A list on the grid, not a box with nothing in it, on a screen tall
        // enough to hold all fifty rows.
        let mut grid = Grid::new(70, 100);
        menus.draw(&mut grid);
        let drawn: String = (0..100)
            .map(|row| (0..70).map(|column| grid.get(row, column).ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(drawn.contains("System"), "{drawn}");
        assert!(drawn.contains("Catppuccin Mocha"), "{drawn}");
    }

    #[test]
    fn the_edit_menu_offers_the_four_multi_select_answers_in_this_shell_too() {
        // A cell grid has no pointer, so the submenu's rows are the only way a
        // terminal reader reaches multi-select. The bar is built from the shared
        // tree, which is what keeps the two shells' four answers the same four.
        let menus = bar();
        let edit = &menus.tree()[1];
        assert_eq!(edit.english, "Edit");
        let mut modes = Vec::new();
        for row in &edit.items {
            if row.english.starts_with("Multi-select") {
                for child in &row.children {
                    match child.action {
                        Action::MultiSelectAll(mode) | Action::MultiSelectNext(mode) => {
                            modes.push((row.english.clone(), mode.match_case, mode.whole_word));
                        }
                        other => panic!("a multi-select row answered {other:?}"),
                    }
                }
            }
        }
        assert_eq!(modes.len(), 8, "two submenus of four: {modes:?}");
        for answer in [(false, false), (true, false), (false, true), (true, true)] {
            assert!(
                modes.contains(&("Multi-select All".to_string(), answer.0, answer.1)),
                "All is missing {answer:?}"
            );
            assert!(
                modes.contains(&("Multi-select Next".to_string(), answer.0, answer.1)),
                "Next is missing {answer:?}"
            );
        }
        let all = edit
            .items
            .iter()
            .map(|row| row.english.as_str())
            .collect::<Vec<_>>();
        assert!(all.contains(&"Undo the Latest Added Multi-Select"));
        assert!(all.contains(&"Skip Current & Go to Next Multi-select"));
    }
}
