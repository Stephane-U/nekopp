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

//! What the poll does about a file that changed on disk.
//!
//! The two front-ends poll the same files once a second and had the same three
//! answers before the question existed: a clean buffer was read again, a dirty
//! one was flagged, a monitored one always took the file's side. The manual adds
//! a fourth decision on top -- `Update silently` -- and leaves the two
//! front-ends to ask it in their own way, so the *rule* is here and only the
//! asking is theirs. A terminal that adopted a change the window asks about
//! would be a second editor with a different idea of whose text wins.
//!
//! The rule never lets a silent answer throw work away. With `Update silently`
//! on and unsaved edits in the buffer, the file is flagged rather than read
//! again, whatever the setting's name suggests: a switch labelled "update" is
//! asked about a file that changed under a *saved* document, and a reader who
//! ticked it did not thereby promise to lose the paragraph they were writing.

use nn_core::DiskChange;

/// What the poll should do about one document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskAction {
    /// The file did not change, or there is no file to watch.
    Nothing,
    /// Read the file again and take its text.
    Adopt,
    /// Ask the reader which of the two texts is the one they meant.
    Ask,
    /// Keep the buffer and flag the file as changed underneath it.
    Flag,
}

/// What to do about a change that was just noticed.
///
/// `update_silently` is the preferences row; `monitoring` is the tab's own
/// `tail -f` flag, which outranks it: a file being watched is a file whose
/// newest bytes are the whole point, and a question asked once a second about a
/// log that is being appended to is a question nobody can answer.
pub fn action(change: DiskChange, update_silently: bool, monitoring: bool) -> DiskAction {
    match change {
        DiskChange::None => DiskAction::Nothing,
        // A watched file is tail -f: the newest bytes are the whole point, and a
        // question asked once a second about a log being appended to is a
        // question nobody can answer.
        _ if monitoring => DiskAction::Adopt,
        // A clean buffer has nothing to lose by taking the file's text, and
        // nothing to keep by refusing it: the two ways of answering end at the
        // same bytes, so only the switch decides whether it is worth a question.
        DiskChange::Reload => {
            if update_silently {
                DiskAction::Adopt
            } else {
                DiskAction::Ask
            }
        }
        // Unsaved edits: the one answer that destroys them is never taken without
        // being asked for.
        DiskChange::Conflict => {
            if update_silently {
                DiskAction::Flag
            } else {
                DiskAction::Ask
            }
        }
    }
}

/// The question the poll asks, with `%s` standing for the document's name.
///
/// One sentence for both front-ends for the reason [`crate::host::SAVE_CHANGES`]
/// is one sentence: a reader who has used both should not have to notice that
/// the terminal asks something else.
pub const RELOAD_QUESTION: &str = "%s changed on disk. Reload it?";

/// The answers to it, in the order a person expects.
///
/// `Keep` is first and therefore the one a stray Enter gives: reloading throws
/// away whatever the buffer holds, and the other answer -- looking again -- is
/// one keystroke away.
pub const RELOAD_ANSWERS: [&str; 2] = ["Keep", "Reload"];

/// Every label the question draws, for the translation coverage test.
pub fn prompt_labels() -> Vec<&'static str> {
    vec![RELOAD_QUESTION, RELOAD_ANSWERS[0], RELOAD_ANSWERS[1]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_update_reads_a_clean_buffer_and_flags_a_dirty_one() {
        assert_eq!(action(DiskChange::None, true, false), DiskAction::Nothing);
        assert_eq!(action(DiskChange::Reload, true, false), DiskAction::Adopt);
        // The switch does not authorise throwing unsaved work away.
        assert_eq!(action(DiskChange::Conflict, true, false), DiskAction::Flag);
    }

    #[test]
    fn the_switch_off_turns_both_answers_into_a_question() {
        assert_eq!(action(DiskChange::Reload, false, false), DiskAction::Ask);
        assert_eq!(action(DiskChange::Conflict, false, false), DiskAction::Ask);
        // Nothing changed is still nothing to ask about.
        assert_eq!(action(DiskChange::None, false, false), DiskAction::Nothing);
    }

    #[test]
    fn a_monitored_tab_takes_the_files_text_without_asking() {
        // `tail -f`: the newest bytes win, whatever the switch says.
        assert_eq!(action(DiskChange::Conflict, true, true), DiskAction::Adopt);
        assert_eq!(action(DiskChange::Conflict, false, true), DiskAction::Adopt);
        assert_eq!(
            action(DiskChange::Reload, false, true),
            DiskAction::Adopt
        );
    }

    #[test]
    fn the_question_and_its_answers_are_the_ones_both_front_ends_ask() {
        assert!(RELOAD_QUESTION.contains("%s"), "{RELOAD_QUESTION}");
        // Keep first, so a stray Enter cannot throw the buffer away.
        assert_eq!(RELOAD_ANSWERS[0], "Keep");
        assert_eq!(RELOAD_ANSWERS[1], "Reload");
    }
}
