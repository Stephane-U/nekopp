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

//! The channel a command's output comes back on.
//!
//! A command is run the same way in both front-ends: a thread calls
//! `nn_core::run::capture`, and the shell that asked picks the answer up on its
//! next frame, because a compiler behind `sh -c` takes minutes and a frame that
//! waited would be a frame nobody can type in. The channel is here rather than
//! written twice, since there is nothing window-shaped or cell-shaped about a
//! thread and a queue -- and because the two copies had already drifted: the
//! terminal collected the output and the window threw it away.

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};

use nn_core::run::Output;

/// Commands in flight, and what came back.
pub struct Running {
    /// Handed to each thread, so an answer arrives while the shell sleeps.
    sender: Sender<(String, Output)>,
    /// Drained once per frame by the shell that started the command.
    answers: Receiver<(String, Output)>,
    /// How many commands have been started and not yet answered.
    outstanding: usize,
}

impl Running {
    pub fn new() -> Self {
        let (sender, answers) = std::sync::mpsc::channel();
        Self {
            sender,
            answers,
            outstanding: 0,
        }
    }

    /// Starts `command` in `directory` and returns at once.
    ///
    /// `label` is the command line as the menu shows it. The answer carries it
    /// back, because two commands can be in flight and the tab the output goes
    /// into is named after the one that printed it.
    pub fn start(&mut self, label: &str, command: &str, directory: Option<&Path>) {
        let sender = self.sender.clone();
        let label = label.to_string();
        let command = command.to_string();
        let directory = directory.map(Path::to_path_buf);
        self.outstanding += 1;
        std::thread::spawn(move || {
            // A shell that cannot be started is an answer, not a lost command:
            // the reader asked for output and is owed a sentence where it would
            // have been.
            let answer = nn_core::run::capture(&command, directory.as_deref())
                .unwrap_or_else(|error| Output {
                    code: None,
                    text: format!("the shell could not be started: {error}"),
                });
            let _ = sender.send((label, answer));
        });
    }

    /// Everything that finished since the last call, oldest first.
    pub fn finished(&mut self) -> Vec<(String, Output)> {
        let mut answers = Vec::new();
        while let Ok(answer) = self.answers.try_recv() {
            answers.push(answer);
        }
        self.outstanding = self.outstanding.saturating_sub(answers.len());
        answers
    }

    /// Whether a command is still out there.
    ///
    /// The shells shorten their frame while this is true, because an answer on a
    /// channel is not an event: an idle window that only wakes for the keyboard
    /// would show the output on the next keypress.
    pub fn busy(&self) -> bool {
        self.outstanding > 0
    }
}

impl Default for Running {
    fn default() -> Self {
        Self::new()
    }
}

/// How a command ended, in the words both front-ends use.
///
/// A shell killed by a signal exits with no status at all, which is not the same
/// thing as exiting with zero and must not be read as one.
pub fn ending(code: Option<i32>) -> String {
    match code {
        Some(0) => "exited 0".to_string(),
        Some(code) => format!("exited with {code}"),
        None => "was ended by a signal".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_end_is_named_three_ways() {
        assert_eq!(ending(Some(0)), "exited 0");
        assert_eq!(ending(Some(2)), "exited with 2");
        assert_eq!(ending(None), "was ended by a signal");
    }

    #[test]
    fn a_command_prints_its_output_and_the_channel_says_when_it_is_done() {
        let mut running = Running::new();
        assert!(!running.busy());
        running.start("printf", "printf hello", None);
        // Starting is not waiting: the call returns before the shell has.
        assert!(running.busy());
        let mut answers = Vec::new();
        for _ in 0..200 {
            answers = running.finished();
            if !answers.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (label, output) = answers.first().expect("an answer");
        assert_eq!(label, "printf");
        assert_eq!(output.text, "hello");
        assert_eq!(output.code, Some(0));
        assert!(!running.busy(), "the count follows the answers out");
    }

    #[test]
    fn a_command_in_a_directory_runs_there() {
        let dir = std::env::temp_dir().join(format!("npp-runlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let mut running = Running::new();
        // `-P` rather than the bare builtin: the logical path comes from `PWD`,
        // which this process's own directory would have set, and what is under
        // test is where the command actually ran.
        running.start("pwd", "pwd -P", Some(&dir));
        let mut answers = Vec::new();
        for _ in 0..200 {
            answers = running.finished();
            if !answers.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (_, output) = answers.first().expect("an answer");
        // `pwd` prints the folder it stands in, which is the document's own: a
        // relative path in a command has to mean what the tab shows.
        assert_eq!(
            output.text.trim(),
            std::fs::canonicalize(&dir)
                .expect("the folder")
                .display()
                .to_string()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
