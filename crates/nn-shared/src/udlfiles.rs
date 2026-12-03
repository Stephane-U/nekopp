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

//! Where the user-defined languages live on disk.
//!
//! Two places, because Notepad++ has two: `userDefineLang.xml`, which holds
//! every language in one document, and the `userDefineLangs` folder beside it,
//! which holds one document per language. The second is how a definition is
//! shared -- a file dropped in, a file taken out -- and it is read after the
//! first, so a language defined in both is the folder's copy.
//!
//! Reading is here rather than in each front-end because both shells need the
//! same answer and neither one has anything to add to it: the window's
//! `load_langs` and the terminal's are the same three lines once the files are
//! one function. What stays with the shells is the language they pick for a
//! document, which is a document question and not a disk one.

use std::path::{Path, PathBuf};

use nn_core::udl::UdlSet;

/// The single document, with every language in it.
pub const FILE: &str = "userDefineLang.xml";

/// The folder that holds one document per language.
pub const FOLDER: &str = "userDefineLangs";

/// Every language `dir` holds: the document, then the folder.
///
/// A missing document is not a fault -- most installations have none -- but a
/// document that is there and cannot be read is, and so is a file in the folder
/// that cannot be read: each becomes a sentence in [`UdlSet::problems`], which
/// both front-ends show as a greyed row.
pub fn load(dir: &Path) -> UdlSet {
    let mut set = match std::fs::read_to_string(dir.join(FILE)) {
        Ok(text) => UdlSet::parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => UdlSet::new(),
        Err(_) => UdlSet::unreadable(FILE),
    };
    set.absorb(read_folder(&dir.join(FOLDER)));
    set
}

/// Writes the single document, and nothing into the folder.
///
/// Import is the one writer: a language dropped in from a Notepad++ installation
/// lands in the file every version reads, rather than in a folder the older ones
/// did not know about. A language that came from the folder stays there, which
/// means the file and the folder can each hold half the set and neither copy is
/// a surprise.
pub fn save(dir: &Path, set: &UdlSet) {
    nn_core::paths::write(&dir.join(FILE), &set.render());
}

/// The documents in `folder`, read in file-name order.
///
/// The order is the one a listing gives a reader rather than the one the file
/// system returns, because a language defined earlier takes precedence when two
/// claim the same extension, and a menu whose order changed between two launches
/// would make that rule impossible to predict.
fn read_folder(folder: &Path) -> UdlSet {
    let mut set = UdlSet::new();
    let Ok(entries) = std::fs::read_dir(folder) else {
        // No folder is the ordinary case, and one that cannot be listed is not
        // worth a row of its own: the languages it would have held are simply
        // not there.
        return set;
    };
    let mut documents: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("xml"))
        })
        .collect();
    documents.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    for path in documents {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let one = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let mut parsed = UdlSet::parse(&text);
                // A fault inside one document of twenty has to say which one.
                parsed.name_source(&name);
                parsed
            }
            // `unreadable` already words its sentence with the name, and naming
            // the file twice would read as two faults.
            Err(_) => UdlSet::unreadable(&name),
        };
        set.absorb(one);
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of this test's own, emptied first.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("npp-udlfiles-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        dir
    }

    const ONE: &str = r#"<NotepadPlus><UserLang name="Logfile" ext="log" /></NotepadPlus>"#;
    const OTHER: &str = r#"<NotepadPlus><UserLang name="Ini" ext="ini" /></NotepadPlus>"#;

    #[test]
    fn the_folder_is_read_after_the_file() {
        let dir = scratch("both");
        std::fs::write(dir.join(FILE), ONE).expect("the file");
        std::fs::create_dir_all(dir.join(FOLDER)).expect("the folder");
        std::fs::write(dir.join(FOLDER).join("b.xml"), OTHER).expect("a document");
        let set = load(&dir);
        // The file's language first, then the folder's, in file-name order.
        assert_eq!(set.names(), vec!["Logfile", "Ini"]);
        assert_eq!(set.problems().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_language_in_both_places_is_the_folders_copy() {
        let dir = scratch("shadow");
        std::fs::write(dir.join(FILE), ONE).expect("the file");
        std::fs::create_dir_all(dir.join(FOLDER)).expect("the folder");
        // Same name, a different extension: the folder is what loads.
        let changed = ONE.replace(r#"ext="log""#, r#"ext="lg""#);
        std::fs::write(dir.join(FOLDER).join("log.xml"), changed).expect("a document");
        let set = load(&dir);
        assert_eq!(set.len(), 1, "one entry, not two with the same name");
        assert_eq!(set.get(0).map(|udl| udl.extensions.clone()), Some(vec!["lg".to_string()]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_that_is_not_there_reads_as_no_languages() {
        let dir = scratch("empty");
        let set = load(&dir);
        assert!(set.is_empty());
        assert_eq!(set.problems().len(), 0, "a missing file is not a fault");
        // And after one save, the document is there with what it held.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_document_in_the_folder_that_cannot_be_read_says_which_one() {
        let dir = scratch("broken");
        std::fs::create_dir_all(dir.join(FOLDER)).expect("the folder");
        // A directory wearing an `.xml` name: a document that cannot be read,
        // whatever the platform says about it.
        std::fs::create_dir_all(dir.join(FOLDER).join("broken.xml")).expect("a directory");
        let set = load(&dir);
        assert!(set.is_empty());
        assert_eq!(set.problems(), ["broken.xml could not be read"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fault_in_the_folder_names_the_file_it_came_from() {
        let dir = scratch("nameless");
        std::fs::create_dir_all(dir.join(FOLDER)).expect("the folder");
        std::fs::write(
            dir.join(FOLDER).join("half.xml"),
            r#"<NotepadPlus><UserLang ext="x" /></NotepadPlus>"#,
        )
        .expect("a document");
        let set = load(&dir);
        assert_eq!(
            set.problems(),
            ["half.xml: `<UserLang>` number 1 has no name"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_xml_documents_are_read_and_they_are_read_in_name_order() {
        let dir = scratch("order");
        std::fs::create_dir_all(dir.join(FOLDER)).expect("the folder");
        let folder = dir.join(FOLDER);
        std::fs::write(folder.join("z.xml"), ONE).expect("z");
        std::fs::write(folder.join("a.xml"), OTHER).expect("a");
        // A note somebody left in the folder is not a language.
        std::fs::write(folder.join("readme.txt"), "not XML").expect("a note");
        let set = load(&dir);
        assert_eq!(set.names(), vec!["Ini", "Logfile"], "a before z");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_saved_is_the_single_document_and_not_the_folder() {
        let dir = scratch("save");
        let mut set = UdlSet::parse(ONE);
        set.absorb(UdlSet::parse(OTHER));
        save(&dir, &set);
        assert!(dir.join(FILE).is_file(), "the document is written");
        assert!(!dir.join(FOLDER).exists(), "the folder is not");
        // And it reads back as the same set, which is what an import relies on.
        assert_eq!(load(&dir).names(), set.names());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
