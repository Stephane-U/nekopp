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

//! The file-type list a file dialog offers.
//!
//! The reference calls it the pulldown to the right of the file name field, and
//! says what it holds: every language in the Language menu with the extensions
//! that language claims, plus the user-defined languages. So it is the language
//! table read for a second purpose, and it is here rather than in the window
//! because the two dialogs -- the portal's and the browser this program draws --
//! have to offer the same rows in the same order, and a list built twice is a
//! list that disagrees.
//!
//! A row matches a file by *language* rather than by the one suffix its label
//! shows. `C++ (*.cpp)` therefore also lists a `.hpp`, because
//! [`nn_core::lang_for_extension`] says which language claims it: the label is
//! the first suffix, which is the one Save As appends, and the claim is the
//! whole of what the language table holds.

use std::path::Path;

use nn_core::{UdlSet, LANGS};

/// One row of the file-type list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileType {
    /// The name the row shows: `All files`, or a language's own name.
    pub name: String,
    /// The built-in language this row is, when it is one.
    pub builtin: Option<usize>,
    /// The user-defined language this row is, when it is one.
    pub udl: Option<usize>,
    /// The suffix the row is labelled with, and the one Save As appends.
    pub extension: Option<String>,
}

impl FileType {
    /// The row that matches every file.
    pub fn any() -> FileType {
        FileType {
            name: "All files".to_string(),
            builtin: None,
            udl: None,
            extension: None,
        }
    }

    /// Whether this row is the one that matches everything.
    pub fn is_any(&self) -> bool {
        self.builtin.is_none() && self.udl.is_none()
    }

    /// The text the row shows: `All files`, `C++ (*.cpp)`, `Log (*.log)`.
    pub fn label(&self) -> String {
        match &self.extension {
            Some(extension) => format!("{} (*.{extension})", self.name),
            None => self.name.clone(),
        }
    }

    /// The suffix Save As appends for this row.
    pub fn first_extension(&self) -> Option<&str> {
        self.extension.as_deref()
    }

    /// Whether a file called `file_name` belongs to this type.
    ///
    /// The name's extension decides, read the way the rest of the program reads
    /// one: `Makefile` has none and belongs to no language, while `notes.PY` is
    /// Python because the extension table ignores case.
    pub fn matches(&self, langs: &UdlSet, file_name: &str) -> bool {
        if let Some(index) = self.udl {
            return langs.by_extension(Path::new(file_name)) == Some(index);
        }
        let Some(index) = self.builtin else {
            return true;
        };
        let extension = Path::new(file_name)
            .extension()
            .and_then(|extension| extension.to_str());
        extension.and_then(nn_core::lang_for_extension) == Some(index)
    }
}

/// The list a dialog offers, in the order the Language menu has.
///
/// Every built-in language that claims a suffix, then the user-defined ones in
/// the order they were read. A language no suffix names -- TeX, Fortran (fixed
/// form), the internal rows -- has no row, because a row that matched nothing
/// would be a filter that always empties the listing.
pub fn types(langs: &UdlSet) -> Vec<FileType> {
    let mut rows = vec![FileType::any()];
    for (index, spec) in LANGS.iter().enumerate() {
        let Some(extension) = nn_core::lang_first_extension(spec.name) else {
            continue;
        };
        rows.push(FileType {
            name: spec.name.to_string(),
            builtin: Some(index),
            udl: None,
            extension: Some(extension.to_string()),
        });
    }
    for (index, udl) in langs.langs().iter().enumerate() {
        rows.push(FileType {
            name: udl.name.clone(),
            builtin: None,
            udl: Some(index),
            extension: udl.extensions.first().cloned(),
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One user-defined language claiming two suffixes.
    fn logs() -> UdlSet {
        let mut langs = UdlSet::new();
        let udl = nn_core::Udl::parse(r#"<UserLang name="Log" ext="log lg" />"#).remove(0);
        langs.add(udl);
        langs
    }

    #[test]
    fn the_list_starts_with_every_file_and_then_names_each_language() {
        let langs = logs();
        let rows = types(&langs);
        assert!(rows[0].is_any(), "the first row is not All files");
        assert_eq!(rows[0].label(), "All files");
        // A built-in language is named by its own name and labelled with the
        // suffix Save As would append.
        let cpp = rows
            .iter()
            .find(|row| row.name == "C++")
            .expect("C++ has a row");
        assert_eq!(cpp.label(), "C++ (*.cpp)");
        assert_eq!(cpp.first_extension(), Some("cpp"));
        // A language no suffix names has no row at all.
        assert!(!rows.iter().any(|row| row.name == "TeX"));
        // The user-defined ones come last, named after their file.
        let log = rows.last().expect("a row");
        assert_eq!(log.label(), "Log (*.log)");
        assert_eq!(log.udl, Some(0));
        assert_eq!(log.first_extension(), Some("log"));
        // One row per language, so a reader is not offered the same name twice.
        let mut names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        let counted = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), counted);
    }

    #[test]
    fn a_row_matches_every_suffix_its_language_claims() {
        let langs = logs();
        let rows = types(&langs);
        let all = &rows[0];
        let cpp = rows.iter().find(|row| row.name == "C++").expect("C++");
        let log = rows.last().expect("Log");
        // All files matches what has no suffix at all, and the others do not.
        assert!(all.matches(&langs, "notes"));
        assert!(all.matches(&langs, "notes.cpp"));
        assert!(!cpp.matches(&langs, "notes"));
        // The label shows `.cpp`, and the language's other suffixes come too.
        assert!(cpp.matches(&langs, "main.cpp"));
        assert!(cpp.matches(&langs, "main.cxx"));
        assert!(cpp.matches(&langs, "MAIN.CPP"));
        assert!(!cpp.matches(&langs, "main.rs"));
        // A user-defined language matches every suffix it declared.
        assert!(log.matches(&langs, "srv.log"));
        assert!(log.matches(&langs, "srv.lg"));
        assert!(!log.matches(&langs, "srv.txt"));
    }

    #[test]
    fn a_file_named_after_its_language_is_matched_by_no_type() {
        // `Makefile` is a name, not an extension, so it belongs to no language's
        // row: the dialog lists it under All files and nowhere else.
        let langs = UdlSet::new();
        let rows = types(&langs);
        assert!(rows
            .iter()
            .filter(|row| !row.is_any())
            .all(|row| !row.matches(&langs, "Makefile")));
    }
}
