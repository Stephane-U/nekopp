// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it under
// the terms of the GNU General Public License as published by the Free Software
// Foundation, version 3.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS
// FOR A PARTICULAR PURPOSE. See the GNU General Public License for more
// details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! The one lock the tests that move `XDG_CONFIG_HOME` share.
//!
//! The variable is process-wide and a test that moves it believes it is alone
//! with it. Three modules did -- `session`, `styles` and `snapshot` -- each with
//! a `Mutex` of its own, and three locks over one variable is no lock at all: a
//! test in one module could point the variable at its own scratch directory
//! between another's write and another's read, and the read then found the file
//! it had just written missing. It happened once in a few hundred runs, which is
//! worse than never: a suite that fails on its own scheduling teaches the
//! reader to re-run it instead of reading it.
//!
//! So there is one lock, here, and every test that sets the variable holds it
//! from before the first write to after the last read -- a `Scratch` and its
//! guard taken together, in that order, so the directory is removed before the
//! lock is released.

use std::sync::{Mutex, MutexGuard};

/// The lock itself: it guards no data, only the right to be the one test moving
/// the variable.
static LOCK: Mutex<()> = Mutex::new(());

/// The right to move `XDG_CONFIG_HOME`, for as long as the answer lives.
///
/// A test that panicked while holding it poisons the mutex, which is not a
/// reason for every other test in the crate to fail: the variable it guarded is
/// set and restored per test, so the lock is taken again regardless.
pub(crate) fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
