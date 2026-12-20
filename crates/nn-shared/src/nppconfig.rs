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

//! Reading a Notepad++ installation's configuration directory.
//!
//! Three files matter. `config.xml` holds the theme, the default font and the
//! tab width; `shortcuts.xml` holds the shortcuts the user changed from the
//! defaults; `userDefineLang.xml` holds the user-defined languages. All three
//! are XML, and this crate parses only what it needs: elements with quoted
//! attributes, read by `nn_core::xml`. A file that is not there imports
//! nothing, because a user who never changed their shortcuts has no
//! `shortcuts.xml` and that is not an error.
//!
//! The import is deliberately partial. Notepad++ has commands this editor does
//! not, and settings with no counterpart here; those are counted and reported
//! rather than guessed at.
//!
//! What a shell can do with the result is not the same in both front-ends, so
//! it is passed in rather than assumed: see [`Honoured`].

use std::path::{Path, PathBuf};

use nn_core::run::RunCommand;
use nn_core::xml::{attribute, elements};
use nn_core::UdlSet;

use crate::action::Action;
use crate::keymap::Chord;
use crate::nppshortcuts::{commands_in, plugin_commands_in, shortcuts_in};
use crate::settings::{
    Settings, ThemeChoice, MAX_FONT_SIZE, MAX_TAB_WIDTH, MIN_FONT_SIZE, MIN_TAB_WIDTH,
};

/// What a front-end can do with an import.
///
/// The window draws its own text, so it uses the font size. A terminal's font
/// belongs to the terminal: importing one there would write a number nothing
/// reads while the status bar claimed the font had been imported. Everything
/// else the file carries the terminal keeps, user-defined languages included --
/// `nn_core`'s lexer is the same one in a cell grid, so a language imported
/// here highlights a document there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Honoured {
    /// Whether the shell draws text at the imported font size.
    pub font: bool,
    /// Whether the shell can keep a user-defined language.
    pub languages: bool,
}

impl Honoured {
    /// The window: everything the file carries.
    pub const EVERYTHING: Honoured = Honoured {
        font: true,
        languages: true,
    };

    /// The terminal: everything but the font, which is the terminal's to choose.
    pub const TERMINAL: Honoured = Honoured {
        font: false,
        languages: true,
    };
}

/// What a Notepad++ installation had to say.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Import {
    /// `Some(true)` when Notepad++ was in light mode.
    pub light: Option<bool>,
    /// The default font size, already converted from points to pixels.
    pub font_size: Option<f32>,
    /// The default face, as `fontName` spells it.
    ///
    /// Kept as the file spells it: whether this machine has that face is a
    /// question for the font database, which the import does not have.
    pub font_name: Option<String>,
    /// The global tab width.
    pub tab_width: Option<u16>,
    /// The shortcuts the user had changed, in file order.
    pub keymap: Vec<(Action, Chord)>,
    /// The saved Run commands the installation had, with their chords.
    ///
    /// Not a setting on its own, so `apply` merges them into the Run menu: the
    /// rows a user typed in Notepad++ arrive here as rows they can press, which
    /// is the half of the import a Linux user switching over would miss most.
    pub commands: Vec<(RunCommand, Option<Chord>)>,
    /// The plugin bindings the installation had, by name.
    ///
    /// A plugin's rows are its own words rather than menu command numbers, so
    /// they arrive as `(module, command, chord)` and `apply` puts them in the
    /// keymap: a plugin installed here under the same name gets its chord back.
    pub plugins: Vec<(String, String, Chord)>,
    /// Shortcut entries naming a command this build does not have.
    pub skipped: usize,
    /// The user-defined languages the installation had.
    ///
    /// Not a setting, so `apply` leaves it alone: the caller decides where the
    /// languages are stored, and this module only reads them.
    pub langs: UdlSet,
}

impl Import {
    /// Reads the configuration at `path`.
    ///
    /// `path` may be the Notepad++ directory or any of the three files, so a
    /// user who pastes the path they had open in a file manager still lands on
    /// the right thing.
    pub fn read(path: &Path) -> Import {
        let dir = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let mut import = Import::default();
        if let Ok(text) = std::fs::read_to_string(dir.join("config.xml")) {
            import.read_config(&text);
        }
        if let Ok(text) = std::fs::read_to_string(dir.join("shortcuts.xml")) {
            import.read_shortcuts(&text);
        }
        // The single document and the `userDefineLangs` folder beside it: a
        // Notepad++ installation keeps its languages in either, and an import
        // that read one of the two would be an import that lost half of them.
        import.langs = crate::udlfiles::load(dir);
        import
    }

    /// Reads the theme, font and tab width out of `config.xml`.
    fn read_config(&mut self, text: &str) {
        for element in elements(text, "GUIConfig") {
            match attribute(&element, "name") {
                Some("DarkMode") => {
                    if let Some(enable) = attribute(&element, "enable") {
                        self.light = Some(!enable.eq_ignore_ascii_case("yes"));
                    }
                }
                Some("TabSettings") => {
                    if let Some(width) = attribute(&element, "tabSize")
                        .and_then(|value| value.parse::<u16>().ok())
                    {
                        self.tab_width = Some(width.clamp(MIN_TAB_WIDTH, MAX_TAB_WIDTH));
                    }
                }
                _ => {}
            }
        }
        for element in elements(text, "WidgetStyle") {
            if attribute(&element, "name") != Some("Default Style") {
                continue;
            }
            // A `fontSize` that is not a number this program can lay out -- `NaN`
            // parses, and propagates through every clamp -- is ignored rather
            // than imported.
            if let Some(points) = attribute(&element, "fontSize")
                .and_then(|value| value.parse::<f32>().ok())
                .filter(|points| points.is_finite())
            {
                self.font_size = Some(points_to_pixels(points));
            }
            // `fontName` is the same row's other half: a reader who set their
            // editor to Consolas in Notepad++ gets Consolas here, or the
            // status bar's sentence about a face this machine has not got.
            if let Some(name) = attribute(&element, "fontName") {
                let name = name.trim();
                if !name.is_empty() {
                    self.font_name = Some(name.to_string());
                }
            }
        }
    }

    /// Reads the changed shortcuts out of `shortcuts.xml`.
    ///
    /// The scan and the command numbers are [`crate::nppshortcuts`]', because
    /// the check row reads a file with the same reader: a file that validates
    /// there has to be a file this import accepts.
    fn read_shortcuts(&mut self, text: &str) {
        let (bindings, skipped) = shortcuts_in(text);
        self.keymap.extend(bindings);
        self.skipped += skipped;
        self.commands.extend(commands_in(text));
        self.plugins.extend(plugin_commands_in(text));
    }

    /// Writes the import into `settings`, returning how many settings changed.
    ///
    /// Only what the file actually carried is touched, so importing a
    /// `shortcuts.xml` on its own leaves the theme alone. `honoured` decides
    /// which of those settings this shell can use: the font is skipped where
    /// the font is the terminal's, so a terminal import never writes a number
    /// its own shell would never read.
    pub fn apply(&self, settings: &mut Settings, honoured: Honoured) -> usize {
        let mut changed = 0;
        if let Some(light) = self.light {
            // An imported configuration names a palette, not a policy: it says
            // "dark mode was on", which is a choice, not "follow the desktop".
            let choice = if light {
                ThemeChoice::Light
            } else {
                ThemeChoice::Dark
            };
            if settings.theme != choice {
                settings.theme = choice;
                changed += 1;
            }
        }
        if let Some(size) = self.font_size {
            if honoured.font && settings.font_size != size {
                settings.font_size = size;
                changed += 1;
            }
        }
        if let Some(name) = &self.font_name {
            // Notepad++ calls the fontconfig alias nothing in particular; a
            // file that says `Courier New` on a machine without it is answered
            // by the view, which falls back and says so.
            if honoured.font && settings.font_family.as_deref() != Some(name.as_str()) {
                settings.font_family = Some(name.clone());
                changed += 1;
            }
        }
        if let Some(width) = self.tab_width {
            if settings.tab_width != width {
                settings.tab_width = width;
                changed += 1;
            }
        }
        // The Run menu first, because a command's chord is bound to the row the
        // command lands on: the number is the position in the list, which the
        // merge is what decides.
        for (command, chord) in &self.commands {
            let row = settings.runs.index_of(command);
            if row.is_none() {
                settings.runs.add(command.clone());
                changed += 1;
            }
            let Some(chord) = chord else { continue };
            let Some(row) = row.or_else(|| settings.runs.index_of(command)) else {
                continue;
            };
            let action = Action::RunSaved(row);
            if settings.keymap.lookup(chord) != Some(action) {
                settings.keymap.set(action, *chord);
                changed += 1;
            }
        }
        for (action, chord) in &self.keymap {
            if settings.keymap.lookup(chord) != Some(*action) {
                settings.keymap.set(*action, *chord);
                changed += 1;
            }
        }
        // The plugin bindings last, so a file that names a chord for both a menu
        // row and a plugin command leaves it with the plugin: that is the row
        // only this file can restore.
        for (module, command, chord) in &self.plugins {
            if settings
                .keymap
                .plugin_chord(module, command)
                .is_some_and(|held| held == *chord)
            {
                continue;
            }
            settings.keymap.set_plugin(module, command, *chord);
            changed += 1;
        }
        changed
    }

    /// A one-line description of what was found, for the status bar.
    ///
    /// A shell names what it is going to use, and says where the rest went:
    /// a terminal that answered `Imported font` would be claiming a change its
    /// reader cannot see. The count of settings the file did not name, and of
    /// commands this build does not have, are the two things a reader needs
    /// before deciding whether the import did what they meant.
    pub fn summary(&self, honoured: Honoured) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.light.is_some() {
            parts.push("theme".into());
        }
        if (self.font_size.is_some() || self.font_name.is_some()) && honoured.font {
            parts.push("font".into());
        }
        if self.tab_width.is_some() {
            parts.push("tab width".into());
        }
        if !self.keymap.is_empty() {
            parts.push(counted(self.keymap.len(), "shortcut"));
        }
        if !self.commands.is_empty() {
            parts.push(counted(self.commands.len(), "run command"));
        }
        if !self.langs.is_empty() && honoured.languages {
            parts.push(counted(self.langs.len(), "language"));
        }
        if parts.is_empty() {
            return "Notepad++ config: nothing to import".into();
        }
        let mut notes: Vec<String> = Vec::new();
        if self.skipped > 0 {
            notes.push(format!("{} skipped", self.skipped));
        }
        let mut left: Vec<String> = Vec::new();
        if (self.font_size.is_some() || self.font_name.is_some()) && !honoured.font {
            left.push("font".into());
        }
        if !self.langs.is_empty() && !honoured.languages {
            left.push(counted(self.langs.len(), "language"));
        }
        if !left.is_empty() {
            notes.push(format!("{} for the window", joined(&left)));
        }
        let mut out = format!("Imported {}", parts.join(", "));
        if !notes.is_empty() {
            out.push_str(&format!(" ({})", notes.join(", ")));
        }
        out
    }
}

/// `count` followed by `word`, pluralised when it is not one.
fn counted(count: usize, word: &str) -> String {
    if count == 1 {
        format!("{count} {word}")
    } else {
        format!("{count} {word}s")
    }
}

/// The items of `parts`, with `and` before the last one.
fn joined(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

/// Where Notepad++ keeps its configuration on this platform, when it can be
/// guessed.
///
/// Only Windows has a standard location. Elsewhere the user types the path,
/// which is the honest answer: a Linux user's Notepad++ lives under a Wine
/// prefix, and guessing which one would be worse than asking.
pub fn default_dir() -> String {
    if cfg!(target_os = "windows") {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata)
                .join("Notepad++")
                .display()
                .to_string();
        }
    }
    String::new()
}

/// Converts a point size to the pixel size the editor works in.
///
/// Notepad++ writes the font size in points, which is what its own dialog
/// shows. A point is 1/72 inch and this editor's size is in pixels at the
/// conventional 96 DPI, so the factor is 4/3.
fn points_to_pixels(points: f32) -> f32 {
    (points * 4.0 / 3.0).round().clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <GUIConfigs>
        <GUIConfig name="TabBar" dragAndDrop="yes" />
        <GUIConfig name="DarkMode" enable="yes" />
        <GUIConfig name="TabSettings" tabSize="8" replaceBySpace="no" />
    </GUIConfigs>
    <GlobalStyles>
        <WidgetStyle name="Default Style" fontName="Courier New" fontSize="12" />
        <WidgetStyle name="Current line background colour" fontSize="99" />
    </GlobalStyles>
</NotepadPlus>
"#;

    const SHORTCUTS: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <InternalCommands>
        <ScintillaKeys>
            <ScintKey ScintID="0" menuCmdID="41005" Ctrl="yes" Alt="no" Shift="no" Key="83" />
            <ScintKey ScintID="0" menuCmdID="43001" Ctrl="yes" Alt="no" Shift="no" Key="70" />
            <ScintKey ScintID="0" menuCmdID="99999" Ctrl="yes" Alt="no" Shift="no" Key="70" />
            <ScintKey ScintID="0" menuCmdID="41002" Ctrl="yes" Alt="yes" Shift="no" Key="79" />
        </ScintillaKeys>
    </InternalCommands>
</NotepadPlus>
"#;

    /// The same file with a Run menu in it, which is the half a user switching
    /// over notices: the commands they typed in Notepad++ are rows here.
    const RUN_COMMANDS: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <UserDefinedCommands>
        <Command name="Get PHP help" Ctrl="no" Alt="yes" Shift="yes" Key="112">http://www.php.net/$(CURRENT_WORD)</Command>
        <Command name="Compile" Ctrl="yes" Alt="no" Shift="no" Key="116">make -C $(CURRENT_DIRECTORY)</Command>
    </UserDefinedCommands>
</NotepadPlus>
"#;

    const LANGS: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <UserLang name="Logfile" ext="log" udlVersion="2.1">
        <KeywordLists>
            <Keywords name="Comments">00# 01 02 03 04 05</Keywords>
            <Keywords name="Keywords1">ERROR WARN</Keywords>
        </KeywordLists>
    </UserLang>
</NotepadPlus>
"#;

    fn chord(text: &str) -> Chord {
        Chord::parse(text).expect("chord parses")
    }

    #[test]
    fn the_run_commands_come_in_with_the_chords_they_carried() {
        let mut import = Import::default();
        import.read_shortcuts(RUN_COMMANDS);
        assert_eq!(import.commands.len(), 2);
        assert!(import.keymap.is_empty(), "the file names no shortcut");
        let mut settings = Settings::default();
        import.apply(&mut settings, Honoured::EVERYTHING);
        assert_eq!(settings.runs.len(), 2);
        assert_eq!(
            settings.runs.commands()[0].command,
            "http://www.php.net/$(CURRENT_WORD)"
        );
        // A command's chord is bound to the row the command landed on, which is
        // why the apply merges first and numbers after.
        let chord = Chord::parse("Ctrl+F5").expect("chord");
        assert_eq!(
            settings.keymap.lookup(&chord),
            Some(Action::RunSaved(1))
        );
        assert!(import.summary(Honoured::EVERYTHING).contains("2 run commands"));
        // Importing the same file again is not two of everything: the list is
        // a set of lines, and the summary stops claiming new rows.
        let again = import.apply(&mut settings, Honoured::EVERYTHING);
        assert_eq!(again, 0);
        assert_eq!(settings.runs.len(), 2);
    }

    #[test]
    fn the_theme_comes_from_the_dark_mode_flag() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        assert_eq!(import.light, Some(false));
    }

    #[test]
    fn dark_mode_off_is_the_light_theme() {
        let mut import = Import::default();
        import.read_config(r#"<GUIConfig name="DarkMode" enable="no" />"#);
        assert_eq!(import.light, Some(true));
    }

    #[test]
    fn the_font_size_is_converted_from_points() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        assert_eq!(import.font_size, Some(16.0));
    }

    #[test]
    fn only_the_default_style_sets_the_font() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        // The second WidgetStyle says 99; it is not the default style.
        assert_eq!(import.font_size, Some(16.0));
    }

    #[test]
    fn a_font_size_outside_the_range_is_clamped() {
        let mut import = Import::default();
        import.read_config(r#"<WidgetStyle name="Default Style" fontSize="400" />"#);
        assert_eq!(import.font_size, Some(MAX_FONT_SIZE));
    }

    #[test]
    fn the_tab_width_comes_from_the_tab_settings() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        assert_eq!(import.tab_width, Some(8));
    }

    #[test]
    fn a_tab_width_outside_the_range_is_clamped() {
        let mut import = Import::default();
        import.read_config(r#"<GUIConfig name="TabSettings" tabSize="99" />"#);
        assert_eq!(import.tab_width, Some(MAX_TAB_WIDTH));
    }

    #[test]
    fn a_shortcut_becomes_a_chord() {
        let mut import = Import::default();
        import.read_shortcuts(SHORTCUTS);
        assert_eq!(import.keymap[0], (Action::Save, chord("Ctrl+S")));
        assert_eq!(import.keymap[1], (Action::Find, chord("Ctrl+F")));
    }

    #[test]
    fn alt_is_read_as_well_as_ctrl() {
        let mut import = Import::default();
        import.read_shortcuts(SHORTCUTS);
        assert_eq!(import.keymap[2], (Action::Open, chord("Ctrl+Alt+O")));
    }

    #[test]
    fn a_command_this_build_does_not_have_is_counted_not_bound() {
        let mut import = Import::default();
        import.read_shortcuts(SHORTCUTS);
        assert_eq!(import.skipped, 1);
        assert_eq!(import.keymap.len(), 3);
    }

    #[test]
    fn a_key_outside_the_known_codes_is_skipped() {
        let mut import = Import::default();
        import.read_shortcuts(
            r#"<ScintKey menuCmdID="41005" Ctrl="yes" Alt="no" Shift="no" Key="255" />"#,
        );
        assert!(import.keymap.is_empty());
        assert_eq!(import.skipped, 0);
    }

    #[test]
    fn a_missing_file_imports_nothing() {
        let import = Import::read(Path::new("/nonexistent/notepad++"));
        assert_eq!(import, Import::default());
    }

    #[test]
    fn a_directory_holding_both_files_is_read_whole() {
        let dir = std::env::temp_dir().join("npp-config-both-test");
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("config.xml"), CONFIG).expect("config");
        std::fs::write(dir.join("shortcuts.xml"), SHORTCUTS).expect("shortcuts");
        let import = Import::read(&dir);
        assert_eq!(import.light, Some(false));
        assert_eq!(import.keymap.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn either_file_can_be_named_directly() {
        let dir = std::env::temp_dir().join("npp-config-file-test");
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("config.xml"), CONFIG).expect("config");
        let import = Import::read(&dir.join("config.xml"));
        assert_eq!(import.light, Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_holding_a_language_file_imports_it() {
        let dir = std::env::temp_dir().join("npp-config-langs-test");
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("userDefineLang.xml"), LANGS).expect("langs");
        let import = Import::read(&dir);
        assert_eq!(import.langs.len(), 1);
        assert_eq!(import.langs.names(), vec!["Logfile"]);
        assert_eq!(import.langs.by_extension(Path::new("a.log")), Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_language_folder_beside_the_file_is_imported_too() {
        let dir = std::env::temp_dir().join("npp-config-langfolder-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("userDefineLangs")).expect("temp dir");
        std::fs::write(dir.join("userDefineLang.xml"), LANGS).expect("langs");
        std::fs::write(
            dir.join("userDefineLangs").join("ini.xml"),
            r#"<NotepadPlus><UserLang name="Ini" ext="ini" /></NotepadPlus>"#,
        )
        .expect("a document");
        let import = Import::read(&dir);
        // Both places, the file's languages first: an installation that keeps
        // one language per document keeps them in the folder, and the import
        // has to bring them along.
        assert_eq!(import.langs.names(), vec!["Logfile", "Ini"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn applying_writes_every_setting_the_file_carried() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        import.read_shortcuts(SHORTCUTS);
        let mut settings = Settings::default();
        let changed = import.apply(&mut settings, Honoured::EVERYTHING);
        // Five, not seven: two of the three shortcuts already held the chord the
        // file names. The theme counts because the default follows the desktop
        // and the file names a palette, and the face counts because the file
        // names one and nothing had been chosen.
        assert_eq!(changed, 5);
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(settings.font_size, 16.0);
        assert_eq!(
            settings.font_family.as_deref(),
            Some("Courier New"),
            "the Default Style's fontName is the editor's face"
        );
        assert_eq!(settings.tab_width, 8);
        assert_eq!(settings.keymap.lookup(&chord("Ctrl+S")), Some(Action::Save));
        assert_eq!(
            settings.keymap.lookup(&chord("Ctrl+Alt+O")),
            Some(Action::Open)
        );
    }

    #[test]
    fn a_shell_that_does_not_draw_its_own_font_leaves_the_size_alone() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        let mut settings = Settings::default();
        let before = settings.font_size;
        let changed = import.apply(&mut settings, Honoured::TERMINAL);
        // The theme and the tab width, and not the font.
        assert_eq!(changed, 2);
        assert_eq!(settings.font_size, before);
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(settings.tab_width, 8);
    }

    #[test]
    fn applying_twice_changes_nothing_the_second_time() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        import.read_shortcuts(SHORTCUTS);
        let mut settings = Settings::default();
        import.apply(&mut settings, Honoured::EVERYTHING);
        assert_eq!(import.apply(&mut settings, Honoured::EVERYTHING), 0);
    }

    #[test]
    fn a_shortcut_file_alone_leaves_the_theme_alone() {
        let mut import = Import::default();
        import.read_shortcuts(SHORTCUTS);
        let mut settings = Settings {
            theme: ThemeChoice::Light,
            ..Settings::default()
        };
        import.apply(&mut settings, Honoured::EVERYTHING);
        assert_eq!(settings.theme, ThemeChoice::Light);
    }

    #[test]
    fn a_language_file_alone_leaves_the_settings_alone() {
        let import = Import {
            langs: UdlSet::parse(LANGS),
            ..Import::default()
        };
        let mut settings = Settings::default();
        let before = settings.clone();
        assert_eq!(import.apply(&mut settings, Honoured::EVERYTHING), 0);
        assert_eq!(settings, before);
    }

    #[test]
    fn the_summary_names_what_was_found() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        import.read_shortcuts(SHORTCUTS);
        assert_eq!(
            import.summary(Honoured::EVERYTHING),
            "Imported theme, font, tab width, 3 shortcuts (1 skipped)"
        );
    }

    #[test]
    fn a_terminal_summary_keeps_the_languages_and_leaves_the_font_to_the_window() {
        // The languages are a file both front-ends read, so a terminal takes them
        // with everything else; a font size is the one thing it cannot draw.
        let import = Import {
            font_size: Some(16.0),
            tab_width: Some(4),
            langs: UdlSet::parse(LANGS),
            ..Import::default()
        };
        assert_eq!(
            import.summary(Honoured::TERMINAL),
            "Imported tab width, 1 language (font for the window)"
        );
    }

    #[test]
    fn a_summary_lists_a_skip_and_what_was_left_out_together() {
        let import = Import {
            font_size: Some(16.0),
            tab_width: Some(4),
            skipped: 2,
            ..Import::default()
        };
        assert_eq!(
            import.summary(Honoured::TERMINAL),
            "Imported tab width (2 skipped, font for the window)"
        );
    }

    #[test]
    fn the_window_summary_counts_the_languages() {
        let import = Import {
            langs: UdlSet::parse(LANGS),
            ..Import::default()
        };
        assert_eq!(
            import.summary(Honoured::EVERYTHING),
            "Imported 1 language"
        );
    }

    #[test]
    fn an_empty_import_says_so() {
        assert_eq!(
            Import::default().summary(Honoured::TERMINAL),
            "Notepad++ config: nothing to import"
        );
    }

    #[test]
    fn one_shortcut_is_not_plural() {
        let mut import = Import::default();
        import.read_shortcuts(
            r#"<ScintKey menuCmdID="41005" Ctrl="yes" Alt="no" Shift="no" Key="83" />"#,
        );
        assert_eq!(
            import.summary(Honoured::EVERYTHING),
            "Imported 1 shortcut"
        );
    }
}
