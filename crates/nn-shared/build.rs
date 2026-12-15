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

//! Stamps the build with the commit it came from.
//!
//! A version number says which release a binary belongs to, and every build
//! between two releases shares one -- which is exactly when a person needs to
//! tell two binaries apart. The short hash goes into `--version` and into the
//! About box, so "am I running the build with the fix?" is a question the
//! binary answers itself. A tree with no git in it says `unknown` rather than
//! refusing to build.

use std::process::Command;

fn main() {
    let commit = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty() && text.len() <= 16)
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=NPP_COMMIT={commit}");
    // A new commit moves the branch, not `.git/HEAD` -- that file only says
    // `ref: refs/heads/main` and is the same before and after a commit, which is
    // why the first release built this way was stamped with its parent. Both
    // files are watched, and the ref is resolved rather than guessed because the
    // branch is not always called `main`.
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    if let Ok(head) = std::fs::read_to_string("../../.git/HEAD") {
        if let Some(reference) = head.trim().strip_prefix("ref: ") {
            println!("cargo:rerun-if-changed=../../.git/{reference}");
        }
    }
}
