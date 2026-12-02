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

//! What Save As writes when the name typed has no extension.
//!
//! The reference puts a checkbox in the Save As dialog and describes the two
//! answers in one sentence: checked, the dialog appends the first extension of
//! the type it is saving; unchecked, the extension is the user's to type. Both
//! front-ends ask the same question of the same typed string, so the rule is
//! here rather than twice -- a name that gains `.txt` in the window and nothing
//! in the terminal would be two editors with two Save As commands.
//!
//! The rule is deliberately narrow. It appends only when the last component of
//! the name carries no dot at all, which leaves `.bashrc`, `notes.` and
//! `archive.tar.gz` untouched: Notepad++ promises to add *an* extension, not to
//! choose one over the one the user wrote.

/// `name`, with `.` and `extension` appended when it has none of its own.
///
/// `None` -- an untitled buffer's language, a language with no extension, or
/// the switch turned off -- returns the name as typed, which is the same answer
/// the unchecked checkbox gives.
///
/// Nothing is appended to a name whose last component is empty, which is a path
/// that ends in a slash: there the user named a folder, and `dir.py` would be a
/// file where a directory was meant.
pub fn with_extension(name: &str, extension: Option<&str>) -> String {
    let Some(extension) = extension
        .map(|extension| extension.trim_start_matches('.'))
        .filter(|extension| !extension.is_empty())
    else {
        return name.to_string();
    };
    let last = name.rsplit('/').next().unwrap_or(name);
    if last.is_empty() || last.contains('.') {
        return name.to_string();
    }
    let mut named = String::with_capacity(name.len() + extension.len() + 1);
    named.push_str(name);
    named.push('.');
    named.push_str(extension);
    named
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_no_extension_gains_the_one_it_is_given() {
        assert_eq!(with_extension("notes", Some("txt")), "notes.txt");
        // The extension is given without its dot by some callers, and the two
        // spellings mean the same thing.
        assert_eq!(with_extension("notes", Some(".txt")), "notes.txt");
        // Only the last component decides, so a dotted folder changes nothing.
        assert_eq!(
            with_extension("/home/x/1.2/notes", Some("py")),
            "/home/x/1.2/notes.py"
        );
    }

    #[test]
    fn a_name_that_has_an_extension_is_left_as_typed() {
        // The user chose `.cxx` over the type's `.cpp`, which is the case the
        // reference names as the reason to type one at all.
        assert_eq!(with_extension("main.cxx", Some("cpp")), "main.cxx");
        // A dot-file is a name, not an extension: `.bashrc` carries no `rc`
        // suffix to replace.
        assert_eq!(with_extension(".bashrc", Some("sh")), ".bashrc");
        // A name that ends in the dot the extension would follow is still a
        // dotted name, and appending to it would write `notes..txt`.
        assert_eq!(with_extension("notes.", Some("txt")), "notes.");
    }

    #[test]
    fn nothing_is_appended_to_a_folder_or_without_an_extension() {
        assert_eq!(with_extension("/home/x/", Some("txt")), "/home/x/");
        assert_eq!(with_extension("notes", None), "notes");
        // A language whose extension table entry is empty appends nothing rather
        // than a bare dot.
        assert_eq!(with_extension("notes", Some("")), "notes");
        assert_eq!(with_extension("notes", Some(".")), "notes");
    }
}
