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

//! Handing work to the desktop, from `nn-shared`.
//!
//! The module moved there when the terminal grew the two menu rows that need
//! it: `Copy Path` and `Open Containing Folder`. Which program opens a folder is
//! one decision on one platform, and two crates deciding it separately is how
//! one of them ends up on a program the other does not know.
//!
//! Kept behind this name so `nn_app::desktop::open_path` still means what it
//! did: the re-export is the whole of what is left here.

pub use nn_shared::desktop::*;
