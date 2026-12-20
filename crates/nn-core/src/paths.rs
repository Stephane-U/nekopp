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

//! Where per-user files live.
//!
//! Both the session and the settings need this, and getting it wrong means the
//! file is invisible to the tools that back it up, so it lives in one place:
//! the XDG specification, which is what the desktops on this platform read.

use std::path::{Path, PathBuf};

/// The per-user configuration directory.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
}

/// The name of the directory the application keeps its files in.
///
/// It is the program name, not the product name: a path is typed, and `Neko++`
/// in a path would mean quoting it in every shell and escaping it in every
/// desktop file.
pub const APP_DIR: &str = "npp";

/// The directory name this program used before it was renamed.
///
/// Kept only so [`migrate_legacy`] can find the old files. Nothing writes here.
pub const LEGACY_APP_DIR: &str = "npp-rs";

/// The application's own directory inside the configuration directory.
///
/// Separate from [`config_file`] because one thing here is a directory of files
/// rather than a file: `userDefineLangs`, which holds one language per document.
pub fn config_app_dir() -> Option<PathBuf> {
    Some(config_dir()?.join(APP_DIR))
}

/// The path of `name` inside the application's configuration directory.
pub fn config_file(name: &str) -> Option<PathBuf> {
    Some(config_app_dir()?.join(name))
}

/// The directories a localization is looked for in, in the order that decides
/// which copy wins.
///
/// Three places, and the reasons differ. The user's own directory comes first
/// because a translation a reader edits has to be the one in force -- that is
/// what makes a file correctable without a rebuild. Beside the executable comes
/// second, which is where an AppImage or a hand-unpacked tarball carries its
/// files. Third is the layout a package manager installs: the binary sits in
/// `bin/` and its data in `share/npp/`, one level over.
///
/// None of them exists in every installation, and a missing directory is not an
/// error: the editor then speaks English, which is the one language compiled in.
pub fn localization_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(config) = config_file("localization") {
        dirs.push(config);
    }
    if let Some(exe) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        dirs.push(exe.join("localization"));
        dirs.push(exe.join("../share/npp/localization"));
    }
    dirs
}

/// Moves a pre-rename configuration directory into place, once.
///
/// The rename from `npp-rs` to `npp` would otherwise present every existing user
/// with a fresh install: their theme, font size, key bindings, saved run
/// commands and session would all be gone, and nothing would say why. Renaming
/// the directory is the whole migration -- the file names inside it did not
/// change -- so this is a `rename` and not a copy.
///
/// It refuses to act when the new directory already exists, because that means
/// the migration has already run or the user has started using the new name, and
/// in both cases the old directory is the stale one. A failure is ignored: a
/// read-only home directory should not stop the editor from starting, and the
/// worst case is the fresh install the migration was meant to avoid.
///
/// Returns whether anything moved, which is what the test asserts on.
pub fn migrate_legacy(base: &Path) -> bool {
    let old = base.join(LEGACY_APP_DIR);
    let new = base.join(APP_DIR);
    if new.exists() || !old.is_dir() {
        return false;
    }
    std::fs::rename(&old, &new).is_ok()
}

/// [`migrate_legacy`] against the real configuration directory.
pub fn migrate() {
    if let Some(base) = config_dir() {
        migrate_legacy(&base);
    }
}

/// Splits a path fragment into the directory to list and the stem to match.
///
/// The directory keeps its trailing separator, so the completion can be spliced
/// back in front of the chosen entry without re-deriving it. A fragment with no
/// separator at all is all stem, which is what makes `src/ma` list `src` and
/// match `ma`.
pub fn split_fragment(fragment: &str) -> (&str, &str) {
    match fragment.rfind(['/', '\\']) {
        Some(i) => fragment.split_at(i + 1),
        None => ("", fragment),
    }
}

/// The directory a fragment's directory part names, resolved against `base`.
///
/// A relative fragment is relative to the document being edited, not to the
/// process's working directory: `src/ma` in `/home/me/project/main.rs` means
/// `/home/me/project/src`, which is the only reading that makes the completion
/// useful.
pub fn resolve_dir(base: Option<&Path>, dir: &str) -> PathBuf {
    let path = Path::new(dir);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    match base {
        Some(base) => base.join(path),
        None => path.to_path_buf(),
    }
}

/// The entries of `dir` whose names start with `stem`, directories first.
///
/// Directories come first and carry a trailing separator, because a directory is
/// a step on the way to a file and a file is the end of the path. Hidden entries
/// are offered only when the stem itself starts with a dot, so a completion in
/// the middle of a path does not fill the list with `.git`.
pub fn complete_path(dir: &Path, stem: &str, limit: usize) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with(stem) || name == stem {
            continue;
        }
        if name.starts_with('.') && !stem.starts_with('.') {
            continue;
        }
        if entry.path().is_dir() {
            dirs.push(format!("{name}/"));
        } else {
            files.push(name);
        }
    }
    dirs.sort();
    files.sort();
    dirs.extend(files);
    dirs.truncate(limit);
    dirs
}

/// `path` as an absolute path, resolved against the working directory.
///
/// Nothing on disk is consulted and no symlink is resolved: a path that does not
/// exist yet still gets the directory it would be created in, and a symlink keeps
/// the name the user chose. That is the difference between this and
/// `canonicalize`, and it is what makes the function safe to call on the way in:
/// the editor must record the file the user named, not whatever it points at.
///
/// It exists because a relative path is only meaningful beside the directory it
/// was typed in. The session file is written now and read at the next start,
/// from whatever directory the editor happens to be launched in, so anything it
/// stores has to be absolute to still mean the same file then.
pub fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Writes `text` to `path`, creating the directory first.
///
/// Failures are ignored on purpose: a read-only home directory should not stop
/// the editor from working.
pub fn write(path: &PathBuf, text: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = write_atomic(path, text.as_bytes());
}

/// Writes `bytes` to `path` so that a reader sees the old file or the new one,
/// never half of either.
///
/// `std::fs::write` truncates first: a crash, a full disk or a `kill -9` between
/// the truncate and the last byte leaves the file short, and for a document the
/// buffer is then the only copy left. This writes a sibling temporary, flushes it
/// to the disk, gives it the permissions of the file it replaces and renames it
/// over the target -- one directory entry, so a reader never sees the middle.
///
/// Three cases keep the old behaviour on purpose, because a rename would change
/// something the person who made the file relies on:
///
/// - a hard link is written where it is: a rename would give this name a new
///   inode and leave the other name on the old contents;
/// - a symlink is followed, so the target is what is replaced and the link stays
///   a link;
/// - a path that does not exist yet is created through the temporary like any
///   other file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if has_other_names(path) {
        return std::fs::write(path, bytes);
    }
    // The link is followed here and not in `absolute`, which deliberately keeps
    // the name the user chose: what gets replaced is the file, and the name that
    // points at it stays what it was.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = target
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if let Ok(meta) = std::fs::metadata(&target) {
        let _ = std::fs::create_dir_all(&dir);
        let temp = temp_path(&dir, &target);
        write_and_rename(&temp, &target, bytes, Some(meta.permissions()))?;
        return Ok(());
    }
    let _ = std::fs::create_dir_all(&dir);
    let temp = temp_path(&dir, &target);
    write_and_rename(&temp, &target, bytes, None)
}

/// Writes a file atomically from something that writes into it.
///
/// The same promise as [`write_atomic`] -- the old file or the new one, never
/// half of one -- without the whole contents having to exist as one slice first.
/// A document that streams its chunks into the file never builds the `String`
/// the editor would otherwise copy it into: on a 200 MB buffer that copy was
/// 200 MB of memory and 64 ms of the frame that made it.
pub fn write_atomic_with<F>(path: &Path, write: F) -> std::io::Result<()>
where
    F: FnOnce(&mut std::fs::File) -> std::io::Result<()>,
{
    if has_other_names(path) {
        let mut file = std::fs::File::create(path)?;
        return write(&mut file).and_then(|()| file.sync_all());
    }
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = target
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dir);
    let permissions = std::fs::metadata(&target).ok().map(|meta| meta.permissions());
    let temp = temp_path(&dir, &target);
    let mut file = std::fs::File::create(&temp)?;
    let written = write(&mut file)
        .and_then(|()| file.sync_all())
        .and_then(|()| match &permissions {
            Some(permissions) => std::fs::set_permissions(&temp, permissions.clone()),
            None => Ok(()),
        })
        .and_then(|()| std::fs::rename(&temp, &target));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    drop(file);
    written
}

/// A sibling name nothing else is using, in the same directory as `target`.
///
/// The same directory because a rename can only be atomic within one file system,
/// and a unique suffix because two saves can be in flight from two windows.
fn temp_path(dir: &Path, target: &Path) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".to_string());
    let tick = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dir.join(format!(
        ".{name}.npp-{}-{tick}.tmp",
        std::process::id()
    ))
}

fn write_and_rename(
    temp: &Path,
    target: &Path,
    bytes: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    let mut file = std::fs::File::create(temp)?;
    let written = std::io::Write::write_all(&mut file, bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| match &permissions {
            Some(permissions) => std::fs::set_permissions(temp, permissions.clone()),
            None => Ok(()),
        })
        .and_then(|()| std::fs::rename(temp, target));
    if written.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    drop(file);
    written
}

/// Whether `path` is a file with another name pointing at the same inode.
fn has_other_names(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).is_ok_and(|meta| meta.nlink() > 1)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A save leaves either the old file or the new one, and no litter.
    ///
    /// The write goes to a sibling temporary that is renamed over the target, so
    /// a reader -- the next launch, another program watching the file -- never
    /// sees a half-written document. The temporary lives in the same directory
    /// for the rename to be atomic, and it is gone afterwards.
    #[test]
    fn an_atomic_write_replaces_the_file_and_leaves_no_temporary() {
        let dir = std::env::temp_dir().join(format!("npp-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.txt");
        write_atomic(&path, b"one\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
        write_atomic(&path, b"two\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\n");
        // Nothing beside it: the temporary was renamed, not left behind.
        let left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, vec!["notes.txt".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A save keeps the mode of the file it replaces.
    ///
    /// The temporary is created by this process, so without the copy a document
    /// saved once would come back with the umask's permissions rather than the
    /// ones the reader gave it -- an executable script would stop being one.
    #[cfg(unix)]
    #[test]
    fn an_atomic_write_keeps_the_permissions_of_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("npp-atomic-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("script.sh");
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        write_atomic(&path, b"#!/bin/sh\necho hi\n").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A symlink stays a link and the file it names is what is written.
    #[cfg(unix)]
    #[test]
    fn an_atomic_write_follows_a_symlink() {
        let dir = std::env::temp_dir().join(format!("npp-atomic-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real.txt");
        let link = dir.join("short.txt");
        std::fs::write(&target, "old\n").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write_atomic(&link, b"new\n").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink(), "the link was replaced");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file with two names is written where it is, so both names keep the text.
    #[cfg(unix)]
    #[test]
    fn an_atomic_write_keeps_a_hard_link_together() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!("npp-atomic-hard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("a.txt");
        let second = dir.join("b.txt");
        std::fs::write(&first, "old\n").unwrap();
        std::fs::hard_link(&first, &second).unwrap();
        write_atomic(&first, b"new\n").unwrap();
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "new\n", "the other name");
        assert_eq!(
            std::fs::metadata(&first).unwrap().ino(),
            std::fs::metadata(&second).unwrap().ino(),
            "the rename broke the link"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_absolute_path_is_left_alone() {
        assert_eq!(
            absolute(Path::new("/tmp/notes.txt")),
            PathBuf::from("/tmp/notes.txt")
        );
    }

    #[test]
    fn a_relative_path_is_resolved_against_the_working_directory() {
        // `npp test/01-object.json` has to be recorded as the file it names, not
        // as a path that only means that file in one directory.
        let resolved = absolute(Path::new("test/01-object.json"));
        let cwd = std::env::current_dir().expect("working directory");
        assert!(resolved.is_absolute());
        assert_eq!(resolved, cwd.join("test/01-object.json"));
    }

    #[test]
    fn a_config_file_sits_under_the_app_directory() {
        let Some(path) = config_file("settings.txt") else {
            return;
        };
        assert!(path.ends_with("npp/settings.txt"));
    }

    #[test]
    fn the_old_directory_is_moved_into_place() {
        let scratch = Scratch::new("migrate");
        scratch.dir(LEGACY_APP_DIR);
        std::fs::write(scratch.0.join(LEGACY_APP_DIR).join("settings.txt"), b"theme dark")
            .expect("old settings");
        assert!(migrate_legacy(&scratch.0));
        assert!(!scratch.0.join(LEGACY_APP_DIR).exists());
        assert_eq!(
            std::fs::read_to_string(scratch.0.join(APP_DIR).join("settings.txt")).unwrap(),
            "theme dark"
        );
    }

    #[test]
    fn a_second_migration_does_nothing() {
        let scratch = Scratch::new("migrate-twice");
        scratch.dir(LEGACY_APP_DIR);
        assert!(migrate_legacy(&scratch.0));
        assert!(!migrate_legacy(&scratch.0));
    }

    #[test]
    fn an_existing_new_directory_wins_over_the_old_one() {
        let scratch = Scratch::new("migrate-both");
        scratch.dir(LEGACY_APP_DIR);
        scratch.dir(APP_DIR);
        std::fs::write(scratch.0.join(APP_DIR).join("settings.txt"), b"theme light")
            .expect("new settings");
        assert!(!migrate_legacy(&scratch.0));
        assert_eq!(
            std::fs::read_to_string(scratch.0.join(APP_DIR).join("settings.txt")).unwrap(),
            "theme light"
        );
    }

    #[test]
    fn a_fresh_install_has_nothing_to_migrate() {
        let scratch = Scratch::new("migrate-fresh");
        assert!(!migrate_legacy(&scratch.0));
    }

    #[test]
    fn a_fragment_splits_at_its_last_separator() {
        assert_eq!(split_fragment("src/main/ma"), ("src/main/", "ma"));
    }

    #[test]
    fn a_fragment_with_no_separator_is_all_stem() {
        assert_eq!(split_fragment("main"), ("", "main"));
    }

    #[test]
    fn a_fragment_ending_in_a_separator_has_an_empty_stem() {
        assert_eq!(split_fragment("src/"), ("src/", ""));
    }

    #[test]
    fn an_absolute_directory_is_left_alone() {
        assert_eq!(resolve_dir(Some(Path::new("/base")), "/usr/"), Path::new("/usr/"));
    }

    #[test]
    fn a_relative_directory_resolves_against_the_base() {
        assert_eq!(
            resolve_dir(Some(Path::new("/base")), "src/"),
            Path::new("/base/src/")
        );
    }

    #[test]
    fn an_empty_directory_resolves_to_the_base() {
        assert_eq!(resolve_dir(Some(Path::new("/base")), ""), Path::new("/base"));
    }

    #[test]
    fn a_missing_base_leaves_the_directory_relative() {
        assert_eq!(resolve_dir(None, "src/"), Path::new("src/"));
    }

    /// A scratch directory that removes itself, so the path tests do not leak.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("npp-paths-{name}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch directory");
            Self(dir)
        }

        fn file(&self, name: &str) {
            std::fs::write(self.0.join(name), b"x").expect("scratch file");
        }

        fn dir(&self, name: &str) {
            std::fs::create_dir_all(self.0.join(name)).expect("scratch subdirectory");
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn completion_lists_matching_entries() {
        let scratch = Scratch::new("matching");
        scratch.file("main.rs");
        scratch.file("mod.rs");
        scratch.file("other.txt");
        assert_eq!(
            complete_path(&scratch.0, "m", 10),
            vec!["main.rs".to_string(), "mod.rs".to_string()]
        );
    }

    #[test]
    fn directories_come_first_and_carry_a_separator() {
        let scratch = Scratch::new("dirs");
        scratch.file("main.rs");
        scratch.dir("mod");
        assert_eq!(
            complete_path(&scratch.0, "m", 10),
            vec!["mod/".to_string(), "main.rs".to_string()]
        );
    }

    #[test]
    fn hidden_entries_need_a_dot_in_the_stem() {
        let scratch = Scratch::new("hidden");
        scratch.file(".gitignore");
        scratch.file("main.rs");
        assert_eq!(complete_path(&scratch.0, "", 10), vec!["main.rs".to_string()]);
        assert_eq!(
            complete_path(&scratch.0, ".", 10),
            vec![".gitignore".to_string()]
        );
    }

    #[test]
    fn the_exact_name_is_not_offered_again() {
        let scratch = Scratch::new("exact");
        scratch.file("main.rs");
        assert!(complete_path(&scratch.0, "main.rs", 10).is_empty());
    }

    #[test]
    fn completion_is_capped() {
        let scratch = Scratch::new("capped");
        for i in 0..20 {
            scratch.file(&format!("file{i}.rs"));
        }
        assert_eq!(complete_path(&scratch.0, "file", 5).len(), 5);
    }

    #[test]
    fn a_missing_directory_completes_to_nothing() {
        assert!(complete_path(Path::new("/nonexistent-npp"), "", 10).is_empty());
    }
}
