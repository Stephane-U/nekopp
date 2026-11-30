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

//! The six rows that work on the lines carrying a bookmark.
//!
//! Cut, copy, paste to, remove, remove the others and invert: six commands whose
//! whole difficulty is arithmetic on lines. Deleting a line means deleting its
//! break as well, or a blank row is left where it was; pasting onto marked lines
//! means one pasted row per bookmark, in order, stopping at the last bookmark
//! rather than inventing rows to put the rest on; and the edits go to
//! `replace_ranges`, which wants them sorted by where they start and a range in
//! characters rather than in lines.
//!
//! None of that is a decision about a screen, so it is here rather than in either
//! front-end: a second copy of it would be a second answer to what removing a
//! line leaves behind. What each shell keeps is the part it alone can do -- the
//! window its clipboard and its repaint, the terminal its `OSC 52` and the
//! sentence on the bar.

use std::ops::Range;

use nn_core::document::Document;

/// Which of the six rows runs.
///
/// One enum rather than six trait methods, for the reason `KeepTabs` is one: the
/// rows differ in the answer to "what happens to the marked lines", and each
/// answer is one word here and one arm in each shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lines {
    /// Take the marked lines to the clipboard and out of the document.
    Cut,
    /// Take them to the clipboard and leave them where they are.
    Copy,
    /// Put one line of the clipboard on each marked line.
    Paste,
    /// Take the marked lines out.
    Remove,
    /// Take every line out that carries no bookmark.
    RemoveUnmarked,
    /// Turn every line's bookmark round: marked becomes unmarked, and back.
    Inverse,
}

/// What the bar says when a row that needs a bookmark is run without one, in the
/// words the window has always used.
pub fn none() -> &'static str {
    "No bookmarked lines"
}

/// The lines carrying a bookmark, in order.
pub fn marked(doc: &Document) -> Vec<usize> {
    (0..doc.len_lines())
        .filter(|&line| doc.is_bookmarked(line))
        .collect()
}

/// The text of `lines`, one row per line, ready for a clipboard.
///
/// Joined with `\n` whatever the document's own line ending is, because a
/// clipboard is text and not a file: the line ending is decided again when a
/// document is written.
pub fn text_of(doc: &Document, lines: &[usize]) -> String {
    let mut out = String::new();
    for (at, &line) in lines.iter().enumerate() {
        if at > 0 {
            out.push('\n');
        }
        out.push_str(&doc.line(line));
    }
    out
}

/// The edits that take `lines` out, each with the break that follows it.
///
/// The break is what makes the difference between removing a line and blanking
/// it. The last line of a document may have no break of its own, which is the one
/// case where the range stops at the line's end.
pub fn removal_edits(doc: &Document, lines: &[usize]) -> Vec<(Range<usize>, String)> {
    let mut edits: Vec<(Range<usize>, String)> = lines
        .iter()
        .map(|&line| {
            let range = doc.line_range(line);
            let end = if range.end < doc.len_chars() {
                range.end + 1
            } else {
                range.end
            };
            (range.start..end, String::new())
        })
        .collect();
    // Sorted by where they start, which is the order `replace_ranges` expects:
    // the ranges are absolute, so applying them in one pass needs them in order.
    edits.sort_by_key(|(range, _)| range.start);
    edits
}

/// Every line `keep` does not name.
pub fn others(doc: &Document, keep: &[usize]) -> Vec<usize> {
    (0..doc.len_lines())
        .filter(|line| !keep.contains(line))
        .collect()
}

/// One pasted row per marked line, in order.
///
/// A clipboard with more rows than there are bookmarks stops at the last
/// bookmark rather than inventing lines to put the rest on; a clipboard with
/// fewer leaves the last bookmarks alone. Each row keeps its line's break, since
/// the range is the line's text and not the break after it.
pub fn paste_edits(doc: &Document, lines: &[usize], text: &str) -> Vec<(Range<usize>, String)> {
    lines
        .iter()
        .zip(text.lines())
        .map(|(&line, row)| {
            let start = doc.line_to_char(line);
            (start..start + doc.line_len(line), row.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document of `lines`, with the given ones bookmarked.
    fn document(lines: &[&str], marked_lines: &[usize]) -> Document {
        let mut doc = Document::from_text(&format!("{}\n", lines.join("\n")));
        for &line in marked_lines {
            doc.toggle_bookmark(line);
        }
        doc
    }

    /// What the edits add up to: the document with them applied, top to bottom.
    fn applied(doc: &Document, mut edits: Vec<(Range<usize>, String)>) -> String {
        edits.sort_by_key(|(range, _)| range.start);
        let mut text: Vec<char> = doc.text().chars().collect();
        for (range, replacement) in edits.into_iter().rev() {
            text.splice(range, replacement.chars());
        }
        text.into_iter().collect()
    }

    #[test]
    fn the_marked_lines_are_found_once_each_in_order() {
        let doc = document(&["one", "two", "three", "four"], &[2, 0]);
        assert_eq!(marked(&doc), [0, 2]);
        assert_eq!(text_of(&doc, &[0, 2]), "one\nthree");
        assert!(marked(&document(&["one"], &[])).is_empty());
    }

    #[test]
    fn removing_a_line_takes_its_break_with_it() {
        let doc = document(&["one", "two", "three"], &[1]);
        let edits = removal_edits(&doc, &[1]);
        assert_eq!(applied(&doc, edits), "one\nthree\n");
        // The last line has no break of its own, and removing it leaves the break
        // of the line above rather than eating past the end.
        let edits = removal_edits(&doc, &[2]);
        assert_eq!(applied(&doc, edits), "one\ntwo\n");
        // Two lines out of the middle, in either order given.
        let edits = removal_edits(&doc, &[2, 0]);
        assert_eq!(applied(&doc, edits), "two\n");
    }

    #[test]
    fn keeping_the_marked_lines_drops_every_other_one() {
        let doc = document(&["one", "two", "three", "four"], &[1, 3]);
        // The empty line after the last break counts as a line, the way it does
        // for every other row; removing it takes nothing away.
        let drop = others(&doc, &[1, 3]);
        assert_eq!(drop, [0, 2, 4]);
        let edits = removal_edits(&doc, &drop);
        assert_eq!(applied(&doc, edits), "two\nfour\n");
    }

    #[test]
    fn a_paste_puts_one_row_on_each_marked_line_and_stops_at_the_last() {
        let doc = document(&["one", "two", "three"], &[0, 2]);
        let edits = paste_edits(&doc, &[0, 2], "alpha\nbeta");
        assert_eq!(applied(&doc, edits), "alpha\ntwo\nbeta\n");
        // More rows than bookmarks: the extra rows are dropped rather than put
        // somewhere they were not asked for.
        let edits = paste_edits(&doc, &[1], "alpha\nbeta\ngamma");
        assert_eq!(applied(&doc, edits), "one\nalpha\nthree\n");
    }
}
