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

//! The find bar: one row above the status bar, a pattern and its count.
//!
//! The windowed bar carries eleven chips on a row of their own, because it has
//! the width for them. A terminal row is a much smaller thing, so this bar keeps
//! the nine marks a terminal can honour -- match case, whole word, the three
//! ways to read the pattern (`N` normal, `E` extended, `.*` regular expression),
//! whether walking past an end wraps (`∞`), whether the search is confined to
//! the text selected when the mark was pressed (`▭`), and the window's two Mark
//! tab settings, `B` for a bookmark on the line a match lands on and `P` for
//! purging the previous search's marks first. The last two are the marks tab's
//! only switch-shaped settings; the tab's buttons are a highlight layer this
//! front-end does not have, so the two chips are read as the thing a terminal
//! can keep, which is a bookmark. Direction
//! is the arrows: on a terminal Up and Down *are* the two directions, where the
//! window needs a chip to say which way its button goes. The marks are the
//! window's own, in the
//! window's order, and the whole-word slot becomes `. matches newline` once the
//! pattern is a regex, which is the window's trick: a whole word is not a thing
//! a regular expression has. Tab moves between the things on the row, Space or
//! Enter presses one, Escape closes: a mark is a thing you stand on and press,
//! which is how Midnight Commander's dialogs answer the same question.
//!
//! `Ctrl+H` adds a second row: the replacement, and the two commands the window
//! puts beside it, `Replace` and `Replace All`. They are reached the same way the
//! marks are -- Tab stands on one, Space or Enter presses it -- because a
//! terminal has no buttons to click and a word you stand on is the nearest thing
//! to one. Enter in the replacement field replaces the match under the caret and
//! walks on, which is what it does in the window, and `Ctrl+R` does the same from
//! anywhere on the bar.
//!
//! The count is the window's own, `3/17` or `no match`, so that the two
//! front-ends say the same thing about the same pattern.

use std::ops::Range;

use nn_core::search::{Search, SearchMode, SearchOptions};
use nn_core::{Document, Editor, Hit};
use nn_shared::findpaste::Pasted;
use nn_shared::i18n::Catalog;

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::{draw_frame, Grid};
use crate::split::Rect;

/// Keeps only the matches that lie entirely inside the in-selection region.
///
/// A match has to lie entirely inside the region: one that starts before the
/// selection and ends in it is not inside anything the reader looked at, and
/// replacing it would write outside the text they meant to touch. The region is
/// clamped to the document as it is now, so a delete above it shortens what it
/// covers rather than pointing past the end.
///
/// Both the count and Replace All go through here, because a count that says
/// `12 of 200 in selection` beside a command that replaced all 4,000 matches in
/// the file is the bar contradicting the chip on its own row.
fn keep_within(hits: &mut Vec<Range<usize>>, within: Option<&Range<usize>>, len: usize) {
    let Some(within) = within else {
        return;
    };
    let end = within.end.min(len);
    let start = within.start.min(end);
    hits.retain(|hit| hit.start >= start && hit.end <= end);
}

/// How wide the floating search is: the marks, the count and enough pattern to
/// see what is being searched for.
const FLOAT_WIDTH: usize = 72;

/// The columns of text left visible beside a floating search box.
const KEEP_VISIBLE: usize = 8;

/// How many hits the bar counts before it stops.
///
/// A pattern of one letter in a big file matches everywhere, and the count is
/// there to tell a reader whether to keep typing, not to number them all.
const MAX_HITS: usize = 10_000;

/// The things Tab moves between: the pattern and its two marks on the first row,
/// the replacement and its two commands on the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    /// The pattern field.
    Query,
    /// Match case.
    Case,
    /// Whole word, or `.` matching a newline once the pattern is a regex.
    Word,
    /// Normal search: the pattern is literal text.
    Normal,
    /// Extended search: literal text with `\n`, `\t` and friends read.
    Extended,
    /// Regular expression.
    Regex,
    /// Continue at the other end when an end is reached.
    Wrap,
    /// Confine the search to the text that was selected.
    Selection,
    /// Put a bookmark on every line a match lands on.
    Bookmark,
    /// Drop the previous search's bookmarks before the first of this one's.
    Purge,
    /// The replacement field, on the second row.
    Replacement,
    /// The `Replace` command.
    Replace,
    /// The `Replace All` command.
    ReplaceAll,
}

/// The bar, its pattern, and the hits that pattern has in the document.
pub struct Find {
    open: bool,
    /// Whether the replacement row is up, which is what `Ctrl+H` opens.
    replace: bool,
    query: String,
    /// The text a replacement writes, kept across openings like the pattern.
    replacement: String,
    match_case: bool,
    whole_word: bool,
    /// How the pattern itself is read.
    mode: SearchMode,
    /// In [`SearchMode::Regex`], whether `.` crosses a line ending.
    dot_matches_newline: bool,
    /// Why the pattern would not compile, when it would not.
    error: Option<String>,
    /// Whether walking past the last match comes round to the first.
    wrap: bool,
    /// Whether the search is confined to [`Find::within`].
    in_selection: bool,
    /// The text `in_selection` confines to, in character indices.
    ///
    /// Taken once, when the mark is pressed, because on a terminal the search
    /// *is* the document's selection: by the second match, reading the selection
    /// back would confine the search to the match it just made. Clamped to the
    /// document as it is now, so a delete above it shortens what it covers
    /// rather than pointing past the end.
    within: Option<Range<usize>>,
    /// Whether a match bookmarks the line it lands on.
    bookmark_lines: bool,
    /// Whether the previous search's marks go before this one's.
    purge_marks: bool,
    /// Which characters a whole-word match may not be touching, as the
    /// preferences hold them.
    ///
    /// Held rather than passed in, because the count and the replacement are
    /// both recomputed from it on every keystroke and the list changes only when
    /// the dialog is closed.
    words: nn_core::WordChars,
    /// Set by a fresh count, cleared by the first step that marks.
    ///
    /// Purging happens once per search, not once per match: a purge on every
    /// step would delete the mark the step before had just put down.
    fresh: bool,
    /// Something the bar cannot say itself: it has no line of its own.
    notice: Option<String>,
    focus: Focus,
    /// Where the pattern matches, as character ranges, in document order.
    hits: Vec<Range<usize>>,
    /// Which of `hits` the bar last stepped onto.
    current: Option<usize>,
    /// Set when the last key handled replaced something.
    ///
    /// The bar edits through the editor rather than through the shell, so nothing
    /// else would re-lex the lines it changed; the shell reads this and does.
    replaced: bool,
    /// Set when `hits` no longer describe the pattern or the document.
    ///
    /// Typing in a large file only marks this, rather than searching again on
    /// every letter: a search is a pass over the whole document, and a keystroke
    /// that costs one is a keystroke a reader feels.
    stale: bool,
    /// The document revision the hits were found in.
    ///
    /// An edit the bar did not make -- an `Edit` command, an undo, a macro, a
    /// paste from another tool, an API call -- leaves the hits describing a
    /// document that no longer exists, and the shell has no single place to
    /// say so. Comparing this against the document once per frame is the one
    /// check no new edit path can forget.
    seen: u64,
    catalog: Option<Catalog>,
    /// Whether the search is drawn as a box over the text rather than as a band
    /// above the status row.
    ///
    /// The window's "Floating Search" preference, which used to be offered here
    /// and honoured nowhere: the row was in the preferences dialog, the setting
    /// was written to the file, and a reader who turned it on saw the bar stay
    /// exactly where it was. In a cell grid the honest counterpart is a small
    /// framed box in the corner of the text, which is what the window's floating
    /// Search window is -- less the tabs and the transparency, which are things
    /// a pointer does.
    floating: bool,
    /// The patterns this shell remembers, newest first.
    ///
    /// The same list the window keeps and the same file: `nn_shared::history`
    /// owns the cap, the move-to-front, the removal and the two words the file
    /// is written with, so a pattern searched for in one front-end is in the
    /// other.
    history: Vec<String>,
    /// The replacements, remembered the same way.
    replacement_history: Vec<String>,
    /// Which remembered entry the field is showing, when it is showing one.
    ///
    /// The terminal's answer to the window's dropdown, which a cell grid has no
    /// room for: `Ctrl+P` and `Ctrl+N` walk the list in the field itself, and
    /// Delete takes out the entry the field is showing. That is the manual's
    /// "highlight the item to be removed, and press the Delete key" with the
    /// field standing where the highlight stands.
    history_at: Option<usize>,
    /// What was in the field before the walk started, given back when the walk
    /// goes past the newest entry.
    history_draft: String,
}

impl Find {
    /// A closed bar with no pattern.
    /// Hands in the history the file held.
    pub fn set_history(&mut self, find: Vec<String>, replace: Vec<String>) {
        let mut history = nn_shared::history::History { find, replace };
        history.truncate();
        self.history = history.find;
        self.replacement_history = history.replace;
        self.history_at = None;
    }

    /// The patterns this shell remembers, newest first.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// The replacements it remembers, newest first.
    pub fn replacement_history(&self) -> &[String] {
        &self.replacement_history
    }

    /// Files both fields' text away at the front of their history.
    ///
    /// Called when the bar closes and whenever a search runs, which is the
    /// window's rule: a pattern used twice in one session is remembered whether
    /// or not the bar was shut in between. Empty text is not a search.
    pub fn remember(&mut self) {
        nn_shared::history::remember(&mut self.history, &self.query);
        nn_shared::history::remember(&mut self.replacement_history, &self.replacement);
    }

    /// Whether the field is showing a remembered entry rather than typed text.
    pub fn on_history(&self) -> bool {
        self.history_at.is_some()
    }

    /// Walks the field through the entries it remembers.
    ///
    /// Newer first, as the window's dropdown lists them: the first press shows
    /// the newest entry and remembers what was typed, `Ctrl+P` walks back through
    /// the older ones, and `Ctrl+N` walks forward again, giving the typed text
    /// back once it passes the newest entry.
    fn history_step(&mut self, editor: &mut Editor, back: bool) {
        let replace = self.focus == Focus::Replacement;
        let len = if replace {
            self.replacement_history.len()
        } else {
            self.history.len()
        };
        if len == 0 {
            return;
        }
        let next = match self.history_at {
            // The first press starts at the newest and keeps what was typed.
            None => Some(0),
            Some(at) if back => Some((at + 1).min(len - 1)),
            Some(0) => None,
            Some(at) => Some(at - 1),
        };
        if self.history_at.is_none() {
            self.history_draft = if replace {
                self.replacement.clone()
            } else {
                self.query.clone()
            };
        }
        let text = match next {
            Some(at) if replace => self.replacement_history[at].clone(),
            Some(at) => self.history[at].clone(),
            None => std::mem::take(&mut self.history_draft),
        };
        self.history_at = next;
        if replace {
            self.replacement = text;
        } else {
            self.query = text;
            self.retyped(editor);
        }
    }

    /// Takes the remembered entry the field is showing out of the history.
    ///
    /// The field keeps its text, which is what the window does with a list the
    /// reader deleted a row from, and says what went on the status bar: a delete
    /// that only changed the list would be a delete nobody could see.
    fn forget_remembered(&mut self) {
        let Some(at) = self.history_at else {
            return;
        };
        let replace = self.focus == Focus::Replacement;
        let list = if replace {
            &mut self.replacement_history
        } else {
            &mut self.history
        };
        let Some(removed) = nn_shared::history::remove(list, at) else {
            return;
        };
        // The entry after this one is not the entry this one was: the field is
        // showing text that no longer stands in the list.
        self.history_at = None;
        self.notice = Some(format!("removed from the search history: {removed}"));
    }

    /// Which characters this search counts as part of a word.
    ///
    /// The next count uses it: `refresh` compiles the pattern again whenever the
    /// document or the switches moved, and the front-end calls this when the
    /// preferences are applied, so the new list is in force from the next
    /// keystroke.
    pub fn set_words(&mut self, words: nn_core::WordChars) {
        self.words = words;
    }

    pub fn new() -> Self {
        Find {
            open: false,
            replace: false,
            query: String::new(),
            replacement: String::new(),
            match_case: false,
            whole_word: false,
            mode: SearchMode::Normal,
            dot_matches_newline: false,
            error: None,
            wrap: true,
            in_selection: false,
            within: None,
            bookmark_lines: false,
            purge_marks: false,
            words: nn_core::WordChars::default(),
            fresh: false,
            notice: None,
            focus: Focus::Query,
            hits: Vec::new(),
            current: None,
            replaced: false,
            stale: true,
            seen: 0,
            catalog: None,
            floating: false,
            history: Vec::new(),
            replacement_history: Vec::new(),
            history_at: None,
            history_draft: String::new(),
        }
    }

    /// Whether the bar is up, and the text area owes it a row.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether the search floats over the text instead of taking a row.
    pub fn floating(&self) -> bool {
        self.floating
    }

    /// Moves the search between the two presentations, keeping the pattern, the
    /// marks and the matches: what moves is where it is drawn.
    pub fn set_floating(&mut self, on: bool) {
        self.floating = on;
    }

    /// How many rows the bar takes: the pattern, and the replacement when the
    /// replace row is up. A floating search takes none -- that is the whole of
    /// what floating means here -- and the text keeps the rows.
    pub fn rows(&self) -> usize {
        if !self.open || self.floating {
            0
        } else if self.replace {
            2
        } else {
            1
        }
    }

    /// What the bar wanted to say but could not, once.
    ///
    /// A mark that does nothing when it is pressed is a mark that looks broken,
    /// so the one case that cannot be honoured -- searching inside a selection
    /// there is none of -- is said on the status bar, which is the shell's.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    /// Whether the key just handled edited the document. Reading clears it.
    ///
    /// The bar replaces through the editor rather than through the shell, so the
    /// shell would otherwise never hear that the lines under it changed and would
    /// leave the frame painted with the colours of the text it replaced.
    pub fn take_replaced(&mut self) -> bool {
        std::mem::take(&mut self.replaced)
    }

    /// The words the bar draws, in the language the settings name.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
    }

    /// The translation of `english`, or `english` itself.
    fn tr<'a>(&'a self, english: &'a str) -> &'a str {
        match &self.catalog {
            Some(catalog) => catalog.tr(english),
            None => english,
        }
    }

    /// Opens the bar on the pattern it held last, and counts what that finds.
    ///
    /// The pattern is kept rather than cleared, as in the window: a search you
    /// have to retype is a search you were better off not dismissing.
    pub fn open(&mut self, editor: &Editor) {
        self.open = true;
        self.replace = false;
        self.focus = Focus::Query;
        self.take_selection(editor);
        self.auto_marks(editor);
        self.refresh(editor, true);
    }

    /// Opens the bar with the replacement row up, keeping both texts.
    ///
    /// `Ctrl+H` is the window's chord for the same thing, and it opens a row here
    /// rather than the window's dialog because a terminal has no dialog to open:
    /// the two front-ends offer the same command, each in the shape it has.
    pub fn open_replace(&mut self, editor: &Editor) {
        self.open = true;
        self.replace = true;
        self.focus = Focus::Query;
        self.take_selection(editor);
        self.auto_marks(editor);
        self.refresh(editor, true);
    }

    /// Puts the selection in the field, when it can be a pattern.
    ///
    /// The window fills its field the same way, from the same rule in
    /// `nn_core`: a word the reader highlighted is the word they meant, and a
    /// selection that spans lines is not a pattern at all.
    fn take_selection(&mut self, editor: &Editor) {
        if let Some(query) = editor.selection_query() {
            self.query = query;
            // A pattern that arrives whole is read as a whole, which is the
            // window's rule for the same path: an escape anywhere in it counts.
            self.follow_escape(true);
        }
    }

    /// Lights "In selection" when the bar opens over a block long enough that a
    /// search for it is a search inside it.
    ///
    /// The manual's rule and the manual's number: more than 1024 characters of
    /// selected text, and the field is *not* filled with them -- a match for a
    /// block that long in a one-line field is a pattern nobody can read, which
    /// is why the region is what the search gets instead.
    fn auto_marks(&mut self, editor: &Editor) {
        if self.in_selection || editor.selection_len() <= nn_core::search::AUTO_IN_SELECTION {
            return;
        }
        self.in_selection = true;
        self.within = Some(editor.selection_start()..editor.selection_end());
    }

    /// Switches Normal to Extended when the pattern has just grown an escape.
    ///
    /// Only a complete escape counts, so a path typed into a Normal-mode field
    /// stays a path; and the switch happens in the keystroke that completes the
    /// escape, so picking Normal again afterwards is an answer the bar keeps
    /// rather than one it undoes on the next letter.
    fn follow_escape(&mut self, whole: bool) {
        if self.mode != SearchMode::Normal {
            return;
        }
        let escape = if whole {
            nn_core::search::holds_escape(&self.query)
        } else {
            nn_core::search::ends_with_escape(&self.query)
        };
        if escape {
            self.mode = SearchMode::Extended;
        }
    }

    /// The four options a restart should remember: case, whole word, mode and
    /// wrap. `.` matching a newline is not among them, for the reason the
    /// window's bar gives: it is a detail of one pattern, not a habit.
    pub fn remembered(&self) -> (bool, bool, SearchMode, bool) {
        (self.match_case, self.whole_word, self.mode, self.wrap)
    }

    /// Puts the four options a previous run remembered into the bar.
    pub fn set_remembered(&mut self, case: bool, word: bool, mode: SearchMode, wrap: bool) {
        self.match_case = case;
        self.whole_word = word;
        self.mode = mode;
        self.wrap = wrap;
    }

    /// Closes the bar, keeping the pattern and leaving the match selected.
    ///
    /// Closing is not cancelling: the caret stays on the match the last Enter
    /// walked to, which is what the window's find mode does too. The hits are
    /// dropped so that the next `F3` searches the document as it is now rather
    /// than as it was when the bar closed.
    pub fn close(&mut self) {
        // Before it goes: what was searched for is worth keeping, which is the
        // window's rule for the same moment.
        self.remember();
        self.open = false;
        self.hits.clear();
        self.current = None;
        self.stale = true;
    }

    /// Marks the count stale when the document has been edited under it.
    ///
    /// The window's bar is invalidated by the code that edits the document, one
    /// call site per path. Here every key the bar does not take falls through to
    /// the shell, which may type, undo, replay a macro or delete a line without
    /// the bar ever hearing about it, and the automation faces (`--rest`, the
    /// MCP server, the session bus) go around both. So the shell asks this once
    /// a frame instead, against the revision the count was taken at: an edit is
    /// a frame, and no frame draws a count for a document it is not beside.
    ///
    /// A stale count is not a wrong edit -- `step` and both replacements search
    /// again before they act -- it is a number in the row that a reader would
    /// otherwise have no reason to doubt.
    pub fn invalidate_if_moved(&mut self, doc: &Document) {
        if !self.open || self.stale {
            return;
        }
        if doc.revision() != self.seen {
            self.stale = true;
        }
    }

    /// Handles a key, answering whether the bar took it.
    ///
    /// A key it does not want goes back to the shell, so `Ctrl+S` saves and
    /// `Ctrl+Q` quits with the bar up: a bar that swallowed every chord would be
    /// a mode, and this one is a row.
    pub fn handle(&mut self, key: Key, editor: &mut Editor) -> bool {
        // Escape, Tab, the arrows and `Ctrl+R` mean the same thing wherever the
        // focus is, so they are answered before it is looked at.
        self.replaced = false;
        match key {
            Key::Escape => {
                self.close();
                return true;
            }
            Key::Tab => {
                self.focus = self.next_focus();
                return true;
            }
            // The window answers this chord inside its bar with "replace the
            // match under the caret", and a terminal can send it: one letter,
            // and the keymap binds nothing to it.
            Key::Ctrl('r') => {
                self.replace_current(editor);
                return true;
            }
            // The two chords a terminal spells "history" with, in the field
            // that has one: `Ctrl+P` walks back through what was searched for,
            // `Ctrl+N` forward again. The arrows cannot do it -- on this bar they
            // are the two directions of the search.
            Key::Ctrl('p') if matches!(self.focus, Focus::Query | Focus::Replacement) => {
                self.history_step(editor, true);
                return true;
            }
            Key::Ctrl('n') if matches!(self.focus, Focus::Query | Focus::Replacement) => {
                self.history_step(editor, false);
                return true;
            }
            // The manual's per-entry delete, with the field standing where the
            // window's highlight stands: the entry the field is showing goes.
            Key::Delete if self.on_history() => {
                self.forget_remembered();
                return true;
            }
            // The arrows walk the matches wherever the focus stands, because a
            // bar that is up owns the caret: leaving one to the shell would move
            // the caret out from under the bar.
            Key::Down => {
                self.step(editor, true);
                return true;
            }
            Key::Up => {
                self.step(editor, false);
                return true;
            }
            // Enter acts on what the focus is standing on, which is the window's
            // rule too: in the pattern field it walks on, in the replacement
            // field it replaces, and on a mark or a command it presses it.
            Key::Enter if self.focus == Focus::Query => {
                self.step(editor, true);
                return true;
            }
            // Standing on a mark or a command, Enter and Space are the same
            // press. A field is not one: there a space is a space.
            Key::Enter | Key::Char(' ')
                if matches!(
                    self.focus,
                    Focus::Case
                        | Focus::Word
                        | Focus::Normal
                        | Focus::Extended
                        | Focus::Regex
                        | Focus::Wrap
                        | Focus::Selection
                        | Focus::Bookmark
                        | Focus::Purge
                ) =>
            {
                self.flip(editor);
                return true;
            }
            Key::Enter | Key::Char(' ') if self.focus == Focus::Replace => {
                self.replace_current(editor);
                return true;
            }
            Key::Enter | Key::Char(' ') if self.focus == Focus::ReplaceAll => {
                self.replace_all(editor);
                return true;
            }
            Key::Enter if self.focus == Focus::Replacement => {
                self.replace_current(editor);
                return true;
            }
            _ => {}
        }
        match self.focus {
            Focus::Query => match key {
                Key::Char(ch) => {
                    // Editing the text ends the walk: what is in the field is
                    // the reader's again, not a remembered entry.
                    self.history_at = None;
                    self.query.push(ch);
                    self.follow_escape(false);
                    self.retyped(editor);
                    true
                }
                Key::Backspace => {
                    self.history_at = None;
                    self.query.pop();
                    self.retyped(editor);
                    true
                }
                _ => false,
            },
            Focus::Replacement => match key {
                Key::Char(ch) => {
                    self.history_at = None;
                    self.replacement.push(ch);
                    true
                }
                Key::Backspace => {
                    self.history_at = None;
                    self.replacement.pop();
                    true
                }
                _ => false,
            },
            // A mark and a command are not fields: every other key is the
            // shell's again.
            _ => false,
        }
    }

    /// Pastes `text` into the focused field, and says what the field could not
    /// hold.
    ///
    /// A terminal hands a paste over as a block rather than as keystrokes, so
    /// this is the one way a pattern copied from a file reaches the bar here --
    /// and the one way the newline that ended its line could go in with it. The
    /// rule and the sentence are `nn_shared::findpaste`'s, the same pair the
    /// window's bar uses.
    ///
    /// Nothing goes in when the focus stands on a mark or a command: those are
    /// not fields, and a pattern pasted onto the `Regex` row would be a paste
    /// that typed into no field at all. The count is the whole block then, so
    /// the reader is told rather than left wondering.
    pub fn insert_paste(&mut self, text: &str, editor: &mut Editor) -> Pasted {
        if !matches!(self.focus, Focus::Query | Focus::Replacement) {
            return Pasted {
                inserted: false,
                dropped: text.chars().count(),
            };
        }
        let (kept, dropped) = nn_shared::findpaste::accepted(text);
        // A pattern that arrives whole is read as a whole, which is the rule
        // `take_selection` follows for the same path; text typed after it is
        // read for the escape it ends on.
        let whole = self.query.is_empty();
        // Editing the text ends the walk through the history, as typing does.
        self.history_at = None;
        if self.focus == Focus::Query {
            self.query.push_str(&kept);
            self.follow_escape(whole);
            self.retyped(editor);
        } else {
            self.replacement.push_str(&kept);
        }
        Pasted {
            inserted: !kept.is_empty(),
            dropped,
        }
    }

    /// Where Tab goes next.
    ///
    /// The order is the order the controls are drawn in -- the pattern and its
    /// seven marks along the first row, then the replacement and its two
    /// commands along the second -- so Tab reads down the bar rather than
    /// jumping about.
    fn next_focus(&self) -> Focus {
        match self.focus {
            Focus::Query => Focus::Case,
            Focus::Case => Focus::Word,
            Focus::Word => Focus::Normal,
            Focus::Normal => Focus::Extended,
            Focus::Extended => Focus::Regex,
            Focus::Regex => Focus::Wrap,
            Focus::Wrap => Focus::Selection,
            Focus::Selection => Focus::Bookmark,
            Focus::Bookmark => Focus::Purge,
            Focus::Purge if self.replace => Focus::Replacement,
            Focus::Purge => Focus::Query,
            Focus::Replacement => Focus::Replace,
            Focus::Replace => Focus::ReplaceAll,
            Focus::ReplaceAll => Focus::Query,
        }
    }

    /// Replaces the match the bar is standing on, and walks on to the next one.
    ///
    /// The window's Replace button does the same: the edit is one undo step, and
    /// the search carries on from where the replacement left the caret rather
    /// than from the match that no longer exists. A bar the reader typed into and
    /// reached straight for Replace has stepped to nothing yet, so this steps
    /// first -- the match the first Enter would have chosen.
    fn replace_current(&mut self, editor: &mut Editor) {
        // A hit is a character range, and a range found in the document as it
        // was writes in the wrong place in the document as it is: an edit above
        // it moves every hit below. Counting again first costs one pass over a
        // document the reader is about to rewrite anyway.
        if self.stale {
            self.refresh(editor, true);
        }
        if self.current.is_none() {
            self.step(editor, true);
        }
        let Some(hit) = self.current.and_then(|index| self.hits.get(index).cloned()) else {
            return;
        };
        let replacement = self.expand(editor, hit.clone());
        editor.select_range(hit);
        editor.insert(&replacement);
        self.replaced = true;
        self.refresh(editor, true);
        self.step(editor, true);
    }

    /// Replaces every match in the document, as one undo step.
    ///
    /// Every match rather than the count's ten thousand: a count may stop where
    /// the reader has seen enough, but a command that says it replaced everything
    /// and stopped at the ten-thousandth would be lying.
    fn replace_all(&mut self, editor: &mut Editor) {
        let Some(search) = self.search() else {
            return;
        };
        let mut hits = search.find_all(&editor.doc);
        // The confinement the count already applies, so that Replace All over a
        // selection writes inside it: a bar that counts two hundred matches in
        // the region and replaces every match in the file answers a chip the
        // reader can see, and answers it wrongly.
        keep_within(&mut hits, self.within.as_ref(), editor.doc.len_chars());
        if hits.is_empty() {
            return;
        }
        // One copy of the document for the whole list rather than one per match:
        // a replace that copies the text it is rewriting turns a rewrite into a
        // freeze as soon as the matches run into the thousands.
        let texts = search.expand_all(&editor.doc, &hits, &self.replacement);
        let edits: Vec<(Range<usize>, String)> = hits.into_iter().zip(texts).collect();
        editor.replace_ranges(&edits);
        self.replaced = true;
        self.refresh(editor, true);
    }

    /// The pattern as a search, or `None` when there is no pattern yet.
    ///
    /// One matcher for the replacement, so that the text written can never be
    /// expanded against a pattern that matched something else -- which is what
    /// makes this the place regex arrives: the modes above are the literal ones,
    /// and a mode added here is a mode the count and the replacement both get.
    fn search(&self) -> Option<Search> {
        if self.query.is_empty() {
            return None;
        }
        Search::new(&self.query, self.options())
            .map(|search| search.words(self.words.clone()))
            .ok()
    }

    /// The options the marks on the row stand for.
    fn options(&self) -> SearchOptions {
        SearchOptions {
            case_sensitive: self.match_case,
            whole_word: self.whole_word,
            mode: self.mode,
            dot_matches_newline: self.dot_matches_newline,
        }
    }

    /// The text a replacement writes in place of `hit`.
    fn expand(&self, editor: &Editor, hit: Range<usize>) -> String {
        match self.search() {
            Some(search) => search.expand(&editor.doc, hit, &self.replacement),
            None => self.replacement.clone(),
        }
    }

    /// Flips the mark the focus is on, and counts what the new rule finds.
    fn flip(&mut self, editor: &Editor) {
        match self.focus {
            Focus::Case => self.match_case = !self.match_case,
            // The window's whole-word slot becomes `. matches newline` once the
            // pattern is a regular expression, because a whole word is not a
            // thing a regex has. Same slot here, same rule, and whole word keeps
            // the value it had for the modes that use it.
            Focus::Word if self.mode == SearchMode::Regex => {
                self.dot_matches_newline = !self.dot_matches_newline;
            }
            Focus::Word => self.whole_word = !self.whole_word,
            // The three modes are radios, not switches: a pattern is read one
            // way, and pressing the reading it already has is not a request to
            // read it as nothing.
            Focus::Normal => self.mode = SearchMode::Normal,
            Focus::Extended => self.mode = SearchMode::Extended,
            Focus::Regex => self.mode = SearchMode::Regex,
            Focus::Wrap => self.wrap = !self.wrap,
            Focus::Selection => self.flip_selection(editor),
            Focus::Bookmark => self.bookmark_lines = !self.bookmark_lines,
            Focus::Purge => self.purge_marks = !self.purge_marks,
            _ => return,
        }
        // The marks decide what matches, so the count in the bar is now wrong.
        self.retyped(editor);
    }

    /// Takes the selection as the search's region, or gives it up.
    ///
    /// The region is read once and kept while the mark is lit. Turning the mark
    /// on with nothing selected is refused and said out loud, rather than lit
    /// over an empty range that would find nothing.
    fn flip_selection(&mut self, editor: &Editor) {
        if self.in_selection {
            self.in_selection = false;
            self.within = None;
            return;
        }
        let range = editor.selection_start()..editor.selection_end();
        if range.is_empty() {
            let notice = self.tr("select the text to search in").to_string();
            self.notice = Some(notice);
            return;
        }
        self.in_selection = true;
        self.within = Some(range);
    }

    /// The pattern changed: recount, where recounting is cheap.
    fn retyped(&mut self, editor: &Editor) {
        self.refresh(editor, false);
    }

    /// Recomputes the hits, unless the document is large and this is not asked
    /// for outright.
    ///
    /// `force` is what Enter and `F3` pass: the user asked for an answer, so it
    /// is worth a pass over the file. Typing in a large file is not.
    fn refresh(&mut self, editor: &Editor, force: bool) {
        self.hits.clear();
        self.current = None;
        self.stale = true;
        self.seen = editor.doc.revision();
        self.error = None;
        if self.query.is_empty() || (!force && editor.is_large()) {
            return;
        }
        // Through `Search` rather than the editor's literal finder, because the
        // pattern may be read three ways and the count has to be the count for
        // the reading the row is showing. One matcher for the count and the
        // replacement both, so what is written can never be expanded against a
        // pattern that matched something else.
        match Search::new(&self.query, self.options())
            .map(|search| search.words(self.words.clone()))
        {
            Ok(search) => {
                // Asked for what the bar can show, not for the whole file: `alpha`
                // in a five megabyte document matches 106 142 times, and the ranges
                // for the hundred thousand the bar throws away were the larger half
                // of a keystroke typed in it.
                self.hits = search.find_all_capped(&editor.doc, MAX_HITS);
                // A new count is a new search, which is what the purge chip is
                // waiting for.
                self.fresh = true;
                keep_within(&mut self.hits, self.within.as_ref(), editor.doc.len_chars());
                self.hits.truncate(MAX_HITS);
                self.stale = false;
            }
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    /// Moves to the next hit, or the one before it, wrapping at the ends.
    ///
    /// With no hit stepped to yet the search starts from the selection, and
    /// falls off whichever end of the document that leaves: `F3` on a caret at
    /// the bottom of the file finds the one at the top, which is what a reader
    /// expects from a search that says `no match` nowhere else.
    pub fn step(&mut self, editor: &mut Editor, forward: bool) {
        // A step is a search: the pattern in the field is one the reader used,
        // and the shell writes the list out when the program ends.
        self.remember();
        if self.stale {
            self.refresh(editor, true);
        }
        if self.hits.is_empty() {
            return;
        }
        let stepped = match self.current {
            // From where the bar already is: one along, either way.
            Some(index) if forward => Some(index + 1),
            Some(index) => index.checked_sub(1),
            // The first step starts from the selection, and falls off whichever
            // end of the document that leaves.
            None if forward => {
                let from = editor.selection_end();
                self.hits.iter().position(|hit| hit.start >= from)
            }
            None => {
                let from = editor.selection_start();
                self.hits.iter().rposition(|hit| hit.end <= from)
            }
        };
        let index = match stepped.filter(|&index| index < self.hits.len()) {
            Some(index) => index,
            // Past an end: the other end with wrap on, and with wrap off a step
            // that does not happen -- jumping to the top would be the wrap it
            // was told not to do.
            None if self.wrap && forward => 0,
            None if self.wrap => self.hits.len() - 1,
            None => return,
        };
        self.current = Some(index);
        if let Some(hit) = self.hits.get(index) {
            let hit = hit.clone();
            editor.select_range(hit.clone());
            self.mark(editor, hit.start);
        }
    }

    /// Marks the line a match landed on, which is what `B` and `P` are about.
    ///
    /// The window's marks are highlights, and its Mark tab has a button that
    /// lays them down; a terminal has no highlight layer, so the two chips are
    /// read as the thing a terminal can keep -- a bookmark on the line, which
    /// the gutter already draws a dot for. `P` clears the previous search's
    /// bookmarks before the first match of a new one, so the dots left in the
    /// margin are the ones this pattern found.
    fn mark(&mut self, editor: &mut Editor, at: usize) {
        let fresh = std::mem::take(&mut self.fresh);
        if self.purge_marks && fresh {
            editor.doc.clear_bookmarks();
        }
        if !self.bookmark_lines {
            return;
        }
        let line = editor.doc.char_to_line(at);
        // Only when the line carries no mark already: the window marks a line
        // once however many matches it holds, and a toggle here would erase the
        // dot a second match on the same line had just put down.
        if !editor.doc.is_bookmarked(line) {
            editor.doc.toggle_bookmark(line);
        }
    }

    /// The pattern as it stands, for a message that has to quote it.
    pub fn pattern(&self) -> &str {
        &self.query
    }

    /// What a recording keeps of this bar: how the pattern is read, and whether
    /// the walk wraps.
    ///
    /// The hits are not part of it, because they describe the document as it was
    /// when the bar last searched; a macro replays against the document it has
    /// made by then, and reads the same options off the step.
    pub fn step_options(&self) -> (SearchOptions, bool) {
        (self.options(), self.wrap)
    }

    /// The matcher the bar would run with, for a command that reads the bar
    /// rather than the document: the results list's own four rows, which have to
    /// turn a row back into the match it came from.
    pub fn matcher(&self) -> Option<Search> {
        self.search()
    }

    /// A matcher for a pattern typed somewhere else, with this bar's options.
    ///
    /// "Find in these results" asks for a pattern of its own, and it is read
    /// with the same options as the search that filled the list: a reader who
    /// ticked Match case once did not mean it for one search only.
    pub fn matcher_for(&self, pattern: &str) -> Option<Search> {
        Search::new(pattern, self.options())
            .map(|search| search.words(self.words.clone()))
            .ok()
    }

    /// The text in the query field, which is the pattern those rows used.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Every match in `doc`, as results-list rows named after tab `tab`.
    ///
    /// Searched again from the document rather than read off the bar's own
    /// hits: those describe the frame the bar last searched, and a list that is
    /// about to be read is allowed to cost one pass. The rows come from
    /// `nn_shared` so a hit in an unsaved buffer is named the way the window
    /// names it.
    pub fn hits_in(&self, doc: &Document, tab: usize) -> Vec<Hit> {
        match self.search() {
            Some(search) => nn_shared::results::rows_in(doc, &search, tab),
            None => Vec::new(),
        }
    }

    /// What the match counter says, and whether it is bad news.
    fn count(&self) -> (String, bool) {
        if self.query.is_empty() {
            return (String::new(), false);
        }
        // A pattern that will not compile found nothing because it is not a
        // pattern. The window's rule for the words: a short complaint is the
        // compiler's own, and a long one is `bad regex`, because a count slot is
        // not a place to read a paragraph.
        if let Some(err) = &self.error {
            return if err.len() > 12 {
                (self.tr("bad regex").to_string(), true)
            } else {
                (err.clone(), true)
            };
        }
        if self.stale && self.hits.is_empty() {
            // A large file has not been searched yet: saying `no match` would be
            // a claim the bar has not earned.
            return (self.tr("press Enter").to_string(), false);
        }
        if self.hits.is_empty() {
            return (self.tr("no match").to_string(), true);
        }
        let n = self.current.map_or(0, |index| index + 1);
        (format!("{n}/{}", self.hits.len()), false)
    }

    /// Draws the bar's rows from `row` down: the pattern, and the replacement
    /// when the replace row is up.
    pub fn draw(&self, grid: &mut Grid, row: usize, width: usize) {
        self.draw_find_row(grid, row, 0, width, Tone::StatusBar);
        if self.replace {
            self.draw_replace_row(grid, row + 1, 0, width, Tone::StatusBar);
        }
    }

    /// Draws the search as a box over the text, the way the window's floating
    /// Search window floats.
    ///
    /// Hugging the top right corner of `area`, which is where a reader's eye
    /// already is for the tab strip and where the box covers the end of the
    /// lines rather than their beginnings. The rows inside are the bar's own,
    /// drawn by the same two functions, so a mark means the same thing in both
    /// presentations and there is no second copy to drift.
    pub fn draw_floating(&self, grid: &mut Grid, area: Rect) {
        if !self.open || !self.floating {
            return;
        }
        // Wide enough for the marks and a little of the pattern, and never wider
        // than the text with a strip of it still visible beside the box: a search
        // box that covered every row would be a bar with extra steps, and the
        // point of floating is that the text stays readable around it.
        let width = FLOAT_WIDTH.min(area.cols.saturating_sub(KEEP_VISIBLE));
        // Counted here rather than read from `rows`, which is zero for a floating
        // search by definition: that zero is what gives the row back to the text,
        // and reading it back would draw an empty box.
        let drawn = if self.replace { 2 } else { 1 };
        let height = drawn + 2;
        // A box narrower than the marks plus a few cells of pattern is not worth
        // drawing -- the marks are the search's controls, and clipping them would
        // hide the way to turn one on. Nothing is drawn there rather than a box
        // whose rows are written over each other, which is what a band on a
        // forty-column terminal already did.
        if width < MARKS_W + 16 || area.rows < height + 1 {
            return;
        }
        let left = area.left + area.cols - width;
        let top = area.top;
        draw_frame(grid, left, top, width, height);
        let caption: String = self
            .tr("Find:")
            .trim_end_matches(':')
            .chars()
            .take(width - 4)
            .collect();
        grid.text(top, left + 1, &caption, Tone::MenuHover);
        // The interior, one cell in from the frame on every side: the same two
        // drawers the band uses, so a mark means the same thing in both.
        let interior = width - 2;
        self.draw_find_row(grid, top + 1, left + 1, interior, Tone::Menu);
        if self.replace {
            self.draw_replace_row(grid, top + 2, left + 1, interior, Tone::Menu);
        }
    }

    /// Draws the replacement row: its field, and its two commands on the right.
    ///
    /// The commands are measured rather than assumed, because their words are
    /// translated: a language whose `Replace All` is twice as long still ends on
    /// the last column but one, and the field gives up the room instead.
    fn draw_replace_row(&self, grid: &mut Grid, row: usize, left: usize, width: usize, base: Tone) {
        for column in left..left + width {
            grid.put(row, column, ' ', base);
        }
        let label = self.tr("Replace:");
        let at = grid.text(row, left, label, base) + 1;
        let all_label = self.tr("Replace All");
        let replace_label = self.tr("Replace");
        let all_at = left + width.saturating_sub(1 + all_label.chars().count());
        let replace_at = all_at.saturating_sub(BUTTON_GAP + replace_label.chars().count());
        let field_end = replace_at.saturating_sub(1).max(at);
        let room = field_end.saturating_sub(at);
        let field: String = self.replacement.chars().take(room).collect();
        grid.text(row, at, &field, base);
        if self.focus == Focus::Replacement {
            let column = at + field.chars().count();
            if column < field_end {
                grid.put(row, column, ' ', Tone::Caret);
            }
        }
        // A window too narrow for the labels keeps the field and drops the two
        // commands rather than writing them over the text they belong beside.
        if replace_at >= at && all_at >= replace_at + replace_label.chars().count() {
            self.draw_button(grid, row, replace_at, replace_label, self.focus == Focus::Replace);
            self.draw_button(grid, row, all_at, all_label, self.focus == Focus::ReplaceAll);
        }
    }

    /// One of the replacement row's commands: the whole word in the caret's
    /// colours while Tab is standing on it.
    fn draw_button(&self, grid: &mut Grid, row: usize, at: usize, label: &str, focused: bool) {
        let tone = if focused { Tone::Caret } else { Tone::MenuHover };
        grid.text(row, at, label, tone);
    }

    /// Draws the pattern's row on `row`, edge to edge.
    ///
    /// The pattern takes what is left after the seven marks and the count, which
    /// are pinned to the right: a long pattern loses its tail rather than the
    /// number that says whether the search found anything.
    fn draw_find_row(&self, grid: &mut Grid, row: usize, left: usize, width: usize, base: Tone) {
        for column in left..left + width {
            grid.put(row, column, ' ', base);
        }
        // The label and the count are placed from the row's own left edge, so a
        // box and a band say the same thing at the same offset inside themselves.
        let label = self.tr("Find:");
        let at = grid.text(row, left, label, base) + 1;
        let (count, alert) = self.count();
        // The counter keeps a fixed width so that the marks do not jump about as
        // a count changes from `no match` to `1/2` and back while typing.
        let count_w = COUNT_W.max(count.chars().count() + 1);
        let marks_at = left + width.saturating_sub(count_w + MARKS_W);
        let field_end = marks_at.saturating_sub(1).max(at);
        // The field runs from `at` to the mark before the marks, so the count
        // and the marks keep their places however long the pattern is.
        let room = field_end.saturating_sub(at);
        let query: String = self.query.chars().take(room).collect();
        grid.text(row, at, &query, base);
        if self.focus == Focus::Query {
            // The caret, where the next character goes: the same block the text
            // area draws, so the two read as one editor.
            let column = at + query.chars().count();
            if column < field_end {
                grid.put(row, column, ' ', Tone::Caret);
            }
        }
        let columns = mark_columns(marks_at);
        // The window's third trick: the whole-word slot is `. matches newline`
        // when the pattern is a regex, which is why it has two marks and one
        // place to stand.
        let regex = self.mode == SearchMode::Regex;
        let marks = [
            ("Aa", self.match_case, Focus::Case),
            (
                if regex { "\\n" } else { "W" },
                if regex {
                    self.dot_matches_newline
                } else {
                    self.whole_word
                },
                Focus::Word,
            ),
            ("N", self.mode == SearchMode::Normal, Focus::Normal),
            ("E", self.mode == SearchMode::Extended, Focus::Extended),
            (".*", regex, Focus::Regex),
            // The window's own marks: an infinity for a search that keeps
            // going, and the white rectangle for the shape a selection makes.
            ("∞", self.wrap, Focus::Wrap),
            ("▭", self.in_selection, Focus::Selection),
            // The Mark tab in two cells: `B` bookmarks the line a match lands
            // on, `P` purges the previous search's bookmarks first.
            ("B", self.bookmark_lines, Focus::Bookmark),
            ("P", self.purge_marks, Focus::Purge),
        ];
        for (at, (mark, on, focus)) in columns.into_iter().zip(marks) {
            self.draw_mark(grid, row, at, mark, on, self.focus == focus);
        }
        let tone = if alert { Tone::Alert } else { base };
        grid.text(row, left + width - count.chars().count() - 1, &count, tone);
    }

    /// One mark, lit when it is on, greyed when it is off, and underlined by the
    /// caret's colours when the focus is standing on it.
    fn draw_mark(
        &self,
        grid: &mut Grid,
        row: usize,
        at: usize,
        mark: &str,
        on: bool,
        focused: bool,
    ) {
        if focused {
            grid.put(row, at.saturating_sub(1), ' ', Tone::Caret);
        }
        let tone = if focused {
            Tone::Caret
        } else if on {
            Tone::MenuHover
        } else {
            Tone::Gutter
        };
        grid.text(row, at, mark, tone);
    }
}

/// The columns between the two commands on the replacement row.
const BUTTON_GAP: usize = 2;

/// The cells the nine marks take up: `Aa W  N E .* ∞ ▭  B P`, and
/// the space that separates them from the pattern.
///
/// The word slot keeps two columns of its own because its regex mark, `\n`, is
/// two characters: a row whose marks moved by one when the pattern changed
/// reading would be a row that shuffles under the reader's hand.
const MARKS_W: usize = 21 + 1;

/// The cells the counter keeps: the longest word it can hold, `no match`, and
/// the column after it.
const COUNT_W: usize = 8 + 1;

/// Where the nine marks start, given the column the marks begin at.
///
/// `Aa` and `W` say what matches; `N`, `E` and `.*` say how the pattern is read;
/// `∞` and `▭` say where the search may go; `B` and `P` say what a match leaves
/// behind. The wider gaps between the groups are where the word slot's second
/// column falls in a literal reading.
fn mark_columns(marks_at: usize) -> [usize; 9] {
    [
        marks_at,
        marks_at + 3,
        marks_at + 6,
        marks_at + 8,
        marks_at + 10,
        marks_at + 13,
        marks_at + 15,
        marks_at + 18,
        marks_at + 20,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::Document;

    /// An editor on `text`, with the caret at the start.
    fn editor(text: &str) -> Editor {
        Editor::new(Document::from_text(text))
    }

    /// Types `text` into the open bar.
    fn type_in(bar: &mut Find, editor: &mut Editor, text: &str) {
        for ch in text.chars() {
            bar.handle(Key::Char(ch), editor);
        }
    }

    #[test]
    fn a_pasted_pattern_loses_the_line_break_and_says_how_many() {
        let mut editor = editor("alpha beta\n");
        let mut bar = Find::new();
        bar.open(&editor);
        let pasted = bar.insert_paste("alpha\nbeta\r\n", &mut editor);
        // The field is one line: the two newlines and the carriage return have
        // nowhere to go, and the count is what the shell says out loud.
        assert_eq!(bar.pattern(), "alphabeta");
        assert!(pasted.inserted);
        assert_eq!(pasted.dropped, 3);
        assert_eq!(bar.hits_in(&editor.doc, 0).len(), 0, "alphabeta is not there");
        // A paste onto a mark is not a paste into a field, and it is refused
        // whole rather than typed into nothing.
        bar.handle(Key::Tab, &mut editor);
        let refused = bar.insert_paste("gamma", &mut editor);
        assert!(!refused.inserted);
        assert_eq!(refused.dropped, 5);
        assert_eq!(bar.pattern(), "alphabeta", "the pattern is untouched");
    }

    #[test]
    fn the_pattern_field_walks_what_was_searched_for_before() {
        let mut editor = editor("one two one\n");
        let mut bar = Find::new();
        bar.set_history(vec!["first".into(), "second".into()], Vec::new());
        bar.open(&editor);
        // Something typed and not yet searched for, to be given back at the end.
        type_in(&mut bar, &mut editor, "half");
        bar.handle(Key::Ctrl('p'), &mut editor);
        assert_eq!(bar.pattern(), "first");
        assert!(bar.on_history());
        // Older, and the oldest is where the walk stops.
        bar.handle(Key::Ctrl('p'), &mut editor);
        assert_eq!(bar.pattern(), "second");
        bar.handle(Key::Ctrl('p'), &mut editor);
        assert_eq!(bar.pattern(), "second");
        // Forward again, and past the newest the typed text comes back.
        bar.handle(Key::Ctrl('n'), &mut editor);
        assert_eq!(bar.pattern(), "first");
        assert!(bar.on_history());
        bar.handle(Key::Ctrl('n'), &mut editor);
        assert_eq!(bar.pattern(), "half");
        assert!(!bar.on_history());
        // Typing ends the walk: what follows is the reader's own text.
        bar.handle(Key::Ctrl('p'), &mut editor);
        bar.handle(Key::Char('x'), &mut editor);
        assert!(!bar.on_history());
        assert_eq!(bar.pattern(), "firstx");
    }

    #[test]
    fn a_highlighted_word_fills_the_field_and_a_bare_caret_leaves_it_alone() {
        let mut editor = editor("alpha beta\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "remembered");
        bar.close();
        // The caret inside a word and nothing selected: the field keeps the
        // pattern it had. Filling it with the word under the caret is what
        // Notepad++ does not do, and doing it would throw away a pattern the
        // reader had typed and meant to use again.
        editor.select_range(6..6);
        bar.open(&editor);
        assert_eq!(bar.pattern(), "remembered");
        // A word the reader has highlighted is the word they meant, and there
        // the field is filled: one Ctrl+F instead of a retyped word.
        bar.close();
        editor.select_range(6..10);
        bar.open(&editor);
        assert_eq!(bar.pattern(), "beta");
    }

    #[test]
    fn the_entry_the_field_is_showing_can_be_deleted() {
        let mut editor = editor("one\n");
        let mut bar = Find::new();
        bar.set_history(vec!["kept".into(), "doomed".into()], Vec::new());
        bar.open(&editor);
        // Nothing from the history: Delete is not the bar's key.
        assert!(!bar.handle(Key::Delete, &mut editor));
        bar.handle(Key::Ctrl('p'), &mut editor);
        bar.handle(Key::Ctrl('p'), &mut editor);
        assert_eq!(bar.pattern(), "doomed");
        // Deleted from the list, kept in the field, and said out loud.
        assert!(bar.handle(Key::Delete, &mut editor));
        assert_eq!(bar.history(), ["kept"]);
        assert_eq!(bar.pattern(), "doomed");
        assert!(!bar.on_history());
        let notice = bar.take_notice().expect("a word about it");
        assert!(notice.contains("doomed"), "{notice}");
        // A search files the pattern again, which is what the window does: the
        // text is still in the field, and searching for it makes it an entry.
        bar.step(&mut editor, true);
        assert_eq!(bar.history(), ["doomed", "kept"]);
    }

    #[test]
    fn the_replacement_field_has_its_own_history() {
        let mut editor = editor("one\n");
        let mut bar = Find::new();
        bar.set_history(Vec::new(), vec!["text".into()]);
        bar.open_replace(&editor);
        // The pattern field has nothing to walk, so the chord does nothing.
        bar.handle(Key::Ctrl('p'), &mut editor);
        assert_eq!(bar.pattern(), "");
        // The replacement field walks its own list, and its Delete takes from it.
        bar.handle(Key::Tab, &mut editor);
        for _ in 0..9 {
            bar.handle(Key::Tab, &mut editor);
        }
        bar.handle(Key::Ctrl('p'), &mut editor);
        assert_eq!(bar.replacement, "text");
        assert!(bar.handle(Key::Delete, &mut editor));
        assert!(bar.replacement_history().is_empty());
        assert_eq!(bar.replacement, "text");
    }

    #[test]
    fn a_floating_search_takes_no_row_and_draws_itself_in_a_box() {
        let mut editor = editor("one two one\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "one");
        // Docked: one row above the status line, and the count is on it. The
        // count is relative to the caret, which is on the first line, so the
        // pattern's matches are still ahead of it: none behind, two in front.
        assert_eq!(bar.rows(), 1);
        let mut band = Grid::new(60, 3);
        bar.draw(&mut band, 0, 60);
        let row: String = (0..60).map(|column| band.get(0, column).ch).collect();
        assert!(row.starts_with("Find: one"), "{row:?}");
        assert!(row.trim_end().ends_with("0/2"), "{row:?}");
        // Floating: no row at all -- that is what gives it back to the document --
        // and the same row of content inside a frame instead.
        bar.set_floating(true);
        assert_eq!(bar.rows(), 0);
        let mut boxed = Grid::new(60, 6);
        bar.set_floating(false);
        let area = Rect {
            top: 0,
            left: 0,
            rows: 6,
            cols: 60,
        };
        bar.set_floating(true);
        bar.draw_floating(&mut boxed, area);
        let frame: Vec<String> = (0..3)
            .map(|row| (0..60).map(|column| boxed.get(row, column).ch).collect())
            .collect();
        assert!(frame[0].contains('\u{250c}'), "{frame:?}");
        assert!(frame[0].contains("Find"), "the caption is on the rule: {frame:?}");
        assert!(frame[1].trim_start().starts_with('\u{2502}'), "{frame:?}");
        assert!(frame[2].contains('\u{2518}'), "{frame:?}");
        // The pattern, the marks and the count came with it, at the box's own
        // offset rather than the screen's.
        assert!(frame[1].contains("Find: one"), "{frame:?}");
        assert!(frame[1].contains("Aa"), "{frame:?}");
        assert!(frame[1].contains("0/2"), "{frame:?}");
        // A closed bar floats nowhere, and a search wider than the text it
        // floats over is left undrawn rather than written off the screen.
        bar.close();
        let mut empty = Grid::new(60, 6);
        bar.set_floating(true);
        bar.draw_floating(&mut empty, area);
        let drawn: String = (0..6)
            .map(|row| (0..60).map(|column| empty.get(row, column).ch).collect::<String>())
            .collect();
        assert!(drawn.trim().is_empty(), "{drawn:?}");
        bar.open(&editor);
        let mut narrow = Grid::new(24, 6);
        let small = Rect {
            top: 0,
            left: 0,
            rows: 6,
            cols: 24,
        };
        bar.draw_floating(&mut narrow, small);
        let drawn: String = (0..6)
            .map(|row| (0..24).map(|column| narrow.get(row, column).ch).collect::<String>())
            .collect();
        // Too narrow to hold the marks: nothing is drawn rather than a box whose
        // rows are written over each other.
        assert!(drawn.trim().is_empty(), "{drawn:?}");
    }

    #[test]
    fn a_pattern_counts_its_matches_and_enter_walks_them() {
        let mut editor = editor("one two one\ntwo one\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "one");
        assert_eq!(bar.count().0, "0/3", "{:?}", bar.hits);
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(editor.selection_start(), 0);
        assert_eq!(bar.count().0, "1/3");
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(editor.selection_start(), 8);
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(editor.selection_start(), 16);
        // Past the last one the search wraps to the first: a count that says
        // `no match` nowhere else has to mean what it says.
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(editor.selection_start(), 0);
        assert_eq!(bar.count().0, "1/3");
        // And Up walks back, wrapping the same way.
        bar.handle(Key::Up, &mut editor);
        assert_eq!(editor.selection_start(), 16);
        assert_eq!(bar.count().0, "3/3");
    }

    #[test]
    fn the_two_marks_change_what_is_found() {
        let mut editor = editor("Foo foo FOO food\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "foo");
        assert_eq!(bar.hits.len(), 4, "{:?}", bar.hits);
        // Tab stands on the match-case mark, and Space flips it.
        bar.handle(Key::Tab, &mut editor);
        assert_eq!(bar.focus, Focus::Case);
        bar.handle(Key::Char(' '), &mut editor);
        assert!(bar.match_case);
        assert_eq!(bar.hits.len(), 2, "case still folded: {:?}", bar.hits);
        // The same for whole word, which is what `food` was failing.
        bar.handle(Key::Tab, &mut editor);
        bar.handle(Key::Char(' '), &mut editor);
        assert!(bar.whole_word);
        assert_eq!(bar.hits.len(), 1);
        assert_eq!(bar.hits[0].start, 4);
        // And back round to the field with Tab -- past the three mode marks and
        // the two chips of the marks tab -- where a space is a space.
        for _ in 0..8 {
            bar.handle(Key::Tab, &mut editor);
        }
        assert_eq!(bar.focus, Focus::Query);
        bar.handle(Key::Char(' '), &mut editor);
        assert_eq!(bar.query, "foo ");
    }

    #[test]
    fn escape_closes_and_leaves_the_match_selected() {
        let mut editor = editor("alpha beta\nalpha\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "alpha");
        // Typing counts but does not move the selection, as in the window. The
        // caret stands on the first match, so the first Enter is that match.
        assert_eq!(editor.selection_start(), 0);
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(editor.selection_start(), 0);
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(editor.selection_start(), 11);
        assert!(bar.handle(Key::Escape, &mut editor));
        assert!(!bar.is_open());
        assert_eq!(editor.selection_start(), 11);
        // The pattern is kept, and the hits are not: F3 asks the document as it
        // is now rather than as it was.
        assert_eq!(bar.query, "alpha");
        assert!(bar.hits.is_empty());
        bar.step(&mut editor, true);
        // The caret is at the end of the second match, so the next one is the
        // first: a search that wraps.
        assert_eq!(editor.selection_start(), 0);
    }

    #[test]
    fn no_match_says_so_and_a_key_the_bar_does_not_want_goes_back() {
        let mut editor = editor("alpha\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "zulu");
        assert_eq!(bar.count(), ("no match".to_string(), true));
        // Enter with nothing to step to leaves the caret alone.
        let caret = editor.caret();
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(editor.caret(), caret);
        // A chord is the shell's: the bar reports that it did not take it.
        assert!(!bar.handle(Key::Ctrl('s'), &mut editor));
        assert!(!bar.handle(Key::Left, &mut editor));
        // An empty pattern counts nothing at all rather than zero.
        let mut bar = Find::new();
        bar.open(&editor);
        assert_eq!(bar.count().0, "");
    }

    #[test]
    fn the_four_options_are_reported_as_the_marks_stand() {
        let mut editor = editor("one ONE\n");
        let mut bar = Find::new();
        // A fresh bar: case off, whole word off, plain reading, wrap on.
        assert_eq!(bar.remembered(), (false, false, SearchMode::Normal, true));
        bar.open(&editor);
        // Tab walks the marks in the row's order: case, word, the three
        // readings, then wrap.
        for _ in 0..3 {
            bar.handle(Key::Tab, &mut editor);
            bar.handle(Key::Char(' '), &mut editor);
        }
        // The loop left the focus on a reading; walk past it to `.*`.
        bar.handle(Key::Tab, &mut editor);
        bar.handle(Key::Tab, &mut editor);
        bar.handle(Key::Char(' '), &mut editor);
        bar.handle(Key::Tab, &mut editor);
        assert_eq!(bar.remembered(), (true, true, SearchMode::Regex, true));
        bar.handle(Key::Char(' '), &mut editor);
        assert_eq!(bar.remembered(), (true, true, SearchMode::Regex, false));
        // And what a restart hands back goes in the same way.
        bar.set_remembered(false, false, SearchMode::Normal, true);
        assert_eq!(bar.remembered(), (false, false, SearchMode::Normal, true));
    }

    #[test]
    fn the_marks_and_the_count_hold_their_places_on_the_row() {
        let mut editor = editor("one one\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "one");
        let row = drawn(&bar, 48);
        assert!(row.starts_with("Find: one"), "{row:?}");
        // `Aa W  N E .* ∞ ▭  B P`, then the counter, which ends at the
        // last column but one so nothing is written where a terminal would wrap.
        // Counted in characters: three of the marks are not ASCII.
        let marks: String = row.chars().skip(17).take(21).collect();
        assert_eq!(marks, "Aa W  N E .* ∞ ▭  B P", "{row:?}");
        assert!(row.ends_with(" 0/2 "), "{row:?}");
        // A pattern longer than the room keeps its head and loses its tail, and
        // neither the marks nor the counter move to make space for it.
        type_in(&mut bar, &mut editor, " abcdefghijklmnop");
        let row = drawn(&bar, 48);
        assert!(row.starts_with("Find: one abc"), "{row:?}");
        let marks: String = row.chars().skip(17).take(21).collect();
        assert_eq!(marks, "Aa W  N E .* ∞ ▭  B P", "{row:?}");
        assert!(row.ends_with(" no match "), "{row:?}");
    }

    #[test]
    fn ctrl_h_opens_the_replace_row_and_tab_walks_its_controls() {
        let editor = editor("one\n");
        let mut bar = Find::new();
        assert_eq!(bar.rows(), 0, "a closed bar takes no rows");
        bar.open_replace(&editor);
        assert_eq!(bar.rows(), 2, "the replacement is a row of its own");
        // Tab reads down the bar: the pattern's row, then the replacement's.
        let mut order = Vec::new();
        for _ in 0..13 {
            bar.focus = bar.next_focus();
            order.push(bar.focus);
        }
        assert_eq!(
            order,
            vec![
                Focus::Case,
                Focus::Word,
                Focus::Normal,
                Focus::Extended,
                Focus::Regex,
                Focus::Wrap,
                Focus::Selection,
                Focus::Bookmark,
                Focus::Purge,
                Focus::Replacement,
                Focus::Replace,
                Focus::ReplaceAll,
                Focus::Query,
            ]
        );
        // Find mode closes the row again, and keeps what was typed in it.
        bar.open(&editor);
        assert_eq!(bar.rows(), 1);
        assert_eq!(bar.next_focus(), Focus::Case);
    }

    #[test]
    fn enter_in_the_replacement_field_replaces_the_match_and_walks_on() {
        let mut editor = editor("one two one\n");
        let mut bar = Find::new();
        bar.open_replace(&editor);
        type_in(&mut bar, &mut editor, "one");
        // Nothing has been stepped to yet, so the first press replaces the match
        // the first Enter would have chosen.
        bar.focus = Focus::Replacement;
        type_in(&mut bar, &mut editor, "1");
        assert!(bar.handle(Key::Enter, &mut editor));
        assert_eq!(editor.doc.text().as_str(), "1 two one\n");
        assert!(bar.replaced, "the shell was not told the document changed");
        // And it has walked on to the match that is left.
        assert_eq!(editor.selection_start(), 6);
        assert!(bar.handle(Key::Enter, &mut editor));
        assert_eq!(editor.doc.text().as_str(), "1 two 1\n");
        // A space is a space in this field, a press in the pattern's marks.
        bar.handle(Key::Char(' '), &mut editor);
        assert_eq!(bar.replacement, "1 ");
        assert_eq!(bar.count().0, "no match");
    }

    #[test]
    fn the_replace_command_and_ctrl_r_replace_one_match() {
        let mut editor = editor("a b a b\n");
        let mut bar = Find::new();
        bar.open_replace(&editor);
        type_in(&mut bar, &mut editor, "a");
        bar.focus = Focus::Replacement;
        type_in(&mut bar, &mut editor, "x");
        bar.focus = Focus::Replace;
        assert!(bar.handle(Key::Char(' '), &mut editor), "Space presses it");
        assert_eq!(editor.doc.text().as_str(), "x b a b\n");
        // Ctrl+R is the window's own chord for the same thing, from any focus.
        assert!(bar.handle(Key::Ctrl('r'), &mut editor));
        assert_eq!(editor.doc.text().as_str(), "x b x b\n");
    }

    #[test]
    fn a_conditional_replacement_asks_whether_the_group_took_part() {
        // `(?1yes:no)` is the one entry of the manual's replacement table that
        // asks the match a question rather than inserting part of it: the `a`
        // earns group one and the `b` does not, so one line answers both branches.
        // The bar hands the replacement over untouched, which is what this pins.
        let mut editor = editor("a b\n");
        let mut bar = Find::new();
        bar.open_replace(&editor);
        type_in(&mut bar, &mut editor, "(a)|(b)");
        bar.focus = Focus::Regex;
        bar.handle(Key::Char(' '), &mut editor);
        assert_eq!(bar.mode, SearchMode::Regex);
        bar.focus = Focus::Replacement;
        type_in(&mut bar, &mut editor, "(?1yes:no)");
        bar.replace_all(&mut editor);
        assert_eq!(editor.doc.text().as_str(), "yes no\n");
        // One undo takes the whole replacement back, branches and all.
        assert!(editor.undo());
        assert_eq!(editor.doc.text().as_str(), "a b\n");
    }

    #[test]
    fn replace_all_replaces_every_match_as_one_undo_step() {
        let mut editor = editor("one two one\nthree one\n");
        let mut bar = Find::new();
        bar.open_replace(&editor);
        type_in(&mut bar, &mut editor, "one");
        bar.focus = Focus::Replacement;
        type_in(&mut bar, &mut editor, "1");
        bar.handle(Key::Tab, &mut editor);
        assert_eq!(bar.focus, Focus::Replace);
        bar.handle(Key::Tab, &mut editor);
        assert_eq!(bar.focus, Focus::ReplaceAll);
        assert!(bar.handle(Key::Enter, &mut editor));
        assert_eq!(editor.doc.text().as_str(), "1 two 1\nthree 1\n");
        assert_eq!(bar.count().0, "no match", "the pattern is gone now");
        assert!(editor.undo());
        assert_eq!(editor.doc.text().as_str(), "one two one\nthree one\n");
    }

    #[test]
    fn an_edit_under_the_bar_stales_its_count() {
        // The bar holds character ranges. An edit it did not make -- here a
        // shell-side insert above every match -- moves them, and the count in
        // the row goes on naming a document that no longer exists until the
        // frame compares revisions.
        let mut editor = editor("one one one\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "one");
        assert!(!bar.stale);
        assert_eq!(bar.hits.len(), 3);
        editor.select_range(0..0);
        editor.insert("xx ");
        assert_eq!(editor.doc.text().as_str(), "xx one one one\n");
        bar.invalidate_if_moved(&editor.doc);
        assert!(bar.stale, "the count outlived the document it counted");
        // The next step counts again, and lands on the matches where they are
        // now rather than where they were.
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(bar.hits, vec![3..6, 7..10, 11..14]);
        assert_eq!(bar.count().0, "1/3");
        assert_eq!(editor.selection_start(), 3);
    }

    #[test]
    fn a_replace_after_a_shell_edit_writes_on_the_match_and_not_on_its_ghost() {
        // The dangerous half of the same staleness: Replace took the range the
        // count had cached, so an edit above it turned `Replace` into a command
        // that overwrote three characters of unrelated text.
        let mut editor = editor("one two\n");
        let mut bar = Find::new();
        bar.open_replace(&editor);
        type_in(&mut bar, &mut editor, "one");
        bar.focus = Focus::Replacement;
        type_in(&mut bar, &mut editor, "1");
        bar.step(&mut editor, true);
        assert_eq!(editor.selection_start(), 0);
        editor.select_range(0..0);
        editor.insert("XYZ ");
        assert_eq!(editor.doc.text().as_str(), "XYZ one two\n");
        bar.invalidate_if_moved(&editor.doc);
        bar.focus = Focus::Replace;
        assert!(bar.handle(Key::Enter, &mut editor));
        assert_eq!(
            editor.doc.text().as_str(),
            "XYZ 1 two\n",
            "the replacement landed on the range the edit had moved"
        );
    }

    #[test]
    fn replace_all_writes_inside_the_selection_and_nowhere_else() {
        // The count already confines itself to the region the In-selection mark
        // names; Replace All did not, so a bar reading `1/2` over a region
        // replaced every match in the file anyway. The window's bar has always
        // filtered, and the two front-ends answer the same mark the same way.
        let mut editor = editor("one two one\nthree one\n");
        editor.select_range(4..13); // "two one\n" -- the two matches further down stay put.
        let mut bar = Find::new();
        bar.open_replace(&editor);
        type_in(&mut bar, &mut editor, "one");
        bar.focus = Focus::Selection;
        bar.handle(Key::Char(' '), &mut editor);
        assert!(bar.in_selection);
        assert_eq!(bar.within, Some(4..13));
        bar.focus = Focus::Replacement;
        type_in(&mut bar, &mut editor, "1");
        bar.replace_all(&mut editor);
        assert_eq!(
            editor.doc.text().as_str(),
            "one two 1\nthree one\n",
            "the replacement wrote outside the region"
        );
        // And the count keeps agreeing with what the command does.
        assert_eq!(bar.count().0, "no match");
    }

    #[test]
    fn the_replacement_row_is_drawn_under_the_find_row() {
        let mut editor = editor("one one\n");
        let mut bar = Find::new();
        bar.open_replace(&editor);
        type_in(&mut bar, &mut editor, "one");
        bar.focus = Focus::Replacement;
        type_in(&mut bar, &mut editor, "abc");
        // Wide enough for the pattern's field as well as the nine marks: the
        // marks take twenty-two cells of the row's right-hand end.
        let rows = drawn_rows(&bar, 46, 2);
        assert!(rows[0].starts_with("Find: one"), "{:?}", rows);
        assert!(rows[1].starts_with("Replace: abc"), "{:?}", rows);
        // The two commands are pinned to the right, one column from the edge,
        // and the field gives up its room to them rather than the other way
        // round.
        assert_eq!(&rows[1][25..32], "Replace", "{:?}", rows[1]);
        assert_eq!(&rows[1][34..45], "Replace All", "{:?}", rows[1]);
        // Standing on a command lights the whole word, and nothing else moves.
        bar.focus = Focus::ReplaceAll;
        let rows = drawn_rows(&bar, 46, 2);
        assert_eq!(&rows[1][34..45], "Replace All", "{:?}", rows[1]);
        // A window too narrow for the labels keeps the field's label alone.
        let narrow = drawn_rows(&bar, 20, 2);
        assert!(narrow[1].starts_with("Replace:"), "{:?}", narrow);
        assert!(!narrow[1].contains("Replace All"), "{:?}", narrow);
    }

    #[test]
    fn the_three_mode_marks_change_how_the_pattern_is_read() {
        // `a.c` is three characters to a literal search and three to a regex,
        // but only the regex reads the dot as any one character.
        let mut editor = editor("a.c abc\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "a.c");
        assert_eq!(bar.count().0, "0/1", "{:?}", bar.hits);
        // Standing on `.*` and pressing it reads the pattern as a regex.
        bar.focus = Focus::Regex;
        bar.handle(Key::Char(' '), &mut editor);
        assert_eq!(bar.mode, SearchMode::Regex);
        assert_eq!(bar.count().0, "0/2", "{:?}", bar.hits);
        // Pressing the mark that is already lit leaves it lit: the three are
        // radios, not switches.
        bar.handle(Key::Char(' '), &mut editor);
        assert_eq!(bar.mode, SearchMode::Regex);
        // Normal is the literal reading again.
        bar.focus = Focus::Normal;
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(bar.mode, SearchMode::Normal);
        assert_eq!(bar.count().0, "0/1", "{:?}", bar.hits);
    }

    #[test]
    fn an_extended_pattern_reads_an_escape_the_normal_one_does_not() {
        // The document holds a tab; the pattern holds a backslash and a `t`.
        let mut editor = editor("a\tb\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "a\\tb");
        // Typing the escape switched the reading on its own, so the tab is what
        // the bar found.
        assert_eq!(bar.mode, SearchMode::Extended);
        assert_eq!(bar.count().0, "0/1", "{:?}", bar.hits);
        // Asking for the literal reading finds nothing here: `\t` as two
        // characters is not in the document.
        bar.focus = Focus::Normal;
        bar.handle(Key::Char(' '), &mut editor);
        assert_eq!(bar.mode, SearchMode::Normal);
        assert_eq!(bar.count().0, "no match", "{:?}", bar.hits);
    }

    #[test]
    fn the_word_mark_becomes_dot_matches_newline_once_a_regex_is_read() {
        let mut editor = editor("a\nb\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "a.b");
        // In the literal readings the mark is whole word, and `a.b` is not in
        // the document at all.
        bar.focus = Focus::Word;
        bar.handle(Key::Char(' '), &mut editor);
        assert!(bar.whole_word);
        assert!(bar.hits.is_empty());
        bar.focus = Focus::Regex;
        bar.handle(Key::Char(' '), &mut editor);
        // Now the same slot is `. matches newline`, still off: a dot stops at
        // the line ending, which is what the default is for.
        assert!(bar.whole_word, "whole word lost its value for the other modes");
        assert!(!bar.dot_matches_newline);
        assert!(bar.hits.is_empty(), "{:?}", bar.hits);
        bar.focus = Focus::Word;
        bar.handle(Key::Char(' '), &mut editor);
        assert!(bar.dot_matches_newline);
        assert_eq!(bar.hits.len(), 1, "{:?}", bar.hits);
    }

    #[test]
    fn a_pattern_that_will_not_compile_says_so_and_finds_nothing() {
        let mut editor = editor("abc\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "a[");
        bar.focus = Focus::Regex;
        bar.handle(Key::Char(' '), &mut editor);
        assert_eq!(bar.mode, SearchMode::Regex);
        assert!(bar.hits.is_empty());
        // The compiler's message is long, so the count slot says the short word
        // the window uses, and says it as bad news.
        assert_eq!(bar.count(), ("bad regex".to_string(), true));
        // A pattern that compiles again clears it, and counting comes back.
        bar.focus = Focus::Query;
        bar.handle(Key::Backspace, &mut editor);
        assert_eq!(bar.count().0, "0/1");
    }

    #[test]
    fn walking_past_the_end_wraps_or_stops_where_the_mark_says() {
        let mut editor = editor("one two one\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "one");
        // Wrap is on by default: the third Enter comes round to the first match.
        bar.handle(Key::Enter, &mut editor);
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(editor.selection_start(), 8);
        bar.handle(Key::Enter, &mut editor);
        assert_eq!(editor.selection_start(), 0);
        // With the mark off the search stops at the last match instead, because
        // jumping to the first would be the wrap it was told not to do.
        bar.focus = Focus::Wrap;
        bar.handle(Key::Char(' '), &mut editor);
        assert!(!bar.wrap);
        // The arrows walk from any focus, where Enter would press the mark the
        // focus is still standing on.
        for _ in 0..3 {
            bar.handle(Key::Down, &mut editor);
        }
        assert_eq!(editor.selection_start(), 8, "the search wrapped anyway");
        assert_eq!(bar.count().0, "2/2", "the count moved off the last match");
    }

    #[test]
    fn opening_over_a_long_block_lights_the_selection_mark_by_itself() {
        // The manual's rule: more than 1024 characters, and the region is what
        // the search gets, because a pattern that long is not a pattern.
        let text = "x".repeat(2000);
        let mut ed = editor(&text);
        ed.select_range(0..2000);
        let mut bar = Find::new();
        bar.open(&ed);
        assert!(bar.in_selection, "the mark stayed off over 2000 characters");
        assert_eq!(bar.within, Some(0..2000));
        // A word is the other half of the same rule, so it goes in the field and
        // the mark stays off.
        let mut word = editor("one two");
        word.select_range(0..3);
        let mut other = Find::new();
        other.open(&word);
        assert!(!other.in_selection);
        assert_eq!(other.query, "one");
    }

    #[test]
    fn an_escape_typed_into_the_pattern_switches_the_reading() {
        let mut ed = editor("one\ntwo\n");
        let mut bar = Find::new();
        bar.open(&ed);
        assert_eq!(bar.mode, SearchMode::Normal);
        type_in(&mut bar, &mut ed, "one");
        assert_eq!(bar.mode, SearchMode::Normal, "a plain word switched");
        // The keystroke that completes `\n` switches, and what the bar finds is
        // the line break rather than the two characters.
        type_in(&mut bar, &mut ed, r"\n");
        assert_eq!(bar.mode, SearchMode::Extended);
        assert_eq!(bar.count().0, "0/1", "{:?}", bar.hits);
        // A backslash that starts nothing Extended reads is a character: a path
        // stays a path and the reading stays where it was.
        let mut path = editor("C:\\path");
        let mut other = Find::new();
        other.open(&path);
        type_in(&mut other, &mut path, r"C:\path");
        assert_eq!(other.mode, SearchMode::Normal);
        assert_eq!(other.count().0, "0/1", "{:?}", other.hits);
    }

    #[test]
    fn the_selection_mark_confines_the_search_to_what_was_selected() {
        let mut editor = editor("one two one\nthree one\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "one");
        assert_eq!(bar.count().0, "0/3");
        // Three matches, one of them inside `two one`.
        editor.select_range(4..11);
        bar.focus = Focus::Selection;
        bar.handle(Key::Char(' '), &mut editor);
        assert!(bar.in_selection);
        assert_eq!(bar.count().0, "0/1", "{:?}", bar.hits);
        assert_eq!(bar.hits[0], 8..11, "{:?}", bar.hits);
        // The mark is a switch: pressing it again gives the whole document back.
        bar.handle(Key::Char(' '), &mut editor);
        assert!(!bar.in_selection);
        assert_eq!(bar.count().0, "0/3", "{:?}", bar.hits);
    }

    #[test]
    fn the_selection_mark_refuses_to_light_over_nothing_and_says_why() {
        let mut editor = editor("one\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "one");
        bar.focus = Focus::Selection;
        bar.handle(Key::Char(' '), &mut editor);
        assert!(!bar.in_selection, "the mark lit over an empty range");
        // A mark that does nothing when it is pressed looks broken, so the bar
        // hands the shell a sentence to put on its own line.
        assert_eq!(
            bar.take_notice().as_deref(),
            Some("select the text to search in")
        );
        assert_eq!(bar.take_notice(), None, "the notice came twice");
        // And pressing it again with a selection does light it.
        editor.select_range(0..3);
        bar.handle(Key::Char(' '), &mut editor);
        assert!(bar.in_selection);
    }

    #[test]
    fn the_regex_reading_puts_its_own_mark_in_the_word_slot() {
        let mut editor = editor("a.b\n");
        let mut bar = Find::new();
        bar.open(&editor);
        let row = drawn(&bar, 40);
        let word: String = row.chars().skip(12).take(2).collect();
        assert_eq!(word, "W ", "{row:?}");
        bar.focus = Focus::Regex;
        bar.handle(Key::Char(' '), &mut editor);
        let row = drawn(&bar, 40);
        let word: String = row.chars().skip(12).take(2).collect();
        assert_eq!(word, "\\n", "{row:?}");
        let regex: String = row.chars().skip(19).take(2).collect();
        assert_eq!(regex, ".*", "{row:?}");
    }

    #[test]
    fn the_bookmark_chip_marks_the_line_a_match_lands_on() {
        let mut editor = editor("one one\none\n");
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "one");
        // Off until it is pressed, as the window's Mark tab is: a search that
        // filled the margin without being asked would be a search tidying up
        // after itself.
        assert!(!bar.bookmark_lines);
        bar.focus = Focus::Bookmark;
        bar.handle(Key::Char(' '), &mut editor);
        assert!(bar.bookmark_lines);
        bar.step(&mut editor, true);
        assert!(editor.doc.is_bookmarked(0), "the first match marked nothing");
        assert_eq!(editor.doc.bookmark_count(), 1);
        // Two matches on one line are one dot, not a toggle that erases it.
        bar.step(&mut editor, true);
        assert!(editor.doc.is_bookmarked(0), "the dot was toggled off again");
        assert_eq!(editor.doc.bookmark_count(), 1);
        // The third match is on the line below, which gets a dot of its own.
        bar.step(&mut editor, true);
        assert!(editor.doc.is_bookmarked(1));
        assert_eq!(editor.doc.bookmark_count(), 2);
    }

    #[test]
    fn the_purge_chip_drops_the_previous_searchs_marks_before_this_one() {
        let mut editor = editor("one\ntwo\nthree\none\n");
        // A dot the search before this one left behind.
        editor.doc.toggle_bookmark(2);
        let mut bar = Find::new();
        bar.open(&editor);
        type_in(&mut bar, &mut editor, "one");
        bar.focus = Focus::Purge;
        bar.handle(Key::Char(' '), &mut editor);
        bar.focus = Focus::Bookmark;
        bar.handle(Key::Char(' '), &mut editor);
        assert!(bar.purge_marks && bar.bookmark_lines);
        bar.step(&mut editor, true);
        // The old dot is gone and this search's first is in its place.
        assert!(!editor.doc.is_bookmarked(2), "the old mark survived");
        assert!(editor.doc.is_bookmarked(0));
        assert_eq!(editor.doc.bookmark_count(), 1);
        // And the purge does not run again: the dot the last step made stays.
        bar.step(&mut editor, true);
        assert!(editor.doc.is_bookmarked(0), "the purge ran a second time");
        assert!(editor.doc.is_bookmarked(3));
        assert_eq!(editor.doc.bookmark_count(), 2);
    }

    /// The bar's row, as a string.
    fn drawn(bar: &Find, width: usize) -> String {
        let mut grid = Grid::new(width, 1);
        bar.draw(&mut grid, 0, width);
        (0..width).map(|column| grid.get(0, column).ch).collect()
    }

    /// The bar's rows, as strings.
    fn drawn_rows(bar: &Find, width: usize, rows: usize) -> Vec<String> {
        let mut grid = Grid::new(width, rows);
        bar.draw(&mut grid, 0, width);
        (0..rows)
            .map(|row| (0..width).map(|column| grid.get(row, column).ch).collect())
            .collect()
    }

    #[test]
    fn a_lookaround_assertion_reaches_the_second_engine_from_the_bar() {
        // Typed rather than handed in, so this pins the whole path a reader
        // takes: the regex chip sets the reading, and the bar's matcher is the
        // one `Search` built -- which is the second engine when the pattern
        // names a lookaround assertion, an atomic group or a possessive repeat.
        let typed = |pattern: &str| {
            let mut editor = editor("foo bar\nbar baz\n");
            let mut bar = Find::new();
            bar.open(&editor);
            bar.focus = Focus::Regex;
            bar.handle(Key::Char(' '), &mut editor);
            assert_eq!(bar.mode, SearchMode::Regex, "the regex chip is lit");
            // The press left the focus on the chip; typing goes to the field.
            bar.focus = Focus::Query;
            type_in(&mut bar, &mut editor, pattern);
            (bar, editor)
        };

        let (bar, editor) = typed("(?<=foo )bar");
        let behind = bar.matcher().expect("the second engine reads a look-behind");
        assert_eq!(behind.find_all(&editor.doc).len(), 1, "the `bar` after `foo `");

        let (bar, editor) = typed("bar(?! baz)");
        let ahead = bar.matcher().expect("a negative look-ahead is read too");
        assert_eq!(ahead.find_all(&editor.doc).len(), 1, "the `bar` not followed by baz");

        let (bar, editor) = typed("(?>foo) bar");
        let atomic = bar.matcher().expect("an atomic group is read too");
        assert_eq!(atomic.find_all(&editor.doc).len(), 1);

        // And a pattern neither engine can read is refused, so the bar's one
        // error UI has something to say.
        let (bar, _) = typed("(?<=foo");
        assert!(bar.matcher().is_none());
    }
}
