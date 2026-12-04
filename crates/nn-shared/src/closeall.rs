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

//! The question a bulk close asks, and the four answers to it.
//!
//! `Close All` used to refuse outright while any tab had unsaved work: the bar
//! named the count and told the reader to save first. That is safe and it is not
//! what the manual describes. Notepad++ asks about each document in turn -- `Save
//! changes to notes.txt?` -- with `Yes`, `No`, `Cancel` and `Yes to All`, where
//! the first two are about *one* file and the set finishes or stops on the third
//! and fourth.
//!
//! The sequence is here rather than in either shell because the two would
//! otherwise answer "which document is being asked about" and "what was already
//! decided" twice. [`Pending`] holds the queue of dirty documents, the ones that
//! are to be written, and the ones whose changes are being dropped; a shell asks
//! [`Pending::answering`] for its question, hands the answer back through
//! [`Pending::answer`], and does what the [`Outcome`] says. Nothing in this file
//! writes a file or closes a tab: a document is written by the shell whose
//! `Editor` it is, and a close is the strip's business.
//!
//! `Cancel` stops the sequence where it stands: nothing more is asked and
//! nothing is closed. The answers already given stay in [`Pending::saving`], but
//! a shell writes them only once the last question has an answer -- so a `Cancel`
//! closes nothing and writes nothing, and every document stands as it was. An
//! unnamed buffer cannot be written at all, so `Yes` for one is
//! [`Outcome::NeedsName`]: the shell names it, and the close is left for the
//! reader to run again.

use crate::host::{SAVE_CHANGES, SAVE_NEW_FILE};

/// The four answers, left to right in the box.
///
/// `Yes` and `No` are about the document the question names, which is why the
/// wording is the manual's rather than `Save` and `Don't Save`: two answers
/// about one file and two about the set read badly in a different register.
pub const ANSWERS: [&str; 4] = ["Yes", "No", "Cancel", "Yes to All"];

/// Which answer saves every document that is left to ask about.
pub const YES_TO_ALL: usize = 3;

/// What one answer means for the sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Ask about this document next.
    Ask(usize),
    /// Every question has an answer: write `save`, drop `discard`, then close
    /// every tab the strip is allowed to close.
    Close {
        /// The documents to write before anything is closed.
        save: Vec<usize>,
        /// The documents whose changes are dropped, by the reader's own answer.
        discard: Vec<usize>,
    },
    /// `Yes` for a document with no name, which cannot be written until it has
    /// one. The close stops here.
    NeedsName,
    /// `Cancel`: nothing more is asked and nothing more is closed.
    Stop,
}

/// The questions still to ask, and the two decisions taken so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// The documents to ask about, in the order the strip holds them.
    queue: Vec<usize>,
    /// The one being asked about now.
    at: usize,
    /// The documents answered `Yes` (or covered by `Yes to All`).
    save: Vec<usize>,
    /// The documents answered `No`.
    discard: Vec<usize>,
}

impl Pending {
    /// A sequence that asks about `dirty`, in that order.
    ///
    /// `None` when nothing is dirty: there is no question to ask and the close
    /// is a plain one.
    pub fn new(dirty: Vec<usize>) -> Option<Self> {
        if dirty.is_empty() {
            return None;
        }
        Some(Pending {
            queue: dirty,
            at: 0,
            save: Vec::new(),
            discard: Vec::new(),
        })
    }

    /// The document the question is about.
    pub fn asking(&self) -> Option<usize> {
        self.queue.get(self.at).copied()
    }

    /// How many questions are left, the one being asked included.
    pub fn remaining(&self) -> usize {
        self.queue.len().saturating_sub(self.at)
    }

    /// The documents that will be written when the sequence finishes.
    pub fn saving(&self) -> &[usize] {
        &self.save
    }

    /// The documents whose changes are being dropped.
    pub fn dropping(&self) -> &[usize] {
        &self.discard
    }

    /// Reads one answer, given whether the document it is about has a name.
    ///
    /// `named == false` matters only for `Yes`: there is nowhere to write the
    /// buffer, so the sequence stops and the shell asks for a name.
    pub fn answer(&mut self, index: usize, named: bool) -> Outcome {
        let Some(tab) = self.asking() else {
            return Outcome::Close {
                save: self.save.clone(),
                discard: self.discard.clone(),
            };
        };
        match index {
            // `Yes`: this one is written, then the next question.
            0 => {
                if !named {
                    return Outcome::NeedsName;
                }
                self.save.push(tab);
            }
            // `No`: this one goes without being written.
            1 => self.discard.push(tab),
            // `Cancel`: stop, keeping what was already decided.
            2 => return Outcome::Stop,
            // `Yes to All`: every one that is left, this one included.
            YES_TO_ALL => {
                if !named {
                    return Outcome::NeedsName;
                }
                self.save.extend(self.queue[self.at..].iter().copied());
                self.at = self.queue.len();
                return Outcome::Close {
                    save: self.save.clone(),
                    discard: self.discard.clone(),
                };
            }
            // An answer the box has no button for, which cannot happen: it is
            // read as the safe one.
            _ => return Outcome::Stop,
        }
        self.at += 1;
        match self.asking() {
            Some(next) => Outcome::Ask(next),
            None => Outcome::Close {
                save: self.save.clone(),
                discard: self.discard.clone(),
            },
        }
    }
}

/// The sentence a question about a document is asked with.
///
/// `name` is the document's file name; `None` for a buffer that has never been
/// saved, which has no name to put in the sentence and gets the other one.
pub fn question_key(name: Option<&str>) -> &'static str {
    if name.is_some() {
        SAVE_CHANGES
    } else {
        SAVE_NEW_FILE
    }
}

/// Every label this question can draw, for the translation coverage test.
pub fn labels() -> Vec<&'static str> {
    let mut labels = vec![SAVE_CHANGES, SAVE_NEW_FILE];
    labels.extend(ANSWERS);
    labels
}

/// What the bar says when the sequence was stopped by `Cancel`.
pub fn cancelled() -> &'static str {
    "Close All cancelled"
}

/// What the bar says when `Yes` met a document with no name.
pub fn needs_name() -> &'static str {
    "The untitled document has no name yet: save it first"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending() -> Pending {
        Pending::new(vec![1, 4, 7]).expect("three documents to ask about")
    }

    #[test]
    fn the_first_question_is_the_first_document_in_the_strip() {
        let asked = pending();
        assert_eq!(asked.asking(), Some(1));
        assert_eq!(asked.remaining(), 3);
        assert!(asked.saving().is_empty());
        assert!(asked.dropping().is_empty());
        assert_eq!(Pending::new(Vec::new()), None, "nothing to ask about");
    }

    #[test]
    fn yes_writes_one_and_asks_about_the_next() {
        let mut asked = pending();
        assert_eq!(asked.answer(0, true), Outcome::Ask(4));
        assert_eq!(asked.saving(), [1]);
        assert_eq!(asked.dropping(), &[] as &[usize]);
        assert_eq!(asked.asking(), Some(4));
        assert_eq!(asked.remaining(), 2);
    }

    #[test]
    fn no_drops_one_and_carries_on() {
        let mut asked = pending();
        assert_eq!(asked.answer(1, true), Outcome::Ask(4));
        assert_eq!(asked.dropping(), [1]);
        assert!(asked.saving().is_empty());
    }

    #[test]
    fn cancel_stops_the_sequence_and_keeps_the_answers_given() {
        let mut asked = pending();
        assert_eq!(asked.answer(0, true), Outcome::Ask(4));
        assert_eq!(asked.answer(2, true), Outcome::Stop);
        // The first answer stands as an answer: the shell still holds it, and it
        // is written when the close finally runs. Stopping is about the rest.
        assert_eq!(asked.saving(), [1]);
        assert_eq!(asked.dropping(), &[] as &[usize]);
    }

    #[test]
    fn yes_to_all_covers_the_two_that_were_not_asked_yet() {
        let mut asked = pending();
        assert_eq!(asked.answer(0, true), Outcome::Ask(4));
        assert_eq!(
            asked.answer(YES_TO_ALL, true),
            Outcome::Close {
                save: vec![1, 4, 7],
                discard: vec![],
            }
        );
        assert_eq!(asked.saving(), [1, 4, 7]);
        assert_eq!(asked.remaining(), 0);
    }

    #[test]
    fn the_last_answer_finishes_the_sequence() {
        let mut asked = pending();
        asked.answer(1, true);
        asked.answer(0, true);
        assert_eq!(
            asked.answer(1, true),
            Outcome::Close {
                save: vec![4],
                discard: vec![1, 7],
            }
        );
    }

    #[test]
    fn yes_for_a_document_with_no_name_stops_and_asks_for_one() {
        let mut asked = pending();
        assert_eq!(asked.answer(0, false), Outcome::NeedsName);
        // Nothing was decided: the question is still the same one.
        assert_eq!(asked.asking(), Some(1));
        assert!(asked.saving().is_empty());
        // And the same for the answer that covers the rest.
        assert_eq!(asked.answer(YES_TO_ALL, false), Outcome::NeedsName);
        assert_eq!(asked.asking(), Some(1));
        // `No` is still available for it: a nameless buffer can be dropped.
        assert_eq!(asked.answer(1, false), Outcome::Ask(4));
        assert_eq!(asked.dropping(), [1]);
    }

    #[test]
    fn the_sentence_is_chosen_by_whether_the_document_has_a_name() {
        assert_eq!(question_key(Some("notes.txt")), SAVE_CHANGES);
        assert_eq!(question_key(None), SAVE_NEW_FILE);
        // Both are in the list the translation test walks.
        let labels = labels();
        assert!(labels.contains(&SAVE_CHANGES));
        assert!(labels.contains(&SAVE_NEW_FILE));
        assert!(labels.contains(&"Yes to All"));
    }
}
