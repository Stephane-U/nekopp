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

//! The session as a plugin sees it: one `(path, text)` per open document.
//!
//! `doc_count`, `doc_path`, `doc_text_len` and `doc_text_read` reach every
//! document the session has open, by index in tab order, and the host is what
//! answers them -- but a host has no idea what a tab is. The list is the
//! shell's, and both shells build it here so that one document is one row in
//! both: a buffer that was never saved has no path, and the empty string is
//! what says so rather than the title the strip shows, because a plugin joining
//! a folder to `new 1` would be joining it to nothing.
//!
//! The text is a copy, and the copy is the contract: a plugin reading another
//! tab must not be able to write to it, and a copy is the only way to promise
//! that without making the reader's document depend on a plugin behaving. The
//! list is taken once per command -- the moment the shell is about to run one --
//! rather than kept in step per frame, because copying every open document on
//! every repaint is a price a redraw may not charge.

use nn_core::Document;

/// The open documents, in tab order, as `Plugins::set_documents` takes them.
///
/// A path is the file's whole path, spelled the way the tab holds it, since a
/// plugin is a program and `notes.txt` in one folder of forty is not a name.
pub fn documents<'a>(docs: impl IntoIterator<Item = &'a Document>) -> Vec<(String, String)> {
    docs.into_iter()
        .map(|doc| {
            let path = doc
                .path()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            (path, doc.text())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn every_document_arrives_with_its_path_and_the_tab_order_is_kept() {
        let mut named = Document::from_text("one\n");
        named.set_path(Path::new("/tmp/notes/one.txt"));
        let unnamed = Document::from_text("two\n");
        let docs = documents([&named, &unnamed]);
        assert_eq!(
            docs,
            [
                ("/tmp/notes/one.txt".to_string(), "one\n".to_string()),
                // A buffer with no file is a row with no path, not a row named
                // after its title: `doc_path` answers nothing, which is what a
                // plugin tests for before joining a folder to it.
                (String::new(), "two\n".to_string()),
            ]
        );
    }

    #[test]
    fn the_text_is_the_document_s_own_and_a_session_with_nothing_open_is_an_empty_list() {
        let doc = Document::from_text("alpha\nbeta\n");
        let docs = documents([&doc]);
        assert_eq!(docs[0].1, "alpha\nbeta\n");
        assert!(documents(std::iter::empty()).is_empty());
    }
}
