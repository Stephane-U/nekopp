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

//! The open buffers a folder search reads before the disk.
//!
//! The manual's rule is that Find in Files matches what the tabs hold, not what
//! is on the disk: a line the reader is still typing is a line the search can
//! find. `nn_core::FindInFiles` cannot know about tabs -- it has no documents in
//! it -- so it asks through two callbacks, and this module is what both
//! front-ends hand them.
//!
//! Two parts, because a search and a replace are two directions. [`Buffers`] is
//! the map a walk reads a file's text from, keyed by path. [`Writes`] is where a
//! replace leaves the new text of a file a tab holds: the walk must not write
//! that text to the disk -- the tab is unsaved, and putting the answer on the
//! disk behind the tab's back would then be overwritten by the tab's own save --
//! so it is collected while the walk runs and applied to the tabs afterwards,
//! which is also the shape that borrows cleanly.
//!
//! **Why a path is not compared with `==`.** The walk builds its paths from the
//! directory it was given, and a tab's path came from a file dialog, a session
//! file or a command line: `/tmp/x/a.txt` and `./x/a.txt` are the same file and
//! `/tmp/x/./a.txt` is a third spelling of it. [`same_file`] answers for both, at
//! the price of a `canonicalize` only when the two strings differ -- and the two
//! crates that draw a list of documents have compared paths by string equality
//! for passes, which is why this module exists rather than a fourth copy of a
//! `==` that would miss the unsaved tab it was asked about.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Whether two paths name the same file.
///
/// Equal strings are the same file without asking the filesystem, which is the
/// common case and the one that must not cost a syscall. Otherwise both are
/// canonicalised: a path that does not exist canonicalises to nothing, and two
/// paths nobody can find are only the same file when they were written the same
/// way -- so the answer is `false` rather than a guess.
pub fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The text of every open document that has a path.
///
/// An untitled buffer is not in it: a search over a directory has no way to name
/// a document that has no name, and inventing one would put a hit in the results
/// that cannot be opened. "Find All in Current Document" is the command for a
/// buffer like that, and it reads the tab directly.
#[derive(Debug, Clone, Default)]
pub struct Buffers {
    /// One entry per document, in tab order, so a test can say what is in it.
    texts: Vec<(PathBuf, String)>,
}

impl Buffers {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `text` as the unsaved contents of `path`.
    ///
    /// A second insert for the same file replaces the first rather than adding a
    /// second row: a window that opens the same file twice hands one path twice,
    /// and a search must not find it twice.
    pub fn insert(&mut self, path: &Path, text: &str) {
        match self
            .texts
            .iter_mut()
            .find(|(known, _)| same_file(known, path))
        {
            Some((_, held)) => *held = text.to_string(),
            None => self.texts.push((path.to_path_buf(), text.to_string())),
        }
    }

    /// The text recorded for `path`, or `None` when no tab holds that file.
    pub fn get(&self, path: &Path) -> Option<&str> {
        self.texts
            .iter()
            .find(|(known, _)| same_file(known, path))
            .map(|(_, text)| text.as_str())
    }

    /// How many documents are in the set.
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// The reader [`nn_core::FindInFiles::with_reader`] takes.
    ///
    /// The set is copied into the closure, which is what the callback's
    /// `'static` bound needs; a document is a few kilobytes of text per tab and
    /// the copy happens once per search, not once per file walked.
    pub fn reader(&self) -> impl Fn(&Path) -> Option<String> + Send + Sync + 'static {
        let texts = self.texts.clone();
        move |path| {
            texts
                .iter()
                .find(|(known, _)| same_file(known, path))
                .map(|(_, text)| text.clone())
        }
    }
}

/// The new text a replace produced for a file a tab holds.
///
/// Shared rather than returned because the walk calls it while the shell still
/// borrows its documents immutably: what the callback collects is applied after
/// the search returns, when the shell can borrow them mutably again.
#[derive(Debug, Clone, Default)]
pub struct Writes {
    /// One entry per buffered file the replace changed, in walk order.
    made: Arc<Mutex<Vec<(PathBuf, String)>>>,
}

impl Writes {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// The writer [`nn_core::FindInFiles::with_writer`] takes.
    pub fn writer(&self) -> impl Fn(&Path, &str) + Send + Sync + 'static {
        let made = Arc::clone(&self.made);
        move |path, text| {
            if let Ok(mut made) = made.lock() {
                made.push((path.to_path_buf(), text.to_string()));
            }
        }
    }

    /// Takes what was written, leaving the set empty.
    ///
    /// Taking rather than reading, because the shell applies each text once: a
    /// second application would dirty a tab that is already dirty and, worse,
    /// would re-apply the text after the reader had typed over it.
    pub fn take(&self) -> Vec<(PathBuf, String)> {
        match self.made.lock() {
            Ok(mut made) => std::mem::take(&mut *made),
            Err(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("npp-shared-buffers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn a_path_written_two_ways_is_one_file() {
        let dir = temp_dir("same");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "one").unwrap();
        assert!(same_file(&file, &file));
        // The same file reached through a `..` step, which is what a prompt's
        // directory and a session file routinely disagree about. A `.` does not
        // do it: `Path` compares its components and one-component is one of them.
        let roundabout = dir.join("sub").join("..").join("a.txt");
        assert_ne!(&file, &roundabout, "the two paths differ on purpose");
        assert!(same_file(&file, &roundabout));
        // A file nobody can find is only itself, which is the answer that keeps
        // this from matching every nonexistent path to every other.
        assert!(!same_file(Path::new("/nowhere/a.txt"), Path::new("/nowhere/b.txt")));
    }

    #[test]
    fn the_set_answers_for_the_file_a_walk_would_hand_it() {
        let dir = temp_dir("set");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "on disk").unwrap();
        let mut buffers = Buffers::new();
        assert!(buffers.is_empty());
        buffers.insert(&file, "in the tab");
        assert_eq!(buffers.len(), 1);
        assert_eq!(buffers.get(&file), Some("in the tab"));
        // The walk's spelling of the same path finds the tab's text, and a file
        // no tab holds is left to the disk.
        let roundabout = dir.join("sub").join("..").join("a.txt");
        assert_eq!(buffers.get(&roundabout), Some("in the tab"));
        assert_eq!(buffers.get(&dir.join("b.txt")), None);
        let reader = buffers.reader();
        assert_eq!(reader(&roundabout), Some("in the tab".to_string()));
        assert_eq!(reader(&dir.join("b.txt")), None);
        // A second insert for the same file replaces the first.
        buffers.insert(&roundabout, "typed over");
        assert_eq!(buffers.len(), 1);
        assert_eq!(buffers.get(&file), Some("typed over"));
    }

    #[test]
    fn a_replace_leaves_its_text_where_the_shell_can_apply_it() {
        let writes = Writes::new();
        let writer = writes.writer();
        let path = Path::new("/x/a.txt");
        writer(path, "new text");
        writer(Path::new("/x/b.txt"), "other");
        // The shell applies what was collected once: taking empties the set so a
        // second application cannot reinstate text the reader has typed over.
        let made = writes.take();
        assert_eq!(made.len(), 2);
        assert_eq!(made[0].0, PathBuf::from("/x/a.txt"));
        assert_eq!(made[0].1, "new text");
        assert_eq!(made[1].1, "other");
        assert!(writes.take().is_empty());
    }
}
