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

//! The themes a user keeps as files.
//!
//! A `stylers.xml` put in `<config>/npp/themes/` is offered beside the
//! built-in palettes, in `Settings > Theme` and in the Preferences dialog's
//! Theme row, in both front-ends. The directory is scanned rather than
//! remembered, so a file dropped there is offered at the next start and a file
//! deleted is gone. That is what Notepad++ does with its own `themes` folder,
//! and why a user can keep a theme in the repository their dotfiles live in
//! instead of importing it by hand after every fresh install.
//!
//! Read once per list, not once per frame: a menu is built once and a picker
//! is built when it opens, so no paint loop reads a directory. A file added
//! while the program runs is therefore offered at the next start, which is what
//! the reference does too.

use std::path::{Path, PathBuf};

use nn_core::paths;

use crate::theme::ThemeChoice;

/// One theme file, as the list names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeFile {
    /// The file's stem: what the row says.
    pub name: String,
    /// Where it is read from.
    pub path: PathBuf,
}

/// One row of the list the two front-ends offer.
///
/// The built-in palettes come first, in the order the preference row steps
/// through, then the files. `Action::Theme(n)` and a picker entry are both an
/// index into [`rows`], so the menu, the picker and the settings cannot
/// disagree about what a name means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// One of the built-in palettes.
    Builtin(ThemeChoice),
    /// A `stylers.xml` in the themes folder.
    File(ThemeFile),
}

impl Row {
    /// What the row is called.
    pub fn label(&self) -> &str {
        match self {
            Row::Builtin(choice) => choice.label(),
            Row::File(file) => &file.name,
        }
    }

    /// The file this row names, when it names one.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Row::Builtin(_) => None,
            Row::File(file) => Some(&file.path),
        }
    }

    /// The built-in palette this row names, when it names one.
    pub fn choice(&self) -> Option<ThemeChoice> {
        match self {
            Row::Builtin(choice) => Some(*choice),
            Row::File(_) => None,
        }
    }

    /// What the settings file records for this row, when it names a file.
    ///
    /// A `String` and not a path because that is what the settings hold: they
    /// are a text file, and a path that came out of one is written back as it
    /// arrived.
    pub fn stored_path(&self) -> Option<String> {
        self.path().map(|path| path.display().to_string())
    }

    /// Whether this row is the theme the settings name.
    ///
    /// A file in force wins over the built-in palette the settings also carry,
    /// because that is the order the two front-ends resolve the two in: an
    /// imported theme is read once the palette has been chosen. So a settings
    /// pair carries exactly one theme in force, and the row that reports it is
    /// this one.
    pub fn in_force(&self, settings_choice: ThemeChoice, settings_path: Option<&str>) -> bool {
        match self {
            Row::Builtin(choice) => settings_path.is_none() && *choice == settings_choice,
            Row::File(file) => settings_path.is_some_and(|path| Path::new(path) == file.path),
        }
    }
}

/// The directory a user drops themes in.
pub fn dir() -> Option<PathBuf> {
    Some(paths::config_app_dir()?.join("themes"))
}

/// Every `.xml` in `folder`, by name.
///
/// A folder that cannot be read lists nothing: there is no theme someone forgot
/// to write, and a folder that is missing is the normal state of a fresh
/// install.
pub fn in_dir(folder: &Path) -> Vec<ThemeFile> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<ThemeFile> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false)
        })
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("xml"))
        })
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_stem()?.to_str()?.to_string();
            Some(ThemeFile { name, path })
        })
        .collect();
    files.sort_by(|left, right| left.name.cmp(&right.name));
    files
}

/// The theme files of the real configuration directory.
pub fn files() -> Vec<ThemeFile> {
    dir().map(|folder| in_dir(&folder)).unwrap_or_default()
}

/// The built-in palettes, then `files`.
pub fn rows_of(files: Vec<ThemeFile>) -> Vec<Row> {
    let mut rows: Vec<Row> = ThemeChoice::ALL.iter().copied().map(Row::Builtin).collect();
    rows.extend(files.into_iter().map(Row::File));
    rows
}

/// Everything the Theme rows offer, in order.
pub fn rows() -> Vec<Row> {
    rows_of(files())
}

/// The labels of [`rows`], for a menu built from one scan.
pub fn labels() -> Vec<String> {
    rows()
        .iter()
        .map(|row| row.label().to_string())
        .collect()
}

/// The name of the theme `path` holds, for the row that reports the one in
/// force.
///
/// The stem of whatever path the settings hold, not of a path inside [`dir`]:
/// an imported theme can be anywhere, and a row that said "Dark" while a file
/// was in force would be the one line of the dialog that lies.
pub fn label_of(path: Option<&str>) -> Option<String> {
    Path::new(path?).file_stem()?.to_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test's own, named after `name` and cleared first.
    fn folder(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "npp-themes-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("a scratch folder");
        base
    }

    #[test]
    fn a_folder_lists_its_xml_files_by_name() {
        let folder = folder("listing");
        for name in ["zebra.xml", "alpha.xml", "Alpha.XML", "notes.txt"] {
            std::fs::write(folder.join(name), "<NotepadPlus/>").expect("a file");
        }
        std::fs::create_dir_all(folder.join("nested.xml")).expect("a folder named like a theme");
        let names: Vec<String> = in_dir(&folder)
            .into_iter()
            .map(|file| file.name)
            .collect();
        // Sorted, so the menu's order is the folder's order and not the
        // filesystem's. `.XML` counts: an extension is typed by hand.
        assert_eq!(names, vec!["Alpha", "alpha", "zebra"]);
        assert!(in_dir(&folder.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_built_in_palettes_come_first() {
        let files = vec![ThemeFile {
            name: "mine".to_string(),
            path: PathBuf::from("/tmp/mine.xml"),
        }];
        let rows = rows_of(files);
        assert_eq!(rows.len(), ThemeChoice::ALL.len() + 1);
        for (index, choice) in ThemeChoice::ALL.iter().enumerate() {
            assert_eq!(rows[index].choice(), Some(*choice));
            assert_eq!(rows[index].label(), choice.label());
            assert_eq!(rows[index].path(), None);
        }
        let last = rows.last().expect("the file");
        assert_eq!(last.label(), "mine");
        assert_eq!(last.path(), Some(Path::new("/tmp/mine.xml")));
        assert_eq!(last.choice(), None);
        // A menu is labelled from the rows themselves, so the entry at an index
        // and the name at that index cannot drift apart.
        let labels: Vec<&str> = rows.iter().map(|row| row.label()).collect();
        let mut expected: Vec<&str> = ThemeChoice::ALL
            .iter()
            .map(|choice| choice.label())
            .collect();
        expected.push("mine");
        assert_eq!(labels, expected);
    }

    #[test]
    fn exactly_one_row_is_the_theme_in_force() {
        let file = ThemeFile {
            name: "mine".to_string(),
            path: PathBuf::from("/tmp/mine.xml"),
        };
        let rows = rows_of(vec![file.clone()]);
        let builtin = rows[0].clone();
        let kept = Row::File(file);
        // The palette alone: the first built-in is in force and the file is not.
        assert!(builtin.in_force(ThemeChoice::ALL[0], None));
        assert!(!kept.in_force(ThemeChoice::ALL[0], None));
        // A file in force wins over the palette the settings also carry, which
        // is why the palette alone is not enough to say which row is lit.
        let path = kept.stored_path();
        assert_eq!(path.as_deref(), Some("/tmp/mine.xml"));
        assert!(kept.in_force(ThemeChoice::ALL[0], path.as_deref()));
        assert!(!builtin.in_force(ThemeChoice::ALL[0], path.as_deref()));
        // A built-in row is in force only with no file at all.
        assert!(!builtin.in_force(ThemeChoice::ALL[0], Some("/tmp/other.xml")));
        assert_eq!(builtin.stored_path(), None);
    }

    #[test]
    fn the_row_a_path_names_is_its_stem() {
        assert_eq!(
            label_of(Some("/home/x/.config/npp/themes/mine.xml")).as_deref(),
            Some("mine")
        );
        assert_eq!(label_of(Some("plain")).as_deref(), Some("plain"));
        assert_eq!(label_of(None), None);
    }
}
