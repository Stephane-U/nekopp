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

//! Keeping the previous version of a file when it is overwritten.
//!
//! A save is the one operation in an editor that destroys data on purpose: the
//! bytes on disk are replaced by whatever is in the buffer. Everything else here
//! is recoverable — an undo, a reload, a re-open — but a save that overwrote
//! something the user wanted is gone unless a copy was taken first.
//!
//! Notepad++ offers two shapes of that copy, and they answer different worries:
//!
//! - **Simple** puts `foo.txt.bak` next to `foo.txt`. It is the one you find
//!   without knowing the editor exists, and it travels with the file. It also
//!   litters the source tree, which is why it is off by default here.
//! - **Verbose** puts a timestamped copy in the application's own directory. It
//!   keeps several generations, so a save made an hour ago is still reachable,
//!   and it works on read-only media where a sibling file cannot be written.
//!
//! The policy is here rather than in the binary because it is all path
//! arithmetic and file copying, which is exactly the sort of thing that is
//! wrong in a way nobody notices until they need the backup.

use std::path::{Path, PathBuf};

/// The longest file name a verbose backup will produce before it gives up on
/// being readable and falls back to a hash.
///
/// Most filesystems cap a single name at 255 bytes. A deep path encoded into one
/// name can reach that, and a backup that fails to write because the name was
/// too long is worse than one with an opaque name.
pub const MAX_NAME: usize = 120;

/// What to do with a file's previous contents when it is saved over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackupMode {
    /// Overwrite. The default: writing `.bak` files into someone's source tree
    /// without being asked is a surprise, and version control already exists.
    #[default]
    None,
    /// `foo.txt` becomes `foo.txt.bak` beside it.
    Simple,
    /// A timestamped copy in the application's backup directory.
    Verbose,
}

impl BackupMode {
    /// Every mode, in the order the preferences dialog cycles them.
    pub const ALL: [BackupMode; 3] = [BackupMode::None, BackupMode::Simple, BackupMode::Verbose];

    /// The keyword written to the settings file.
    pub fn key(self) -> &'static str {
        match self {
            BackupMode::None => "none",
            BackupMode::Simple => "simple",
            BackupMode::Verbose => "verbose",
        }
    }

    /// The label shown in the preferences dialog.
    pub fn label(self) -> &'static str {
        match self {
            BackupMode::None => "None",
            BackupMode::Simple => "Simple",
            BackupMode::Verbose => "Verbose",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == text)
    }

    /// The next mode, wrapping. What a switch row does when stepped.
    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|mode| *mode == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }

    /// The previous mode, wrapping.
    pub fn previous(self) -> Self {
        let at = Self::ALL.iter().position(|mode| *mode == self).unwrap_or(0);
        Self::ALL[(at + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Where a simple backup of `path` goes: the same name with `.bak` appended.
///
/// Appended rather than substituted, so `foo.txt` and `foo.rs` in one directory
/// do not both become `foo.bak`. Notepad++ does the same, which means a user
/// arriving from it finds the file where they expect.
pub fn simple_backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
}

/// Encodes a full path into a single file name component.
///
/// Separators become `@` because a backup directory is flat: two files called
/// `main.rs` in different projects must not share one backup. A drive colon goes
/// the same way, and a leading separator is dropped so the name does not start
/// with the separator character.
///
/// The path is read as bytes rather than through `to_string_lossy`, which maps
/// every byte that is not UTF-8 to the same `U+FFFD`: two files whose names
/// differed only there encoded to one stem, and the pruner then deleted one
/// file's generations as if they were the other's. A byte that is not text is
/// written `%XX`, and a real `%` is written `%25`, so the encoding is injective
/// and the name is still a name.
pub fn encode_path(path: &Path) -> String {
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                push_encoded_path(&mut out, text);
                break;
            }
            Err(error) => {
                let good = error.valid_up_to();
                if let Ok(text) = std::str::from_utf8(&rest[..good]) {
                    push_encoded_path(&mut out, text);
                }
                let bad = error.error_len().unwrap_or(rest.len() - good);
                for byte in &rest[good..good + bad] {
                    out.push_str(&format!("%{byte:02X}"));
                }
                rest = &rest[good + bad..];
            }
        }
    }
    out.trim_start_matches('@').to_string()
}

/// The printable half of [`encode_path`]: separators become `@`, and a `%` is
/// escaped so a name that already holds one cannot be mistaken for an escape.
fn push_encoded_path(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '/' | '\\' | ':' => out.push('@'),
            '%' => out.push_str("%25"),
            _ => out.push(ch),
        }
    }
}

/// A short, stable hash of a string, as eight lowercase hex digits.
///
/// FNV-1a: four lines, no dependency, and stable across runs and machines, which
/// is what a file name needs. It is not a security hash and does not need to be.
pub fn short_hash(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:08x}", hash & 0xffff_ffff)
}

/// `text`, cut to at most `budget` bytes on a character boundary.
///
/// A byte budget rather than a character one because it is the file system that
/// counts, and cutting a character in half would make the name invalid UTF-8 on
/// the systems that insist on it.
fn clip(text: &str, budget: usize) -> &str {
    if text.len() <= budget {
        return text;
    }
    let mut end = budget;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Where a verbose backup of `path` goes, inside `dir`.
///
/// The name carries the encoded path so a human can find it, and the stamp so
/// successive saves do not destroy each other. When the encoded path is too long
/// to be a file name the readable part is dropped and the hash keeps the name
/// unique — an unreadable backup is still a backup.
pub fn verbose_backup_path(dir: &Path, path: &Path, stamp: &str) -> PathBuf {
    let encoded = encode_path(path);
    let name = if encoded.len() <= MAX_NAME {
        format!("{encoded}@{stamp}.bak")
    } else {
        let file = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        // Clipped, not kept whole: a two-hundred-and-fifty-byte file name plus a
        // hash and a stamp is more than NAME_MAX allows, so every copy of a file
        // with a long name failed with `ENAMETOOLONG` and the save went ahead
        // unprotected -- which is the one thing this module promises not to do.
        // The hash carries the uniqueness; the readable part is only a courtesy.
        let readable = clip(&file, MAX_NAME);
        format!("{readable}@{}@{stamp}.bak", short_hash(&encoded))
    };
    dir.join(name)
}

/// Why a typed directory is refused: the manual's own rule, and the one that
/// keeps a backup from being written into whatever the process happens to be
/// standing in.
pub const RELATIVE: &str = "a backup directory has to be an absolute path";

/// The directory a typed `Custom Backup Directory` stands for.
///
/// `Ok(None)` is the field left blank, which is the built-in location; `Err` is a
/// path that cannot be used, with the sentence to say about it. A leading `~` is
/// expanded because it is the one relative form a person types on purpose, and
/// everything else relative is refused: `backup` means a directory that moves
/// with whatever ran the editor.
pub fn custom_dir(field: &str) -> Result<Option<PathBuf>, &'static str> {
    let text = field.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if let Some(rest) = text.strip_prefix('~') {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            let rest = rest.trim_start_matches('/');
            return Ok(Some(if rest.is_empty() {
                home
            } else {
                home.join(rest)
            }));
        }
    }
    let path = PathBuf::from(text);
    if path.is_absolute() {
        Ok(Some(path))
    } else {
        Err(RELATIVE)
    }
}

/// Where a backup of `path` goes, or `None` when the mode writes none.
///
/// `custom` is the preferences field, already resolved by [`custom_dir`]; `own`
/// is the editor's own backup directory, where a verbose copy goes when the
/// field is blank. A simple copy always sits beside its file unless a custom
/// directory says otherwise: that is what makes it the one you find without
/// knowing the editor exists.
pub fn target(
    mode: BackupMode,
    path: &Path,
    custom: Option<&Path>,
    own: &Path,
    stamp: &str,
) -> Option<PathBuf> {
    match mode {
        BackupMode::None => None,
        BackupMode::Simple => Some(match custom {
            Some(dir) => dir.join(simple_backup_name(path)),
            None => simple_backup_path(path),
        }),
        BackupMode::Verbose => Some(verbose_backup_path(custom.unwrap_or(own), path, stamp)),
    }
}

/// The name a simple backup of `path` takes, without its directory.
fn simple_backup_name(path: &Path) -> std::ffi::OsString {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    name
}

/// Copies `path` to its backup location before it is overwritten.
///
/// Returns the backup's path, or `None` when there was nothing to do: the mode
/// is off, or the file does not exist yet because this is its first save. A
/// missing file is not an error: there is no previous version to keep.
///
/// The copy is made before the write, not after, because the point is to hold
/// the bytes that are about to be replaced.
pub fn backup_before_save(
    mode: BackupMode,
    path: &Path,
    custom: Option<&Path>,
    own: &Path,
    stamp: &str,
) -> std::io::Result<Option<PathBuf>> {
    if !path.is_file() {
        return Ok(None);
    }
    let Some(target) = target(mode, path, custom, own, stamp) else {
        return Ok(None);
    };
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(path, &target)?;
    Ok(Some(target))
}

/// The part of a verbose backup's name before the stamp, which identifies the
/// file it came from.
fn backup_stem(name: &str) -> Option<&str> {
    let name = name.strip_suffix(".bak")?;
    let (stem, stamp) = name.rsplit_once('@')?;
    // A stamp is `YYYYMMDD-HHMMSS`. Anything else is not one of ours, and
    // deleting a file we did not write would be a poor way to save space.
    // `YYYYMMDD-HHMMSS` was the whole shape; `YYYYMMDD-HHMMSSmmm` is what a
    // backup is named with now. Both are recognised, because the older backups in
    // a reader's directory still have to be pruned rather than kept forever.
    let looks_like_stamp = (stamp.len() == 15 || stamp.len() == 18)
        && stamp.as_bytes().get(8) == Some(&b'-')
        && stamp
            .chars()
            .enumerate()
            .all(|(at, ch)| at == 8 || ch.is_ascii_digit());
    looks_like_stamp.then_some(stem)
}

/// Deletes all but the newest `keep` verbose backups of each file in `dir`.
///
/// Returns how many were removed. Timestamps sort lexicographically because they
/// are fixed-width and most-significant-first, so "newest" needs no parsing.
///
/// Pruning is what makes timestamped backups usable: without it the directory
/// grows by one file per save forever, and a feature that fills the disk is one
/// the user turns off.
pub fn prune_backups(dir: &Path, keep: usize) -> std::io::Result<usize> {
    let keep = keep.max(1);
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        // No directory means no backups, which is not a failure.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = backup_stem(&name) else {
            continue;
        };
        match groups.iter_mut().find(|(key, _)| key == stem) {
            Some((_, names)) => names.push(name),
            None => groups.push((stem.to_string(), vec![name])),
        }
    }
    let mut removed = 0;
    for (_, mut names) in groups {
        if names.len() <= keep {
            continue;
        }
        names.sort();
        let doomed = names.len() - keep;
        for name in names.into_iter().take(doomed) {
            if std::fs::remove_file(dir.join(name)).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("npp-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn the_default_mode_writes_nothing() {
        assert_eq!(BackupMode::default(), BackupMode::None);
    }

    #[test]
    fn every_mode_round_trips_through_its_key() {
        for mode in BackupMode::ALL {
            assert_eq!(BackupMode::from_key(mode.key()), Some(mode));
        }
        assert_eq!(BackupMode::from_key("sometimes"), None);
    }

    #[test]
    fn stepping_a_mode_wraps_both_ways() {
        assert_eq!(BackupMode::None.next(), BackupMode::Simple);
        assert_eq!(BackupMode::Simple.next(), BackupMode::Verbose);
        assert_eq!(BackupMode::Verbose.next(), BackupMode::None);
        assert_eq!(BackupMode::None.previous(), BackupMode::Verbose);
        assert_eq!(BackupMode::Verbose.previous(), BackupMode::Simple);
    }

    #[test]
    fn a_simple_backup_appends_rather_than_replaces_the_extension() {
        let path = simple_backup_path(Path::new("/src/foo.txt"));
        assert_eq!(path, PathBuf::from("/src/foo.txt.bak"));
        // Two files that share a stem must not share a backup.
        assert_ne!(
            simple_backup_path(Path::new("/src/foo.txt")),
            simple_backup_path(Path::new("/src/foo.rs"))
        );
    }

    #[test]
    fn encoding_a_path_flattens_the_separators() {
        assert_eq!(
            encode_path(Path::new("/home/me/src/main.rs")),
            "home@me@src@main.rs"
        );
        assert_eq!(
            encode_path(Path::new("C:\\work\\main.rs")),
            "C@@work@main.rs"
        );
        assert_eq!(encode_path(Path::new("main.rs")), "main.rs");
    }

    #[test]
    fn the_hash_is_stable_and_eight_digits() {
        assert_eq!(short_hash("hello"), short_hash("hello"));
        assert_ne!(short_hash("hello"), short_hash("hellp"));
        assert_eq!(short_hash("hello").len(), 8);
        assert!(short_hash("hello").chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn a_verbose_backup_carries_the_path_and_the_stamp() {
        let path = verbose_backup_path(
            Path::new("/backup"),
            Path::new("/home/me/main.rs"),
            "20240102-030405",
        );
        assert_eq!(
            path,
            PathBuf::from("/backup/home@me@main.rs@20240102-030405.bak")
        );
    }

    #[test]
    fn a_name_that_is_itself_too_long_is_clipped_in_the_fallback() {
        // The fallback kept the raw file name and hung a hash and a stamp on it,
        // so a two-hundred-and-fifty-byte name produced a backup name no file
        // system accepts: every copy failed with `ENAMETOOLONG` and the save went
        // ahead unprotected.
        let long = format!("{}.txt", "n".repeat(250));
        let path = PathBuf::from("/deep").join(&long);
        let backup = verbose_backup_path(Path::new("/b"), &path, "20240102-030405000");
        let name = backup.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.len() <= 160, "{} bytes: {name}", name.len());
        assert!(name.ends_with("@20240102-030405000.bak"), "{name}");
        // Two files whose names differ only past the clip still get two names,
        // because the hash is taken over the whole path.
        let other = PathBuf::from("/deep").join(format!("{}.txz", "n".repeat(250)));
        assert_ne!(
            verbose_backup_path(Path::new("/b"), &path, "20240102-030405000"),
            verbose_backup_path(Path::new("/b"), &other, "20240102-030405000")
        );
    }

    #[test]
    fn a_name_that_is_not_text_keeps_its_own_backup() {
        // `to_string_lossy` mapped every byte that is not UTF-8 to one `U+FFFD`,
        // so two names differing only there encoded to one stem and the pruner
        // deleted one file's generations as the other's.
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let one = PathBuf::from(std::ffi::OsStr::from_bytes(b"/src/foo\xff.txt"));
            let two = PathBuf::from(std::ffi::OsStr::from_bytes(b"/src/foo\xfe.txt"));
            assert_ne!(encode_path(&one), encode_path(&two));
            assert_eq!(encode_path(&one), "src@foo%FF.txt");
            // And a real `%` cannot be mistaken for an escape.
            assert_eq!(encode_path(Path::new("/src/foo%FF.txt")), "src@foo%25FF.txt");
        }
    }

    #[test]
    fn two_saves_within_one_second_keep_two_generations() {
        // The stamp was the second alone, so a double `Ctrl+S` -- or an autosave
        // and a save -- wrote one file where `Keep 2 generations` promised two.
        // `backup_stamp` carries the millisecond; this pins that two stamps that
        // differ there are two files, and that both are recognised by the pruner
        // as the same file's.
        let dir = temp_dir("millis");
        let file = dir.join("notes.txt");
        std::fs::write(&file, "one\n").unwrap();
        let first =
            backup_before_save(BackupMode::Verbose, &file, None, &dir, "20240102-030405111")
                .unwrap()
                .expect("the first copy");
        let second =
            backup_before_save(BackupMode::Verbose, &file, None, &dir, "20240102-030405222")
                .unwrap()
                .expect("the second copy");
        assert_ne!(first, second);
        assert!(first.is_file() && second.is_file());
        // The pruner groups them as one file's generations, and keeps the newer.
        assert_eq!(prune_backups(&dir, 1).unwrap(), 1);
        assert!(second.is_file(), "the newer generation was pruned");
        assert!(!first.is_file(), "the older generation survived");
        // A stamp of the older shape is still one of ours, so old backups prune.
        assert!(backup_stem("x@20240102-030405.bak").is_some());
        assert!(backup_stem("x@20240102-030405111.bak").is_some());
        assert!(backup_stem("x@2024010-030405.bak").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_files_with_one_name_get_different_backups() {
        let a = verbose_backup_path(
            Path::new("/b"),
            Path::new("/one/main.rs"),
            "20240102-030405",
        );
        let b = verbose_backup_path(
            Path::new("/b"),
            Path::new("/two/main.rs"),
            "20240102-030405",
        );
        assert_ne!(a, b);
    }

    #[test]
    fn a_path_too_long_for_a_name_falls_back_to_a_hash() {
        let deep = format!("/{}/main.rs", "d".repeat(MAX_NAME * 2));
        let path = verbose_backup_path(Path::new("/b"), Path::new(&deep), "20240102-030405");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.len() < MAX_NAME + 40, "{name}");
        assert!(name.starts_with("main.rs@"), "{name}");
        assert!(name.ends_with("@20240102-030405.bak"), "{name}");
    }

    #[test]
    fn a_long_path_still_gets_a_unique_name() {
        let one = format!("/{}/main.rs", "d".repeat(MAX_NAME * 2));
        let two = format!("/{}/main.rs", "e".repeat(MAX_NAME * 2));
        let a = verbose_backup_path(Path::new("/b"), Path::new(&one), "20240102-030405");
        let b = verbose_backup_path(Path::new("/b"), Path::new(&two), "20240102-030405");
        assert_ne!(a, b);
    }

    #[test]
    fn no_mode_copies_nothing() {
        let dir = temp_dir("none");
        let file = dir.join("a.txt");
        std::fs::write(&file, "one").unwrap();
        let made =
            backup_before_save(BackupMode::None, &file, None, &dir, "20240102-030405").unwrap();
        assert_eq!(made, None);
        assert!(!dir.join("a.txt.bak").exists());
    }

    #[test]
    fn a_simple_backup_holds_the_bytes_that_were_replaced() {
        let dir = temp_dir("simple");
        let file = dir.join("a.txt");
        std::fs::write(&file, "before").unwrap();
        let made = backup_before_save(BackupMode::Simple, &file, None, &dir, "20240102-030405")
            .unwrap()
            .expect("a backup");
        assert_eq!(made, dir.join("a.txt.bak"));
        std::fs::write(&file, "after").unwrap();
        assert_eq!(std::fs::read_to_string(&made).unwrap(), "before");
    }

    #[test]
    fn a_verbose_backup_lands_in_the_backup_directory() {
        let dir = temp_dir("verbose");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("a.txt");
        std::fs::write(&file, "before").unwrap();
        let made = backup_before_save(
            BackupMode::Verbose,
            &file,
            None,
            &dir.join("backup"),
            "20240102-030405",
        )
        .unwrap()
        .expect("a backup");
        assert!(made.starts_with(dir.join("backup")), "{made:?}");
        assert_eq!(std::fs::read_to_string(&made).unwrap(), "before");
        // The source tree is left alone.
        assert!(!work.join("a.txt.bak").exists());
    }

    #[test]
    fn a_file_that_does_not_exist_yet_has_nothing_to_back_up() {
        let dir = temp_dir("missing");
        let file = dir.join("new.txt");
        let made =
            backup_before_save(BackupMode::Simple, &file, None, &dir, "20240102-030405").unwrap();
        assert_eq!(made, None);
    }

    #[test]
    fn a_stamp_is_recognised_only_in_our_own_shape() {
        assert_eq!(backup_stem("a@20240102-030405.bak"), Some("a"));
        assert_eq!(backup_stem("a@20240102-030405.txt"), None);
        assert_eq!(backup_stem("a.bak"), None);
        assert_eq!(backup_stem("a@notastamp.bak"), None);
        assert_eq!(backup_stem("a@20240102x030405.bak"), None);
    }

    #[test]
    fn pruning_keeps_the_newest_and_drops_the_rest() {
        let dir = temp_dir("prune");
        for stamp in ["20240101-000000", "20240102-000000", "20240103-000000"] {
            std::fs::write(dir.join(format!("a@{stamp}.bak")), stamp).unwrap();
        }
        let removed = prune_backups(&dir, 2).unwrap();
        assert_eq!(removed, 1);
        assert!(!dir.join("a@20240101-000000.bak").exists());
        assert!(dir.join("a@20240102-000000.bak").exists());
        assert!(dir.join("a@20240103-000000.bak").exists());
    }

    #[test]
    fn pruning_counts_each_file_separately() {
        let dir = temp_dir("prune-groups");
        for (stem, stamp) in [
            ("a", "20240101-000000"),
            ("a", "20240102-000000"),
            ("b", "20240101-000000"),
            ("b", "20240102-000000"),
        ] {
            std::fs::write(dir.join(format!("{stem}@{stamp}.bak")), "").unwrap();
        }
        // Two files, two generations each, keeping one: two go.
        assert_eq!(prune_backups(&dir, 1).unwrap(), 2);
        assert!(dir.join("a@20240102-000000.bak").exists());
        assert!(dir.join("b@20240102-000000.bak").exists());
    }

    #[test]
    fn pruning_leaves_files_it_did_not_write() {
        let dir = temp_dir("prune-foreign");
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        std::fs::write(dir.join("a@20240101-000000.bak"), "").unwrap();
        std::fs::write(dir.join("a@20240102-000000.bak"), "").unwrap();
        assert_eq!(prune_backups(&dir, 1).unwrap(), 1);
        assert!(dir.join("notes.txt").exists());
    }

    #[test]
    fn pruning_a_directory_that_is_not_there_is_not_an_error() {
        let dir = std::env::temp_dir().join("npp-backup-absent-does-not-exist");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(prune_backups(&dir, 3).unwrap(), 0);
    }

    #[test]
    fn a_custom_directory_is_taken_only_as_an_absolute_path() {
        assert_eq!(custom_dir(""), Ok(None));
        assert_eq!(custom_dir("   "), Ok(None));
        assert_eq!(
            custom_dir("/home/me/bk"),
            Ok(Some(PathBuf::from("/home/me/bk")))
        );
        // A relative path moves with whatever ran the editor, which is why the
        // manual refuses it and so does this.
        assert_eq!(custom_dir("bk"), Err(RELATIVE));
        assert_eq!(custom_dir("./bk"), Err(RELATIVE));
        // `~` is the one short form a person types on purpose, so it is expanded.
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            assert_eq!(custom_dir("~/bk"), Ok(Some(home.join("bk"))));
            assert_eq!(custom_dir("~"), Ok(Some(home)));
        }
    }

    #[test]
    fn a_custom_directory_moves_both_shapes_of_backup() {
        let file = Path::new("/work/a.txt");
        let own = Path::new("/config/backup");
        let custom = Path::new("/custom");
        // Simple: beside the file, or in the custom directory by its own name.
        assert_eq!(
            target(BackupMode::Simple, file, None, own, "20240102-030405"),
            Some(PathBuf::from("/work/a.txt.bak"))
        );
        assert_eq!(
            target(BackupMode::Simple, file, Some(custom), own, "20240102-030405"),
            Some(PathBuf::from("/custom/a.txt.bak"))
        );
        // Verbose: the editor's own directory, or the custom one. Both keep the
        // encoded path, so two files called `a.txt` do not share one backup.
        let in_custom = target(
            BackupMode::Verbose,
            file,
            Some(custom),
            own,
            "20240102-030405",
        )
        .expect("a backup");
        assert_eq!(
            in_custom,
            PathBuf::from("/custom/work@a.txt@20240102-030405.bak")
        );
        assert!(target(BackupMode::Verbose, file, None, own, "20240102-030405")
            .expect("a backup")
            .starts_with(own));
        // And no mode writes none.
        assert_eq!(
            target(BackupMode::None, file, Some(custom), own, "20240102-030405"),
            None
        );
    }

    #[test]
    fn a_simple_backup_in_a_custom_directory_holds_the_replaced_bytes() {
        let dir = temp_dir("custom-simple");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("a.txt");
        std::fs::write(&file, "before").unwrap();
        let made = backup_before_save(
            BackupMode::Simple,
            &file,
            Some(&dir.join("custom")),
            &dir.join("own"),
            "20240102-030405",
        )
        .unwrap()
        .expect("a backup");
        assert_eq!(made, dir.join("custom/a.txt.bak"));
        assert_eq!(std::fs::read_to_string(&made).unwrap(), "before");
        // Nothing was written beside the file.
        assert!(!work.join("a.txt.bak").exists());
    }

    #[test]
    fn pruning_keeps_at_least_one() {
        let dir = temp_dir("prune-zero");
        std::fs::write(dir.join("a@20240101-000000.bak"), "").unwrap();
        std::fs::write(dir.join("a@20240102-000000.bak"), "").unwrap();
        // A keep of zero would delete the backup that was just made.
        assert_eq!(prune_backups(&dir, 0).unwrap(), 1);
        assert!(dir.join("a@20240102-000000.bak").exists());
    }
}
