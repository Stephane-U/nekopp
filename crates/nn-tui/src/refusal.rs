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

//! The rows a terminal cannot carry, and the sentence that says why.
//!
//! A row the terminal has not converted yet answers `not in the terminal yet`,
//! and that is the truth about it: the command exists in this program and the
//! conversion is the work. A handful of rows are not like that. They name a
//! thing a cell grid does not have -- a window frame to keep on top, a font of
//! its own, a column beside the text for a map of it, five highlight styles, a
//! page -- and "yet" would be a promise nobody can keep. Those get a sentence of
//! their own instead, so a reader can tell a refusal from a debt.
//!
//! The table is the terminal's, not the shared tree's, because it is a fact
//! about this front-end: the window answers every one of these rows.

use nn_shared::action::Action;
use nn_shared::motions::Step;

/// Why the five motions that move the view rather than the caret are the
/// window's, or `None` for the six that move the caret and work here.
///
/// The terminal recomputes its view from the caret on every frame, which is what
/// keeps the caret on the screen without anyone asking. A row that scrolls the
/// view on its own therefore has nothing to move: the next frame puts the
/// topmost line back where the caret is. Page Up and Page Down are the two rows
/// a cell grid has for the same purpose, and they move the caret a screenful
/// because that is what scrolling means here.
pub fn why_motion(step: Step) -> Option<&'static str> {
    if step.scrolls() {
        Some("the view follows the caret here: Page Up and Page Down are the rows")
    } else {
        None
    }
}

/// Why the terminal cannot run `action`, or `None` when the row is one it has
/// simply not converted yet.
///
/// One sentence per kind rather than per row: the four rows of the frame are one
/// fact about a program that draws inside somebody else's window, and the nine
/// style rows are one fact about a cell carrying one tone.
pub fn why(action: Action) -> Option<&'static str> {
    match action {
        // The window is the terminal's: its border, its size, its title bar and
        // whether it is on top belong to the program that owns the screen.
        Action::AlwaysOnTop | Action::FullScreen => {
            Some("the terminal owns the window's frame")
        }
        Action::PostIt => Some("a terminal opens one window, not two"),
        // A long line is cut at the right edge with a mark rather than scrolled
        // sideways, so there is no horizontal position for two panes to share.
        // The vertical half of the pair is a setting here, because a screen of
        // lines is a thing a cell grid does have.
        Action::SyncScrollH => Some("a cell grid cuts a long line rather than scrolling it"),
        // A right-click menu is a thing a pointer opens over the text. A
        // terminal's keys are the whole of its input, so the file that arranges
        // that menu would be a file nothing here could read back.
        Action::EditContextMenu => Some("a terminal has no right-click menu to arrange"),
        // The terminal's panels are rows in a fixed frame: there are no edges to
        // move them between, and no second place for one to stand.
        Action::DockCycle(_) => Some("a terminal's panels are rows, not edges to dock"),
        // The toolbar is the one piece of furniture the terminal gave up for
        // good: an icon is a picture, and a cell holds a character.
        Action::ToggleToolbar => Some("there is no icon bar in a cell grid"),
        // A map of the document is a second column of text drawn beside the
        // first, at a size of its own. Two columns of cells would be two
        // documents, and there is no room beside a terminal's.
        Action::ToggleMinimap | Action::DocumentMap => {
            Some("no column beside the text for a map of it")
        }
        // The size of a character is the terminal's to choose, and this program
        // writes cells into whatever size it was handed.
        Action::ZoomIn | Action::ZoomOut | Action::ZoomReset | Action::ZoomSync => {
            Some("the terminal decides how large a character is")
        }
        // Five highlight styles are five colours over the same text. A cell has
        // one tone for a match, which is why `Multi-select All` -- select every
        // occurrence and type over them -- is the row a reader wants here.
        Action::Mark
        | Action::MarkAll
        | Action::StyleAll(_)
        | Action::StyleOne(_)
        | Action::ClearStyle(_)
        | Action::ClearAllStyles
        | Action::JumpUp(_)
        | Action::JumpDown(_)
        | Action::CopyStyled(_) => {
            Some("one tone per match here: Multi-select All is the nearest row")
        }
        // A page is a rectangle of paper with margins, and a terminal has a
        // screen of cells with none.
        Action::Print | Action::PrintNow => Some("printing is the window's"),
        // The clipboard is write-only here: `OSC 52` carries text out and a
        // terminal does not answer a question about what it holds, so the two
        // paste rows have nothing to read. The copy rows are not here: the
        // escape is base64 over bytes, so a binary copy works in a terminal.
        Action::PasteBinary => Some("a terminal writes its clipboard and cannot read it"),
        Action::PasteHtml => Some("a terminal's clipboard is written and never read"),
        // A cell grid has one direction. Where a right-to-left run starts is
        // the shaping of the terminal's own font, not a decision this program
        // can make for it.
        Action::TextDirectionRtl | Action::TextDirectionLtr => {
            Some("a cell grid draws one direction")
        }
        // The five motions of Scintilla's command list that move the view: the
        // reason is [`why_motion`]'s, because the row and the sentence are about
        // the same fact and the shell asks whichever one it holds.
        Action::LineScrollUp
        | Action::LineScrollDown
        | Action::StutteredPageUp
        | Action::StutteredPageDown
        | Action::VerticalCentreCaret => why_motion(match action {
            Action::LineScrollUp => Step::LineScrollUp,
            Action::LineScrollDown => Step::LineScrollDown,
            Action::StutteredPageUp => Step::StutteredPageUp,
            Action::StutteredPageDown => Step::StutteredPageDown,
            _ => Step::VerticalCentre,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_the_terminal_cannot_carry_has_a_sentence() {
        // One row per kind, with the fragment its sentence has to carry: the
        // table is read through `Action`s, so a row that stopped reaching this
        // function would fail here rather than answering "yet" again.
        let cases = [
            (Action::AlwaysOnTop, "frame"),
            (Action::FullScreen, "frame"),
            (Action::PostIt, "two"),
            (Action::ToggleToolbar, "icon bar"),
            (Action::ToggleMinimap, "column beside"),
            (Action::DocumentMap, "column beside"),
            (Action::ZoomIn, "character"),
            (Action::ZoomOut, "character"),
            (Action::ZoomReset, "character"),
            (Action::ZoomSync, "character"),
            (Action::Mark, "one tone"),
            (Action::MarkAll, "one tone"),
            (Action::StyleAll(0), "one tone"),
            (Action::StyleOne(0), "one tone"),
            (Action::ClearStyle(0), "one tone"),
            (Action::ClearAllStyles, "one tone"),
            (Action::JumpUp(None), "one tone"),
            (Action::JumpDown(Some(1)), "one tone"),
            (Action::CopyStyled(None), "one tone"),
            (Action::Print, "printing"),
            (Action::PrintNow, "printing"),
            (Action::PasteBinary, "cannot read"),
            (Action::PasteHtml, "never read"),
            (Action::TextDirectionRtl, "one direction"),
            (Action::TextDirectionLtr, "one direction"),
            (Action::LineScrollUp, "follows the caret"),
            (Action::LineScrollDown, "follows the caret"),
            (Action::StutteredPageUp, "Page Up"),
            (Action::StutteredPageDown, "Page Down"),
            (Action::VerticalCentreCaret, "follows the caret"),
        ];
        for (action, fragment) in cases {
            let why = why(action).unwrap_or_else(|| panic!("{action:?} has no sentence"));
            assert!(why.contains(fragment), "{action:?}: {why}");
        }
        // And a row that is merely waiting keeps saying so.
        for action in [
            Action::ClipboardHistory,
            Action::ColumnEditor,
            Action::UdlCollection,
            // The `.api` reader is a debt, not a refusal: a terminal can list
            // candidates as well as a window can.
            Action::CompletionFromFile,
            // The six motions that move the caret are the terminal's as much as
            // the window's: only the five that scroll the view are refused.
            Action::ParagraphUp,
            Action::ParagraphDown,
            Action::WordPartLeft,
            Action::WordPartRight,
            Action::LineTranspose,
            Action::FormFeed,
        ] {
            assert_eq!(why(action), None, "{action:?}");
        }
    }
}
