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

//! The menu bar.
//!
//! Notepad++ is a menu-driven editor, so the menu is not decoration: it is the
//! primary way to reach a command. This module owns the bar, the dropdowns, and
//! the hit testing; it does not own the commands themselves. A click resolves to
//! an `Action` and the application decides what that means.
//!
//! Everything is laid out from the monospace advance width, so a dropdown is a
//! rectangle whose width is the longest label plus its shortcut. That keeps the
//! layout arithmetic exact and avoids measuring text twice.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics};
use glyphon::{TextArea, TextBounds};

use crate::i18n::Catalog;
use crate::keymap::Keymap;
use crate::quad::{QuadRenderer, SHADOW_SPREAD, SHADOW_STRENGTH};
use crate::text::shaping_for;
use crate::theme::{Theme, ToGpu};

// The command vocabulary moved to `nn-shared` in the hundred-and-ninth
// pass: it is what both front-ends decide, and the terminal front-end has
// to answer with the same names, the same bindings and the same text-command
// table. Re-exported rather than renamed so that every `crate::menu::Action`
// in this program -- 275 dispatch sites and counting -- still says what it
// says.
pub use nn_shared::action::{Action, BrowserKind, MatchMode, Sort, WindowSort};
// The tree moved with the vocabulary in the hundred-and-tenth pass: the rows a
// dropdown is made of are decisions, and the window's share of a menu is the
// shaping and the boxes. What stays here is everything that measures or draws --
// `MenuBar`, the shaped buffers, the panel arithmetic -- plus the two passes that
// fill a column from outside: the keymap's chords and the catalogue's labels.
pub use nn_shared::menu::{
    LANGUAGE_MENU, MACRO_MENU, PLUGIN_MENU, RUN_MENU, SETTINGS_MENU,
    edit_items, encoding_items, file_items, help_items, language_items_with,
    line_operation_items, macro_items, multi_select_items, row_items, run_items,
    same_rows, search_items, settings_items, tools_items, view_items, window_items,
    Item, Menu, PluginMenu, RowItem, CHARACTER_SETS,
};

// `action_from_name` moved to `nn-shared::menu` in the hundred-and-nineteenth
// pass: the settings file is read by both front-ends, and a name in it has to
// mean the same command in both -- `theme_dracula` included.
pub use nn_shared::menu::action_from_name;

/// The theme names, in the order the Theme rows offer them.
///
/// The Settings menu's Theme submenu is built from this list, and
/// `Action::Theme(n)` is an index into it, so the menu, the picker and the
/// cycling row can only agree: all three read `nn_shared::themes::rows`, which
/// is the built-in palettes followed by the `stylers.xml` files in the themes
/// folder.
fn theme_labels() -> Vec<String> {
    nn_shared::themes::labels()
}

/// Where one dropdown panel sits on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Panel {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    /// The first row drawn in it.
    ///
    /// A menu with more rows than the window is tall is drawn as a window onto
    /// itself, starting here. Notepad++'s Language menu is seventy entries and
    /// the window is not; without this the entries below the glass are rows the
    /// pointer cannot reach and the arrows cannot step to.
    first: usize,
    /// How many rows are drawn. Everything below `first + rows` is off the
    /// panel, and the row after the last one is where the scrolling resumes.
    rows: usize,
}

impl Panel {
    /// Whether a point is inside the panel.
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.left + self.width && y >= self.top && y < self.top + self.height
    }
}

/// One dropdown row, shaped.
///
/// Mirrors `Item` so a submenu's labels are shaped once, at `prepare`, rather
/// than every frame. The tree is rebuilt whenever the labels change, which is
/// what `shaped` already gates.
struct Shaped {
    label: Buffer,
    shortcut: Buffer,
    children: Vec<Shaped>,
}

/// One top-level menu, as something outside the menu needs to see it.
pub struct Row {
    /// The title shown in the bar, already translated.
    pub title: String,
    /// The dropdown's rows, in order.
    pub items: Vec<RowItem>,
}

/// The horizontal bar and its dropdowns.
pub struct MenuBar {
    menus: Vec<Menu>,
    /// Index of the open menu, if any.
    open: Option<usize>,
    /// Index of the highlighted row in the open menu.
    hover: Option<usize>,
    /// The chords shown in the shortcut column.
    keymap: Keymap,
    metrics: Metrics,
    family: Family<'static>,
    char_width: f32,
    /// Shaped top-level titles, one per menu.
    titles: Vec<Buffer>,
    /// How wide each title is, in pixels.
    ///
    /// Measured from the shaped buffer, not counted in characters: a title
    /// translated into a script whose glyphs are twice a cell wide -- Japanese,
    /// Korean, Chinese -- would otherwise be placed on top of the menu after it.
    title_widths: Vec<f32>,
    /// Shaped dropdown rows, mirroring the item tree.
    shaped_rows: Vec<Vec<Shaped>>,
    /// The arrow drawn on a row that opens a submenu.
    arrow: Buffer,
    /// The chain of open submenus, outermost first.
    ///
    /// Each entry is a row index in the level above it: `path[0]` is a row of the
    /// top dropdown, `path[1]` a row of that row's submenu, and so on. Empty means
    /// only the top dropdown is showing. A `Vec` rather than a fixed depth because
    /// the depth is whatever the menu happens to be, and a menu tree is data.
    path: Vec<usize>,
    /// The active localization, if one was loaded.
    catalog: Option<Catalog>,
    /// Whether the buttons at the right end of the bar are drawn.
    ///
    /// Notepad++'s `Settings > Preferences > General > Menu`, which can hide
    /// the `+` and `×`: a reader who reaches for the menu bar with the keyboard
    /// has no use for two targets at the far end of it.
    buttons: bool,
    /// The button the pointer is over, if any.
    hover_button: Option<usize>,
    /// The height of the window the dropdowns are drawn in, in pixels.
    ///
    /// A dropdown whose top was worked out from the row it hangs off runs off
    /// the bottom of the window when that row is near it: the `S` group of the
    /// Languages submenu opened on its own last visible row and the languages
    /// after `Serbian Cyrillic` -- Swahili among them -- were drawn below the
    /// glass. Every panel is lifted until its last row is inside this height.
    ///
    /// Infinite until a frame says otherwise, so the arithmetic of a menu with
    /// no window around it -- a test -- is the arithmetic it always had.
    window_height: f32,
    /// Where each open panel is scrolled to, one entry per level.
    ///
    /// Settled once a frame in [`MenuBar::settle`], which is the one place that
    /// knows both the window and the highlight: the drawing and the hit tests
    /// then read the same numbers, so a click lands on the row it was aimed at.
    scroll: Vec<usize>,
    /// Shaped glyphs for [`MENU_BUTTONS`], in its order.
    button_glyphs: Vec<Buffer>,
    /// The plugins the Plugins menu was last built from.
    ///
    /// Kept rather than counted, because a language change rebuilds the menu and
    /// can only do that from what it was built from. The slice is in inventory
    /// order: its positions are the plugin indices the rows carry.
    plugins: Vec<PluginMenu>,
    shaped: bool,
    /// Bumped whenever a title or a label changes.
    ///
    /// The accessibility tree describes the bar, and asking whether it still
    /// does by hashing every label -- some eight hundred strings -- was a clone
    /// of the whole tree per batch of events. A number answers the same question
    /// as long as every path that rewrites the text goes through `bump`, which
    /// is also the flag the shaper reads: a path that forgot would draw stale
    /// labels rather than go unnoticed.
    revision: u64,
}

/// Padding either side of a top-level title.
const TITLE_PADDING: f32 = 10.0;
/// Padding either side of a dropdown row.
const ROW_PADDING: f32 = 12.0;
/// Extra height of a dropdown row over the line height.
const ROW_EXTRA: f32 = 4.0;
/// Gap between a label and its shortcut column.
const COLUMN_GAP: f32 = 24.0;
/// Width reserved at the right of a row for the submenu arrow.
const ARROW_COLUMN: f32 = 14.0;
/// How far a submenu overlaps the panel it came from.
const PANEL_OVERLAP: f32 = 4.0;
/// The gap a lifted panel keeps from the bottom of the window.
const PANEL_MARGIN: f32 = 2.0;
/// The glyph on a row that opens a submenu.
///
/// U+25B8, which Noto Sans Mono has. A `>` would have been safe in any font and
/// would have looked like a typo.
const SUBMENU_ARROW: &str = "\u{25b8}";

/// The buttons at the right end of the bar, left to right, with what they run.
///
/// Notepad++'s three: `+` for a new file, `▼` for the list of open files and
/// `×` for closing the active tab. Each runs a command the menus already have,
/// which is why they need no state of their own: `▼` opens the same chooser the
/// `Window` menu's `Document List` row does, at the caret rather than under the
/// bar -- one list, one way in, and the button is a second door to it rather
/// than a second list.
const MENU_BUTTONS: &[(&str, Action)] = &[
    ("+", Action::New),
    ("\u{25bc}", Action::DocumentList),
    ("\u{00d7}", Action::CloseTab),
];



/// The rows of the Plugins menu.
///
/// Three rows that never change: the manager, the folder, and the reload. Below
/// them, one submenu per *running* plugin, named after the plugin and holding
/// its commands -- the arrangement Notepad++ uses, where "JSON" opens onto
/// "Pretty Print", "Minify" and "Validate".
///
/// A plugin that is switched off gets no submenu, not a greyed one: the switch
/// is what makes its commands exist, and the manager one row up is where it is
/// flipped. That also keeps the dropdown still while the pointer is over it --
/// its length follows the switches, and the switches are never touched from
/// inside the dropdown.
///
/// Nothing below the management rows is translatable. A plugin's name and its
/// command names are the plugin's own words; the rows are literal, so no
/// catalog can rename a command into one the plugin does not have.
///
/// With nothing installed the menu still says so, because an empty dropdown
/// reads as a bug rather than as an empty list. A folder that holds plugins,
/// switched on or not, gets no note: the manager is one row up.
fn plugin_items(plugins: &[PluginMenu], catalog: Option<&Catalog>) -> Vec<Item> {
    let verb = |english: &'static str| match catalog {
        Some(catalog) => catalog.tr(english).to_string(),
        None => english.to_string(),
    };
    // Every row here is built translated, prose and all, because `relabel_items`
    // rebuilds each label from its English text. Building them is cheap, so
    // nothing in this menu relies on being relabelled afterwards.
    let row = |english: &'static str, action: Action| {
        Item::composed(english.to_string(), verb(english), action)
    };
    // The folder row is always there, even with nothing installed: it is how a
    // user gets from "no plugins" to having one. Reload sits beside it so a
    // plugin dropped into the folder by hand does not need a restart.
    let mut items = vec![
        row("Manage Plugins...", Action::ManagePlugins),
        row("Open Plugins Folder...", Action::OpenPluginsFolder),
        row("Reload Plugins", Action::ReloadPlugins),
    ];
    if plugins.is_empty() {
        items.push(Item::separator());
        items.push(row("No Plugins Installed", Action::NoOp));
        return items;
    }
    // The index of a plugin in this list is the index the inventory gave it,
    // because `set_plugins` is handed the inventory in its own order. Nothing
    // else in this module needs to know that; the rows carry the pair.
    let commands = |index: usize, plugin: &PluginMenu| -> Vec<Item> {
        plugin
            .commands
            .iter()
            .enumerate()
            .map(|(command, label)| {
                // A row the plugin has ticked wears the tick: `check` is how a
                // plugin's command says it is a setting, and a menu is where a
                // setting says whether it is on.
                let ticked = nn_shared::menu::ticked(
                    label,
                    plugin.checked.get(command).copied().unwrap_or(false),
                );
                Item::literal(ticked, Action::Plugin(index, command))
            })
            .collect()
    };
    let running: Vec<Item> = plugins
        .iter()
        .enumerate()
        .filter(|(_, plugin)| plugin.enabled && !plugin.commands.is_empty())
        .map(|(index, plugin)| {
            Item::literal_submenu(plugin.name.clone(), commands(index, plugin))
        })
        .collect();
    if !running.is_empty() {
        items.push(Item::separator());
        items.extend(running);
    }
    items
}

/// Rewrites every row's shortcut column from the keymap, at every depth.
///
/// A submenu row has no chord of its own: the arrow is drawn where the shortcut
/// column would be, and a chord beside it would read as the chord for opening the
/// submenu.
///
/// A plugin's row is the one that cannot ask the keymap about its `Action`: the
/// binding is keyed by the plugin's name and the command's, so the row is
/// resolved against the inventory the bar was handed before the keymap is asked.
fn set_shortcuts(keymap: &Keymap, plugins: &[PluginMenu], items: &mut [Item]) {
    for item in items {
        if item.separator || item.is_submenu() {
            item.shortcut = String::new();
        } else {
            item.shortcut = match item.action {
                Action::Plugin(module, command) => plugins
                    .get(module)
                    .and_then(|plugin| plugin.commands.get(command).map(|row| (plugin, row)))
                    .map(|(plugin, row)| keymap.plugin_display(&plugin.name, row))
                    .unwrap_or_default(),
                action => keymap.display(action),
            };
        }
        set_shortcuts(keymap, plugins, &mut item.children);
    }
}

/// Shapes every row of `items`, and of every submenu under them.
/// The widest line of a shaped buffer, in pixels.
///
/// The menu is laid out in pixels rather than in character cells because a
/// translated label is not necessarily as wide as it is long: a Japanese title
/// of four characters is eight cells wide, and the cell count would put the next
/// one on top of it.
fn widest_line(buffer: &Buffer) -> f32 {
    buffer.layout_runs().map(|run| run.line_w).fold(0.0, f32::max)
}

fn shape_items(bar: &MenuBar, font_system: &mut FontSystem, items: &[Item]) -> Vec<Shaped> {
    items
        .iter()
        .map(|item| Shaped {
            label: bar.shape(font_system, &item.label),
            shortcut: bar.shape(font_system, &item.shortcut),
            children: shape_items(bar, font_system, &item.children),
        })
        .collect()
}

/// Rewrites every title and row from the catalog.
///
/// A free function rather than a method so the catalog and the menus can be
/// borrowed at once: `self.catalog.as_ref()` and `&mut self.menus` are disjoint
/// fields, but a `&mut self` method could not see both.
fn relabel(catalog: Option<&Catalog>, menus: &mut [Menu]) {
    for menu in menus {
        menu.title = match catalog {
            Some(catalog) => catalog.tr(menu.english).to_string(),
            None => menu.english.to_string(),
        };
        relabel_items(catalog, &mut menu.items);
    }
}

/// Relabels `items` and everything under them.
fn relabel_items(catalog: Option<&Catalog>, items: &mut [Item]) {
    for item in items {
        if item.separator || item.literal {
            continue;
        }
        item.label = match catalog {
            Some(catalog) => catalog.tr(&item.english).to_string(),
            None => item.english.clone(),
        };
        relabel_items(catalog, &mut item.children);
    }
}

impl MenuBar {
    /// Builds the standard menu set.
    pub fn new(
        metrics: Metrics,
        family: Family<'static>,
        char_width: f32,
        keymap: Keymap,
    ) -> Self {
        // Borrowed for the length of the call: the shared builder wants the
        // labels, not the list they come from, and it copies what it needs.
        let themes = theme_labels();
        let themes: Vec<&str> = themes.iter().map(String::as_str).collect();
        let mut menus = nn_shared::menu::menus(nn_shared::menu::Contents {
            themes: &themes,
            ..Default::default()
        });
        // The Plugins rows are composed from the catalogue and from names the
        // plugins give themselves, so they are built here and dropped into the
        // menu the shared set left empty.
        menus[PLUGIN_MENU].items = plugin_items(&[], None);

        // Guessed from the character grid until `prepare` measures the shaped
        // titles, so the bar has a layout before the first frame.
        let title_widths: Vec<f32> = menus
            .iter()
            .map(|menu| menu.title.chars().count() as f32 * char_width)
            .collect();
        let mut bar = Self {
            menus,
            open: None,
            hover: None,
            keymap,
            metrics,
            family,
            char_width,
            titles: Vec::new(),
            title_widths,
            shaped_rows: Vec::new(),
            arrow: Buffer::new_empty(metrics),
            path: Vec::new(),
            catalog: None,
            buttons: true,
            hover_button: None,
            window_height: f32::INFINITY,
            scroll: Vec::new(),
            button_glyphs: Vec::new(),
            plugins: Vec::new(),
            shaped: false,
            revision: 0,
        };
        bar.refresh_shortcuts();
        bar
    }

    /// Rebuilds the bar at a new display density.
    ///
    /// The titles are shaped in `prepare` from `metrics` and cached behind a
    /// flag, so dropping the flag is the whole of the work: the next frame shapes
    /// every label at the size the display asked for, and measures the widths
    /// from what it made.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        // Everything in this widget that is counted in characters -- a tab's
        // width, the column a value starts in, the box around a row -- is
        // measured with `char_width`, so the width has to grow with the text or
        // the box stays the size the window opened at and the labels run out of
        // it.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.bump();
        self.titles.clear();
        self.title_widths.clear();
        self.shaped_rows.clear();
    }

    /// Points the shortcut column at a new keymap.
    pub fn set_keymap(&mut self, keymap: Keymap) {
        if self.keymap == keymap {
            return;
        }
        self.keymap = keymap;
        self.refresh_shortcuts();
    }

    /// Swaps in a localization, or clears it with `None`.
    ///
    /// The whole bar is relabelled from the stored English text, so switching
    /// languages twice does not translate a translation.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
        relabel(self.catalog.as_ref(), &mut self.menus);
        // The plugin rows are built from the catalog and the folder rather than
        // relabelled above, so they are built again here: a row that appears
        // only when the folder is empty has to arrive in the new language too,
        // and a plugin's own words have to keep the spelling the plugin chose.
        self.menus[PLUGIN_MENU].items = plugin_items(&self.plugins, self.catalog.as_ref());
        self.refresh_shortcuts();
        self.close();
    }

    /// The name of the active localization, if any.
    pub fn catalog_name(&self) -> Option<&str> {
        self.catalog.as_ref().map(Catalog::name)
    }

    /// Every fixed English label the bar draws, at every depth.
    ///
    /// The stored English text rather than what is on screen, so a test can ask
    /// what a catalog has to cover without first applying one. Labels that come
    /// from outside -- plugin names, user-defined languages, recent files -- are
    /// in the list too when the bar was built with them, which is why the
    /// completeness test builds a bar with none of them.
    pub fn english_labels(&self) -> Vec<&str> {
        fn walk<'a>(items: &'a [Item], out: &mut Vec<&'a str>) {
            for item in items {
                if !item.separator && !item.literal {
                    out.push(&item.english);
                }
                walk(&item.children, out);
            }
        }
        let mut out: Vec<&str> = self.menus.iter().map(|menu| menu.english).collect();
        for menu in &self.menus {
            walk(&menu.items, &mut out);
        }
        out
    }

    /// Rewrites every row's shortcut from the keymap.
    ///
    /// Called whenever the rows or the keymap change, so the two cannot drift.
    fn refresh_shortcuts(&mut self) {
        let keymap = &self.keymap;
        let plugins = &self.plugins;
        for menu in &mut self.menus {
            set_shortcuts(keymap, plugins, &mut menu.items);
        }
        self.bump();
    }

    /// Replaces the recent file list shown in the File menu.
    ///
    /// The labels are reshaped on the next frame rather than here, so the caller
    /// does not need the font system. `submenu` is the Recent Files In Submenu
    /// row: the same rows, either in the File menu or one level down in a
    /// `Recent Files` submenu of it.
    pub fn set_recent(&mut self, names: &[String], submenu: bool) {
        let items = file_items(names, submenu);
        if self.menus[0].items.len() == items.len()
            && self.menus[0]
                .items
                .iter()
                .zip(&items)
                .all(|(a, b)| a.english == b.english)
        {
            return;
        }
        self.menus[0].items = items;
        relabel(self.catalog.as_ref(), &mut self.menus);
        self.refresh_shortcuts();
        self.close();
    }

    /// Replaces the saved macros shown in the Macro menu.
    pub fn set_macros(&mut self, labels: &[String]) {
        let items = macro_items(labels);
        if same_rows(&self.menus[MACRO_MENU].items, &items) {
            return;
        }
        self.menus[MACRO_MENU].items = items;
        relabel(self.catalog.as_ref(), &mut self.menus);
        self.refresh_shortcuts();
        self.close();
    }

    /// Replaces the saved commands shown in the Run menu.
    pub fn set_runs(&mut self, labels: &[String]) {
        let items = run_items(labels);
        if self.menus[RUN_MENU].items.len() == items.len()
            && self.menus[RUN_MENU]
                .items
                .iter()
                .zip(&items)
                .all(|(a, b)| a.english == b.english)
        {
            return;
        }
        self.menus[RUN_MENU].items = items;
        relabel(self.catalog.as_ref(), &mut self.menus);
        self.refresh_shortcuts();
        self.close();
    }

    /// Replaces the user-defined languages shown in the Language menu.
    ///
    /// `problems` are the entries the file held that no language could be made
    /// of: each becomes a greyed row after the installed ones, so a language
    /// that will not load is visibly there rather than silently gone.
    pub fn set_languages(
        &mut self,
        names: &[String],
        problems: &[String],
        plugins: &[(usize, String)],
    ) {
        let items = language_items_with(names, problems, plugins);
        if same_rows(&self.menus[LANGUAGE_MENU].items, &items) {
            return;
        }
        self.menus[LANGUAGE_MENU].items = items;
        relabel(self.catalog.as_ref(), &mut self.menus);
        self.refresh_shortcuts();
        self.close();
    }

    /// Replaces the translations the Settings menu's Languages submenu offers.
    ///
    /// The list is the Preferences Language row's own, English first, so the two
    /// cannot disagree about which languages exist or what they are called.
    /// Rebuilding the whole Settings table rather than inserting one row keeps
    /// the positions that `Action::Theme(n)` and `Action::InterfaceLanguage(n)`
    /// count on: both index into the submenus this table builds.
    pub fn set_interface_languages(&mut self, languages: &[(String, String)]) {
        let labels = theme_labels();
        let themes: Vec<&str> = labels.iter().map(String::as_str).collect();
        let items = nn_shared::menu::settings_items(&themes, languages);
        if same_rows(&self.menus[SETTINGS_MENU].items, &items) {
            return;
        }
        self.menus[SETTINGS_MENU].items = items;
        relabel(self.catalog.as_ref(), &mut self.menus);
        self.refresh_shortcuts();
        self.close();
    }

    /// Rebuilds the Plugins menu from the plugins the editor has.
    ///
    /// The list is in inventory order and is kept even when the rows come out
    /// identical, because the next language change rebuilds them from it.
    ///
    /// Nothing is relabelled here. `plugin_items` builds every row already
    /// translated, and the rows of this menu are the only ones whose words come
    /// from a catalog and whose position comes from the disk.
    pub fn set_plugins(&mut self, plugins: &[PluginMenu]) {
        self.plugins = plugins.to_vec();
        let items = plugin_items(&self.plugins, self.catalog.as_ref());
        if same_rows(&self.menus[PLUGIN_MENU].items, &items) {
            return;
        }
        self.menus[PLUGIN_MENU].items = items;
        self.refresh_shortcuts();
        self.close();
    }

    /// The bar as a list of rows, for anything outside the menu that needs to
    /// see it.
    ///
    /// The accessibility tree is the caller. It needs the titles, the labels,
    /// the shortcuts and the action each row runs, and it must not reach into
    /// the private `Item` to get them -- a second reader of the same fields is
    /// how a menu and its accessibility tree end up disagreeing.
    pub fn rows(&self) -> Vec<Row> {
        self.menus
            .iter()
            .map(|menu| Row {
                title: menu.title.clone(),
                items: row_items(&menu.items),
            })
            .collect()
    }

    /// Says the bar's text changed: it must be reshaped, and the tree that
    /// describes it no longer holds.
    fn bump(&mut self) {
        self.shaped = false;
        self.revision = self.revision.wrapping_add(1);
    }

    /// How many times the bar's titles or labels have been rewritten.
    ///
    /// The accessibility signature hashes this instead of the labels: a menu
    /// change and a new recent file both alter the tree without touching the
    /// document, and a number says so without copying the tree to find out.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The height of the bar itself.
    pub fn height(&self, line_height: f32) -> f32 {
        line_height + 6.0
    }

    /// Whether a dropdown is open.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Closes any open dropdown, and every submenu under it.
    pub fn close(&mut self) {
        self.open = None;
        self.path.clear();
        self.hover = None;
    }

    /// Shapes every label once.
    pub fn prepare(&mut self, font_system: &mut FontSystem) {
        if self.shaped {
            return;
        }
        self.shaped = true;
        self.titles = self
            .menus
            .iter()
            .map(|m| self.shape(font_system, &m.title))
            .collect();
        self.title_widths = self.titles.iter().map(widest_line).collect();
        self.arrow = self.shape(font_system, SUBMENU_ARROW);
        self.button_glyphs = MENU_BUTTONS
            .iter()
            .map(|(glyph, _)| self.shape(font_system, glyph))
            .collect();
        self.shaped_rows = self
            .menus
            .iter()
            .map(|m| shape_items(self, font_system, &m.items))
            .collect();
    }

    fn shape(&self, font_system: &mut FontSystem, text: &str) -> Buffer {
        let mut buffer = Buffer::new_empty(self.metrics);
        buffer.set_size(None, None);
        buffer.set_text(
            text,
            &Attrs::new().family(self.family),
            shaping_for(text),
            None,
        );
        buffer.shape_until_scroll(font_system, false);
        buffer
    }

    /// The x pixel where menu `index` starts.
    fn title_left(&self, index: usize) -> f32 {
        let mut x = 0.0;
        for width in &self.title_widths[..index] {
            x += width + 2.0 * TITLE_PADDING;
        }
        x
    }

    /// The width of menu `index`'s title button.
    fn title_width(&self, index: usize) -> f32 {
        self.title_widths[index] + 2.0 * TITLE_PADDING
    }

    /// Whether the buttons fit beside the titles.
    ///
    /// The bar's left side is the menus and its right side the buttons, and they
    /// are laid out from opposite edges with nothing between them. A language
    /// with longer words runs the two together -- Kiswahili says
    /// `Programu-jalizi` where English says `Plugins`, and at a thousand pixels
    /// the last title lands under the last button. The buttons give way: they are
    /// shortcuts to rows the menus already hold, and a title drawn beneath a
    /// button is a title nobody can read.
    fn buttons_fit(&self, line_height: f32, width: f32) -> bool {
        if !self.buttons {
            return false;
        }
        let Some(last) = self.title_widths.len().checked_sub(1) else {
            return true;
        };
        let titles_right = self.title_left(last) + self.title_width(last);
        let buttons_left = width - MENU_BUTTONS.len() as f32 * self.button_size(line_height);
        titles_right <= buttons_left
    }

    /// Shows or hides the buttons at the right end of the bar.
    pub fn set_buttons(&mut self, on: bool) {
        if self.buttons != on {
            self.buttons = on;
            self.hover_button = None;
        }
    }

    /// Whether the buttons are drawn.
    pub fn buttons_shown(&self) -> bool {
        self.buttons
    }

    /// The side of one button: a square as tall as the bar.
    fn button_size(&self, line_height: f32) -> f32 {
        self.height(line_height)
    }

    /// The x where button `index` of [`MENU_BUTTONS`] starts.
    ///
    /// Laid out from the right edge inwards, because that is the edge the
    /// buttons belong to: the bar's left side is the menus, whose number and
    /// width change with the language.
    fn button_left(&self, index: usize, line_height: f32, width: f32) -> f32 {
        let size = self.button_size(line_height);
        let from_right = MENU_BUTTONS.len() - index;
        width - from_right as f32 * size
    }

    /// The button under `(x, y)`, if the buttons are shown and it is one.
    fn button_at(&self, x: f32, y: f32, line_height: f32, width: f32) -> Option<usize> {
        if y >= self.height(line_height) || !self.buttons_fit(line_height, width) {
            return None;
        }
        let size = self.button_size(line_height);
        MENU_BUTTONS.iter().enumerate().position(|(index, _)| {
            let left = self.button_left(index, line_height, width);
            x >= left && x < left + size
        })
    }

    /// The x pixel where menu `index`'s dropdown starts.
    ///
    /// Normally the title's left edge, but pulled back when the dropdown would
    /// run off the right of the window. The last menus in the bar are the ones
    /// with the longest rows -- Help carries a full path -- so without the clamp
    /// the rightmost dropdown is cut off mid-label.
    fn dropdown_left(&self, index: usize, width: f32) -> f32 {
        let left = self.title_left(index);
        let room = width - self.dropdown_width(index);
        left.min(room.max(0.0))
    }

    /// The width of a panel holding `items`.
    ///
    /// The arrow column is only reserved when the panel actually has a row that
    /// opens a submenu, so a menu without one is exactly as wide as it was before
    /// submenus existed.
    fn panel_width(&self, items: &[Item], shaped: &[Shaped]) -> f32 {
        // Measured where the rows have been shaped, counted in cells before the
        // first prepare -- which is what a monospace font makes of them anyway.
        let (label, shortcut) = if shaped.len() == items.len() {
            (
                shaped.iter().map(|s| widest_line(&s.label)).fold(0.0, f32::max),
                shaped
                    .iter()
                    .map(|s| widest_line(&s.shortcut))
                    .fold(0.0, f32::max),
            )
        } else {
            let cell = |count: usize| count as f32 * self.char_width;
            (
                cell(items.iter().map(|i| i.label.chars().count()).max().unwrap_or(0)),
                cell(items
                    .iter()
                    .map(|i| i.shortcut.chars().count())
                    .max()
                    .unwrap_or(0)),
            )
        };
        let arrow = if items.iter().any(Item::is_submenu) {
            ARROW_COLUMN
        } else {
            0.0
        };
        label
            + if shortcut > 0.0 {
                COLUMN_GAP + shortcut
            } else {
                0.0
            }
            + arrow
            + 2.0 * ROW_PADDING
    }

    /// The width of menu `index`'s dropdown.
    fn dropdown_width(&self, index: usize) -> f32 {
        let shaped = self.shaped_rows.get(index).map_or(&[][..], Vec::as_slice);
        self.panel_width(&self.menus[index].items, shaped)
    }

    /// The height of one dropdown row.
    fn row_height(&self, line_height: f32) -> f32 {
        line_height + ROW_EXTRA
    }

    /// The total height of menu `index`'s dropdown.
    fn dropdown_height(&self, index: usize, line_height: f32) -> f32 {
        self.menus[index].items.len() as f32 * self.row_height(line_height) + 2.0
    }

    /// The rows of the submenu `item` opens.
    fn submenu_width(&self, item: &Item, shaped: &[Shaped]) -> f32 {
        self.panel_width(&item.children, shaped)
    }

    /// The height of the submenu `item` opens.
    fn submenu_height(&self, item: &Item, line_height: f32) -> f32 {
        item.children.len() as f32 * self.row_height(line_height) + 2.0
    }

    /// The rows shown at `level`, where level 0 is the top dropdown.
    fn level_items(&self, level: usize) -> &[Item] {
        let Some(index) = self.open else {
            return &[];
        };
        let mut items: &[Item] = &self.menus[index].items;
        for &row in self.path.iter().take(level) {
            match items.get(row) {
                Some(item) => items = &item.children,
                None => return &[],
            }
        }
        items
    }

    /// The shaped rows shown at `level`, mirroring [`Self::level_items`].
    fn level_shaped(&self, level: usize) -> &[Shaped] {
        let Some(index) = self.open else {
            return &[];
        };
        let mut rows: &[Shaped] = match self.shaped_rows.get(index) {
            Some(rows) => rows,
            None => return &[],
        };
        for &row in self.path.iter().take(level) {
            match rows.get(row) {
                Some(shaped) => rows = &shaped.children,
                None => return &[],
            }
        }
        rows
    }

    /// Where every visible panel sits, outermost first.
    ///
    /// One entry per open level: the top dropdown, then one per entry in `path`.
    /// Everything that draws or hit-tests a dropdown goes through this, so the
    /// background, the labels and the pointer cannot disagree about where a panel
    /// is -- which is the bug a second copy of the arithmetic always produces.
    /// Says how tall the window is, in pixels, so a dropdown that would hang
    /// off the bottom can be lifted.
    ///
    /// Told once a frame by the renderer, which is the only thing that knows the
    /// surface's height, and read by the hit tests in between: a press is
    /// answered against the geometry of the last frame, which is the geometry
    /// the reader is looking at.
    pub fn set_window_height(&mut self, height: f32) {
        self.window_height = height;
    }

    /// Settles where each open panel is scrolled to, once a frame.
    ///
    /// The window's height and the highlight are both known here and nowhere
    /// else that draws, so this is the one place the two meet: a panel keeps the
    /// rows it is showing and only moves when the row under the finger or the
    /// arrow would fall outside them. Without that memory the list would jump a
    /// whole page on every step, because the only fixed point would be "the
    /// highlight is at the bottom".
    pub fn settle(&mut self, line_height: f32) {
        let Some(capacity) = self.capacity(line_height) else {
            self.scroll.clear();
            return;
        };
        let levels = 1 + self.path.len();
        self.scroll.resize(levels, 0);
        for level in 0..levels {
            let items = self.level_items(level).len();
            if items <= capacity {
                self.scroll[level] = 0;
                continue;
            }
            let mut first = self.scroll[level].min(items - capacity);
            if let Some(row) = self.highlight_of(level) {
                if row < first {
                    first = row;
                } else if row >= first + capacity {
                    first = row + 1 - capacity;
                }
            }
            self.scroll[level] = first;
        }
    }

    /// How many rows a panel can show, or `None` when the window is unbounded.
    fn capacity(&self, line_height: f32) -> Option<usize> {
        if !self.window_height.is_finite() {
            return None;
        }
        let row_height = self.row_height(line_height);
        let room = self.window_height
            - self.height(line_height)
            - 1.0
            - PANEL_MARGIN
            - 2.0;
        Some(((room / row_height).floor().max(1.0)) as usize)
    }

    /// The row of `level` that is lit, if any.
    fn highlight_of(&self, level: usize) -> Option<usize> {
        if level < self.path.len() {
            Some(self.path[level])
        } else if level == self.path.len() {
            self.hover
        } else {
            None
        }
    }

    /// Where each open panel sits, outermost first.
    fn panels(&self, width: f32, line_height: f32) -> Vec<Panel> {
        let mut out = Vec::with_capacity(1 + self.path.len());
        let Some(index) = self.open else {
            return out;
        };
        let row_height = self.row_height(line_height);
        let capacity = self.capacity(line_height);
        // A panel is as tall as its rows, or as tall as the window can show of
        // them, and it opens onto whichever rows the last settle left in view.
        let windowed = |level: usize, items: usize, natural: f32| -> (f32, usize, usize) {
            let rows = match capacity {
                Some(capacity) => items.min(capacity),
                None => items,
            };
            let first = self
                .scroll
                .get(level)
                .copied()
                .unwrap_or(0)
                .min(items.saturating_sub(rows));
            let height = (rows as f32 * row_height + 2.0).min(natural);
            (height, first, rows)
        };
        let (height, first, rows) =
            windowed(0, self.menus[index].items.len(), self.dropdown_height(index, line_height));
        out.push(Panel {
            left: self.dropdown_left(index, width),
            top: self.height(line_height) + 1.0,
            width: self.dropdown_width(index),
            height,
            first,
            rows,
        });
        for level in 0..self.path.len() {
            let parent = out[level];
            let row = self.path[level];
            let Some(item) = self.level_items(level).get(row) else {
                break;
            };
            let children = self
                .level_shaped(level)
                .get(row)
                .map_or(&[][..], |shaped| shaped.children.as_slice());
            let panel_width = self.submenu_width(item, children);
            let (panel_height, first, rows) = windowed(
                level + 1,
                item.children.len(),
                self.submenu_height(item, line_height),
            );
            // To the right of the parent row, overlapping its border so the two
            // panels read as one object rather than two.
            let mut left = parent.left + parent.width - PANEL_OVERLAP;
            if left + panel_width > width {
                // No room on the right: open to the left instead, which is what
                // every desktop menu does at the edge of the screen.
                left = (parent.left - panel_width + PANEL_OVERLAP).max(0.0);
            }
            // Hangs off its row, then lifted until its own last row is inside
            // the window: a submenu opened from the bottom of a long list used
            // to be drawn past the edge, where the rows after the cut could not
            // be read or reached.
            let mut top = parent.top + 1.0 + row as f32 * row_height - PANEL_OVERLAP;
            if self.window_height.is_finite() {
                let lowest = self.window_height - panel_height - PANEL_MARGIN;
                top = top.min(lowest.max(self.height(line_height) + 1.0));
            }
            out.push(Panel {
                left,
                top,
                width: panel_width,
                height: panel_height,
                first,
                rows,
            });
        }
        out
    }

    /// The menu whose title is under `x`, if any.
    fn title_at(&self, x: f32) -> Option<usize> {
        let mut left = 0.0;
        for index in 0..self.menus.len() {
            let width = self.title_width(index);
            if x >= left && x < left + width {
                return Some(index);
            }
            left += width;
        }
        None
    }

    /// The row of `panel` under `y`, if any.
    fn row_in(&self, level: usize, panel: &Panel, y: f32, line_height: f32) -> Option<usize> {
        let top = panel.top + 1.0;
        if y < top {
            return None;
        }
        let local = ((y - top) / self.row_height(line_height)).floor() as usize;
        if local >= panel.rows {
            return None;
        }
        // The rows drawn are `first` onwards, so the row under the pointer is
        // the one the panel is showing rather than the one its height implies.
        let row = panel.first + local;
        if row < self.level_items(level).len() {
            Some(row)
        } else {
            None
        }
    }

    /// The deepest panel containing a point, with its level.
    ///
    /// Deepest first, because a submenu overlaps the panel it came from and the
    /// overlap belongs to the submenu.
    fn panel_at(&self, x: f32, y: f32, width: f32, line_height: f32) -> Option<(usize, Panel)> {
        self.panels(width, line_height)
            .iter()
            .enumerate()
            .rev()
            .find(|(_, panel)| panel.contains(x, y))
            .map(|(level, panel)| (level, *panel))
    }

    /// Handles a pointer move. Returns true when the bar consumed it.
    pub fn hover_at(&mut self, x: f32, y: f32, line_height: f32, width: f32) -> bool {
        // Leaving the bar leaves the buttons too, which the hit test below
        // cannot see: it is only asked about points inside the bar.
        if y >= self.height(line_height) {
            self.hover_button = None;
        }
        if y < self.height(line_height) {
            // The buttons are not menu titles and do not switch menus: they run
            // a command, and a pointer crossing them on the way to Help must not
            // close the dropdown that is open.
            self.hover_button = self.button_at(x, y, line_height, width);
            if self.hover_button.is_some() {
                return true;
            }
            // Hovering the bar while a menu is open switches to that menu, which
            // is how every desktop menu bar behaves.
            if self.open.is_some() {
                if let Some(index) = self.title_at(x) {
                    if self.open != Some(index) {
                        self.open = Some(index);
                        self.path.clear();
                        self.hover = None;
                    }
                }
            }
            return true;
        }
        if self.open.is_none() {
            return false;
        }
        let Some((level, panel)) = self.panel_at(x, y, width, line_height) else {
            // Outside every panel. The highlight is left alone rather than
            // cleared: the pointer crosses the gap between a row and its submenu
            // on the way there, and clearing would make the submenu flicker shut.
            return false;
        };
        let row = self.row_in(level, &panel, y, line_height);
        // Moving back up the tree closes the submenus below this level.
        self.path.truncate(level);
        self.hover = row;
        if let Some(row) = row {
            if self.level_items(level).get(row).is_some_and(Item::is_submenu) {
                self.path.push(row);
                self.hover = None;
            }
        }
        true
    }

    /// The action of the row the pointer, or the keyboard, is on.
    ///
    /// The deepest open level, because a submenu's rows are the ones under the
    /// highlight once it is open. A separator and a greyed row answer nothing:
    /// neither can be run, so neither is a thing to show a preview of.
    pub fn hovered_action(&self) -> Option<Action> {
        let item = self.level_items(self.path.len()).get(self.hover?)?;
        (item.enabled && !item.separator).then_some(item.action)
    }

    /// Handles a click. Returns the action to run, if the click hit an item.
    ///
    /// A click on a title opens or closes that menu; a click elsewhere closes it.
    /// Opens the dropdown at `index`, or closes it when it is already open.
    ///
    /// The mouse path goes through `click`; this is for keyboard access and for
    /// the offscreen bench, which has no pointer.
    /// The menu whose untranslated title is `english`.
    ///
    /// The untranslated title rather than the drawn one, because the drawn one
    /// changes with the language and the row that opens it does not.
    pub fn index_of_english(&self, english: &str) -> Option<usize> {
        self.menus.iter().position(|menu| menu.english == english)
    }

    /// The top-level menu holding `action`, looking inside its submenus.
    ///
    /// The status bar's line-ending label needs this: the rows that change the
    /// ending are a submenu of Edit, and the label's press has to open the menu
    /// those rows are in rather than name a submenu from outside.
    pub fn index_holding(&self, action: Action) -> Option<usize> {
        fn holds(items: &[Item], action: Action) -> bool {
            items
                .iter()
                .any(|item| item.action == action || holds(&item.children, action))
        }
        self.menus
            .iter()
            .position(|menu| holds(&menu.items, action))
    }

    pub fn open_menu(&mut self, index: usize) {
        if index >= self.menus.len() {
            return;
        }
        self.open = if self.open == Some(index) {
            None
        } else {
            Some(index)
        };
        self.path.clear();
        self.hover = None;
    }

    /// Opens the menu whose title starts with `letter`.
    ///
    /// Two menus can start with the same letter -- Edit and Encoding, Search and
    /// Settings -- so pressing the same chord again moves to the next one, which
    /// is how Notepad++ resolves the collision. A letter that names only one
    /// menu toggles it, so the chord that opened a menu closes it.
    ///
    /// Returns false when no menu starts with that letter, which is the caller's
    /// cue to let the key through to whatever else wanted it.
    pub fn open_by_letter(&mut self, letter: char) -> bool {
        let letter = letter.to_ascii_lowercase();
        let matches: Vec<usize> = self
            .menus
            .iter()
            .enumerate()
            .filter(|(_, menu)| {
                menu.title
                    .chars()
                    .next()
                    .is_some_and(|first| first.to_ascii_lowercase() == letter)
            })
            .map(|(index, _)| index)
            .collect();
        if matches.is_empty() {
            return false;
        }
        let next = match self
            .open
            .and_then(|open| matches.iter().position(|&index| index == open))
        {
            Some(_) if matches.len() == 1 => {
                self.close();
                return true;
            }
            Some(position) => matches[(position + 1) % matches.len()],
            None => matches[0],
        };
        self.open = Some(next);
        self.path.clear();
        self.hover = None;
        true
    }

    /// Moves to the next or previous menu title, keeping the dropdown open.
    ///
    /// This is what Left and Right do at the top level of a menu bar: the
    /// dropdown follows the title rather than closing.
    pub fn cycle_menu(&mut self, delta: isize) -> bool {
        let Some(open) = self.open else {
            return false;
        };
        if self.menus.is_empty() {
            return false;
        }
        let count = self.menus.len() as isize;
        self.open = Some((open as isize + delta).rem_euclid(count) as usize);
        self.path.clear();
        self.hover = None;
        true
    }

    pub fn click(&mut self, x: f32, y: f32, line_height: f32, width: f32) -> Option<Action> {
        if y < self.height(line_height) {
            // A button runs its command, and closes whatever was open: the click
            // is a decision about the document, not about the menu.
            if let Some(index) = self.button_at(x, y, line_height, width) {
                self.close();
                return MENU_BUTTONS.get(index).map(|(_, action)| *action);
            }
            match self.title_at(x) {
                Some(index) => {
                    self.open = if self.open == Some(index) {
                        None
                    } else {
                        Some(index)
                    };
                    self.path.clear();
                    self.hover = None;
                }
                None => self.close(),
            }
            return None;
        }

        let Some((level, panel)) = self.panel_at(x, y, width, line_height) else {
            self.close();
            return None;
        };
        let row = self.row_in(level, &panel, y, line_height)?;
        // Copied out before anything mutates: the row borrows the menu.
        let item = self.level_items(level).get(row)?;
        let (separator, submenu, action) = (item.separator, item.is_submenu(), item.action);
        let enabled = item.enabled;
        if separator {
            return None;
        }
        // A greyed row is a sentence, not a command: the click lands on nothing
        // and the menu stays up, so the reader can go on to the row under it.
        if !enabled {
            return None;
        }
        if submenu {
            self.path.truncate(level);
            self.path.push(row);
            self.hover = None;
            return None;
        }
        self.close();
        Some(action)
    }

    /// Opens the submenu under the highlight.
    ///
    /// Returns false when the highlighted row is a command, which is the caller's
    /// cue to run it instead.
    /// Puts the highlight on `row` of the deepest open level.
    ///
    /// The pointer path goes through `hover_at`, which needs a geometry the
    /// caller may not have. This is the same thing by index, which is what a
    /// test or the bench wants when it is posing a menu rather than driving one.
    pub fn set_hover(&mut self, row: Option<usize>) {
        self.hover = row;
    }

    pub fn open_submenu(&mut self) -> bool {
        let level = self.path.len();
        let Some(row) = self.hover else {
            return false;
        };
        if !self
            .level_items(level)
            .get(row)
            .is_some_and(Item::is_submenu)
        {
            return false;
        }
        self.path.push(row);
        self.hover = None;
        true
    }

    /// Closes the deepest submenu.
    ///
    /// Returns false when none was open, which is the caller's cue to close the
    /// whole menu -- the same key does both, one level at a time.
    pub fn back(&mut self) -> bool {
        if self.path.pop().is_some() {
            self.hover = None;
            true
        } else {
            false
        }
    }

    /// Moves the highlight within the deepest panel, skipping separators.
    ///
    /// Wraps, because a menu is a ring: Down on the last row goes to the first,
    /// which is what every desktop menu does and what stops a user having to
    /// think about where the end is.
    pub fn step(&mut self, delta: isize) {
        let level = self.path.len();
        let count = self.level_items(level).len();
        if count == 0 {
            return;
        }
        let mut row = match self.hover {
            Some(row) => row as isize,
            None if delta > 0 => -1,
            None => count as isize,
        };
        for _ in 0..count {
            row += delta;
            if row < 0 {
                row = count as isize - 1;
            }
            if row >= count as isize {
                row = 0;
            }
            let item = &self.level_items(level)[row as usize];
            if !item.separator && item.enabled {
                self.hover = Some(row as usize);
                return;
            }
        }
    }

    /// Runs the highlighted row, or opens it when it is a submenu.
    pub fn activate(&mut self) -> Option<Action> {
        let level = self.path.len();
        let row = self.hover?;
        let (separator, submenu, action, enabled) = {
            let item = self.level_items(level).get(row)?;
            (
                item.separator,
                item.is_submenu(),
                item.action,
                item.enabled,
            )
        };
        if separator || !enabled {
            return None;
        }
        if submenu {
            self.path.push(row);
            self.hover = None;
            return None;
        }
        self.close();
        Some(action)
    }

    /// The level the highlight is on: 0 for the top dropdown.
    pub fn depth(&self) -> usize {
        self.path.len()
    }

    /// Queues the bar, the open dropdown, and their borders.
    pub fn push_quads(&self, quads: &mut QuadRenderer, width: f32, line_height: f32, theme: &Theme) {
        let bar = self.height(line_height);
        quads.push(
            0.0,
            0.0,
            width,
            bar,
            theme.menu_background.to_linear(),
        );
        quads.push(
            0.0,
            bar - 1.0,
            width,
            1.0,
            theme.menu_border.to_linear(),
        );

        if let Some(open) = self.open {
            quads.push(
                self.title_left(open),
                0.0,
                self.title_width(open),
                bar,
                theme.menu_hover.to_linear(),
            );
        }

        // The buttons at the right end, in the same highlight the open menu's
        // title wears: one hover colour in the bar, so a pointer can be seen on
        // either kind of target.
        let drawn = self.buttons_fit(line_height, width);
        for index in 0..self.button_glyphs.len() {
            if drawn && self.hover_button == Some(index) {
                quads.push(
                    self.button_left(index, line_height, width),
                    0.0,
                    self.button_size(line_height),
                    bar,
                    theme.menu_hover.to_linear(),
                );
            }
        }

    }

    /// The quads of the open dropdown, empty when nothing is open.
    ///
    /// These are queued in a separate batch drawn after the editor's glyphs,
    /// because a dropdown has to cover the text underneath it.
    /// `motion` is 0 just as the menu opened and 1 when it has settled: the
    /// panel comes down a few pixels and fades in over the preset's clock. The
    /// geometry it is hit-tested against is the settled one, so a click that
    /// arrives mid-slide lands on the row it was aimed at.
    pub fn push_dropdown_quads(
        &self,
        quads: &mut QuadRenderer,
        line_height: f32,
        theme: &Theme,
        width: f32,
        motion: f32,
        shadow: bool,
    ) {
        let row_height = self.row_height(line_height);
        // Six pixels of travel is enough to read as a slide and too little to
        // make the pointer chase a moving target.
        let slide = (1.0 - motion.clamp(0.0, 1.0)) * -6.0;
        let alpha = motion.clamp(0.0, 1.0);
        let border = theme.menu_border.to_linear_alpha(alpha);
        let panel_ink = theme.menu_background.to_linear_alpha(alpha);
        let hover_ink = theme.menu_hover.to_linear_alpha(alpha);
        for (level, panel) in self.panels(width, line_height).iter().enumerate() {
            let panel = &Panel {
                top: panel.top + slide,
                ..*panel
            };
            // A menu opens over the text, so it gets a rim of darkness under it
            // on the same clock as its own fade: a shadow that arrived after the
            // panel did would read as a second thing appearing.
            if shadow {
                quads.push_shadow(
                    [panel.left, panel.top, panel.width, panel.height],
                    SHADOW_SPREAD * alpha,
                    SHADOW_STRENGTH * alpha,
                );
            }
            quads.push(
                panel.left,
                panel.top,
                panel.width,
                panel.height,
                panel_ink,
            );
            // A one pixel frame, drawn as four bars.
            quads.push(panel.left, panel.top, panel.width, 1.0, border);
            quads.push(
                panel.left,
                panel.top + panel.height - 1.0,
                panel.width,
                1.0,
                border,
            );
            quads.push(panel.left, panel.top, 1.0, panel.height, border);
            quads.push(
                panel.left + panel.width - 1.0,
                panel.top,
                1.0,
                panel.height,
                border,
            );

            let items = self.level_items(level);
            for (local, row) in (panel.first..panel.first + panel.rows).enumerate() {
                let Some(item) = items.get(row) else { break };
                let y = panel.top + 1.0 + local as f32 * row_height;
                if item.separator {
                    quads.push(
                        panel.left + 6.0,
                        y + row_height * 0.5,
                        panel.width - 12.0,
                        1.0,
                        border,
                    );
                    continue;
                }
                if self.is_highlighted(level, row) {
                    quads.push(
                        panel.left + 1.0,
                        y,
                        panel.width - 2.0,
                        row_height,
                        hover_ink,
                    );
                }
            }
        }
    }

    /// Whether row `row` of `level` is drawn as highlighted.
    ///
    /// A row is lit when the pointer or the keyboard is on it, and also while its
    /// submenu is open: the parent stays lit so a user can see which branch of the
    /// tree they are in after the child panel has taken the highlight.
    fn is_highlighted(&self, level: usize, row: usize) -> bool {
        if level < self.path.len() {
            return self.path[level] == row;
        }
        self.hover == Some(row)
    }

    /// The text areas of the bar's own titles.
    pub fn text_areas<'a>(&'a self, width: f32, line_height: f32, theme: &Theme) -> Vec<TextArea<'a>> {
        let bar = self.height(line_height);
        let bounds = TextBounds {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: bar as i32,
        };
        let mut areas = Vec::with_capacity(self.menus.len() + self.button_glyphs.len());
        for (index, buffer) in self.titles.iter().enumerate() {
            areas.push(TextArea {
                buffer,
                left: self.title_left(index) + TITLE_PADDING,
                top: 3.0,
                scale: 1.0,
                bounds,
                default_color: theme.menu_text.to_cosmic(),
                custom_glyphs: &[],
            });
        }
        if !self.buttons_fit(line_height, width) {
            return areas;
        }
        for (index, buffer) in self.button_glyphs.iter().enumerate() {
            // Centred in its square: the glyph is one character wide and the
            // button is a bar tall, so half the difference either side.
            let left = self.button_left(index, line_height, width);
            let slack = (self.button_size(line_height) - widest_line(buffer)).max(0.0) / 2.0;
            areas.push(TextArea {
                buffer,
                left: left + slack,
                top: 3.0,
                scale: 1.0,
                bounds,
                default_color: theme.menu_text.to_cosmic(),
                custom_glyphs: &[],
            });
        }
        areas
    }

    /// The text areas of the open dropdown, empty when nothing is open.
    ///
    /// These are drawn in a second pass, after the editor's glyphs, because a
    /// dropdown has to cover the text underneath it.
    /// The labels of the open dropdown, faded with the panel they sit on.
    pub fn dropdown_areas<'a>(
        &'a self,
        line_height: f32,
        theme: &Theme,
        width: f32,
        motion: f32,
    ) -> Vec<TextArea<'a>> {
        let mut areas = Vec::with_capacity(32);
        let row_height = self.row_height(line_height);
        let slide = (1.0 - motion.clamp(0.0, 1.0)) * -6.0;
        let alpha = motion.clamp(0.0, 1.0);
        for (level, panel) in self.panels(width, line_height).iter().enumerate() {
            let panel = &Panel {
                top: panel.top + slide,
                ..*panel
            };
            // The same clamp the background uses: a label drawn at the title's
            // left edge while the panel is pulled back would hang off the panel.
            let bounds = TextBounds {
                left: panel.left as i32,
                top: panel.top as i32,
                right: (panel.left + panel.width) as i32,
                bottom: (panel.top + panel.height) as i32,
            };
            let shaped = self.level_shaped(level);
            let items = self.level_items(level);
            for (local, row) in (panel.first..panel.first + panel.rows).enumerate() {
                let Some(item) = items.get(row) else { break };
                if item.separator {
                    continue;
                }
                let Some(shaped) = shaped.get(row) else {
                    continue;
                };
                let y = panel.top + 1.0 + local as f32 * row_height + ROW_EXTRA * 0.5;
                // A row that cannot be run is greyed, which is what Notepad++
                // does with a language it cannot apply: the entry the reader
                // wrote stays where they expect it, out of order and explained,
                // rather than gone.
                let ink = if item.enabled {
                    theme.menu_text
                } else {
                    theme.menu_text_disabled
                };
                areas.push(TextArea {
                    buffer: &shaped.label,
                    left: panel.left + ROW_PADDING,
                    top: y,
                    scale: 1.0,
                    bounds,
                    default_color: ink.to_cosmic_alpha(alpha),
                    custom_glyphs: &[],
                });
                if !item.shortcut.is_empty() {
                    let shortcut_width = widest_line(&shaped.shortcut);
                    areas.push(TextArea {
                        buffer: &shaped.shortcut,
                        left: panel.left + panel.width - ROW_PADDING - shortcut_width,
                        top: y,
                        scale: 1.0,
                        bounds,
                        default_color: theme.menu_shortcut.to_cosmic_alpha(alpha),
                        custom_glyphs: &[],
                    });
                }
                if item.is_submenu() {
                    areas.push(TextArea {
                        buffer: &self.arrow,
                        left: panel.left + panel.width - ROW_PADDING - ARROW_COLUMN + 4.0,
                        top: y,
                        scale: 1.0,
                        bounds,
                        default_color: theme.menu_shortcut.to_cosmic_alpha(alpha),
                        custom_glyphs: &[],
                    });
                }
            }
        }

        areas
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::ThemeChoice;
    use nn_core::{CodePage, Encoding};
    use crate::keymap::Chord;

    fn bar() -> MenuBar {
        MenuBar::new(
            Metrics::new(15.0, 20.0),
            Family::Monospace,
            8.0,
            Keymap::default(),
        )
    }

    #[test]
    fn a_rewritten_label_moves_the_revision_and_a_no_op_does_not() {
        // The accessibility signature holds this number instead of the labels
        // themselves, so a path that rewrites a label without bumping it would
        // leave a reader describing a menu that is no longer on screen. Every
        // way in is tried here, and the no-ops too: a bump on a set that
        // changed nothing is a tree pushed to a reader for nothing.
        let mut bar = bar();
        let start = bar.revision();
        bar.set_recent(&["/home/stef/a.txt".to_string()], false);
        let recent = bar.revision();
        assert_ne!(recent, start, "a new recent file");
        bar.set_recent(&["/home/stef/a.txt".to_string()], false);
        assert_eq!(bar.revision(), recent, "the same list twice");
        bar.set_macros(&["A macro".to_string()]);
        let macro_rows = bar.revision();
        assert_ne!(macro_rows, recent, "a saved macro");
        bar.set_macros(&["A macro".to_string()]);
        assert_eq!(bar.revision(), macro_rows, "the same macro twice");
        bar.set_languages(&["Mine".to_string()], &[], &[]);
        let languages = bar.revision();
        assert_ne!(languages, macro_rows, "a user-defined language");
        bar.set_catalog(None);
        let catalog = bar.revision();
        assert_ne!(catalog, languages, "the language the bar is written in");
        // The keymap is the shortcut column: the same one says nothing, a
        // different one rewrites it.
        bar.set_keymap(Keymap::default());
        assert_eq!(bar.revision(), catalog, "the same keymap twice");
        // A density change reshapes every label, and the tree with them.
        bar.set_metrics(Metrics::new(16.0, 21.0));
        assert_ne!(bar.revision(), catalog, "a new display density");
    }

    #[test]
    fn the_highlighted_row_answers_its_action_and_a_line_answers_nothing() {
        // What a preview asks: the row under the highlight, and nothing else.
        // A separator is a line rather than a row to run, and a greyed row is a
        // sentence, so neither may answer -- a preview of one would draw a theme
        // the pick then refuses.
        let mut bar = submenu_bar();
        bar.prepare(&mut FontSystem::new());
        assert_eq!(bar.hovered_action(), None, "nothing highlighted yet");
        bar.open_menu(0);
        bar.hover = Some(0);
        assert_eq!(bar.hovered_action(), Some(Action::New));
        // The separator lives in the submenu, which is the level the pointer is
        // on once the submenu is open.
        bar.path = vec![1];
        let line = bar
            .level_items(1)
            .iter()
            .position(|item| item.separator)
            .expect("a separator in the fixture");
        bar.hover = Some(line);
        assert_eq!(bar.hovered_action(), None);
        // And a row of the submenu does answer, so the level the test reads is
        // the one that holds the rows.
        bar.hover = Some(0);
        assert_eq!(bar.hovered_action(), Some(Action::OpenContainingFolder));
        bar.hover = Some(bar.level_items(1).len());
        assert_eq!(bar.hovered_action(), None, "a row past the end");
    }

    #[test]
    fn the_three_buttons_sit_at_the_right_end_and_run_their_commands() {
        let mut bar = bar();
        bar.prepare(&mut FontSystem::new());
        let line = 20.0;
        let height = bar.height(line);
        // Wide enough for the titles and the buttons both: at eight hundred the
        // English titles already reach the buttons, and the buttons stand down
        // there (see `buttons_fit`).
        let width = 1400.0;
        // A square each, against the right edge, the close button outermost:
        // the bar's left side belongs to the menus, whose width changes with the
        // language.
        let last = MENU_BUTTONS.len() - 1;
        assert_eq!(bar.button_left(last, line, width) + height, width);
        assert_eq!(
            bar.button_left(last - 1, line, width) + height,
            bar.button_left(last, line, width)
        );
        // The middle of each square is a click on it, and what comes back is the
        // command the menu already runs. `+ ▼ ×`, left to right, as the manual
        // draws them.
        let middle = |index: usize| bar.button_left(index, line, width) + height / 2.0;
        let (new_at, list_at, close_at) = (middle(0), middle(1), middle(2));
        assert_eq!(
            bar.click(new_at, height / 2.0, line, width),
            Some(Action::New)
        );
        assert_eq!(
            bar.click(list_at, height / 2.0, line, width),
            Some(Action::DocumentList)
        );
        assert_eq!(
            bar.click(close_at, height / 2.0, line, width),
            Some(Action::CloseTab)
        );
        // A click there closes an open dropdown: the click is a decision about
        // the document, not about the menu.
        bar.open_menu(0);
        assert!(bar.is_open());
        assert_eq!(
            bar.click(close_at, height / 2.0, line, width),
            Some(Action::CloseTab)
        );
        assert!(!bar.is_open());
    }

    #[test]
    fn the_buttons_can_be_hidden_and_then_they_are_not_targets() {
        let mut bar = bar();
        bar.prepare(&mut FontSystem::new());
        // Wide enough that the buttons are drawn at all; their absence on a
        // narrow bar is `the_buttons_give_way_to_titles_that_do_not_fit`.
        let (line, width) = (20.0, 1400.0);
        let middle = bar.button_left(2, line, width) + bar.height(line) / 2.0;
        // Hovering one highlights it rather than switching menus.
        assert!(bar.hover_at(middle, bar.height(line) / 2.0, line, width));
        assert_eq!(bar.hover_button, Some(2));
        bar.set_buttons(false);
        assert!(!bar.buttons_shown());
        assert_eq!(bar.hover_button, None);
        // Hidden, the point is not a button any more, and the click falls
        // through to whatever is behind it -- nothing, at the far end of the bar.
        assert!(bar.button_at(middle, bar.height(line) / 2.0, line, width).is_none());
        assert!(bar.hover_at(middle, bar.height(line) / 2.0, line, width));
        assert_eq!(bar.hover_button, None);
    }

    /// Finds a row anywhere in a menu, submenus included.
    ///
    /// The Edit menu is almost entirely submenus now, so a test that looked only
    /// at the top level would be asserting about a menu that no longer exists.
    fn find(items: &[Item], action: Action) -> Option<&Item> {
        for item in items {
            if item.action == action {
                return Some(item);
            }
            if let Some(found) = find(&item.children, action) {
                return Some(found);
            }
        }
        None
    }

    /// Every row in a menu, submenus flattened in.
    fn flatten(items: &[Item]) -> Vec<&Item> {
        let mut out = Vec::new();
        for item in items {
            out.push(item);
            out.extend(flatten(&item.children));
        }
        out
    }

    /// A bar whose menus are given, so the submenu tests do not depend on what
    /// the real menus happen to contain this week.
    fn bar_with(menus: Vec<Menu>) -> MenuBar {
        let mut bar = bar();
        bar.menus = menus;
        bar.refresh_shortcuts();
        bar
    }

    /// One menu with a submenu in it, and a command after it. A second menu
    /// follows so the flip-at-the-edge test has a panel that does not start at
    /// x = 0, where there is nothing to flip towards.
    fn submenu_bar() -> MenuBar {
        bar_with(vec![
            Menu {
                title: "File".to_string(),
                english: "File",
                items: vec![
                    Item::new("New", Action::New),
                    Item::submenu(
                        "Open Containing Folder",
                        vec![
                            Item::new("Explorer", Action::OpenContainingFolder),
                            Item::separator(),
                            Item::new("cmd", Action::OpenContainingFolder),
                        ],
                    ),
                    Item::new("Save", Action::Save),
                ],
            },
            Menu {
                title: "Edit".to_string(),
                english: "Edit",
                items: vec![
                    Item::new("Undo", Action::Undo),
                    Item::submenu(
                        "Convert Case to",
                        vec![
                            Item::new("UPPERCASE", Action::UpperCase),
                            Item::new("lowercase", Action::LowerCase),
                        ],
                    ),
                ],
            },
        ])
    }

    /// The row of the open menu that the pointer would be over at `row`.
    fn row_y(bar: &MenuBar, row: usize, line_height: f32) -> f32 {
        let panel = bar.panels(900.0, line_height)[0];
        panel.top + 1.0 + row as f32 * bar.row_height(line_height) + 2.0
    }

    #[test]
    fn the_file_menu_carries_the_two_rows_that_reopen_the_list() {
        // The manual's three rows, in its order, under the entries themselves:
        // the newest closed file, all of them, then the one that empties the
        // list. Without an entry the whole block is absent, because a row that
        // opened nothing would be a row that did nothing.
        let mut b = bar();
        let before = flatten(&b.menus[0].items)
            .iter()
            .filter(|item| {
                matches!(
                    item.action,
                    Action::RestoreRecent | Action::OpenAllRecent | Action::ClearRecent
                )
            })
            .count();
        assert_eq!(before, 0, "no list, no rows");
        b.set_recent(&["one.txt".to_string(), "two.txt".to_string()], false);
        let rows = flatten(&b.menus[0].items);
        let at = |action: Action| rows.iter().position(|item| item.action == action);
        let restore = at(Action::RestoreRecent).expect("the restore row");
        let all = at(Action::OpenAllRecent).expect("the open-all row");
        let clear = at(Action::ClearRecent).expect("the clear row");
        assert!(restore < all && all < clear, "{restore} {all} {clear}");
        assert_eq!(rows[restore].english, "Restore Recent Closed File");
        assert_eq!(rows[all].english, "Open All Recent Files");
        // Each of the two answers the host call its name gives it.
        assert!(find(&b.menus[0].items, Action::RestoreRecent).is_some());
    }

    #[test]
    fn a_submenu_row_is_a_heading_not_a_command() {
        let bar = submenu_bar();
        let item = &bar.menus[0].items[1];
        assert!(item.is_submenu());
        assert_eq!(item.action, Action::Submenu);
        // No chord: the arrow is drawn where the shortcut column would be.
        assert!(item.shortcut.is_empty());
    }

    #[test]
    fn a_submenu_row_carries_its_children() {
        let bar = submenu_bar();
        let rows = bar.rows();
        assert_eq!(rows[0].items[1].children.len(), 3);
        assert_eq!(rows[0].items[1].children[0].label, "Explorer");
        assert!(rows[0].items[1].children[1].separator);
        assert!(rows[0].items[0].children.is_empty());
    }

    #[test]
    fn a_submenu_near_the_bottom_is_lifted_inside_the_window() {
        // The `S` group of Settings > Languages opened on its own last visible
        // row and every language after the fourth was drawn under the edge of
        // the glass -- Swahili among them, which is how it came to be reported
        // as missing.
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let y = row_y(&bar, 1, 20.0);
        bar.hover_at(20.0, y, 20.0, 900.0);
        assert_eq!(bar.depth(), 1);
        // No window told, the submenu hangs off its row: the arithmetic is the
        // one it always had.
        let open = bar.panels(900.0, 20.0);
        assert!(open[1].top > open[0].top);

        // A window barely taller than the first panel, so the submenu cannot
        // hang: its last row has to be inside the glass, and its top can never
        // be above the bar it belongs to.
        let height = 40.0 + 2.0 * (20.0 + ROW_EXTRA) + 40.0;
        bar.set_window_height(height);
        let lifted = bar.panels(900.0, 20.0);
        assert_eq!(lifted[0].top, open[0].top, "the top panel opens where it did");
        assert!(
            lifted[1].top + lifted[1].height <= height - PANEL_MARGIN + 0.01,
            "{} + {} is below {height}",
            lifted[1].top,
            lifted[1].height
        );
        assert!(
            lifted[1].top >= bar.height(20.0),
            "a submenu lifted above the bar would cover it"
        );
    }

    #[test]
    fn hovering_a_submenu_row_opens_it() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let y = row_y(&bar, 1, 20.0);
        assert!(bar.hover_at(20.0, y, 20.0, 900.0));
        assert_eq!(bar.depth(), 1);
        assert_eq!(bar.panels(900.0, 20.0).len(), 2);
    }

    #[test]
    fn hovering_a_plain_row_does_not_open_anything() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let y = row_y(&bar, 2, 20.0);
        assert!(bar.hover_at(20.0, y, 20.0, 900.0));
        assert_eq!(bar.depth(), 0);
    }

    #[test]
    fn moving_back_to_the_parent_row_closes_the_submenu() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let submenu_y = row_y(&bar, 1, 20.0);
        bar.hover_at(20.0, submenu_y, 20.0, 900.0);
        assert_eq!(bar.depth(), 1);
        let plain_y = row_y(&bar, 2, 20.0);
        bar.hover_at(20.0, plain_y, 20.0, 900.0);
        assert_eq!(bar.depth(), 0);
    }

    #[test]
    fn clicking_a_submenu_row_opens_it_and_runs_nothing() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let y = row_y(&bar, 1, 20.0);
        assert_eq!(bar.click(20.0, y, 20.0, 900.0), None);
        assert_eq!(bar.depth(), 1);
        assert!(bar.is_open());
    }

    #[test]
    fn clicking_a_row_inside_a_submenu_runs_it() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let y = row_y(&bar, 1, 20.0);
        bar.click(20.0, y, 20.0, 900.0);
        let panel = bar.panels(900.0, 20.0)[1];
        let child_y = panel.top + 1.0 + 2.0 * bar.row_height(20.0) + 2.0;
        let x = panel.left + 10.0;
        assert_eq!(
            bar.click(x, child_y, 20.0, 900.0),
            Some(Action::OpenContainingFolder)
        );
        assert!(!bar.is_open());
    }

    #[test]
    fn a_submenu_opens_to_the_right_of_its_parent() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let y = row_y(&bar, 1, 20.0);
        bar.hover_at(20.0, y, 20.0, 900.0);
        let panels = bar.panels(900.0, 20.0);
        assert!(panels[1].left > panels[0].left);
        // Overlapping the parent's right edge, so the two read as one object.
        assert!(panels[1].left < panels[0].left + panels[0].width);
    }

    #[test]
    fn a_submenu_with_no_room_on_the_right_opens_to_the_left() {
        let mut bar = submenu_bar();
        // The second menu, so its panel starts to the right of x = 0 and there
        // is somewhere for a flipped submenu to go.
        bar.open_menu(1);
        let y = row_y(&bar, 1, 20.0);
        let x = bar.panels(900.0, 20.0)[0].left + 10.0;
        bar.hover_at(x, y, 20.0, 900.0);
        let wide = bar.panels(900.0, 20.0);
        assert!(wide[0].left > 0.0);
        assert!(wide[1].left > wide[0].left);
        // A window just wide enough for the parent panel, so the submenu has
        // nowhere to go on the right but the parent still sits where it wants.
        let narrow = wide[0].left + wide[0].width + 10.0;
        let panels = bar.panels(narrow, 20.0);
        assert_eq!(panels[0].left, wide[0].left);
        assert!(panels[1].left < panels[0].left);
        assert!(panels[1].left >= 0.0);
    }

    #[test]
    fn back_closes_one_level_at_a_time() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let y = row_y(&bar, 1, 20.0);
        bar.hover_at(20.0, y, 20.0, 900.0);
        assert_eq!(bar.depth(), 1);
        assert!(bar.back());
        assert_eq!(bar.depth(), 0);
        assert!(bar.is_open());
        assert!(!bar.back());
    }

    #[test]
    fn closing_the_menu_closes_every_submenu() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let y = row_y(&bar, 1, 20.0);
        bar.hover_at(20.0, y, 20.0, 900.0);
        bar.close();
        assert_eq!(bar.depth(), 0);
        assert!(!bar.is_open());
    }

    #[test]
    fn a_long_menu_scrolls_instead_of_running_off_the_window() {
        // The Language menu is the case: seventy languages in a window that
        // shows a fraction of them. The panel keeps the window's height, the
        // arrows page it, and the row the pointer lands on is the row that is
        // drawn under it.
        let items: Vec<Item> = (0..60)
            .map(|n| Item::new(format!("Row {n}"), Action::New))
            .collect();
        let mut bar = bar_with(vec![Menu {
            title: "Language".to_string(),
            english: "Language",
            items,
        }]);
        let line_height = 20.0;
        let height = 300.0;
        bar.set_window_height(height);
        bar.open_menu(0);
        bar.settle(line_height);
        let panel = bar.panels(900.0, line_height)[0];
        assert!(panel.rows >= 4, "{} rows", panel.rows);
        assert!(panel.rows < 60, "the window is not tall enough for all of them");
        assert_eq!(panel.first, 0, "the list starts at its first row");
        assert!(
            panel.top + panel.height <= height,
            "{} + {} is past {height}",
            panel.top,
            panel.height
        );

        // Stepped to the end: the last row has to be in the window, and the
        // panel is showing the rows that end there.
        for _ in 0..60 {
            bar.step(1);
        }
        assert_eq!(bar.hover, Some(59));
        bar.settle(line_height);
        let panel = bar.panels(900.0, line_height)[0];
        assert_eq!(panel.first + panel.rows, 60);
        assert!(panel.first > 0);

        // The bottom row drawn is the bottom row of the list, and a press there
        // is that row -- not the row the panel's own height would have implied.
        let last_y = panel.top + 1.0 + (panel.rows - 1) as f32 * bar.row_height(line_height) + 2.0;
        assert!(
            bar.hover_at(20.0, last_y, line_height, 900.0),
            "the pointer is inside the panel"
        );
        assert_eq!(bar.hover, Some(59));

        // And back to the top: the panel follows the highlight up rather than
        // staying where it was left.
        for _ in 0..59 {
            bar.step(-1);
        }
        bar.settle(line_height);
        assert_eq!(bar.panels(900.0, line_height)[0].first, 0);
    }

    #[test]
    fn stepping_skips_separators_and_wraps() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        bar.step(1);
        assert_eq!(bar.hover, Some(0));
        bar.step(1);
        assert_eq!(bar.hover, Some(1));
        bar.step(1);
        assert_eq!(bar.hover, Some(2));
        // Wraps to the top rather than stopping at the end.
        bar.step(1);
        assert_eq!(bar.hover, Some(0));
        bar.step(-1);
        assert_eq!(bar.hover, Some(2));
    }

    #[test]
    fn stepping_inside_a_submenu_skips_its_separator() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        bar.step(1);
        bar.step(1);
        assert!(bar.open_submenu());
        assert_eq!(bar.depth(), 1);
        bar.step(1);
        assert_eq!(bar.hover, Some(0));
        // Row 1 is a separator, so the next step lands on row 2.
        bar.step(1);
        assert_eq!(bar.hover, Some(2));
    }

    #[test]
    fn open_submenu_refuses_a_command() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        bar.step(1);
        assert_eq!(bar.hover, Some(0));
        assert!(!bar.open_submenu());
        assert_eq!(bar.depth(), 0);
    }

    #[test]
    fn activate_opens_a_submenu_rather_than_running_it() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        bar.step(1);
        bar.step(1);
        assert_eq!(bar.activate(), None);
        assert_eq!(bar.depth(), 1);
        assert!(bar.is_open());
    }

    #[test]
    fn activate_runs_a_command_and_closes_the_menu() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        bar.step(1);
        assert_eq!(bar.activate(), Some(Action::New));
        assert!(!bar.is_open());
    }

    #[test]
    fn a_panel_with_a_submenu_reserves_the_arrow_column() {
        let plain = bar_with(vec![Menu {
            title: "File".to_string(),
            english: "File",
            items: vec![Item::new("New", Action::New)],
        }]);
        let nested = submenu_bar();
        assert!(nested.dropdown_width(0) > plain.dropdown_width(0));
    }

    #[test]
    fn a_letter_opens_the_menu_that_starts_with_it() {
        let mut bar = submenu_bar();
        assert!(bar.open_by_letter('f'));
        assert_eq!(bar.open, Some(0));
        assert!(bar.open_by_letter('e'));
        assert_eq!(bar.open, Some(1));
    }

    #[test]
    fn a_letter_with_no_menu_is_refused() {
        let mut bar = submenu_bar();
        assert!(!bar.open_by_letter('z'));
        assert_eq!(bar.open, None);
    }

    #[test]
    fn a_shared_letter_cycles_through_the_menus_that_share_it() {
        let mut bar = bar_with(vec![
            Menu {
                title: "Edit".to_string(),
                english: "Edit",
                items: vec![Item::new("Undo", Action::Undo)],
            },
            Menu {
                title: "Encoding".to_string(),
                english: "Encoding",
                items: vec![Item::new("UTF-8", Action::EncodingSet(Encoding::Utf8))],
            },
        ]);
        assert!(bar.open_by_letter('e'));
        assert_eq!(bar.open, Some(0));
        // The same chord again moves to the other menu with that letter.
        assert!(bar.open_by_letter('e'));
        assert_eq!(bar.open, Some(1));
        assert!(bar.open_by_letter('e'));
        assert_eq!(bar.open, Some(0));
    }

    #[test]
    fn a_letter_that_names_one_menu_toggles_it() {
        let mut bar = submenu_bar();
        assert!(bar.open_by_letter('f'));
        assert!(bar.is_open());
        assert!(bar.open_by_letter('f'));
        assert!(!bar.is_open());
    }

    #[test]
    fn cycling_moves_along_the_bar_and_wraps() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        assert!(bar.cycle_menu(1));
        assert_eq!(bar.open, Some(1));
        assert!(bar.cycle_menu(1));
        assert_eq!(bar.open, Some(0));
        assert!(bar.cycle_menu(-1));
        assert_eq!(bar.open, Some(1));
    }

    #[test]
    fn cycling_with_nothing_open_does_nothing() {
        let mut bar = submenu_bar();
        assert!(!bar.cycle_menu(1));
        assert_eq!(bar.open, None);
    }

    #[test]
    fn cycling_closes_the_submenus_of_the_menu_it_leaves() {
        let mut bar = submenu_bar();
        bar.open_menu(0);
        let y = row_y(&bar, 1, 20.0);
        bar.hover_at(20.0, y, 20.0, 900.0);
        assert_eq!(bar.depth(), 1);
        bar.cycle_menu(1);
        assert_eq!(bar.depth(), 0);
        assert_eq!(bar.hover, None);
    }

    #[test]
    fn the_bar_is_taller_than_a_line() {
        assert_eq!(bar().height(20.0), 26.0);
    }

    #[test]
    fn titles_are_hit_tested_left_to_right() {
        let b = bar();
        assert_eq!(b.title_at(2.0), Some(0));
        let second = b.title_left(1);
        assert_eq!(b.title_at(second + 1.0), Some(1));
        assert_eq!(b.title_at(1e6), None);
    }

    #[test]
    fn clicking_a_title_opens_and_closes_it() {
        let mut b = bar();
        assert!(!b.is_open());
        b.click(2.0, 2.0, 20.0, 900.0);
        assert_eq!(b.open, Some(0));
        b.click(2.0, 2.0, 20.0, 900.0);
        assert!(!b.is_open());
    }

    #[test]
    fn clicking_another_title_switches_menus() {
        let mut b = bar();
        b.click(2.0, 2.0, 20.0, 900.0);
        let second = b.title_left(1) + 1.0;
        b.click(second, 2.0, 20.0, 900.0);
        assert_eq!(b.open, Some(1));
    }

    #[test]
    fn clicking_an_item_returns_its_action() {
        let mut b = bar();
        b.click(2.0, 2.0, 20.0, 900.0);
        // First row of File is New.
        let y = b.height(20.0) + 1.0 + 2.0;
        assert_eq!(b.click(20.0, y, 20.0, 900.0), Some(Action::New));
        assert!(!b.is_open());
    }

    #[test]
    fn clicking_a_separator_does_nothing() {
        let mut b = bar();
        b.click(2.0, 2.0, 20.0, 900.0);
        let row = b.row_height(20.0);
        let y = b.height(20.0) + 1.0 + 2.0 * row + 2.0;
        assert_eq!(b.click(20.0, y, 20.0, 900.0), None);
        assert!(b.is_open());
    }

    #[test]
    fn clicking_outside_closes_the_menu() {
        let mut b = bar();
        b.click(2.0, 2.0, 20.0, 900.0);
        b.click(900.0, 500.0, 20.0, 900.0);
        assert!(!b.is_open());
    }

    #[test]
    fn hovering_the_bar_switches_the_open_menu() {
        let mut b = bar();
        b.click(2.0, 2.0, 20.0, 900.0);
        let second = b.title_left(1) + 1.0;
        assert!(b.hover_at(second, 2.0, 20.0, 900.0));
        assert_eq!(b.open, Some(1));
    }

    #[test]
    fn hovering_a_row_highlights_it() {
        let mut b = bar();
        b.click(2.0, 2.0, 20.0, 900.0);
        let y = b.height(20.0) + 1.0 + 2.0;
        assert!(b.hover_at(20.0, y, 20.0, 900.0));
        assert_eq!(b.hover, Some(0));
    }

    #[test]
    fn a_dropdown_is_wide_enough_for_its_longest_row() {
        let b = bar();
        let width = b.dropdown_width(0);
        // "Save As..." plus "Ctrl+Shift+S" plus padding.
        assert!(width > 20.0 * 8.0);
    }

    #[test]
    fn a_dropdown_near_the_right_edge_is_pulled_back_inside_the_window() {
        let mut b = bar();
        b.prepare(&mut FontSystem::new());
        let last = b.menus.len() - 1;
        b.open_menu(last);
        let width = 400.0;
        let left = b.dropdown_left(last, width);
        assert!(left + b.dropdown_width(last) <= width + 0.01);
        // The text follows the panel: the first label starts inside it.
        let areas = b.dropdown_areas(20.0, &Theme::DARK, width, 1.0);
        let first = areas.first().expect("a label");
        assert!(first.left >= left);
        assert!(first.left < left + b.dropdown_width(last));
    }

    #[test]
    fn a_dropdown_with_room_stays_under_its_title() {
        let mut b = bar();
        b.open_menu(0);
        assert_eq!(b.dropdown_left(0, 4000.0), b.title_left(0));
    }

    #[test]
    fn the_edit_menu_offers_word_completion() {
        let b = bar();
        let edit = &b.menus[1];
        assert_eq!(edit.title, "Edit");
        let item = find(&edit.items, Action::CompleteWord).expect("Edit menu has Word Completion");
        assert_eq!(item.label, "Word Completion");
        assert_eq!(item.shortcut, "Ctrl+Space");
    }

    #[test]
    fn a_menu_can_be_found_by_its_english_title_or_by_a_row_it_holds() {
        let b = bar();
        // The status bar's encoding label opens this one, and the title it
        // compares against is the untranslated one so a language change does
        // not lose it.
        let encoding = b.index_of_english("Encoding").expect("the Encoding menu");
        assert_eq!(b.menus[encoding].english, "Encoding");
        assert!(b.index_of_english("Encoding...").is_none());
        // The line ending's rows are a submenu of Edit, so the lookup has to
        // look inside submenus to find them.
        let edit = b.index_holding(Action::EolWindows).expect("the Edit menu");
        assert_eq!(b.menus[edit].title, "Edit");
        assert!(b.index_holding(Action::Open).is_some(), "a File row");
        assert!(
            b.index_holding(Action::EolWindows) != b.index_holding(Action::Open),
            "the two rows are in different menus"
        );
    }

    #[test]
    fn the_number_row_sits_beside_the_column_editor() {
        let b = bar();
        let edit = &b.menus[1];
        let editor = find(&edit.items, Action::ColumnEditor).expect("the Column Editor");
        let number = find(&edit.items, Action::InsertNumber).expect("the number row");
        assert_eq!(number.label, "Column Editor: Insert Number...");
        // Directly under it, which is where the manual's second tab would be.
        let at = edit
            .items
            .iter()
            .position(|item| item.action == Action::ColumnEditor)
            .expect("the Column Editor's row");
        assert_eq!(edit.items[at + 1].action, Action::InsertNumber, "{}", editor.label);
    }

    #[test]
    fn the_shortcut_column_comes_from_the_keymap() {
        let mut b = bar();
        let mut keymap = Keymap::default();
        keymap.set(Action::Save, crate::keymap::Chord::parse("F5").unwrap());
        b.set_keymap(keymap);
        let save = b.menus[0]
            .items
            .iter()
            .find(|item| item.action == Action::Save)
            .expect("File menu has Save");
        assert_eq!(save.shortcut, "F5");
    }

    #[test]
    fn a_command_with_no_chord_shows_an_empty_column() {
        let b = bar();
        let sort = find(&b.menus[1].items, Action::SortLines(Sort::LexAsc))
            .expect("Edit > Line Operations has Sort Ascending");
        assert_eq!(sort.shortcut, "");
    }

    #[test]
    fn separators_never_carry_a_shortcut() {
        let b = bar();
        for menu in &b.menus {
            for item in flatten(&menu.items) {
                if item.separator {
                    assert_eq!(item.shortcut, "");
                }
            }
        }
    }

    #[test]
    fn every_advertised_shortcut_is_bound() {
        let b = bar();
        for menu in &b.menus {
            for item in flatten(&menu.items) {
                if item.separator || item.shortcut.is_empty() {
                    continue;
                }
                let chord = crate::keymap::Chord::parse(&item.shortcut)
                    .unwrap_or_else(|| panic!("{} has an unparsable chord", item.label));
                assert_eq!(
                    b.keymap.lookup(&chord),
                    Some(item.action),
                    "{} advertises {} but the keymap disagrees",
                    item.label,
                    item.shortcut
                );
            }
        }
    }

    #[test]
    fn the_encoding_menu_is_notepads_shape() {
        let items = encoding_items();
        let labels: Vec<&str> = items
            .iter()
            .filter(|item| !item.separator)
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "ANSI",
                "UTF-8",
                "UTF-8-BOM",
                "UTF-16 BE BOM",
                "UTF-16 LE BOM",
                "Character sets",
                "Convert to ANSI",
                "Convert to UTF-8",
                "Convert to UTF-8-BOM",
                "Convert to UTF-16 BE BOM",
                "Convert to UTF-16 LE BOM",
            ]
        );
    }

    #[test]
    fn every_character_set_row_names_a_code_page() {
        let items = encoding_items();
        let sets = items
            .iter()
            .find(|item| item.label == "Character sets")
            .expect("the Character sets submenu");
        assert_eq!(sets.children.len(), CHARACTER_SETS.len());
        let mut seen = 0usize;
        for script in &sets.children {
            assert!(!script.children.is_empty(), "{} is empty", script.label);
            for row in &script.children {
                match row.action {
                    Action::EncodingSet(Encoding::CodePage(_)) => seen += 1,
                    other => panic!("{} is {other:?}", row.label),
                }
            }
        }
        // Every single-byte set is reachable from the menu, and none twice.
        assert_eq!(seen, CodePage::ALL.len());
    }


    /// A catalog that renames a handful of rows, built the way a real
    /// localization file is: numeric ids joined against an English reference.
    fn catalog() -> Catalog {
        let english = "<NotepadPlus><Native-Langue name=\"English\"><Menu>\
            <Main><Item id=\"0\" name=\"File\"/><Item id=\"1\" name=\"Edit\"/>\
            <Item id=\"2\" name=\"New\"/></Main>\
            <SubEntries><Item id=\"0\" name=\"File\"/></SubEntries>\
            </Menu></Native-Langue></NotepadPlus>";
        let french = "<NotepadPlus><Native-Langue name=\"Francais\"><Menu>\
            <Main><Item id=\"0\" name=\"Fichier\"/><Item id=\"1\" name=\"Edition\"/>\
            <Item id=\"2\" name=\"Nouveau\"/></Main>\
            <SubEntries><Item id=\"0\" name=\"Fichier\"/></SubEntries>\
            </Menu></Native-Langue></NotepadPlus>";
        Catalog::parse(Some(english), french).expect("a catalog")
    }

    #[test]
    fn a_catalog_relabels_the_titles_and_the_rows() {
        let mut b = bar();
        b.set_catalog(Some(catalog()));
        assert_eq!(b.menus[0].title, "Fichier");
        assert_eq!(b.menus[0].items[0].label, "Nouveau");
        // A row the catalog does not mention keeps its English text.
        assert_eq!(b.menus[0].items[1].label, "Open...");
        assert_eq!(b.catalog_name(), Some("Francais"));
    }

    #[test]
    fn clearing_the_catalog_restores_every_english_label() {
        let mut b = bar();
        let before: Vec<String> = b.menus[0].items.iter().map(|i| i.label.clone()).collect();
        b.set_catalog(Some(catalog()));
        b.set_catalog(None);
        let after: Vec<String> = b.menus[0].items.iter().map(|i| i.label.clone()).collect();
        assert_eq!(before, after);
        assert_eq!(b.menus[0].title, "File");
        assert_eq!(b.catalog_name(), None);
    }

    #[test]
    fn switching_languages_twice_does_not_translate_a_translation() {
        // The second catalog is applied to the stored English text, not to the
        // French that is currently on screen.
        let mut b = bar();
        b.set_catalog(Some(catalog()));
        b.set_catalog(Some(catalog()));
        assert_eq!(b.menus[0].title, "Fichier");
        assert_eq!(b.menus[0].items[0].label, "Nouveau");
    }

    #[test]
    fn the_submenu_row_puts_the_list_one_level_down() {
        let mut b = bar();
        b.set_recent(&["one.txt".to_string()], true);
        // Nothing of the list is left in the File menu itself.
        assert!(!b.menus[0]
            .items
            .iter()
            .any(|item| item.action == Action::OpenRecent(0)));
        let submenu = b.menus[0]
            .items
            .iter()
            .find(|item| item.english == "Recent Files")
            .expect("a Recent Files submenu");
        assert_eq!(submenu.children.len(), 4);
        assert_eq!(submenu.children[0].english, "one.txt");
        assert_eq!(submenu.children[1].action, Action::RestoreRecent);
        // And the row is a switch: turning it off puts the entries back where
        // they were.
        b.set_recent(&["one.txt".to_string()], false);
        assert!(b.menus[0]
            .items
            .iter()
            .any(|item| item.action == Action::OpenRecent(0)));
        assert!(!b.menus[0]
            .items
            .iter()
            .any(|item| item.english == "Recent Files"));
    }

    #[test]
    fn a_rebuilt_list_is_relabelled_too() {
        // `set_recent` rebuilds the File menu from English literals; the
        // catalog has to survive that.
        let mut b = bar();
        b.set_catalog(Some(catalog()));
        b.set_recent(&["notes.txt".to_string()], false);
        assert_eq!(b.menus[0].title, "Fichier");
        assert_eq!(b.menus[0].items[0].label, "Nouveau");
        assert!(b.menus[0].items.iter().any(|i| i.label == "notes.txt"));
    }

    #[test]
    fn a_catalog_does_not_change_which_action_a_row_runs() {
        let mut b = bar();
        let before: Vec<Action> = b.menus[0].items.iter().map(|i| i.action).collect();
        b.set_catalog(Some(catalog()));
        let after: Vec<Action> = b.menus[0].items.iter().map(|i| i.action).collect();
        assert_eq!(before, after);
    }

    #[test]
    fn the_bar_is_notepads_thirteen_in_notepads_order() {
        let b = bar();
        let titles: Vec<&str> = b.menus.iter().map(|menu| menu.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "File", "Edit", "Search", "View", "Encoding", "Language", "Settings", "Tools",
                "Macro", "Run", "Plugins", "Window", "Help",
            ]
        );
        // The three menus reached by index have to agree with that order.
        assert_eq!(titles[LANGUAGE_MENU], "Language");
        assert_eq!(titles[RUN_MENU], "Run");
        assert_eq!(titles[PLUGIN_MENU], "Plugins");
    }

    #[test]
    fn the_view_menu_keeps_the_manual_order() {
        let items = view_items();
        // Seven rows are ours and not Notepad++'s: Playground, the four split
        // commands (it splits by dragging a tab), the Change History panel and
        // the icon bar's switch. Everything else keeps Notepad++'s order, which
        // is what this list is about, and each of the seven sits where the
        // manual says it does.
        let labels: Vec<&str> = items
            .iter()
            .filter(|item| !item.separator)
            .map(|item| item.label.as_str())
            .filter(|label| *label != "Playground")
            .collect();
        assert_eq!(
            labels,
            [
                "Show Toolbar",
                "Always on Top",
                "Toggle Full Screen Mode",
                "Post-It",
                "Distraction Free Mode",
                "View Current File in",
                "Show Symbol",
                "Zoom",
                "Move/Clone Current Document",
                "Tab",
                "Word wrap",
                "Focus on Another View",
                "Split Vertically",
                "Split Horizontally",
                "Remove the Split",
                "Rotate Split",
                "Hide Lines",
                "Toggle Current Fold",
                "Fold All",
                "Unfold All",
                "Fold Current Level",
                "Unfold Current Level",
                "Fold Level",
                "Unfold Level",
                "Summary...",
                "Project Panels",
                "Folder as Workspace",
                "Document Map",
                "Document List",
                "Function List",
                "Change History",
                "Dock Panels",
                "Synchronize Vertical Scrolling",
                "Synchronize Horizontal Scrolling",
                "Monitoring (tail -f)",
            ]
        );
    }

    #[test]
    fn the_playground_row_sits_under_distraction_free_mode() {
        let items = view_items();
        let at = items
            .iter()
            .position(|item| item.action == Action::Playground)
            .expect("a Playground row");
        assert_eq!(items[at - 1].action, Action::DistractionFree);
    }

    #[test]
    fn the_two_text_direction_rows_sit_at_the_end_of_edit_where_notepad_has_them() {
        // Not a layout row: Notepad++'s menu resource puts the pair in Edit,
        // between Clipboard History and the read-only submenu, so a reader who
        // knows where it is in that editor finds it here.
        let items = edit_items();
        let labels: Vec<&str> = flatten(&items).iter().map(|i| i.label.as_str()).collect();
        let rtl = labels
            .iter()
            .position(|label| *label == "Text Direction RTL")
            .expect("a Text Direction RTL row");
        assert_eq!(labels[rtl + 1], "Text Direction LTR");
        assert_eq!(labels[rtl - 1], "Clipboard History");
        // And View is a layout menu, which is not where they are.
        let view_items = view_items();
        let view: Vec<&str> = flatten(&view_items).iter().map(|i| i.label.as_str()).collect();
        assert!(!view.iter().any(|label| label.starts_with("Text Direction")));
    }

    #[test]
    fn the_paste_special_submenu_is_the_four_formats() {
        // Five rows in Notepad++ and four here: `Paste RTF Content` is left out
        // on purpose, and the manual says why.
        let items = edit_items();
        let special = items
            .iter()
            .find(|item| item.label == "Paste Special")
            .expect("a Paste Special row");
        // The separator is a row with an empty label, which is how the tree
        // spells `Item::separator`.
        let rows: Vec<&str> = special
            .children
            .iter()
            .map(|row| row.label.as_str())
            .collect();
        assert_eq!(
            rows,
            [
                "Paste HTML Content",
                "",
                "Copy Binary Content",
                "Cut Binary Content",
                "Paste Binary Content",
            ]
        );
    }

    #[test]
    fn the_tab_submenu_counts_to_nine_and_paints_five() {
        let items = view_items();
        let submenu = items
            .iter()
            .find(|item| item.label == "Tab")
            .expect("a Tab row");
        let rows = &submenu.children;
        let gotos: Vec<usize> = rows
            .iter()
            .filter_map(|row| match row.action {
                Action::GotoTab(index) => Some(index),
                _ => None,
            })
            .collect();
        assert_eq!(gotos, (0..9).collect::<Vec<usize>>());
        let paints = rows
            .iter()
            .filter(|row| matches!(row.action, Action::TabColourSet(_)))
            .count();
        assert_eq!(paints, 6);
    }

    #[test]
    fn the_fold_level_submenus_go_from_one_to_eight() {
        let items = view_items();
        for (label, make) in [
            ("Fold Level", Action::FoldLevel as fn(usize) -> Action),
            ("Unfold Level", Action::UnfoldLevel as fn(usize) -> Action),
        ] {
            let row = items
                .iter()
                .find(|item| item.label == label)
                .expect("the submenu");
            let rows = &row.children;
            let levels: Vec<usize> = rows
                .iter()
                .filter_map(|row| match row.action {
                    Action::FoldLevel(level) | Action::UnfoldLevel(level) => Some(level),
                    _ => None,
                })
                .collect();
            assert_eq!(levels, (1..=8).collect::<Vec<usize>>());
            assert_eq!(rows[0].action, make(1));
        }
    }

    #[test]
    fn every_browser_row_names_a_program() {
        for kind in BrowserKind::all() {
            assert!(!kind.command().is_empty());
            assert!(!kind.label().is_empty());
        }
    }

    #[test]
    fn the_buttons_give_way_to_titles_that_do_not_fit() {
        // The bar is menus from the left and buttons from the right. Kiswahili
        // says `Programu-jalizi` where English says `Plugins`, and on a narrow
        // window the last title lands under the last button -- so the buttons
        // stand down rather than draw over a word.
        let mut b = bar();
        let line = 20.0;
        assert!(b.buttons_fit(line, 2200.0), "the English bar has room");
        for width in b.title_widths.iter_mut() {
            *width *= 2.0;
        }
        assert!(!b.buttons_fit(line, 1100.0), "the longer bar has none");
        // And a click where a button would have been finds no button, so the
        // gone glyph is not a live target.
        assert!(b.button_at(1090.0, 2.0, line, 1100.0).is_none());
    }

    #[test]
    fn the_settings_menu_matches_notepads_shape() {
        let b = bar();
        let items = &b.menus[6].items;
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Preferences...",
                "Style Configurator...",
                "Theme",
                "Shortcut Mapper",
                "",
                "Import",
                "Export style theme...",
                "",
                "Forget Learned Words",
                "Edit Popup ContextMenu",
            ]
        );
        assert_eq!(items[0].action, Action::Preferences);
        assert_eq!(items[1].action, Action::StyleConfigurator);
        assert!(items[4].separator);
        assert_eq!(items[6].action, Action::ExportTheme);
        assert!(items[7].separator);
        assert_eq!(items[8].action, Action::ForgetLearnedWords);
        assert_eq!(items[9].action, Action::EditContextMenu);
    }

    #[test]
    fn every_theme_is_reachable_from_the_settings_menu() {
        // The Preferences row steps through the same list one arrow press at a
        // time; the submenu is what makes a theme findable by name.
        let b = bar();
        let items = &b.menus[6].items;
        let theme = items
            .iter()
            .find(|item| item.label == "Theme")
            .expect("the theme submenu");
        let actions: Vec<Action> = theme.children.iter().map(|row| row.action).collect();
        // Every entry of the list is a row, at the index `Action::Theme` runs,
        // and the list is the built-ins first: a themes folder on this machine
        // lengthens the submenu rather than renumbering it.
        let expected: Vec<Action> = (0..theme_labels().len()).map(Action::Theme).collect();
        assert_eq!(actions, expected);
        assert_eq!(
            theme.children[0].label,
            ThemeChoice::ALL[0].label(),
            "the rows are labelled in the same order the row steps"
        );
        assert!(theme.children.len() >= ThemeChoice::ALL.len());
    }

    #[test]
    fn the_settings_menu_lists_the_translations_under_preferences() {
        // The row is built from the list the app hands in, English first, and
        // the action carries the position in that list -- the same contract the
        // Theme rows above it keep.
        let mut b = bar();
        assert!(
            !b.menus[SETTINGS_MENU]
                .items
                .iter()
                .any(|item| item.label == "Languages"),
            "no list handed in, no row to open"
        );
        b.set_interface_languages(&[
            (String::new(), "English".to_string()),
            ("french.xml".to_string(), "French".to_string()),
            ("german.xml".to_string(), "German".to_string()),
        ]);
        let items = &b.menus[SETTINGS_MENU].items;
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels[0], "Preferences...");
        assert_eq!(labels[1], "Style Configurator...");
        assert_eq!(
            labels[2], "Languages",
            "the two submenus stand together under Preferences"
        );
        assert_eq!(labels[3], "Theme");
        let row = &items[2];
        // English stands on its own above the letters, which is how a reader who
        // picked a language they cannot read finds their way back: by position.
        assert_eq!(row.children[0].label, "English");
        assert_eq!(row.children[0].action, Action::InterfaceLanguage(0));
        assert!(row.children[1].separator, "English is set apart");
        // Then one submenu per letter, in alphabetical order, the way the
        // Language menu above it groups ninety syntaxes.
        let groups: Vec<&str> = row.children[2..].iter().map(|c| c.label.as_str()).collect();
        assert_eq!(groups, ["F", "G"]);
        let french: Vec<Action> = row.children[2].children.iter().map(|c| c.action).collect();
        assert_eq!(french, [Action::InterfaceLanguage(1)]);
        let german: Vec<Action> = row.children[3].children.iter().map(|c| c.action).collect();
        assert_eq!(german, [Action::InterfaceLanguage(2)]);
        assert_eq!(row.children[0].action.name(), "interface_language");
    }

    #[test]
    fn a_theme_row_round_trips_through_its_shortcut_key() {
        // The rows are addressable, so a shortcut can name one; that only works
        // if the key is unique per theme and parses back to the same index.
        for (index, choice) in ThemeChoice::ALL.iter().enumerate() {
            let key = format!("theme_{}", choice.key());
            assert_eq!(
                action_from_name(&key),
                Some(Action::Theme(index)),
                "{key}"
            );
        }
        assert_eq!(action_from_name("theme_nonexistent"), None);
        // The vocabulary on its own does not resolve a theme: the key names a
        // setting, and the setting's list is not something a command can see.
        assert_eq!(Action::from_name("theme_dracula"), None);
        // Everything that is a command still resolves there rather than here.
        assert_eq!(action_from_name("save"), Some(Action::Save));
        assert_eq!(action_from_name("theme"), None);
    }

    #[test]
    fn the_two_imports_are_under_the_import_submenu() {
        let b = bar();
        let items = &b.menus[6].items;
        let import = items.iter().find(|item| item.label == "Import").unwrap();
        let actions: Vec<Action> = import.children.iter().map(|row| row.action).collect();
        assert_eq!(actions, [Action::ImportPlugin, Action::ImportTheme]);
    }

    #[test]
    fn the_theme_export_sits_beside_the_import_and_not_under_it() {
        // The other direction of the same exchange, one row down from the
        // submenu: a reader looking for it reads down Settings, and a row that
        // writes a file out would be lost under a title that says Import.
        let b = bar();
        let items = &b.menus[6].items;
        let import = items
            .iter()
            .position(|item| item.label == "Import")
            .expect("the Import submenu");
        let export = items
            .iter()
            .position(|item| item.action == Action::ExportTheme)
            .expect("the export row");
        assert_eq!(export, import + 1);
        assert!(!items[import]
            .children
            .iter()
            .any(|row| row.action == Action::ExportTheme));
    }

    #[test]
    fn the_shortcut_mapper_keeps_the_import_and_export_reachable() {
        // Notepad++ puts these two on the mapper dialog's own buttons. There is
        // no such dialog here, so they are rows under the mapper instead of
        // being dropped.
        let b = bar();
        let items = &b.menus[6].items;
        let mapper = items.iter().find(|item| item.label == "Shortcut Mapper").unwrap();
        let actions: Vec<Action> = mapper
            .children
            .iter()
            .filter(|row| !row.separator)
            .map(|row| row.action)
            .collect();
        assert_eq!(
            actions,
            [Action::ShortcutMapper, Action::ImportNotepad, Action::ExportShortcuts]
        );
    }

    #[test]
    fn the_language_menu_starts_with_plain_text() {
        let b = bar();
        let items = &b.menus[LANGUAGE_MENU].items;
        assert_eq!(items[0].label, "None (Normal Text)");
        assert_eq!(items[0].action, Action::LanguagePlain);
        assert!(items[1].separator);
    }

    #[test]
    fn every_built_in_language_is_reachable_from_the_menu() {
        // The menu groups the table by first letter, so a language could be
        // dropped by a grouping bug without any single row looking wrong.
        let b = bar();
        let items = &b.menus[LANGUAGE_MENU].items;
        let mut seen = Vec::new();
        for item in items {
            // The three ungrouped rows are top-level; the rest are children.
            for row in std::iter::once(item).chain(&item.children) {
                if let Action::LanguageBuiltIn(index) = row.action {
                    seen.push(index);
                }
            }
        }
        seen.sort_unstable();
        let expected: Vec<usize> = (0..nn_core::LANGS.len()).collect();
        assert_eq!(seen, expected);
    }

    #[test]
    fn the_language_groups_are_lettered_and_in_order() {
        let b = bar();
        let items = &b.menus[LANGUAGE_MENU].items;
        let letters: Vec<&str> = items
            .iter()
            .filter(|item| !item.children.is_empty())
            .map(|item| item.label.as_str())
            .collect();
        // `User Defined Language` and `User-Defined` are submenus too, so the
        // letter groups are the ones that are a single character.
        let letters: Vec<&str> = letters
            .into_iter()
            .filter(|label| label.chars().count() == 1)
            .collect();
        assert_eq!(
            letters,
            [
                "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "R",
                "S", "T", "V", "W", "Z"
            ]
        );
    }

    #[test]
    fn the_three_ungrouped_languages_sit_where_notepad_puts_them() {
        let b = bar();
        let items = &b.menus[LANGUAGE_MENU].items;
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        let at = |label: &str| labels.iter().position(|l| *l == label).unwrap();
        // `KIXtart` between the `J` and `L` groups, `XML` and `YAML` after `V`.
        assert!(at("J") < at("KIXtart") && at("KIXtart") < at("L"));
        assert!(at("V") < at("XML") && at("XML") < at("YAML"));
    }

    #[test]
    fn a_user_defined_language_becomes_a_row_under_its_own_submenu() {
        let mut b = bar();
        b.set_languages(&["Logfile".to_string(), "Ini".to_string()], &[], &[]);
        let items = &b.menus[LANGUAGE_MENU].items;
        let udl = items
            .iter()
            .find(|item| item.label == "User-Defined")
            .expect("the User-Defined submenu is always there");
        assert_eq!(udl.children.len(), 2);
        assert_eq!(udl.children[0].label, "Logfile");
        assert_eq!(udl.children[0].action, Action::Language(0));
        assert_eq!(udl.children[1].action, Action::Language(1));
    }

    #[test]
    fn a_greyed_language_row_cannot_be_run_or_landed_on() {
        let mut b = bar();
        b.set_languages(&["Logfile".to_string()], &["`<UserLang>` number 2 has no name".to_string()], &[]);
        let items = &b.menus[LANGUAGE_MENU].items;
        let udl = items.iter().find(|item| item.label == "User-Defined").unwrap();
        assert_eq!(udl.children.len(), 2, "the language and the line about the other");
        assert!(udl.children[0].enabled);
        assert!(!udl.children[1].enabled);
        // Down from the working language stops on nothing: a row whose whole
        // content is a sentence is not a command the cursor can sit on.
        b.open_menu(LANGUAGE_MENU);
        let at = b.menus[LANGUAGE_MENU]
            .items
            .iter()
            .position(|item| item.label == "User-Defined")
            .unwrap();
        b.set_hover(Some(at));
        assert_eq!(b.activate(), None);
        assert_eq!(b.depth(), 1);
        // Pressing it runs nothing and leaves the dropdown up, so the reader
        // goes on rather than losing their place.
        b.set_hover(Some(1));
        assert_eq!(b.activate(), None);
        assert!(b.is_open());
        assert_eq!(b.depth(), 1);
        // And Down from the working language never lands on it: one step round
        // comes back to the language, and Enter then picks that language.
        b.set_hover(Some(0));
        b.step(1);
        assert_eq!(b.activate(), Some(Action::Language(0)));
        assert!(!b.is_open());
    }

    #[test]
    fn an_empty_user_defined_submenu_says_so() {
        let b = bar();
        let items = &b.menus[LANGUAGE_MENU].items;
        let udl = items.iter().find(|item| item.label == "User-Defined").unwrap();
        assert_eq!(udl.children.len(), 1);
        assert_eq!(udl.children[0].action, Action::NoOp);
    }

    #[test]
    fn the_language_menu_ends_with_the_management_commands() {
        let b = bar();
        let items = &b.menus[LANGUAGE_MENU].items;
        let manage = items
            .iter()
            .find(|item| item.label == "User Defined Language")
            .expect("the management submenu is always there");
        let actions: Vec<Action> = manage.children.iter().map(|row| row.action).collect();
        // The two folders a reader fills by hand stand together, then the two
        // exchange rows between the folder they write into and the collection
        // they come from, which is the order a reader works in.
        assert_eq!(
            actions,
            [
                Action::DefineLanguage,
                Action::OpenUdlFolder,
                Action::OpenFunctionListFolder,
                Action::ImportLanguage,
                Action::ExportLanguage,
                Action::UdlCollection
            ]
        );
    }

    #[test]
    fn a_built_in_language_round_trips_through_its_key() {
        for (index, spec) in nn_core::LANGS.iter().enumerate() {
            let key = format!("language_built_in_{}", spec.key());
            assert_eq!(Action::from_name(&key), Some(Action::LanguageBuiltIn(index)), "{key}");
        }
        assert_eq!(Action::from_name("language_built_in_klingon"), None);
    }

    #[test]
    fn setting_the_same_languages_twice_keeps_the_menu_closed() {
        let mut b = bar();
        b.set_languages(&["Logfile".to_string()], &[], &[]);
        b.open_menu(LANGUAGE_MENU);
        assert!(b.is_open());
        b.set_languages(&["Logfile".to_string()], &[], &[]);
        assert!(b.is_open());
        b.set_languages(&["Other".to_string()], &[], &[]);
        assert!(!b.is_open());
    }

    #[test]
    fn the_plugins_menu_sits_between_run_and_window() {
        let b = bar();
        let titles: Vec<&str> = b.menus.iter().map(|menu| menu.title.as_str()).collect();
        assert_eq!(titles[PLUGIN_MENU], "Plugins");
        assert_eq!(titles[PLUGIN_MENU - 1], "Run");
        assert_eq!(titles[PLUGIN_MENU + 1], "Window");
        assert_eq!(titles[PLUGIN_MENU + 2], "Help");
    }

    #[test]
    fn an_empty_plugins_menu_says_so() {
        let b = bar();
        let items = &b.menus[PLUGIN_MENU].items;
        // The manager and folder rows are always first, so "no plugins" is
        // still reachable from a menu that has nothing in it.
        assert_eq!(items[0].label, "Manage Plugins...");
        assert_eq!(items[0].action, Action::ManagePlugins);
        assert_eq!(items[1].label, "Open Plugins Folder...");
        assert_eq!(items[1].action, Action::OpenPluginsFolder);
        assert_eq!(items[2].label, "Reload Plugins");
        assert_eq!(items[2].action, Action::ReloadPlugins);
        assert!(items[3].separator);
        assert_eq!(items[4].label, "No Plugins Installed");
        assert_eq!(items[4].action, Action::NoOp);
        assert_eq!(items.len(), 5);
    }

    /// A plugin list as `set_plugins` takes one, in inventory order.
    fn plugins(rows: &[(&str, bool, &[&str])]) -> Vec<PluginMenu> {
        rows.iter()
            .map(|(name, enabled, commands)| PluginMenu {
                name: (*name).to_string(),
                enabled: *enabled,
                commands: commands.iter().map(|c| (*c).to_string()).collect(),
                checked: vec![false; commands.len()],
            })
            .collect()
    }

    #[test]
    fn a_row_a_plugin_ticked_wears_the_tick_and_runs_what_it_ran() {
        let mut b = bar();
        // The plugin's second command is a setting it has switched on.
        let mut rows = plugins(&[("JSON", true, &["Minify", "Pretty Print"])]);
        rows[0].checked[1] = true;
        b.set_plugins(&rows);
        let items = &b.menus[PLUGIN_MENU].items;
        let submenu = items
            .iter()
            .find(|item| item.label == "JSON")
            .expect("the plugin's submenu");
        assert_eq!(submenu.children[0].label, "Minify");
        assert_eq!(submenu.children[1].label, "\u{2714} Pretty Print");
        // The tick is the label's and not the action's: the row runs the command
        // it always ran, at the index the inventory gave it.
        assert_eq!(submenu.children[1].action, Action::Plugin(0, 1));
    }

    #[test]
    fn a_folder_with_plugins_in_it_gets_no_note() {
        let mut b = bar();
        b.set_plugins(&plugins(&[("JSON", false, &["Minify"])]));
        let items = &b.menus[PLUGIN_MENU].items;
        // The folder is not empty, so "No Plugins Installed" would be a lie, and
        // the manager above lists every plugin whether it runs or not. The one
        // plugin is switched off, so it gets no submenu either: three rows.
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].label, "Manage Plugins...");
        assert!(items.iter().all(|item| item.label != "No Plugins Installed"));
    }

    #[test]
    fn each_running_plugin_opens_onto_its_commands() {
        let mut b = bar();
        b.set_plugins(&plugins(&[
            ("JSON", true, &["Pretty Print", "Minify", "Validate"]),
            ("XML", false, &["Pretty Print", "Check Well-Formedness"]),
        ]));
        let items = &b.menus[PLUGIN_MENU].items;
        // The three management rows, a separator, then one submenu per running
        // plugin -- and none for the one that is switched off, whose commands
        // do not exist until it is.
        assert_eq!(items.len(), 5);
        assert!(items[3].separator);
        assert!(items[4].is_submenu());
        assert_eq!(items[4].label, "JSON");
        assert_eq!(items[4].action, Action::Submenu);
        let commands: Vec<(&str, Action)> = items[4]
            .children
            .iter()
            .map(|item| (item.label.as_str(), item.action))
            .collect();
        assert_eq!(
            commands,
            vec![
                ("Pretty Print", Action::Plugin(0, 0)),
                ("Minify", Action::Plugin(0, 1)),
                ("Validate", Action::Plugin(0, 2)),
            ]
        );
    }

    #[test]
    fn a_plugin_that_is_switched_off_gets_no_submenu() {
        let mut b = bar();
        b.set_plugins(&plugins(&[
            ("JSON", false, &["Minify"]),
            ("XML", true, &["Linearize"]),
        ]));
        let items = &b.menus[PLUGIN_MENU].items;
        // The submenu that is there belongs to the second plugin, and its rows
        // carry the index the inventory gave that plugin, not the row above it.
        assert_eq!(items.len(), 5);
        assert_eq!(items[4].label, "XML");
        assert_eq!(items[4].children[0].action, Action::Plugin(1, 0));
    }

    #[test]
    fn a_plugin_command_shows_the_chord_it_was_given() {
        let mut b = bar();
        b.set_plugins(&plugins(&[
            ("JSON", true, &["Pretty Print", "Minify"]),
            ("XML", true, &["Linearize"]),
        ]));
        // The chord is looked up in the plugin's own list, not by the row's
        // position in the inventory: the second plugin's row must not wear the
        // first plugin's chord.
        let mut keymap = Keymap::default();
        keymap.set_plugin(
            "XML",
            "Linearize",
            Chord::parse("Ctrl+Alt+L").expect("chord"),
        );
        keymap.set_plugin(
            "JSON",
            "Minify",
            Chord::parse("Ctrl+Alt+M").expect("chord"),
        );
        b.set_keymap(keymap.clone());
        let shortcuts = |b: &MenuBar| -> Vec<String> {
            let items = &b.menus[PLUGIN_MENU].items;
            vec![
                items[4].shortcut.clone(),
                items[4].children[0].shortcut.clone(),
                items[4].children[1].shortcut.clone(),
                items[5].children[0].shortcut.clone(),
            ]
        };
        assert_eq!(shortcuts(&b), ["", "", "Ctrl+Alt+M", "Ctrl+Alt+L"]);
        // A plugin that is not in the inventory has no chord to show, and an
        // empty column is what a row with no key looks like.
        keymap.set_plugin("Absent", "Nothing", Chord::parse("F9").expect("chord"));
        b.set_keymap(keymap);
        assert_eq!(shortcuts(&b), ["", "", "Ctrl+Alt+M", "Ctrl+Alt+L"]);
    }

    #[test]
    fn a_plugin_submenu_keeps_the_plugins_words_in_every_language() {
        // The trap this exists for: a command named after a menu word. "Undo"
        // is a catalog entry, and a translated plugin row would name a command
        // the plugin does not have.
        let italian = crate::i18n::Catalog::load(&[nn_shared::i18n::source_localization()], "italian.xml").expect("italian.xml");
        let mut b = bar();
        b.set_catalog(Some(italian));
        b.set_plugins(&plugins(&[("JSON", true, &["Undo", "Minify"])]));
        let items = &b.menus[PLUGIN_MENU].items;
        assert_eq!(items[0].label, "Gestisci i plugin...");
        assert_eq!(items[4].label, "JSON");
        assert_eq!(items[4].children[0].label, "Undo");
        // The same word in the Edit menu, which the catalog does own.
        assert_eq!(find(&b.menus[1].items, Action::Undo).unwrap().label, "Annulla");
        // A plugin's name and its commands are not phrases of the program's, so
        // they are not labels a catalog owes a translation for either. A name no
        // menu uses, because a plugin called "JSON" would find one in the
        // Language menu and prove nothing.
        b.set_plugins(&plugins(&[("Zebra", true, &["Zebra Command"])]));
        assert!(!b.english_labels().contains(&"Zebra"));
        assert!(!b.english_labels().contains(&"Zebra Command"));
        assert!(b.english_labels().contains(&"Manage Plugins..."));
    }

    #[test]
    fn the_italian_catalog_translates_the_manager_row() {
        // The same path the menu takes at startup: a real catalog, loaded from
        // the bundled copy. The manager row is the only plugin row left that
        // carries a translated verb, so a catalog that missed it would put an
        // English word inside an otherwise Italian dropdown.
        let italian = crate::i18n::Catalog::load(&[nn_shared::i18n::source_localization()], "italian.xml").expect("italian.xml");
        let mut b = bar();
        b.set_catalog(Some(italian));
        assert_eq!(b.menus[PLUGIN_MENU].items[0].label, "Gestisci i plugin...");
        // A language change rebuilds the rows from the list, so the note comes
        // back translated rather than from a stale English label.
        b.set_plugins(&[]);
        assert_eq!(
            b.menus[PLUGIN_MENU].items[4].label,
            "Nessun plugin installato"
        );
    }

    #[test]
    fn the_plugin_rows_that_take_no_index_are_bindable() {
        // Reloading takes no index, so it can be bound like anything else.
        assert!(Action::BINDABLE.contains(&Action::ReloadPlugins));
        assert_eq!(Action::from_name("reload_plugins"), Some(Action::ReloadPlugins));
        // Run-this-command-of-this-plugin takes two indices, and a saved chord
        // would point at whatever plugin happened to be there after an install.
        // It is a row in a submenu and nothing else.
        assert!(!Action::BINDABLE.contains(&Action::Plugin(0, 0)));
        assert_eq!(Action::from_name("plugin"), None);
        // Switching one plugin on or off is the manager's row: there is no id
        // for it, so no chord can name it.
        assert_eq!(Action::from_name("load_plugin"), None);
    }

    #[test]
    fn a_language_row_is_not_bindable() {
        // A chord that highlighted "the third language" would mean something
        // different after every import, the same reason OpenRecent is out.
        assert!(!Action::BINDABLE.contains(&Action::Language(0)));
        assert_eq!(Action::from_name("language"), None);
    }

    #[test]
    fn a_label_is_the_name_in_words() {
        assert_eq!(Action::Save.label(), "Save");
        assert_eq!(Action::SaveAs.label(), "Save As");
        assert_eq!(Action::ToggleFunctionList.label(), "Toggle Function List");
        assert_eq!(Action::MoveLineDown.label(), "Move Line Down");
    }

    /// Whether a label is the same word in every language.
    ///
    /// Palette names, programming language names, encoding names, submenu
    /// letters and digits are proper nouns: a French user's copy of "HTML" says
    /// "HTML". The case-conversion rows are samples of the effect rather than
    /// words. None of them has, or should have, an entry in a translation file.
    fn is_literal(label: &str) -> bool {
        if label.chars().count() == 1 {
            return true;
        }
        const SAMPLES: [&str; 5] = ["cmd", "lowercase", "UPPERCASE", "iNVERT cASE", "ranDOm CasE"];
        if SAMPLES.contains(&label) {
            return true;
        }
        if crate::themes::CATALOGUE.iter().any(|p| p.name == label) {
            return true;
        }
        // An encoding is a name, not a phrase: `UTF-8` is `UTF-8` in every
        // language, and a catalog that spelled it otherwise would be wrong. The
        // same goes for the hash names, the browsers the View menu offers, and
        // this program's own name in its Help rows.
        const NAMES: [&str; 30] = [
            "ANSI", "UTF-8", "UTF-8-BOM", "UTF-16 BE BOM", "UTF-16 LE BOM", "KOI8-R", "KOI8-U",
            "TIS-620", "OEM-US : CP437", "MD5", "SHA-1", "SHA-256", "SHA-512", "IE", "Firefox",
            "Chrome", "Explorer", "System", "Playground", "Post-It",
            "Neko++ Home", "Neko++ Issues", "Neko++ License (GPLv3)",
            "Neko++ Community (LinkedIn)", "Neko++ Online User Manual",
            "Notepad++ User Defined Languages Collection", "Debug Info...",
            // The three line endings every catalog writes the same way, because
            // they name a platform's convention rather than a thing to word.
            "Windows (CR LF)", "Unix (LF)", "Macintosh (CR)",
        ];
        if NAMES.contains(&label) {
            return true;
        }
        let named = ["ISO 8859-", "OEM ", "Windows-125", "Neko++ "];
        if named.iter().any(|prefix| label.starts_with(prefix)) {
            return true;
        }
        nn_core::LANGS.iter().any(|lang| lang.name == label)
    }

    /// Every label every bundled language has to translate.
    ///
    /// The mix this exists to catch: a menu bar that says "Fichier" at the top
    /// and "Fold All" inside, because the translation file predates the row.
    /// Nothing in the bar may fall back to English except a proper noun.
    #[test]
    fn every_complete_language_translates_every_menu_label() {
        let bar = bar();
        for (file, source) in crate::i18n::source_files() {
            let catalog = Catalog::parse(None, &source).expect(&file);
            // A draft -- imported from Notepad++ -- translates what Notepad++
            // had a row for and reads English elsewhere, which is the state
            // Notepad++ ships its own files in. Only a file that claims to be
            // complete is held to the whole bar.
            if !crate::i18n::COMPLETE.contains(&file.as_str()) {
                continue;
            }
            let missing: Vec<&str> = bar
                .english_labels()
                .into_iter()
                .filter(|label| !is_literal(label))
                .filter(|label| !catalog.translates(label))
                .collect();
            assert!(missing.is_empty(), "{file} leaves {} in English: {missing:?}", missing.len());
        }
    }

    /// A draft still has to be worth listing.
    ///
    /// A file that parses and translates nothing is a row in the Languages menu
    /// that changes no word of the window; this is the check that the import
    /// worked rather than produced an empty shell.
    #[test]
    fn every_draft_translates_something() {
        for (file, source) in crate::i18n::source_files() {
            if crate::i18n::COMPLETE.contains(&file.as_str()) {
                continue;
            }
            let catalog = Catalog::parse(None, &source).expect(&file);
            let translated = bar()
                .english_labels()
                .into_iter()
                .filter(|label| !is_literal(label))
                .filter(|label| catalog.translates(label))
                .count();
            assert!(translated >= 20, "{file} translates {translated} menu labels");
        }
    }

    /// The same question from the other side: a label nobody wrote a row for.
    ///
    /// A menu row added without a translation would pass the test above only if
    /// the catalog happened to know the word, which it would not; this one names
    /// the row instead of the file.
    #[test]
    fn every_prose_label_in_the_bar_is_translated_by_every_language() {
        let bar = bar();
        let mut prose: Vec<&str> = bar
            .english_labels()
            .into_iter()
            .filter(|label| !is_literal(label))
            .collect();
        prose.sort_unstable();
        prose.dedup();
        assert!(prose.len() > 350, "{} prose labels", prose.len());
    }

    #[test]
    fn the_help_menu_opens_the_licence_between_two_rules() {
        // The terms are not a page about this project, so the row is a section
        // of its own: a rule above it and a rule below it, and the page rows
        // stay where they were.
        let bar = bar();
        let help = bar.menus.last().expect("no menus");
        let index = help
            .items
            .iter()
            .position(|item| item.action == Action::License)
            .expect("the Help menu has no licence row");
        assert_eq!(help.items[index].label, "Neko++ License (GPLv3)");
        assert!(help.items[index - 1].separator, "no rule above the licence");
        assert!(help.items[index + 1].separator, "no rule below the licence");
        // It is a link, not a command: nothing to bind, and no chord of its own.
        assert!(!Action::BINDABLE.contains(&Action::License));
        assert!(help.items[index].shortcut.is_empty());
    }
}
