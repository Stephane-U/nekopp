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

//! Reading and writing a Notepad++ installation's configuration.
//!
//! Two files matter. `config.xml` holds the theme and the default font;
//! `shortcuts.xml` holds the shortcuts the user changed from the defaults. Both
//! are XML, and this crate has no XML parser — but the subset needed is a
//! handful of elements with quoted attributes, so the reader below is a scanner
//! rather than a parser. It never fails: a file it cannot make sense of imports
//! nothing, and a file that is not there is not an error.
//!
//! The import is deliberately partial. Notepad++ has commands this editor does
//! not, and settings with no counterpart here; those are counted and reported
//! rather than guessed at.
//!
//! The export goes the other way and is partial for the same reason: a command
//! Notepad++ has no number for cannot be named in its file, so it is counted
//! and left out. What is written is a file Notepad++ reads back as the same
//! bindings, which is the only property worth having.

use std::path::{Path, PathBuf};

use nn_core::xml::{attribute, elements};
use nn_core::UdlSet;

use crate::keymap::Chord;
use crate::menu::Action;
use crate::settings::{
    Settings, ThemeChoice, MAX_FONT_SIZE, MAX_TAB_WIDTH, MIN_FONT_SIZE, MIN_TAB_WIDTH,
};

/// The two rows that write and check a `shortcuts.xml` live in `nn-shared`, so
/// the terminal offers them too. Re-exported for the window's call sites, which
/// reached them here before.
pub use nn_shared::nppshortcuts::{check, render_shortcuts, write_shortcuts, Check, Export};

use nn_shared::nppshortcuts::shortcuts_in;

/// What a Notepad++ installation had to say.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Import {
    /// `Some(true)` when Notepad++ was in light mode.
    pub light: Option<bool>,
    /// The default font size, already converted from points to pixels.
    pub font_size: Option<f32>,
    /// The global tab width.
    pub tab_width: Option<u16>,
    /// The shortcuts the user had changed, in file order.
    pub keymap: Vec<(Action, Chord)>,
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
    /// `path` may be the Notepad++ directory or either of the two files, so a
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
        if let Ok(text) = std::fs::read_to_string(dir.join("userDefineLang.xml")) {
            import.langs = UdlSet::parse(&text);
        }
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
            if let Some(points) = attribute(&element, "fontSize")
                .and_then(|value| value.parse::<f32>().ok())
            {
                self.font_size = Some(points_to_pixels(points));
            }
        }
    }

    /// Reads the changed shortcuts out of `shortcuts.xml`.
    ///
    /// The scan and the command numbers are `nn_shared::nppshortcuts`', because
    /// the terminal checks a file with the same reader: a file that validates
    /// there has to be a file this import accepts.
    fn read_shortcuts(&mut self, text: &str) {
        let (bindings, skipped) = shortcuts_in(text);
        self.keymap.extend(bindings);
        self.skipped += skipped;
    }

    /// Writes the import into `settings`, returning how many settings changed.
    ///
    /// Only what the file actually carried is touched, so importing a
    /// `shortcuts.xml` on its own leaves the theme alone.
    pub fn apply(&self, settings: &mut Settings) -> usize {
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
            if settings.font_size != size {
                settings.font_size = size;
                changed += 1;
            }
        }
        if let Some(width) = self.tab_width {
            if settings.tab_width != width {
                settings.tab_width = width;
                changed += 1;
            }
        }
        for (action, chord) in &self.keymap {
            if settings.keymap.lookup(chord) != Some(*action) {
                settings.keymap.set(*action, *chord);
                changed += 1;
            }
        }
        changed
    }

    /// A one-line description of what was found, for the status bar.
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.light.is_some() {
            parts.push("theme".into());
        }
        if self.font_size.is_some() {
            parts.push("font".into());
        }
        if self.tab_width.is_some() {
            parts.push("tab width".into());
        }
        if !self.keymap.is_empty() {
            let count = self.keymap.len();
            parts.push(format!(
                "{count} shortcut{}",
                if count == 1 { "" } else { "s" }
            ));
        }
        if !self.langs.is_empty() {
            let count = self.langs.len();
            parts.push(format!(
                "{count} language{}",
                if count == 1 { "" } else { "s" }
            ));
        }
        if parts.is_empty() {
            return "Notepad++ config: nothing to import".into();
        }
        let mut out = format!("Imported {}", parts.join(", "));
        if self.skipped > 0 {
            out.push_str(&format!(" ({} skipped)", self.skipped));
        }
        out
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

    fn chord(text: &str) -> Chord {
        Chord::parse(text).expect("chord parses")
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
    fn a_missing_file_imports_nothing() {
        let import = Import::read(Path::new("/nonexistent/notepad++"));
        assert_eq!(import, Import::default());
    }

    #[test]
    fn a_directory_holding_both_files_is_read_whole() {
        let dir = std::env::temp_dir().join("npp-import-test");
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
        let dir = std::env::temp_dir().join("npp-import-file-test");
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("config.xml"), CONFIG).expect("config");
        let import = Import::read(&dir.join("config.xml"));
        assert_eq!(import.light, Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn applying_writes_every_setting_the_file_carried() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        import.read_shortcuts(SHORTCUTS);
        let mut settings = Settings::default();
        let changed = import.apply(&mut settings);
        // Four, not five: two of the three shortcuts already held the chord the
        // file names. The theme counts because the default follows the desktop
        // and the file names a palette.
        assert_eq!(changed, 4);
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(settings.font_size, 16.0);
        assert_eq!(settings.tab_width, 8);
        assert_eq!(settings.keymap.lookup(&chord("Ctrl+S")), Some(Action::Save));
        assert_eq!(
            settings.keymap.lookup(&chord("Ctrl+Alt+O")),
            Some(Action::Open)
        );
    }

    #[test]
    fn applying_twice_changes_nothing_the_second_time() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        import.read_shortcuts(SHORTCUTS);
        let mut settings = Settings::default();
        import.apply(&mut settings);
        assert_eq!(import.apply(&mut settings), 0);
    }

    #[test]
    fn a_shortcut_file_alone_leaves_the_theme_alone() {
        let mut import = Import::default();
        import.read_shortcuts(SHORTCUTS);
        let mut settings = Settings {
            theme: ThemeChoice::Light,
            ..Settings::default()
        };
        import.apply(&mut settings);
        assert_eq!(settings.theme, ThemeChoice::Light);
    }

    #[test]
    fn the_summary_names_what_was_found() {
        let mut import = Import::default();
        import.read_config(CONFIG);
        import.read_shortcuts(SHORTCUTS);
        assert_eq!(
            import.summary(),
            "Imported theme, font, tab width, 3 shortcuts (1 skipped)"
        );
    }

    #[test]
    fn an_empty_import_says_so() {
        assert_eq!(
            Import::default().summary(),
            "Notepad++ config: nothing to import"
        );
    }

    #[test]
    fn one_shortcut_is_not_plural() {
        let mut import = Import::default();
        import.read_shortcuts(
            r#"<ScintKey menuCmdID="41005" Ctrl="yes" Alt="no" Shift="no" Key="83" />"#,
        );
        assert_eq!(import.summary(), "Imported 1 shortcut");
    }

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

    #[test]
    fn a_directory_holding_a_language_file_imports_it() {
        let dir = std::env::temp_dir().join("npp-import-langs-test");
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("userDefineLang.xml"), LANGS).expect("langs");
        let import = Import::read(&dir);
        assert_eq!(import.langs.len(), 1);
        assert_eq!(import.langs.names(), vec!["Logfile"]);
        assert_eq!(import.langs.by_extension(Path::new("a.log")), Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_summary_counts_the_languages() {
        let import = Import {
            langs: UdlSet::parse(LANGS),
            ..Import::default()
        };
        assert_eq!(import.summary(), "Imported 1 language");
    }

    #[test]
    fn a_language_file_alone_leaves_the_settings_alone() {
        let import = Import {
            langs: UdlSet::parse(LANGS),
            ..Import::default()
        };
        let mut settings = Settings::default();
        let before = settings.clone();
        assert_eq!(import.apply(&mut settings), 0);
        assert_eq!(settings, before);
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
}
