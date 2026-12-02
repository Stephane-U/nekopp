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

//! What the Summary command says about the document in front.
//!
//! Notepad++ opens a small dialog listing the file's path, its timestamps and
//! three counts. This is the list behind that dialog, written once because both
//! programs show it: the window in a centred box, the terminal in a box of its
//! own. The labels come back as keys rather than as sentences, so each
//! front-end can translate them without either one owning the wording.

use std::path::Path;
use std::time::SystemTime;

use nn_core::editor::Editor;

/// The two dates a file carries.
///
/// Held apart from the counts because they are the only part of the list that
/// can be missing: a buffer with no file has no dates, and a file whose creation
/// date the filesystem does not report has one of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Times {
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
}

impl Times {
    /// The dates `path` carries, or none of them when it is not there.
    ///
    /// Read from the filesystem rather than from the open buffer: a document
    /// loaded from disk is a copy, and its byte count and dates are the file's.
    pub fn of(path: &Path) -> Self {
        let Ok(meta) = std::fs::metadata(path) else {
            return Times::default();
        };
        Times {
            created: meta.created().ok(),
            modified: meta.modified().ok(),
        }
    }

    /// Whether neither date is known.
    pub fn is_empty(&self) -> bool {
        self.created.is_none() && self.modified.is_none()
    }
}

/// One row of the sheet: the label as an English key, and the value.
///
/// A pair rather than a formatted line so the caller can translate the label and
/// keep the value as it stands -- a path and a number read the same in every
/// language.
pub type Row = (&'static str, String);

/// The path row's value for a document that has never been written.
pub const UNTITLED: &str = "[No Name]";

/// The rows the Summary sheet lists, in the order it lists them.
///
/// Characters are counted without the line terminators, which is the manual's
/// own distinction: the byte count already covers them, and the two numbers side
/// by side are how a reader tells a file with long lines from one with many.
pub fn details(editor: &Editor, times: Times) -> Vec<Row> {
    let doc = &editor.doc;
    let chars = doc.len_chars();
    let text = doc.slice(0..chars);
    let path = match doc.path() {
        Some(path) => path.display().to_string(),
        None => UNTITLED.to_string(),
    };
    // A file's own size when there is one, and the bytes the text would take
    // when there is not: an unsaved buffer has no other length to give.
    let bytes = match doc.path() {
        Some(path) => std::fs::metadata(path).map(|meta| meta.len()),
        None => Ok(text.len() as u64),
    }
    .unwrap_or(text.len() as u64);
    let characters = text.chars().filter(|ch| *ch != '\n' && *ch != '\r').count();
    let mut rows: Vec<Row> = vec![
        ("Path", path),
        ("Size", format!("{bytes} bytes")),
        ("Characters", format!("{characters}")),
        ("Words", format!("{}", text.split_whitespace().count())),
        ("Lines", format!("{}", doc.len_lines())),
    ];
    for (label, date) in [("Created", times.created), ("Modified", times.modified)] {
        let Some(date) = date else {
            continue;
        };
        let Some(seconds) = date
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|since| since.as_secs() as i64)
        else {
            continue;
        };
        rows.push((label, nn_core::datetime::local_stamp(seconds)));
    }
    rows
}

/// The one sentence form, for a front-end with no room for a box.
///
/// The words are counted by `split_whitespace`, which is what the window has
/// always done: a run of spaces is one gap, not four, and a document of blank
/// lines has no words in it.
pub fn of(editor: &Editor) -> String {
    let doc = &editor.doc;
    let chars = doc.len_chars();
    let lines = doc.len_lines();
    let words = doc.slice(0..chars).split_whitespace().count();
    let selected = editor.selection_len();
    if selected > 0 {
        let selected_words = editor.selected_text().split_whitespace().count();
        format!(
            "{lines} lines, {words} words, {chars} characters; selection: \
             {selected} characters, {selected_words} words"
        )
    } else {
        format!("{lines} lines, {words} words, {chars} characters")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::document::Document;
    use nn_core::selection::Selection;

    fn editor(text: &str) -> Editor {
        Editor::new(Document::from_text(text))
    }

    #[test]
    fn the_details_list_the_counts_and_no_dates_for_an_untitled_buffer() {
        let ed = editor("one two\nthree\n");
        let rows = details(&ed, Times::default());
        let labels: Vec<&str> = rows.iter().map(|(label, _)| *label).collect();
        assert_eq!(
            labels,
            vec!["Path", "Size", "Characters", "Words", "Lines"],
        );
        assert_eq!(rows[0].1, UNTITLED);
        // Fourteen bytes of text, twelve characters once the two terminators
        // are out, three words and three lines.
        assert_eq!(rows[1].1, "14 bytes");
        assert_eq!(rows[2].1, "12");
        assert_eq!(rows[3].1, "3");
        assert_eq!(rows[4].1, "3");
    }

    #[test]
    fn a_file_on_disk_gives_its_own_size_and_dates() {
        let path = std::env::temp_dir().join(format!("npp-summary-{}.txt", std::process::id()));
        std::fs::write(&path, "abcdef\n").expect("write");
        let mut doc = Document::from_text("abcdef\n");
        doc.set_path(&path);
        let ed = Editor::new(doc);
        let rows = details(&ed, Times::of(&path));
        assert_eq!(rows[0].1, path.display().to_string());
        // Seven bytes on disk, six characters without the terminator.
        assert_eq!(rows[1].1, "7 bytes");
        assert_eq!(rows[2].1, "6");
        // The dates are the file's, and the modification one is always there.
        let labels: Vec<&str> = rows.iter().map(|(label, _)| *label).collect();
        assert!(labels.contains(&"Modified"), "{labels:?}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_document_with_no_selection_is_three_counts() {
        // Three lines, four words, and the terminator after `b` counts as a
        // character of its own -- which is why the sentence is written once.
        let ed = editor("a b\nc\n");
        assert_eq!(of(&ed), "3 lines, 3 words, 6 characters");
    }

    #[test]
    fn a_selection_adds_what_it_covers() {
        let mut ed = editor("one two\nthree\n");
        ed.selections.set_single(Selection::new(0, 7));
        assert_eq!(
            of(&ed),
            "3 lines, 3 words, 14 characters; selection: 7 characters, 2 words"
        );
    }

    #[test]
    fn a_caret_alone_is_not_a_selection() {
        let mut ed = editor("plain");
        ed.set_caret(2);
        assert_eq!(of(&ed), "1 lines, 1 words, 5 characters");
    }
}
