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

//! The menus, as a tree of rows rather than as pixels.
//!
//! A `Menu` is a titled list; an `Item` is one row: a label, the chord drawn
//! beside it, and the [`Action`] it runs -- or, when it has children, the
//! submenu it opens. Nothing here knows how wide a character is, where the panel
//! lands on screen, or what colour a disabled row is. The windowed front-end
//! shapes these labels and draws the boxes; the terminal front-end writes them
//! into cells. Both read the same tree, which is what makes "any feature added
//! to the windowed version is converted to the terminal version" a property of
//! the code rather than a promise.
//!
//! The builders below are the tree itself: one function per dropdown, each
//! returning its rows in the order a person reads them, with separators where
//! Notepad++ has them. Three of them need something from the outside world --
//! the recent file list, the saved run commands, the languages the user defined
//! -- and take it as an argument rather than reaching for it. The Plugins menu is
//! the exception that stays behind in the front-end: its rows are composed from a
//! catalogue of translations, which the crate that owns translations owns.
//!
//! A row's label is stored twice, in English and as displayed, because a language
//! change relabels a menu in place and because "did this list change?" is a
//! question about the English text: a rebuilt recent-file list has to be compared
//! with the same words it was built from, not with whatever the current language
//! made of them.

use nn_core::{CodePage, Encoding};

use crate::action::{Action, BrowserKind, MatchMode, Sort, WindowSort};
use crate::theme::ThemeChoice;

/// One plugin, as the Plugins menu shows it.
///
/// The caller builds this from the inventory, in inventory order, so a plugin's
/// position in the slice is the index [`Action::Plugin`] carries and the index
/// the plugin host runs a command by. Nothing here decides whether a plugin is
/// running: `enabled` is the answer, and a plugin that is off is a row in the
/// manager rather than a row in the dropdown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginMenu {
    /// The name the plugin gives itself, in its own words.
    pub name: String,
    /// Whether it is running.
    pub enabled: bool,
    /// Its commands, in the order it lists them, in its own words.
    pub commands: Vec<String>,
    /// One flag per command: whether the plugin has ticked that row.
    ///
    /// `check` and `checked` are how a plugin says that one of its commands is a
    /// setting: a row that is ticked is on. Same length and same order as
    /// `commands`, and empty for a plugin whose commands are not settings.
    pub checked: Vec<bool>,
}

/// The tick in front of a plugin's own row when the plugin has checked it.
///
/// A tick rather than a second column, because a row is a label and a chord and
/// there is nothing else in one. An unchecked row keeps its own label rather
/// than a blank where a tick would be: a column of spaces is a column of things
/// that look like nothing.
pub const CHECKED: &str = "\u{2714} ";

/// `label`, with the tick in front of it when the plugin has checked it.
pub fn ticked(label: &str, checked: bool) -> String {
    if checked {
        format!("{CHECKED}{label}")
    } else {
        label.to_string()
    }
}

/// The plugin commands a reader can press or bind: one entry per running plugin,
/// with its commands in the order it lists them.
///
/// The shortcut editor needs this list and the menu needs it: a row that exists
/// in one and not the other is a chord nobody can give and a command nobody can
/// find. The filter is the menu's own -- running, and with something to offer --
/// so the two lists cannot drift.
pub fn running_plugins(plugins: &[PluginMenu]) -> Vec<(String, Vec<String>)> {
    plugins
        .iter()
        .filter(|plugin| plugin.enabled && !plugin.commands.is_empty())
        .map(|plugin| (plugin.name.clone(), plugin.commands.clone()))
        .collect()
}

/// One row of a dropdown.
///
/// Labels are owned strings because the File menu carries the recent file list,
/// which changes while the program runs. The shortcut column is not stored here
/// at construction: it is filled from the keymap, so the menu cannot advertise a
/// chord the editor does not honour.
pub struct Item {
    pub label: String,
    /// The untranslated label.
    ///
    /// Kept beside the displayed one so a language change relabels the row
    /// without rebuilding the menu, and so the "did the list change?" checks in
    /// `set_recent` and friends compare like with like whatever the language.
    pub english: String,
    pub shortcut: String,
    pub action: Action,
    /// Draws a separator line above this row instead of a label.
    pub separator: bool,
    /// Whether the row can be run.
    ///
    /// A row that is shown but cannot be run is greyed rather than dropped,
    /// which is what Notepad++ does with a language it cannot apply: a reader
    /// who edited the file sees their entry still there, with what is wrong
    /// with it in the log, instead of wondering whether it was ever read.
    pub enabled: bool,
    /// Whether the label is a word of its own that no catalog translates.
    ///
    /// A plugin's name and the names of its commands are the plugin's text. A
    /// catalog that happens to hold the same string -- "Cancel", say -- would
    /// otherwise rewrite a row into a command the plugin does not have.
    pub literal: bool,
    /// The rows this row opens, empty for a command.
    ///
    /// A submenu is an `Item` with children rather than a second type, because
    /// every row is laid out, hit-tested, translated and drawn the same way. The
    /// only difference is what a click does, and that is one branch.
    pub children: Vec<Item>,
}

impl Item {
    pub fn new(label: impl Into<String>, action: Action) -> Self {
        let english = label.into();
        Self {
            label: english.clone(),
            english,
            shortcut: String::new(),
            action,
            separator: false,
            enabled: true,
            literal: false,
            children: Vec::new(),
        }
    }

    pub fn separator() -> Self {
        Self {
            label: String::new(),
            english: String::new(),
            shortcut: String::new(),
            action: Action::About,
            separator: true,
            enabled: true,
            literal: false,
            children: Vec::new(),
        }
    }

    /// A row whose label was built translated rather than left for `relabel`.
    ///
    /// The Plugins menu is built from the catalog and the folder rather than
    /// relabelled in place, because its rows arrive and leave with the disk. The
    /// English text is stored beside the label anyway: `same_rows` compares it,
    /// and a rebuild that changed nothing is skipped.
    pub fn composed(english: String, label: String, action: Action) -> Self {
        Self {
            label,
            english,
            shortcut: String::new(),
            action,
            separator: false,
            enabled: true,
            literal: false,
            children: Vec::new(),
        }
    }

    /// A row that opens `children` instead of running a command.
    pub fn submenu(label: impl Into<String>, children: Vec<Item>) -> Self {
        let english = label.into();
        Self {
            label: english.clone(),
            english,
            shortcut: String::new(),
            action: Action::Submenu,
            separator: false,
            enabled: true,
            literal: false,
            children,
        }
    }

    /// A row whose label is the plugin's own text, in every language.
    ///
    /// The English text is the label: there is no other spelling of it to keep,
    /// and comparing the two is how `same_rows` notices that a rebuilt plugin
    /// renamed a command.
    pub fn literal(label: impl Into<String>, action: Action) -> Self {
        let label = label.into();
        Self {
            label: label.clone(),
            english: label,
            shortcut: String::new(),
            action,
            separator: false,
            enabled: true,
            literal: true,
            children: Vec::new(),
        }
    }

    /// A submenu whose title is the plugin's own text.
    pub fn literal_submenu(label: impl Into<String>, children: Vec<Item>) -> Self {
        let label = label.into();
        Self {
            label: label.clone(),
            english: label,
            shortcut: String::new(),
            action: Action::Submenu,
            separator: false,
            enabled: true,
            literal: true,
            children,
        }
    }

    /// A row that is shown and cannot be run.
    ///
    /// Its label says what is wrong, because a greyed row is the only place the
    /// news can stand: a reader who never opens the log still sees that the
    /// language they expected is there and out of order. Notepad++ does the same
    /// thing with an entry whose parser it cannot build.
    pub fn disabled(label: impl Into<String>) -> Self {
        let mut item = Item::new(label, Action::NoOp);
        item.enabled = false;
        item
    }

    /// Whether this row opens a submenu.
    pub fn is_submenu(&self) -> bool {
        !self.children.is_empty()
    }
}

/// One top-level menu.
pub struct Menu {
    pub title: String,
    /// The untranslated title, for the same reason `Item::english` exists.
    pub english: &'static str,
    pub items: Vec<Item>,
}

/// The letter in a label that presses it, and where in the label it stands.
///
/// A menu row is reached by walking to it, and a letter reaches it in one press.
/// The letter is not stored beside the label: it is read out of the label, so a
/// translation gets letters of its own instead of the English ones, and a row
/// whose words changed cannot keep a letter that no longer appears in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mnemonic {
    /// The index of the letter among the label's characters.
    ///
    /// Characters and not bytes or columns, because this is the vocabulary
    /// crate and a terminal cell is the front-end's business: `nn-tui` turns it
    /// into a column with the width the terminal will give the characters
    /// before it.
    pub at: usize,
    /// The letter, as the label writes it, so its case is the label's.
    pub letter: char,
}

impl Mnemonic {
    /// Whether `key` presses the label this letter stands in.
    ///
    /// Case is folded, because a hand on `Alt` does not say whether it means the
    /// capital the label happens to open with. Two labels in one menu never fold
    /// to the same letter, so this can only answer for one row.
    pub fn answers(self, key: char) -> bool {
        self.letter.to_lowercase().eq(key.to_lowercase())
    }
}

/// One letter per label, chosen left to right.
///
/// The rule is Midnight Commander's: walk the labels in the order they are
/// drawn, and give each the first character of its own text that no earlier
/// label has claimed -- `File` takes `F`, and `Font` then takes `o`, because
/// `f` is spoken for. Case is folded when deciding, so `File` and `font` cannot
/// both claim `F`; a press is compared the same way.
///
/// A label with nothing free gives `None` rather than a made-up letter, and so
/// does a separator, whose text is empty: it claims nothing and takes no letter
/// away from the rows around it.
pub fn mnemonics<S: AsRef<str>>(labels: impl IntoIterator<Item = S>) -> Vec<Option<Mnemonic>> {
    let mut used: Vec<char> = Vec::new();
    labels
        .into_iter()
        .map(|label| {
            for (at, letter) in label.as_ref().chars().enumerate() {
                if !letter.is_alphanumeric() {
                    continue;
                }
                let folded = fold(letter);
                if used.contains(&folded) {
                    continue;
                }
                used.push(folded);
                return Some(Mnemonic { at, letter });
            }
            None
        })
        .collect()
}

/// `ch` as the one letter a press is compared by.
fn fold(ch: char) -> char {
    ch.to_lowercase().next().unwrap_or(ch)
}

/// One dropdown row, as something outside the menu needs to see it.
pub struct RowItem {
    /// The label shown in the row, already translated.
    pub label: String,
    /// The chord shown in the shortcut column, empty when there is none.
    pub shortcut: String,
    /// What the row runs.
    pub action: Action,
    /// Whether the row is a separator rather than a command.
    pub separator: bool,
    /// The rows this row opens, empty for a command.
    ///
    /// Exposed so the accessibility tree can describe a submenu as a submenu
    /// rather than as a command that does nothing.
    pub children: Vec<RowItem>,
}

/// Where the menus that are filled from outside sit in the bar.
///
/// The index matters to both front-ends: a rebuild of the recent-file list, the
/// run list, the language list or the plugin list replaces one menu's rows, and
/// finding it by title would break the moment a catalogue translated the title.
/// The action a settings file names, theme rows included.
///
/// [`Action::from_name`] answers what a *command* is called; a theme is a
/// setting, and `theme_<key>` is resolved against [`ThemeChoice::ALL`] here
/// rather than in the shared vocabulary, because the list of fifty themes is
/// palette names that no command has a use for. The order the two are tried in
/// cannot be observed: no name starts with both `theme_` and another prefix.
pub fn action_from_name(name: &str) -> Option<Action> {
    if let Some(key) = name.strip_prefix("theme_") {
        return ThemeChoice::ALL
            .iter()
            .position(|choice| choice.key() == key)
            .map(Action::Theme);
    }
    Action::from_name(name)
}

pub const LANGUAGE_MENU: usize = 5;
pub const SETTINGS_MENU: usize = 6;
pub const MACRO_MENU: usize = 8;
pub const RUN_MENU: usize = 9;
pub const PLUGIN_MENU: usize = 10;

/// What the builders cannot answer for themselves.
///
/// Four menus hold rows that come from the disk or from the settings -- the files
/// that were open lately, the commands a user saved, the languages they defined,
/// and the themes the settings offer -- and each builder takes its list rather
/// than reaching for it. This is the bundle a caller fills in, so that adding a
/// fifth such menu is a field here and a compile error at every call site instead
/// of a fifth argument threaded through by hand.
#[derive(Debug, Clone, Copy, Default)]
pub struct Contents<'a> {
    /// The recently opened files, most recent first.
    pub recent: &'a [String],
    /// Whether those files stand in a submenu of the File menu.
    pub recent_submenu: bool,
    /// The saved run commands, in the order the user saved them.
    pub runs: &'a [String],
    /// The saved macros, in the order the user saved them.
    pub macros: &'a [String],
    /// The user-defined languages, in the order the folder listing gave them.
    pub languages: &'a [String],
    /// The lines of `userDefineLang.xml` no language could be made of, in the
    /// words the reader gets: these become greyed rows under the languages.
    pub language_problems: &'a [String],
    /// The running plugins that bring a lexer of their own, by inventory slot.
    ///
    /// A plugin's lexer is a language a document can wear, and the row says the
    /// plugin's own name; the slot travels with it because that is what the host
    /// is asked for. Empty for an installation with no such plugin, and then the
    /// submenu is not there at all.
    pub language_plugins: &'a [(usize, String)],
    /// The themes, in the order the preference row steps through them.
    pub themes: &'a [&'a str],
    /// The interface translations, English first, as `(file, label)`.
    ///
    /// The file name is what the settings store; the label is what the menu
    /// draws. Empty for a front-end that offers no list, and then the Settings
    /// menu has no Languages submenu.
    pub interface_languages: &'a [(String, String)],
}

/// The whole menu bar, in bar order.
///
/// The Plugins menu is the one that stays empty: its rows are built by the
/// front-end that owns the plugin host, because they are composed from a
/// catalogue of translations and from names the plugins give themselves. An empty
/// item list is a menu with nothing in it rather than a row saying so, and both
/// front-ends fill it from the same `plugin` rows when they have them.
pub fn menus(contents: Contents<'_>) -> Vec<Menu> {
    vec![
        Menu {
            title: "File".to_string(),
            english: "File",
            items: file_items(contents.recent, contents.recent_submenu),
        },
        Menu {
            title: "Edit".to_string(),
            english: "Edit",
            items: edit_items(),
        },
        Menu {
            title: "Search".to_string(),
            english: "Search",
            items: search_items(),
        },
        Menu {
            title: "View".to_string(),
            english: "View",
            items: view_items(),
        },
        Menu {
            title: "Encoding".to_string(),
            english: "Encoding",
            items: encoding_items(),
        },
        Menu {
            title: "Language".to_string(),
            english: "Language",
            items: language_items_with(
                contents.languages,
                contents.language_problems,
                contents.language_plugins,
            ),
        },
        Menu {
            title: "Settings".to_string(),
            english: "Settings",
            items: settings_items(contents.themes, contents.interface_languages),
        },
        Menu {
            title: "Tools".to_string(),
            english: "Tools",
            items: tools_items(),
        },
        Menu {
            title: "Macro".to_string(),
            english: "Macro",
            items: macro_items(contents.macros),
        },
        Menu {
            title: "Run".to_string(),
            english: "Run",
            items: run_items(contents.runs),
        },
        Menu {
            title: "Plugins".to_string(),
            english: "Plugins",
            items: Vec::new(),
        },
        Menu {
            title: "Window".to_string(),
            english: "Window",
            items: window_items(),
        },
        Menu {
            title: "Help".to_string(),
            english: "Help",
            items: help_items(),
        },
    ]
}

/// The Character sets submenu: Notepad++'s scripts, each with the sets that
/// belong to it.
///
/// Grouped by script rather than listed flat because forty-one rows in one
/// column is a list you read rather than scan, and the script is how a user
/// knows which one they want. Chinese, Japanese and Korean are absent: their
/// sets are multi-byte, and `codepage` explains why those are not here.
///
/// Public because it is the answer to "which sets does this menu offer", and a
/// caller reading the menu rather than drawing it -- the accessibility tree, or a
/// test counting rows -- should be able to ask the same question of the table
/// that fills it instead of counting by eye.
pub const CHARACTER_SETS: [(&str, &[CodePage]); 13] = [
    (
        "Arabic",
        &[CodePage::Iso8859_6, CodePage::Oem720, CodePage::Windows1256],
    ),
    (
        "Baltic",
        &[
            CodePage::Iso8859_4,
            CodePage::Iso8859_13,
            CodePage::Oem775,
            CodePage::Windows1257,
        ],
    ),
    ("Celtic", &[CodePage::Iso8859_14]),
    (
        "Cyrillic",
        &[
            CodePage::Iso8859_5,
            CodePage::Koi8R,
            CodePage::Koi8U,
            CodePage::MacCyrillic,
            CodePage::Oem855,
            CodePage::Oem866,
            CodePage::Windows1251,
        ],
    ),
    (
        "Central European",
        &[CodePage::Oem852, CodePage::Windows1250],
    ),
    ("Eastern European", &[CodePage::Iso8859_2]),
    (
        "Greek",
        &[
            CodePage::Iso8859_7,
            CodePage::Oem737,
            CodePage::Oem869,
            CodePage::Windows1253,
        ],
    ),
    (
        "Hebrew",
        &[
            CodePage::Iso8859_8,
            CodePage::Oem862,
            CodePage::Windows1255,
        ],
    ),
    ("North European", &[CodePage::Oem861, CodePage::Oem865]),
    ("Thai", &[CodePage::Tis620]),
    (
        "Turkish",
        &[
            CodePage::Iso8859_3,
            CodePage::Iso8859_9,
            CodePage::Oem857,
            CodePage::Windows1254,
        ],
    ),
    (
        "Western European",
        &[
            CodePage::Iso8859_1,
            CodePage::Iso8859_15,
            CodePage::Oem850,
            CodePage::Oem858,
            CodePage::Oem860,
            CodePage::Oem863,
            CodePage::Oem437,
            CodePage::Windows1252,
        ],
    ),
    ("Vietnamese", &[CodePage::Windows1258]),
];

/// The rows of the Encoding menu.
///
/// Two halves with different meanings. The top rows reinterpret the bytes
/// already on disk -- the file is unchanged and the same bytes are read again
/// under a different assumption, which is the only way to recover a file whose
/// encoding was guessed wrong. The "Convert to" rows re-encode the text in
/// memory, so the next save writes different bytes.
pub fn encoding_items() -> Vec<Item> {
    let mut items = vec![
        Item::new(
            "ANSI",
            Action::EncodingSet(Encoding::CodePage(CodePage::Windows1252)),
        ),
        Item::new("UTF-8", Action::EncodingSet(Encoding::Utf8)),
        Item::new("UTF-8-BOM", Action::EncodingSet(Encoding::Utf8Bom)),
        Item::new("UTF-16 BE BOM", Action::EncodingSet(Encoding::Utf16Be)),
        Item::new("UTF-16 LE BOM", Action::EncodingSet(Encoding::Utf16Le)),
        Item::submenu(
            "Character sets",
            CHARACTER_SETS
                .iter()
                .map(|(script, pages)| {
                    Item::submenu(
                        *script,
                        pages
                            .iter()
                            .map(|page| {
                                Item::new(
                                    page.name(),
                                    Action::EncodingSet(Encoding::CodePage(*page)),
                                )
                            })
                            .collect(),
                    )
                })
                .collect(),
        ),
        Item::separator(),
    ];
    for (label, encoding) in [
        ("Convert to ANSI", Encoding::CodePage(CodePage::Windows1252)),
        ("Convert to UTF-8", Encoding::Utf8),
        ("Convert to UTF-8-BOM", Encoding::Utf8Bom),
        ("Convert to UTF-16 BE BOM", Encoding::Utf16Be),
        ("Convert to UTF-16 LE BOM", Encoding::Utf16Le),
    ] {
        items.push(Item::new(label, Action::EncodingConvert(encoding)));
    }
    items
}

/// The rows of the View menu.
///
/// The longest menu in the bar, and the one with the most submenus: five of them
/// before the first flat row after "Hide Lines". The order is Notepad++'s.
///
/// The text-direction pair is not here. Notepad++ keeps it at the end of Edit,
/// so this menu has nothing to say about it.
pub fn view_items() -> Vec<Item> {
    let tabs = ["1st Tab", "2nd Tab", "3rd Tab", "4th Tab", "5th Tab", "6th Tab", "7th Tab",
        "8th Tab", "9th Tab"];
    let mut tab_rows: Vec<Item> = tabs
        .iter()
        .enumerate()
        .map(|(index, label)| Item::new(*label, Action::GotoTab(index)))
        .collect();
    tab_rows.push(Item::separator());
    tab_rows.extend([
        Item::new("First Tab", Action::FirstTab),
        Item::new("Last Tab", Action::LastTab),
        Item::new("Next Tab", Action::NextTab),
        Item::new("Previous Tab", Action::PrevTab),
        Item::separator(),
        Item::new("Move to Start", Action::MoveTabStart),
        Item::new("Move to End", Action::MoveTabEnd),
        Item::new("Move Tab Forward", Action::MoveTabForward),
        Item::new("Move Tab Backward", Action::MoveTabBackward),
        Item::separator(),
        // One row rather than three, because the command is one shift: the
        // three arrangements are a cycle, and the strip's own row in the status
        // bar names the one the press left it on. `Ctrl+Alt+B` was the only way
        // in, which is no way for a reader to find a tab bar.
        Item::new("Next Tab Layout", Action::TabLayout),
    ]);
    for index in 0..5 {
        tab_rows.push(Item::new(
            format!("Apply Color {}", index + 1),
            Action::TabColourSet(Some(index)),
        ));
    }
    tab_rows.push(Item::new("Remove Color", Action::TabColourSet(None)));

    let levels = |make: &dyn Fn(usize) -> Action| -> Vec<Item> {
        (1..=8)
            .map(|level| Item::new(level.to_string(), make(level)))
            .collect()
    };

    vec![
        // The icon bar is the window's alone -- a cell grid has no pixels for
        // one and the terminal refuses the command by name -- so the row sits
        // at the top of View, where Notepad++ keeps its own.
        Item::new("Show Toolbar", Action::ToggleToolbar),
        Item::new("Always on Top", Action::AlwaysOnTop),
        Item::new("Toggle Full Screen Mode", Action::FullScreen),
        Item::new("Post-It", Action::PostIt),
        Item::new("Distraction Free Mode", Action::DistractionFree),
        Item::new("Playground", Action::Playground),
        Item::separator(),
        Item::submenu(
            "View Current File in",
            BrowserKind::all()
                .into_iter()
                .map(|kind| Item::new(kind.label(), Action::ViewInBrowser(kind)))
                .collect(),
        ),
        Item::separator(),
        Item::submenu(
            "Show Symbol",
            vec![
                Item::new("Show Space and Tab", Action::ShowWhitespace),
                Item::new("Show End of Line", Action::ShowEol),
                Item::new("Show Non-Printing Characters", Action::ShowNonPrinting),
                Item::new(
                    "Show Control Characters & Unicode EOL",
                    Action::ShowControlChars,
                ),
                Item::new("Show All Characters", Action::ShowAllChars),
                Item::separator(),
                Item::new("Show Indent Guide", Action::ShowIndentGuides),
                Item::new("Show Wrap Symbol", Action::ShowWrapSymbol),
            ],
        ),
        Item::submenu(
            "Zoom",
            vec![
                Item::new("Zoom In (Ctrl+Mouse Wheel Up)", Action::ZoomIn),
                Item::new("Zoom Out (Ctrl+Mouse Wheel Down)", Action::ZoomOut),
                Item::new("Restore Default Zoom", Action::ZoomReset),
                Item::separator(),
                Item::new("Synchronize Across Views", Action::ZoomSync),
            ],
        ),
        Item::submenu(
            "Move/Clone Current Document",
            vec![
                Item::new("Move to Other View", Action::MoveToOtherView),
                Item::new("Clone to Other View", Action::CloneToOtherView),
                Item::new("Move to New Instance", Action::MoveToNewInstance),
                Item::new("Open in New Instance", Action::OpenInNewInstance),
            ],
        ),
        Item::submenu("Tab", tab_rows),
        Item::new("Word wrap", Action::ToggleWrap),
        Item::new("Focus on Another View", Action::FocusOtherView),
        // Four rows Notepad++ has no room for, because it splits a window by
        // dragging a tab and this build splits one by asking. They sit right
        // after the row that moves the keyboard between the halves, which is
        // where a reader looking for the split looks first.
        Item::new("Split Vertically", Action::SplitVertical),
        Item::new("Split Horizontally", Action::SplitHorizontal),
        Item::new("Remove the Split", Action::Unsplit),
        Item::new("Rotate Split", Action::RotateSplit),
        Item::new("Hide Lines", Action::HideLines),
        Item::separator(),
        Item::new("Toggle Current Fold", Action::FoldToggle),
        Item::new("Fold All", Action::FoldAll),
        Item::new("Unfold All", Action::UnfoldAll),
        Item::new("Fold Current Level", Action::FoldCurrentLevel),
        Item::new("Unfold Current Level", Action::UnfoldCurrentLevel),
        Item::submenu("Fold Level", levels(&|level| Action::FoldLevel(level))),
        Item::submenu("Unfold Level", levels(&|level| Action::UnfoldLevel(level))),
        Item::separator(),
        Item::new("Summary...", Action::Summary),
        Item::separator(),
        Item::submenu(
            "Project Panels",
            (0..3)
                .map(|index| {
                    Item::new(
                        format!("Project Panel {}", index + 1),
                        Action::ProjectPanel(index),
                    )
                })
                .collect(),
        ),
        Item::new("Folder as Workspace", Action::FolderAsWorkspace),
        Item::new("Document Map", Action::DocumentMap),
        Item::new("Document List", Action::DocumentList),
        Item::new("Function List", Action::ToggleFunctionList),
        // The fourth panel, and the one the View menu kept out: its only way in
        // was `Ctrl+Alt+H`, so a reader who never learned that chord had a panel
        // they could not open.
        Item::new("Change History", Action::ChangeHistory),
        // One row per panel, and each press moves that panel to the next edge:
        // top, right, bottom, left, floating and round again. The rows above
        // raise and lower the panels; these say where a raised one lives, which
        // is the half a cell grid has no use for.
        Item::submenu(
            "Dock Panels",
            crate::dock::Panel::BUILT_IN
                .into_iter()
                .map(|panel| Item::new(panel.label(), Action::DockCycle(panel)))
                .collect(),
        ),
        Item::separator(),
        Item::new("Synchronize Vertical Scrolling", Action::SyncScrollV),
        Item::new("Synchronize Horizontal Scrolling", Action::SyncScrollH),
        Item::separator(),
        Item::new("Monitoring (tail -f)", Action::Monitoring),
    ]
}

/// The eleven motions of Scintilla's command list this build did not answer.
///
/// A submenu rather than eleven rows in Edit: they are one family, they are what
/// a reader looks for by that name, and Edit is already the longest menu here.
/// The last five move the view rather than the caret, which is the one thing the
/// two front-ends do not share -- the terminal refuses them by name, and the
/// window has a viewport to move.
pub fn motion_items() -> Vec<Item> {
    vec![
        Item::new("Paragraph Up", Action::ParagraphUp),
        Item::new("Paragraph Down", Action::ParagraphDown),
        Item::new("Word Part Left", Action::WordPartLeft),
        Item::new("Word Part Right", Action::WordPartRight),
        Item::new("Transpose Lines", Action::LineTranspose),
        Item::new("Insert Form Feed", Action::FormFeed),
        Item::separator(),
        Item::new("Scroll Line Up", Action::LineScrollUp),
        Item::new("Scroll Line Down", Action::LineScrollDown),
        Item::new("Scroll Page Up", Action::StutteredPageUp),
        Item::new("Scroll Page Down", Action::StutteredPageDown),
        Item::new("Centre the Caret's Line", Action::VerticalCentreCaret),
    ]
}

/// The rows of the Search menu.
///
/// The largest menu after Edit, and the one with the most submenus: the five mark
/// styles alone account for four of them. The order is Notepad++'s, so a user who
/// knows that "Jump Up" is below "Clear Style" does not have to look.
pub fn search_items() -> Vec<Item> {
    let style_rows = |make: &dyn Fn(usize) -> Action, labels: [&str; 5]| -> Vec<Item> {
        labels
            .iter()
            .enumerate()
            .map(|(index, label)| Item::new(*label, make(index)))
            .collect()
    };
    let ordinals = ["1st Style", "2nd Style", "3rd Style", "4th Style", "5th Style"];
    let mut jump_up = style_rows(&|n| Action::JumpUp(Some(n)), ordinals);
    jump_up.push(Item::new("Find Mark Style", Action::JumpUp(None)));
    let mut jump_down = style_rows(&|n| Action::JumpDown(Some(n)), ordinals);
    jump_down.push(Item::new("Find Mark Style", Action::JumpDown(None)));
    let mut copy_styled = style_rows(&|n| Action::CopyStyled(Some(n)), ordinals);
    copy_styled.push(Item::new("All Styles", Action::CopyStyled(None)));
    copy_styled.push(Item::new("Find Mark Style", Action::CopyStyled(None)));

    vec![
        Item::new("Find...", Action::Find),
        Item::new("Find in Files...", Action::FindInFiles),
        Item::new("Find in Projects...", Action::FindInProjects),
        Item::new("Replace in Files...", Action::ReplaceInFiles),
        Item::new("Find Next", Action::FindNext),
        Item::new("Find Previous", Action::FindPrev),
        Item::new("Find All in Current Document", Action::FindAll),
        Item::new("Find All in All Opened Documents", Action::FindAllOpened),
        Item::new("Select and Find Next", Action::SelectAndFindNext),
        Item::new("Select and Find Previous", Action::SelectAndFindPrev),
        Item::new("Find (Volatile) Next", Action::VolatileFindNext),
        Item::new("Find (Volatile) Previous", Action::VolatileFindPrev),
        Item::new("Replace...", Action::Replace),
        Item::new("Incremental Search", Action::IncrementalSearch),
        Item::new("Search Results Window", Action::SearchResultsWindow),
        Item::new("Next Search Result", Action::NextSearchResult),
        Item::new("Previous Search Result", Action::PrevSearchResult),
        // The four rows Notepad++'s Find result window offers on a right click,
        // given a place in the menu bar too: a terminal has no pointer, and a
        // menu is where a keyboard reaches everything else.
        Item::new("Copy Result Row", Action::CopyResult),
        Item::new("Copy All Results", Action::CopyAllResults),
        Item::new("Find in These Results", Action::FindInResults),
        Item::new("Replace in This Result", Action::ReplaceResult),
        Item::new("Go to...", Action::GotoLine),
        Item::new("Go to Matching Brace", Action::GotoBrace),
        Item::new(
            "Select All In-between {} [] or ()",
            Action::SelectBetweenBraces,
        ),
        Item::new("Mark...", Action::Mark),
        Item::new("Mark All", Action::MarkAll),
        Item::separator(),
        Item::submenu(
            "Change History",
            vec![
                Item::new("Go to Next Change", Action::ChangeNext),
                Item::new("Go to Previous Change", Action::ChangePrev),
                Item::new("Clear Change History", Action::ClearChangeHistory),
            ],
        ),
        Item::separator(),
        Item::submenu(
            "Style All Occurrences of Token",
            style_rows(&|n| Action::StyleAll(n), ordinals),
        ),
        Item::submenu(
            "Style One Token",
            style_rows(&|n| Action::StyleOne(n), ordinals),
        ),
        Item::submenu(
            "Clear Style",
            {
                let mut rows = style_rows(&|n| Action::ClearStyle(n), [
                    "Clear 1st Style",
                    "Clear 2nd Style",
                    "Clear 3rd Style",
                    "Clear 4th Style",
                    "Clear 5th Style",
                ]);
                rows.push(Item::new("Clear all Styles", Action::ClearAllStyles));
                rows
            },
        ),
        Item::submenu("Jump Up", jump_up),
        Item::submenu("Jump Down", jump_down),
        Item::submenu("Copy Styled Text", copy_styled),
        Item::separator(),
        Item::submenu(
            "Bookmark",
            vec![
                Item::new("Toggle Bookmark", Action::ToggleBookmark),
                Item::new("Next Bookmark", Action::NextBookmark),
                Item::new("Previous Bookmark", Action::PrevBookmark),
                Item::new("Clear All Bookmarks", Action::ClearBookmarks),
                Item::new("Cut Bookmarked Lines", Action::CutBookmarkedLines),
                Item::new("Copy Bookmarked Lines", Action::CopyBookmarkedLines),
                Item::new(
                    "Paste to (Replace) Bookmarked Lines",
                    Action::PasteToBookmarkedLines,
                ),
                Item::new("Remove Bookmarked Lines", Action::RemoveBookmarkedLines),
                Item::new(
                    "Remove Non-Bookmarked Lines",
                    Action::RemoveNonBookmarkedLines,
                ),
                Item::new("Inverse Bookmarks", Action::InverseBookmarks),
            ],
        ),
        Item::separator(),
        Item::new("Find characters in range...", Action::FindCharInRange),
    ]
}

/// The rows of the Tools menu.
///
/// Four digests, each with the same three sources. Notepad++ nests them one level
/// deep and so does this: twelve flat rows would bury the fact that the digest is
/// the choice and the source is the detail.
pub fn tools_items() -> Vec<Item> {
    use nn_core::hash::Hash;
    let mut items = Vec::new();
    for hash in [Hash::Md5, Hash::Sha1, Hash::Sha256, Hash::Sha512] {
        items.push(Item::submenu(
            hash.name(),
            vec![
                Item::new("Generate...", Action::HashGenerate(hash)),
                Item::new("Generate from files...", Action::HashFromFile(hash)),
                Item::new(
                    "Generate from selection into clipboard",
                    Action::HashToClipboard(hash),
                ),
            ],
        ));
    }
    items
}

/// The rows of the Macro menu, including the macros the user saved.
///
/// A saved row is labelled by where it stands and how many steps it holds -- the
/// same shape Notepad++ uses for its own list, minus the name, because a
/// recording has none. The rows come after the commands, as the saved run
/// commands do, so the five commands that are always there do not move down the
/// menu the first time somebody saves one.
pub fn macro_items(saved: &[String]) -> Vec<Item> {
    let mut items = vec![
        Item::new("Start Recording", Action::ToggleRecording),
        Item::new("Stop Recording", Action::StopRecording),
        Item::new("Playback", Action::PlayMacro),
        Item::new("Save Current Recorded Macro...", Action::SaveMacro),
        Item::new("Run a Macro Multiple Times...", Action::RunMacroMultiple),
        Item::new("Delete Macro...", Action::DeleteMacro),
    ];
    if !saved.is_empty() {
        items.push(Item::separator());
        for (index, label) in saved.iter().enumerate() {
            items.push(Item::new(label.clone(), Action::PlaySavedMacro(index)));
        }
    }
    items
}

/// The rows of the Window menu.
///
/// The tab list itself is not here: Notepad++ puts it in a dialog behind
/// "Windows...", and a dropdown that grew with every open file would be a worse
/// way to find one than the tab strip already on screen.
pub fn window_items() -> Vec<Item> {
    let sort = WindowSort::all()
        .into_iter()
        .map(|sort| Item::new(sort.label(), Action::SortWindows(sort)))
        .collect();
    vec![
        Item::submenu("Sort By", sort),
        Item::new("Windows...", Action::WindowsList),
        Item::separator(),
        Item::new("Recent Window", Action::RecentWindow),
    ]
}

/// The rows of the Help menu.
///
/// The update row is the program's own: it asks the release page whether a
/// newer AppImage has been published and, when one has, downloads it over the
/// running file. A copy installed by a package manager is told which package
/// manages it instead, because a program that replaced its own package files
/// would be fighting `dpkg` for a file it does not own.
///
/// The four link rows name what they open. Until this release they were labelled
/// `Neko++ ...` and went to Notepad++'s pages, which was the closest thing to
/// documentation this program had; now that the project has pages of its own,
/// the label and the destination agree. The addresses are in [`crate::links`],
/// and the rows are still `Action::HomePage` and friends, so a keymap or a
/// settings file written before the move still names them.
pub fn help_items() -> Vec<Item> {
    vec![
        Item::new("Command Line Arguments...", Action::CommandLineArgs),
        Item::separator(),
        Item::new("Neko++ Home", Action::HomePage),
        Item::new("Neko++ Issues", Action::ProjectPage),
        Item::new("Neko++ Online User Manual", Action::OnlineManual),
        Item::new("Neko++ Community (LinkedIn)", Action::Forum),
        Item::separator(),
        Item::new("Neko++ License (GPLv3)", Action::License),
        Item::separator(),
        Item::new("Debug Info...", Action::DebugInfo),
        Item::separator(),
        Item::new("Check for Updates...", Action::CheckForUpdates),
        Item::new("About Neko++", Action::About),
    ]
}

/// The rows of the Run menu, including the saved commands.
///
/// A saved command is labelled with the command itself, truncated. A name would
/// be a second thing to invent, and the command is what the user recognises.
pub fn run_items(saved: &[String]) -> Vec<Item> {
    let mut items = vec![
        Item::new("Run...", Action::Run),
        // Beside the row that adds one, because it removes one: Notepad++'s
        // "Modify Shortcut / Delete Command" is the same pairing, and the
        // shortcut half is the Shortcut Mapper's saved rows.
        Item::new("Delete Run Command...", Action::DeleteRunCommand),
    ];
    if !saved.is_empty() {
        items.push(Item::separator());
        for (index, label) in saved.iter().enumerate() {
            items.push(Item::new(label.clone(), Action::RunSaved(index)));
        }
    }
    items.push(Item::separator());
    items.push(Item::new(
        "Validate shortcuts.xml",
        Action::ValidateShortcuts,
    ));
    items
}

/// The rows of the File menu, including the recent file list.
///
/// Recent entries are labelled with the file name alone: a dropdown is a fixed
/// width and a full path would either be truncated or make the menu enormous.
/// The rows of the Edit menu.
///
/// Notepad++'s Edit menu is the largest in the bar and almost all of it is
/// submenus, because the flat list would be sixty rows long. The order and the
/// grouping are copied exactly: a user who knows where "Convert Case to" lives
/// should not have to learn a second arrangement.
pub fn edit_items() -> Vec<Item> {
    vec![
        Item::new("Undo", Action::Undo),
        Item::new("Redo", Action::Redo),
        Item::separator(),
        Item::new("Cut", Action::Cut),
        Item::new("Copy", Action::Copy),
        Item::new("Paste", Action::Paste),
        Item::new("Delete", Action::Delete),
        Item::new("Select All", Action::SelectAll),
        Item::new("Begin/End Select", Action::BeginEndSelect),
        Item::new(
            "Begin/End Select in Column Mode",
            Action::BeginEndSelectColumn,
        ),
        Item::separator(),
        Item::submenu(
            "Insert",
            vec![
                Item::new("Date Time", Action::InsertDateTime),
                Item::new("Date Time (short)", Action::InsertDateTimeShort),
                Item::new("Date Time (long)", Action::InsertDateTimeLong),
                Item::new("Date Time (customized)", Action::InsertDateTimeCustom),
            ],
        ),
        Item::submenu(
            "Copy to Clipboard",
            vec![
                Item::new("Copy Current Full File path", Action::CopyPath),
                Item::new("Copy Current Filename", Action::CopyFilename),
                Item::new("Copy Current Dir. Path", Action::CopyDirPath),
                Item::separator(),
                Item::new("Copy All Filenames", Action::CopyAllFilenames),
                Item::new("Copy All File Paths", Action::CopyAllFilePaths),
            ],
        ),
        Item::submenu(
            "Indent",
            vec![
                Item::new("Increase Line Indent", Action::Indent),
                Item::new("Decrease Line Indent", Action::Unindent),
            ],
        ),
        Item::submenu(
            "Convert Case to",
            vec![
                Item::new("UPPERCASE", Action::UpperCase),
                Item::new("lowercase", Action::LowerCase),
                Item::new("Proper Case", Action::ProperCaseForce),
                Item::new("Proper Case (blend)", Action::ProperCaseBlend),
                Item::new("Sentence case", Action::SentenceCaseForce),
                Item::new("Sentence case (blend)", Action::SentenceCaseBlend),
                Item::new("iNVERT cASE", Action::InvertCase),
                Item::new("ranDOm CasE", Action::RandomCase),
            ],
        ),
        Item::submenu("Line Operations", line_operation_items()),
        Item::submenu(
            "Comment/Uncomment",
            vec![
                Item::new("Toggle Single Line Comment", Action::ToggleComment),
                Item::new("Single Line Comment", Action::SingleLineComment),
                Item::new("Single Line Uncomment", Action::SingleLineUncomment),
                Item::new("Block Comment", Action::BlockComment),
                Item::new("Block Uncomment", Action::BlockUncomment),
            ],
        ),
        Item::submenu(
            "Auto-Completion",
            vec![
                Item::new("Function Completion", Action::CompleteFunction),
                // The manual's `Function completion from file`, the row that
                // reads the `.api` file named for the language. Beside the
                // document's own declarations rather than instead of them,
                // because a project's own function is not in the file.
                Item::new(
                    "Function Completion from File",
                    Action::CompletionFromFile,
                ),
                Item::new("Word Completion", Action::CompleteWord),
                // The fourth mode, which the popup knows and no row offered:
                // every word of the document, which is what a reader wants when
                // the name they are typing is somewhere above and far away.
                Item::new("Document Completion", Action::CompleteDocument),
                Item::new("Function Parameters Hint", Action::ParamHint),
                Item::new(
                    "Function Parameters Previous Hint",
                    Action::ParamHintPrev,
                ),
                Item::new("Function Parameters Next Hint", Action::ParamHintNext),
                Item::new("Path Completion", Action::CompletePath),
            ],
        ),
        Item::submenu(
            "EOL Conversion",
            vec![
                Item::new("Windows (CR LF)", Action::EolWindows),
                Item::new("Unix (LF)", Action::EolUnix),
                Item::new("Macintosh (CR)", Action::EolMac),
            ],
        ),
        Item::submenu(
            "Blank Operations",
            vec![
                Item::new("Trim Trailing Space", Action::TrimTrailing),
                Item::new("Trim Leading Space", Action::TrimLeading),
                Item::new("Trim Leading and Trailing Space", Action::TrimBoth),
                Item::new("EOL to Space", Action::EolToSpace),
                Item::new("Trim both and EOL to Space", Action::TrimAll),
                Item::separator(),
                Item::new("TAB to Space", Action::TabsToSpaces),
                Item::new("Space to TAB (All)", Action::SpacesToTabsAll),
                Item::new("Space to TAB (Leading)", Action::SpacesToTabsLeading),
            ],
        ),
        // Notepad++'s `Paste Special`: the flavours of the clipboard that are
        // not plain text. `Paste RTF Content` is the one row missing, and the
        // manual says why -- nothing on Linux puts RTF on the clipboard, and
        // the library behind the other four cannot read it.
        Item::submenu(
            "Paste Special",
            vec![
                Item::new("Paste HTML Content", Action::PasteHtml),
                Item::separator(),
                Item::new("Copy Binary Content", Action::CopyBinary),
                Item::new("Cut Binary Content", Action::CutBinary),
                Item::new("Paste Binary Content", Action::PasteBinary),
            ],
        ),
        Item::submenu(
            "On Selection",
            vec![
                Item::new("Open File", Action::OpenSelectedFile),
                Item::new(
                    "Open Containing Folder in Explorer",
                    Action::OpenSelectedFolder,
                ),
                Item::separator(),
                Item::new("Redact Selection", Action::RedactSelection),
                Item::separator(),
                Item::new("Search on Internet", Action::SearchOnInternet),
                Item::new("Change Search Engine...", Action::ChangeSearchEngine),
            ],
        ),
        Item::separator(),
        Item::submenu(
            "Multi-select All",
            multi_select_items(Action::MultiSelectAll),
        ),
        Item::submenu(
            "Multi-select Next",
            multi_select_items(Action::MultiSelectNext),
        ),
        Item::new(
            "Undo the Latest Added Multi-Select",
            Action::MultiSelectUndo,
        ),
        Item::new(
            "Skip Current & Go to Next Multi-select",
            Action::MultiSelectSkip,
        ),
        Item::separator(),
        Item::new("Column Mode...", Action::ColumnMode),
        Item::new("Column Editor...", Action::ColumnEditor),
        // The manual puts this on a second tab of the dialog above. There is no
        // tab here in either front-end, so it is the row beside it, asking the
        // same one line of text for a different answer.
        Item::new("Column Editor: Insert Number...", Action::InsertNumber),
        Item::new("Character Panel", Action::CharPanel),
        Item::new("Clipboard History", Action::ClipboardHistory),
        // Notepad++'s own pair, and in its own menu: the resource puts them at
        // the end of Edit, between the macro and read-only rows, not in View
        // where a layout row would be expected.
        Item::new("Text Direction RTL", Action::TextDirectionRtl),
        Item::new("Text Direction LTR", Action::TextDirectionLtr),
        Item::separator(),
        Item::submenu(
            "Read-Only in Neko++",
            vec![
                Item::new("Read-Only on Current Document", Action::ReadOnlyCurrent),
                Item::new("Read-Only for All Documents", Action::ReadOnlyAll),
                Item::new(
                    "Clear Read-Only for All Documents",
                    Action::ClearReadOnlyAll,
                ),
            ],
        ),
        Item::separator(),
        Item::submenu("Motions", motion_items()),
    ]
}

/// The rows of the Line Operations submenu.
///
/// The fourteen sorts are three groups of seven separated by rules, which is how
/// Notepad++ lays them out: the ascending orders, then the descending ones, with
/// the three non-sort rows above them.
pub fn line_operation_items() -> Vec<Item> {
    let mut items = vec![
        Item::new("Remove Current Line", Action::DeleteLine),
        Item::new("Duplicate Current Line", Action::DuplicateLine),
        Item::new("Remove Duplicate Lines", Action::DedupeAll),
        Item::new(
            "Remove Consecutive Duplicate Lines",
            Action::DedupeConsecutive,
        ),
        Item::new("Split Lines", Action::SplitLines),
        Item::new("Join Lines", Action::JoinLines),
        Item::new("Move Up Current Line", Action::MoveLineUp),
        Item::new("Move Down Current Line", Action::MoveLineDown),
        Item::new("Remove Empty Lines", Action::RemoveEmpty),
        Item::new(
            "Remove Empty Lines (Containing Blank characters)",
            Action::RemoveEmptyWithBlank,
        ),
        Item::new("Insert Blank Line Above Current", Action::InsertBlankAbove),
        Item::new("Insert Blank Line Below Current", Action::InsertBlankBelow),
        Item::new("Reverse Line Order", Action::ReverseLineOrder),
        Item::new("Randomize Line Order", Action::RandomizeLineOrder),
        Item::separator(),
    ];
    let ascending = [
        ("Sort Lines Lexicographically Ascending", Sort::LexAsc),
        (
            "Sort Lines Lex. Ascending Ignoring Case",
            Sort::LexAscIgnoreCase,
        ),
        ("Sort Lines In Locale Order Ascending", Sort::LocaleAsc),
        ("Sort Lines As Integers Ascending", Sort::IntegerAsc),
        (
            "Sort Lines As Decimals (Comma) Ascending",
            Sort::DecimalCommaAsc,
        ),
        (
            "Sort Lines As Decimals (Dot) Ascending",
            Sort::DecimalDotAsc,
        ),
        ("Sort Lines By Length Ascending", Sort::LengthAsc),
    ];
    let descending = [
        ("Sort Lines Lexicographically Descending", Sort::LexDesc),
        (
            "Sort Lines Lex. Descending Ignoring Case",
            Sort::LexDescIgnoreCase,
        ),
        ("Sort Lines In Locale Order Descending", Sort::LocaleDesc),
        ("Sort Lines As Integers Descending", Sort::IntegerDesc),
        (
            "Sort Lines As Decimals (Comma) Descending",
            Sort::DecimalCommaDesc,
        ),
        (
            "Sort Lines As Decimals (Dot) Descending",
            Sort::DecimalDotDesc,
        ),
        ("Sort Lines By Length Descending", Sort::LengthDesc),
    ];
    for (label, sort) in ascending {
        items.push(Item::new(label, Action::SortLines(sort)));
    }
    items.push(Item::separator());
    for (label, sort) in descending {
        items.push(Item::new(label, Action::SortLines(sort)));
    }
    items
}

/// The four matching rules, as rows of a multi-select submenu.
///
/// `make` is the action constructor, so the two submenus share one list and
/// cannot drift apart.
pub fn multi_select_items(make: fn(MatchMode) -> Action) -> Vec<Item> {
    // The four labels are Notepad++'s, and the first one names how the needle
    // is taken -- the whole word under the caret -- not what the matches must
    // be: the manual's own description of it says the matches are found
    // "regardless of whether the other matches are a whole word or not", and
    // that is `whole_word: false`. Read as a pair of switches, the four rows
    // are then the four combinations, and no two of them answer alike.
    let modes = [
        (
            "Ignore Case & Whole Word",
            MatchMode {
                match_case: false,
                whole_word: false,
            },
        ),
        (
            "Match Case Only",
            MatchMode {
                match_case: true,
                whole_word: false,
            },
        ),
        (
            "Match Whole Word Only",
            MatchMode {
                match_case: false,
                whole_word: true,
            },
        ),
        (
            "Match Case & Whole Word",
            MatchMode {
                match_case: true,
                whole_word: true,
            },
        ),
    ];
    modes
        .into_iter()
        .map(|(label, mode)| Item::new(label, make(mode)))
        .collect()
}

pub fn file_items(recent: &[String], submenu: bool) -> Vec<Item> {
    let mut items = vec![
        Item::new("New", Action::New),
        Item::new("Open...", Action::Open),
    ];
    if !recent.is_empty() {
        let mut rows = Vec::with_capacity(recent.len() + 3);
        for (index, name) in recent.iter().enumerate() {
            rows.push(Item::new(name.clone(), Action::OpenRecent(index)));
        }
        // The manual's three rows about the list, in its order: the newest
        // closed file, all of them, then the row that empties it. "Restore"
        // names the file it will open in the row itself when the menu can show
        // one; the submenu here is flat, so the row opens the newest that no tab
        // holds.
        rows.push(Item::new(
            "Restore Recent Closed File",
            Action::RestoreRecent,
        ));
        rows.push(Item::new(
            "Open All Recent Files",
            Action::OpenAllRecent,
        ));
        rows.push(Item::new("Clear Recent", Action::ClearRecent));
        // The manual's In Submenu checkbox: the same rows, one level down. A
        // submenu and not a shortened list, because the File menu is thirteen
        // rows long before the list starts and a user who asked for thirty
        // entries asked for them somewhere other than there.
        items.push(Item::separator());
        match submenu {
            true => items.push(Item::submenu("Recent Files", rows)),
            false => items.extend(rows),
        }
    }
    items.push(Item::separator());
    // Notepad++ puts the three ways of reaching a file's folder in a submenu,
    // because on Windows they are three different programs. They are three
    // different programs here too, so the submenu is not decoration.
    items.push(Item::submenu(
        "Open Containing Folder",
        vec![
            Item::new("Explorer", Action::OpenContainingFolder),
            Item::new("cmd", Action::OpenContainingFolderCmd),
            Item::new("PowerShell", Action::OpenContainingFolderPowerShell),
            Item::separator(),
            Item::new("Folder as Workspace", Action::FolderAsWorkspace),
        ],
    ));
    items.push(Item::new("Open in Default Viewer", Action::OpenInDefaultViewer));
    items.push(Item::new(
        "Open Folder as Workspace...",
        Action::OpenFolderAsWorkspace,
    ));
    items.push(Item::new("Reload from Disk", Action::Reload));
    items.push(Item::new("Save", Action::Save));
    items.push(Item::new("Save As...", Action::SaveAs));
    items.push(Item::new("Save a Copy As...", Action::SaveCopyAs));
    items.push(Item::new("Save All", Action::SaveAll));
    items.push(Item::new("Rename...", Action::Rename));
    items.push(Item::new("Close", Action::CloseTab));
    items.push(Item::new("Close All", Action::CloseAll));
    items.push(Item::submenu(
        "Close Multiple Documents",
        vec![
            Item::new("Close All but Active Document", Action::CloseOthers),
            Item::new("Close All but Pinned Documents", Action::CloseAllButPinned),
            Item::new("Close All to the Left", Action::CloseToLeft),
            Item::new("Close All to the Right", Action::CloseToRight),
            Item::new("Close All Unchanged", Action::CloseAllUnchanged),
        ],
    ));
    items.push(Item::new("Move to Recycle Bin", Action::MoveToTrash));
    items.push(Item::separator());
    items.push(Item::new("Load Session...", Action::LoadSession));
    items.push(Item::new("Save Session...", Action::SaveSession));
    items.push(Item::separator());
    items.push(Item::new("Print...", Action::Print));
    items.push(Item::new("Print Now", Action::PrintNow));
    items.push(Item::separator());
    items.push(Item::new("Exit", Action::Exit));
    items
}

/// The Settings menu's rows.
///
/// Notepad++'s shape: three dialogs, a rule, the two imports, a rule, and the
/// context menu editor.
///
/// One deviation, and it is deliberate. Notepad++'s Shortcut Mapper dialog has
/// Import and Export buttons along its bottom edge; this editor has no such
/// dialog, so the two commands that would be those buttons are rows under
/// `Shortcut Mapper` instead. They are the same two operations in the same
/// place, one level down, and the alternative was dropping them.
///
/// `themes` is the list of themes in the order the preference row steps through
/// them, which is the front-end's to know: the fifty names, their order and their
/// labels belong to the settings, and a menu builder that assumed them would be
/// the second copy of that list. `Action::Theme(n)` carries the position in this
/// slice, so the two agree by construction.
///
/// `interface_languages` is the same shape for the translations: `("", "English")`
/// first, then one row per localization file, in the order the Preferences
/// Language row offers them. Empty means "this front-end has no list to offer",
/// and then the submenu is not there at all rather than an empty arrow. The two
/// submenus stand together under Preferences because they are the same kind of
/// decision -- how the window looks and what it says -- and both are a list to
/// choose from, which is what the Language menu above them already does for the
/// document.
pub fn settings_items(
    themes: &[&str],
    interface_languages: &[(String, String)],
) -> Vec<Item> {
    let languages = interface_language_rows(interface_languages);
    let mut items = vec![
        Item::new("Preferences...", Action::Preferences),
        Item::new("Style Configurator...", Action::StyleConfigurator),
    ];
    if !languages.is_empty() {
        items.push(Item::submenu("Languages", languages));
    }
    items.extend(vec![
        Item::submenu(
            "Theme",
            themes
                .iter()
                .enumerate()
                .map(|(index, label)| Item::new(*label, Action::Theme(index)))
                .collect(),
        ),
        Item::submenu(
            "Shortcut Mapper",
            vec![
                Item::new("Open Shortcut Mapper...", Action::ShortcutMapper),
                Item::separator(),
                Item::new("Import Notepad++ Config...", Action::ImportNotepad),
                Item::new("Export Shortcuts...", Action::ExportShortcuts),
            ],
        ),
        Item::separator(),
        Item::submenu(
            "Import",
            vec![
                Item::new("Import plugin(s)...", Action::ImportPlugin),
                Item::new("Import style theme(s)...", Action::ImportTheme),
            ],
        ),
        // The other direction of the same exchange, beside the import rather
        // than under it: a row that writes a file out belongs under no submenu
        // called Import. Notepad++ has no such row, because there a theme is a
        // file a reader copies by hand.
        Item::new("Export style theme...", Action::ExportTheme),
        Item::separator(),
        // Where a store the editor fills by itself is emptied. Notepad++ has no
        // such row because it has no such store.
        Item::new("Forget Learned Words", Action::ForgetLearnedWords),
        Item::new("Edit Popup ContextMenu", Action::EditContextMenu),
    ]);
    items
}

/// The `Languages` submenu: English on its own, then one submenu per letter.
///
/// Grouped for the same reason the Language menu above it is grouped, and by
/// the same rule: ninety localizations in one column is a menu taller than the
/// screen, and the editor draws no scroll bar in a dropdown. English is lifted
/// out of its letter and put first because a reader who picked a language they
/// cannot read has to be able to find their way back by position, not by
/// spelling.
///
/// The label decides the letter, not the file name: `Português (Brasil)` is a
/// `P` row, which is what a reader looking for it will scan for.
fn interface_language_rows(languages: &[(String, String)]) -> Vec<Item> {
    let mut rows: Vec<Item> = Vec::new();
    let mut rest: Vec<(String, usize)> = Vec::new();
    for (index, (file, label)) in languages.iter().enumerate() {
        if file.is_empty() {
            rows.push(Item::new(label.clone(), Action::InterfaceLanguage(index)));
            rows.push(Item::separator());
        } else {
            rest.push((label.clone(), index));
        }
    }
    rest.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    let mut groups: Vec<(char, Vec<Item>)> = Vec::new();
    for (label, index) in rest {
        let letter = label.chars().next().unwrap_or('?').to_ascii_uppercase();
        let row = Item::new(label, Action::InterfaceLanguage(index));
        match groups.last_mut() {
            Some((open, items)) if *open == letter => items.push(row),
            _ => groups.push((letter, vec![row])),
        }
    }
    for (letter, items) in groups {
        rows.push(Item::submenu(letter.to_string(), items));
    }
    rows
}

/// The rows Notepad++ keeps outside the letter groups.
///
/// `KIXtart` sits between the `J` and `L` groups, and `XML` and `YAML` follow
/// the `V` group. They are not filed under their own letters because Notepad++
/// added them after the grouped block was written and never moved them in.
const UNGROUPED: [&str; 3] = ["KIXtart", "XML", "YAML"];

/// The Language menu's rows.
///
/// Notepad++ does not list ninety-odd languages in one column: it groups them
/// under `A`, `B`, `C` and so on, which turns a menu taller than the screen into
/// a dozen short ones. The groups are built from the table rather than written
/// out, so adding a language to `LANGS` adds it to the right group.
///
/// The user-defined languages go under `User-Defined` for the same reason, and
/// the three commands that manage them go under `User Defined Language`.
pub fn language_items(names: &[String], problems: &[String]) -> Vec<Item> {
    language_items_with(names, problems, &[])
}

/// The same rows, with the running plugins that bring a lexer of their own.
///
/// A plugin's lexer is not a table -- this ABI has no export naming the language
/// it claims -- so the shell decides which documents wear it and the row says
/// the plugin's own `npp_name`. The submenu is only there when a plugin has
/// one: `Language > Plugin` with nothing under it would be a menu row that
/// promises a feature the installation does not have.
pub fn language_items_with(
    names: &[String],
    problems: &[String],
    plugins: &[(usize, String)],
) -> Vec<Item> {
    let mut items = vec![
        Item::new("None (Normal Text)", Action::LanguagePlain),
        Item::separator(),
    ];

    // One submenu per first letter, in the order the table lists them. The
    // table is grouped already, so this walks it once and starts a new submenu
    // whenever the letter changes.
    let mut groups: Vec<(char, Vec<Item>)> = Vec::new();
    for (index, spec) in nn_core::LANGS.iter().enumerate() {
        if UNGROUPED.contains(&spec.name) {
            continue;
        }
        let letter = spec.name.chars().next().unwrap_or('?').to_ascii_uppercase();
        let row = Item::new(spec.name, Action::LanguageBuiltIn(index));
        match groups.last_mut() {
            Some((open, rows)) if *open == letter => rows.push(row),
            _ => groups.push((letter, vec![row])),
        }
    }
    for (letter, rows) in groups {
        items.push(Item::submenu(letter.to_string(), rows));
    }

    // The ungrouped rows go where Notepad++ puts them: `KIXtart` after `J`,
    // `XML` and `YAML` after `V`. Inserting by letter keeps that true without
    // hard-coding positions that would drift if a group were ever added.
    for name in UNGROUPED {
        let Some(index) = nn_core::lang_by_name(name) else {
            continue;
        };
        let letter = name.chars().next().unwrap_or('?').to_ascii_uppercase();
        let at = items
            .iter()
            .position(|item| {
                item.children
                    .first()
                    .and_then(|row| row.label.chars().next())
                    .is_some_and(|first| first > letter)
            })
            .unwrap_or(items.len());
        items.insert(at, Item::new(name, Action::LanguageBuiltIn(index)));
    }

    items.push(Item::separator());
    items.push(Item::submenu(
        "User Defined Language",
        vec![
            Item::new("Define your language...", Action::DefineLanguage),
            Item::new("Open User Defined Language folder...", Action::OpenUdlFolder),
            // The folder the Function List reads its definitions from, opened
            // the same way and for the same reason: one file per language, and
            // a reader who wants one of their own has to put it there by hand.
            Item::new(
                "Open Function List folder...",
                Action::OpenFunctionListFolder,
            ),
            // The folders above are places to drop a file in by hand. These two
            // are the same exchange without leaving the editor: a definition
            // that came from somewhere lands in the folder, and the one in
            // front is written out as a document of its own.
            Item::new("Import a Language File...", Action::ImportLanguage),
            Item::new("Export the Language in Front...", Action::ExportLanguage),
            Item::new(
                "Notepad++ User Defined Languages Collection",
                Action::UdlCollection,
            ),
        ],
    ));
    // The installed languages are a submenu of their own, and the row exists
    // even when there are none so the menu does not change shape when the first
    // one is installed.
    let mut udl: Vec<Item> = names
        .iter()
        .enumerate()
        .map(|(index, name)| Item::new(name.clone(), Action::Language(index)))
        .collect();
    // A language the file held and the reader could not use keeps a row of its
    // own, greyed, after the ones that work -- Notepad++'s answer to a language
    // it cannot build, and the reason the row is not simply dropped: the reader
    // edited that file, and a menu that swallowed the entry would leave them
    // looking for a typo that is not there.
    for problem in problems {
        udl.push(Item::disabled(problem.clone()));
    }
    if udl.is_empty() {
        udl.push(Item::new("(none installed)", Action::NoOp));
    }
    items.push(Item::submenu("User-Defined", udl));
    if !plugins.is_empty() {
        // Named by the plugin, in inventory order, which is the order the
        // Plugins menu lists them in: one list, two menus.
        let rows: Vec<Item> = plugins
            .iter()
            .map(|(slot, name)| Item::new(name.clone(), Action::LanguagePlugin(*slot)))
            .collect();
        items.push(Item::submenu("Plugin", rows));
    }
    items
}

/// Whether two row lists say the same thing, at every depth.
///
/// The "did this change?" checks used to compare the top-level labels only,
/// which was enough while every row was a command. Now that the Language menu
/// keeps its user-defined languages in a submenu, a new language changes no
/// top-level label at all, and a shallow comparison would leave the menu
/// showing the old list.
pub fn same_rows(a: &[Item], b: &[Item]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.english == b.english
                && a.action == b.action
                && a.separator == b.separator
                && same_rows(&a.children, &b.children)
        })
}

/// The public view of `items`, and of everything under them.
pub fn row_items(items: &[Item]) -> Vec<RowItem> {
    items
        .iter()
        .map(|item| RowItem {
            label: item.label.clone(),
            shortcut: item.shortcut.clone(),
            action: item.action,
            separator: item.separator,
            children: row_items(&item.children),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The letter and where it stands, as a test says it.
    fn letters(labels: &[&str]) -> Vec<Option<(usize, char)>> {
        mnemonics(labels)
            .into_iter()
            .map(|letter| letter.map(|one| (one.at, one.letter)))
            .collect()
    }

    #[test]
    fn the_first_free_letter_is_the_one_that_presses_a_label() {
        assert_eq!(
            letters(&["New", "Open", "Save", "Save As"]),
            vec![
                Some((0, 'N')),
                Some((0, 'O')),
                Some((0, 'S')),
                // `Save As` cannot take `S` -- `Save` has it -- and takes the
                // `a` of its own second word instead.
                Some((1, 'a')),
            ]
        );
        // A label whose opening letter is taken falls to its next free one, and
        // case is not what decides: `Font` sees `File`'s `f`.
        assert_eq!(
            letters(&["File", "Font"]),
            vec![Some((0, 'F')), Some((1, 'o'))]
        );
        // A letter the label writes small stays small in the answer.
        assert_eq!(letters(&["wrap"]), vec![Some((0, 'w'))]);
    }

    #[test]
    fn a_separator_claims_nothing_and_a_taken_letter_is_skipped() {
        // The empty label is a separator: it takes no letter and gives none.
        assert_eq!(
            letters(&["Cut", "", "Copy"]),
            vec![Some((0, 'C')), None, Some((1, 'o'))]
        );
        // A row whose every letter is taken answers nothing rather than
        // inventing one.
        assert_eq!(letters(&["abc", "aaa"]), vec![Some((0, 'a')), None]);
        // Only a letter or a digit can be pressed: the `&` is passed over.
        assert_eq!(
            letters(&["&File", "  x"]),
            vec![Some((1, 'F')), Some((2, 'x'))]
        );
    }

    /// The `User-Defined` submenu of the Language menu.
    fn user_defined(names: &[String], problems: &[String]) -> Vec<Item> {
        language_items(names, problems)
            .into_iter()
            .find(|item| item.english == "User-Defined")
            .expect("the submenu is always there")
            .children
    }

    #[test]
    fn a_language_that_could_not_be_read_keeps_a_greyed_row() {
        let names = ["Logfile".to_string()];
        let problems = [
            "`<UserLang>` number 2 has no name".to_string(),
            "userDefineLang.xml could not be read".to_string(),
        ];
        let rows = user_defined(&names, &problems);
        // The installed language first, then one row per fault, in file order:
        // a reader whose second entry is broken still sees the first one work.
        assert_eq!(rows.len(), 3);
        assert!(rows[0].enabled, "an installed language can be picked");
        assert_eq!(rows[0].label, "Logfile");
        for (row, sentence) in rows[1..].iter().zip(&problems) {
            assert!(!row.enabled, "{}", row.label);
            assert_eq!(&row.label, sentence);
            // Greyed rather than dropped, and nothing else: a row that cannot
            // run has no command behind it to run by accident.
            assert_eq!(row.action, Action::NoOp);
            assert!(!row.separator);
        }
    }

    #[test]
    fn a_fault_with_no_language_beside_it_is_still_a_row() {
        let rows = user_defined(&[], &["userDefineLang.xml could not be read".to_string()]);
        // Not "(none installed)": there is something to say, so the note that
        // would be a lie is the one thing that is left out.
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "userDefineLang.xml could not be read");
        assert!(!rows[0].enabled);
        assert!(user_defined(&[], &[])[0].enabled, "nothing installed still says so");
    }

    #[test]
    fn the_language_menu_offers_ms_dos_style_under_m() {
        // The row the plan's sweep called missing: a language whose rules live
        // in `nn_core::nfo` rather than in a keyword table still has to be a row
        // in the menu both shells build.
        let items = language_items(&[], &[]);
        let group = items
            .iter()
            .find(|item| item.label == "M")
            .expect("the `M` group");
        let row = group
            .children
            .iter()
            .find(|row| row.label == "MS-DOS Style")
            .expect("the release note's row");
        assert!(row.enabled);
        // The row is the table's index, so choosing it gives the language the
        // file's suffix also names.
        let index = nn_core::lang_by_name("MS-DOS Style").expect("the table has it");
        assert_eq!(row.action, Action::LanguageBuiltIn(index));
        // And the label is the name a session writes and `Language::by_name`
        // reads back, rather than a translation of it.
        assert_eq!(row.label, nn_core::LANGS[index].name);
    }

    #[test]
    fn a_press_folds_the_case_of_the_letter_it_names() {
        let letters = mnemonics(["Save"]);
        let letter = letters[0].expect("a letter");
        assert!(letter.answers('s'));
        assert!(letter.answers('S'));
        assert!(!letter.answers('a'));
    }

    #[test]
    fn the_bar_gives_every_title_a_letter_of_its_own() {
        let tree = menus(Contents::default());
        let titles: Vec<&str> =
            tree.iter().map(|menu| menu.title.as_str()).collect();
        let letters = mnemonics(&titles);
        assert_eq!(letters.len(), 13);
        let mut seen: Vec<char> = Vec::new();
        for (title, letter) in titles.iter().zip(&letters) {
            let letter =
                letter.unwrap_or_else(|| panic!("{title} has no letter"));
            assert!(
                !seen.contains(&fold(letter.letter)),
                "{title} repeats a letter"
            );
            seen.push(fold(letter.letter));
        }
        assert_eq!(seen.len(), 13, "thirteen titles, thirteen letters");
    }

    /// Every row of `rows` whose action is `wanted`, flattened over submenus.
    fn actions_in(rows: &[Item]) -> Vec<Action> {
        let mut found = Vec::new();
        for row in rows {
            if row.separator {
                continue;
            }
            found.push(row.action);
            found.extend(actions_in(&row.children));
        }
        found
    }

    #[test]
    fn the_four_multi_select_rows_are_the_four_combinations() {
        // The manual's four rows, in its order, and each one a different answer:
        // a reader who picks "Ignore Case & Whole Word" and one who picks
        // "Whole Word Only" must not get the same selection twice.
        let rows = multi_select_items(Action::MultiSelectAll);
        let labels: Vec<&str> = rows.iter().map(|row| row.english.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Ignore Case & Whole Word",
                "Match Case Only",
                "Match Whole Word Only",
                "Match Case & Whole Word"
            ]
        );
        let modes: Vec<(bool, bool)> = rows
            .iter()
            .map(|row| match row.action {
                Action::MultiSelectAll(mode) => (mode.match_case, mode.whole_word),
                other => panic!("a mode row answered {other:?}"),
            })
            .collect();
        assert_eq!(
            modes,
            [(false, false), (true, false), (false, true), (true, true)],
            "the four rows are the two switches taken together"
        );
        // The same four answers are what `Multi-select Next` offers, built by
        // the same function, so the two submenus cannot drift.
        let next = multi_select_items(Action::MultiSelectNext);
        assert_eq!(next.len(), rows.len());
        for (one, other) in rows.iter().zip(&next) {
            assert_eq!(one.english, other.english);
            assert_ne!(one.action, other.action, "All and Next are one row each");
        }
    }

    #[test]
    fn the_edit_menu_carries_the_two_submenus_and_the_two_lone_rows() {
        let bars = menus(Contents::default());
        let edit = bars
            .iter()
            .find(|menu| menu.english == "Edit")
            .expect("the bar always has Edit");
        let actions = actions_in(&edit.items);
        for mode in [
            MatchMode {
                match_case: false,
                whole_word: false,
            },
            MatchMode {
                match_case: true,
                whole_word: false,
            },
            MatchMode {
                match_case: false,
                whole_word: true,
            },
            MatchMode {
                match_case: true,
                whole_word: true,
            },
        ] {
            assert!(actions.contains(&Action::MultiSelectAll(mode)), "{mode:?} is not on All");
            assert!(actions.contains(&Action::MultiSelectNext(mode)), "{mode:?} is not on Next");
        }
        assert!(actions.contains(&Action::MultiSelectUndo));
        assert!(actions.contains(&Action::MultiSelectSkip));
    }

    #[test]
    fn a_plugin_with_a_lexer_gets_a_language_row_of_its_own() {
        // No plugin, no submenu: a `Plugin` group with nothing in it would be a
        // row promising a colouring the installation cannot give.
        let plain = language_items_with(&[], &[], &[]);
        assert!(!plain.iter().any(|item| item.english == "Plugin"));
        // One plugin that exports a lexer is one row, in the group, named by the
        // plugin and holding the slot the host is asked for.
        let plugins = [(2usize, "Lint".to_string())];
        let items = language_items_with(&[], &[], &plugins);
        let group = items
            .iter()
            .find(|item| item.english == "Plugin")
            .expect("the Plugin submenu");
        assert_eq!(group.children.len(), 1);
        assert_eq!(group.children[0].english, "Lint");
        assert_eq!(group.children[0].action, Action::LanguagePlugin(2));
        // The two submenus sit where the Language menu puts them: the five
        // built-in groups, then User-Defined, then Plugin.
        let udl = items
            .iter()
            .position(|item| item.english == "User-Defined")
            .expect("User-Defined");
        let at = items
            .iter()
            .position(|item| item.english == "Plugin")
            .expect("Plugin");
        assert!(at > udl, "Plugin comes after User-Defined");
        // And the name the action answers to is the plugin's, so a chord can be
        // given to a row whose slot moves.
        assert_eq!(Action::LanguagePlugin(2).name(), "language_plugin");
    }
    #[test]
    fn a_checked_row_wears_the_tick_and_an_unchecked_one_does_not() {
        // The plugin's own words either way, so a reader of the menu reads the
        // command it has, not the command the host thinks it has.
        assert_eq!(ticked("Minify", true), "\u{2714} Minify");
        assert_eq!(ticked("Minify", false), "Minify");
        assert_eq!(CHECKED, "\u{2714} ");
    }

}
