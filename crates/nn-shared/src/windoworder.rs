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

//! The order the Window menu's ten sort rows put the open documents in.
//!
//! Only the order: what a document *is* -- a strip name, a path, a length and a
//! timestamp -- is read by the shell that has the documents, and handed here as
//! a [`Window`]. So the window and the terminal sort by the same ten keys
//! without either one learning how the other keeps its tabs, and a new key
//! added to `nn_shared::action` is one arm here rather than two that disagree.
//!
//! The answer is a list of indices rather than a reordered list of documents,
//! because reordering belongs to the shell: a `Tab` owns an editor, a
//! highlighter and a fold tree, and this module has no business moving those.

use std::path::Path;

use crate::action::WindowSort;

/// One open document, as a sort key reads it.
pub struct Window<'a> {
    /// The name the tab strip shows, which is the file's name or `[No Name]`.
    pub title: String,
    /// The file the document is saved to, or `None` for a buffer with no file.
    pub path: Option<&'a Path>,
    /// The length of the text, in characters.
    pub chars: usize,
    /// The file's modification time, in seconds since the epoch, or `None` when
    /// there is no file or its timestamp could not be read.
    pub modified: Option<u64>,
}

/// A file's modification time in seconds since the epoch, or `None` when there
/// is no file there to ask.
///
/// `SystemTime` is not `Ord` because it can stand before the epoch; the seconds
/// count is, and a file's mtime is never near enough to the epoch for the sign
/// to matter. This is the number [`Window::modified`] carries.
pub fn modified_seconds(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|stamp| stamp.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_secs())
}

/// The indices of `windows`, in the order `sort` puts them.
///
/// Every sort is stable: two documents that compare alike stay in the order
/// they were opened, which is the only answer that lets a reader run the same
/// command twice without the strip moving under them.
pub fn order(sort: WindowSort, windows: &[Window<'_>]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..windows.len()).collect();
    match sort {
        // The two numeric keys compare numbers, so the descending direction is
        // the count subtracted from the largest one rather than a reversed
        // vector, which would throw the stability away.
        WindowSort::SizeAsc | WindowSort::SizeDesc => {
            order.sort_by_key(|&index| {
                let len = windows[index].chars;
                if sort == WindowSort::SizeAsc {
                    len
                } else {
                    usize::MAX - len
                }
            });
        }
        WindowSort::ModifiedAsc | WindowSort::ModifiedDesc => {
            order.sort_by_key(|&index| {
                let secs = windows[index].modified.unwrap_or(0);
                if sort == WindowSort::ModifiedAsc {
                    secs
                } else {
                    u64::MAX - secs
                }
            });
        }
        _ => {
            let descending = matches!(
                sort,
                WindowSort::NameDesc | WindowSort::PathDesc | WindowSort::TypeDesc
            );
            order.sort_by_cached_key(|&index| {
                let window = &windows[index];
                let text = match sort {
                    WindowSort::NameAsc | WindowSort::NameDesc => window.title.clone(),
                    WindowSort::PathAsc | WindowSort::PathDesc => window
                        .path
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| window.title.clone()),
                    _ => window
                        .path
                        .and_then(|path| path.extension())
                        .map(|extension| extension.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                };
                if descending {
                    // Reversing the key rather than the vector keeps the sort
                    // stable, so two documents with the same name stay in the
                    // order they were opened.
                    text.chars()
                        .map(|c| char::MAX as u32 - c as u32)
                        .collect::<Vec<u32>>()
                } else {
                    text.chars().map(|c| c as u32).collect::<Vec<u32>>()
                }
            });
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Three documents: one saved text file, one saved Rust file, and a buffer
    /// with no file at all.
    fn windows() -> (Vec<PathBuf>, Vec<&'static str>) {
        (
            vec![
                PathBuf::from("/tmp/b.txt"),
                PathBuf::from("/tmp/a.rs"),
                PathBuf::from("/tmp/c.txt"),
            ],
            vec!["b.txt", "a.rs", "c.txt"],
        )
    }

    fn built<'a>(paths: &'a [PathBuf], titles: &[&'a str]) -> Vec<Window<'a>> {
        paths
            .iter()
            .zip(titles)
            .enumerate()
            .map(|(index, (path, title))| Window {
                title: title.to_string(),
                path: Some(path.as_path()),
                chars: [30, 10, 20][index],
                modified: Some([300, 100, 200][index]),
            })
            .collect()
    }

    #[test]
    fn names_sort_both_ways() {
        let (paths, titles) = windows();
        let windows = built(&paths, &titles);
        assert_eq!(order(WindowSort::NameAsc, &windows), [1, 0, 2]);
        assert_eq!(order(WindowSort::NameDesc, &windows), [2, 0, 1]);
    }

    #[test]
    fn paths_and_types_sort_by_what_they_name() {
        let (paths, titles) = windows();
        let windows = built(&paths, &titles);
        assert_eq!(order(WindowSort::PathAsc, &windows), [1, 0, 2]);
        assert_eq!(order(WindowSort::PathDesc, &windows), [2, 0, 1]);
        // `a.rs` is the only one with an extension, and an extension sorts before
        // the empty strings of the two `.txt` files.
        assert_eq!(order(WindowSort::TypeAsc, &windows), [1, 0, 2]);
        assert_eq!(order(WindowSort::TypeDesc, &windows), [0, 2, 1]);
    }

    #[test]
    fn lengths_and_timestamps_sort_by_their_numbers() {
        let (paths, titles) = windows();
        let windows = built(&paths, &titles);
        assert_eq!(order(WindowSort::SizeAsc, &windows), [1, 2, 0]);
        assert_eq!(order(WindowSort::SizeDesc, &windows), [0, 2, 1]);
        assert_eq!(order(WindowSort::ModifiedAsc, &windows), [1, 2, 0]);
        assert_eq!(order(WindowSort::ModifiedDesc, &windows), [0, 2, 1]);
    }

    #[test]
    fn two_documents_that_compare_alike_keep_the_order_they_were_opened_in() {
        let paths = [PathBuf::from("/tmp/x.txt"), PathBuf::from("/tmp/y.txt")];
        let titles = ["same.txt", "same.txt"];
        let windows = built(&paths, &titles);
        assert_eq!(order(WindowSort::NameAsc, &windows), [0, 1]);
        assert_eq!(order(WindowSort::NameDesc, &windows), [0, 1]);
        // A buffer with no file has no timestamp; it sorts as the oldest rather
        // than being dropped or panicking.
        let mut windows = built(&paths, &titles);
        windows[0].modified = None;
        assert_eq!(order(WindowSort::ModifiedAsc, &windows), [0, 1]);
    }
}
