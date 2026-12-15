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

//! What these binaries are.
//!
//! The number comes from `Cargo.toml` and only moves when a release is made;
//! the commit comes from `build.rs` and moves with every build. Both are shown
//! because between two releases the number alone cannot answer which binary is
//! on disk.

/// The commit this build came from, or `unknown` outside a git tree.
pub const COMMIT: &str = env!("NPP_COMMIT");

/// The release number alone, `0.12.1`.
pub const NUMBER: &str = env!("CARGO_PKG_VERSION");

/// `Neko++ 0.12.1 (abc1234)`, or the number alone with no git to ask.
pub fn label() -> String {
    if COMMIT == "unknown" {
        format!("Neko++ {NUMBER}")
    } else {
        format!("Neko++ {NUMBER} ({COMMIT})")
    }
}
