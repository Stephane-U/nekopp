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

//! What survives a restart: the recent file list and the open tabs.
//!
//! Notepad++ reopens the files you had open and remembers where you were in
//! them, and that is most of what makes an editor feel like a place you return
//! to rather than a program you launch. This module owns the file format and
//! nothing else — the application decides when to read and write it.
//!
//! The format is line-oriented and deliberately dumb: a keyword, a space, and
//! the rest of the line. Numbers come before paths so that a path containing
//! spaces needs no quoting.

use std::path::{Path, PathBuf};

use crate::tabcolour::TabColour;

/// How many recent files to remember.
///
/// The ceiling the Recent Files Count row allows, rather than the number it
/// shows: the row decides how many of these the File menu lists, and a list cut
/// at ten here would make raising the row lose what it asked for. See
/// [`crate::settings::MAX_RECENT_ROWS`].
pub const MAX_RECENT: usize = crate::settings::MAX_RECENT_ROWS;

/// One tab to reopen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTab {
    /// The file to open.
    pub path: PathBuf,
    /// The caret's line, zero-based.
    pub line: usize,
    /// The caret's column, in characters.
    pub column: usize,
    /// Whether the tab was pinned.
    pub pinned: bool,
    /// The colour the tab was painted with.
    pub colour: TabColour,
    /// The language the tab was highlighted with, by name, or `None` when it
    /// was never written down.
    ///
    /// A name rather than an index, because a user-defined language can be
    /// added, renamed or removed between two runs while a built-in one cannot
    /// move: a name that has gone leaves the extension's answer in place, which
    /// is the language the file would have opened as anyway. `None` is every
    /// session written before this field existed.
    pub language: Option<String>,
}

/// What survives a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    /// Most recent first.
    pub recent: Vec<PathBuf>,
    /// Tabs to reopen, in strip order.
    pub tabs: Vec<SessionTab>,
    /// Index of the tab that was active.
    pub active: usize,
    /// The directory the last Open or Save As was answered in.
    ///
    /// Read only when Default Directory is `Last used`, and written whenever a
    /// dialog is *answered* rather than opened: the reference is explicit that a
    /// cancelled dialog leaves it where it was. It lives in the session file
    /// rather than the settings file for the reference's own reason -- the
    /// session is what tracks it since 8.5.5 -- and because a settings file is
    /// the input to every run, ours included, while this is state a run leaves
    /// behind.
    pub last_directory: Option<PathBuf>,
}

impl Session {
    /// The file the session is stored in.
    ///
    /// Each platform has its own idea of where configuration belongs, and using
    /// the wrong one means the file is invisible to the tools that back it up.
    pub fn path() -> Option<PathBuf> {
        nn_core::paths::config_file("session.txt")
    }

    /// Reads the session, or an empty one when there is none.
    pub fn load() -> Session {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Writes the session.
    ///
    /// Failures are ignored on purpose: a read-only home directory should not
    /// stop the editor from closing.
    pub fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        nn_core::paths::write(&path, &self.render());
    }

    /// Records `path` as the most recent file, moving it to the front.
    ///
    /// The path is made absolute first. A recent file is read back at the next
    /// start, long after the directory it was typed in is gone, so an entry
    /// stored as `test/01-object.json` would be asking for that path relative to
    /// whatever directory the editor was launched in -- and would fail to open
    /// for a reason the user could not see. The same rule makes the duplicate
    /// check work: one file reached two ways is one entry.
    pub fn push_recent(&mut self, path: &Path) {
        let path = nn_core::paths::absolute(path);
        self.recent.retain(|p| p != &path);
        self.recent.insert(0, path);
        self.recent.truncate(MAX_RECENT);
    }

    /// The tabs a launch opens, in strip order, for a command line that named
    /// `named`.
    ///
    /// The session comes back whatever the command line said: a file named on
    /// the launch line is one more tab, not the whole window. Naming a file used
    /// to mean that file and nothing else -- the session's tabs were read only
    /// when the command line was empty -- so closing a window full of documents
    /// and reopening it from a file manager left one tab standing, which is not
    /// what the window before it had shown.
    ///
    /// The path last, so the file the user asked for is the one in front, and
    /// only when the session does not already hold it: two tabs on one file are
    /// two buffers writing over each other.
    pub fn launch_paths(&self, named: Option<&Path>) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self.tabs.iter().map(|tab| tab.path.clone()).collect();
        let Some(named) = named else {
            return paths;
        };
        let named = nn_core::paths::absolute(named);
        if !paths.contains(&named) {
            paths.push(named);
        }
        paths
    }

    /// Records the directory a dialog was answered in.
    ///
    /// Given the path that was opened or written, not the directory, because
    /// every caller has the path in hand and `parent` is the one place that knows
    /// what a path's directory is.
    /// A bare name has no directory of its own: its `parent` is the empty path,
    /// which is the current directory only for as long as the editor is not
    /// restarted somewhere else, so an empty one is left unrecorded rather than
    /// written to the file.
    pub fn remember_directory(&mut self, path: &Path) {
        match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => {
                self.last_directory = Some(dir.to_path_buf());
            }
            _ => {}
        }
    }

    /// The directory a file dialog should open on.
    ///
    /// `document` is the path of the document in front, if it has one. With
    /// `Follow the document` that is the whole answer. With `Last used` the
    /// remembered directory wins -- unless it has gone, because a dialog that
    /// opened on an unmounted disk is a dialog the user has to find their way out
    /// of, so a missing one falls back to the document's directory and then to
    /// nothing at all, which leaves the caller's own idea of where to start.
    pub fn start_directory(
        &self,
        settings: &crate::settings::Settings,
        document: Option<&Path>,
    ) -> Option<PathBuf> {
        let document_dir = document.and_then(Path::parent);
        match settings.default_directory {
            crate::settings::DefaultDirectory::FollowDocument => {
                document_dir.map(Path::to_path_buf)
            }
            crate::settings::DefaultDirectory::LastUsed => match &self.last_directory {
                Some(dir) if dir.is_dir() => Some(dir.clone()),
                _ => document_dir.map(Path::to_path_buf),
            },
        }
    }

    /// Parses the on-disk format.
    ///
    /// Unknown keywords and malformed lines are skipped rather than rejected:
    /// a session file written by a newer version should still open the tabs it
    /// can understand.
    pub fn parse(text: &str) -> Session {
        let mut session = Session::default();
        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((keyword, rest)) = line.split_once(' ') else {
                continue;
            };
            match keyword {
                "recent" => session.recent.push(PathBuf::from(rest)),
                // `tab` is the three-field form written before tabs could be
                // pinned or painted. It is still read so an existing session
                // survives the upgrade; `tab2` carries the extra two fields.
                "tab" => {
                    let mut parts = rest.splitn(3, ' ');
                    let (Some(line), Some(column), Some(path)) =
                        (parts.next(), parts.next(), parts.next())
                    else {
                        continue;
                    };
                    let (Ok(line), Ok(column)) = (line.parse(), column.parse()) else {
                        continue;
                    };
                    session.tabs.push(SessionTab {
                        path: PathBuf::from(path),
                        line,
                        column,
                        pinned: false,
                        colour: TabColour::None,
                        language: None,
                    });
                }
                "tab2" => {
                    let mut parts = rest.splitn(5, ' ');
                    let (Some(line), Some(column), Some(pinned), Some(colour), Some(path)) = (
                        parts.next(),
                        parts.next(),
                        parts.next(),
                        parts.next(),
                        parts.next(),
                    ) else {
                        continue;
                    };
                    let (Ok(line), Ok(column)) = (line.parse(), column.parse()) else {
                        continue;
                    };
                    session.tabs.push(SessionTab {
                        path: PathBuf::from(path),
                        line,
                        column,
                        pinned: pinned == "1",
                        colour: TabColour::from_key(colour).unwrap_or(TabColour::None),
                        language: None,
                    });
                }
                // `tab2` plus the language the tab was highlighted with. The
                // name is escaped because a name can hold a space -- `Plain
                // Text` is one of them -- and the path after it is the field
                // that may hold spaces, so the name cannot.
                "tab3" => {
                    let mut parts = rest.splitn(6, ' ');
                    let (
                        Some(line),
                        Some(column),
                        Some(pinned),
                        Some(colour),
                        Some(language),
                        Some(path),
                    ) = (
                        parts.next(),
                        parts.next(),
                        parts.next(),
                        parts.next(),
                        parts.next(),
                        parts.next(),
                    ) else {
                        continue;
                    };
                    let (Ok(line), Ok(column)) = (line.parse(), column.parse()) else {
                        continue;
                    };
                    session.tabs.push(SessionTab {
                        path: PathBuf::from(path),
                        line,
                        column,
                        pinned: pinned == "1",
                        colour: TabColour::from_key(colour).unwrap_or(TabColour::None),
                        language: unescape(language),
                    });
                }
                "active" => {
                    if let Ok(index) = rest.parse() {
                        session.active = index;
                    }
                }
                // The directory the last dialog was answered in. A path, so the
                // rest of the line is the whole of it, spaces included.
                "lastdir" => {
                    if !rest.is_empty() {
                        session.last_directory = Some(PathBuf::from(rest));
                    }
                }
                _ => {}
            }
        }
        session.recent.truncate(MAX_RECENT);
        if session.active >= session.tabs.len() {
            session.active = session.tabs.len().saturating_sub(1);
        }
        session
    }

    /// Renders the on-disk format.
    pub fn render(&self) -> String {
        let mut out = String::from("# Neko++ session\n");
        for path in &self.recent {
            out.push_str("recent ");
            out.push_str(&path.to_string_lossy());
            out.push('\n');
        }
        for tab in &self.tabs {
            out.push_str(&format!(
                "tab3 {} {} {} {} {} {}\n",
                tab.line,
                tab.column,
                u8::from(tab.pinned),
                tab.colour.key(),
                escape(tab.language.as_deref()),
                tab.path.to_string_lossy()
            ));
        }
        if let Some(dir) = &self.last_directory {
            out.push_str(&format!("lastdir {}\n", dir.to_string_lossy()));
        }
        out.push_str(&format!("active {}\n", self.active));
        out
    }
}

/// The session's spelling of a language name: no spaces, and `-` for none.
///
/// Percent escapes rather than quoting, because the line is split on spaces: a
/// name with a space in it -- `Plain Text` is one of the two the editor itself
/// hands out -- would otherwise be read as two fields and the path would start
/// in the middle of a language.
fn escape(name: Option<&str>) -> String {
    match name {
        None => "-".to_string(),
        Some(name) => name.replace('%', "%25").replace(' ', "%20"),
    }
}

/// The name [`escape`] wrote, or `None` for the `-` that means there was none.
fn unescape(field: &str) -> Option<String> {
    if field == "-" {
        return None;
    }
    Some(field.replace("%20", " ").replace("%25", "%"))
}

/// Whether `path` is a file the `Session File Extension` row asks to be loaded
/// as a session rather than shown as text.
///
/// What Notepad++ does, and what the reference describes: the row holds an
/// extension *without* the dot, the file's own extension is compared with it
/// regardless of case, and an empty row matches nothing -- which is the shipping
/// default, so a build that has never been told otherwise opens every file as a
/// document. A value that carries the dot is taken as written rather than
/// refused: a row that quietly stopped matching because of one character would
/// look like a broken feature rather than a mistyped one.
pub fn is_session_file(extension: &str, path: &Path) -> bool {
    let extension = extension.trim();
    let extension = extension.strip_prefix('.').unwrap_or(extension);
    if extension.is_empty() {
        return false;
    }
    let wanted = std::ffi::OsStr::new(extension);
    path.extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(wanted))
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

    /// A session of two tabs, for the launch tests.
    fn two_tabs() -> Session {
        Session {
            recent: Vec::new(),
            tabs: vec![
                SessionTab {
                    path: PathBuf::from("/tmp/one.rs"),
                    line: 0,
                    column: 0,
                    pinned: false,
                    colour: TabColour::None,
                    language: None,
                },
                SessionTab {
                    path: PathBuf::from("/tmp/two.rs"),
                    line: 0,
                    column: 0,
                    pinned: false,
                    colour: TabColour::None,
                    language: None,
                },
            ],
            active: 1,
            last_directory: None,
        }
    }

    #[test]
    fn a_file_on_the_command_line_joins_the_session_rather_than_replacing_it() {
        let session = two_tabs();
        // Naming a file adds a tab: the two the session remembers are still
        // there, in the order they were in, and the named one is last because it
        // is the one that goes in front.
        let paths = session.launch_paths(Some(Path::new("/tmp/three.rs")));
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/tmp/one.rs"),
                PathBuf::from("/tmp/two.rs"),
                PathBuf::from("/tmp/three.rs"),
            ]
        );
        // A name the session already holds is not opened twice, and it keeps the
        // place the session gave it.
        let paths = session.launch_paths(Some(Path::new("/tmp/one.rs")));
        assert_eq!(
            paths,
            vec![PathBuf::from("/tmp/one.rs"), PathBuf::from("/tmp/two.rs")]
        );
        // Relative and absolute spellings of one file are one tab: the name is
        // resolved before it is compared, so `notes.txt` and the session's
        // `/home/me/notes.txt` are the same file when that is where it stands.
        let here = std::env::current_dir().expect("a directory");
        let mut local = Session::default();
        local.tabs.push(SessionTab {
            path: here.join("notes.txt"),
            line: 0,
            column: 0,
            pinned: false,
            colour: TabColour::None,
            language: None,
        });
        assert_eq!(local.launch_paths(Some(Path::new("notes.txt"))).len(), 1);
    }

    #[test]
    fn an_empty_command_line_opens_the_session_as_it_was() {
        let session = two_tabs();
        assert_eq!(session.launch_paths(None), vec![PathBuf::from("/tmp/one.rs"), PathBuf::from("/tmp/two.rs")]);
        // And no session and no name is an empty list, which each front-end
        // answers with one blank page.
        assert!(Session::default().launch_paths(None).is_empty());
        assert_eq!(
            Session::default().launch_paths(Some(Path::new("/tmp/new.rs"))),
            vec![PathBuf::from("/tmp/new.rs")]
        );
    }

    #[test]
    fn an_empty_session_round_trips() {
        let session = Session::default();
        assert_eq!(Session::parse(&session.render()), session);
    }

    #[test]
    fn tabs_and_recent_files_round_trip() {
        let session = Session {
            recent: vec![PathBuf::from("/tmp/a.rs"), PathBuf::from("/tmp/b.rs")],
            tabs: vec![
                SessionTab {
                    path: PathBuf::from("/tmp/a.rs"),
                    line: 12,
                    column: 4,
                    pinned: true,
                    colour: TabColour::Yellow,
                    language: Some("Rust".to_string()),
                },
                SessionTab {
                    path: PathBuf::from("/tmp/b.rs"),
                    line: 0,
                    column: 0,
                    pinned: false,
                    colour: TabColour::None,
                    language: None,
                },
            ],
            active: 1,
            last_directory: None,
        };
        assert_eq!(Session::parse(&session.render()), session);
    }

    #[test]
    fn a_pinned_and_painted_tab_round_trips() {
        let session = Session {
            recent: Vec::new(),
            tabs: vec![SessionTab {
                path: PathBuf::from("/tmp/a.rs"),
                line: 1,
                column: 2,
                pinned: true,
                colour: TabColour::Purple,
                language: Some("Plain Text".to_string()),
            }],
            active: 0,
            last_directory: None,
        };
        let text = session.render();
        // `Plain Text` has a space in it, so the name is escaped and the path
        // after it needs no quoting of its own.
        assert!(
            text.contains("\ntab3 1 2 1 purple Plain%20Text /tmp/a.rs\n"),
            "{text}"
        );
        assert_eq!(Session::parse(&text), session);
    }

    #[test]
    fn the_old_three_field_tab_line_still_loads() {
        // A session written before tabs could be pinned or painted.
        let session = Session::parse("tab 5 3 /tmp/old.rs\nactive 0\n");
        assert_eq!(session.tabs.len(), 1);
        assert_eq!(session.tabs[0].path, PathBuf::from("/tmp/old.rs"));
        assert_eq!(session.tabs[0].line, 5);
        assert!(!session.tabs[0].pinned);
        assert_eq!(session.tabs[0].colour, TabColour::None);
        // The language is the one thing that line cannot carry, so the tab
        // opens as whatever its extension says.
        assert_eq!(session.tabs[0].language, None);
        // The five-field line is the same story with a pin and a colour on it.
        let session = Session::parse("tab2 0 0 0 none /tmp/a.rs\n");
        assert_eq!(session.tabs[0].language, None);
    }

    #[test]
    fn a_tab3_line_carries_the_language_and_a_dash_is_no_language() {
        let session = Session::parse("tab3 0 0 0 none - /tmp/a.rs\n");
        assert_eq!(session.tabs[0].language, None);
        assert_eq!(session.tabs[0].path, PathBuf::from("/tmp/a.rs"));
        // A name with the escape character in it survives being escaped twice.
        let session = Session::parse("tab3 0 0 0 none 100%25%20sure /tmp/a.rs\n");
        assert_eq!(session.tabs[0].language.as_deref(), Some("100% sure"));
        // And a short line is skipped rather than half read.
        assert!(Session::parse("tab3 0 0 0 none\n").tabs.is_empty());
    }

    #[test]
    fn an_unknown_tab_colour_falls_back_to_none() {
        let session = Session::parse("tab2 0 0 0 chartreuse /tmp/a.rs\n");
        assert_eq!(session.tabs[0].colour, TabColour::None);
        // The path still survives, so the tab is not lost over a colour.
        assert_eq!(session.tabs[0].path, PathBuf::from("/tmp/a.rs"));
    }

    #[test]
    fn a_truncated_tab2_line_is_skipped() {
        assert!(Session::parse("tab2 0 0 1\n").tabs.is_empty());
    }

    #[test]
    fn a_path_with_spaces_survives() {
        let session = Session {
            recent: Vec::new(),
            tabs: vec![SessionTab {
                path: PathBuf::from("/tmp/my notes.txt"),
                line: 3,
                column: 7,
                pinned: false,
                colour: TabColour::None,
                language: Some("My Language".to_string()),
            }],
            active: 0,
            last_directory: None,
        };
        let parsed = Session::parse(&session.render());
        assert_eq!(parsed.tabs[0].path, PathBuf::from("/tmp/my notes.txt"));
        assert_eq!(parsed.tabs[0].language.as_deref(), Some("My Language"));
        assert_eq!(parsed.tabs[0].line, 3);
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let text = "tab not-a-number 0 /tmp/a\ntab 1 2\nnonsense\nrecent /tmp/ok\n";
        let session = Session::parse(text);
        assert!(session.tabs.is_empty());
        assert_eq!(session.recent, vec![PathBuf::from("/tmp/ok")]);
    }

    #[test]
    fn a_recent_file_is_stored_as_an_absolute_path() {
        // The list outlives the directory it was filled from: the session is
        // written now and read at the next start, from whichever directory the
        // editor is launched in.
        let mut session = Session::default();
        session.push_recent(Path::new("test/01-object.json"));
        assert!(session.recent[0].is_absolute());
        assert!(session.recent[0].ends_with("test/01-object.json"));
    }

    #[test]
    fn one_file_reached_two_ways_is_one_entry() {
        let mut session = Session::default();
        session.push_recent(Path::new("test/01-object.json"));
        let stored = session.recent[0].clone();
        assert!(stored.is_absolute());
        session.push_recent(&stored);
        assert_eq!(session.recent.len(), 1);
        session.push_recent(Path::new("test/01-object.json"));
        assert_eq!(session.recent.len(), 1);
    }

    #[test]
    fn pushing_a_recent_file_moves_it_to_the_front() {
        let mut session = Session::default();
        session.push_recent(Path::new("/tmp/a"));
        session.push_recent(Path::new("/tmp/b"));
        session.push_recent(Path::new("/tmp/a"));
        assert_eq!(
            session.recent,
            vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")]
        );
    }

    #[test]
    fn the_recent_list_is_capped() {
        let mut session = Session::default();
        for i in 0..MAX_RECENT + 5 {
            session.push_recent(Path::new(&format!("/tmp/{i}")));
        }
        assert_eq!(session.recent.len(), MAX_RECENT);
        // The newest is the last one pushed, and the oldest is the one that fell
        // off the end.
        assert_eq!(session.recent[0], PathBuf::from(format!("/tmp/{}", MAX_RECENT + 4)));
        assert_eq!(session.recent[MAX_RECENT - 1], PathBuf::from("/tmp/5"));
    }

    #[test]
    fn the_last_used_directory_round_trips() {
        let mut session = Session::default();
        session.remember_directory(Path::new("/tmp/npp-last/notes.txt"));
        assert_eq!(
            session.last_directory,
            Some(PathBuf::from("/tmp/npp-last"))
        );
        assert_eq!(Session::parse(&session.render()), session);
        // A bare name has no directory of its own, so it leaves the memory
        // where it was rather than writing an empty one over it.
        session.remember_directory(Path::new("notes.txt"));
        assert_eq!(
            session.last_directory,
            Some(PathBuf::from("/tmp/npp-last"))
        );
    }

    #[test]
    fn the_start_directory_follows_the_row_and_what_exists() {
        let mut session = Session::default();
        let mut settings = crate::settings::Settings::default();
        let document = Path::new("/work/sub/doc.rs");
        // The default row is the document's own directory, and a document with
        // no path has none to offer.
        assert_eq!(settings.default_directory, crate::settings::DefaultDirectory::FollowDocument);
        assert_eq!(
            session.start_directory(&settings, Some(document)),
            Some(PathBuf::from("/work/sub"))
        );
        assert_eq!(session.start_directory(&settings, None), None);
        // The other row answers from the memory, and falls back to the document
        // when the directory it remembers is gone -- a session outlives the tree
        // it was written in, and an empty dialog is worse than a guess.
        settings.default_directory = crate::settings::DefaultDirectory::LastUsed;
        let kept = std::env::temp_dir().join(format!("npp-last-{}", std::process::id()));
        std::fs::create_dir_all(&kept).expect("a temporary directory");
        session.remember_directory(&kept.join("notes.txt"));
        assert_eq!(session.start_directory(&settings, Some(document)), Some(kept.clone()));
        std::fs::remove_dir_all(&kept).expect("removed");
        assert_eq!(
            session.start_directory(&settings, Some(document)),
            Some(PathBuf::from("/work/sub"))
        );
        assert_eq!(session.start_directory(&settings, None), None);
    }

    #[test]
    fn an_out_of_range_active_index_is_clamped() {
        let text = "tab 0 0 /tmp/a\nactive 9\n";
        assert_eq!(Session::parse(text).active, 0);
    }

    #[test]
    fn saving_and_loading_round_trips_through_the_filesystem() {
        // The only test that touches the environment, so it takes the lock and
        // puts the variable back before it returns.
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());

        let dir = std::env::temp_dir().join(format!("npp-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &dir);

        let session = Session {
            recent: vec![PathBuf::from("/tmp/a.rs")],
            tabs: vec![SessionTab {
                path: PathBuf::from("/tmp/a.rs"),
                line: 7,
                column: 2,
                pinned: true,
                colour: TabColour::Blue,
                language: Some("It's 100%".to_string()),
            }],
            active: 0,
            last_directory: None,
        };
        session.save();
        assert_eq!(Session::load(), session);

        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
