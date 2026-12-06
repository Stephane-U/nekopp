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

//! The extensions and words a user adds to a built-in language, on disk.
//!
//! The model is `nn_core::lang::UserLangs`, because the lookups that consult it
//! are core's: `for_extension`, `for_file_name` and the lexer that draws a word
//! as a keyword. What is here is the file -- where it lives, how it is read and
//! written, and the one edit the Preference row makes -- because the file sits
//! beside `settings.txt` and `settings::Settings::path` is the one place that
//! knows that directory.
//!
//! Reading is one function and writing is one function, so both front-ends get
//! the same file, the same notes on stderr, and the same answer to a name this
//! build does not have.

use std::path::{Path, PathBuf};

use nn_core::lang::UserLangs;

/// The file's name, beside `settings.txt`.
///
/// A name of its own rather than a section of the settings file: it is a list a
/// reader edits by hand, and the settings file's one-line-per-setting shape
/// cannot hold a section per language without changing what every other line
/// means.
pub const FILE: &str = "langs-user.txt";

/// Where the file lives: the settings file's directory, with this name.
pub fn path() -> Option<PathBuf> {
    let mut path = crate::settings::Settings::path()?;
    path.set_file_name(FILE);
    Some(path)
}

/// Reads the file at its own path, puts it in force, and answers what it holds.
///
/// A missing file is not a fault -- most installations have none -- and a file
/// that cannot be read is a line on stderr rather than a launch that stops. The
/// notes a hand edit earned are printed the same way and the rest of the file
/// is still used.
pub fn load() -> UserLangs {
    match path() {
        Some(path) => load_from(&path),
        None => UserLangs::default(),
    }
}

/// [`load`] against a file named by the caller, which is what a test uses.
pub fn load_from(path: &Path) -> UserLangs {
    let layer = match std::fs::read_to_string(path) {
        Ok(text) => UserLangs::parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => UserLangs::default(),
        Err(error) => {
            eprintln!("npp: cannot read {}: {error}", path.display());
            UserLangs::default()
        }
    };
    for note in layer.notes() {
        eprintln!("npp: {}: {note}", path.display());
    }
    nn_core::lang::set_user_langs(layer.clone());
    layer
}

/// Writes `layer` to `path` and puts it in force.
pub fn save_to(path: &Path, layer: &UserLangs) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, layer.render())?;
    nn_core::lang::set_user_langs(layer.clone());
    Ok(())
}

/// What `language` has been given, in the file's own words.
///
/// This is the Preference row's value and its field's seed: `ext mylang word
/// async`, and empty for a language nothing was added to.
pub fn line(language: &str) -> String {
    match nn_core::lang::by_name(language) {
        Some(index) => nn_core::lang::user_langs().line(index),
        None => String::new(),
    }
}

/// Adds what `typed` says to `language`, writes the file, and answers the line
/// it now holds.
///
/// The edit is additive: it adds an extension, a word, or both, and removes
/// nothing. A language that is not a built-in one is refused rather than
/// silently ignored, because the row is about the document in front and the
/// document in front may be highlighted by a user-defined language, whose
/// extensions and words are already its own.
pub fn add(language: &str, typed: &str) -> Result<String, String> {
    let Some(index) = nn_core::lang::by_name(language) else {
        return Err(format!(
            "`{language}` is not a built-in language, so it has no table to add to"
        ));
    };
    let Some(path) = path() else {
        return Err("there is no configuration directory to write".to_string());
    };
    // Read from the file rather than from the layer in force: the row is an
    // edit of the file, and a reader who edited it by hand while the editor was
    // open should not lose that edit to the next press of the row.
    let mut layer = read(&path);
    // Nothing new is not a fault: the field opens seeded with what the language
    // already has, so pressing Enter without typing is a no-op and not an error.
    if layer.add_line(index, typed) > 0 {
        save_to(&path, &layer)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    }
    Ok(layer.line(index))
}

/// One test at a time touches the layer in force, because it is process-wide.
///
/// The module below and the preferences row's test both install a layer; a
/// claim one of them made must not be a claim the other reads.
#[cfg(test)]
pub(crate) fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The file as it is on disk, or an empty layer when there is none.
fn read(path: &Path) -> UserLangs {
    match std::fs::read_to_string(path) {
        Ok(text) => UserLangs::parse(&text),
        Err(_) => UserLangs::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of this test's own, removed when it goes.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let path = std::env::temp_dir().join(format!("npp-userlang-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("a scratch directory");
            Scratch(path)
        }

        fn file(&self) -> PathBuf {
            self.0.join(FILE)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_file_lives_beside_the_settings() {
        let expected = crate::settings::Settings::path()
            .map(|path| path.with_file_name(FILE));
        assert_eq!(path(), expected);
        assert_eq!(
            path().as_deref().and_then(Path::file_name),
            Some(std::ffi::OsStr::new(FILE))
        );
    }

    #[test]
    fn a_written_file_reads_back_the_same() {
        let _guard = serial();
        let scratch = Scratch::new("round-trip");
        let python = nn_core::lang_by_name("Python").expect("Python");
        let mut layer = UserLangs::default();
        assert!(layer.add_extension(python, "mylang"));
        assert!(layer.add_word(python, "async"));
        save_to(&scratch.file(), &layer).expect("a written file");

        let read_back = load_from(&scratch.file());
        assert_eq!(read_back, layer);
        assert_eq!(read_back.extensions(python), ["mylang"]);
        assert_eq!(read_back.words(python).as_ref(), ["async".to_string()]);
        // And the layer it read is the one in force, which is what a document
        // opened after the row was answered is highlighted by.
        assert_eq!(nn_core::lang::user_langs().line(python), "ext mylang word async");
        nn_core::lang::clear_user_langs();
    }

    #[test]
    fn the_row_adds_an_extension_and_a_word_to_the_language_it_names() {
        let _guard = serial();
        let scratch = Scratch::new("add");
        // `add` writes beside the settings, so the test drives the same three
        // steps with a path of its own: read, add, write.
        let python = nn_core::lang_by_name("Python").expect("Python");
        let mut layer = read(&scratch.file());
        assert_eq!(layer.add_line(python, "mylang word async"), 2);
        save_to(&scratch.file(), &layer).expect("a written file");
        let layer = read(&scratch.file());
        assert_eq!(layer.line(python), "ext mylang word async");
        assert_eq!(nn_core::lang::user_langs().line(python), "ext mylang word async");
        // A second press adds what is new and refuses what is not.
        let mut layer = layer;
        assert_eq!(layer.add_line(python, "mylang2 word await"), 2);
        assert_eq!(layer.add_line(python, "mylang2 word await"), 0);
        nn_core::lang::clear_user_langs();
    }

    #[test]
    fn a_language_that_is_not_built_in_is_refused_rather_than_written() {
        let _guard = serial();
        let before = path().map(|path| std::fs::read_to_string(path).ok());
        for name in ["Plain Text", "C-like", "A Language Nobody Has"] {
            let refused = add(name, "mylang");
            assert!(refused.is_err(), "{name}");
            assert!(refused.unwrap_err().contains("not a built-in language"));
        }
        assert_eq!(path().map(|path| std::fs::read_to_string(path).ok()), before);
    }

    #[test]
    fn a_missing_file_is_an_empty_layer_and_not_a_fault() {
        let _guard = serial();
        let scratch = Scratch::new("missing");
        let layer = load_from(&scratch.file());
        assert!(layer.is_empty());
        assert!(layer.notes().is_empty());
        assert!(nn_core::lang::user_langs().is_empty());
        nn_core::lang::clear_user_langs();
    }

    #[test]
    fn a_hand_edited_file_keeps_what_it_can_and_says_what_it_cannot() {
        let _guard = serial();
        let scratch = Scratch::new("hand-edited");
        std::fs::write(
            scratch.file(),
            "[Klingon]\next = tlh\n\n[Python]\next = mylang\nnonsense\nword = async\n",
        )
        .expect("a hand-edited file");
        let layer = load_from(&scratch.file());
        let python = nn_core::lang_by_name("Python").expect("Python");
        assert_eq!(layer.extensions(python), ["mylang"]);
        assert_eq!(layer.words(python).as_ref(), ["async".to_string()]);
        // Two notes: the language that is not here, and the line that is
        // neither a section nor a key.
        assert_eq!(layer.notes().len(), 2, "{:?}", layer.notes());
        assert!(layer.notes()[0].contains("Klingon"));
        nn_core::lang::clear_user_langs();
    }
}
