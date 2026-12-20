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

//! The list of unsaved buffers, written while the editor is running.
//!
//! A backup on save protects the file you had. It does nothing for the work you
//! have not saved yet, which is the work a crash actually costs you: an hour of
//! typing in a buffer that was never written anywhere.
//!
//! So every few seconds the editor writes the contents of each modified buffer
//! into its own directory and records what it wrote here. On the next launch the
//! manifest is read back and the buffers reappear, still marked as modified, so
//! the user can save them or throw them away. Nothing is written over a file the
//! user owns — the snapshot lives entirely inside the configuration directory.
//!
//! The manifest is a separate file from the buffers because it is the index: the
//! buffer files are named by position, and only the manifest knows which path
//! and which caret each one belongs to.
//!
//! Format, one entry per line, fixed-width fields first so a path with spaces
//! needs no quoting:
//!
//! ```text
//! entry <line> <column> <file> <path>
//! ```
//!
//! `path` is the rest of the line and is empty for a buffer that was never
//! saved. `file` is a name inside the snapshot directory.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// One buffer that had unsaved changes when the snapshot was taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotEntry {
    /// Where the buffer came from, or `None` for one that was never saved.
    pub path: Option<PathBuf>,
    /// The caret's line, zero-based.
    pub line: usize,
    /// The caret's column, in characters.
    pub column: usize,
    /// The file inside the snapshot directory holding the text.
    pub file: String,
}

/// Writes recovery snapshots on a thread of its own.
///
/// The tick that takes a snapshot used to copy every dirty buffer, write it and
/// fsync it on the thread drawing the window: 130 ms of a 200 MB buffer, every
/// seven seconds, while the reader typed in front of it. What the frame thread
/// pays now is a rope refcount -- [`nn_core::TextSnapshot`] shares its chunks --
/// and a channel send. The filesystem work happens where nothing is waiting for
/// it, and the next tick is skipped while the last one is still writing, which
/// is what keeps a slow disk from queueing snapshots behind itself.
///
/// The result comes back through [`SnapshotWriter::poll`]: a write that failed
/// is a recovery set that is not there, and the caller is the only thing that
/// can say so.
pub struct SnapshotWriter {
    /// The configuration directory the manifest, the owner file and the buffer
    /// directory live in; `None` when there is no such directory configured.
    root: Option<PathBuf>,
    jobs: std::sync::mpsc::Sender<Job>,
    done: std::sync::mpsc::Receiver<(SnapshotKey, std::io::Result<()>)>,
    busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// What a written snapshot was taken from, handed back with the result.
pub type SnapshotKey = Vec<(Option<PathBuf>, u64)>;

struct Job {
    /// The dirty buffers as they stood: file name and text.
    buffers: Vec<(String, nn_core::TextSnapshot)>,
    /// The manifest that names them, written once the buffers are down.
    entries: Vec<SnapshotEntry>,
    key: SnapshotKey,
}

impl Default for SnapshotWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapshotWriter {
    /// Starts the writer thread, writing where the editor's snapshots live.
    pub fn new() -> Self {
        Self::with_root(nn_core::paths::config_app_dir())
    }

    /// Starts a writer rooted at `root`, which is what a test needs: a test may
    /// not put a recovery file in the user's own configuration directory.
    pub fn with_root(root: Option<PathBuf>) -> Self {
        let (jobs, jobs_rx) = std::sync::mpsc::channel::<Job>();
        let (done_tx, done) = std::sync::mpsc::channel();
        let busy = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&busy);
let thread_root = root.clone();
        std::thread::Builder::new()
            .name("npp-snapshot".into())
            .spawn(move || {
                for job in jobs_rx {
                    let result = Self::write(thread_root.as_deref(), &job);
                    flag.store(false, std::sync::atomic::Ordering::Release);
                    if done_tx.send((job.key, result)).is_err() {
                        // The editor is gone; there is nobody left to tell.
                        break;
                    }
                }
            })
            .expect("spawn the snapshot writer");
        Self {
            root,
            jobs,
            done,
            busy,
        }
    }

    /// Writes one job: every buffer, then the manifest that names them.
    ///
    /// The three paths are derived from the root the same way `Snapshot`'s own
    /// are, so a writer aimed at a directory in a test writes what the editor
    /// writes and nothing else.
    fn write(root: Option<&Path>, job: &Job) -> std::io::Result<()> {
        let Some(root) = root else {
            return Ok(());
        };
        let dir = root.join("snapshot");
        std::fs::create_dir_all(&dir)?;
        for (file, text) in &job.buffers {
            nn_core::paths::write_atomic_with(&dir.join(file), |out| text.write_to(out))?;
        }
        let manifest = root.join("snapshot.txt");
        let owner = dir.join("owner");
        Snapshot {
            entries: job.entries.clone(),
        }
        .save_beside(&manifest, Some(&owner), Some(&dir))
    }

    /// Hands a snapshot to the thread, answering whether it was taken.
    ///
    /// `false` means the previous one is still being written: a tick that
    /// arrives while the disk is busy is dropped rather than queued, because
    /// what is queued behind a slow write would itself be stale.
    pub fn submit(&self, buffers: Vec<(String, nn_core::TextSnapshot)>, entries: Vec<SnapshotEntry>, key: SnapshotKey) -> bool {
        if self
            .busy
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return false;
        }
        if self.jobs.send(Job { buffers, entries, key }).is_err() {
            self.busy.store(false, std::sync::atomic::Ordering::Release);
            return false;
        }
        true
    }

    /// The result of a snapshot that finished, if one has.
    ///
    /// One answer per tick: `Ok(key)` where `key` is the dirty-buffer key that
    /// was written, or `Err` when the recovery set could not be.
    pub fn poll(&self) -> Option<(SnapshotKey, std::io::Result<()>)> {
        self.done.try_recv().ok()
    }
}

/// Every buffer that had unsaved changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// In tab order, so a restore puts them back where they were.
    pub entries: Vec<SnapshotEntry>,
}

/// Whether the process `pid` is still there.
///
/// `/proc` is the only portable-enough answer without a signal that could be
/// delivered to a stranger: `kill(pid, 0)` says the same thing but needs a
/// dependency this crate does not carry. A platform without `/proc` answers
/// `false`, which is the old behaviour -- the snapshot is read as it always was.
#[cfg(target_os = "linux")]
fn instance_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(not(target_os = "linux"))]
fn instance_alive(_pid: u32) -> bool {
    false
}

impl Snapshot {
    /// The file the manifest is stored in.
    pub fn path() -> Option<PathBuf> {
        nn_core::paths::config_file("snapshot.txt")
    }

    /// The directory the buffer files live in.
    ///
    /// A subdirectory of the configuration directory rather than the directory
    /// itself, so a restore can clear it wholesale without touching the settings
    /// or the session.
    pub fn dir() -> Option<PathBuf> {
        nn_core::paths::config_file("snapshot")
    }

    /// The file naming the instance the buffers belong to.
    fn owner_path() -> Option<PathBuf> {
        Self::dir().map(|dir| dir.join("owner"))
    }

    /// Whether another running instance owns this recovery directory.
    ///
    /// More than one instance is supported and the directory is shared, so an
    /// instance that started while another was running used to read that
    /// instance's *live* buffers into itself and then clear them: the first one's
    /// crash then offered nothing to recover. The pid of the writer is left in
    /// `owner`, and a pid with no process behind it is exactly what a crash
    /// leaves, so a stuck entry cannot block recovery for ever.
    pub fn owned_by_another() -> bool {
        let Some(owner) = Self::owner_path() else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(owner) else {
            return false;
        };
        let Ok(pid) = text.trim().parse::<u32>() else {
            return false;
        };
        pid != std::process::id() && instance_alive(pid)
    }

    /// Reads the manifest, or an empty one when there is none.
    pub fn load() -> Snapshot {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Writes the manifest, then deletes the buffer files it no longer names.
    ///
    /// The manifest's own write is reported, because the caller has one thing to
    /// do with it: a recovery set that could not be written is not a recovery
    /// set, and the window says so before it closes rather than after. Everything
    /// else -- the owner pid, the prune -- stays best-effort: a read-only home
    /// directory should not stop the editor from working, and the next tick tries
    /// again.
    ///
    /// The pruning is not housekeeping. Buffer files are named by position, so a
    /// buffer that becomes clean -- saved, or reloaded from disk -- drops out of
    /// the manifest and every later buffer shifts down one index. Without the
    /// prune, the file that used to hold the last buffer stays on disk under a
    /// name nothing refers to, holding a copy of a document the user believes is
    /// only on their own disk. It is never read again, so it is not a correctness
    /// bug, but it is a copy of their text left in a configuration directory
    /// forever, and that is worth one `read_dir`.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::path() else {
            return Ok(());
        };
        let owner = Self::owner_path();
        self.save_beside(&path, owner.as_deref(), Self::dir().as_deref())
    }

    /// Writes the manifest, the owner file and the pruned directory it names.
    ///
    /// Split out so the writer thread can be pointed at a temporary directory in
    /// a test: nothing here may touch the user's own snapshot directory unless
    /// the caller says that is the directory.
    fn save_beside(&self, path: &Path, owner: Option<&Path>, dir: Option<&Path>) -> std::io::Result<()> {
        let written = nn_core::paths::write_atomic(path, self.render().as_bytes());
        // Whose buffers these are, so another instance leaves them alone -- see
        // `owned_by_another`.
        if let Some(owner) = owner {
            if let Some(dir) = owner.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = nn_core::paths::write_atomic(
                owner,
                format!("{}\n", std::process::id()).as_bytes(),
            );
        }
        if let Some(dir) = dir {
            let keep: Vec<&str> = self.entries.iter().map(|e| e.file.as_str()).collect();
            let _ = Self::prune_in(dir, &keep);
        }
        written
    }

    /// Deletes every `*.txt` in `dir` that `keep` does not name.
    ///
    /// Split out from `save` for the same reason `write_buffer_in` is: the
    /// behaviour is worth a test, and a test cannot be allowed to touch the
    /// user's real snapshot directory.
    ///
    /// Only `.txt` is considered, so a stray file of another kind in the
    /// directory is left alone rather than being deleted on a guess.
    pub fn prune_in(dir: &Path, keep: &[&str]) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)?.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !name.ends_with(".txt") || keep.contains(&name) {
                continue;
            }
            let _ = std::fs::remove_file(entry.path());
        }
        Ok(())
    }

    /// Whether there is nothing to restore.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// How many buffers the snapshot holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Parses the on-disk format.
    ///
    /// Malformed lines are skipped rather than rejected: a manifest written by a
    /// newer version should still restore the buffers this one understands, and
    /// a half-written manifest from a crash mid-save should restore the entries
    /// that made it to disk.
    pub fn parse(text: &str) -> Snapshot {
        let mut snapshot = Snapshot::default();
        for line in text.lines() {
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some(rest) = line.strip_prefix("entry ") else {
                continue;
            };
            // Four fields, the last of which may be empty and may contain spaces.
            let mut parts = rest.splitn(4, ' ');
            let (Some(line_no), Some(column), Some(file)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let (Ok(line_no), Ok(column)) = (line_no.parse::<usize>(), column.parse::<usize>())
            else {
                continue;
            };
            if file.is_empty() {
                continue;
            }
            let path = parts.next().unwrap_or_default();
            snapshot.entries.push(SnapshotEntry {
                path: (!path.is_empty()).then(|| PathBuf::from(path)),
                line: line_no,
                column,
                file: file.to_string(),
            });
        }
        snapshot
    }

    /// Renders the on-disk format.
    pub fn render(&self) -> String {
        let mut out = String::from("# Neko++ snapshot\n");
        for entry in &self.entries {
            out.push_str(&format!(
                "entry {} {} {} {}\n",
                entry.line,
                entry.column,
                entry.file,
                entry
                    .path
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ));
        }
        out
    }

    /// The name of the file holding the text of the buffer at `index`.
    ///
    /// Positional rather than derived from the path: an untitled buffer has no
    /// path to derive one from, and a buffer that is renamed by Save As would
    /// otherwise leave its snapshot behind under the old name.
    pub fn file_name(index: usize) -> String {
        format!("{index}.txt")
    }

    /// Writes `text` as the snapshot of the buffer at `index`.
    pub fn write_buffer(index: usize, text: &str) -> std::io::Result<()> {
        let Some(dir) = Self::dir() else {
            return Ok(());
        };
        Self::write_buffer_in(&dir, &Self::file_name(index), text)
    }

    /// Writes a document as the snapshot of the buffer at `index`.
    ///
    /// The document streams itself into the file rather than being copied into a
    /// `String` first: at 200 MB that copy was 200 MB of memory and 64 ms of the
    /// frame, every tick, for a file the tick was about to write anyway.
    pub fn write_document(index: usize, doc: &nn_core::Document) -> std::io::Result<()> {
        let Some(dir) = Self::dir() else {
            return Ok(());
        };
        Self::write_document_in(&dir, &Self::file_name(index), doc)
    }

    /// Writes a document into `dir`, for the round trip to be tested without
    /// touching the user's own directory.
    pub fn write_document_in(
        dir: &Path,
        file: &str,
        doc: &nn_core::Document,
    ) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        nn_core::paths::write_atomic_with(&dir.join(file), |out| {
            doc.write_with_eol(nn_core::eol::EolMode::Lf, out)
        })
    }

    /// Reads back the text written by `write_buffer`.
    pub fn read_buffer(file: &str) -> std::io::Result<String> {
        let dir = Self::dir().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "no configuration directory")
        })?;
        Self::read_buffer_in(&dir, file)
    }

    /// Writes one buffer file into `dir`.
    ///
    /// Split out from `write_buffer` so the round trip can be tested against a
    /// temporary directory rather than the user's real one.
    pub fn write_buffer_in(dir: &Path, file: &str, text: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        // A recovery file half written is a document recovered as a fragment: a
        // partial write still parses as UTF-8 and comes back as a dirty buffer.
        nn_core::paths::write_atomic(&dir.join(file), text.as_bytes())
    }

    /// Reads one buffer file back out of `dir`.
    pub fn read_buffer_in(dir: &Path, file: &str) -> std::io::Result<String> {
        std::fs::read_to_string(dir.join(file))
    }

    /// Deletes the manifest and every buffer file.
    ///
    /// Called once a snapshot has been restored, and when the user turns the
    /// feature off. A snapshot that has been read is stale: leaving it would
    /// restore the same buffers again on the next launch, on top of whatever the
    /// user has done since.
    pub fn clear() {
        if let Some(path) = Self::path() {
            let _ = std::fs::remove_file(path);
        }
        if let Some(dir) = Self::dir() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Whether `path` is already one of the entries.
    pub fn contains(&self, path: &Path) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.path.as_deref() == Some(path))
    }
}

/// How long until the next snapshot, or `None` when none is wanted.
///
/// `None` covers both "the feature is off" and "there is nothing unsaved", which
/// are the same answer to the event loop: do not wake for this. A zero result
/// means the interval has already elapsed and the snapshot is due now.
pub fn autosave_wait(seconds: u32, dirty: bool, elapsed: Duration) -> Option<Duration> {
    if seconds == 0 || !dirty {
        return None;
    }
    Some(Duration::from_secs(u64::from(seconds)).saturating_sub(elapsed))
}

/// The earlier of two optional waits.
///
/// Written out rather than `a.min(b)` because `Option`'s ordering puts `None`
/// below `Some`, which would read "no timer" as "wake immediately" and spin the
/// event loop at full speed. Here `None` means "nothing wants this timer", so it
/// loses to any real wait.
pub fn soonest(a: Option<Duration>, b: Option<Duration>) -> Option<Duration> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: Option<&str>, line: usize, column: usize, file: &str) -> SnapshotEntry {
        SnapshotEntry {
            path: path.map(PathBuf::from),
            line,
            column,
            file: file.to_string(),
        }
    }

    /// A pid with no process behind it is what a crash leaves.
    ///
    /// The owner file is read through this check, so an instance that started
    /// while another was running leaves the first one's live buffers alone
    /// instead of taking them and clearing them. Recovery after a crash goes on
    /// as it always did, because the crash's pid is gone.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_pid_is_alive_only_while_its_process_is() {
        assert!(instance_alive(1), "init is running");
        assert!(!instance_alive(0), "there is no process zero");
        assert!(!instance_alive(4_000_000), "nothing runs under that number");
        assert!(instance_alive(std::process::id()), "this test process");
    }

    /// Points `XDG_CONFIG_HOME` at `root`, which is the whole of the isolation:
    /// every path this module writes goes through `config_file`.
    ///
    /// The variable is process-wide, so the two tests that use it take a lock and
    /// put it back the way they found it.
    fn with_config_home<R>(root: &Path, body: impl FnOnce() -> R) -> R {
        // The lock is the crate's, not this module's: `styles` and `session`
        // move the same variable, and two locks over it would let one of them
        // take the page away from another mid-test.
        let _guard = crate::test_env::lock();
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", root);
        let answer = body();
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        answer
    }

    #[test]
    fn a_manifest_that_cannot_be_written_is_reported_and_the_old_one_stays() {
        // A configuration directory that is a regular file is what a full disk and
        // a removed home look like from here: nothing under it can be created. The
        // editor used to answer nothing at all -- `snapshot_now` cleared the
        // manifest it could not replace and the window closed over the work.
        let root = std::env::temp_dir().join(format!("npp-snapshot-blocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a folder");
        // A good manifest and a buffer first, through the ordinary path.
        let home = root.join("good");
        std::fs::create_dir_all(&home).expect("a config folder");
        let snapshot = Snapshot {
            entries: vec![entry(Some("/tmp/kept.rs"), 1, 2, &Snapshot::file_name(0))],
        };
        with_config_home(&home, || {
            Snapshot::write_buffer(0, "the text\n").expect("a buffer");
            snapshot.save().expect("a manifest");
        });
        let manifest = home.join(nn_core::paths::APP_DIR).join("snapshot.txt");
        let kept = std::fs::read_to_string(&manifest).expect("the manifest");
        assert!(kept.contains("kept.rs"), "{kept}");
        // Now the directory cannot be reached: the same write must fail and leave
        // that manifest where it is.
        let blocked = root.join("blocked");
        std::fs::write(&blocked, "not a folder").expect("a file in the way");
        let failed = with_config_home(&blocked, || snapshot.save());
        assert!(
            failed.is_err(),
            "a manifest under a file was reported as written"
        );
        assert_eq!(
            std::fs::read_to_string(&manifest).expect("the manifest"),
            kept,
            "the manifest was touched by a write that failed"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_snapshot_round_trips() {
        let snapshot = Snapshot::default();
        assert!(snapshot.is_empty());
        assert_eq!(Snapshot::parse(&snapshot.render()), snapshot);
    }

    #[test]
    fn a_saved_buffer_round_trips() {
        let snapshot = Snapshot {
            entries: vec![entry(Some("/src/main.rs"), 12, 4, "0.txt")],
        };
        assert_eq!(Snapshot::parse(&snapshot.render()), snapshot);
    }

    #[test]
    fn an_untitled_buffer_round_trips_with_no_path() {
        let snapshot = Snapshot {
            entries: vec![entry(None, 0, 0, "1.txt")],
        };
        let text = snapshot.render();
        assert!(text.contains("entry 0 0 1.txt \n"), "{text}");
        assert_eq!(Snapshot::parse(&text), snapshot);
    }

    #[test]
    fn a_path_with_spaces_survives() {
        let snapshot = Snapshot {
            entries: vec![entry(Some("/home/me/my notes/a file.txt"), 3, 7, "2.txt")],
        };
        assert_eq!(Snapshot::parse(&snapshot.render()), snapshot);
    }

    #[test]
    fn tab_order_is_kept() {
        let snapshot = Snapshot {
            entries: vec![
                entry(Some("/a"), 0, 0, "0.txt"),
                entry(None, 1, 1, "1.txt"),
                entry(Some("/c"), 2, 2, "2.txt"),
            ],
        };
        let parsed = Snapshot::parse(&snapshot.render());
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed.entries[1].path, None);
        assert_eq!(parsed.entries[2].path, Some(PathBuf::from("/c")));
    }

    #[test]
    fn a_truncated_line_is_skipped_and_the_rest_kept() {
        // What a crash mid-write leaves behind.
        let text = "entry 0 0 0.txt /a\nentry 1 1\nentry 2 2 2.txt /c\n";
        let parsed = Snapshot::parse(text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed.entries[1].path, Some(PathBuf::from("/c")));
    }

    #[test]
    fn a_line_with_a_bad_number_is_skipped() {
        let text = "entry x 0 0.txt /a\nentry 1 y 1.txt /b\nentry 2 2 2.txt /c\n";
        assert_eq!(Snapshot::parse(text).len(), 1);
    }

    #[test]
    fn an_entry_with_no_file_is_skipped() {
        // Nothing to read the text from, so restoring it would produce an empty
        // buffer where the user had work.
        assert!(Snapshot::parse("entry 0 0  /a\n").is_empty());
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let text = "# Neko++ snapshot\n\nentry 0 0 0.txt /a\n";
        assert_eq!(Snapshot::parse(text).len(), 1);
    }

    #[test]
    fn an_unknown_keyword_is_ignored() {
        assert!(Snapshot::parse("buffer 0 0 0.txt /a\n").is_empty());
    }

    #[test]
    fn buffer_names_are_positional() {
        assert_eq!(Snapshot::file_name(0), "0.txt");
        assert_eq!(Snapshot::file_name(11), "11.txt");
    }

    #[test]
    fn autosave_waits_the_interval_then_is_due() {
        let interval = Duration::from_secs(7);
        assert_eq!(autosave_wait(7, true, Duration::ZERO), Some(interval));
        assert_eq!(
            autosave_wait(7, true, Duration::from_secs(2)),
            Some(Duration::from_secs(5))
        );
        // Past the interval the wait is zero, not negative and not a wrap.
        assert_eq!(autosave_wait(7, true, Duration::from_secs(30)), Some(Duration::ZERO));
    }

    #[test]
    fn autosave_wants_nothing_when_off_or_clean() {
        assert_eq!(autosave_wait(0, true, Duration::ZERO), None);
        assert_eq!(autosave_wait(7, false, Duration::ZERO), None);
        assert_eq!(autosave_wait(0, false, Duration::ZERO), None);
    }

    #[test]
    fn the_earlier_of_two_waits_wins() {
        let short = Duration::from_secs(1);
        let long = Duration::from_secs(7);
        assert_eq!(soonest(Some(long), Some(short)), Some(short));
        assert_eq!(soonest(Some(short), Some(long)), Some(short));
    }

    #[test]
    fn a_missing_timer_loses_rather_than_winning() {
        // `Option::min` would return `None` here and the loop would never sleep.
        let wait = Duration::from_secs(7);
        assert_eq!(soonest(None, Some(wait)), Some(wait));
        assert_eq!(soonest(Some(wait), None), Some(wait));
        assert_eq!(soonest(None, None), None);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("npp-snapshot-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn a_buffer_round_trips_through_the_directory() {
        let dir = temp_dir("roundtrip");
        let text = "fn main() {\n    println!(\"hi\");\n}\n";
        Snapshot::write_buffer_in(&dir, &Snapshot::file_name(3), text).unwrap();
        assert_eq!(Snapshot::read_buffer_in(&dir, &Snapshot::file_name(3)).unwrap(), text);
    }

    #[test]
    fn a_snapshot_submitted_to_the_writer_comes_back_as_a_result() {
        // The frame thread hands over a rope refcount and walks on; the answer
        // arrives later, and it carries the key so the next tick over the same
        // buffers is skipped. This is the contract the two front-ends poll.
        let dir = temp_dir("writer");
        let writer = SnapshotWriter::with_root(Some(dir.clone()));
        let doc = nn_core::Document::from_text("one\ntwo\n");
        let key = vec![(None, 7u64)];
        assert!(writer.submit(
            vec![("0.txt".to_string(), doc.text_snapshot())],
            vec![entry(None, 0, 0, "0.txt")],
            key.clone(),
        ));
        // The writer is busy until it answers, and a tick that arrives meanwhile
        // is dropped rather than queued.
        let waited = std::time::Instant::now();
        let mut answer = None;
        while waited.elapsed() < std::time::Duration::from_secs(10) {
            if let Some(result) = writer.poll() {
                answer = Some(result);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (written, result) = answer.expect("the writer answered");
        assert_eq!(written, key);
        assert!(result.is_ok(), "{result:?}");
        // The bytes went where the writer was told to put them, and the manifest
        // that names them is beside them.
        assert_eq!(
            Snapshot::read_buffer_in(&dir.join("snapshot"), "0.txt").unwrap(),
            "one\ntwo\n"
        );
        assert!(dir.join("snapshot.txt").is_file(), "no manifest");
    }

    #[test]
    fn a_document_streamed_into_the_directory_reads_back_byte_for_byte() {
        // The same file the string path writes, written a rope chunk at a time:
        // a document that streams itself is a snapshot of a document, not a
        // document that happens to fit in one `String`.
        let dir = temp_dir("streamed");
        let text = "fn main() {\n    println!(\"hi\");\n}\n\n\ttrailing tab\n";
        let doc = nn_core::Document::from_text(text);
        Snapshot::write_document_in(&dir, &Snapshot::file_name(1), &doc).unwrap();
        assert_eq!(
            Snapshot::read_buffer_in(&dir, &Snapshot::file_name(1)).unwrap(),
            text
        );
        // A document with no final terminator keeps its last line.
        let doc = nn_core::Document::from_text("one\ntwo");
        Snapshot::write_document_in(&dir, &Snapshot::file_name(2), &doc).unwrap();
        assert_eq!(
            Snapshot::read_buffer_in(&dir, &Snapshot::file_name(2)).unwrap(),
            "one\ntwo"
        );
    }

    #[test]
    fn writing_a_buffer_creates_the_directory() {
        let dir = temp_dir("nested").join("a").join("b");
        Snapshot::write_buffer_in(&dir, "0.txt", "x").unwrap();
        assert!(dir.join("0.txt").exists());
    }

    #[test]
    fn reading_a_buffer_that_is_not_there_is_an_error() {
        let dir = temp_dir("absent");
        assert!(Snapshot::read_buffer_in(&dir, "9.txt").is_err());
    }

    #[test]
    fn a_snapshot_knows_which_paths_it_holds() {
        let snapshot = Snapshot {
            entries: vec![entry(Some("/a"), 0, 0, "0.txt"), entry(None, 0, 0, "1.txt")],
        };
        assert!(snapshot.contains(Path::new("/a")));
        assert!(!snapshot.contains(Path::new("/b")));
        // An untitled buffer matches no path, including the empty one.
        assert!(!snapshot.contains(Path::new("")));
    }

    #[test]
    fn pruning_removes_the_buffers_the_manifest_no_longer_names() {
        let dir = temp_dir("prune");
        for name in ["0.txt", "1.txt", "2.txt"] {
            Snapshot::write_buffer_in(&dir, name, "text").unwrap();
        }
        // A buffer became clean, so the manifest now names only the first two.
        Snapshot::prune_in(&dir, &["0.txt", "1.txt"]).unwrap();
        assert!(dir.join("0.txt").exists());
        assert!(dir.join("1.txt").exists());
        assert!(!dir.join("2.txt").exists());
    }

    #[test]
    fn pruning_leaves_files_of_other_kinds_alone() {
        let dir = temp_dir("prune-other");
        Snapshot::write_buffer_in(&dir, "0.txt", "text").unwrap();
        std::fs::write(dir.join("notes.md"), "keep me").unwrap();
        Snapshot::prune_in(&dir, &[]).unwrap();
        assert!(!dir.join("0.txt").exists());
        assert!(dir.join("notes.md").exists());
    }

    #[test]
    fn pruning_a_directory_that_is_not_there_is_an_error_not_a_panic() {
        let dir = temp_dir("prune-absent");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(Snapshot::prune_in(&dir, &[]).is_err());
    }
}
