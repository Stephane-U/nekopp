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

//! Where the style tables live, and how a front-end reads them.
//!
//! `nn_core::stylers` is the model of a `stylers.xml`: a table per language,
//! each table a colour and three attributes per category. This module is the
//! layer above it that both shells would otherwise write twice -- the file the
//! set is kept in, the reading of it, and the install of a file a user picked.
//!
//! The set is named by a *stem*, not a path: `stylers` means
//! `<config>/npp/stylers.xml`, `stylers_dark` means the file beside it. That is
//! Notepad++'s own convention -- the file's name is the theme's name there too
//! -- and it is what makes the choice one word in `settings.txt` rather than a
//! path that a user who moves their home directory loses.
//!
//! Nothing here is required for the editor to work. A stem that names no file
//! reads as an empty set, every category of which resolves to the theme's own
//! slot, so a fresh install draws the colours it always drew.

use std::path::{Path, PathBuf};

use nn_core::stylers::Stylers;

use crate::settings::Settings;

/// The stem a set is read from when the settings name none.
///
/// The name Notepad++ uses, so a user who copies its `stylers.xml` into the
/// configuration directory is read without being told to rename anything.
pub const DEFAULT_STEM: &str = "stylers";

/// The file a stem names, under the configuration directory.
///
/// `None` when there is no configuration directory at all -- no `HOME` and no
/// `XDG_CONFIG_HOME` -- which is the same answer every other file this program
/// keeps gives, rather than an error: a shell with nowhere to write still runs.
pub fn path(stem: &str) -> Option<PathBuf> {
    nn_core::paths::config_file(&format!("{}.xml", stem_or_default(stem)))
}

/// The stem to use, given what the settings file said.
///
/// A blank or missing stem is the default rather than an empty file name: a
/// `style_set` line with nothing after it is a typo, and `.xml` in the
/// configuration directory is nobody's file.
pub fn stem_or_default(stem: &str) -> &str {
    let stem = stem.trim();
    if stem.is_empty() {
        DEFAULT_STEM
    } else {
        stem
    }
}

/// The set the settings name, read from disk.
///
/// Never fails: a file that is not there, or cannot be read, is an empty set,
/// and every colour falls back to the theme's. The set's own `name` is the stem
/// it was read from, so a save writes back where it came from.
pub fn load(stem: &str) -> Stylers {
    let stem = stem_or_default(stem);
    let Some(path) = path(stem) else {
        return Stylers::new(stem);
    };
    match read(&path) {
        Ok(set) => set,
        Err(_) => Stylers::new(stem),
    }
}

/// The set a settings file names, read from disk.
pub fn load_settings(settings: &Settings) -> Stylers {
    load(&settings.style_set)
}

/// The set one file holds.
///
/// A separate call from [`load`] because the Style Configurator's own save and a
/// user's chosen `stylers.xml` both name a file rather than a stem, and the
/// sentence a failure says is the same one in both shells.
pub fn read(path: &Path) -> Result<Stylers, String> {
    Stylers::read(path)
}

/// Copies `source` into place as the set `stem` names.
///
/// A copy rather than a parse and a re-render: a file written by Notepad++
/// carries rows this build has no slot for -- the `GlobalStyles` block, a
/// lexer's styles beyond the nine -- and a round trip through the model would
/// drop them silently. The bytes are put where they belong and the model is
/// read back from the copy, so what the editor draws is what the file says.
///
/// Answers the set as it now reads, which is what the caller needs to repaint;
/// a file that is not XML at all is refused by name and nothing is left behind.
pub fn install(source: &Path, stem: &str) -> Result<Stylers, String> {
    let stem = stem_or_default(stem);
    let Some(destination) = path(stem) else {
        return Err("No configuration directory to install into".to_string());
    };
    if source == destination {
        // The file is already the set: read it instead of copying it onto
        // itself, which would truncate it on some filesystems.
        return read(&destination);
    }
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Cannot create {}: {error}", parent.display()))?;
    }
    std::fs::copy(source, &destination).map_err(|error| {
        format!(
            "Cannot copy {} to {}: {error}",
            source.display(),
            destination.display()
        )
    })?;
    match read(&destination) {
        Ok(set) => Ok(set),
        Err(error) => {
            // Half a theme is worse than none: the file said nothing this build
            // could read, so it is taken back out rather than left to colour a
            // document with whatever survived.
            let _ = std::fs::remove_file(&destination);
            Err(error)
        }
    }
}

/// The language rows the Style Configurator offers: the named default first,
/// then the tables the set holds, in the order the file lists them.
///
/// A label rather than a key, because a dialog shows what a reader recognises:
/// `C++`, not `cplusplus`. The default is Notepad++'s own row and stands first
/// for the same reason it does there -- it is what a language with no table of
/// its own is drawn with.
pub fn rows(set: &Stylers) -> Vec<(String, String)> {
    let mut rows = vec![(
        stymied_label(&set.default).to_string(),
        set.default.name.clone(),
    )];
    for table in &set.tables {
        rows.push((stymied_label(table).to_string(), table.name.clone()));
    }
    rows
}

/// What a dialog calls a table: the label the file gave it, or its key.
fn stymied_label(table: &nn_core::stylers::LangStyles) -> &str {
    if table.label.trim().is_empty() {
        &table.name
    } else {
        &table.label
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::stylers::{Category, LangStyles, DEFAULT_LABEL};
    use nn_core::style;
    use nn_core::udl::Rgb8;

    /// A file with two tables and a named default, in Notepad++'s shape.
    const FILE: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <GlobalStyles>
        <WidgetStyle name="GlobalStyles" fgColor="1F1F1F" bgColor="FCFCFC" />
        <WidgetStyle name="Caret colour" fgColor="000000" />
    </GlobalStyles>
    <LexerStyles>
        <LexerType name="normal" desc="Normal Text" excluded="no">
            <WordsStyle name="DEFAULT" styleID="0" fgColor="1F1F1F" bgColor="FFFFFF" fontStyle="0" />
            <WordsStyle name="COMMENT" styleID="1" fgColor="008000" bgColor="FFFFFF" fontStyle="0" />
        </LexerType>
        <LexerType name="cpp" desc="C++" excluded="no">
            <WordsStyle name="KEYWORDS" styleID="5" fgColor="0000FF" bgColor="FFFFFF" fontStyle="1" />
        </LexerType>
    </LexerStyles>
</NotepadPlus>
"#;

    /// The tests that read the configuration directory take this, and put
    /// `XDG_CONFIG_HOME` back before they return: the variable is the whole
    /// process's, so two of them at once would see each other's folder.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A scratch configuration directory, removed when the test ends.
    struct Scratch {
        root: PathBuf,
        previous: Option<std::ffi::OsString>,
    }

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let root = std::env::temp_dir().join(format!(
                "npp-styles-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("a scratch directory");
            let previous = std::env::var_os("XDG_CONFIG_HOME");
            std::env::set_var("XDG_CONFIG_HOME", &root);
            Scratch { root, previous }
        }

        fn write(&self, name: &str, contents: &str) -> PathBuf {
            let app = self.root.join("npp");
            std::fs::create_dir_all(&app).expect("the app directory");
            let path = app.join(name);
            std::fs::write(&path, contents).expect("a file");
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(previous) => std::env::set_var("XDG_CONFIG_HOME", previous),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_stem_names_a_file_beside_the_settings() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let scratch = Scratch::new("path");
        let path = path("stylers_dark").expect("a configuration directory");
        assert_eq!(path, scratch.root.join("npp").join("stylers_dark.xml"));
    }

    #[test]
    fn a_blank_stem_is_the_default_one() {
        assert_eq!(stem_or_default(""), DEFAULT_STEM);
        assert_eq!(stem_or_default("   "), DEFAULT_STEM);
        assert_eq!(stem_or_default("stylers_dark"), "stylers_dark");
    }

    #[test]
    fn a_file_that_is_not_there_reads_as_an_empty_set() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _scratch = Scratch::new("absent");
        let set = load("stylers");
        assert_eq!(set.name, "stylers");
        assert!(set.tables.is_empty());
        assert!(set.default.is_empty());
        // And a colour asked of it is the theme's own.
        assert_eq!(
            set.resolve("C++", style::KEYWORD, Rgb8::new(1, 2, 3)),
            Rgb8::new(1, 2, 3)
        );
    }

    #[test]
    fn a_file_in_the_configuration_directory_is_read_under_its_stem() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let scratch = Scratch::new("read");
        scratch.write("stylers.xml", FILE);
        let set = load("stylers");
        assert_eq!(set.name, "stylers");
        assert_eq!(set.tables.len(), 1);
        assert_eq!(set.tables[0].label, "C++");
        assert_eq!(
            set.resolve("C++", style::KEYWORD, Rgb8::new(1, 2, 3)),
            Rgb8::new(0, 0, 0xFF)
        );
        assert_eq!(set.default.label, DEFAULT_LABEL);
    }

    #[test]
    fn the_settings_choose_the_stem() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let scratch = Scratch::new("settings");
        scratch.write("stylers_dark.xml", FILE);
        let mut settings = Settings::default();
        settings.style_set = "stylers_dark".to_string();
        let set = load_settings(&settings);
        assert_eq!(set.name, "stylers_dark");
        assert_eq!(set.tables.len(), 1);
    }

    #[test]
    fn an_installed_file_is_copied_whole_and_reads_back() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let scratch = Scratch::new("install");
        let source = scratch.root.join("chosen.xml");
        std::fs::write(&source, FILE).expect("the chosen file");
        let set = install(&source, "stylers").expect("an installed set");
        assert_eq!(set.name, "stylers");
        assert_eq!(set.tables.len(), 1);
        // The copy is the file's own bytes, not a re-render.
        let copied = std::fs::read_to_string(scratch.root.join("npp/stylers.xml")).expect("a copy");
        assert_eq!(copied, FILE);
    }

    #[test]
    fn a_source_that_cannot_be_read_is_refused_and_leaves_nothing() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let scratch = Scratch::new("refuse");
        let error = install(&scratch.root.join("missing.xml"), "stylers").expect_err("a refusal");
        assert!(error.contains("missing.xml"), "{error}");
        assert!(!scratch.root.join("npp/stylers.xml").exists());
    }

    #[test]
    fn installing_the_set_that_is_already_in_place_reads_it() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let scratch = Scratch::new("in-place");
        let path = scratch.write("stylers.xml", FILE);
        let set = install(&path, "stylers").expect("read, not copied onto itself");
        assert_eq!(set.tables.len(), 1);
        // And the file is still whole.
        let still = std::fs::read_to_string(&path).expect("a file");
        assert_eq!(still, FILE);
    }

    #[test]
    fn the_rows_offer_the_default_first_and_each_table_after_it() {
        let set = Stylers::parse(FILE, "stylers");
        let rows = rows(&set);
        assert_eq!(rows[0].0, DEFAULT_LABEL);
        assert_eq!(rows[0].1, "normal");
        assert_eq!(rows[1], ("C++".to_string(), "cplusplus".to_string()));
    }

    #[test]
    fn a_table_with_no_label_is_named_by_its_key() {
        let mut set = Stylers::parse(FILE, "stylers");
        set.tables[0].label = String::new();
        assert_eq!(rows(&set)[1].0, "cplusplus");
    }

    #[test]
    fn a_row_and_its_key_find_the_same_table() {
        // The dialog hands back one half of a pair, and both halves have to find
        // the table: a file carries a key, a reader recognises a label.
        let set = Stylers::parse(FILE, "stylers");
        let (label, key) = rows(&set)[1].clone();
        assert!(set.own(&label).is_some(), "{label}");
        assert!(set.own(&key).is_some(), "{key}");
        assert_eq!(set.own(&key).map(|t| t.label.as_str()), Some("C++"));
    }

    #[test]
    fn the_nine_categories_start_the_window_s_own_sixteen_slots() {
        // The Style Configurator shows one list of colours; the first nine are
        // these categories in this order, and the two drifting apart is what
        // this pins.
        use crate::theme::Slot;
        for (index, name) in nn_core::stylers::NAMES.iter().enumerate() {
            let slot = Slot::ALL[index];
            assert_eq!(
                slot.key().to_ascii_uppercase(),
                *name,
                "slot {index}"
            );
        }
        // And nothing past the ninth is a syntax style, so a dialog can draw the
        // nine from the set and the seven chrome colours from the theme.
        assert!(Slot::ALL[9..]
            .iter()
            .all(|slot| !nn_core::stylers::NAMES
                .iter()
                .any(|name| *name == slot.key().to_ascii_uppercase())));
    }

    #[test]
    fn a_category_is_taken_whole_from_the_nearer_table() {
        let mut set = Stylers::new("stylers");
        set.default
            .set(style::KEYWORD, Some(Category::new(Some(Rgb8::new(1, 1, 1)), None)));
        let mut table = LangStyles::new("cplusplus", "C++");
        table.set(style::KEYWORD, Some(Category::new(None, None).with_font_style(1)));
        set.tables.push(table);
        let category = set.category("C++", style::KEYWORD).expect("a category");
        assert!(category.bold);
        assert_eq!(category.foreground, None);
        // Which leaves the colour to the caller's own slot.
        assert_eq!(
            set.resolve("C++", style::KEYWORD, Rgb8::new(9, 9, 9)),
            Rgb8::new(9, 9, 9)
        );
    }
}
