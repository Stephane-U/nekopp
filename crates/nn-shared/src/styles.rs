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

use nn_core::stylers::{Category, Stylers};
use nn_core::udl::Rgb8;
use nn_core::Style;

use crate::color::Rgb;
use crate::settings::Settings;
use crate::theme::{Slot, Theme};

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

/// Writes the theme and the tables out where `path` says, so they can be kept or
/// handed to someone.
///
/// The other half of [`install`], and the round trip that makes it worth having:
/// what is written is [`crate::theme::to_stylers`], which [`crate::theme::from_stylers`]
/// reads back as the theme it started from, so a file that leaves this editor and
/// comes back to it -- or goes to Notepad++ -- is the same look rather than a
/// flattened approximation of it.
///
/// The parent directory is made when it is not there: a reader who types
/// `~/themes/mine.xml` means the file to exist, not to be told the folder does
/// not. A name that is no name at all is refused before anything is touched,
/// because an empty field is a slip rather than a request to write somewhere
/// surprising.
pub fn export(set: &Stylers, theme: &Theme, path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("No file to export the theme to".to_string());
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("Cannot create {}: {error}", parent.display()))?;
        }
    }
    let document = crate::theme::to_stylers(theme, set);
    std::fs::write(path, document)
        .map_err(|error| format!("Cannot write {}: {error}", path.display()))
}

/// One pane of a Style Configurator: the theme's own colours, or one language's
/// table.
///
/// Both front-ends' configurators are one list with panes behind it, and which
/// panes exist is a fact about the set: the theme's sixteen colours, then one per
/// table the file names. Written once because a terminal and a window offering
/// different languages would be two answers to one question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pane {
    /// The sixteen colours the theme itself holds.
    Theme,
    /// A language's nine categories, named by the table's key (`python`).
    Language(String),
}

/// One row of a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// A theme colour, read from and written to the [`Theme`].
    Slot(Slot),
    /// A category of a language's table, read through the set and written to the
    /// table.
    Category(Style),
}

/// The three attributes a category carries.
///
/// They are the three bits of `stylers.xml`'s `fontStyle`, in the order a row
/// shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attribute {
    Bold,
    Italic,
    Underline,
}

impl Attribute {
    /// The letter the value column shows, lower case when it is not set.
    pub fn letter(self, set: bool) -> char {
        let letter = match self {
            Attribute::Bold => 'B',
            Attribute::Italic => 'I',
            Attribute::Underline => 'U',
        };
        if set {
            letter
        } else {
            letter.to_ascii_lowercase()
        }
    }

    /// The font-style bit `Category::with_font_style` reads.
    pub fn bit(self) -> u8 {
        match self {
            Attribute::Bold => 1,
            Attribute::Italic => 2,
            Attribute::Underline => 4,
        }
    }

    /// The attribute a letter names, for the key that toggles it.
    pub fn from_letter(letter: char) -> Option<Attribute> {
        match letter.to_ascii_lowercase() {
            'b' => Some(Attribute::Bold),
            'i' => Some(Attribute::Italic),
            'u' => Some(Attribute::Underline),
            _ => None,
        }
    }
}

/// The title of the theme pane.
pub const THEME_PANE_LABEL: &str = "Theme colours";

/// The panes a set offers, and which of them the document in front asks for.
///
/// The theme's colours are always first. Then one pane per table, in the file's
/// own order. The index is the pane of `language` when the file names it and `0`
/// otherwise: a reader who came in to change Python's keyword colour should not
/// have to walk to it, and a language with no table of its own has nothing of its
/// own to edit.
pub fn panes(set: &Stylers, language: Option<&str>) -> (Vec<Pane>, usize) {
    let wanted = language
        .and_then(|label| set.own(label))
        .and_then(|own| {
            set.tables
                .iter()
                .position(|table| table.name == own.name)
        })
        .map(|at| at + 1)
        .unwrap_or(0);
    let mut panes = vec![Pane::Theme];
    for table in &set.tables {
        panes.push(Pane::Language(table.name.clone()));
    }
    (panes, wanted)
}

/// What a pane is called, which is what a dialog's title shows.
pub fn pane_name(set: &Stylers, pane: &Pane) -> String {
    match pane {
        Pane::Theme => THEME_PANE_LABEL.to_string(),
        Pane::Language(key) => set
            .own(key)
            .map(|table| table.label.clone())
            .filter(|label| !label.trim().is_empty())
            .unwrap_or_else(|| key.clone()),
    }
}

/// How many rows a pane has.
///
/// The theme's sixteen, or a table's nine categories -- which are the theme's
/// first nine, in the same order, so one list of names serves both. The error
/// list's own table is the exception: its lexer paints seven classes the nine
/// categories cannot name, so its pane carries those seven under the nine.
pub fn rows_in(pane: &Pane) -> usize {
    match pane {
        Pane::Theme => Slot::ALL.len(),
        Pane::Language(key) if is_error_list(key) => nn_core::stylers::SLOTS,
        Pane::Language(_) => nn_core::stylers::COUNT,
    }
}

/// Whether a table's name is the error list's, which has seven rows below its
/// nine.
fn is_error_list(key: &str) -> bool {
    key.trim()
        .eq_ignore_ascii_case(nn_core::errorlist::LANGUAGE)
}

/// The style a language pane's row stands for: the nine categories, then the
/// seven error-list classes in [`nn_core::errorlist::STYLES`] order.
fn style_at(index: usize) -> Option<Style> {
    if index < nn_core::stylers::COUNT {
        return Some(index as Style);
    }
    nn_core::errorlist::STYLES
        .iter()
        .skip(1)
        .nth(index - nn_core::stylers::COUNT)
        .map(|(style, _)| *style)
}

/// The row at `index` of a pane.
pub fn row_at(pane: &Pane, index: usize) -> Option<Row> {
    if index >= rows_in(pane) {
        return None;
    }
    match pane {
        Pane::Theme => Slot::ALL.get(index).copied().map(Row::Slot),
        Pane::Language(_) => style_at(index).map(Row::Category),
    }
}

/// The name a row is drawn with: the theme slot's for a category, and the
/// error-list class's own where the row is one of the seven.
pub fn label(row: Row) -> &'static str {
    match row {
        Row::Slot(slot) => slot.label(),
        Row::Category(style) => {
            let error = if style >= nn_core::style::ERROR_PYTHON {
                nn_core::errorlist::name(style)
            } else {
                None
            };
            error
                .or_else(|| Slot::ALL.get(style as usize).map(|slot| slot.label()))
                .unwrap_or("Default text")
        }
    }
}
/// The category a table row stands for, as the set resolves it.
pub fn category(set: &Stylers, pane: &Pane, row: Row) -> Option<Category> {
    let Row::Category(style) = row else {
        return None;
    };
    let Pane::Language(key) = pane else {
        return None;
    };
    set.own(key).and_then(|table| table.category(style))
}

/// The colour a row is drawn with.
///
/// A theme slot is the theme's own. A category is the set's colour for that
/// language, category by category, and falls back to the theme's slot when the
/// file names none -- the same chain `Stylers::resolve` walks, asked for the
/// colour a swatch should be filled with rather than for a pixel.
pub fn colour(set: &Stylers, pane: &Pane, row: Row, theme: &Theme) -> Rgb {
    match row {
        Row::Slot(slot) => slot.get(theme),
        Row::Category(style) => {
            let fallback = Slot::ALL
                .get(style as usize)
                .map(|slot| slot.get(theme))
                .or_else(|| theme.error_color(style))
                .unwrap_or(theme.foreground);
            match category(set, pane, row).and_then(|category| category.colour()) {
                Some(colour) => Rgb::new(colour.r, colour.g, colour.b),
                None => fallback,
            }
        }
    }
}

/// The three attribute flags a row carries, in `B`/`I`/`U` order.
pub fn attributes(set: &Stylers, pane: &Pane, row: Row) -> [bool; 3] {
    let code = category(set, pane, row)
        .map(|category| category.font_style())
        .unwrap_or(0);
    [
        code & Attribute::Bold.bit() != 0,
        code & Attribute::Italic.bit() != 0,
        code & Attribute::Underline.bit() != 0,
    ]
}

/// The value a row shows: the hex, and for a category the three attribute
/// letters beside it.
pub fn value(set: &Stylers, pane: &Pane, row: Row, theme: &Theme) -> String {
    let color = colour(set, pane, row, theme);
    let hex = format!("#{:02X}{:02X}{:02X}", color.0, color.1, color.2);
    match row {
        Row::Slot(_) => hex,
        Row::Category(_) => {
            let [bold, italic, underline] = attributes(set, pane, row);
            format!(
                "{} {} {} {}",
                hex,
                Attribute::Bold.letter(bold),
                Attribute::Italic.letter(italic),
                Attribute::Underline.letter(underline)
            )
        }
    }
}

/// Records one category of the table `pane` names.
///
/// The dialog's write, in one place because both front-ends make it: a change of
/// colour keeps the attributes that were there, a change of attribute keeps the
/// colour, and a row the file does not name yet is created with the colour the
/// dialog was showing for it -- pressing `B` on an unnamed comment row must not
/// turn it black. Answers whether the row could be written at all, which is
/// `false` for the theme pane.
pub fn write(
    set: &mut Stylers,
    pane: &Pane,
    row: Row,
    colour: Option<Rgb>,
    code: Option<u8>,
    theme: &Theme,
) -> bool {
    let shown = self::colour(set, pane, row, theme);
    record(set, pane, row, |old| {
        let foreground = Some(match colour {
            Some(colour) => Rgb8::new(colour.0, colour.1, colour.2),
            None => old
                .colour()
                .unwrap_or_else(|| Rgb8::new(shown.0, shown.1, shown.2)),
        });
        let code = code.unwrap_or_else(|| old.font_style());
        let mut next = old.with_font_style(code);
        next.foreground = foreground;
        next
    })
}

/// Records the face a category is drawn in, keeping the rest of the row.
///
/// `None` is the document's own family, and it clears the attribute rather than
/// writing it empty, so a row a reader put back comes back as one that names no
/// face at all. The name is kept as typed: whether the machine has that face is
/// the renderer's question, and a stylers file that names a font this machine has
/// not installed is read back and drawn in the document's own face rather than
/// refused.
pub fn write_family(set: &mut Stylers, pane: &Pane, row: Row, family: Option<&str>) -> bool {
    record(set, pane, row, |old| old.with_family(family))
}

/// Records the size a category is drawn at, keeping the rest of the row.
///
/// In points, which is what `stylers.xml` carries and what the dialog shows. A
/// size of nothing -- zero, negative, past what a renderer would allocate a page
/// for -- clears the attribute instead of being written down.
pub fn write_size(set: &mut Stylers, pane: &Pane, row: Row, points: Option<f32>) -> bool {
    record(set, pane, row, |old| old.with_size(points))
}

/// Rewrites one category of the table `pane` names, giving `change` the row as
/// the file had it.
///
/// The one place that knows what a row the file never named looks like, and the
/// reason every field the change did not mention survives the write: a colour
/// edit keeps the background, the face and the size, and a face edit keeps the
/// colour. Answers `false` for the theme pane, which has no tables.
fn record(
    set: &mut Stylers,
    pane: &Pane,
    row: Row,
    change: impl FnOnce(Category) -> Category,
) -> bool {
    let Row::Category(style) = row else {
        return false;
    };
    let Pane::Language(key) = pane else {
        return false;
    };
    let old = set
        .own(key)
        .and_then(|table| table.category(style))
        .unwrap_or_default();
    set.table_mut(key).set(style, Some(change(old)));
    true
}

/// The keys a pane's rows answer to, which is what a dialog's hint line says.
pub fn hint(pane: &Pane) -> &'static str {
    match pane {
        Pane::Theme => "Up/Down select   Left/Right change   Tab tables   Esc close",
        Pane::Language(_) => "Left/Right colour   B I U attributes   Tab tables   Esc close",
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
            set.resolve("C++", style::KEYWORD, Rgb8::new(1, 2, 3), Rgb8::new(1, 2, 3)),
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
        // The row wins on the page the file was written for: a light one. The
        // same blue on a black page is refused by `MIN_CONTRAST`, which the
        // test below this one pins.
        assert_eq!(
            set.resolve("C++", style::KEYWORD, Rgb8::new(1, 2, 3), Rgb8::new(0xFF, 0xFF, 0xFF)),
            Rgb8::new(0, 0, 0xFF)
        );
        assert_eq!(set.default.label, DEFAULT_LABEL);
    }

    #[test]
    fn the_settings_choose_the_stem() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let scratch = Scratch::new("settings");
        scratch.write("stylers_dark.xml", FILE);
        let settings = Settings {
            style_set: "stylers_dark".to_string(),
            ..Settings::default()
        };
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

    /// A set with one error-list table and nothing in it.
    fn error_list() -> Stylers {
        let mut set = Stylers::new("stylers");
        set.tables.push(LangStyles::new(
            "errorlist",
            nn_core::errorlist::LANGUAGE,
        ));
        set
    }

    #[test]
    fn the_error_list_s_own_pane_has_its_seven_classes_under_the_nine() {
        let pane = Pane::Language("errorlist".to_string());
        assert_eq!(rows_in(&pane), nn_core::stylers::SLOTS);
        assert_eq!(rows_in(&pane), 16);
        // The nine come first, in the theme's order, so the two panes still
        // agree on them.
        for index in 0..nn_core::stylers::COUNT {
            let row = row_at(&pane, index).expect("a category row");
            assert_eq!(row, Row::Category(index as Style));
            assert_eq!(label(row), Slot::ALL[index].label());
        }
        // And the seven under them are the classes the lexer paints, named the
        // way Notepad++'s style file names them.
        for (index, (style, name)) in nn_core::errorlist::STYLES.iter().skip(1).enumerate() {
            let row = row_at(&pane, nn_core::stylers::COUNT + index).expect("an error row");
            assert_eq!(row, Row::Category(*style));
            assert_eq!(label(row), *name);
        }
        assert_eq!(row_at(&pane, 16), None);
        // A language whose lexer is not the error list keeps its nine.
        let python = Pane::Language("python".to_string());
        assert_eq!(rows_in(&python), nn_core::stylers::COUNT);
        assert_eq!(
            row_at(&python, nn_core::stylers::COUNT),
            None,
            "a category past the ninth is the error list's own"
        );
    }

    #[test]
    fn an_error_row_shows_the_theme_s_hue_until_the_table_names_one() {
        let set = error_list();
        let pane = Pane::Language("errorlist".to_string());
        let row = Row::Category(style::ERROR_GCC);
        assert_eq!(
            super::colour(&set, &pane, row, &Theme::DARK),
            Theme::DARK.errors[1]
        );
        assert_eq!(super::attributes(&set, &pane, row), [false; 3]);
        // A table that names it answers with its own colour, attributes and
        // all, and leaves the other six to the theme.
        let mut set = error_list();
        set.tables[0].set(
            style::ERROR_GCC,
            Some(Category::new(Some(Rgb8::new(0x11, 0x22, 0x33)), None)),
        );
        assert_eq!(
            super::colour(&set, &pane, row, &Theme::DARK),
            Rgb::new(0x11, 0x22, 0x33)
        );
        assert_eq!(
            super::colour(&set, &pane, Row::Category(style::ERROR_MS), &Theme::DARK),
            Theme::DARK.errors[2]
        );
    }

    #[test]
    fn writing_an_error_row_creates_it_in_the_table() {
        let mut set = error_list();
        let pane = Pane::Language("errorlist".to_string());
        let row = Row::Category(style::ERROR_DIFF_ADDITION);
        assert!(super::write(
            &mut set,
            &pane,
            row,
            Some(Rgb::new(0x0A, 0x0B, 0x0C)),
            Some(Attribute::Bold.bit()),
            &Theme::DARK
        ));
        let written = set.tables[0]
            .category(style::ERROR_DIFF_ADDITION)
            .expect("the row the dialog wrote");
        assert_eq!(written.colour(), Some(Rgb8::new(0x0A, 0x0B, 0x0C)));
        assert_eq!(written.font_style(), Attribute::Bold.bit());
        assert_eq!(super::attributes(&set, &pane, row), [true, false, false]);
        // The other six stayed unnamed, which is what the theme is for.
        assert!(set.tables[0].category(style::ERROR_MS).is_none());
    }

    /// A set with one Python table whose keyword colour is `colour`.
    fn python(colour: Rgb8) -> Stylers {
        let mut set = Stylers::new("stylers");
        let mut table = LangStyles::new("python", "Python");
        table.set(
            style::KEYWORD,
            Some(Category::new(Some(colour), None).with_font_style(Attribute::Bold.bit())),
        );
        set.tables.push(table);
        set
    }

    #[test]
    fn the_panes_are_the_theme_then_each_table_in_file_order() {
        let (panes, wanted) = super::panes(&python(Rgb8::new(1, 2, 3)), None);
        assert_eq!(
            panes,
            vec![
                Pane::Theme,
                Pane::Language("python".to_string()),
            ]
        );
        assert_eq!(wanted, 0, "no document language, so the theme's own colours");
        // A document whose language the file names opens on that table, by any
        // of the three names the model reads.
        for name in ["Python", "python", "python"] {
            let (_, wanted) = super::panes(&python(Rgb8::new(1, 2, 3)), Some(name));
            assert_eq!(wanted, 1, "{name}");
        }
        // One the file does not name has nothing of its own to edit.
        let (_, wanted) = super::panes(&python(Rgb8::new(1, 2, 3)), Some("Rust"));
        assert_eq!(wanted, 0);
    }

    #[test]
    fn a_pane_s_rows_are_the_theme_s_first_nine_or_its_sixteen() {
        assert_eq!(rows_in(&Pane::Theme), Slot::ALL.len());
        let pane = Pane::Language("python".to_string());
        assert_eq!(rows_in(&pane), nn_core::stylers::COUNT);
        for index in 0..rows_in(&pane) {
            let row = row_at(&pane, index).expect("a row");
            assert_eq!(row, Row::Category(index as Style));
            // The name of the theme's slot, so the two panes agree.
            assert_eq!(label(row), Slot::ALL[index].label());
        }
        assert_eq!(row_at(&pane, nn_core::stylers::COUNT), None);
        assert_eq!(
            row_at(&Pane::Theme, Slot::ALL.len() - 1),
            Some(Row::Slot(Slot::LineNumber))
        );
    }

    #[test]
    fn a_row_s_colour_is_the_set_s_then_the_theme_s() {
        let set = python(Rgb8::new(0x11, 0x22, 0x33));
        let pane = Pane::Language("python".to_string());
        assert_eq!(
            colour(&set, &pane, Row::Category(style::KEYWORD), &Theme::DARK),
            Rgb::new(0x11, 0x22, 0x33)
        );
        // A category the table does not name is the theme's slot for it.
        assert_eq!(
            colour(&set, &pane, Row::Category(style::STRING), &Theme::DARK),
            Slot::String.get(&Theme::DARK)
        );
        // And a theme row is the theme's own, whatever the set says.
        assert_eq!(
            colour(&set, &Pane::Theme, Row::Slot(Slot::Keyword), &Theme::DARK),
            Slot::Keyword.get(&Theme::DARK)
        );
    }

    #[test]
    fn a_value_names_the_three_attributes_only_on_a_table_s_row() {
        let set = python(Rgb8::new(0x11, 0x22, 0x33));
        let pane = Pane::Language("python".to_string());
        assert_eq!(
            value(&set, &pane, Row::Category(style::KEYWORD), &Theme::DARK),
            "#112233 B i u"
        );
        assert_eq!(
            value(&set, &Pane::Theme, Row::Slot(Slot::Keyword), &Theme::DARK),
            format!(
                "#{:02X}{:02X}{:02X}",
                Slot::Keyword.get(&Theme::DARK).0,
                Slot::Keyword.get(&Theme::DARK).1,
                Slot::Keyword.get(&Theme::DARK).2
            )
        );
    }

    #[test]
    fn writing_a_row_keeps_the_half_it_was_not_told_about() {
        let mut set = python(Rgb8::new(0x11, 0x22, 0x33));
        let pane = Pane::Language("python".to_string());
        let row = Row::Category(style::KEYWORD);
        // A colour change keeps the bold the file already had.
        assert!(write(
            &mut set,
            &pane,
            row,
            Some(Rgb::new(1, 2, 3)),
            None,
            &Theme::DARK
        ));
        let category = set
            .own("python")
            .and_then(|table| table.category(style::KEYWORD))
            .expect("a category");
        assert_eq!(category.foreground, Some(Rgb8::new(1, 2, 3)));
        assert!(category.bold);
        // An attribute change keeps the colour.
        assert!(write(&mut set, &pane, row, None, Some(0), &Theme::DARK));
        let category = set
            .own("python")
            .and_then(|table| table.category(style::KEYWORD))
            .expect("a category");
        assert_eq!(category.foreground, Some(Rgb8::new(1, 2, 3)));
        assert!(!category.bold);
        // The theme pane has no category to write.
        assert!(!write(
            &mut set,
            &Pane::Theme,
            Row::Slot(Slot::Keyword),
            None,
            Some(0),
            &Theme::DARK
        ));
    }

    #[test]
    fn a_row_with_a_face_keeps_it_through_an_edit_of_something_else() {
        // One row carrying every field a `WordsStyle` can: a colour, a second
        // colour, a face, a size and a bit. An edit of one of them is an edit of
        // that one.
        let mut set = Stylers::new("stylers");
        let mut table = LangStyles::new("python", "Python");
        table.set(
            style::KEYWORD,
            Some(
                Category::new(
                    Some(Rgb8::new(0x11, 0x22, 0x33)),
                    Some(Rgb8::new(0x01, 0x02, 0x03)),
                )
                .with_family(Some("DejaVu Sans Mono"))
                .with_size(Some(9.0))
                .with_font_style(Attribute::Bold.bit()),
            ),
        );
        set.tables.push(table);
        let pane = Pane::Language("python".to_string());
        let row = Row::Category(style::KEYWORD);
        let category = |set: &Stylers, pane: &Pane, row: Row| {
            category(set, pane, row).expect("a category")
        };

        // A colour keeps the background, the face, the size and the bit.
        assert!(write(
            &mut set,
            &pane,
            row,
            Some(Rgb::new(4, 5, 6)),
            None,
            &Theme::DARK
        ));
        let row_now = category(&set, &pane, row);
        assert_eq!(row_now.foreground, Some(Rgb8::new(4, 5, 6)));
        assert_eq!(row_now.background, Some(Rgb8::new(1, 2, 3)));
        assert_eq!(row_now.family.as_deref(), Some("DejaVu Sans Mono"));
        assert_eq!(row_now.size, Some(9.0));
        assert!(row_now.bold);

        // A face keeps the colour it was not told about, and an attribute keeps
        // it too.
        assert!(write_family(&mut set, &pane, row, Some("Fira Mono")));
        assert!(write(&mut set, &pane, row, None, Some(0), &Theme::DARK));
        let row_now = category(&set, &pane, row);
        assert_eq!(row_now.family.as_deref(), Some("Fira Mono"));
        assert_eq!(row_now.foreground, Some(Rgb8::new(4, 5, 6)));
        assert!(!row_now.bold);

        // A size is in points and is written as it was given; clearing a face
        // drops the attribute rather than writing an empty one.
        assert!(write_size(&mut set, &pane, row, Some(11.0)));
        assert!(write_family(&mut set, &pane, row, None));
        let row_now = category(&set, &pane, row);
        assert_eq!(row_now.size, Some(11.0));
        assert_eq!(row_now.family, None);

        // And a save carries all of it, because the row is the file's.
        let back = Stylers::parse(&set.render(), "stylers");
        let row_now = category(&back, &pane, row);
        assert_eq!(row_now.size, Some(11.0));
        assert_eq!(row_now.background, Some(Rgb8::new(1, 2, 3)));
        assert_eq!(row_now.foreground, Some(Rgb8::new(4, 5, 6)));

        // The theme pane has no row of a table to write.
        assert!(!write_family(
            &mut set,
            &Pane::Theme,
            Row::Slot(Slot::Keyword),
            Some("Fira Mono")
        ));
        assert!(!write_size(&mut set, &Pane::Theme, Row::Slot(Slot::Keyword), Some(9.0)));
    }

    #[test]
    fn a_row_the_file_does_not_name_is_created_with_the_colour_it_was_showing() {
        let mut set = python(Rgb8::new(0x11, 0x22, 0x33));
        let pane = Pane::Language("python".to_string());
        let row = Row::Category(style::COMMENT);
        let shown = colour(&set, &pane, row, &Theme::DARK);
        assert!(write(
            &mut set,
            &pane,
            row,
            None,
            Some(Attribute::Italic.bit()),
            &Theme::DARK
        ));
        let category = set
            .own("python")
            .and_then(|table| table.category(style::COMMENT))
            .expect("a category");
        assert_eq!(category.foreground, Some(Rgb8::new(shown.0, shown.1, shown.2)));
        assert!(!category.bold);
        assert!(category.italic);
    }

    #[test]
    fn a_letter_names_the_attribute_it_toggles() {
        assert_eq!(
            Attribute::from_letter('B'),
            Some(Attribute::Bold)
        );
        assert_eq!(
            Attribute::from_letter('i'),
            Some(Attribute::Italic)
        );
        assert_eq!(
            Attribute::from_letter('U'),
            Some(Attribute::Underline)
        );
        assert_eq!(Attribute::from_letter('x'), None);
        // And the letters a row shows are the bits it carries.
        assert_eq!(Attribute::Bold.letter(true), 'B');
        assert_eq!(Attribute::Bold.letter(false), 'b');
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
            set.resolve("C++", style::KEYWORD, Rgb8::new(9, 9, 9), Rgb8::new(9, 9, 9)),
            Rgb8::new(9, 9, 9)
        );
    }

    #[test]
    fn an_export_writes_a_file_both_readers_can_take() {
        // The exchange the row is about: the chrome comes back through the
        // reader an imported theme goes through, and the tables through the one
        // the Style Configurator opens. A file that only one of them could read
        // would be half a theme.
        let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let scratch = Scratch::new("export");
        let mut set = Stylers::new("stylers");
        set.table_mut("Rust").set(
            style::KEYWORD,
            Some(Category::new(Some(Rgb8::new(0x11, 0x22, 0x33)), None)),
        );
        let path = scratch.root.join("shared").join("mine.xml");
        export(&set, &Theme::DARK, &path).expect("the file is written");
        // The folder the path named was made on the way, rather than refused.
        assert!(path.is_file(), "{path:?}");
        let text = std::fs::read_to_string(&path).expect("the file");
        let theme = crate::theme::from_stylers(&text).expect("a GlobalStyles row");
        assert_eq!(theme.background, Theme::DARK.background);
        assert_eq!(theme.syntax, Theme::DARK.syntax);
        let back = Stylers::read(&path).expect("the set");
        assert_eq!(
            back.colour("Rust", style::KEYWORD),
            Some(Rgb8::new(0x11, 0x22, 0x33))
        );
    }

    #[test]
    fn an_export_with_no_name_is_refused_before_anything_is_written() {
        let set = Stylers::new("stylers");
        assert_eq!(
            export(&set, &Theme::DARK, Path::new("")),
            Err("No file to export the theme to".to_string())
        );
    }

    #[test]
    fn exporting_twice_leaves_the_second_file_rather_than_appending() {
        // The write is the whole document, not a line added to what was there:
        // a reader who exports over an older copy gets this theme, not a mixture.
        let _guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let scratch = Scratch::new("export-twice");
        let path = scratch.root.join("mine.xml");
        std::fs::write(&path, "not a theme at all").expect("a file to overwrite");
        export(&Stylers::new("stylers"), &Theme::LIGHT, &path)
            .expect("the file is written");
        let text = std::fs::read_to_string(&path).expect("the file");
        assert!(text.starts_with("<?xml"), "{text}");
        assert!(!text.contains("not a theme"), "{text}");
    }
}
