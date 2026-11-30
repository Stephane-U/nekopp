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

//! What the four rows that copy a path hand over.
//!
//! Two questions, asked twice: the current file or every open file, and the name
//! alone or the whole path. The answers are composed here rather than in each
//! shell because this is the kind of thing that goes wrong quietly -- a name row
//! that pasted a full path looks right on the status line and wrong in the file it
//! was pasted into, and nobody sees it until the paste happens.
//!
//! A buffer with no file is skipped rather than named `new 1`: the rows are about
//! files, and a name that is not one would be a lie in a list the reader is about
//! to paste into a shell.

use std::path::Path;

/// `path` as these rows hand it over: the file's name alone, or the whole path.
///
/// A path with no file name -- a root, or something ending in `..` -- falls back
/// to the whole path, because an empty clipboard is worse than a long one.
pub fn one(path: &Path, whole: bool) -> String {
    if whole {
        return path.display().to_string();
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// The same for every document that has a file, in the order the tabs are in.
///
/// One entry per document, so the caller joins them with a newline and counts them
/// by the length of what came back.
pub fn all<'a>(paths: impl IntoIterator<Item = &'a Path>, whole: bool) -> Vec<String> {
    paths.into_iter().map(|path| one(path, whole)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_wins_over_a_path_and_the_whole_thing_wins_when_it_ends_in_dots() {
        let path = Path::new("/tmp/notes.txt");
        assert_eq!(one(path, false), "notes.txt");
        assert_eq!(one(path, true), "/tmp/notes.txt");
        // No file name to take, so the path stands in: an empty answer would put
        // nothing on the clipboard and say nothing about it.
        assert_eq!(one(Path::new("/tmp/.."), false), "/tmp/..");
        assert_eq!(one(Path::new("/"), false), "/");
    }

    #[test]
    fn every_document_keeps_its_own_line_and_the_order_of_the_tabs() {
        let paths = [
            Path::new("/tmp/one.txt"),
            Path::new("/var/two.rs"),
            Path::new("/etc/three.conf"),
        ];
        let names = all(paths.iter().copied(), false);
        assert_eq!(names, ["one.txt", "two.rs", "three.conf"]);
        assert_eq!(
            names.join("\n"),
            "one.txt\ntwo.rs\nthree.conf",
            "one per line, in tab order"
        );
        let whole = all(paths.iter().copied(), true);
        assert_eq!(whole[1], "/var/two.rs");
        assert!(all(std::iter::empty(), true).is_empty());
    }
}
