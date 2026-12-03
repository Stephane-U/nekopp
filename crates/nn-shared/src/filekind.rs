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

//! Which files are not documents.
//!
//! Two settings on the MISC page name an extension whose files hold something
//! other than text: a session file, which lists tabs to open, and a workspace
//! file, which lists projects for the panel. Both are asked in the same four
//! places -- the two openers, which are the single funnel for File > Open, a
//! drop, the command line and a request from a second process, and the two
//! loaders, which must not open one of these where a tab was meant.
//!
//! The comparison is Notepad++'s, from its `isFileSession` and
//! `isFileWorkspace`: the row holds one extension, the manual says without the
//! dot, a value that carries the dot is taken as written, the comparison is
//! against the last segment of the name and ignores case, and an empty row
//! matches nothing. Empty is the default of both rows, which is what makes the
//! feature opt-in: a build nobody has configured opens every file as a
//! document.

use std::path::Path;

/// Whether `path` carries `extension`, as the two MISC rows mean it.
fn has_extension(extension: &str, path: &Path) -> bool {
    let extension = extension.trim();
    let extension = extension.strip_prefix('.').unwrap_or(extension);
    if extension.is_empty() {
        return false;
    }
    let wanted = std::ffi::OsStr::new(extension);
    path.extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(wanted))
}

/// Whether `path` is a file the `Session File Extension` row asks to be loaded
/// as a session rather than shown as text.
pub fn is_session_file(extension: &str, path: &Path) -> bool {
    has_extension(extension, path)
}

/// Whether `path` is a file the `Workspace File Extension` row asks to be
/// loaded as a workspace rather than shown as text.
pub fn is_workspace_file(extension: &str, path: &Path) -> bool {
    has_extension(extension, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rows_extension_names_a_session_file() {
        let path = Path::new("/tmp/work.nps");
        assert!(is_session_file("nps", path));
        // The dot is the manual's not to type, and it is taken when it is.
        assert!(is_session_file(".nps", path));
        // Case does not matter on either side.
        assert!(is_session_file("NPS", path));
        assert!(is_session_file("nps", Path::new("/tmp/work.NPS")));
        // The surrounding spaces of a typed answer are not part of it.
        assert!(is_session_file(" nps ", path));
        // Empty is off, which is the default; a dot on its own is nothing.
        assert!(!is_session_file("", path));
        assert!(!is_session_file("  ", path));
        assert!(!is_session_file(".", path));
        // A file with no extension, and another extension, are documents.
        assert!(!is_session_file("nps", Path::new("/tmp/work")));
        assert!(!is_session_file("nps", Path::new("/tmp/work.txt")));
        // The extension is the last segment, not a prefix of the name.
        assert!(!is_session_file("nps", Path::new("/tmp/work.nps.txt")));
    }

    #[test]
    fn the_two_rows_name_two_kinds_of_file() {
        // The same comparison, and two settings that answer separately: the
        // rows do not share a value, so an extension set in one is not set in
        // the other -- and an extension set in both names both kinds, which is
        // what a reader who typed it twice asked for.
        let workspace = Path::new("/tmp/work.npp-ws");
        assert!(is_workspace_file("npp-ws", workspace));
        assert!(is_session_file("npp-ws", workspace));
        assert!(!is_session_file("nps", workspace));
        assert!(!is_workspace_file("nps", workspace));
        // The dash of `npp-ws` is part of the extension, and not a separator
        // anything splits on: the whole last segment has to match.
        assert!(!is_workspace_file("npp", workspace));
    }
}
