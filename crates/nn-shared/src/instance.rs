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

//! Whether a launch hands its files to a window that is already up.
//!
//! Three things want a say, and only the first is the process's own business.
//! `-n` is the reader overriding everything, which is why it is asked first: a
//! switch typed on the command line is an instruction, not a preference. The
//! `Multi-Instance` row is the standing answer, and the third is the shape of
//! the launch -- whether it opens a session, which
//! [`crate::settings::MultiInstance::Session`] treats as a sitting of its own
//! rather than a file.
//!
//! The decision is here rather than in either shell because both launch the same
//! way, and because a preference that one front-end honours and the other
//! ignores is the drift this crate exists to prevent. A terminal has no bus to
//! hand anything over on, so [`Decision::HandOver`] there is [`Decision::Own`]
//! with the same wording -- the shell asks this question and starts its own
//! process either way.

use crate::settings::MultiInstance;

/// What a launch should do with the files on its command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Give them to the editor that is already running and exit.
    HandOver,
    /// Open a window of this process's own, whatever is running.
    Own,
}

/// The facts about a launch the decision reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Launch {
    /// `-n`/`--new-instance`: the reader asked for a separate process.
    pub force_new: bool,
    /// Whether the command line names a file that opens as a session.
    ///
    /// Asked of the session extension and of the file's first line rather than
    /// here: what a session file *is* belongs to
    /// [`crate::filekind::is_session_file`] and to
    /// [`crate::session::Session::parse`], and this only reads the answer.
    pub opens_session: bool,
}

impl Launch {
    /// A launch with nothing in particular about it.
    pub fn new() -> Self {
        Self::default()
    }

    /// A launch that was told to start on its own.
    pub fn forced(mut self) -> Self {
        self.force_new = true;
        self
    }

    /// A launch whose command line opens a session.
    pub fn opening_a_session(mut self) -> Self {
        self.opens_session = true;
        self
    }
}

/// What this launch should do, given the `Multi-Instance` row.
///
/// `-n` wins over the row because a switch is one launch's instruction and the
/// row is every launch's default. After it, `Always` opens a window for every
/// launch, `Session` for the launches that open a session, and `Mono` -- the
/// default -- hands everything over.
pub fn decide(mode: MultiInstance, launch: Launch) -> Decision {
    if launch.force_new {
        return Decision::Own;
    }
    match mode {
        MultiInstance::Mono => Decision::HandOver,
        MultiInstance::Always => Decision::Own,
        MultiInstance::Session => {
            if launch.opens_session {
                Decision::Own
            } else {
                Decision::HandOver
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_reads_a_plain_launch_as_a_hand_over() {
        assert_eq!(
            decide(MultiInstance::Mono, Launch::new()),
            Decision::HandOver
        );
        assert_eq!(
            decide(MultiInstance::Mono, Launch::new().opening_a_session()),
            Decision::HandOver,
            "a session joins the window that is up, which is Notepad++'s default \
             and what this build did before the row"
        );
    }

    #[test]
    fn always_opens_a_window_for_every_launch() {
        assert_eq!(
            decide(MultiInstance::Always, Launch::new()),
            Decision::Own
        );
        assert_eq!(
            decide(MultiInstance::Always, Launch::new().opening_a_session()),
            Decision::Own
        );
    }

    #[test]
    fn a_session_opens_its_own_window_and_a_file_still_hands_over() {
        assert_eq!(
            decide(MultiInstance::Session, Launch::new()),
            Decision::HandOver,
            "a plain file is still a hand-over"
        );
        assert_eq!(
            decide(MultiInstance::Session, Launch::new().opening_a_session()),
            Decision::Own
        );
    }

    #[test]
    fn the_switch_beats_the_row() {
        // `-n` is an instruction for one launch, so no standing answer may
        // overrule it -- including the one that already means "own window",
        // which has to give the same answer rather than a different one.
        for mode in MultiInstance::ALL {
            assert_eq!(
                decide(mode, Launch::new().forced()),
                Decision::Own,
                "{mode:?}"
            );
            assert_eq!(
                decide(mode, Launch::new().forced().opening_a_session()),
                Decision::Own,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn every_mode_answers_something() {
        // A `MultiInstance` added later has to decide, and this is the test that
        // fails until it does.
        for mode in MultiInstance::ALL {
            for launch in [
                Launch::new(),
                Launch::new().forced(),
                Launch::new().opening_a_session(),
                Launch::new().forced().opening_a_session(),
            ] {
                let _ = decide(mode, launch);
            }
        }
    }
}
