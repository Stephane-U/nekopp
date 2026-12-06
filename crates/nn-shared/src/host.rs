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

//! The one place a command becomes an operation.
//!
//! Both front-ends draw the same two hundred and forty-two commands, from the same
//! tree in [`crate::menu`], with the same labels and the same shortcuts. Each of
//! them also has to *answer* a press the same way: `Save` writes the document,
//! `NextTab` puts the next one in front, `Exit` asks before it drops unsaved work.
//! The drawing cannot be shared -- one writes pixels through a GPU, the other cells
//! through a terminal -- but the answer can be, and until it is, two matches have to
//! be kept in step by hand. That is the drift this module exists to end.
//!
//! [`Host`] is what a front-end has to be able to do for the commands here to run,
//! and [`run`] is the match. It covers the document commands first -- the ones that
//! open, save, close and walk between documents -- because both front-ends have had
//! all twelve for a long time, and because those are the ones where the two drifting
//! apart costs a user work rather than a moment's surprise. The view follows: how
//! the text area is laid out, and how it is cut into two panes. The search group
//! after that: the find bar and its replacement side, a step in either direction,
//! and the list of what a search of a folder found. Then the panels -- the
//! function list, and the folder the files are read from -- and the completion
//! box, whose four kinds are already one enum in [`crate::completion`]. The
//! recorder follows, with its three ways of finishing a recording begun, the
//! bookmarks -- the one group whose state is the document's, not the shell's -- what
//! the settings menu opens: the two dialogs, the page, and the plugins -- the line
//! commands, which are the ones both shells answer with an [`Editor`] call -- and the
//! editing vocabulary, which is `nn_core::ops`' table with a shell's hand on it.
//!
//! What is left is each shell's own: the dialogs one of them has and the other has
//! not, the toolbar, the menu bar, the window. Those arrive at [`Host::own`], by
//! name and one at a time, which is the one thing a shell is told about a command it
//! has to answer itself. So [`run`] names every command in the enum, the ones that
//! only travel to `own` included: a command added to the enum does not compile until
//! someone has said here whether the table runs it or each shell answers it, and
//! that decision now lives in one file rather than in two matches that have to be
//! kept in step.

use std::path::Path;

use nn_core::eol::EolMode;
use nn_core::encoding::Encoding;

use crate::action::{Action, WindowSort};
use crate::completion::CompletionMode;
use crate::motions::Step;
use crate::tabcolour::TabColour;

/// What a front-end has to be able to do, as the commands here ask for it.
///
/// Every method is an *operation* rather than a command, and deliberately: two
/// commands may end up at one operation later (`Reopen with Encoding` and `Reload`
/// both read a file again), and one command may need more than a method here. What
/// a method may not be is a way of drawing: a name in this trait is a thing that
/// happens to the editor, not a thing that appears on a screen.
pub trait Host {
    /// Opens an empty document in a new tab and puts it in front.
    fn new_document(&mut self);

    /// Asks the person for a file and opens it.
    fn open_document(&mut self);

    /// Writes the document in front back to its file, and asks where when it has
    /// never been saved.
    fn save_document(&mut self);

    /// Writes the document in front to the file the person names.
    fn save_document_as(&mut self);

    /// Closes the document in front, asking about unsaved changes first.
    fn close_document(&mut self);

    /// Closes every document, asking once about all of the unsaved ones.
    fn close_all_documents(&mut self);

    /// Writes every document that has a file, and says how many it wrote.
    ///
    /// The ones with no path are skipped rather than asked about: there is no
    /// name to write to, and a bulk save that stopped at the first nameless
    /// buffer would leave the rest unsaved.
    fn save_all(&mut self);

    /// Pins the document in front, or unpins it, and says which.
    ///
    /// A pin moves the tab to the front of the strip, after the ones already
    /// pinned, so a run of them keeps the order they were pinned in. What it
    /// promises is that no bulk close takes the tab.
    fn pin_tab(&mut self);

    /// Closes every tab `keep` does not name, refusing while one of them has
    /// unsaved changes.
    fn close_tabs(&mut self, keep: KeepTabs);

    /// Reads the document in front from its file again.
    fn reload_document(&mut self);

    /// Puts the next document in front, wrapping round at the end.
    fn next_document(&mut self);

    /// The same, the other way.
    fn previous_document(&mut self);

    /// Opens the `index`th entry of the recent list, counting from zero.
    ///
    /// An index that is not in the list is not an error: the list can be cleared
    /// between a menu being built and a row being chosen, and a row that opened
    /// nothing is honest about a list that has moved on.
    fn open_recent(&mut self, index: usize);

    /// Empties the recent list.
    fn clear_recent(&mut self);

    /// Opens the newest recent file that no tab holds.
    ///
    /// The list is newest first, so this walks it and takes the first path no tab
    /// has. Reopening one that is already in front would be a row that did
    /// nothing, which is the one thing a menu row must not do.
    fn restore_recent(&mut self);

    /// Opens every recent file that no tab holds.
    fn open_all_recent(&mut self);

    /// Wraps long lines, or stops wrapping them, and remembers the choice.
    fn toggle_wrap(&mut self);

    /// Splits the text area in two along `split`, or turns an existing split to
    /// it without losing the documents in the panes.
    fn split_pane(&mut self, split: Split);

    /// Puts the two panes back into one.
    fn unsplit_pane(&mut self);

    /// Turns the split a quarter turn, keeping the divider where it stands.
    fn rotate_split(&mut self);

    /// Moves the document in front to the other pane.
    fn move_to_other_pane(&mut self);

    /// Puts a second view on the document in front in the other pane, at the
    /// same caret.
    ///
    /// A copy of the document that joins the source's group, not a second
    /// pointer to it: both shells keep one `Document` per tab, and the group is
    /// what makes the two tabs one file -- see `nn_shared::group`.
    fn clone_to_other_pane(&mut self);

    /// Puts the keyboard on the other pane.
    fn focus_other_pane(&mut self);

    /// Shows the find bar, with the pattern it last held, ready to type in.
    fn open_find(&mut self);

    /// Shows the find bar on its replacement side.
    fn open_replace(&mut self);

    /// Puts the caret on the bracket that balances the one it is beside.
    fn goto_brace(&mut self);

    /// Selects the text between the bracket the caret is beside and its
    /// partner, without the brackets themselves.
    fn select_between_braces(&mut self);

    /// Marks where a selection starts, or completes one from the mark to the
    /// caret.
    ///
    /// Two runs of one command rather than a drag, which is what it is for: a
    /// keyboard has no drag, and a selection that spans more than a screen is
    /// the one a reader cannot make with the arrows alone.
    fn begin_end_select(&mut self);

    /// Puts the caret on the next match after it, wrapping at the end.
    fn find_next(&mut self);

    /// The same, the other way.
    fn find_previous(&mut self);

    /// Asks for a pattern and a folder, and searches the files in it.
    fn find_in_files(&mut self);

    /// Asks for a query line and replaces in every file it names.
    ///
    /// The line is the search's own, with the replacement after `=>`:
    /// `needle => pin in ~/src filters *.rs`. It is asked for rather than taken
    /// from the find bar because a replace that writes to disk is not something a
    /// half-typed search field should be able to start.
    fn replace_in_files(&mut self);

    /// Shows, or puts away, the list of what a folder search found.
    fn show_search_results(&mut self);

    /// Opens the next result of that list.
    fn next_result(&mut self);

    /// The same, the other way.
    fn previous_result(&mut self);

    /// Copies the row of that list the reader is standing on.
    fn copy_result(&mut self);

    /// Copies the whole list, grouped by file.
    fn copy_all_results(&mut self);

    /// Asks for a pattern and narrows the list to the rows that also match it.
    fn find_in_results(&mut self);

    /// Opens the row's document with its match selected, ready to be replaced.
    fn replace_result(&mut self);

    /// Shows, or puts away, the list of the functions in the document in front.
    fn toggle_function_list(&mut self);

    /// Shows, or puts away, the tree of the folder the document in front is in.
    fn toggle_folder_workspace(&mut self);

    /// Asks the person for a folder, and opens it beside the documents.
    fn open_folder_as_workspace(&mut self);

    /// Opens the completion list in `mode`, or moves it to `mode` if it is up.
    fn open_completion(&mut self, mode: CompletionMode);

    /// Shows the names of the call's parameters, or puts the hint away.
    fn toggle_parameter_hint(&mut self);

    /// Lights the parameter after the one that is lit.
    fn next_parameter(&mut self);

    /// The same, the other way.
    fn previous_parameter(&mut self);

    /// Starts recording the keys the person presses, or stops if it is already
    /// recording.
    fn toggle_recording(&mut self);

    /// Stops the recorder, saying how many steps it caught.
    fn stop_recording(&mut self);

    /// Plays the recorded keys against the document in front.
    fn play_macro(&mut self);

    /// Asks how many times to play the recorded keys, then plays them that many
    /// times. The number the box opens with is the shell's own.
    fn ask_macro_repeat(&mut self);

    /// Marks the line the caret is on, or unmarks it.
    fn toggle_bookmark(&mut self);

    /// Puts the caret on the next marked line, wrapping at the end.
    fn next_bookmark(&mut self);

    /// The same, the other way.
    fn previous_bookmark(&mut self);

    /// Unmarks every line of the document in front.
    fn clear_bookmarks(&mut self);

    /// Runs one of the six rows that work on the lines carrying a bookmark.
    ///
    /// What each row does to the document is [`crate::marks`]'s to say -- where a
    /// removed line ends, which rows a paste lands on -- and each shell keeps
    /// only the part it alone can do: the window its clipboard and its repaint,
    /// the terminal `OSC 52` and the sentence on the bar.
    fn bookmark_lines(&mut self, command: crate::marks::Lines);

    /// Collapses every block that can be collapsed.
    fn fold_all(&mut self);

    /// Expands every collapsed block.
    fn unfold_all(&mut self);

    /// Collapses the block that starts on the caret's line, or expands it if it
    /// is already collapsed.
    fn toggle_fold(&mut self);

    /// Collapses, or expands, every block at the depth the caret's line sits at.
    ///
    /// `fold` rather than two names: the pair differ only in which way they turn,
    /// and one body with a flag cannot get one of them backwards. Notepad++ calls
    /// this "Fold Current Level", which is about the level, not about the caret's
    /// own block: it collapses every sibling at once without counting from the
    /// top.
    fn fold_current_level(&mut self, fold: bool);

    /// Collapses, or expands, every block at `level` or deeper.
    ///
    /// "Fold Level n" means "show me the outline down to n", so a block at depth
    /// `level` stays open and what is nested inside it closes.
    fn fold_to_level(&mut self, level: u16, fold: bool);

    /// Collapses every foldable block the selection touches, and says how many.
    ///
    /// Notepad++ hides exactly the selected lines. This build's fold runs from a
    /// header to the end of its block, so the equivalent that can be undone is to
    /// collapse the blocks the selection covers.
    fn hide_lines(&mut self);

    /// Opens the preference dialog, on the page it was last left on.
    fn open_preferences(&mut self);

    /// Opens the style configurator, on the language it was last left on.
    fn open_styles(&mut self);

    /// Starts the animated page behind the text, or stops it.
    fn toggle_playground(&mut self);

    /// Opens the list of plugins, with the one to run or the one to add.
    fn open_plugin_manager(&mut self);

    /// Reads the plugin directory again and says what is there now.
    fn reload_plugins(&mut self);

    /// Runs the `command`th command of the `plugin`th plugin.
    fn run_plugin(&mut self, plugin: usize, command: usize);

    /// Takes back the last change.
    fn undo(&mut self);

    /// Puts it back.
    fn redo(&mut self);

    /// Selects the whole document.
    fn select_all(&mut self);

    /// Selects the line the caret is on.
    fn select_line(&mut self);

    /// Copies the selected lines below themselves, putting the caret on the copy.
    fn duplicate_line(&mut self);

    /// Moves the selected lines up one, or the caret's line when it has no
    /// selection.
    fn move_line_up(&mut self);

    /// The same, down.
    fn move_line_down(&mut self);

    /// Deletes the selected lines, or the caret's line when it has no selection.
    fn delete_line(&mut self);

    /// Asks for a line number and puts the caret on that line.
    fn go_to_line(&mut self);

    /// Runs one of the editing commands that are a function of the selected text:
    /// upper case, indent, sort, comment, and the rest of `nn_core::ops`.
    fn text_command(&mut self, action: Action);

    /// Runs one of Scintilla's motions: a paragraph, a word part, a transposed
    /// line, a form feed, or one of the five that move the view.
    ///
    /// One method rather than eleven, because the arithmetic is
    /// [`crate::motions`]' and the only thing a shell adds is its own view: the
    /// four distances and the centre are answered where the scroll position
    /// lives, and the document half is the same call in both front-ends.
    fn motion(&mut self, step: Step);

    /// Marks the document in front read-only, or editable again, and says which.
    fn toggle_read_only(&mut self);

    /// Marks the document in front, or every document, read-only or editable.
    fn set_read_only(&mut self, scope: ReadScope, read_only: bool);

    /// Changes the line endings the document in front is written with.
    ///
    /// The text in memory is untouched -- it has no line endings of its own until
    /// it is written -- so this says what the next save will write rather than
    /// editing anything.
    fn set_eol(&mut self, eol: EolMode);

    /// Reads the document in front's bytes again as `encoding`.
    ///
    /// The file is not touched: the same bytes are read under a different
    /// assumption, which is the only way to recover a file whose encoding was
    /// guessed wrong. A buffer with unsaved edits is not re-read -- the edits
    /// would be lost -- so the encoding is only recorded for the next save.
    fn reinterpret(&mut self, encoding: Encoding);

    /// Re-encodes the document in front's text as `encoding`.
    ///
    /// The text is unchanged and the buffer becomes dirty, so the next save writes
    /// the same characters as different bytes. That is the difference between this
    /// and [`Host::reinterpret`], and it is the difference Notepad++ draws between
    /// the two halves of its Encoding menu.
    fn convert_encoding(&mut self, encoding: Encoding);

    /// Turns tail -f on for the document in front, or off again, and says which.
    fn toggle_monitoring(&mut self);

    /// Opens the Document List panel: the open documents as a grid with a header
    /// that sorts, docked rather than at the caret.
    ///
    /// The toolbar's button and `View > Document List` name this one.
    fn document_list(&mut self);

    /// Lists the open documents at the caret, and switches to the one chosen.
    ///
    /// `Window > Windows...` names this one: the same question asked where a
    /// reader who is looking at the text can answer it without a panel taking
    /// room. A terminal has no caret to hang a menu from, so it answers with the
    /// panel and the two rows are one there.
    fn windows_list(&mut self);

    /// Puts the document at `index` in front, where there is one.
    ///
    /// The operation behind a row of that list. An index past the end is not an
    /// error: a list is a snapshot, and a tab can be closed between the list
    /// being built and a row being chosen.
    fn focus_document(&mut self, index: usize);

    /// Puts the `at` tab in front.
    ///
    /// One operation for the twelve rows that name a tab -- the nine numbered
    /// ones, First Tab and Last Tab, and the row a pick from the document list
    /// runs -- because the three answers are one act with a different index, and
    /// a shell that spelled its own "last" would be a second idea of where the
    /// strip ends.
    fn goto_tab(&mut self, at: TabAt);

    /// Moves the document in front along the strip, keeping it in front.
    ///
    /// The four rows differ only in where the tab lands, and the landing place
    /// is the argument rather than four bodies that would each have to move one
    /// entry of a list without losing it.
    fn move_tab(&mut self, to: TabMove);

    /// Paints the document in front with `colour`, or clears its paint.
    ///
    /// The colour is a `TabColour` rather than the menu row's index, so the two
    /// shells cannot disagree about which row paints what: the choice is made
    /// where the rows are numbered, in [`crate::tabcolour`].
    fn colour_tab(&mut self, colour: TabColour);

    /// Reorders the strip by one of the Window menu's ten keys.
    ///
    /// The order itself is [`crate::windoworder`]'s; what a shell does here is
    /// read its own documents into the four facts a key needs, then move its
    /// tabs into the answer.
    fn sort_windows(&mut self, sort: WindowSort);

    /// Puts the tab that was in front before this one in front instead.
    fn recent_document(&mut self);

    /// Shows the About box: the version, the licence and the warranty notice.
    fn about(&mut self);

    /// Asks the release page whether a newer Neko++ has been published, and
    /// reports the answer in whatever dialog this front-end has.
    ///
    /// The check itself is [`crate::update`]'s; what a shell does here is open
    /// the box, put the answer in it, and -- when there is a newer AppImage --
    /// offer the install. A shell that could not reach the network answers with
    /// the reason rather than staying silent: a check that says nothing is
    /// indistinguishable from a check that found nothing.
    fn check_for_updates(&mut self);

    /// Runs a command the table leaves to the front-end: a dialog one of them
    /// opens, a panel it arranges, a view it changes, a setting only it has.
    ///
    /// Every command the table does not name arrives here and nowhere else, so a
    /// shell receives exactly what it has to answer itself. The terminal answers
    /// all of them with one sentence, because a terminal has no dialogs to open;
    /// the window with the arm of its own match that the name stands for.
    fn own(&mut self, action: Action);

    /// Leaves the program, writing and asking whatever this front-end has to.
    fn quit(&mut self);
}

/// How wide a read-only command reaches.
///
/// Named here for the same reason `Split` is: the four commands carry it, and a
/// shell that spelled its own scope would be a second idea of what "all" means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadScope {
    /// The document in front.
    Current,
    /// Every open document of this shell's.
    All,
}

/// Which tabs a bulk close leaves open.
///
/// Five rows differ only in the answer to "which ones stay", so they are one
/// operation with the answer as the argument. Five methods would be five bodies,
/// and four of them would have to repeat the two promises -- a pinned tab is
/// never taken, and a tab with unsaved changes stops the whole command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepTabs {
    /// The document in front, and only it.
    ActiveOnly,
    /// The document in front and every one to its right.
    FromActive,
    /// The document in front and every one to its left.
    UpToActive,
    /// The pinned ones.
    Pinned,
    /// The ones with unsaved changes.
    Dirty,
}

/// Which tab [`Host::goto_tab`] puts in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabAt {
    /// The tab at this index, counting from zero.
    ///
    /// An index past the end is not an error: a row is built against a strip
    /// that may have closed a tab since, and a shell that panicked there would
    /// die of a menu.
    Index(usize),
    /// The leftmost one.
    First,
    /// The rightmost one.
    Last,
}

/// Which way [`Host::move_tab`] moves the document in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabMove {
    /// To the front of the strip.
    Start,
    /// To the end of it.
    End,
    /// One place to the right.
    Forward,
    /// One place to the left.
    Backward,
}

/// What the bar says after the command that flips the document in front.
///
/// Two words rather than the sentence below, because that is what the window has
/// always said for this row: the toggle answers where the reader is looking, and
/// the scoped commands say which documents they reached.
pub fn read_only_toggled(read_only: bool) -> &'static str {
    if read_only {
        "Read only"
    } else {
        "Editable"
    }
}

/// What the bar says after `scope` was made read-only, or editable again.
pub fn read_only_set(scope: ReadScope, read_only: bool) -> &'static str {
    match (scope, read_only) {
        (ReadScope::Current, true) => "This document is read only",
        (ReadScope::Current, false) => "This document is editable",
        (ReadScope::All, true) => "All documents are read only",
        (ReadScope::All, false) => "All documents are editable",
    }
}

/// What the bar says after Hide Lines: how many blocks closed, or why none did.
///
/// A count rather than a list, because what is hidden is lines the reader can no
/// longer see: the number is the only thing the message can meaningfully report.
pub fn hidden_blocks(count: usize) -> String {
    if count == 0 {
        "Nothing on these lines can be hidden".to_string()
    } else {
        format!("Hid {count} block(s)")
    }
}

/// What the bar says after Fold or Unfold Current Level.
///
/// The level is in the sentence because the row is about a depth: "folded three
/// blocks" leaves the reader guessing which three.
pub fn folded_at_level(fold: bool, count: usize, level: u16) -> String {
    format!(
        "{} {count} block(s) at level {level}",
        if fold { "Folded" } else { "Unfolded" }
    )
}

/// What the bar says after Fold or Unfold to a level.
pub fn folded_to_level(fold: bool, level: u16) -> String {
    format!(
        "{} to level {level}",
        if fold { "Folded" } else { "Unfolded" }
    )
}

/// What the terminal says after a line-ending row.
///
/// The window says nothing: it has an indicator that changes. A terminal has one
/// too, in the same corner of the bar, and says the change as well because a menu
/// row that answered only by turning another cell into `CRLF` reads as a row that
/// did nothing.
pub fn eol_changed(eol: EolMode) -> &'static str {
    match eol {
        EolMode::Lf => "Unix line endings (LF)",
        EolMode::CrLf => "Windows line endings (CRLF)",
        EolMode::Cr => "Mac line endings (CR)",
    }
}

/// What the bar says when the file was read again under a different assumption.
pub fn reinterpreted(encoding: Encoding) -> String {
    format!("Reinterpreted as {}", encoding.name())
}

/// What the bar says when that read failed.
pub fn reinterpret_failed(reason: &str) -> String {
    format!("Could not re-read the file: {reason}")
}

/// What the bar says when an encoding was recorded rather than used: the buffer
/// has edits to keep, so the next save is what writes it.
pub fn encoding_pending(encoding: Encoding) -> String {
    format!("Encoding set to {} — save to write it", encoding.name())
}

/// What the bar says after the text was re-encoded.
pub fn encoding_converted(encoding: Encoding) -> String {
    format!("Converted to {} — save to write it", encoding.name())
}

/// What the bar says after Save All: how many files were written, and how many
/// were not.
///
/// The failure count is named only when there is one, because a sentence that
/// ended in `, 0 failed` on every save would be read as a warning.
pub fn saved_files(saved: usize, failed: usize) -> String {
    if failed > 0 {
        format!("Saved {saved} file(s), {failed} failed")
    } else {
        format!("Saved {saved} file(s)")
    }
}

/// What the bar says after a tab was pinned, or unpinned.
pub fn pin_state(pinned: bool, title: &str) -> String {
    format!("{} {title}", if pinned { "Pinned" } else { "Unpinned" })
}

/// What the bar says when a bulk close is stopped by unsaved work.
///
/// The count rather than the names, because the strip already shows which tabs
/// are dirty and a list of them would be a second strip.
pub fn unsaved_tabs(dirty: usize) -> String {
    format!("{dirty} unsaved tab(s) — save or close them first")
}

/// The question asked before a document with unsaved changes leaves the
/// window, with `%s` standing for the document's name.
pub const SAVE_CHANGES: &str = "Save changes to %s?";

/// The same question for a buffer that has no name yet: there is no name to
/// put in [`SAVE_CHANGES`], and asking about a file called `new` would be
/// asking about the word this program happens to draw in the tab strip.
pub const SAVE_NEW_FILE: &str = "Save this new file?";

/// The answers to the close question, in the order a person expects: the one
/// Enter takes, the one that throws the work away, and the way out.
///
/// The destructive answer is second and never first, because the chosen answer
/// is the one a stray Enter gives.
pub const CLOSE_ANSWERS: [&str; 3] = ["Save", "Don't Save", "Cancel"];

/// The question Save All asks when its preference is on.
pub const SAVE_ALL_QUESTION: &str = "Save all open files?";

/// The answers to it, in the manual's order: save, not this time, and save from
/// now on without asking -- the third turns the preference off.
pub const SAVE_ALL_ANSWERS: [&str; 3] = ["Yes", "No", "Always Yes"];

/// What a Save All answer means.
///
/// One question rather than a table of indices in two shells: the box is drawn
/// twice, but the third answer's job -- clearing the preference that asked --
/// is decided once, here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveAllAnswer {
    /// Write every open file.
    Save,
    /// Write nothing, and ask again next time.
    NotNow,
    /// Write every open file, and stop asking.
    Always,
}

/// The meaning of the answer at `index`, which is the box's left-to-right order.
pub fn save_all_answer(index: usize) -> SaveAllAnswer {
    match index {
        0 => SaveAllAnswer::Save,
        2 => SaveAllAnswer::Always,
        _ => SaveAllAnswer::NotNow,
    }
}

/// What the bar says when Save All was answered `No`.
pub fn save_all_declined() -> &'static str {
    "Save All cancelled"
}

/// What the bar says when the answer stopped the question being asked again.
pub fn save_all_stopped_asking() -> &'static str {
    "Save All will not ask again"
}

/// Every label the Save All question can draw, for the translation test.
pub fn save_all_prompt_labels() -> Vec<&'static str> {
    vec![
        SAVE_ALL_QUESTION,
        SAVE_ALL_ANSWERS[0],
        SAVE_ALL_ANSWERS[1],
        SAVE_ALL_ANSWERS[2],
    ]
}

/// Every label the close question can draw, for the translation coverage test.
pub fn close_prompt_labels() -> Vec<&'static str> {
    vec![
        SAVE_CHANGES,
        SAVE_NEW_FILE,
        CLOSE_ANSWERS[0],
        CLOSE_ANSWERS[1],
        CLOSE_ANSWERS[2],
    ]
}

/// What the bar says when the tab in front is pinned and was asked to close.
pub fn tab_pinned() -> &'static str {
    "This tab is pinned — unpin it to close it"
}

/// What the bar says when a row wanted a file and the tab has none.
pub fn no_file() -> &'static str {
    "This tab has no file"
}

/// What the bar says when a row wanted a folder and the tab has none.
pub fn no_folder() -> &'static str {
    "This tab has no folder"
}

/// What the bar says when the caret is not beside a bracket that has a partner.
///
/// Both shells say it, for both brace commands: a jump that went nowhere and a
/// selection that selected nothing are the same silence otherwise, and a
/// terminal reader has no other way to tell the key was received.
pub fn no_brace() -> &'static str {
    "No matching brace here"
}

/// What the bar says when the first end of a `Begin/End Select` is marked.
pub fn select_from_here() -> &'static str {
    "Select from here: move the caret, then run it again"
}

/// What the bar says after the document's path was put on the clipboard.
///
/// The window puts it on the system clipboard; the terminal can only ask the
/// terminal to, with `OSC 52`. One sentence either way, because what the row
/// promises is the same thing.
pub fn copied(path: &Path) -> String {
    copied_text(&path.display().to_string())
}

/// What the bar says after some text was put on the clipboard.
///
/// The text is named rather than counted, because the row that copies a name and
/// the row that copies a path both end here and the answer to "which one did it
/// copy" is the text itself.
pub fn copied_text(text: &str) -> String {
    format!("Copied {text}")
}

/// What the bar says after every open file went on the clipboard at once.
///
/// The noun is plural whatever the count, the way the window has always written it:
/// `file name(s)` is one string for both cases, and a reader who has seen it once
/// should not meet a second spelling.
pub fn copied_files(count: usize) -> String {
    format!("Copied {count} file name(s)")
}

/// What the bar says when every row that copies a path finds nothing to copy.
pub fn no_saved_files() -> &'static str {
    "No saved files are open"
}

/// What the bar says after a plugin file was copied into the plugin folder.
///
/// The count is every command the folder's plugins offer, which is what the
/// window has always counted: the point of the line is that the file is in and
/// the menu has grown, not an audit of one module.
pub fn imported_plugin(name: &str, commands: usize) -> String {
    format!("Imported {name}: {commands} command(s)")
}

/// What the bar says when the clipboard history is asked for and is empty.
///
/// The history is what this program copied, not what the system clipboard holds, so
/// a fresh session really has nothing to show: a popup or a box with no rows would
/// look like a broken command, and this says which one it is.
pub fn nothing_copied_yet() -> &'static str {
    "Nothing has been copied yet"
}

/// What the bar says after the desktop was handed a path to open.
pub fn opened(path: &Path) -> String {
    format!("Opened {}", path.display())
}

/// What the bar says when the desktop refused to open a folder.
pub fn cannot_open_folder(err: &dyn std::fmt::Display) -> String {
    format!("Cannot open folder: {err}")
}

/// What the bar says when the desktop refused to open a file.
pub fn cannot_open(err: &dyn std::fmt::Display) -> String {
    format!("Cannot open: {err}")
}

/// What the bar says after a page was handed to the desktop.
///
/// The window's answer to a Help row is the browser itself, which is why it says
/// nothing; a terminal's browser is another program on another screen, so the line
/// under the text names the address it asked for. That is the same reason
/// [`tab_colour`] exists.
pub fn opened_page(url: &str) -> String {
    format!("Opening {url}")
}

/// What the bar says when no browser could be started.
///
/// The window said this in three places and the terminal was about to say it in a
/// fourth, in slightly different words; the sentence is here so that a reader who
/// has seen it once has seen all of it.
pub fn cannot_open_browser(err: &dyn std::fmt::Display) -> String {
    format!("Could not open a browser: {err}")
}

/// What the bar says after the tab's colour was stepped to `colour`.
///
/// The window answers this row by painting the tab, which is its whole answer;
/// a terminal that changed a colour nothing draws yet would be a row that did
/// nothing, so it says which colour it landed on.
pub fn tab_colour(colour: crate::tabcolour::TabColour) -> String {
    format!("Tab colour: {}", colour.label())
}

/// What the bar says after every occurrence of the word was selected.
///
/// One wording for both shells, and `summary`'s rule for the noun rather than
/// the parenthesised `(s)` this sentence used to carry: the count is what the
/// reader is looking at, and a plural left for them to choose in the middle of
/// a sentence the program is saying is a decision nobody wanted.
pub fn occurrences_selected(count: usize) -> String {
    if count == 1 {
        "1 occurrence selected".to_string()
    } else {
        format!("{count} occurrences selected")
    }
}

/// What the bar says when one more occurrence was added as a caret.
pub fn occurrence_added() -> &'static str {
    "Added the next occurrence"
}

/// What the bar says when there was no occurrence left to add or skip.
pub fn no_further_occurrence() -> &'static str {
    "No further occurrence"
}

/// What the bar says when the caret was moved on to the next occurrence.
pub fn occurrence_skipped() -> &'static str {
    "Skipped to the next occurrence"
}

/// What the bar says when the last caret added to the set was dropped.
pub fn caret_dropped() -> &'static str {
    "Dropped the last caret"
}

/// What the bar says when a caret could not be dropped because only one is
/// left: a document with no caret has nowhere to type.
pub fn one_caret_left() -> &'static str {
    "Only one caret left"
}

/// What the bar says after tail -f was turned on or off for `title`.
///
/// The window has said this since it had the command, and the terminal says it
/// now: the file being watched is named, because the flag is per tab and the tab
/// in front is not always the one that was flipped.
pub fn monitoring_toggled(title: &str, on: bool) -> String {
    if on {
        format!("Monitoring {title} \u{2014} changes are reloaded as they happen")
    } else {
        format!("Stopped monitoring {title}")
    }
}

/// What the bar says once the files that changed on disk have been re-read.
///
/// "file(s)" rather than a counted noun, because that is the wording the window
/// has always used for this one message and it is not worth a second wording for
/// the terminal to disagree with.
pub fn disk_reloaded(count: usize) -> String {
    format!("Reloaded {count} file(s) changed on disk")
}

/// What the bar says when a file changed under a buffer with unsaved edits.
pub fn disk_conflicts(count: usize) -> String {
    format!("{count} file(s) changed on disk \u{2014} save or reload")
}

/// Which way a split cuts the text area.
///
/// Both front-ends drew this enum themselves, with these two names, before the
/// table needed it. It is named once here so that a command does not have to
/// carry either crate's idea of a pane, and each shell turns it into its own when
/// the pane is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Split {
    /// Two panes side by side, divided by a vertical line.
    Vertical,
    /// Two panes, one above the other.
    Horizontal,
}

/// The step a recording should keep for `action`, or `None` for a row it must
/// not hold.
///
/// The manual's list of what a recording keeps is not only the keys it types: a
/// menu command is in it, which is why `nn_core::Step` grew a `Command` arm. The
/// name is `Action::name`'s, the same vocabulary the settings file and the
/// `--call` API spell, so a macro saved today still names a row in a build whose
/// menu has moved, and `nn_core::Macro` never has to know what a row means.
///
/// Twelve rows are refused. Six are the recorder's own machinery, and a macro is
/// a list of things done to a document rather than a list of ways to start one: a
/// recorded `play_macro` would replay a recording inside the recording, which is
/// a recursion with no end the recording could name; `toggle_recording` and
/// `stop_recording` are the shell's hand on the recorder; and `play_saved_macro`,
/// `run_saved` and `run_macro_multiple` are the same recursion by another door.
///
/// The other six are [the rows a shell already writes as a step of its
/// own](STEP_ROWS). Both front-ends record an undo, a select-all, a delete and a
/// find-next where the editor is called, because those steps carry what the
/// command does not -- the pattern a Find Next looked for, which a replay has to
/// keep even if the bar has moved on since. A command step on top would put the
/// same edit in the recording twice, and a doubled undo is not a doubled undo: it
/// is a different document. Everything else is kept, a row that opens a box
/// included -- what a box does while a macro plays is the shell's answer, and
/// refusing the row here would be this table deciding what a command is worth.
pub fn recorded(action: Action) -> Option<nn_core::Step> {
    if matches!(
        action,
        Action::PlayMacro
            | Action::ToggleRecording
            | Action::StopRecording
            | Action::PlaySavedMacro(_)
            | Action::RunSaved(_)
            | Action::RunMacroMultiple
    ) || STEP_ROWS.contains(&action)
    {
        return None;
    }
    Some(nn_core::Step::Command(action.name().to_string()))
}

/// The six commands a shell writes down as a step of its own.
///
/// They are the editor calls the recorder covers where it is called rather than
/// where the menu is: `Undo` is `Step::Undo`, `SelectAll` is `Step::SelectAll`,
/// `Delete` is `Step::DeleteSelection`, `FindNext` and `FindPrev` are
/// `Step::Find` with the pattern in hand. See [`recorded`].
const STEP_ROWS: [Action; 6] = [
    Action::Undo,
    Action::Redo,
    Action::SelectAll,
    Action::Delete,
    Action::FindNext,
    Action::FindPrev,
];

/// Runs `action`: here when the table answers it, and through [`Host::own`]
/// when it does not.
///
/// Every `Action` is named in the match below, the ones that only travel to
/// `own` included, and that is the point of the shape. A command added to the
/// enum does not compile until someone says, in this one file, whether the table
/// runs it or each shell answers it for itself -- which is the decision that used
/// to live twice, once in each front-end's own match.
pub fn run(action: Action, host: &mut impl Host) {
    match action {
        Action::New => host.new_document(),
        Action::Open => host.open_document(),
        Action::Save => host.save_document(),
        Action::SaveAs => host.save_document_as(),
        Action::CloseTab => host.close_document(),
        Action::CloseAll => host.close_all_documents(),
        Action::SaveAll => host.save_all(),
        Action::PinTab => host.pin_tab(),
        Action::CloseOthers => host.close_tabs(KeepTabs::ActiveOnly),
        Action::CloseToLeft => host.close_tabs(KeepTabs::FromActive),
        Action::CloseToRight => host.close_tabs(KeepTabs::UpToActive),
        Action::CloseAllButPinned => host.close_tabs(KeepTabs::Pinned),
        Action::CloseAllUnchanged => host.close_tabs(KeepTabs::Dirty),
        Action::Reload => host.reload_document(),
        Action::ReadOnly => host.toggle_read_only(),
        Action::ReadOnlyCurrent => host.set_read_only(ReadScope::Current, true),
        Action::ReadOnlyAll => host.set_read_only(ReadScope::All, true),
        Action::ClearReadOnlyAll => host.set_read_only(ReadScope::All, false),
        Action::EolWindows => host.set_eol(EolMode::CrLf),
        Action::EolUnix => host.set_eol(EolMode::Lf),
        Action::EolMac => host.set_eol(EolMode::Cr),
        Action::EncodingSet(encoding) => host.reinterpret(encoding),
        Action::EncodingConvert(encoding) => host.convert_encoding(encoding),
        Action::Monitoring => host.toggle_monitoring(),
        Action::DocumentList => host.document_list(),
        Action::WindowsList => host.windows_list(),
        Action::FocusTab(index) => host.focus_document(index),
        Action::GotoTab(index) => host.goto_tab(TabAt::Index(index)),
        Action::FirstTab => host.goto_tab(TabAt::First),
        Action::LastTab => host.goto_tab(TabAt::Last),
        Action::RecentWindow => host.recent_document(),
        Action::MoveTabStart => host.move_tab(TabMove::Start),
        Action::MoveTabEnd => host.move_tab(TabMove::End),
        Action::MoveTabForward => host.move_tab(TabMove::Forward),
        Action::MoveTabBackward => host.move_tab(TabMove::Backward),
        Action::TabColourSet(index) => {
            host.colour_tab(crate::tabcolour::TabColour::from_menu_index(index))
        }
        Action::SortWindows(sort) => host.sort_windows(sort),
        Action::About => host.about(),
        Action::CheckForUpdates => host.check_for_updates(),
        Action::NextTab => host.next_document(),
        Action::PrevTab => host.previous_document(),
        Action::OpenRecent(index) => host.open_recent(index),
        Action::ClearRecent => host.clear_recent(),
        Action::RestoreRecent => host.restore_recent(),
        Action::OpenAllRecent => host.open_all_recent(),
        Action::ToggleWrap => host.toggle_wrap(),
        Action::SplitVertical => host.split_pane(Split::Vertical),
        Action::SplitHorizontal => host.split_pane(Split::Horizontal),
        Action::Unsplit => host.unsplit_pane(),
        Action::RotateSplit => host.rotate_split(),
        Action::MoveToOtherView => host.move_to_other_pane(),
        Action::CloneToOtherView => host.clone_to_other_pane(),
        Action::FocusOtherView => host.focus_other_pane(),
        Action::GotoBrace => host.goto_brace(),
        Action::SelectBetweenBraces => host.select_between_braces(),
        Action::BeginEndSelect => host.begin_end_select(),
        Action::Find => host.open_find(),
        Action::Replace => host.open_replace(),
        Action::FindNext => host.find_next(),
        Action::FindPrev => host.find_previous(),
        Action::FindInFiles => host.find_in_files(),
        Action::ReplaceInFiles => host.replace_in_files(),
        Action::SearchResultsWindow => host.show_search_results(),
        Action::NextSearchResult => host.next_result(),
        Action::PrevSearchResult => host.previous_result(),
        Action::CopyResult => host.copy_result(),
        Action::CopyAllResults => host.copy_all_results(),
        Action::FindInResults => host.find_in_results(),
        Action::ReplaceResult => host.replace_result(),
        Action::ToggleFunctionList => host.toggle_function_list(),
        Action::FolderAsWorkspace => host.toggle_folder_workspace(),
        Action::OpenFolderAsWorkspace => host.open_folder_as_workspace(),
        Action::CompleteWord => host.open_completion(CompletionMode::Word),
        Action::CompleteDocument => host.open_completion(CompletionMode::Document),
        Action::CompleteFunction => host.open_completion(CompletionMode::Function),
        Action::CompletePath => host.open_completion(CompletionMode::Path),
        Action::ParamHint => host.toggle_parameter_hint(),
        Action::ParamHintPrev => host.previous_parameter(),
        Action::ParamHintNext => host.next_parameter(),
        Action::ToggleRecording => host.toggle_recording(),
        Action::StopRecording => host.stop_recording(),
        Action::PlayMacro => host.play_macro(),
        Action::RunMacroMultiple => host.ask_macro_repeat(),
        Action::ToggleBookmark => host.toggle_bookmark(),
        Action::NextBookmark => host.next_bookmark(),
        Action::PrevBookmark => host.previous_bookmark(),
        Action::ClearBookmarks => host.clear_bookmarks(),
        Action::CutBookmarkedLines => host.bookmark_lines(crate::marks::Lines::Cut),
        Action::CopyBookmarkedLines => host.bookmark_lines(crate::marks::Lines::Copy),
        Action::PasteToBookmarkedLines => host.bookmark_lines(crate::marks::Lines::Paste),
        Action::RemoveBookmarkedLines => host.bookmark_lines(crate::marks::Lines::Remove),
        Action::RemoveNonBookmarkedLines => {
            host.bookmark_lines(crate::marks::Lines::RemoveUnmarked)
        }
        Action::InverseBookmarks => host.bookmark_lines(crate::marks::Lines::Inverse),
        Action::FoldAll => host.fold_all(),
        Action::UnfoldAll => host.unfold_all(),
        Action::FoldToggle => host.toggle_fold(),
        Action::FoldCurrentLevel => host.fold_current_level(true),
        Action::UnfoldCurrentLevel => host.fold_current_level(false),
        Action::FoldLevel(level) => host.fold_to_level(level as u16, true),
        Action::UnfoldLevel(level) => host.fold_to_level(level as u16, false),
        Action::HideLines => host.hide_lines(),
        Action::Preferences => host.open_preferences(),
        Action::StyleConfigurator => host.open_styles(),
        Action::Playground => host.toggle_playground(),
        Action::ManagePlugins => host.open_plugin_manager(),
        Action::ReloadPlugins => host.reload_plugins(),
        Action::Plugin(plugin, command) => host.run_plugin(plugin, command),
        Action::Undo => host.undo(),
        Action::Redo => host.redo(),
        Action::SelectAll => host.select_all(),
        Action::SelectLine => host.select_line(),
        Action::DuplicateLine => host.duplicate_line(),
        Action::MoveLineUp => host.move_line_up(),
        Action::MoveLineDown => host.move_line_down(),
        Action::DeleteLine => host.delete_line(),
        Action::GotoLine => host.go_to_line(),
        // The eleven motions of Scintilla's command list that this build did not
        // answer: six that move the caret, five that move the view.
        Action::ParagraphUp => host.motion(Step::ParagraphUp),
        Action::ParagraphDown => host.motion(Step::ParagraphDown),
        Action::WordPartLeft => host.motion(Step::WordPartLeft),
        Action::WordPartRight => host.motion(Step::WordPartRight),
        Action::LineTranspose => host.motion(Step::LineTranspose),
        Action::FormFeed => host.motion(Step::FormFeed),
        Action::LineScrollUp => host.motion(Step::LineScrollUp),
        Action::LineScrollDown => host.motion(Step::LineScrollDown),
        Action::StutteredPageUp => host.motion(Step::StutteredPageUp),
        Action::StutteredPageDown => host.motion(Step::StutteredPageDown),
        Action::VerticalCentreCaret => host.motion(Step::VerticalCentre),
        // A submenu heading is a row of a menu, not a command: a shell that drew
        // one and dispatched it by mistake gets nothing to do, and no message
        // about it, which is the answer both shells already gave.
        Action::Submenu => {}
        Action::Exit => host.quit(),
        // The editing vocabulary is one table already -- `nn_core::ops`, which an
        // MCP client reaches too -- so the arm that routes it is a guard rather
        // than a hundred and fifty names. `Action::is_text_command` is the list,
        // and it lives beside the enum so the two cannot drift.
        action if action.is_text_command() => host.text_command(action),
        // The guard above answers these; they are named here all the same,
        // because a guard does not count towards exhaustiveness and the match
        // below has to be total for a command added to the enum to be a compile
        // error in this file rather than a menu row that does nothing.
        Action::SortAsc
        | Action::SortDesc
        | Action::SortNumeric
        | Action::DedupeConsecutive
        | Action::DedupeAll
        | Action::ReverseLineOrder
        | Action::RandomizeLineOrder
        | Action::JoinLines
        | Action::RemoveEmpty
        | Action::RemoveEmptyWithBlank
        | Action::TrimTrailing
        | Action::TrimLeading
        | Action::TrimBoth
        | Action::TrimAll
        | Action::EolToSpace
        | Action::UpperCase
        | Action::LowerCase
        | Action::TitleCase
        | Action::ProperCaseForce
        | Action::ProperCaseBlend
        | Action::SentenceCaseForce
        | Action::SentenceCaseBlend
        | Action::InvertCase
        | Action::RandomCase
        | Action::ToggleComment
        | Action::SingleLineComment
        | Action::SingleLineUncomment
        | Action::BlockComment
        | Action::BlockUncomment
        | Action::TabsToSpaces
        | Action::SpacesToTabs
        | Action::SpacesToTabsAll
        | Action::SpacesToTabsLeading
        | Action::Indent
        | Action::Unindent
        | Action::SortLines(..) => {}
        // What is left is the shell's own: a dialog it opens, a panel it
        // arranges, a view it changes, a setting only it has. The terminal answers
        // every one of them with the same sentence, the window with the arm of its
        // own match that the name stands for.
        action @ (Action::AlwaysOnTop
            | Action::AddCaretAbove
            | Action::AddCaretBelow
            | Action::AddProjectRoot
            | Action::BeginEndSelectColumn
            | Action::ChangeHistory
            | Action::ChangeNext
            | Action::ChangePrev
            | Action::ChangeSearchEngine
            | Action::CharPanel
            | Action::ClearAllStyles
            | Action::ClearChangeHistory
            | Action::ClearStyle(..)
            | Action::ClipboardHistory
            | Action::ColumnEditor
            | Action::CompletionFromFile
            | Action::InsertNumber
            | Action::ColumnMode
            | Action::CommandLineArgs
            | Action::Copy
            | Action::CopyBinary
            | Action::CopyAllFilePaths
            | Action::CopyAllFilenames
            | Action::CopyDirPath
            | Action::CopyFilename
            | Action::CopyPath
            | Action::CopyStyled(..)
            | Action::Cut
            | Action::CutBinary
            | Action::DebugInfo
            | Action::DefineLanguage
            | Action::Delete
            | Action::DeleteMacro
            | Action::DeleteRunCommand
            | Action::DistractionFree
            | Action::DocumentMap
            | Action::DocumentPeeker
            | Action::EditContextMenu
            | Action::ExportLanguage
            | Action::ExportShortcuts
            | Action::ExportTheme
            | Action::FindAll
            | Action::FindAllOpened
            | Action::FindCharInRange
            | Action::FindInProjects
            | Action::ForgetLearnedWords
            | Action::Forum
            | Action::FullScreen
            | Action::HashFromFile(..)
            | Action::HashGenerate(..)
            | Action::HashToClipboard(..)
            | Action::HomePage
            | Action::ImportLanguage
            | Action::ImportNotepad
            | Action::ImportPlugin
            | Action::ImportTheme
            | Action::IncrementalSearch
            | Action::InsertBlankAbove
            | Action::InsertBlankBelow
            | Action::InsertDateTime
            | Action::InsertDateTimeCustom
            | Action::InsertDateTimeLong
            | Action::InsertDateTimeShort
            | Action::JumpDown(..)
            | Action::JumpUp(..)
            | Action::Language(..)
            | Action::LanguageBuiltIn(..)
            | Action::LanguagePlugin(..)
            | Action::LanguagePlain
            | Action::License
            | Action::LoadSession
            | Action::Mark
            | Action::MarkAll
            | Action::MoveToNewInstance
            | Action::MoveToTrash
            | Action::MultiSelectAll(..)
            | Action::MultiSelectNext(..)
            | Action::MultiSelectSkip
            | Action::MultiSelectUndo
            | Action::NoOp
            | Action::OnlineManual
            | Action::OpenContainingFolder
            | Action::OpenContainingFolderCmd
            | Action::OpenContainingFolderPowerShell
            | Action::OpenFunctionListFolder
            | Action::OpenInDefaultViewer
            | Action::OpenInNewInstance
            | Action::OpenPluginsFolder
            | Action::OpenSelectedFile
            | Action::OpenSelectedFolder
            | Action::OpenUdlFolder
            | Action::Paste
            | Action::PasteBinary
            | Action::PasteClipboard(..)
            | Action::PasteHtml
            | Action::PostIt
            | Action::Print
            | Action::PrintNow
            | Action::ProjectPage
            | Action::ProjectPanel(..)
            | Action::RedactSelection
            | Action::RefreshFolder
            | Action::RemoveCaretAbove
            | Action::RemoveCaretBelow
            | Action::Rename
            | Action::Run
            | Action::RunSaved(..)
            | Action::SaveCopyAs
            | Action::SaveMacro
            | Action::PlaySavedMacro(..)
            | Action::SaveSession
            | Action::SearchOnInternet
            | Action::SelectAndFindNext
            | Action::SelectAndFindPrev
            | Action::ShortcutMapper
            | Action::ShowAllChars
            | Action::ShowControlChars
            | Action::ShowEol
            | Action::ShowIndentGuides
            | Action::ShowNonPrinting
            | Action::ShowWhitespace
            | Action::ShowWrapSymbol
            | Action::SplitLines
            | Action::StyleAll(..)
            | Action::StyleOne(..)
            | Action::Summary
            | Action::SyncScrollH
            | Action::SyncScrollV
            | Action::TabColour
            | Action::TabLayout
            | Action::TextDirectionLtr
            | Action::TextDirectionRtl
            | Action::Theme(..)
            | Action::InterfaceLanguage(..)
            | Action::ToggleMinimap
            | Action::ToggleTheme
            | Action::ToggleToolbar
            | Action::UdlCollection
            | Action::ValidateShortcuts
            | Action::ViewInBrowser(..)
            | Action::VolatileFindNext
            | Action::VolatileFindPrev
            | Action::ZoomIn
            | Action::ZoomOut
            | Action::ZoomReset
            | Action::ZoomSync
            // Where a panel lives is a shell's answer: the window has four edges
            // and a float, and the terminal has neither.
            | Action::DockCycle(..)) => host.own(action),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_imported_plugin_is_named_with_its_count() {
        assert_eq!(
            imported_plugin("half-width.wasm", 2),
            "Imported half-width.wasm: 2 command(s)"
        );
    }

    /// A host that writes down what it was asked to do.
    #[derive(Debug, Default, PartialEq, Eq)]
    struct Recorder {
        calls: Vec<String>,
    }

    impl Recorder {
        fn note(&mut self, what: &str) {
            self.calls.push(what.to_string());
        }
    }

    impl Host for Recorder {
        fn new_document(&mut self) {
            self.note("new");
        }
        fn open_document(&mut self) {
            self.note("open");
        }
        fn save_document(&mut self) {
            self.note("save");
        }
        fn save_document_as(&mut self) {
            self.note("save as");
        }
        fn close_document(&mut self) {
            self.note("close");
        }
        fn close_all_documents(&mut self) {
            self.note("close all");
        }
        fn save_all(&mut self) {
            self.note("save all");
        }
        fn pin_tab(&mut self) {
            self.note("pin");
        }
        fn close_tabs(&mut self, keep: KeepTabs) {
            let name = match keep {
                KeepTabs::ActiveOnly => "close others",
                KeepTabs::FromActive => "close to the left",
                KeepTabs::UpToActive => "close to the right",
                KeepTabs::Pinned => "close all but pinned",
                KeepTabs::Dirty => "close unchanged",
            };
            self.note(name);
        }
        fn reload_document(&mut self) {
            self.note("reload");
        }
        fn next_document(&mut self) {
            self.note("next");
        }
        fn previous_document(&mut self) {
            self.note("previous");
        }
        fn open_recent(&mut self, index: usize) {
            self.note(&format!("recent {index}"));
        }
        fn clear_recent(&mut self) {
            self.note("clear recent");
        }
        fn restore_recent(&mut self) {
            self.note("restore recent");
        }
        fn open_all_recent(&mut self) {
            self.note("open all recent");
        }
        fn toggle_wrap(&mut self) {
            self.note("wrap");
        }
        fn split_pane(&mut self, split: Split) {
            let name = match split {
                Split::Vertical => "split down the middle",
                Split::Horizontal => "split across the middle",
            };
            self.note(name);
        }
        fn unsplit_pane(&mut self) {
            self.note("unsplit");
        }
        fn rotate_split(&mut self) {
            self.note("rotate");
        }
        fn move_to_other_pane(&mut self) {
            self.note("move to other pane");
        }
        fn clone_to_other_pane(&mut self) {
            self.note("clone to other pane");
        }
        fn focus_other_pane(&mut self) {
            self.note("focus other pane");
        }
        fn goto_brace(&mut self) {
            self.note("go to the matching brace");
        }
        fn select_between_braces(&mut self) {
            self.note("select between braces");
        }
        fn begin_end_select(&mut self) {
            self.note("begin or end a selection");
        }
        fn open_find(&mut self) {
            self.note("find");
        }
        fn open_replace(&mut self) {
            self.note("replace");
        }
        fn find_next(&mut self) {
            self.note("next match");
        }
        fn find_previous(&mut self) {
            self.note("previous match");
        }
        fn find_in_files(&mut self) {
            self.note("find in files");
        }
        fn replace_in_files(&mut self) {
            self.note("replace in files");
        }
        fn show_search_results(&mut self) {
            self.note("search results");
        }
        fn next_result(&mut self) {
            self.note("next result");
        }
        fn previous_result(&mut self) {
            self.note("previous result");
        }
        fn copy_result(&mut self) {
            self.note("copy result");
        }
        fn copy_all_results(&mut self) {
            self.note("copy all results");
        }
        fn find_in_results(&mut self) {
            self.note("find in results");
        }
        fn replace_result(&mut self) {
            self.note("replace result");
        }
        fn toggle_function_list(&mut self) {
            self.note("function list");
        }
        fn toggle_folder_workspace(&mut self) {
            self.note("folder tree");
        }
        fn open_folder_as_workspace(&mut self) {
            self.note("open folder");
        }
        fn open_completion(&mut self, mode: CompletionMode) {
            self.note(&format!("complete {mode:?}"));
        }
        fn toggle_parameter_hint(&mut self) {
            self.note("parameter hint");
        }
        fn next_parameter(&mut self) {
            self.note("next parameter");
        }
        fn previous_parameter(&mut self) {
            self.note("previous parameter");
        }
        fn toggle_recording(&mut self) {
            self.note("record");
        }
        fn stop_recording(&mut self) {
            self.note("stop recording");
        }
        fn play_macro(&mut self) {
            self.note("play");
        }
        fn ask_macro_repeat(&mut self) {
            self.note("how many times");
        }
        fn toggle_bookmark(&mut self) {
            self.note("bookmark");
        }
        fn next_bookmark(&mut self) {
            self.note("next bookmark");
        }
        fn previous_bookmark(&mut self) {
            self.note("previous bookmark");
        }
        fn bookmark_lines(&mut self, command: crate::marks::Lines) {
            let name = match command {
                crate::marks::Lines::Cut => "cut marked",
                crate::marks::Lines::Copy => "copy marked",
                crate::marks::Lines::Paste => "paste to marked",
                crate::marks::Lines::Remove => "remove marked",
                crate::marks::Lines::RemoveUnmarked => "keep marked",
                crate::marks::Lines::Inverse => "invert marks",
            };
            self.note(name);
        }
        fn clear_bookmarks(&mut self) {
            self.note("clear bookmarks");
        }
        fn fold_all(&mut self) {
            self.note("fold all");
        }
        fn unfold_all(&mut self) {
            self.note("unfold all");
        }
        fn toggle_fold(&mut self) {
            self.note("toggle fold");
        }
        fn fold_current_level(&mut self, fold: bool) {
            self.note(if fold { "fold this level" } else { "unfold this level" });
        }
        fn fold_to_level(&mut self, level: u16, fold: bool) {
            self.note(&format!(
                "{} to level {level}",
                if fold { "fold" } else { "unfold" }
            ));
        }
        fn hide_lines(&mut self) {
            self.note("hide lines");
        }
        fn open_preferences(&mut self) {
            self.note("preferences");
        }
        fn open_styles(&mut self) {
            self.note("styles");
        }
        fn toggle_playground(&mut self) {
            self.note("playground");
        }
        fn open_plugin_manager(&mut self) {
            self.note("plugins");
        }
        fn reload_plugins(&mut self) {
            self.note("reload plugins");
        }
        fn run_plugin(&mut self, plugin: usize, command: usize) {
            self.note(&format!("run plugin {plugin}:{command}"));
        }
        fn undo(&mut self) {
            self.note("undo");
        }
        fn redo(&mut self) {
            self.note("redo");
        }
        fn select_all(&mut self) {
            self.note("select all");
        }
        fn select_line(&mut self) {
            self.note("select line");
        }
        fn duplicate_line(&mut self) {
            self.note("duplicate");
        }
        fn move_line_up(&mut self) {
            self.note("move up");
        }
        fn move_line_down(&mut self) {
            self.note("move down");
        }
        fn delete_line(&mut self) {
            self.note("delete line");
        }
        fn go_to_line(&mut self) {
            self.note("go to line");
        }
        fn text_command(&mut self, action: Action) {
            self.note(&format!("text {}", action.name()));
        }
        fn motion(&mut self, step: Step) {
            self.note(&format!("motion {}", step.label()));
        }
        fn toggle_read_only(&mut self) {
            self.note("read only");
        }
        fn set_eol(&mut self, eol: EolMode) {
            self.note(&format!("eol {}", eol.name()));
        }
        fn reinterpret(&mut self, encoding: Encoding) {
            self.note(&format!("reinterpret {}", encoding.name()));
        }
        fn convert_encoding(&mut self, encoding: Encoding) {
            self.note(&format!("convert {}", encoding.name()));
        }
        fn set_read_only(&mut self, scope: ReadScope, read_only: bool) {
            let name = match (scope, read_only) {
                (ReadScope::Current, true) => "current read only",
                (ReadScope::Current, false) => "current editable",
                (ReadScope::All, true) => "all read only",
                (ReadScope::All, false) => "all editable",
            };
            self.note(name);
        }
        fn toggle_monitoring(&mut self) {
            self.note("monitoring");
        }
        fn document_list(&mut self) {
            self.note("documents");
        }
        fn windows_list(&mut self) {
            self.note("windows");
        }
        fn focus_document(&mut self, index: usize) {
            self.note(&format!("focus {index}"));
        }
        fn goto_tab(&mut self, at: TabAt) {
            let text = match at {
                TabAt::Index(index) => format!("goto {index}"),
                TabAt::First => "goto first".to_string(),
                TabAt::Last => "goto last".to_string(),
            };
            self.note(&text);
        }
        fn move_tab(&mut self, to: TabMove) {
            let text = match to {
                TabMove::Start => "move to start".to_string(),
                TabMove::End => "move to end".to_string(),
                TabMove::Forward => "move forward".to_string(),
                TabMove::Backward => "move backward".to_string(),
            };
            self.note(&text);
        }
        fn colour_tab(&mut self, colour: TabColour) {
            self.note(&format!("colour {}", colour.key()));
        }
        fn sort_windows(&mut self, sort: WindowSort) {
            self.note(&format!("sort {}", sort.label()));
        }
        fn recent_document(&mut self) {
            self.note("recent");
        }
        fn about(&mut self) {
            self.note("about");
        }
        fn check_for_updates(&mut self) {
            self.note("check for updates");
        }
        fn own(&mut self, action: Action) {
            self.note(&format!("own {}", action.name()));
        }
        fn quit(&mut self) {
            self.note("quit");
        }
    }

    #[test]
    fn every_document_command_reaches_its_own_operation() {
        // One row per command, in the order the answer is checked, so a command that
        // was wired to the wrong operation is a failure here rather than a save that
        // opens a file.
        let cases = [
            (Action::New, "new"),
            (Action::Open, "open"),
            (Action::Save, "save"),
            (Action::SaveAs, "save as"),
            (Action::CloseTab, "close"),
            (Action::CloseAll, "close all"),
            (Action::Reload, "reload"),
            (Action::NextTab, "next"),
            (Action::PrevTab, "previous"),
            (Action::OpenRecent(3), "recent 3"),
            (Action::ClearRecent, "clear recent"),
            (Action::RestoreRecent, "restore recent"),
            (Action::OpenAllRecent, "open all recent"),
            (Action::Exit, "quit"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn every_view_command_reaches_its_own_operation() {
        // Two rows reach one operation on purpose: `Split Vertical` and `Split
        // Horizontal` are two commands and one thing to do, told apart by which
        // way the divider goes. That is the reason the trait names operations
        // rather than commands, and this is the test that shows it.
        let cases = [
            (Action::ToggleWrap, "wrap"),
            (Action::SplitVertical, "split down the middle"),
            (Action::SplitHorizontal, "split across the middle"),
            (Action::Unsplit, "unsplit"),
            (Action::RotateSplit, "rotate"),
            (Action::MoveToOtherView, "move to other pane"),
            (Action::CloneToOtherView, "clone to other pane"),
            (Action::FocusOtherView, "focus other pane"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn every_search_command_reaches_its_own_operation() {
        // The two steps are the reason this group is worth a table. A shell's own
        // step takes a direction as a `bool`, and the two shells spell the same
        // direction with opposite values -- the window's `step_match` is asked for
        // "backwards", the terminal's is asked for "forwards". Naming the direction
        // here is what stops a `false` from meaning two things.
        let cases = [
            (Action::Find, "find"),
            (Action::Replace, "replace"),
            (Action::FindNext, "next match"),
            (Action::FindPrev, "previous match"),
            (Action::FindInFiles, "find in files"),
            (Action::SearchResultsWindow, "search results"),
            (Action::NextSearchResult, "next result"),
            (Action::PrevSearchResult, "previous result"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn every_panel_command_reaches_its_own_operation() {
        // Two of the three are toggles and one is a question; the table keeps them
        // apart the way the menu does, since a `Folder as Workspace` that opened a
        // chooser instead of showing the tree would be a different command.
        let cases = [
            (Action::ToggleFunctionList, "function list"),
            (Action::FolderAsWorkspace, "folder tree"),
            (Action::OpenFolderAsWorkspace, "open folder"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn every_completion_command_reaches_its_own_operation() {
        // Four rows, one operation and one argument: the mode. `nn_shared` already
        // had the enum -- both shells drew the same four kinds -- so the only thing
        // this table adds is that the four rows can no longer be wired to three
        // kinds and a half.
        let cases = [
            (Action::CompleteWord, "complete Word"),
            (Action::CompleteDocument, "complete Document"),
            (Action::CompleteFunction, "complete Function"),
            (Action::CompletePath, "complete Path"),
            (Action::ParamHint, "parameter hint"),
            (Action::ParamHintPrev, "previous parameter"),
            (Action::ParamHintNext, "next parameter"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn every_recorder_command_reaches_its_own_operation() {
        // The recorder is the first state this table does not own: each shell keeps
        // its own, with its own idea of what a step is. What the table fixes is
        // which of the four rows starts, stops, plays or asks -- the order in which
        // a person would reach for them, and the one an arm could get wrong by
        // copying its neighbour.
        let cases = [
            (Action::ToggleRecording, "record"),
            (Action::StopRecording, "stop recording"),
            (Action::PlayMacro, "play"),
            (Action::RunMacroMultiple, "how many times"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn every_bookmark_command_reaches_its_own_operation() {
        // Bookmarks live in the document, so both shells were already marking the
        // same lines: the only thing that can drift here is which row calls which
        // operation, which is what the four rows below are for.
        let cases = [
            (Action::ToggleBookmark, "bookmark"),
            (Action::NextBookmark, "next bookmark"),
            (Action::PrevBookmark, "previous bookmark"),
            (Action::ClearBookmarks, "clear bookmarks"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn every_fold_command_reaches_its_own_operation() {
        // Eight rows and six operations. The two pairs carry a direction, so a
        // `true` copied from one row to the other is the mistake this shape is
        // meant to make impossible; `Toggle` is the odd one, because it carries no
        // level and reads the caret's line instead.
        let cases = [
            (Action::FoldAll, "fold all"),
            (Action::UnfoldAll, "unfold all"),
            (Action::FoldToggle, "toggle fold"),
            (Action::FoldCurrentLevel, "fold this level"),
            (Action::UnfoldCurrentLevel, "unfold this level"),
            (Action::FoldLevel(2), "fold to level 2"),
            (Action::UnfoldLevel(3), "unfold to level 3"),
            (Action::HideLines, "hide lines"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn every_settings_command_reaches_its_own_operation() {
        // `Plugin(i, j)` is the odd one of the two hundred and forty-two: two
        // numbers, both chosen by a plugin that was not there when the menu was
        // built. It is checked with a pair that would be out of range for any real
        // install, because the operation's job is to be told, not to validate.
        let cases = [
            (Action::Preferences, "preferences"),
            (Action::StyleConfigurator, "styles"),
            (Action::Playground, "playground"),
            (Action::ManagePlugins, "plugins"),
            (Action::ReloadPlugins, "reload plugins"),
            (Action::Plugin(9, 4), "run plugin 9:4"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn every_line_command_reaches_its_own_operation() {
        // The two moves are the pair to check: they reach one operation each, with
        // the direction in the name, and a `true` copied from one to the other is
        // the mistake this shape is meant to make impossible.
        let cases = [
            (Action::Undo, "undo"),
            (Action::Redo, "redo"),
            (Action::SelectAll, "select all"),
            (Action::SelectLine, "select line"),
            (Action::DuplicateLine, "duplicate"),
            (Action::MoveLineUp, "move up"),
            (Action::MoveLineDown, "move down"),
            (Action::DeleteLine, "delete line"),
            (Action::GotoLine, "go to line"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
        // A heading is answered too, and touches nothing.
        let mut host = Recorder::default();
        run(Action::Submenu, &mut host);
        assert!(host.calls.is_empty(), "a heading ran something");
    }

    #[test]
    fn every_motion_reaches_the_one_operation_that_runs_it() {
        // Eleven rows and one operation, because the arithmetic is the same in
        // both front-ends: what the shell adds is its own scroll position, which
        // is why all eleven arrive here rather than six.
        let rows = [
            (Action::ParagraphUp, Step::ParagraphUp),
            (Action::ParagraphDown, Step::ParagraphDown),
            (Action::WordPartLeft, Step::WordPartLeft),
            (Action::WordPartRight, Step::WordPartRight),
            (Action::LineTranspose, Step::LineTranspose),
            (Action::FormFeed, Step::FormFeed),
            (Action::LineScrollUp, Step::LineScrollUp),
            (Action::LineScrollDown, Step::LineScrollDown),
            (Action::StutteredPageUp, Step::StutteredPageUp),
            (Action::StutteredPageDown, Step::StutteredPageDown),
            (Action::VerticalCentreCaret, Step::VerticalCentre),
        ];
        for (action, step) in rows {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(
                host.calls,
                [format!("motion {}", step.label())],
                "{action:?}"
            );
        }
    }

    #[test]
    fn the_editing_vocabulary_is_routed_by_name() {
        // One arm, a hundred and fifty commands, and the check that the guard
        // cannot answer for something that is not one of them: `Undo` is a line
        // command with its own operation and must not arrive here as well.
        let mut host = Recorder::default();
        run(Action::SortAsc, &mut host);
        run(Action::Indent, &mut host);
        assert_eq!(
            host.calls,
            ["text sort_asc".to_string(), "text indent".to_string()]
        );
        let mut host = Recorder::default();
        run(Action::Undo, &mut host);
        assert_eq!(host.calls, ["undo".to_string()]);
    }

    #[test]
    fn every_encoding_command_reaches_its_own_operation() {
        // Five rows and three operations. The three line-ending rows differ only in
        // the bytes they will write; the two halves of the Encoding menu are
        // different operations rather than two names for one, which is the mistake
        // this test is here to catch -- one re-reads the file, the other marks it
        // to be written again.
        let cases = [
            (Action::EolWindows, "eol CRLF"),
            (Action::EolUnix, "eol LF"),
            (Action::EolMac, "eol CR"),
            (Action::EncodingSet(Encoding::Utf8), "reinterpret UTF-8"),
            (
                Action::EncodingConvert(Encoding::Utf8Bom),
                "convert UTF-8 BOM",
            ),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn the_encoding_sentences_name_the_choice() {
        // The first three are the terminal's own -- the window's indicator changes
        // and says nothing -- and the rest are the window's, moved here so the two
        // shells cannot drift apart on a sentence about the same edit.
        assert_eq!(eol_changed(EolMode::CrLf), "Windows line endings (CRLF)");
        assert_eq!(eol_changed(EolMode::Lf), "Unix line endings (LF)");
        assert_eq!(eol_changed(EolMode::Cr), "Mac line endings (CR)");
        assert_eq!(reinterpreted(Encoding::Utf8), "Reinterpreted as UTF-8");
        assert_eq!(
            reinterpret_failed("no such file"),
            "Could not re-read the file: no such file"
        );
        assert_eq!(
            encoding_pending(Encoding::Utf16Le),
            "Encoding set to UTF-16 LE \u{2014} save to write it"
        );
        assert_eq!(
            encoding_converted(Encoding::Utf8Bom),
            "Converted to UTF-8 BOM \u{2014} save to write it"
        );
    }

    #[test]
    fn the_fold_sentences_name_what_closed() {
        // One wording, two shells: the window says these words today and the
        // terminal says the same ones, because the sentence is written here.
        assert_eq!(hidden_blocks(3), "Hid 3 block(s)");
        assert_eq!(
            hidden_blocks(0),
            "Nothing on these lines can be hidden"
        );
        assert_eq!(folded_at_level(true, 2, 1), "Folded 2 block(s) at level 1");
        assert_eq!(
            folded_at_level(false, 1, 3),
            "Unfolded 1 block(s) at level 3"
        );
        assert_eq!(folded_to_level(true, 2), "Folded to level 2");
        assert_eq!(folded_to_level(false, 4), "Unfolded to level 4");
    }

    #[test]
    fn every_read_only_command_reaches_its_own_operation() {
        // Four rows and two operations: the toggle answers with two words, the
        // scoped three with a sentence naming what they reached, and the scope is
        // the argument rather than a second set of commands.
        let cases = [
            (Action::ReadOnly, "read only"),
            (Action::ReadOnlyCurrent, "current read only"),
            (Action::ReadOnlyAll, "all read only"),
            (Action::ClearReadOnlyAll, "all editable"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn the_two_sentences_a_read_only_command_says() {
        // Both front-ends say these, so they are written once: the window on its
        // status line, the terminal on its bar.
        assert_eq!(read_only_toggled(true), "Read only");
        assert_eq!(read_only_toggled(false), "Editable");
        assert_eq!(
            read_only_set(ReadScope::Current, true),
            "This document is read only"
        );
        assert_eq!(
            read_only_set(ReadScope::Current, false),
            "This document is editable"
        );
        assert_eq!(
            read_only_set(ReadScope::All, true),
            "All documents are read only"
        );
        assert_eq!(
            read_only_set(ReadScope::All, false),
            "All documents are editable"
        );
    }

    #[test]
    fn every_strip_command_reaches_its_own_operation() {
        // Seven rows, three operations: the five bulk closes are one operation
        // told which tabs to keep, because they differ only in which side of the
        // tab in front survives -- the same reason the two splits share one.
        let cases = [
            (Action::SaveAll, "save all"),
            (Action::PinTab, "pin"),
            (Action::CloseOthers, "close others"),
            (Action::CloseToLeft, "close to the left"),
            (Action::CloseToRight, "close to the right"),
            (Action::CloseAllButPinned, "close all but pinned"),
            (Action::CloseAllUnchanged, "close unchanged"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn the_sentences_a_save_and_a_pin_get() {
        // A failed file is named only when there is one, and a pin says the
        // title the strip shows so the answer and the strip agree.
        assert_eq!(saved_files(2, 0), "Saved 2 file(s)");
        assert_eq!(saved_files(1, 2), "Saved 1 file(s), 2 failed");
        assert_eq!(pin_state(true, "a.txt"), "Pinned a.txt");
        assert_eq!(pin_state(false, "a.txt"), "Unpinned a.txt");
        assert_eq!(
            unsaved_tabs(2),
            "2 unsaved tab(s) \u{2014} save or close them first"
        );
        assert_eq!(tab_pinned(), "This tab is pinned \u{2014} unpin it to close it");
    }

    #[test]
    fn the_sentences_a_copied_path_and_an_opened_folder_get() {
        // The window said these before the terminal had the two rows, and says
        // them still, out of this one place.
        let path = Path::new("/tmp/x.txt");
        assert_eq!(copied(path), "Copied /tmp/x.txt");
        assert_eq!(opened(Path::new("/tmp")), "Opened /tmp");
        assert_eq!(no_file(), "This tab has no file");
        assert_eq!(no_folder(), "This tab has no folder");
        assert_eq!(
            cannot_open_folder(&"no such program"),
            "Cannot open folder: no such program"
        );
        assert_eq!(cannot_open(&"nope"), "Cannot open: nope");
        // The four path rows end in one of three sentences, and the window and the
        // terminal read them from here: a name or a path, a count, or nothing saved.
        assert_eq!(copied_text("notes.txt"), "Copied notes.txt");
        assert_eq!(copied_files(2), "Copied 2 file name(s)");
        assert_eq!(no_saved_files(), "No saved files are open");
    }

    #[test]
    fn the_sentence_a_page_row_gets_in_the_terminal() {
        // The window opens the browser and stops there; the terminal names the
        // address, because the browser it started is on another screen.
        let url = crate::links::MANUAL;
        assert_eq!(
            opened_page(url),
            format!("Opening {url}"),
            "the address is in the line"
        );
        assert_eq!(
            cannot_open_browser(&"no browser"),
            "Could not open a browser: no browser",
            "the window's wording, so the two do not differ"
        );
    }

    #[test]
    fn a_monitoring_command_reaches_its_own_operation() {
        let mut host = Recorder::default();
        run(Action::Monitoring, &mut host);
        assert_eq!(host.calls, ["monitoring".to_string()]);
    }

    #[test]
    fn the_about_box_is_the_table_s_own_command() {
        let mut host = Recorder::default();
        run(Action::About, &mut host);
        assert_eq!(host.calls, ["about".to_string()]);
    }

    #[test]
    fn the_update_check_is_the_table_s_own_command() {
        // The table names it, so neither shell may forget it: a command that is
        // in the tree and answered by nothing is a menu row that does nothing.
        let mut host = Recorder::default();
        run(Action::CheckForUpdates, &mut host);
        assert_eq!(host.calls, ["check for updates".to_string()]);
    }

    #[test]
    fn the_document_list_and_its_rows_reach_their_own_operations() {
        // Two rows, two lists: `View > Document List` opens the docked panel and
        // `Window > Windows...` the one at the caret. They were one method until
        // the panel became a panel.
        let mut host = Recorder::default();
        run(Action::DocumentList, &mut host);
        assert_eq!(host.calls, ["documents".to_string()]);
        let mut host = Recorder::default();
        run(Action::WindowsList, &mut host);
        assert_eq!(host.calls, ["windows".to_string()]);
        // And a row of the list is the document it names, by index.
        let mut host = Recorder::default();
        run(Action::FocusTab(2), &mut host);
        assert_eq!(host.calls, ["focus 2".to_string()]);
    }

    #[test]
    fn the_sentences_a_watched_file_and_a_changed_one_get() {
        // The window said these before the terminal had the poll, and says them
        // still, out of this one function.
        assert_eq!(
            monitoring_toggled("a.txt", true),
            "Monitoring a.txt \u{2014} changes are reloaded as they happen"
        );
        assert_eq!(monitoring_toggled("a.txt", false), "Stopped monitoring a.txt");
        assert_eq!(disk_reloaded(1), "Reloaded 1 file(s) changed on disk");
        assert_eq!(
            disk_conflicts(2),
            "2 file(s) changed on disk \u{2014} save or reload"
        );
    }

    #[test]
    fn a_command_from_another_group_is_left_to_the_front_end() {
        // The rest of the vocabulary belongs to each front-end's own match. The
        // table neither runs these nor answers "not mine": it names the command and
        // hands it to `own`, so the shell that answers one is told which one it is,
        // which is what the terminal needs for its sentence and the window for its
        // arm.
        for action in [
            Action::Print,
            Action::TabLayout,
            Action::DocumentMap,
            Action::Theme(0),
            Action::ZoomIn,
        ] {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [format!("own {}", action.name())], "{action:?}");
        }
    }

    #[test]
    fn the_ten_scaffolded_rows_reach_their_own_operation() {
        // The rows Pass 0 adds before any of them does anything: four cut,
        // copy and paste formats, two text directions, the completion that
        // reads an `.api` file. Each is a shell's to answer, so the only thing
        // this table can get wrong is a row that reaches the wrong place or
        // none at all -- which is what a `run` arm returning early would be.
        for action in [
            Action::CopyBinary,
            Action::CutBinary,
            Action::PasteBinary,
            Action::PasteHtml,
            Action::TextDirectionRtl,
            Action::TextDirectionLtr,
            Action::CompletionFromFile,
        ] {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [format!("own {}", action.name())], "{action:?}");
        }
    }

    #[test]
    fn the_multi_edit_sentences_count_in_the_singular_and_the_plural() {
        // One wording for both shells, so the terminal's bar and the window's
        // status line cannot come to say different things about one command.
        assert_eq!(occurrences_selected(1), "1 occurrence selected");
        assert_eq!(occurrences_selected(3), "3 occurrences selected");
        assert_eq!(occurrence_added(), "Added the next occurrence");
        assert_eq!(occurrence_skipped(), "Skipped to the next occurrence");
        assert_eq!(no_further_occurrence(), "No further occurrence");
        assert_eq!(caret_dropped(), "Dropped the last caret");
        assert_eq!(one_caret_left(), "Only one caret left");
    }

    #[test]
    fn the_six_bookmarked_line_rows_reach_their_own_operation() {
        // Six commands, one operation: the rows differ in the answer to what
        // happens to the marked lines, and that answer is the argument.
        let cases = [
            (Action::CutBookmarkedLines, "cut marked"),
            (Action::CopyBookmarkedLines, "copy marked"),
            (Action::PasteToBookmarkedLines, "paste to marked"),
            (Action::RemoveBookmarkedLines, "remove marked"),
            (Action::RemoveNonBookmarkedLines, "keep marked"),
            (Action::InverseBookmarks, "invert marks"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
    }

    #[test]
    fn the_strip_rows_reach_their_own_operations() {
        // The nine numbered rows and the two ends are one operation with a
        // different landing place, so the table is where the two of them are
        // told apart. A row of the View menu is the answer, not the command.
        let cases = [
            (Action::GotoTab(3), "goto 3"),
            (Action::FirstTab, "goto first"),
            (Action::LastTab, "goto last"),
            // The four moves, and the Window menu's own way back.
            (Action::MoveTabStart, "move to start"),
            (Action::MoveTabEnd, "move to end"),
            (Action::MoveTabForward, "move forward"),
            (Action::MoveTabBackward, "move backward"),
            (Action::RecentWindow, "recent"),
        ];
        for (action, expected) in cases {
            let mut host = Recorder::default();
            run(action, &mut host);
            assert_eq!(host.calls, [expected.to_string()], "{action:?}");
        }
        // A paint row carries its number and the operation carries the colour the
        // number stands for, which is the conversion the two shells now share.
        let mut host = Recorder::default();
        run(Action::TabColourSet(Some(0)), &mut host);
        run(Action::TabColourSet(None), &mut host);
        assert_eq!(host.calls, ["colour yellow".to_string(), "colour none".to_string()]);
        // A sort row names the key it sorts by, so the answer is one sentence
        // rather than a second list of labels.
        let mut host = Recorder::default();
        run(Action::SortWindows(WindowSort::NameDesc), &mut host);
        assert_eq!(host.calls, ["sort Name Z to A".to_string()]);
    }

    #[test]
    fn a_recording_keeps_a_menu_command_and_refuses_the_macro_rows() {
        // The step is the name the vocabulary spells, so `from_name` reads it
        // back and a macro saved today plays in a build whose menu has moved.
        let step = recorded(Action::Save).expect("a command is a step");
        assert_eq!(step, nn_core::Step::Command("save".to_string()));
        let nn_core::Step::Command(name) = step else {
            panic!("a menu command is a command step");
        };
        assert_eq!(Action::from_name(&name), Some(Action::Save));
        // A row with a payload keeps its own name too, the one the settings file
        // and the `--call` API use.
        assert_eq!(
            recorded(Action::PlaySavedMacro(2)),
            None,
            "a macro that plays a macro is the recursion the rule refuses"
        );
        // The six macro rows are the list's own machinery, not steps of it.
        for action in [
            Action::PlayMacro,
            Action::ToggleRecording,
            Action::StopRecording,
            Action::PlaySavedMacro(0),
            Action::RunSaved(1),
            Action::RunMacroMultiple,
        ] {
            assert_eq!(recorded(action), None, "{action:?}");
        }
        // The six rows a shell already writes as a step of its own, which a
        // command step would double: a doubled undo is a different document.
        for action in [
            Action::Undo,
            Action::Redo,
            Action::SelectAll,
            Action::Delete,
            Action::FindNext,
            Action::FindPrev,
        ] {
            assert_eq!(recorded(action), None, "{action:?}");
        }
        // Everything else is kept, a row that opens a box included: what a box
        // does while a macro plays is the shell's answer.
        for action in [
            Action::Save,
            Action::GotoLine,
            Action::DockCycle(crate::dock::Panel::Results),
        ] {
            assert!(recorded(action).is_some(), "{action:?}");
        }
    }

    #[test]
    fn the_recent_rows_are_the_only_ones_that_carry_a_number() {
        // A row of the recent list carries its position, so two rows of the same
        // menu are different commands; the operation is told which one was chosen
        // rather than being asked to work it out again.
        let mut host = Recorder::default();
        run(Action::OpenRecent(0), &mut host);
        run(Action::OpenRecent(7), &mut host);
        assert_eq!(host.calls, ["recent 0".to_string(), "recent 7".to_string()]);
    }
}
