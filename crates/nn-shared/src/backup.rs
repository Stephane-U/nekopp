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

//! The backup half of a save, as the three preferences rows describe it.
//!
//! `nn_core::backup` knows the file arithmetic and nothing about settings; this
//! module is the step that reads the mode, the custom directory and the count to
//! keep, does the copy and then matters only when it goes wrong. Both front-ends
//! save through it, because the one save that skipped a backup would be the one
//! that mattered: the window had this and the terminal did not, which is exactly
//! the kind of difference this crate exists to remove.
//!
//! A failed backup is reported and then ignored. Refusing the save because a
//! directory is full would lose more than it protects -- the buffer the reader
//! asked to write is the one thing they can still lose.

use std::path::{Path, PathBuf};

use nn_core::backup::{self, BackupMode};

use crate::settings::Settings;

/// What a save did about the file it replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// Nothing was written: the mode is off, or the file is new.
    Nothing,
    /// A copy of the replaced bytes, where it went.
    Copy(PathBuf),
    /// The copy could not be made, and the sentence to say about it.
    Trouble(String),
}

/// Copies `path` aside before it is overwritten, according to `settings`.
///
/// `own` is the editor's own backup directory, where a verbose copy goes when
/// the Custom Backup Directory row is blank. `stamp` names the copy
/// (`YYYYMMDD-HHMMSS`), and is passed in rather than read here so a test can
/// name the file it expects.
pub fn before_save(settings: &Settings, path: &Path, own: &Path, stamp: &str) -> Kept {
    if settings.backup_mode == BackupMode::None {
        return Kept::Nothing;
    }
    let custom = match backup::custom_dir(&settings.backup_dir) {
        Ok(custom) => custom,
        Err(reason) => return Kept::Trouble(reason.to_string()),
    };
    match backup::backup_before_save(
        settings.backup_mode,
        path,
        custom.as_deref(),
        own,
        stamp,
    ) {
        Ok(Some(made)) => {
            if settings.backup_mode == BackupMode::Verbose {
                // Pruned here rather than on a timer: the only moment the
                // directory grows is a save, so the only moment it needs
                // trimming is the same one. It is pruned where the copy went,
                // which is the custom directory when one is set.
                let dir = made.parent().unwrap_or(own);
                let _ = backup::prune_backups(dir, settings.backup_keep);
            }
            Kept::Copy(made)
        }
        Ok(None) => Kept::Nothing,
        Err(err) => Kept::Trouble(format!(
            "backup of {} failed: {err}",
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("npp-shared-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn the_mode_off_writes_nothing_at_all() {
        let dir = temp_dir("off");
        let file = dir.join("a.txt");
        std::fs::write(&file, "one").unwrap();
        let settings = Settings::default();
        assert_eq!(settings.backup_mode, BackupMode::None);
        assert_eq!(
            before_save(&settings, &file, &dir.join("own"), "20240102-030405"),
            Kept::Nothing
        );
        assert!(!dir.join("a.txt.bak").exists());
    }

    #[test]
    fn a_simple_copy_goes_beside_the_file_or_where_the_row_says() {
        let dir = temp_dir("simple");
        let file = dir.join("a.txt");
        std::fs::write(&file, "before").unwrap();
        let own = dir.join("own");
        // Blank field: beside the file, which is what "the one you find without
        // knowing the editor exists" means.
        let settings = Settings {
            backup_mode: BackupMode::Simple,
            ..Settings::default()
        };
        assert_eq!(
            before_save(&settings, &file, &own, "20240102-030405"),
            Kept::Copy(dir.join("a.txt.bak"))
        );
        // Set: in that directory, under the file's own name.
        let settings = Settings {
            backup_mode: BackupMode::Simple,
            backup_dir: dir.join("custom").display().to_string(),
            ..Settings::default()
        };
        assert_eq!(
            before_save(&settings, &file, &own, "20240102-030405"),
            Kept::Copy(dir.join("custom/a.txt.bak"))
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("custom/a.txt.bak")).unwrap(),
            "before"
        );
    }

    #[test]
    fn a_relative_directory_is_refused_rather_than_written_to() {
        let dir = temp_dir("relative");
        let file = dir.join("a.txt");
        std::fs::write(&file, "before").unwrap();
        let settings = Settings {
            backup_mode: BackupMode::Simple,
            backup_dir: "bk".to_string(),
            ..Settings::default()
        };
        let said = before_save(&settings, &file, &dir.join("own"), "20240102-030405");
        assert_eq!(said, Kept::Trouble(backup::RELATIVE.to_string()));
        assert!(!dir.join("a.txt.bak").exists());
    }

    #[test]
    fn a_verbose_copy_is_pruned_where_it_was_written() {
        let dir = temp_dir("verbose");
        let file = dir.join("a.txt");
        let own = dir.join("own");
        let custom = dir.join("custom");
        std::fs::create_dir_all(&custom).unwrap();
        let settings = Settings {
            backup_mode: BackupMode::Verbose,
            backup_keep: 1,
            backup_dir: custom.display().to_string(),
            ..Settings::default()
        };
        std::fs::write(&file, "one").unwrap();
        let first = before_save(&settings, &file, &own, "20240101-000000");
        assert!(matches!(&first, Kept::Copy(path) if path.starts_with(&custom)), "{first:?}");
        std::fs::write(&file, "two").unwrap();
        let second = before_save(&settings, &file, &own, "20240102-000000");
        assert!(matches!(&second, Kept::Copy(path) if path.starts_with(&custom)), "{second:?}");
        // One generation kept, in the directory the copies went to, and the
        // editor's own directory was never touched.
        let (Kept::Copy(first), Kept::Copy(second)) = (first, second) else {
            panic!("two copies");
        };
        assert!(!first.exists(), "{first:?}");
        assert!(second.exists(), "{second:?}");
        assert!(!own.exists(), "{own:?}");
    }
}
