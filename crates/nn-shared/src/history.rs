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

//! The patterns and replacements the find bar remembers.
//!
//! One file, `find_history.txt`, and one rule for what an entry is, because
//! both front-ends keep this history and a reader who searched for something
//! in the window should find it in the terminal. What each front-end does with
//! the list differs -- the window shows a field's history as a dropdown, the
//! terminal steps it in the field -- and that is the shell's business; the
//! order, the cap, the removal and the file are here.
//!
//! Newest first, because that is the entry a reader wants: the thing they
//! searched for a minute ago. A text that is already in the list moves to the
//! front rather than appearing twice, and the list stops at [`MAX`]. Removing
//! one entry is the manual's gesture -- "highlighting the item to be removed,
//! and pressing the Delete key" -- and it is why this module exists rather than
//! a `Vec` per shell.

/// How many entries a field's history keeps.
///
/// Twenty, which is what this editor kept before the count was written down
/// anywhere: enough to cover a session's searching, short enough that a
/// dropdown is a list rather than a scroll.
pub const MAX: usize = 20;

/// Which of the bar's two fields an entry belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// The pattern.
    Find,
    /// The text a replacement writes.
    Replace,
}

impl Field {
    /// The word this field's entries are written under in the file.
    ///
    /// One word rather than a table with a heading: the file is read by both
    /// front-ends and by this version only, so a word is enough.
    pub fn key(self) -> &'static str {
        match self {
            Field::Find => "find",
            Field::Replace => "replace",
        }
    }

    /// The field's own word for a message: `find` and `replace` again, as the
    /// file spells them.
    pub fn label(self) -> &'static str {
        self.key()
    }
}

/// The two lists, as a shell holds them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    /// The patterns, newest first.
    pub find: Vec<String>,
    /// The replacements, newest first.
    pub replace: Vec<String>,
}

impl History {
    /// An empty history.
    pub fn new() -> Self {
        Self::default()
    }

    /// The entries of `field`.
    pub fn entries(&self, field: Field) -> &[String] {
        match field {
            Field::Find => &self.find,
            Field::Replace => &self.replace,
        }
    }

    /// The entries of `field`, to be filed into.
    pub fn entries_mut(&mut self, field: Field) -> &mut Vec<String> {
        match field {
            Field::Find => &mut self.find,
            Field::Replace => &mut self.replace,
        }
    }

    /// Whether `field` has nothing in it.
    pub fn is_empty(&self, field: Field) -> bool {
        self.entries(field).is_empty()
    }

    /// Files `text` at the front of `field`, and says whether the list moved.
    pub fn remember(&mut self, field: Field, text: &str) -> bool {
        remember(self.entries_mut(field), text)
    }

    /// Drops entry `index` of `field`, and returns it.
    pub fn remove(&mut self, field: Field, index: usize) -> Option<String> {
        remove(self.entries_mut(field), index)
    }

    /// Keeps at most [`MAX`] entries of each field, as a file may hold more.
    pub fn truncate(&mut self) {
        self.find.truncate(MAX);
        self.replace.truncate(MAX);
    }

    /// The history as the text of `find_history.txt`.
    ///
    /// One line per entry, prefixed with the field's word, which is the format
    /// this file has had since the window started remembering anything: a
    /// pattern holding a newline is written as it is, and a reader who opens
    /// the file sees their patterns one per line.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (field, list) in [(Field::Find, &self.find), (Field::Replace, &self.replace)] {
            for entry in list {
                out.push_str(field.key());
                out.push(' ');
                out.push_str(entry);
                out.push('\n');
            }
        }
        out
    }

    /// The history a file's text holds.
    ///
    /// A line that names neither field is dropped rather than guessed at, which
    /// is what the window's reader did: the two prefixes are the whole format,
    /// and a file edited by hand keeps whatever still reads.
    pub fn parse(text: &str) -> Self {
        let mut history = Self::new();
        for line in text.lines() {
            let (field, entry) = match line.strip_prefix("find ") {
                Some(rest) => (Field::Find, rest),
                None => match line.strip_prefix("replace ") {
                    Some(rest) => (Field::Replace, rest),
                    None => continue,
                },
            };
            history.entries_mut(field).push(entry.to_string());
        }
        history.truncate();
        history
    }
}

/// Files `text` at the front of `list`, and says whether the list moved.
///
/// Empty text is not a search and is not remembered, which is the rule both
/// front-ends have to share: a bar closed on an empty field would otherwise
/// push an empty entry every time it was opened and shut. A text already in the
/// list moves to the front rather than appearing twice, and the list stops at
/// [`MAX`].
///
/// A free function over the `Vec` rather than a method on [`History`] alone,
/// because the window's bar holds its two lists itself -- it shapes them into
/// rows and reads them by field all over the place -- and a rule about what one
/// list holds should not need the other one beside it.
pub fn remember(list: &mut Vec<String>, text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let was_front = list.first().is_some_and(|entry| entry == text);
    let before = list.clone();
    list.retain(|entry| entry != text);
    list.insert(0, text.to_string());
    list.truncate(MAX);
    !was_front || *list != before
}

/// Drops entry `index` of `list`, and returns it.
///
/// The manual's per-entry delete: "highlighting the item to be removed, and
/// pressing the Delete key". The order is kept, so the entry under the cursor
/// is the one that goes and the rows below it move up by one.
pub fn remove(list: &mut Vec<String>, index: usize) -> Option<String> {
    if index >= list.len() {
        return None;
    }
    Some(list.remove(index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remembered_text_goes_to_the_front_and_stops_at_the_cap() {
        let mut history = History::new();
        assert!(history.is_empty(Field::Find));
        assert!(history.remember(Field::Find, "one"));
        assert!(!history.is_empty(Field::Find));
        history.remember(Field::Find, "two");
        assert_eq!(history.entries(Field::Find), ["two", "one"]);
        // The same text again moves, and does not double.
        history.remember(Field::Find, "one");
        assert_eq!(history.entries(Field::Find), ["one", "two"]);
        // Empty text is not a search.
        assert!(!history.remember(Field::Find, ""));
        assert_eq!(history.entries(Field::Find).len(), 2);
        // And the cap is the manual's twenty.
        for index in 0..25 {
            history.remember(Field::Find, &format!("pattern {index}"));
        }
        assert_eq!(history.entries(Field::Find).len(), MAX);
        assert_eq!(history.entries(Field::Find)[0], "pattern 24");
        // The other field is untouched by any of it.
        assert!(history.is_empty(Field::Replace));
        history.remember(Field::Replace, "text");
        assert_eq!(history.entries(Field::Replace), ["text"]);
    }

    #[test]
    fn one_entry_can_be_dropped_by_its_index() {
        let mut history = History::parse("find one\nfind two\nfind three\nreplace r\n");
        assert_eq!(history.remove(Field::Find, 1).as_deref(), Some("two"));
        assert_eq!(history.entries(Field::Find), ["one", "three"]);
        // Past the end is nothing to remove, and the list stays as it was.
        assert_eq!(history.remove(Field::Find, 9), None);
        assert_eq!(history.entries(Field::Find), ["one", "three"]);
        // Only the named field moves.
        assert_eq!(history.remove(Field::Replace, 0).as_deref(), Some("r"));
        assert!(history.is_empty(Field::Replace));
    }

    #[test]
    fn the_file_round_trips_and_keeps_what_it_can_read() {
        let mut history = History::new();
        history.remember(Field::Find, "a & b");
        history.remember(Field::Find, "\\t+");
        history.remember(Field::Replace, "  spaced  ");
        let text = history.render();
        assert_eq!(text, "find \\t+\nfind a & b\nreplace   spaced  \n");
        assert_eq!(History::parse(&text), history);
        // A line that names neither field is dropped, and the rest survives.
        let edited = "nothing\nfind kept\n";
        assert_eq!(
            History::parse(edited).entries(Field::Find),
            ["kept".to_string()]
        );
        // A file with more than the cap is cut on the way in.
        let long: String = (0..30).map(|index| format!("find p{index}\n")).collect();
        assert_eq!(History::parse(&long).entries(Field::Find).len(), MAX);
        assert_eq!(History::new().render(), "");
    }
}
