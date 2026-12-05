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

/// Writes an edited set back to the place each of its languages came from.
///
/// The dialog's form is a set and nothing else: it does not remember which
/// document a language was read from, because two languages of one name cannot
/// exist and a name is therefore enough to find the file. So the folder is read
/// first, naming the documents that define which language, and then:
///
/// * a language the folder holds is written back into its own document, so the
///   copy that wins at the next launch is the one just edited;
/// * a language the folder does not hold goes into `userDefineLang.xml`, which
///   stays the file every version of Notepad++ reads;
/// * a folder document whose language is no longer in the set is removed, which
///   is how `Remove` reaches a language that lives in the folder.
///
/// A renamed language takes the last two rules: its old document is removed and
/// the new name is written into the single document. Nothing is lost -- the next
/// launch reads the file and then the folder and finds one language either way --
/// and renaming a file as well would make the operation depend on a name a reader
/// never typed.
///
/// A document that cannot be removed is a sentence rather than a panic: the
/// languages were written, and the one that outlived the removal is a leftover
/// the caller can report.
pub fn save_edited(dir: &Path, set: &UdlSet) -> Result<(), Vec<String>> {
    let mut said: Vec<String> = Vec::new();
    let mut held: Vec<(PathBuf, Vec<String>)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir.join(FOLDER)) {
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
            let names = std::fs::read_to_string(&path)
                .map(|text| {
                    UdlSet::parse(&text)
                        .langs()
                        .iter()
                        .map(|udl| udl.name.clone())
                        .collect()
                })
                .unwrap_or_default();
            held.push((path, names));
        }
    }

    let holds = |names: &[String], name: &str| names.iter().any(|one| one.eq_ignore_ascii_case(name));
    let mut single = UdlSet::new();
    for udl in set.langs() {
        if !held.iter().any(|(_, names)| holds(names, &udl.name)) {
            single.add(udl.clone());
        }
    }
    // One document per folder file, holding every language of the set that the
    // file named: a file with two languages in it stays a file with two.
    for (path, names) in &held {
        let mut written = UdlSet::new();
        for udl in set.langs() {
            if holds(names, &udl.name) {
                written.add(udl.clone());
            }
        }
        if written.is_empty() {
            if let Err(error) = std::fs::remove_file(path) {
                said.push(format!("cannot remove {}: {error}", path.display()));
            }
        } else {
            nn_core::paths::write(path, &written.render());
        }
    }
    save(dir, &single);
    if said.is_empty() {
        Ok(())
    } else {
        Err(said)
    }
}

/// Writes every language in `path` into the folder, one document each.
///
/// This is the other half of the folder: a file somebody sent over -- one
/// language in it, or twenty -- lands where the next launch reads it, and the
/// set it returns is what the caller merges into the one it holds rather than a
/// second read of the folder it has just written.
///
/// The document is named after its language, which is the name Notepad++ gives
/// it. Two languages of the same name in one file therefore share a document,
/// the later one winning: it is `UdlSet::add`'s rule, and writing two files with
/// one name is not possible anyway.
pub fn import_one(dir: &Path, path: &Path) -> Result<UdlSet, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let read = UdlSet::parse(&text);
    if read.is_empty() {
        return Err(format!("{} holds no `<UserLang>`", path.display()));
    }
    let mut kept = UdlSet::new();
    for (index, udl) in read.langs().iter().enumerate() {
        if let Some(one) = read.render_one(index) {
            let at = dir.join(FOLDER).join(format!("{}.xml", file_stem(&udl.name)));
            nn_core::paths::write(&at, &one);
        }
        kept.add(udl.clone());
    }
    Ok(kept)
}

/// Writes the language called `name` out as a document of its own.
///
/// The set is the caller's rather than one read back from `dir`, because a
/// language can have arrived from a Notepad++ installation and live only in
/// memory: what a reader can pick from the menu is what they mean by exporting.
pub fn export_one(set: &UdlSet, name: &str, path: &Path) -> Result<(), String> {
    let index = set
        .by_name(name)
        .ok_or_else(|| format!("there is no language called `{name}`"))?;
    let document = set
        .render_one(index)
        .ok_or_else(|| format!("`{name}` cannot be written"))?;
    nn_core::paths::write(&path.to_path_buf(), &document);
    Ok(())
}

/// `name` as a file name: the language's own name, with what a path cannot
/// hold turned into underscores.
///
/// A language name is free text -- `C++`, `SQL (MySQL)` -- and a slash in one
/// would put the document in a directory that is not there. The rest of the
/// name is kept, because it is what a reader sees in the folder.
fn file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || matches!(ch, ' ' | '-' | '_' | '.' | '+' | '#') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let stem = stem.trim().trim_matches('.').to_string();
    if stem.is_empty() {
        "language".to_string()
    } else {
        stem
    }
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

    #[test]
    fn one_language_can_be_imported_from_a_file_of_its_own() {
        let dir = scratch("import-one");
        let source = dir.join("Handed.xml");
        std::fs::write(&source, OTHER).expect("the file to hand over");
        let set = import_one(&dir, &source).expect("importable");
        assert_eq!(set.names(), vec!["Ini"]);
        // It landed in the folder, in a document named after its language,
        // which is where the next launch reads it from.
        assert!(dir.join(FOLDER).join("Ini.xml").is_file());
        assert_eq!(load(&dir).names(), vec!["Ini"]);
        // The file it came from is left where it was: importing reads.
        assert!(source.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_import_of_something_with_no_language_in_it_is_refused() {
        let dir = scratch("import-empty");
        let empty = dir.join("Nothing.xml");
        std::fs::write(&empty, "<NotepadPlus></NotepadPlus>").expect("an empty document");
        let refused = import_one(&dir, &empty).expect_err("no language in it");
        assert!(refused.contains("no `<UserLang>`"), "{refused}");
        let missing = import_one(&dir, &dir.join("Absent.xml")).expect_err("no file");
        assert!(missing.contains("cannot read"), "{missing}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_named_language_can_be_exported_on_its_own() {
        let dir = scratch("export");
        let mut set = UdlSet::parse(ONE);
        set.absorb(UdlSet::parse(OTHER));
        let target = dir.join("out").join("Ini.xml");
        export_one(&set, "Ini", &target).expect("written");
        // The document holds the language that was asked for and none of the
        // other one, so it can be handed to an installation that has neither.
        let text = std::fs::read_to_string(&target).expect("the document");
        assert_eq!(UdlSet::parse(&text).names(), vec!["Ini"]);
        // A name the set does not hold is a sentence rather than an empty file.
        let refused = export_one(&set, "Nope", &target).expect_err("no such language");
        assert!(refused.contains("`Nope`"), "{refused}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_a_path_cannot_hold_becomes_a_file_name() {
        assert_eq!(file_stem("C++"), "C++");
        assert_eq!(file_stem("SQL (MySQL)"), "SQL _MySQL_");
        assert_eq!(file_stem("../etc/passwd"), "_etc_passwd");
        assert_eq!(file_stem("   "), "language");
    }

    #[test]
    fn a_folder_language_is_written_back_into_its_own_document() {
        let dir = scratch("edited-folder");
        std::fs::create_dir_all(dir.join(FOLDER)).expect("the folder");
        std::fs::write(dir.join(FOLDER).join("Logfile.xml"), ONE).expect("a document");
        let mut set = load(&dir);
        assert_eq!(set.names(), vec!["Logfile"]);
        // The form's edit: a second extension, through the same set type.
        let mut edited = UdlSet::new();
        for udl in set.langs() {
            let mut one = udl.clone();
            one.extensions = vec!["log".to_string(), "lg".to_string()];
            edited.add(one);
        }
        save_edited(&dir, &edited).expect("written");
        set = load(&dir);
        assert_eq!(
            set.get(0).map(|udl| udl.extensions.clone()),
            Some(vec!["log".to_string(), "lg".to_string()]),
            "the folder's copy is the one that changed"
        );
        let single = std::fs::read_to_string(dir.join(FILE)).unwrap_or_default();
        assert_eq!(
            UdlSet::parse(&single).len(),
            0,
            "a language the folder holds is not copied into the file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_language_goes_into_the_single_document() {
        let dir = scratch("edited-new");
        std::fs::create_dir_all(dir.join(FOLDER)).expect("the folder");
        std::fs::write(dir.join(FOLDER).join("Logfile.xml"), ONE).expect("a document");
        let mut set = load(&dir);
        set.add(UdlSet::parse(OTHER).langs()[0].clone());
        save_edited(&dir, &set).expect("written");
        // The folder keeps its own; the new one is in the file every version
        // of Notepad++ reads.
        let single = std::fs::read_to_string(dir.join(FILE)).expect("the file");
        assert_eq!(UdlSet::parse(&single).names(), vec!["Ini"]);
        assert_eq!(load(&dir).names(), vec!["Ini", "Logfile"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_a_folder_language_removes_its_document() {
        let dir = scratch("edited-remove");
        std::fs::create_dir_all(dir.join(FOLDER)).expect("the folder");
        std::fs::write(dir.join(FOLDER).join("Logfile.xml"), ONE).expect("a document");
        save_edited(&dir, &UdlSet::new()).expect("written");
        assert!(
            !dir.join(FOLDER).join("Logfile.xml").exists(),
            "the copy that would shadow the file is gone"
        );
        assert_eq!(load(&dir).len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_language_removed_from_the_single_document_leaves_it() {
        let dir = scratch("edited-single");
        std::fs::write(dir.join(FILE), ONE).expect("the file");
        save_edited(&dir, &UdlSet::new()).expect("written");
        let single = std::fs::read_to_string(dir.join(FILE)).expect("the file");
        assert_eq!(UdlSet::parse(&single).len(), 0);
        assert_eq!(load(&dir).len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
