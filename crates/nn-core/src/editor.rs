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

//! The editing state machine.
//!
//! `Editor` owns a document, the carets, the scroll window, and the undo history,
//! and exposes the operations a keybinding or menu item maps onto. It has no
//! knowledge of rendering or input events, which is what makes it testable.

use std::ops::Range;

use crate::datetime::now_secs;
use crate::document::{Document, LARGE_FILE_CHARS};
use crate::pairs::AutoPairs;
use crate::word::WordChars;
use crate::numbering::Column;
use crate::selection::{map_position, Selection, Selections};
use crate::undo::{Edit, Step, UndoStack};
use crate::viewport::Viewport;

/// The most carets a multi-select will create.
///
/// A cap rather than a limit on the feature: selecting every occurrence of `e` in
/// a large file would otherwise queue a rectangle per character and make the next
/// keystroke quadratic. Ten thousand is far past what anyone edits by hand and
/// far short of what would stall a frame.
const MAX_MULTI_SELECT: usize = 10_000;

/// How many mark styles the Search menu can paint with.
///
/// Notepad++ offers five, and five is what fits in a legend a user can hold in
/// their head: the point of the styles is to tell two kinds of hit apart at a
/// glance, and a sixth colour would stop being distinguishable from the other
/// five before it stopped being useful.
pub const MARK_STYLES: usize = 5;

/// A caret movement, independent of how it was triggered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    /// One character left.
    CharLeft,
    /// One character right.
    CharRight,
    /// One line up, keeping the column where possible.
    LineUp,
    /// One line down, keeping the column where possible.
    LineDown,
    /// To the start of the previous word.
    WordLeft,
    /// To the end of the next word.
    WordRight,
    /// To the first character of the line.
    LineStart,
    /// To just past the last character of the line.
    LineEnd,
    /// To the start of the document.
    DocStart,
    /// To the end of the document.
    DocEnd,
    /// Up by one screenful.
    PageUp,
    /// Down by one screenful.
    PageDown,
}

/// What typing a character should do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Typed {
    /// Insert it and nothing else.
    Plain,
    /// Insert it, then `close`, leaving the caret between the two.
    Pair(char),
    /// The closer is already there; move the caret over it instead.
    Skip,
}

/// The kind of character a double click treats as one unit.
///
/// Three classes rather than two: a word, a run of whitespace, and a run of
/// punctuation. Scintilla ranks characters the same way, which is why a double
/// click on the `.` of `foo.bar` takes the dot and a double click on the space
/// in `a = b` takes the space and not `= b`.
fn unit_class(c: char, words: &WordChars) -> u8 {
    if words.is_word(c) {
        0
    } else if c.is_whitespace() {
        1
    } else {
        2
    }
}

/// The start of the word before `caret`.
fn word_left(doc: &Document, caret: usize, words: &WordChars) -> usize {
    let mut pos = caret;
    while pos > 0 && !words.is_word(doc.char_at(pos - 1).unwrap_or(' ')) {
        pos -= 1;
    }
    while pos > 0 && words.is_word(doc.char_at(pos - 1).unwrap_or(' ')) {
        pos -= 1;
    }
    pos
}

/// The end of the word after `caret`.
fn word_right(doc: &Document, caret: usize, words: &WordChars) -> usize {
    let len = doc.len_chars();
    let mut pos = caret;
    while pos < len && words.is_word(doc.char_at(pos).unwrap_or(' ')) {
        pos += 1;
    }
    while pos < len && !words.is_word(doc.char_at(pos).unwrap_or(' ')) {
        pos += 1;
    }
    pos
}

/// How many characters of `line` are spaces and tabs before its first word.
fn leading_space(line: &str) -> usize {
    line.chars()
        .take_while(|ch| matches!(ch, ' ' | '\t'))
        .count()
}

/// Where a motion takes a caret, and how far past its line's end it stands.
///
/// Two numbers rather than one because virtual space makes a caret be at a
/// line's end and a column past it at the same time: `pos` is where the text is,
/// and `virtual_column` is the width of the empty space the caret is drawn in
/// after that. Every motion but a vertical one answers zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Landing {
    /// The character index the caret sits at.
    pos: usize,
    /// How many columns past that index's line the caret stands.
    virtual_column: usize,
}

impl Landing {
    /// A landing on text, which is what a motion lands on unless it can stand in
    /// virtual space.
    const fn at(pos: usize) -> Self {
        Self {
            pos,
            virtual_column: 0,
        }
    }
}

/// Moves `caret` by `delta` lines, landing on the same column where possible.
///
/// `desired` remembers the column across a run of vertical moves so that passing
/// through a short line does not permanently pull the caret left. A line too
/// short to hold that column leaves the caret at its end, and -- with virtual
/// space on -- `standing` carries the rest of the way, which is the whole of what
/// virtual space does to a vertical move.
fn vertical_target(
    doc: &Document,
    desired: &mut Option<usize>,
    caret: usize,
    delta: isize,
    standing: usize,
    virtual_space: bool,
) -> Landing {
    let line = doc.char_to_line(caret);
    // The column the caret is drawn at: its distance from the line's start, plus
    // however far past the line's end it already stands.
    let shown = caret - doc.line_to_char(line) + standing;
    let column = *desired.get_or_insert(shown);
    let last = doc.len_lines().saturating_sub(1) as isize;
    let target = (line as isize + delta).clamp(0, last) as usize;
    let end = doc.line_len(target);
    let at = column.min(end);
    Landing {
        pos: doc.line_to_char(target) + at,
        // Only a caret that asked for a column is allowed past the text, and
        // only when the editor says virtual space is on.
        virtual_column: if virtual_space { column - at } else { 0 },
    }
}

/// Where `motion` takes a caret from `caret`.
///
/// Free rather than a method because the multi-caret path needs it with a
/// throwaway `desired` per caret, and borrowing `self` mutably once per caret
/// would not allow that.
#[allow(clippy::too_many_arguments)]
fn target_of(
    doc: &mut Document,
    words: &WordChars,
    desired: &mut Option<usize>,
    page: isize,
    motion: Motion,
    caret: usize,
    standing: usize,
    virtual_space: bool,
) -> Landing {
    match motion {
        Motion::CharLeft => Landing::at(caret.saturating_sub(1)),
        Motion::CharRight => Landing::at((caret + 1).min(doc.len_chars())),
        Motion::LineUp => vertical_target(doc, desired, caret, -1, standing, virtual_space),
        Motion::LineDown => vertical_target(doc, desired, caret, 1, standing, virtual_space),
        Motion::PageUp => {
            vertical_target(doc, desired, caret, -page, standing, virtual_space)
        }
        Motion::PageDown => {
            vertical_target(doc, desired, caret, page, standing, virtual_space)
        }
        Motion::WordLeft => Landing::at(word_left(doc, caret, words)),
        Motion::WordRight => Landing::at(word_right(doc, caret, words)),
        Motion::LineStart => {
            let (line, segment) = row_of(doc, caret);
            Landing::at(doc.line_to_char(line) + doc.segment_range(line, segment).start)
        }
        Motion::LineEnd => {
            let (line, segment) = row_of(doc, caret);
            let range = doc.segment_range(line, segment);
            let base = doc.line_to_char(line);
            // End stops before the whitespace the break consumed. That
            // whitespace belongs to the row it ends, but a caret just past it
            // is drawn at the start of the next row, which is not the row End
            // was pressed on. The last row of a line has no break after it, so
            // there End is the line's end, trailing spaces and all.
            let mut end = range.end;
            if segment + 1 < doc.segments_of_line(line) {
                while end > range.start
                    && doc.char_at(base + end - 1).is_some_and(char::is_whitespace)
                {
                    end -= 1;
                }
            }
            Landing::at(base + end)
        }
        Motion::DocStart => Landing::at(0),
        Motion::DocEnd => Landing::at(doc.len_chars()),
    }
}

/// The line the caret is on and the wrapped segment its column falls in.
///
/// Home and End mean the visual row, as they do in Notepad++, so both need the
/// row map rather than the line: on a line wrapped into four rows, Home four
/// rows down belongs at the fourth row's start and not at the line's.
fn row_of(doc: &mut Document, caret: usize) -> (usize, u16) {
    let line = doc.char_to_line(caret);
    let column = caret - doc.line_to_char(line);
    (line, doc.segment_at(line, column))
}

/// What the Enter key puts at the start of the next line.
///
/// Three values rather than a switch, because the middle one is what most
/// editors do and the third is what Notepad++ does: `Basic` copies the line's
/// indentation, `Advanced` also opens a level after an opening bracket. The
/// setting exists because the advanced form is right for code and wrong for
/// prose, and the two used to be one behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoIndent {
    /// Nothing: the next line starts where a new document starts.
    None,
    /// The indentation of the line the caret is on, copied as it stands.
    Basic,
    /// The same, plus one level when the caret sits after an opening bracket.
    #[default]
    Advanced,
}

impl AutoIndent {
    /// Every choice, in the order the preferences dialog steps them.
    pub const ALL: [AutoIndent; 3] =
        [AutoIndent::None, AutoIndent::Basic, AutoIndent::Advanced];

    /// The keyword written to the settings file.
    pub fn key(self) -> &'static str {
        match self {
            AutoIndent::None => "none",
            AutoIndent::Basic => "basic",
            AutoIndent::Advanced => "advanced",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == text)
    }

    /// The label shown in the preferences dialog.
    pub fn label(self) -> &'static str {
        match self {
            AutoIndent::None => "None",
            AutoIndent::Basic => "Basic",
            AutoIndent::Advanced => "Advanced",
        }
    }
}

/// What the Tab, Enter and Backspace keys do, as the preferences describe them.
///
/// Kept on the editor rather than read from the settings by every caller,
/// because the editor is the piece that types: a keystroke is one call, and a
/// settings lookup inside it would be a second source of truth for the width a
/// tab stops at -- the front-ends already pass that width to the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Indent {
    /// The width of a tab stop, in columns.
    pub width: usize,
    /// Whether Tab types spaces up to the next stop rather than a tab.
    pub space: bool,
    /// Whether Backspace over leading indentation goes back a whole stop.
    pub backspace_unindents: bool,
    /// What Enter puts at the start of the next line.
    pub auto: AutoIndent,
}

impl Default for Indent {
    fn default() -> Self {
        Self {
            width: 4,
            space: true,
            backspace_unindents: false,
            auto: AutoIndent::Advanced,
        }
    }
}

/// A document plus everything the user is doing to it.
#[derive(Debug)]
pub struct Editor {
    /// The text and its per-line state.
    pub doc: Document,
    /// How this editor indents what the user types.
    indent: Indent,
    /// Which characters this editor counts as part of a word.
    ///
    /// Per editor rather than global, because it is a preference the front-end
    /// hands in: a split view's two editors are handed the same list, and a
    /// test builds an editor with the list it wants to ask about.
    words: WordChars,
    /// Which brackets and quotes this editor closes as it is typed.
    ///
    /// Per editor for the same reason as `words`: the preference is handed in by
    /// the front-end, and a test builds an editor with the pairs it asks about.
    pairs: AutoPairs,
    /// Above how many characters this editor stops highlighting and folding.
    ///
    /// [`LARGE_FILE_CHARS`] until a front-end hands in the preference, and
    /// `usize::MAX` when the reader has turned the restriction off, which is
    /// the whole of that switch: no document is ever above the ceiling.
    large: usize,
    /// The carets.
    pub selections: Selections,
    /// The scroll window.
    pub viewport: Viewport,
    /// Whether typing replaces the character under the caret.
    ///
    /// Per document, not per window: Notepad++ keeps the mode with the buffer,
    /// so switching tabs does not silently change what the next key does.
    overwrite: bool,
    undo: UndoStack,
    desired_col: Option<usize>,
    /// Whether the caret may stand past the end of a line.
    ///
    /// Off until a front-end hands in the preference, which is what keeps every
    /// existing behaviour: with it off no caret ever carries a virtual column,
    /// and every motion, click and insert answers exactly what it always did.
    virtual_space: bool,
    /// The five sets of styled marks, as character ranges.
    ///
    /// Kept in the editor rather than the view because the commands that use them
    /// — jump to the next mark, copy the marked text — are document operations,
    /// and a view that owned them would have to be consulted by every one.
    marks: [Vec<Range<usize>>; MARK_STYLES],
}

impl Editor {
    /// Wraps a document in an editor with the caret at the start.
    pub fn new(doc: Document) -> Self {
        Self {
            doc,
            indent: Indent::default(),
            words: WordChars::default(),
            pairs: AutoPairs::default(),
            large: LARGE_FILE_CHARS,
            selections: Selections::single(0),
            viewport: Viewport::default(),
            overwrite: false,
            undo: UndoStack::default(),
            desired_col: None,
            virtual_space: false,
            marks: Default::default(),
        }
    }

    /// How this editor indents, as the preferences hold it.
    pub fn indentation(&self) -> Indent {
        self.indent
    }

    /// Swaps in what the preferences say, on a settings change.
    pub fn set_indentation(&mut self, indent: Indent) {
        self.indent = indent;
    }

    /// Which characters this editor counts as part of a word.
    pub fn words(&self) -> &WordChars {
        &self.words
    }

    /// Whether this document is big enough to stop highlighting and folding.
    ///
    /// Measured on a 100 MB file: parsing takes 1.3 s, highlighting 6.5 s, and
    /// folding 4.1 s. Skipping the last two is the difference between a file that
    /// opens and a file that appears to hang. The ceiling is a preference rather
    /// than a constant because a machine with 128 GB of memory can afford the
    /// 6.5 s on a file that is worth reading closely, and a machine with 4 GB
    /// cannot afford it on a file half the size.
    pub fn is_large(&self) -> bool {
        self.doc.len_chars() > self.large
    }

    /// Sets that ceiling, from the preferences.
    pub fn set_large_limit(&mut self, limit: usize) {
        self.large = limit;
    }

    /// The ceiling in force.
    pub fn large_limit(&self) -> usize {
        self.large
    }

    /// Swaps in the word-character list, on a settings change.
    ///
    /// The list is what a double click takes, where a `Ctrl` arrow stops, which
    /// occurrences Smart Highlighting lights up, and what `$(CURRENT_WORD)`
    /// reads as -- so it is one value here rather than four functions each
    /// taking it as an argument.
    pub fn set_words(&mut self, words: WordChars) {
        self.words = words;
    }

    /// Hands in which brackets and quotes close themselves.
    pub fn set_auto_pairs(&mut self, pairs: AutoPairs) {
        self.pairs = pairs;
    }

    /// What this editor closes, for a front-end that shows it.
    pub fn auto_pairs(&self) -> &AutoPairs {
        &self.pairs
    }

    /// Whether the caret may stand past the end of its line.
    pub fn virtual_space(&self) -> bool {
        self.virtual_space
    }

    /// Turns virtual space on or off, from the preferences.
    ///
    /// Turning it off pulls a caret standing past its line's end back onto the
    /// text, because a caret drawn in space the editor no longer allows is a
    /// caret the next keystroke would have to reinterpret.
    pub fn set_virtual_space(&mut self, on: bool) {
        self.virtual_space = on;
        if !on {
            self.selections.clear_virtual_columns();
        }
    }

    // ---- caret ----------------------------------------------------------

    /// The primary caret's character index.
    pub fn caret(&self) -> usize {
        self.selections.primary().caret
    }

    /// The line the primary caret is on.
    pub fn caret_line(&self) -> usize {
        self.doc.char_to_line(self.caret())
    }

    /// The primary caret's column, in characters.
    ///
    /// In virtual space this is the column the caret was asked for rather than
    /// the line's length: a caret standing three columns past the end of a
    /// five-character line reports eight, which is where it is drawn and where
    /// the three spaces typing there will insert begin.
    pub fn caret_column(&self) -> usize {
        let sel = self.selections.primary();
        sel.caret - self.doc.line_to_char(self.doc.char_to_line(sel.caret)) + sel.virtual_column
    }

    /// Places the caret at `pos`, collapsing any selection.
    pub fn set_caret(&mut self, pos: usize) {
        self.selections.set_caret(pos.min(self.doc.len_chars()));
        self.undo.break_group();
        self.desired_col = None;
    }

    /// Places the caret at the start of `line`, clamped to the document.
    pub fn goto_line(&mut self, line: usize) {
        self.goto_position(line, 0);
    }

    /// Places the caret at `column` of `line`, clamped to both.
    ///
    /// A column past the end of a short line is clamped to that line, unless
    /// virtual space is on: then the caret stands where it was asked to be, which
    /// is what makes `Go to Line` and a click past a line's end agree.
    pub fn goto_position(&mut self, line: usize, column: usize) {
        let line = line.min(self.doc.len_lines().saturating_sub(1));
        let len = self.doc.line_len(line);
        let at = column.min(len);
        let standing = if self.virtual_space { column - at } else { 0 };
        let pos = self.doc.line_to_char(line) + at;
        self.selections
            .set_single(Selection::standing(pos, standing));
        self.undo.break_group();
        self.desired_col = None;
        self.ensure_caret_visible();
    }

    /// Moves the caret to the next or previous bookmark.
    ///
    /// Returns false when the document has no bookmarks, so the caller can say
    /// so rather than silently doing nothing.
    pub fn goto_bookmark(&mut self, forward: bool) -> bool {
        let line = self.caret_line();
        let hit = if forward {
            self.doc.next_bookmark(line)
        } else {
            self.doc.prev_bookmark(line)
        };
        match hit {
            Some(line) => {
                self.goto_line(line);
                true
            }
            None => false,
        }
    }

    /// The character index under a point in the text area, in pixels.
    ///
    /// Wrapping is resolved here rather than by the caller so that a plain
    /// click, a Ctrl+click and anything else that turns a point into a position
    /// all agree on where the point lands.
    pub fn char_at_point(&mut self, x: f32, y: f32) -> usize {
        self.landing_at_point(x, y).pos
    }

    /// Where a click in the text area lands, and how far past the line it stands.
    ///
    /// The segment's own range decides where inside the line the click lands. A
    /// wrapped row is as wide as its text and no wider, so multiplying the
    /// segment by the wrap width would put a click past a short row's end in the
    /// middle of the next one; clamping to the range instead puts it at the end
    /// of the row that was clicked.
    ///
    /// Past the end of the *line's last row* there is nothing to clamp to, and
    /// with virtual space on the click stands there: that is the column the
    /// caret is drawn at and the padding typing will insert. On an earlier row
    /// the rest of the row is empty space over text further down the same line,
    /// so it still clamps.
    fn landing_at_point(&mut self, x: f32, y: f32) -> Landing {
        let total = self.doc.visible_line_count();
        let row = self.viewport.y_to_line(y, total);
        let line = self.doc.line_of_row(row);
        let segment = self.doc.segment_of_row(row);
        let range = self.doc.segment_range(line, segment);
        let column = range.start + self.viewport.x_to_column(x);
        let last_row = segment + 1 == self.doc.segments_of_line(line);
        if self.virtual_space && last_row && column > range.end {
            return Landing {
                pos: self.doc.line_to_char(line) + range.end,
                virtual_column: column - range.end,
            };
        }
        Landing::at(self.doc.line_to_char(line) + column.min(range.end))
    }

    /// Places the caret from a point in the text area, in pixels.
    pub fn set_caret_from_point(&mut self, x: f32, y: f32, extend: bool) {
        let landing = self.landing_at_point(x, y);
        if extend {
            let mut sel = self.selections.primary();
            sel.virtual_column = 0;
            sel.extend_to(landing.pos);
            self.selections.set_single(sel);
        } else {
            self.selections
                .set_single(Selection::standing(landing.pos, landing.virtual_column));
        }
        self.undo.break_group();
        self.desired_col = None;
    }

    // ---- multiple carets -------------------------------------------------

    /// How many carets are active.
    pub fn caret_count(&self) -> usize {
        self.selections.len()
    }

    /// Adds a collapsed caret one line above the topmost one.
    ///
    /// Returns false at the first line, where there is nothing to add. The new
    /// caret keeps the column of the caret it grew from, clamped to the target
    /// line, so a run of presses walks straight up a block of text instead of
    /// drifting left at every short line.
    pub fn add_caret_above(&mut self) -> bool {
        self.grow_carets(-1)
    }

    /// Adds a collapsed caret one line below the bottommost one.
    pub fn add_caret_below(&mut self) -> bool {
        self.grow_carets(1)
    }

    /// Grows the caret set by one line, upwards for a negative `delta`.
    ///
    /// The caret that grows is the outermost one in that direction rather than
    /// the most recently added: with carets already spread over several lines,
    /// "one more above" has to mean above all of them or the set stops being a
    /// contiguous block.
    fn grow_carets(&mut self, delta: isize) -> bool {
        let edge = if delta < 0 {
            self.selections.iter().min_by_key(|s| s.caret)
        } else {
            self.selections.iter().max_by_key(|s| s.caret)
        };
        let Some(edge) = edge else {
            return false;
        };
        let line = self.doc.char_to_line(edge.caret);
        let last = self.doc.len_lines().saturating_sub(1);
        let target = line as isize + delta;
        if target < 0 || target as usize > last {
            return false;
        }
        let target = target as usize;
        let column = edge.caret - self.doc.line_to_char(line);
        let pos = self.doc.line_to_char(target) + column.min(self.doc.line_len(target));

        let main = self.selections.main_index();
        let mut sels: Vec<Selection> = self.selections.iter().collect();
        sels.push(Selection::caret(pos));
        self.selections.set_selections(sels, main);
        self.selections.normalize();
        self.undo.break_group();
        self.desired_col = None;
        true
    }

    /// Adds a collapsed caret at `pos` and makes it the primary one.
    ///
    /// Ctrl+click lands here. The new caret becomes primary so the next
    /// keystroke anchors where the user just pointed, which is what makes
    /// "click, click, click, type" behave the way it looks like it should.
    /// Adds a caret at `pos`, or takes it away when one already stands there.
    ///
    /// Notepad++'s `Ctrl+Click` is a toggle rather than an addition: a caret
    /// placed by mistake is removed by clicking it again, and a click on a caret
    /// is the only gesture a reader who has just made one tries first. The last
    /// caret is never removed -- a document with no caret has nowhere to type.
    ///
    /// Returns whether the set grew, which is what a status line wants to say.
    pub fn toggle_caret_at(&mut self, pos: usize) -> bool {
        let pos = pos.min(self.doc.len_chars());
        let mut sels: Vec<Selection> = self.selections.iter().collect();
        let at = sels.iter().position(|sel| sel.caret == pos);
        if let Some(at) = at {
            if sels.len() == 1 {
                return false;
            }
            sels.remove(at);
            // The caret that was primary may be the one that left; the last one
            // standing takes over rather than the index running past the end.
            let main = self.selections.primary_index().min(sels.len() - 1);
            self.selections.set_selections(sels, main);
            self.selections.normalize();
            self.undo.break_group();
            self.desired_col = None;
            return false;
        }
        sels.push(Selection::caret(pos));
        let main = sels.len() - 1;
        self.selections.set_selections(sels, main);
        self.selections.normalize();
        self.undo.break_group();
        self.desired_col = None;
        true
    }

    /// Drops every caret but the primary one. Returns whether any were dropped.
    pub fn clear_extra_carets(&mut self) -> bool {
        if self.selections.len() <= 1 {
            return false;
        }
        let caret = self.selections.primary().caret;
        self.selections.set_caret(caret);
        self.desired_col = None;
        true
    }

    /// Selects the whole document.
    pub fn select_all(&mut self) {
        self.selections
            .set_single(Selection::new(0, self.doc.len_chars()));
        self.undo.break_group();
        self.desired_col = None;
    }

    /// How many characters are selected.
    pub fn selection_len(&self) -> usize {
        self.selections
            .iter()
            .map(|sel| sel.end().saturating_sub(sel.start()))
            .sum()
    }

    /// The caret as a `(line, column)` pair.
    pub fn caret_point(&self) -> (usize, usize) {
        (self.caret_line(), self.caret_column())
    }

    /// Selects the rectangular block between two `(line, column)` points.
    ///
    /// Columns are clamped per line, so a block dragged past the end of a short
    /// line stops at that line's end rather than spilling onto the next one.
    pub fn select_block(&mut self, anchor: (usize, usize), caret: (usize, usize)) {
        let first = anchor.0.min(caret.0);
        let last = anchor.0.max(caret.0);
        let left = anchor.1.min(caret.1);
        let right = anchor.1.max(caret.1);

        let mut sels = Vec::with_capacity(last - first + 1);
        for line in first..=last {
            let start = self.doc.line_to_char(line);
            let len = self.doc.line_len(line);
            sels.push(Selection::new(
                start + left.min(len),
                start + right.min(len),
            ));
        }
        let main = caret.0.saturating_sub(first);
        self.selections.set_selections(sels, main);
        self.desired_col = None;
    }

    /// Deletes every selection as one undo group.
    ///
    /// Returns false when nothing is selected.
    pub fn delete_all_selections(&mut self) -> bool {
        let mut ranges: Vec<Range<usize>> = self
            .selections
            .iter()
            .filter(|sel| !sel.is_empty())
            .map(|sel| sel.range())
            .collect();
        if ranges.is_empty() {
            return false;
        }
        ranges.sort_by_key(|r| r.start);
        let edits: Vec<(Range<usize>, String)> =
            ranges.into_iter().map(|r| (r, String::new())).collect();
        self.replace_ranges(&edits);
        true
    }

    /// The selection as a search pattern, when it can be one.
    ///
    /// A find field holds one line. Text the user selected to search for is
    /// usually a word or a fragment, and a pattern the bar should not hold is
    /// the case where the selection is empty, spans lines, or is so long that
    /// filling the field would only push the caret out of sight. `None` means
    /// "keep the pattern the bar already had", which is what Notepad++ does
    /// when there is nothing to copy.
    pub fn selection_query(&self) -> Option<String> {
        let text = self.selected_text();
        if text.is_empty() || text.contains(['\n', '\r']) {
            return None;
        }
        // The window's cap: a pattern longer than a kilobyte is a selection
        // somebody made for another reason.
        if text.chars().count() > 1024 {
            return None;
        }
        Some(text)
    }

    /// The selected text, with selections joined by newlines.
    pub fn selected_text(&self) -> String {
        let mut out = String::new();
        for sel in self.selections.iter() {
            if sel.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&self.doc.slice(sel.range()));
        }
        out
    }

    /// Moves the primary caret. `extend` keeps the anchor, growing the selection.
    pub fn move_caret(&mut self, motion: Motion, extend: bool) {
        if self.selections.len() > 1 {
            self.move_all_carets(motion, extend);
            return;
        }
        let sel = self.selections.primary();

        // A horizontal move with a selection collapses to its edge instead of
        // stepping one character past it.
        if !extend && !sel.is_empty() {
            let edge = match motion {
                Motion::CharLeft | Motion::WordLeft | Motion::LineStart => Some(sel.start()),
                Motion::CharRight | Motion::WordRight | Motion::LineEnd => Some(sel.end()),
                _ => None,
            };
            if let Some(pos) = edge {
                self.selections.set_caret(pos);
                self.undo.break_group();
                self.desired_col = None;
                return;
            }
        }

        let landing = self.compute_target(motion, sel.caret, sel.virtual_column);
        let mut next = sel;
        // A span ends at the text, so a shifted move onto a short line keeps the
        // column in `desired_col` and draws the caret where the span ends; only
        // a collapsed caret stands in the empty space.
        next.virtual_column = if extend { 0 } else { landing.virtual_column };
        if extend {
            next.extend_to(landing.pos);
        } else {
            next.collapse_to(landing.pos);
        }
        self.selections.set_single(next);
        self.undo.break_group();

        if !matches!(
            motion,
            Motion::LineUp | Motion::LineDown | Motion::PageUp | Motion::PageDown
        ) {
            self.desired_col = None;
        }
    }

    /// Moves every caret by `motion`, keeping the primary one primary.
    ///
    /// Each caret keeps its own column, so a stack of carets walks down a block
    /// of text in parallel. The remembered column is deliberately not shared:
    /// one `desired_col` for several carets would drag them all onto the same
    /// column the moment one of them crossed a short line, which is exactly the
    /// thing the remembered column exists to prevent.
    fn move_all_carets(&mut self, motion: Motion, extend: bool) {
        let page = self.viewport.full_line_count() as isize;
        let main = self.selections.main_index();
        let mut out = Vec::with_capacity(self.selections.len());
        for sel in self.selections.iter() {
            // Same rule as the single-caret path: a horizontal move with a
            // selection collapses to its edge instead of stepping past it.
            if !extend && !sel.is_empty() {
                let edge = match motion {
                    Motion::CharLeft | Motion::WordLeft | Motion::LineStart => Some(sel.start()),
                    Motion::CharRight | Motion::WordRight | Motion::LineEnd => Some(sel.end()),
                    _ => None,
                };
                if let Some(pos) = edge {
                    out.push(Selection::caret(pos));
                    continue;
                }
            }
            let mut desired = None;
            let landing = target_of(
                &mut self.doc,
                &self.words,
                &mut desired,
                page,
                motion,
                sel.caret,
                sel.virtual_column,
                self.virtual_space,
            );
            let mut next = sel;
            next.virtual_column = if extend { 0 } else { landing.virtual_column };
            if extend {
                next.extend_to(landing.pos);
            } else {
                next.collapse_to(landing.pos);
            }
            out.push(next);
        }
        self.selections.set_selections(out, main);
        self.selections.normalize();
        self.undo.break_group();
        self.desired_col = None;
    }

    /// Where `motion` takes the caret from `caret`, which stands `standing`
    /// columns past its line's end.
    fn compute_target(&mut self, motion: Motion, caret: usize, standing: usize) -> Landing {
        let page = self.viewport.full_line_count() as isize;
        target_of(
            &mut self.doc,
            &self.words,
            &mut self.desired_col,
            page,
            motion,
            caret,
            standing,
            self.virtual_space,
        )
    }

    // ---- editing --------------------------------------------------------

    /// The spaces `sel` stands for, when it is past the end of its line.
    ///
    /// A caret in virtual space has nothing under it, so the text typed there
    /// lands after that many spaces: that padding is what makes virtual space an
    /// editing surface rather than a place to look at. Empty for every other
    /// caret -- including one whose column went stale because an edit moved the
    /// line's end, which is why the caret's position is checked rather than the
    /// column alone.
    fn padding(&self, sel: &Selection) -> String {
        if sel.virtual_column == 0 || !sel.is_empty() {
            return String::new();
        }
        let line = self.doc.char_to_line(sel.caret);
        if sel.caret != self.doc.line_to_char(line) + self.doc.line_len(line) {
            return String::new();
        }
        " ".repeat(sel.virtual_column)
    }

    /// Inserts `text` at every caret, replacing any selection.
    ///
    /// Every caret survives the edit, which is what makes typing into a column
    /// block work: one keystroke lands on every line of the block.
    ///
    /// A multi-caret edit is recorded as **one** undo step. The step is the whole
    /// span the carets cover, with the untouched text between them carried in
    /// both the removed and the inserted string — so undo restores every line at
    /// once instead of one line per press.
    pub fn insert(&mut self, text: &str) {
        // The document refuses the change itself, but the carets are this
        // function's to place: without the same guard here, a key pressed in a
        // read-only document would move the caret over text it could not write.
        if text.is_empty() || self.doc.is_read_only() {
            return;
        }
        // The document's invariant is `\n` and nothing else: every per-line
        // routine reads a line to its `\n`, and saving in CRLF mode writes `\r\n`
        // for a `\n` that is already there. A paste from Windows therefore has to
        // be folded here, or the rope keeps a `\r` that is invisible, breaks the
        // end-of-line anchors of a search, and saves as `\r\r\n`. One scan of the
        // text, and a normal typing keystroke never pays for the copy.
        let folded;
        let text = if text.contains('\r') {
            folded = text.replace("\r\n", "\n").replace('\r', "\n");
            folded.as_str()
        } else {
            text
        };
        let primary = self.selections.primary();
        let mut sels: Vec<Selection> = self.selections.iter().collect();
        // Apply back to front so earlier ranges stay valid.
        sels.sort_by_key(|s| std::cmp::Reverse(s.start()));
        let main = sels.iter().position(|s| *s == primary).unwrap_or(0);
        let text_len = text.chars().count();

        let span = (sels.len() > 1).then(|| {
            let lo = sels.last().map_or(0, |s| s.start());
            let hi = sels.first().map_or(0, |s| s.end());
            lo..hi
        });
        let removed_span = span.clone().map(|range| self.doc.slice(range));

        let mut removed = Vec::with_capacity(sels.len());
        let mut carets = Vec::with_capacity(sels.len());
        // Read before any edit lands: the padding is what a caret's line is
        // missing, and after the first edit the line is no longer missing it.
        let paddings: Vec<String> = sels.iter().map(|sel| self.padding(sel)).collect();
        // What each caret's edit inserted: the padding first, then the text. The
        // padding is part of the edit, so it is part of the shift every caret
        // below this one takes, and leaving it out is what made an undo of a
        // virtual-space typing put the buffer back one padding short.
        let pad_lens: Vec<isize> = paddings
            .iter()
            .map(|pad| pad.chars().count() as isize)
            .collect();
        for (index, sel) in sels.iter().enumerate() {
            let range = sel.range();
            removed.push(self.doc.slice(range.clone()));
            // A caret standing past the end of its line is asking for the text to
            // land there, so the difference between where it stands and where the
            // line ends is made of spaces first.
            let pad_len = pad_lens[index] as usize;
            let landed = format!("{}{text}", paddings[index]);
            self.replace_doc(range.clone(), &landed);
            carets.push(range.start + pad_len + text_len);
        }

        // The carets were recorded against the document as it was before the
        // edit, so each one shifts by the net change of every edit below it.
        let mut order: Vec<usize> = (0..sels.len()).collect();
        order.sort_by_key(|&i| sels[i].start());
        let mut delta = 0isize;
        for &i in &order {
            carets[i] = (carets[i] as isize + delta) as usize;
            delta += pad_lens[i] + text_len as isize - sels[i].len() as isize;
        }

        match (span, removed_span) {
            (Some(span), Some(removed)) => {
                let new_len = (span.end - span.start) as isize + delta;
                let inserted = self.doc.slice(span.start..span.start + new_len as usize);
                self.undo.break_group();
                self.record(Edit {
                    range: span,
                    removed,
                    inserted,
                    caret_before: primary.caret,
                    caret_after: carets[main],
                });
            }
            _ => {
                let sel = sels[0];
                // The recorded text is the padded one, so one undo takes the
                // spaces back with the text they pushed along.
                self.record(Edit {
                    range: sel.range(),
                    removed: removed.pop().unwrap_or_default(),
                    inserted: format!("{}{text}", paddings[0]),
                    caret_before: sel.caret,
                    caret_after: carets[0],
                });
            }
        }

        // The carets were built in the order the edits were applied, which is
        // back to front. Normalising restores the sorted, non-overlapping
        // invariant the rest of `Selections` relies on.
        self.selections.set_carets(carets, main);
        self.selections.normalize();
        self.desired_col = None;
    }

    /// Whether typing replaces the character under the caret.
    pub fn overwrite(&self) -> bool {
        self.overwrite
    }

    /// Turns overwrite mode on or off.
    pub fn set_overwrite(&mut self, on: bool) {
        self.overwrite = on;
    }

    /// Flips overwrite mode and returns the new state.
    pub fn toggle_overwrite(&mut self) -> bool {
        self.overwrite = !self.overwrite;
        self.overwrite
    }

    /// Types `c` at the caret, replacing the character under it in overwrite
    /// mode.
    ///
    /// Three cases fall back to a plain insert, and each is a decision rather
    /// than an oversight:
    ///
    /// - A selection is replaced, not overwritten. Overwriting a selection would
    ///   delete text the user pointed at and then some.
    /// - At the end of a line there is nothing to replace, so the character is
    ///   appended. Without this the caret would stick at a line end.
    /// - A newline is never overwritten. Joining two lines because the user
    ///   typed a letter is not a trade anyone would accept.
    pub fn overwrite_char(&mut self, c: char) {
        let sel = self.selections.primary();
        if !sel.is_empty() {
            self.insert(&c.to_string());
            return;
        }
        let at_end = sel.caret >= self.doc.len_chars()
            || matches!(self.doc.char_at(sel.caret), Some('\n') | Some('\r'));
        if at_end {
            self.insert(&c.to_string());
            return;
        }
        let range = sel.caret..sel.caret + 1;
        let removed = self.doc.slice(range.clone());
        let inserted = c.to_string();
        self.replace_doc(range.clone(), &inserted);
        // Pushed without breaking the group, so a run of overwritten characters
        // undoes as one step the way a run of typed ones does.
        self.record(Edit {
            range,
            removed,
            inserted,
            caret_before: sel.caret,
            caret_after: sel.caret + 1,
        });
        self.selections.set_caret(sel.caret + 1);
        self.desired_col = None;
    }

    /// Writes a column down the caret's column on every line the selection
    /// covers.
    ///
    /// The column is counted in characters from the line's start, which is the
    /// number `caret_column` reports; a line too short to reach it gets the text
    /// at its end rather than padded out to the column, because the padding
    /// would be an edit nobody asked for. Returns how many lines were written,
    /// which is what the caller's sentence, if it has one, counts.
    ///
    /// This is the Column Editor's whole answer: with one caret and one line it
    /// inserts into that line, and with a column block selected it writes one
    /// line of the column on each line of the block, which is the thing the
    /// dialog exists for. The column decides whether that text is the same on
    /// every line or counted, so the two tabs of the manual's dialog are one
    /// edit here.
    pub fn insert_column(&mut self, column: &Column) -> usize {
        self.insert_each_column(|index| column.text_at(index))
    }

    /// Hides the lines the selection covers, and says how many went.
    ///
    /// The caret goes to the first line hidden, because a caret inside a run
    /// nobody can see is a caret the reader has lost: every Unhide All would
    /// bring the lines back with the caret somewhere else in them.
    pub fn hide_selected_lines(&mut self) -> usize {
        let (first, last) = self.selected_lines();
        let lines = self.doc.hide(first, last);
        if lines > 0 {
            self.set_caret(self.doc.line_to_char(first));
        }
        lines
    }

    /// Writes one line's text at the caret's column on every selected line.
    fn insert_each_column(&mut self, text_of: impl Fn(usize) -> String) -> usize {
        if self.doc.is_read_only() {
            return 0;
        }
        let column = self.caret_column();
        let (first, last) = self.selected_lines();
        let mut edits = Vec::with_capacity(last - first + 1);
        for (index, line) in (first..=last).enumerate() {
            let text = text_of(index);
            if text.is_empty() {
                continue;
            }
            let start = self.doc.line_to_char(line);
            let at = start + column.min(self.doc.line_len(line));
            edits.push((at..at, text));
        }
        let count = edits.len();
        self.replace_ranges(&edits);
        count
    }

    /// Replaces several ranges at once, as a single undo group.
    ///
    /// Ranges must be sorted and non-overlapping.
    ///
    /// One splice, not one per match. The text of the whole span is read once,
    /// the untouched stretches of it are copied around the new texts, and the
    /// document is asked to replace the span with the result: Replace All of a
    /// common word in a hundred megabytes went from 3 377 ms to 1 014 ms when
    /// this pass did it, because nine hundred thousand rope splices are nine
    /// hundred thousand splices, whatever each one costs. The marks are remapped
    /// through the same walk, once, and the replacement string becomes the undo
    /// step's own `inserted` rather than a second copy of it.
    pub fn replace_ranges(&mut self, edits: &[(Range<usize>, String)]) {
        if edits.is_empty() {
            return;
        }
        let span = edits[0].0.start..edits[edits.len() - 1].0.end;
        let removed = self.doc.slice(span.clone());

        // The new text of the span: the gaps of the old one, the new texts in
        // the places the edits name. Offsets in `edits` are characters and the
        // gaps are bytes, so each gap's byte offset is counted from the gap
        // itself -- `é` is two bytes and an emoji four, and a byte offset taken
        // for a character one leaves half a character behind. The count is the
        // copy, so it costs nothing: an ASCII span skips it altogether.
        let mut inserted = String::with_capacity(removed.len());
        let plain = removed.is_ascii();
        let mut rest = removed.as_str();
        let mut copied = 0usize;
        for (range, text) in edits {
            let start = range.start.saturating_sub(span.start);
            if start > copied {
                let skip = gap_bytes(rest, start - copied, plain);
                inserted.push_str(&rest[..skip]);
                rest = &rest[skip..];
                copied = start;
            }
            inserted.push_str(text);
            let end = range.end.saturating_sub(span.start);
            if end > copied {
                let skip = gap_bytes(rest, end - copied, plain);
                rest = &rest[skip..];
                copied = end;
            }
        }
        inserted.push_str(rest);

        let caret = edits[0].0.start + edits[0].1.chars().count();
        self.doc.replace(span.clone(), &inserted);
        self.remap_marks(edits);

        self.undo.break_group();
        self.record(Edit {
            range: span,
            removed,
            inserted,
            caret_before: self.selections.primary().caret,
            caret_after: caret,
        });
        self.undo.break_group();
        self.selections.set_caret(caret);
        self.desired_col = None;
    }

    /// The lower bound of the primary selection.
    pub fn selection_start(&self) -> usize {
        self.selections.primary().start()
    }

    /// The upper bound of the primary selection.
    pub fn selection_end(&self) -> usize {
        self.selections.primary().end()
    }

    /// Selects `range` and puts the caret at its end.
    pub fn select_range(&mut self, range: Range<usize>) {
        self.selections
            .set_single(Selection::new(range.start, range.end));
        self.desired_col = None;
    }

    /// Deletes the selection, if there is one.
    ///
    /// Returns false when the selection is empty, so callers can fall back to
    /// whatever "nothing selected" means for them.
    pub fn delete_selection(&mut self) -> bool {
        let sel = self.selections.primary();
        if sel.is_empty() {
            return false;
        }
        self.delete_range(sel.range());
        true
    }

    /// The text of `line`, including its terminator.
    ///
    /// Used by copy-with-no-selection, which takes the whole line the way
    /// Notepad++ does.
    pub fn line_with_break(&self, line: usize) -> String {
        let start = self.doc.line_to_char(line);
        let end = if line + 1 < self.doc.len_lines() {
            self.doc.line_to_char(line + 1)
        } else {
            self.doc.len_chars()
        };
        self.doc.slice(start..end)
    }

    /// The indent the next line should start with.
    ///
    /// Three answers, as `Preferences > Indentation` describes them. `None` is
    /// the empty string, `Basic` copies the current line's leading whitespace,
    /// and `Advanced` -- Notepad++'s behaviour -- also opens a level when the
    /// caret sits just after an opening bracket. The level is the tab stop the
    /// settings name, typed the way `Indent Using` says, so a file indented with
    /// spaces does not gain a tab because the bracket rule fired.
    pub fn auto_indent(&self) -> String {
        if self.indent.auto == AutoIndent::None {
            return String::new();
        }
        let line = self.caret_line();
        let start = self.doc.line_to_char(line);
        let before = self.doc.slice(start..self.caret());
        let indent: String = before
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let opens = before.trim_end().ends_with('{')
            || before.trim_end().ends_with('(')
            || before.trim_end().ends_with('[');
        if self.indent.auto == AutoIndent::Advanced && opens {
            format!("{indent}{}", self.indent_unit())
        } else {
            indent
        }
    }

    /// One level of indentation, typed the way the settings say.
    fn indent_unit(&self) -> String {
        if self.indent.space {
            " ".repeat(self.indent.width.max(1))
        } else {
            "\t".to_string()
        }
    }

    /// What the Tab key types here: a tab, or spaces up to the next stop.
    ///
    /// The stop is counted from the line's start, not from the caret's own
    /// offset, because a tab stop is a column of the page: with a width of four,
    /// a caret at column one is three spaces from the next stop, and the same
    /// caret after two characters is two. A line holding a tab therefore lands on
    /// the stop the tab already reached.
    pub fn indent_text(&self) -> String {
        if !self.indent.space {
            return "\t".to_string();
        }
        let width = self.indent.width.max(1);
        let line = self.caret_line();
        let start = self.doc.line_to_char(line);
        let column = display_width(&self.doc, start, self.caret(), width);
        let spaces = width - (column % width);
        " ".repeat(spaces)
    }

    /// The word the caret is on, or the selection when there is one.
    ///
    /// This is what smart highlighting marks: Notepad++ lights up every other
    /// occurrence of the word you are standing on. A selection wins, so selecting
    /// a phrase highlights the phrase rather than the word around it.
    ///
/// The word ending at the caret is preferred over the one starting at it, so
    /// that standing just after `foo` highlights `foo` and not the next token.
    pub fn highlight_word(&self) -> Option<Range<usize>> {
        let primary = self.selections.primary();
        if primary.start() != primary.end() {
            return Some(primary.range());
        }
        let len = self.doc.len_chars();
        let caret = self.caret();
        let mut start = caret;
        while start > 0 && self.words.is_word(self.doc.char_at(start - 1).unwrap_or(' ')) {
            start -= 1;
        }
        let mut end = caret;
        while end < len && self.words.is_word(self.doc.char_at(end).unwrap_or(' ')) {
            end += 1;
        }
        (end > start).then_some(start..end)
    }

    /// Every occurrence of `needle`, word boundaries ignored.
    ///
    /// `Mark All` marks what the user selected, and a selection is often not a
    /// word — `foo(` or `->` are perfectly reasonable things to mark.
    pub fn find_all(&self, needle: &str, limit: usize) -> Vec<Range<usize>> {
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }
        let text = self.doc.text();
        // An ASCII document's byte offsets are its character offsets, and
        // `byte_to_char` asks the rope once per match: a hundred thousand matches
        // of a common needle walked the rope two hundred thousand times to answer
        // what the offset already said.
        let ascii = text.is_ascii();
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(rel) = text[from..].find(needle) {
            let start = from + rel;
            let end = start + needle.len();
            out.push(if ascii {
                start..end
            } else {
                self.doc.byte_to_char(start)..self.doc.byte_to_char(end)
            });
            if out.len() >= limit {
                break;
            }
            from = start + needle.chars().next().map_or(1, char::len_utf8);
        }
        out
    }

    /// Every occurrence of `needle` inside `range`, under the given rules.
    ///
    /// The same answer [`Editor::find_all_matching`] gives, for the part of the
    /// document that is on screen: lighting up the word under the caret is asked
    /// for on every keystroke that changes the word, and one pass over a fifteen
    /// megabyte document was 9.9 ms of the ten a keystroke took there -- for
    /// ranges that the renderer only ever asks about for the rows it draws.
    ///
    /// `range` is in characters and clamped. A whole-word rule at the very edge
    /// of the range reads the edge as a boundary; callers pass a margin wider
    /// than what they draw so nothing they show sits on one.
    pub fn find_all_matching_in(
        &self,
        needle: &str,
        match_case: bool,
        whole_word: bool,
        limit: usize,
        range: Range<usize>,
    ) -> Vec<Range<usize>> {
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }
        let start = range.start.min(self.doc.len_chars());
        let end = range.end.min(self.doc.len_chars());
        if start >= end {
            return Vec::new();
        }
        let text = self.doc.slice(start..end);
        let mut out = Vec::new();
        // Byte to character inside the slice, counted forwards from one match's
        // start to the next: `byte_to_char` walks the rope from the start of the
        // document, which for a match a hundred megabytes in is a walk per match.
        // The anchor is the previous *start* rather than its end, because the
        // matcher answers every place a needle starts -- matches overlap inside a
        // repeated word, and counting from an end that is past the next start
        // would walk backwards.
        let (mut byte, mut chars) = (0usize, 0usize);
        for (found, found_end) in crate::search::literal_matches_any(&text, needle, match_case) {
            if found >= byte {
                chars += text[byte..found].chars().count();
                byte = found;
            }
            let from = chars;
            let to = from + text[found..found_end].chars().count();
            if whole_word && !crate::search::is_whole_word(&text, found, found_end, &self.words) {
                continue;
            }
            out.push((start + from)..(start + to));
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    /// Every occurrence of `needle` under the given matching rules.
    ///
    /// `whole_word` asks for word boundaries on both sides; `match_case` asks for
    /// an exact byte match rather than a case-folded one. Both are Notepad++'s
    /// four combinations, and they are separate flags rather than an enum because
    /// the menu offers the four combinations and nothing else.
    pub fn find_all_matching(
        &self,
        needle: &str,
        match_case: bool,
        whole_word: bool,
        limit: usize,
    ) -> Vec<Range<usize>> {
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }
        let text = self.doc.text();
        // The offsets come from the matcher and index `text` itself. They used
        // to come from a lowered copy of it, and lowering is not byte-stable --
        // a Kelvin sign is three bytes and folds to one -- so a document with one
        // such character in it sliced a multi-byte character in half. The
        // matcher answers in the original's bytes now; see
        // `search::literal_matches_any`.
        let ascii = text.is_ascii();
        let mut out = Vec::new();
        for (start, end) in crate::search::literal_matches_any(&text, needle, match_case) {
            if whole_word && !crate::search::is_whole_word(&text, start, end, &self.words) {
                continue;
            }
            out.push(if ascii {
                start..end
            } else {
                self.doc.byte_to_char(start)..self.doc.byte_to_char(end)
            });
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    /// The text a multi-select should look for: the selection, or the word under
    /// the caret when nothing is selected.
    pub fn multi_select_needle(&self) -> Option<String> {
        let primary = self.selections.primary();
        if primary.anchor != primary.caret {
            let (from, to) = (
                primary.anchor.min(primary.caret),
                primary.anchor.max(primary.caret),
            );
            return Some(self.doc.slice(from..to));
        }
        self.highlight_word()
            .map(|range| self.doc.slice(range.start..range.end))
    }

    /// Puts a caret on every occurrence of the current word or selection.
    ///
    /// Returns how many carets there now are. One occurrence is the one the user
    /// is already on, so a word that appears once leaves a single caret and the
    /// command has visibly done nothing -- which is the honest answer.
    pub fn select_all_occurrences(&mut self, match_case: bool, whole_word: bool) -> usize {
        let Some(needle) = self.multi_select_needle() else {
            return self.selections.len();
        };
        let found = self.find_all_matching(&needle, match_case, whole_word, MAX_MULTI_SELECT);
        if found.len() < 2 {
            return self.selections.len();
        }
        let sels: Vec<Selection> = found
            .into_iter()
            .map(|range| Selection::new(range.start, range.end))
            .collect();
        let main = sels.len() - 1;
        self.selections.set_selections(sels, main);
        self.undo.break_group();
        self.desired_col = None;
        self.selections.len()
    }

    /// Adds a caret on the next occurrence after the last one selected.
    ///
    /// Returns false when there is no next occurrence, which is the caller's cue
    /// to say so rather than to silently do nothing.
    pub fn select_next_occurrence(&mut self, match_case: bool, whole_word: bool) -> bool {
        let Some(needle) = self.multi_select_needle() else {
            return false;
        };
        let found = self.find_all_matching(&needle, match_case, whole_word, MAX_MULTI_SELECT);
        if found.is_empty() {
            return false;
        }
        let last = self
            .selections
            .iter()
            .map(|sel| sel.caret.max(sel.anchor))
            .max()
            .unwrap_or(0);
        let Some(next) = found.iter().find(|range| range.start >= last) else {
            return false;
        };
        let mut sels: Vec<Selection> = self.selections.iter().collect();
        sels.push(Selection::new(next.start, next.end));
        let main = sels.len() - 1;
        self.selections.set_selections(sels, main);
        self.undo.break_group();
        self.desired_col = None;
        true
    }

    /// Drops the current occurrence and moves on to the next one.
    ///
    /// Notepad++'s "Skip Current and Get Next": the occurrence you did not want
    /// stops being selected, and the caret lands on the following one so the next
    /// Select Next adds that instead. The remaining selections are left alone,
    /// which is what makes skipping useful in the middle of a long run.
    pub fn skip_occurrence(&mut self, match_case: bool, whole_word: bool) -> bool {
        let Some(needle) = self.multi_select_needle() else {
            return false;
        };
        let found = self.find_all_matching(&needle, match_case, whole_word, MAX_MULTI_SELECT);
        if found.is_empty() {
            return false;
        }
        let mut sels: Vec<Selection> = self.selections.iter().collect();
        // The occurrence being skipped is the primary one; with a single caret
        // there is nothing to drop, so only the move happens.
        if sels.len() > 1 {
            let primary = self.selections.primary_index();
            sels.remove(primary);
        }
        let last = sels
            .iter()
            .map(|sel| sel.caret.max(sel.anchor))
            .max()
            .unwrap_or(0);
        let Some(next) = found.iter().find(|range| range.start >= last) else {
            return false;
        };
        let main = sels.len();
        sels.push(Selection::new(next.start, next.start));
        self.selections.set_selections(sels, main);
        self.desired_col = None;
        true
    }

    /// Drops the most recently added caret, keeping at least one.
    pub fn undo_multi_select(&mut self) -> bool {
        if self.selections.len() <= 1 {
            return false;
        }
        let mut sels: Vec<Selection> = self.selections.iter().collect();
        sels.pop();
        let main = sels.len() - 1;
        self.selections.set_selections(sels, main);
        self.desired_col = None;
        true
    }

    /// What typing `c` should do, given the text around the caret.
    ///
    /// Notepad++ closes brackets and quotes as you type and steps over a closer
    /// that is already there. The rules that keep it from being annoying:
    ///
    /// - A selection is wrapped rather than replaced.
    /// - Nothing is closed in front of a word, so `(` before `foo` does not
    ///   produce `(foo)`.
    /// - A quote is not closed after a word, so `don't` stays `don't`.
    pub fn typed(&self, c: char) -> Typed {
        let len = self.doc.len_chars();
        let caret = self.caret();
        let next = (caret < len).then(|| self.doc.char_at(caret)).flatten();
        let prev = caret.checked_sub(1).and_then(|p| self.doc.char_at(p));

        // Typing a closer that is already there steps over it rather than
        // doubling it, which is what makes typing `()` by hand feel right.
        if self.pairs.closes(c) && next == Some(c) {
            return Typed::Skip;
        }
        let Some(close) = self.pairs.close_for(c) else {
            return Typed::Plain;
        };
        let primary = self.selections.primary();
        if primary.start() != primary.end() {
            return Typed::Pair(close);
        }
        if next == Some(close) {
            return Typed::Skip;
        }
        if next.is_some_and(|c| self.words.is_word(c)) {
            return Typed::Plain;
        }
        let quote = c == close;
        if quote
            && (prev.is_some_and(|c| self.words.is_word(c))
                || next.is_some_and(|c| self.words.is_word(c)))
        {
            return Typed::Plain;
        }
        Typed::Pair(close)
    }

    /// The bracket pair the caret is next to, as `(open, close)`.
    ///
    /// The character before the caret is tried first, then the one at it, so
    /// both "just typed a brace" and "just moved past one" highlight.
    ///
    /// The scan is bounded: a file with an unbalanced brace would otherwise walk
    /// to the end of the document on every keystroke. It also does not know about
    /// strings or comments, which is the same trade Notepad++ makes — a brace
    /// inside a string still matches, and the alternative is running the lexer
    /// from the top of the file on every caret move.
    pub fn matching_brace(&self) -> Option<(usize, usize)> {
        let len = self.doc.len_chars();
        let caret = self.caret();
        for pos in [caret.checked_sub(1), Some(caret)].into_iter().flatten() {
            if pos >= len {
                continue;
            }
            let Some(c) = self.doc.char_at(pos) else {
                continue;
            };
            let (open, close, forward) = match c {
                '(' => ('(', ')', true),
                '[' => ('[', ']', true),
                '{' => ('{', '}', true),
                ')' => ('(', ')', false),
                ']' => ('[', ']', false),
                '}' => ('{', '}', false),
                _ => continue,
            };
            if let Some(partner) = self.scan_brace(pos, open, close, forward) {
                return Some(if forward {
                    (pos, partner)
                } else {
                    (partner, pos)
                });
            }
        }
        None
    }

    /// Walks from `pos` looking for the bracket that balances it.
    fn scan_brace(&self, pos: usize, open: char, close: char, forward: bool) -> Option<usize> {
        /// How far to look before giving up, in characters.
        const WINDOW: usize = 200_000;
        let len = self.doc.len_chars();
        let (from, to) = if forward {
            (pos, (pos + WINDOW).min(len))
        } else {
            (pos.saturating_sub(WINDOW), pos + 1)
        };
        let text = self.doc.slice(from..to);
        let mut depth = 0i32;
        if forward {
            for (byte, ch) in text.char_indices().skip(1) {
                if ch == open {
                    depth += 1;
                } else if ch == close {
                    if depth == 0 {
                        return Some(from + text[..byte].chars().count());
                    }
                    depth -= 1;
                }
            }
        } else {
            for (byte, ch) in text.char_indices().rev().skip(1) {
                if ch == close {
                    depth += 1;
                } else if ch == open {
                    if depth == 0 {
                        return Some(from + text[..byte].chars().count());
                    }
                    depth -= 1;
                }
            }
        }
        None
    }

    /// The first and last line the selection covers, or the caret line.
    ///
    /// A selection that ends exactly at the start of a line does not include
    /// that line: dragging down to column zero of line 5 and then sorting should
    /// not drag line 5 into the sort.
    pub fn selected_lines(&self) -> (usize, usize) {
        let sel = self.selections.primary();
        let first = self.doc.char_to_line(sel.start());
        let mut last = self.doc.char_to_line(sel.end());
        if last > first && self.doc.line_to_char(last) == sel.end() {
            last -= 1;
        }
        (first, last)
    }

    /// The character range covering whole lines `first..=last`, terminators
    /// included.
    pub fn line_block(&self, first: usize, last: usize) -> Range<usize> {
        let start = self.doc.line_to_char(first);
        let end = if last + 1 < self.doc.len_lines() {
            self.doc.line_to_char(last + 1)
        } else {
            self.doc.len_chars()
        };
        start..end
    }

    /// Applies `f` to the whole lines the selection covers, as one undo step.
    ///
    /// Returns false when `f` leaves the text unchanged, so the caller can skip
    /// the undo entry and the redraw.
    pub fn transform_lines(&mut self, f: impl Fn(&str) -> String) -> bool {
        let (first, last) = self.selected_lines();
        self.transform_span(first, last, f)
    }

    /// Applies `f` to the whole lines the selection covers, as one undo step,
    /// leaving the caret on the line it was on.
    ///
    /// The text commands change the text, not the place the reader is working.
    /// [`Self::transform_lines`] leaves the caret after what it inserted, which
    /// is what a command that makes lines wants -- a duplicate, a move onto the
    /// copy -- and what lowercasing a line does not: the caret would land on the
    /// next line, and the second press of the same chord would reach a line the
    /// reader never pointed at.
    ///
    /// The column is kept too, except across a change of the line's own leading
    /// whitespace, which the caret follows: indenting a line with the caret
    /// after its text would otherwise leave the caret inside the indent it just
    /// made.
    pub fn transform_lines_keeping_caret(
        &mut self,
        f: impl Fn(&str) -> String,
    ) -> bool {
        let (first, last) = self.selected_lines();
        let caret = self.selections.primary().caret;
        let line = self.doc.char_to_line(caret);
        let column = caret - self.doc.line_to_char(line);
        let lead = leading_space(&self.doc.line(line));
        if !self.transform_span(first, last, f) {
            return false;
        }
        let line = line.min(self.doc.len_lines().saturating_sub(1));
        let text = self.doc.line(line);
        let shift = leading_space(&text) as isize - lead as isize;
        let column = (column as isize + shift).max(0) as usize;
        let column = column.min(text.chars().count());
        self.selections
            .set_caret(self.doc.line_to_char(line) + column);
        self.desired_col = None;
        true
    }

    /// Applies `f` to lines `first..=last`, as one undo step.
    pub fn transform_span(
        &mut self,
        first: usize,
        last: usize,
        f: impl Fn(&str) -> String,
    ) -> bool {
        let range = self.line_block(first, last);
        let text = self.doc.slice(range.clone());
        let new = f(&text);
        if new == text {
            return false;
        }
        self.replace_ranges(&[(range, new)]);
        true
    }

    /// The selections of a rectangular block, one per line, when there is one.
    ///
    /// `select_block` builds a column block as one selection per line, in line
    /// order, each inside a line of its own; this is that shape read back. A
    /// row of carets from `Ctrl+Alt+Down` is not one -- it is several places to
    /// type, not a rectangle -- and neither is a single selection, so both give
    /// `None` and the caller works on whole lines.
    fn column_block(&self) -> Option<Vec<Range<usize>>> {
        if self.selections.len() < 2 {
            return None;
        }
        let mut lines = Vec::with_capacity(self.selections.len());
        let mut ranges = Vec::with_capacity(self.selections.len());
        for selection in self.selections.iter() {
            let line = self.doc.char_to_line(selection.start());
            if self.doc.char_to_line(selection.end()) != line {
                return None;
            }
            lines.push(line);
            ranges.push(selection.range());
        }
        if !lines.windows(2).all(|pair| pair[0] < pair[1]) {
            return None;
        }
        Some(ranges)
    }

    /// Runs one of `nn_core::ops`' text commands over the selection, as one
    /// undo step, leaving the caret on the line it was on.
    ///
    /// A column block sorts its own fragments rather than the whole lines they
    /// stand on, which is the manual's rectangle and the reason a table's one
    /// column can be put in order without dragging the rest of each row with
    /// it. Every other command is about lines -- a join makes fewer of them, a
    /// dedupe may -- so a rectangle is no answer to give it, and the whole lines
    /// are used as before.
    pub fn text_command(&mut self, name: &str, options: &crate::ops::Options) -> bool {
        if crate::ops::sorts(name) {
            if let Some(sorted) = self.sort_column_block(name, options) {
                return sorted;
            }
        }
        self.transform_lines_keeping_caret(|text| {
            crate::ops::run(name, text, options).unwrap_or_else(|_| text.to_string())
        })
    }

    /// Sorts the fragments a column block covers, or `None` when the selection
    /// is not one.
    ///
    /// The command runs once over the fragments joined into a block of lines and
    /// the answer is split back, so every comparison the menu offers -- the
    /// fourteen sorts, their directions and their keys -- is the same one here
    /// without a second table to keep in step. Fragments are pieces of one line
    /// each, so they carry no terminator of their own and the split is exact.
    fn sort_column_block(
        &mut self,
        name: &str,
        options: &crate::ops::Options,
    ) -> Option<bool> {
        let ranges = self.column_block()?;
        if self.doc.is_read_only() {
            return Some(false);
        }
        let fragments: Vec<String> = ranges
            .iter()
            .map(|range| self.doc.slice(range.clone()))
            .collect();
        let sorted = crate::ops::run(name, &fragments.join("\n"), options).ok()?;
        let sorted: Vec<&str> = sorted.split('\n').collect();
        if sorted.len() != fragments.len() {
            return Some(false);
        }
        if sorted
            .iter()
            .zip(&fragments)
            .all(|(new, old)| *new == old)
        {
            return Some(false);
        }
        // The rectangle is put back where it was, because sorting a column is
        // about the column a reader drew rather than about the runs that
        // happened to land in it: the fragments have changed length, so the
        // corners are read off the block's own edges -- the widest of them,
        // because a short line clamps its edge inwards and would otherwise
        // shrink the block.
        let first = self.doc.char_to_line(ranges[0].start);
        let last = self.doc.char_to_line(ranges[ranges.len() - 1].start);
        let left = ranges
            .iter()
            .map(|range| range.start - self.doc.line_to_char(self.doc.char_to_line(range.start)))
            .max()
            .unwrap_or(0);
        let right = ranges
            .iter()
            .map(|range| range.end - self.doc.line_to_char(self.doc.char_to_line(range.start)))
            .max()
            .unwrap_or(0);
        let edits: Vec<(Range<usize>, String)> = ranges
            .into_iter()
            .zip(sorted)
            .map(|(range, text)| (range, text.to_string()))
            .collect();
        self.replace_ranges(&edits);
        self.select_block((first, left), (last, right));
        Some(true)
    }

    /// Repeats the selected lines below themselves.
    pub fn duplicate_lines(&mut self) -> bool {
        self.transform_lines(crate::lines::duplicate)
    }

    /// Moves the selected lines one line up or down.
    ///
    /// The block is widened by the neighbouring line so the transform can rotate
    /// within it; at the top or bottom of the document there is nothing to swap
    /// with and the call is a no-op.
    pub fn move_lines(&mut self, up: bool) -> bool {
        let (first, last) = self.selected_lines();
        if up {
            if first == 0 {
                return false;
            }
            self.transform_span(first - 1, last, |text| crate::lines::shift(text, true))
        } else {
            if last + 1 >= self.doc.len_lines() {
                return false;
            }
            self.transform_span(first, last + 1, |text| crate::lines::shift(text, false))
        }
    }

    /// Deletes every line the selection touches, terminators included.
    ///
    /// The last line of the document has no terminator to take with it, so the
    /// block is widened backwards instead: deleting the final line leaves the
    /// caret at the end of the line above rather than on an empty one.
    pub fn delete_lines(&mut self) -> bool {
        let (first, last) = self.selected_lines();
        let mut range = self.line_block(first, last);
        if range.is_empty() {
            return false;
        }
        if range.end == self.doc.len_chars() && first > 0 {
            // Take the terminator before the block instead of the one after it,
            // which does not exist.
            range.start = self.doc.line_to_char(first) - 1;
        }
        self.replace_ranges(&[(range, String::new())]);
        true
    }

    /// Selects the whole line the caret is on, terminator excluded.
    pub fn select_line(&mut self) {
        let line = self.caret_line();
        let range = self.doc.line_range(line);
        self.select_range(range);
    }

    // ---- the pointer's units ---------------------------------------------

    /// The unit of text at `pos`, for a double click.
    ///
    /// A word, or the run of whitespace or punctuation the position sits in --
    /// see [`unit_class`]. The run never crosses a line ending, so a double
    /// click on the space before a newline takes that space rather than the
    /// indentation of the line below.
    ///
    /// A position on a line ending, or past the end of the document, counts as
    /// a press on the last character of the line it is on: that is where the
    /// pointer actually is when it is beyond the text, and selecting the newline
    /// is never what the second press of a double click meant. An empty line
    /// gives `None`, because there is nothing there to select.
    pub fn word_range_at(&self, pos: usize) -> Option<Range<usize>> {
        let len = self.doc.len_chars();
        if len == 0 {
            return None;
        }
        let line = self.doc.char_to_line(pos.min(len));
        let bounds = self.doc.line_range(line);
        if bounds.is_empty() {
            return None;
        }
        let seed = pos.clamp(bounds.start, bounds.end - 1);
        let class = unit_class(self.doc.char_at(seed)?, &self.words);
        let same = |doc: &Document, i: usize| {
            doc.char_at(i).is_some_and(|c| unit_class(c, &self.words) == class)
        };
        let mut start = seed;
        while start > bounds.start && same(&self.doc, start - 1) {
            start -= 1;
        }
        let mut end = seed + 1;
        while end < bounds.end && same(&self.doc, end) {
            end += 1;
        }
        Some(start..end)
    }

    /// The line at `pos`, terminator included, for a triple click.
    ///
    /// Including the terminator is what makes the result useful: copy a line
    /// selected this way and pasting it gives a line, not a line and half of the
    /// next one glued together.
    pub fn line_range_at(&self, pos: usize) -> Range<usize> {
        let line = self.doc.char_to_line(pos.min(self.doc.len_chars()));
        let bounds = self.doc.line_range(line);
        let mut end = bounds.end;
        while self
            .doc
            .char_at(end)
            .is_some_and(|c| c == '\n' || c == '\r')
        {
            end += 1;
        }
        bounds.start..end
    }

    /// Selects the word, or the run of whitespace or punctuation, under `pos`.
    ///
    /// Nothing to select -- an empty line, an empty document -- leaves the
    /// selection where it was rather than clearing it, so a double click on
    /// blank space past the text does not throw away what the user had.
    pub fn select_word_at(&mut self, pos: usize) {
        if let Some(range) = self.word_range_at(pos) {
            self.select_range(range);
        }
    }

    /// Selects the line under `pos`, terminator included.
    pub fn select_line_at(&mut self, pos: usize) {
        let range = self.line_range_at(pos);
        self.select_range(range);
    }

    /// Deletes the selection, or the character before the caret.
    ///
    /// With several carets every one of them deletes, as a single undo step.
    pub fn backspace(&mut self) {
        if self.selections.len() > 1 {
            self.delete_at_carets(false);
            return;
        }
        let sel = self.selections.primary();
        if !sel.is_empty() {
            self.delete_range(sel.range());
            return;
        }
        if sel.caret == 0 {
            return;
        }
        // Over a line's own indentation, `Backspace Unindents` takes the line
        // back to the previous tab stop instead of eating one space. Only where
        // the caret is still inside the whitespace the line starts with: after
        // the first word, a Backspace is a Backspace.
        if self.indent.backspace_unindents {
            if let Some(range) = self.unindent_range() {
                self.delete_range(range);
                return;
            }
        }
        self.delete_range(sel.caret - 1..sel.caret);
    }

    /// The run a Backspace over indentation should take, when it should.
    ///
    /// From the previous tab stop, or from the start of the leading whitespace
    /// when that is nearer: pressing Backspace twice goes back two stops and
    /// stops at the margin rather than deleting the line's first character. A
    /// tab standing in that run goes with it, because it is what a stop is.
    fn unindent_range(&self) -> Option<Range<usize>> {
        let width = self.indent.width.max(1);
        let line = self.caret_line();
        let start = self.doc.line_to_char(line);
        let caret = self.caret();
        let before = self.doc.slice(start..caret);
        if !before.chars().all(|ch| ch == ' ' || ch == '\t') {
            return None;
        }
        let column = display_width(&self.doc, start, caret, width);
        if column == 0 {
            return None;
        }
        // Back to the stop below this column, but no further than the margin.
        let target = (column - 1) / width * width;
        let mut at = caret;
        while at > start && display_width(&self.doc, start, at - 1, width) >= target {
            at -= 1;
        }
        Some(at..caret)
    }

    /// Deletes the selection, or the character after the caret.
    ///
    /// With several carets every one of them deletes, as a single undo step.
    pub fn delete_forward(&mut self) {
        if self.selections.len() > 1 {
            self.delete_at_carets(true);
            return;
        }
        let sel = self.selections.primary();
        if !sel.is_empty() {
            self.delete_range(sel.range());
        } else if sel.caret < self.doc.len_chars() {
            self.delete_range(sel.caret..sel.caret + 1);
        }
    }

    /// Deletes one character at every caret, backwards or forwards.
    ///
    /// The whole run is one undo step spanning from the first deletion to the
    /// last, with the untouched text between them carried in both strings --
    /// the same shape `insert` uses, so undo puts every line back at once
    /// instead of one line per press.
    ///
    /// A caret with nothing to delete in that direction (at the start of the
    /// document going backwards, at the end going forwards) is skipped rather
    /// than clamped, so it stays where it is while its neighbours eat.
    fn delete_at_carets(&mut self, forward: bool) {
        let primary = self.selections.primary();
        let main = self.selections.main_index();
        let mut ranges: Vec<(Range<usize>, bool)> = Vec::with_capacity(self.selections.len());
        for (i, sel) in self.selections.iter().enumerate() {
            let range = if !sel.is_empty() {
                sel.range()
            } else if forward {
                if sel.caret >= self.doc.len_chars() {
                    continue;
                }
                sel.caret..sel.caret + 1
            } else {
                if sel.caret == 0 {
                    continue;
                }
                sel.caret - 1..sel.caret
            };
            ranges.push((range, i == main));
        }
        if ranges.is_empty() {
            return;
        }
        ranges.sort_by_key(|(r, _)| r.start);
        // Two carets on adjacent characters can name the same character; the
        // second deletion would then take text the first one already took.
        ranges.dedup_by(|a, b| a.0.start < b.0.end);
        let main = ranges.iter().position(|(_, p)| *p).unwrap_or(0);

        let span = ranges[0].0.start..ranges[ranges.len() - 1].0.end;
        let removed = self.doc.slice(span.clone());
        for (range, _) in ranges.iter().rev() {
            self.doc.remove(range.clone());
        }

        // Each caret lands at the start of the range it deleted, shifted by the
        // net change of every deletion below it.
        let mut carets = Vec::with_capacity(ranges.len());
        let mut delta = 0isize;
        for (range, _) in &ranges {
            carets.push((range.start as isize + delta) as usize);
            delta -= (range.end - range.start) as isize;
        }
        let new_len = (span.end - span.start) as isize + delta;
        let inserted = self.doc.slice(span.start..span.start + new_len as usize);

        self.undo.break_group();
        self.record(Edit {
            range: span,
            removed,
            inserted,
            caret_before: primary.caret,
            caret_after: carets[main],
        });
        self.selections.set_carets(carets, main);
        self.desired_col = None;
    }

    /// Removes `range` and records it for undo.
    fn delete_range(&mut self, range: Range<usize>) {
        let removed = self.doc.slice(range.clone());
        let caret_before = self.selections.primary().caret;
        self.doc.remove(range.clone());
        self.record(Edit {
            range: range.clone(),
            removed,
            inserted: String::new(),
            caret_before,
            caret_after: range.start,
        });
        self.selections.set_caret(range.start);
        self.desired_col = None;
    }

    /// Records `edit` with the context the change-history panel needs.
    ///
    /// The line is read from the document *after* the edit, which is correct
    /// because an edit begins at `range.start` and nothing before that offset
    /// moved. Reading it here rather than in the panel is what lets the panel
    /// show where an old change happened without keeping old documents around.
    fn record(&mut self, edit: Edit) {
        let at = edit.range.start.min(self.doc.len_chars());
        let line = self.doc.char_to_line(at) + 1;
        self.undo.push_step(Step {
            edit,
            at: now_secs().max(0) as u64,
            line,
        });
    }

    /// The undo steps, oldest first, for the change-history panel.
    pub fn history(&self) -> &[Step] {
        self.undo.steps()
    }

    /// Drops the whole undo history.
    ///
    /// The document is left as it is: this is "forget how we got here", not
    /// "revert". Notepad++'s Clear Change History means the same thing, and a
    /// command that silently reverted the file would be a trap.
    pub fn clear_history(&mut self) {
        self.undo.clear();
    }

    /// The steps that can be redone, newest first.
    pub fn redo_history(&self) -> &[Step] {
        self.undo.redo_steps()
    }

    /// Reverts the document to the state after `keep` undo steps.
    ///
    /// Returns how many steps were reverted. The reverted steps land on the redo
    /// stack, so the revert is itself undoable and Ctrl+Y walks forward again.
    pub fn revert_to(&mut self, keep: usize) -> usize {
        let steps = self.undo.truncate_to(keep);
        for step in &steps {
            self.replace_doc(step.edit.undo_range(), &step.edit.removed);
        }
        if let Some(last) = steps.last() {
            self.selections.set_caret(last.edit.caret_before);
        }
        self.desired_col = None;
        steps.len()
    }

    /// Reverts the last edit. Returns whether anything happened.
    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.undo.undo() else {
            return false;
        };
        self.replace_doc(edit.undo_range(), &edit.removed);
        self.selections.set_caret(edit.caret_before);
        self.desired_col = None;
        true
    }

    /// Reapplies the last undone edit. Returns whether anything happened.
    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.undo.redo() else {
            return false;
        };
        self.replace_doc(edit.redo_range(), &edit.inserted);
        self.selections.set_caret(edit.caret_after);
        self.desired_col = None;
        true
    }

    /// Ends the current coalescing group, so the next edit starts a new step.
    ///
    /// Typing coalesces into one undo step; anything that is not typing calls
    /// this so the next keystroke starts fresh. Exposed because a caller that
    /// drives the editor programmatically — a macro replay, a test — needs the
    /// same control over step boundaries that the key handler has.
    pub fn break_undo_group(&mut self) {
        self.undo.break_group();
    }

    /// Replaces the text wholesale, keeping the caret and dropping the history.
    ///
    /// The second view on a cloned document calls this: it is the moment the
    /// text it was showing is no longer its own. The caret is clamped to the new
    /// text rather than moved to the top, because a clone is opened to watch a
    /// second place in a file and a caret that jumped home on every keystroke in
    /// the other view would take that place away.
    ///
    /// The twin's styling and fold levels come along, so the clone keeps the
    /// colours instead of re-lexing the file on each keystroke. See
    /// [`Document::mirror_from`]. The dirty flag is taken from the twin rather
    /// than derived: a view that decided for itself would show a pencil the
    /// other one does not.
    pub fn adopt(&mut self, source: &Document) {
        let caret = self.caret();
        self.doc.mirror_from(source);
        self.forget_history();
        self.set_caret(caret);
        // After `set_caret`, which breaks the undo group but does not touch the
        // flag; `mirror_from` marks the document changed, so the flag goes on
        // last.
        self.doc.set_dirty(source.is_dirty());
    }

    /// Discards the undo and redo history, keeping the text.
    ///
    /// The second view on a cloned document needs this. Its text is replaced
    /// wholesale by the twin's, so every range its history holds describes a
    /// document that no longer exists; replaying one would cut at an offset that
    /// may now be past the end. Forgetting is the only safe state, and it costs
    /// the user nothing they were promised: the clone's history was about text
    /// the clone no longer holds.
    pub fn forget_history(&mut self) {
        self.undo.clear();
        self.desired_col = None;
    }

    /// Whether there is anything to undo.
    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    /// Whether there is anything to redo.
    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    // ---- scrolling ------------------------------------------------------

    /// Scrolls by `dy` pixels, positive meaning down.
    pub fn scroll_pixels(&mut self, dy: f32) {
        let total = self.doc.visible_line_count();
        self.viewport.scroll_pixels(dy, total);
    }

    /// Where the pane stands in the document, in pixels from the first line.
    pub fn position_pixels(&self) -> f32 {
        self.viewport.position_pixels()
    }

    /// Moves the pane to a position in pixels, clamped to the document.
    pub fn scroll_to_pixels(&mut self, pos: f32) {
        let total = self.doc.visible_line_count();
        self.viewport.scroll_to_pixels(pos, total);
    }

    /// The furthest the pane may stand, in pixels.
    pub fn max_pixels(&mut self) -> f32 {
        let total = self.doc.visible_line_count();
        self.viewport.max_pixels(total)
    }

    /// Scrolls by `delta` lines, positive meaning down.
    pub fn scroll_lines(&mut self, delta: i64) {
        let total = self.doc.visible_line_count();
        self.viewport.scroll_lines(delta, total);
    }

    /// Scrolls horizontally by `dx` pixels.
    pub fn scroll_x(&mut self, dx: f32) {
        let widest = self.widest_visible_line() as f32 * self.viewport.char_width;
        self.viewport.scroll_x(dx, widest);
    }

    /// The longest visible line, in characters.
    fn widest_visible_line(&mut self) -> usize {
        if self.doc.wrap_cols() != 0 {
            return 0;
        }
        let total = self.doc.visible_line_count();
        let range = self.viewport.visible_lines(total);
        range
            .map(|row| {
                let line = self.doc.line_of_row(row);
                self.doc.line_len(line)
            })
            .max()
            .unwrap_or(0)
    }

    /// The row the caret is drawn at, once folding and wrapping have had their
    /// say.
    ///
    /// `None` when the caret's line is inside a collapsed block: there is no row
    /// to point at until the block is revealed, which is why
    /// [`Self::ensure_caret_visible`] reveals first and asks afterwards. A
    /// caller that only wants to know whether the caret is on screen can use
    /// this without moving the document at all.
    pub fn caret_row(&mut self) -> Option<usize> {
        let caret = self.caret();
        let line = self.doc.char_to_line(caret);
        let first = self.doc.row_of_line(line)?;
        let column = caret - self.doc.line_to_char(line);
        // The segment the caret's column falls in, read from the same break
        // offsets the drawer draws by. With no wrapping every column is in
        // segment 0, which is the row the line already has.
        Some(first + self.doc.segment_at(line, column) as usize)
    }

    /// Scrolls the minimum amount needed to show the caret.
    pub fn ensure_caret_visible(&mut self) {
        let caret = self.caret();
        let line = self.doc.char_to_line(caret);
        // Moving into a collapsed block expands it, which is what Notepad++ does
        // and what keeps the caret from disappearing.
        self.doc.reveal_line(line);
        let Some(row) = self.caret_row() else {
            return;
        };
        let total = self.doc.visible_line_count();
        self.viewport.ensure_line_visible(row, total);
        let wrap = self.doc.wrap_cols();
        if wrap == 0 {
            // The column is recomputed rather than carried: `caret_row` owns the
            // only subtraction that needs it, and a second variable that had to
            // stay equal to it would be one more thing to keep right. Virtual
            // space is counted in: a caret standing past the line's end has to
            // scroll into view like one on text, and the empty space it stands in
            // is part of how wide the content is.
            let standing = self.selections.primary().virtual_column;
            let column = caret - self.doc.line_to_char(line) + standing;
            let x = column as f32 * self.viewport.char_width;
            let content =
                (self.doc.line_len(line) + standing) as f32 * self.viewport.char_width;
            self.viewport.ensure_x_visible(x, content);
        } else {
            // Wrapped text never scrolls sideways: every row fits the window.
            self.viewport.scroll_x = 0.0;
        }
    }

    /// Remaps carets across an edit that happened outside the editor's control.
    pub fn remap_selections(&mut self, range: &Range<usize>, new_len: usize) {
        self.selections.map(|pos| map_position(pos, range, new_len));
    }

    // ---- styled marks ----------------------------------------------------

    /// The marks painted in `style`.
    pub fn marks(&self, style: usize) -> &[Range<usize>] {
        self.marks.get(style).map(Vec::as_slice).unwrap_or(&[])
    }

    /// How many marks every style holds, for a status line.
    pub fn mark_counts(&self) -> [usize; MARK_STYLES] {
        let mut out = [0usize; MARK_STYLES];
        for (slot, marks) in out.iter_mut().zip(&self.marks) {
            *slot = marks.len();
        }
        out
    }

    /// Paints every occurrence of the current word or selection in `style`.
    ///
    /// Returns how many marks there now are. The needle is the same one
    /// multi-select uses, so "style all occurrences" and "select all occurrences"
    /// always agree about what an occurrence is.
    pub fn style_all_occurrences(&mut self, style: usize, match_case: bool, whole_word: bool) -> usize {
        let Some(needle) = self.multi_select_needle() else {
            return self.marks(style).len();
        };
        let found = self.find_all_matching(&needle, match_case, whole_word, MAX_MULTI_SELECT);
        if let Some(slot) = self.marks.get_mut(style) {
            *slot = found;
        }
        self.marks(style).len()
    }

    /// Replaces the marks in `style` with `ranges`, and returns how many there
    /// are.
    ///
    /// Mark All computes its own matches -- the search bar's pattern with the
    /// bar's options, which is not what the caret is on -- so it cannot go
    /// through `style_all_occurrences`.
    pub fn set_marks(&mut self, style: usize, ranges: Vec<Range<usize>>) -> usize {
        let Some(slot) = self.marks.get_mut(style) else {
            return 0;
        };
        *slot = ranges;
        slot.len()
    }

    /// Paints just the occurrence the caret is on, or the selection.
    ///
    /// Returns false when there is nothing to paint, which is the caller's cue to
    /// say so rather than to leave the user wondering.
    pub fn style_one_token(&mut self, style: usize) -> bool {
        let Some(needle) = self.multi_select_needle() else {
            return false;
        };
        let primary = self.selections.primary();
        let range = if primary.is_empty() {
            match self.highlight_word() {
                Some(range) => range,
                None => return false,
            }
        } else {
            primary.range()
        };
        if self.doc.slice(range.clone()) != needle {
            return false;
        }
        let Some(slot) = self.marks.get_mut(style) else {
            return false;
        };
        if slot.contains(&range) {
            return true;
        }
        slot.push(range);
        slot.sort_by_key(|mark| mark.start);
        true
    }

    /// Drops every mark in `style`.
    pub fn clear_style(&mut self, style: usize) {
        if let Some(slot) = self.marks.get_mut(style) {
            slot.clear();
        }
    }

    /// Drops every mark in every style.
    pub fn clear_all_styles(&mut self) {
        for slot in &mut self.marks {
            slot.clear();
        }
    }

    /// Moves the caret to the next or previous mark in `style`.
    ///
    /// Wraps at both ends, because a jump that refused to wrap would leave the
    /// user pressing the key and getting nothing at the last mark.
    pub fn jump_mark(&mut self, style: usize, forward: bool) -> bool {
        let marks = self.marks(style);
        if marks.is_empty() {
            return false;
        }
        let caret = self.caret();
        let target = if forward {
            marks
                .iter()
                .find(|mark| mark.start > caret)
                .or_else(|| marks.first())
        } else {
            marks
                .iter()
                .rev()
                .find(|mark| mark.end < caret)
                .or_else(|| marks.last())
        };
        let Some(target) = target else {
            return false;
        };
        let start = target.start;
        self.select_range(start..target.end);
        self.ensure_caret_visible();
        true
    }

    /// The text of every mark in `style`, one per line.
    ///
    /// One per line rather than concatenated: the marks are hits, and a list of
    /// hits pasted into a document is only readable if each one starts on its own
    /// line.
    pub fn styled_text(&self, style: usize) -> String {
        self.marks(style)
            .iter()
            .map(|mark| self.doc.slice(mark.clone()))
            .collect::<Vec<String>>()
            .join("\n")
    }

    /// Replaces `range` with `text`, keeping the marks in step.
    ///
    /// Every document mutation goes through here rather than calling
    /// `doc.replace` directly. The marks are character offsets, so an edit below
    /// one would otherwise leave it pointing at the wrong text — and an edit
    /// inside one would leave it pointing at text that no longer exists.
    /// Moves the marks across a batch of replacements applied as one span.
    ///
    /// A mark before an edit stays where it is, a mark after one moves by the
    /// difference the edits before it made, and a mark inside one goes to the
    /// end of that edit's replacement -- which is what mapping it across the
    /// edits one at a time did, and what the boxes and the search highlights
    /// expect. A mark the edits swallowed whole is dropped, as a single edit
    /// drops one.
    fn remap_marks(&mut self, edits: &[(Range<usize>, String)]) {
        if self.marks.iter().all(|marks| marks.is_empty()) {
            return;
        }
        let mut places: Vec<Place> = Vec::with_capacity(edits.len());
        let mut delta = 0isize;
        for (range, text) in edits {
            let new_len = text.chars().count() as isize;
            let start = (range.start as isize + delta) as usize;
            delta += new_len - (range.end - range.start) as isize;
            places.push(Place {
                range: range.clone(),
                replaced_end: (start as isize + new_len) as usize,
                delta_after: delta,
            });
        }
        for marks in &mut self.marks {
            for mark in marks.iter_mut() {
                let start = map_across(mark.start, &places);
                let end = map_across(mark.end, &places);
                *mark = start..end.max(start);
            }
            marks.retain(|mark| !mark.is_empty());
        }
    }

    fn replace_doc(&mut self, range: Range<usize>, text: &str) {
        let new_len = text.chars().count();
        self.doc.replace(range.clone(), text);
        for marks in &mut self.marks {
            for mark in marks.iter_mut() {
                let start = map_mark(mark.start, &range, new_len);
                let end = map_mark(mark.end, &range, new_len);
                *mark = start..end.max(start);
            }
            // A mark the edit swallowed whole is no longer a mark.
            marks.retain(|mark| !mark.is_empty());
        }
    }
}

/// How many bytes the first `chars` characters of `text` take.
///
/// `plain` says the text is ASCII, where the answer is the count itself -- which
/// is every Replace All over source code, and the reason this is a helper rather
/// than a walk.
fn gap_bytes(text: &str, chars: usize, plain: bool) -> usize {
    if plain {
        return chars.min(text.len());
    }
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(at, _)| at)
}

/// One edit of a batch: where it was, where its replacement ends in the new
/// text, and how far everything after it moved.
struct Place {
    range: Range<usize>,
    replaced_end: usize,
    delta_after: isize,
}

/// Maps a position of the old document through a sorted batch of edits.
///
/// A position inside an edit goes to the end of that edit's replacement, and one
/// after it moves by the difference the edits before it made -- the rule a single
/// edit is mapped by, applied to the batch in one pass rather than one edit at a
/// time.
fn map_across(pos: usize, places: &[Place]) -> usize {
    let before = match places.binary_search_by(|place| place.range.start.cmp(&pos)) {
        Ok(at) => at,
        Err(0) => return pos,
        Err(at) => at - 1,
    };
    let place = &places[before];
    match pos < place.range.end {
        true => place.replaced_end,
        false => (pos as isize + place.delta_after).max(0) as usize,
    }
}

/// Maps a mark's offset across an edit.
///
/// Differs from [`map_position`] in one case: a position exactly at the start of
/// the edit moves with it. A caret at that point should stay put — typing there
/// pushes the caret forward explicitly — but a mark covers text, and text that
/// was at the insertion point has been pushed along.
fn map_mark(pos: usize, range: &Range<usize>, new_len: usize) -> usize {
    if pos < range.start {
        pos
    } else if pos >= range.end {
        pos - (range.end - range.start) + new_len
    } else {
        range.start + new_len
    }
}

/// The display column `to` stands at, counted from `from`.
///
/// A tab jumps to the next stop and every other character takes one column: the
/// editor has no glyph widths, because a width is a font's answer and this is the
/// piece that owns the text. A wide glyph therefore counts as one here, which is
/// consistent with the column the status bar prints and is what an indent rule
/// needs -- it is counting the whitespace in front of a line, and whitespace is
/// one column a character.
fn display_width(doc: &Document, from: usize, to: usize, width: usize) -> usize {
    let width = width.max(1);
    let mut column = 0;
    for index in from..to {
        match doc.char_at(index) {
            Some('\t') => column = (column / width + 1) * width,
            Some(_) => column += 1,
            None => break,
        }
    }
    column
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::numbering::Numbering;

    fn editor(text: &str) -> Editor {
        Editor::new(Document::from_text(text))
    }

    /// A paste from Windows lands with `\n` terminators, not `\r\n`.
    ///
    /// The rope's invariant is one terminator, and a `\r` left in it is
    /// invisible, breaks the end-of-line anchors of a search, and saves as
    /// `\r\r\n` in a CRLF document. The terminal front-end folded its pastes and
    /// the window did not; the fold belongs where both of them write, which is
    /// here.
    #[test]
    fn a_windows_paste_is_folded_to_line_feeds() {
        let mut ed = editor("");
        ed.insert("one\r\ntwo\r\nthree");
        assert_eq!(ed.doc.text(), "one\ntwo\nthree");
        // A lone carriage return is a terminator too, and nothing else is
        // touched: a `\r` is the only character this rewrite knows about.
        ed.insert("\r");
        assert_eq!(ed.doc.text(), "one\ntwo\nthree\n");
        ed.insert("plain");
        assert_eq!(ed.doc.text(), "one\ntwo\nthree\nplain");
    }

    /// Typing into virtual space records an edit that undoes to what was there.
    ///
    /// Two carets standing past the ends of their lines insert padding and a
    /// character each. The padding is part of the edit, so it is part of the
    /// shift every caret below takes; leaving it out made one undo put the
    /// buffer back with a line duplicated and the padding still in it.
    #[test]
    fn an_undo_of_a_virtual_space_insert_puts_the_lines_back() {
        let mut ed = editor("a\nb");
        ed.set_virtual_space(true);
        // Two carets, two columns past the end of their lines: a mouse
        // column-drag past short lines leaves exactly this.
        ed.selections.set_selections(
            vec![
                Selection::caret(1).with_virtual_column(2),
                Selection::caret(3).with_virtual_column(2),
            ],
            0,
        );
        ed.insert("X");
        assert_eq!(ed.doc.text(), "a  X\nb  X");
        assert_eq!(carets(&ed), vec![4, 9]);
        ed.undo();
        assert_eq!(ed.doc.text(), "a\nb", "one undo takes the whole edit back");
    }

    #[test]
    fn a_column_insert_writes_on_every_selected_line_at_the_caret_s_column() {
        let mut ed = editor("one\ntwo\nthree\nfour\n");
        // The caret is at the first character inside "three" and the selection
        // reaches the first character inside "four", so two lines are written: the
        // line the caret is on and the one the selection reaches.
        let from = ed.doc.line_to_char(2) + 1;
        let to = ed.doc.line_to_char(3) + 1;
        ed.select_range(from..to);
        assert_eq!(ed.caret_column(), 1);
        assert_eq!(ed.insert_column(&Column::text(">")), 2);
        assert_eq!(ed.doc.text(), "one\ntwo\nt>hree\nf>our\n");
        // One undo step for the pair, which is what the window's dialog leaves.
        ed.undo();
        assert_eq!(ed.doc.text(), "one\ntwo\nthree\nfour\n");
    }

    #[test]
    fn a_selection_becomes_a_pattern_only_when_it_can_be_one() {
        let mut ed = editor("alpha beta\nsecond line\n");
        // A word on one line is what a reader means to search for.
        ed.select_range(0..5);
        assert_eq!(ed.selection_query().as_deref(), Some("alpha"));
        // Nothing selected: the bar keeps the pattern it had.
        ed.select_range(6..6);
        assert_eq!(ed.selection_query(), None);
        // A selection that spans lines is not a one-line pattern.
        ed.select_range(6..13);
        assert_eq!(ed.selected_text(), "beta\nse");
        assert_eq!(ed.selection_query(), None);
        // And a kilobyte of text is a selection made for another reason.
        let long = "x".repeat(1025);
        let mut ed = editor(&long);
        ed.select_range(0..1025);
        assert_eq!(ed.selection_query(), None);
    }

    #[test]
    fn a_line_shorter_than_the_column_gets_the_text_at_its_end() {
        let mut ed = editor("ab\nabcd\n");
        // The caret's column is four, at the end of the second line. The first line
        // is two characters long, so it takes the text after `ab` rather than being
        // padded out to reach column four -- padding would be an edit nobody asked
        // for, and the column is a place in the text rather than in the screen.
        let from = ed.doc.line_to_char(0);
        let to = ed.doc.line_to_char(1) + 4;
        ed.select_range(from..to);
        assert_eq!(ed.caret_column(), 4);
        assert_eq!(ed.insert_column(&Column::text("!")), 2);
        assert_eq!(ed.doc.text(), "ab!\nabcd!\n");
        // Nothing typed is nothing to write, and an empty answer must not be
        // recorded as an edit the reader has to undo.
        assert_eq!(ed.insert_column(&Column::text("")), 0);
        assert!(ed.undo(), "the empty answer recorded nothing");
        assert_eq!(ed.doc.text(), "ab\nabcd\n");
    }

    #[test]
    fn a_column_of_numbers_counts_down_the_block_it_covers() {
        let mut ed = editor("one\ntwo\nthree\nfour\n");
        let from = ed.doc.line_to_char(1);
        let to = ed.doc.line_to_char(3) + 1;
        ed.select_range(from..to);
        let numbering = Numbering {
            first: 1,
            step: 2,
            radix: crate::numbering::Radix::Hex,
            digits: 2,
            repeat: 1,
        };
        // The caret sits one character into the last line, so the column is
        // one and the numbers land in front of each line's first letter.
        assert_eq!(ed.caret_column(), 1);
        assert_eq!(ed.insert_column(&Column::numbers(&numbering)), 3);
        assert_eq!(ed.doc.text(), "one\nt01wo\nt03hree\nf05our\n");
        // One undo step, which is the shape the text answer leaves too.
        ed.undo();
        assert_eq!(ed.doc.text(), "one\ntwo\nthree\nfour\n");
    }

    #[test]
    fn a_column_of_text_with_a_placeholder_numbers_the_lines_it_writes() {
        let mut ed = editor("a\nb\nc\n");
        let to = ed.doc.line_to_char(2) + 1;
        ed.select_range(0..to);
        // The caret sits one character into the last line, so the column is one
        // and the text lands after each line's first letter.
        assert_eq!(ed.caret_column(), 1);
        // A text carrying `%d` is a numbering with words around it, one number
        // per line, from the first line of the block.
        assert_eq!(ed.insert_column(&Column::text(" %d")), 3);
        assert_eq!(ed.doc.text(), "a 1\nb 2\nc 3\n");
        ed.undo();
        // A repeat of two puts the same number on two lines, which is the whole
        // of what the manual's Repeat box does. The undo leaves a caret rather
        // than a selection, so the block is taken again.
        let to = ed.doc.line_to_char(2) + 1;
        ed.select_range(0..to);
        let numbering = Numbering {
            repeat: 2,
            ..Numbering::default()
        };
        assert_eq!(ed.insert_column(&Column::numbers(&numbering)), 3);
        assert_eq!(ed.doc.text(), "a1\nb1\nc2\n");
    }

    #[test]
    fn a_column_block_sorts_its_own_fragments_and_not_the_lines_around_them() {
        let options = crate::ops::Options::default();
        // Three rows of a table with the middle column selected: the rectangle
        // is what decides that only the digit moves.
        let mut ed = editor("b 3 x\na 1 y\nc 2 z\n");
        ed.select_block((0, 2), (2, 3));
        assert!(ed.text_command("sort_asc", &options));
        assert_eq!(ed.doc.text(), "b 1 x\na 2 y\nc 3 z\n");
        // The block is still selected, one selection per line, so a second sort
        // is asked of the same rectangle rather than of whatever the caret
        // landed in.
        assert_eq!(ed.selection_len(), 3);
        assert_eq!(ed.selections.len(), 3);
        ed.undo();
        assert_eq!(ed.doc.text(), "b 3 x\na 1 y\nc 2 z\n");
    }

    #[test]
    fn a_column_block_sorts_with_the_comparison_its_row_names() {
        let options = crate::ops::Options::default();
        // The direction comes from the row, not from the block.
        let mut ed = editor("b 3 x\na 1 y\nc 2 z\n");
        ed.select_block((0, 2), (2, 3));
        assert!(ed.text_command("sort_desc", &options));
        assert_eq!(ed.doc.text(), "b 3 x\na 2 y\nc 1 z\n");
        // And so does the key, which is why the command runs over the fragments
        // rather than a comparison written here: `9` sorts before `10`.
        let mut ed = editor("a  1 x\nb 10 y\nc  9 z\n");
        ed.select_block((0, 2), (2, 4));
        assert!(ed.text_command("sort_numeric", &options));
        assert_eq!(ed.doc.text(), "a  1 x\nb  9 y\nc 10 z\n");
    }

    #[test]
    fn a_selection_that_is_not_a_rectangle_still_sorts_whole_lines() {
        let options = crate::ops::Options::default();
        // One selection over three lines is the plain sort, unchanged.
        let mut ed = editor("b\na\nc\n");
        ed.select_range(0..6);
        assert!(ed.text_command("sort_asc", &options));
        assert_eq!(ed.doc.text(), "a\nb\nc\n");
        // A read-only document refuses the block's sort as it refuses every
        // other edit, and records nothing to undo.
        let mut ed = editor("b 3\na 1\n");
        ed.doc.set_read_only(true);
        ed.select_block((0, 2), (1, 3));
        assert!(!ed.text_command("sort_asc", &options));
        assert_eq!(ed.doc.text(), "b 3\na 1\n");
    }

    #[test]
    fn a_block_that_is_already_in_order_records_nothing() {
        let options = crate::ops::Options::default();
        let mut ed = editor("b 1\na 2\n");
        ed.select_block((0, 2), (1, 3));
        assert!(!ed.text_command("sort_asc", &options));
        assert!(!ed.undo(), "an unchanged block is not an undo step");
    }

    #[test]
    fn styling_all_occurrences_marks_every_one() {
        let mut ed = editor("foo bar foo baz foo");
        ed.set_caret(1);
        assert_eq!(ed.style_all_occurrences(0, true, true), 3);
        assert_eq!(ed.mark_counts(), [3, 0, 0, 0, 0]);
        assert_eq!(ed.styled_text(0), "foo\nfoo\nfoo");
    }

    #[test]
    fn the_five_styles_are_independent() {
        let mut ed = editor("foo bar foo");
        ed.set_caret(1);
        ed.style_all_occurrences(0, true, true);
        ed.style_all_occurrences(3, true, true);
        assert_eq!(ed.mark_counts(), [2, 0, 0, 2, 0]);
        ed.clear_style(0);
        assert_eq!(ed.mark_counts(), [0, 0, 0, 2, 0]);
        ed.clear_all_styles();
        assert_eq!(ed.mark_counts(), [0, 0, 0, 0, 0]);
    }

    #[test]
    fn styling_one_token_marks_only_the_caret_word() {
        let mut ed = editor("foo bar foo");
        ed.set_caret(1);
        assert!(ed.style_one_token(1));
        assert_eq!(ed.marks(1).len(), 1);
        assert_eq!(ed.marks(1)[0], 0..3);
        // The same token twice does not double up.
        assert!(ed.style_one_token(1));
        assert_eq!(ed.marks(1).len(), 1);
    }

    #[test]
    fn jumping_walks_the_marks_and_wraps() {
        let mut ed = editor("foo bar foo baz foo");
        ed.set_caret(0);
        ed.style_all_occurrences(0, true, true);
        // The marks are 0..3, 8..11 and 16..19, and a jump selects one, so the
        // caret lands at its end.
        assert!(ed.jump_mark(0, true));
        assert_eq!(ed.caret(), 11);
        assert!(ed.jump_mark(0, true));
        assert_eq!(ed.caret(), 19);
        // Past the last mark it wraps to the first.
        assert!(ed.jump_mark(0, true));
        assert_eq!(ed.caret(), 3);
        // And backwards from the first wraps to the last.
        assert!(ed.jump_mark(0, false));
        assert_eq!(ed.caret(), 19);
    }

    #[test]
    fn jumping_with_no_marks_does_nothing() {
        let mut ed = editor("foo");
        assert!(!ed.jump_mark(2, true));
    }

    #[test]
    fn an_edit_below_a_mark_moves_it() {
        let mut ed = editor("foo bar foo");
        ed.set_caret(1);
        ed.style_all_occurrences(0, true, true);
        // Insert at the very start: both marks shift by four.
        ed.set_caret(0);
        ed.insert("xxxx");
        assert_eq!(ed.marks(0), [4..7, 12..15]);
    }

    #[test]
    fn an_edit_inside_a_mark_drops_it() {
        let mut ed = editor("foo bar foo");
        ed.set_caret(1);
        ed.style_all_occurrences(0, true, true);
        // Overwrite the first `foo` entirely; that mark has nothing left to point
        // at, so it goes rather than collapsing to an empty range.
        ed.select_range(0..3);
        ed.insert("quux");
        // "quux bar foo": the surviving `foo` moved from 8..11 to 9..12.
        assert_eq!(ed.marks(0).to_vec(), vec![9..12]);
    }

    #[test]
    fn undo_puts_the_marks_back_in_step() {
        let mut ed = editor("foo bar foo");
        ed.set_caret(1);
        ed.style_all_occurrences(0, true, true);
        ed.set_caret(0);
        ed.insert("xxxx");
        assert_eq!(ed.marks(0), [4..7, 12..15]);
        ed.undo();
        assert_eq!(ed.marks(0), [0..3, 8..11]);
    }

    #[test]
    fn a_batch_over_a_document_with_wide_characters_replaces_what_it_names() {
        // Ranges are characters, the gaps between them are bytes. `é` is two
        // bytes and an emoji four, so a byte offset taken for a character one
        // leaves half a character behind -- which is exactly what the redaction
        // row caught.
        let mut ed = editor("caf\u{e9} foo \u{1f642} foo \u{1f642} bar");
        let text = ed.doc.text();
        let mut edits = Vec::new();
        let mut at = 0;
        while let Some(seen) = text[at..].find("foo") {
            let start = at + seen;
            let start = ed.doc.byte_to_char(start);
            edits.push((start..start + 3, "FOO".to_string()));
            at += seen + 1;
        }
        ed.replace_ranges(&edits);
        assert_eq!(ed.doc.text(), "caf\u{e9} FOO \u{1f642} FOO \u{1f642} bar");
        // And with a replacement of another length, the wide characters after
        // the last match are still whole.
        let mut ed = editor("\u{1f642}\u{1f642} bar\u{1f642}");
        ed.replace_ranges(&[(1..2, "x".to_string())]);
        assert_eq!(ed.doc.text(), "\u{1f642}x bar\u{1f642}");
        assert_eq!(ed.doc.len_chars(), 7, "one emoji, one x and ` bar` and one emoji");
    }

    #[test]
    fn a_batch_of_replacements_moves_the_marks_the_single_edits_would() {
        // Three matches, marks before, between and inside them. The batch is one
        // splice over the whole span now, so its mark mapping is its own rule: it
        // has to land where replacing each match in turn left them.
        let mut ed = editor("foo bar foo baz foo end");
        ed.set_marks(0, vec![4..7, 12..15, 20..23]);
        let edits = vec![
            (0..3, "FOO".to_string()),
            (8..11, "FOO".to_string()),
            (16..19, "FOO".to_string()),
        ];
        ed.replace_ranges(&edits);
        // Same length in, same length out: nothing between the matches moved.
        assert_eq!(ed.doc.text(), "FOO bar FOO baz FOO end");
        assert_eq!(ed.marks(0), [4..7, 12..15, 20..23]);
        // A replacement of another length moves what follows it, and a mark
        // inside a match is swallowed with it.
        let mut ed = editor("foo bar foo baz foo end");
        ed.set_marks(0, vec![4..7, 9..10, 12..15, 20..23]);
        let edits = vec![
            (0..3, "longer".to_string()),
            (8..11, "longer".to_string()),
            (16..19, "longer".to_string()),
        ];
        ed.replace_ranges(&edits);
        assert_eq!(ed.doc.text(), "longer bar longer baz longer end");
        // `bar` and `baz` move by the three characters each replacement gained,
        // `end` moves by all nine, and the mark that sat on the middle match is
        // gone: three replacements, three characters longer each.
        assert_eq!(ed.marks(0), [7..10, 18..21, 29..32]);
    }

    #[test]
    fn setting_marks_replaces_whatever_was_there() {
        let mut ed = editor("foo bar foo baz foo");
        assert_eq!(ed.set_marks(0, vec![0..3, 8..11]), 2);
        assert_eq!(ed.marks(0), [0..3, 8..11]);
        let overwritten: Vec<Range<usize>> = std::iter::once(4..7).chain(std::iter::once(16..19)).collect();
        assert_eq!(ed.set_marks(0, overwritten), 2);
        assert_eq!(ed.marks(0), [4..7, 16..19]);
        // A style the editor does not have marks in holds nothing.
        let missing: Vec<Range<usize>> = std::iter::once(0..3).collect();
        assert_eq!(ed.set_marks(MARK_STYLES, missing), 0);
    }

    #[test]
    fn multi_select_all_takes_every_occurrence_of_the_word() {
        let mut ed = editor("foo bar foo baz foo");
        ed.set_caret(1);
        assert_eq!(ed.select_all_occurrences(true, true), 3);
        assert_eq!(ed.caret_count(), 3);
    }

    #[test]
    fn multi_select_all_needs_more_than_one_occurrence() {
        let mut ed = editor("foo bar baz");
        ed.set_caret(1);
        assert_eq!(ed.select_all_occurrences(true, true), 1);
        assert_eq!(ed.caret_count(), 1);
    }

    #[test]
    fn multi_select_all_can_ignore_case() {
        let mut loose = editor("Foo foo FOO");
        loose.set_caret(1);
        assert_eq!(loose.select_all_occurrences(false, true), 3);

        // The same text with case sensitivity on: `Foo` appears once, so the
        // command leaves the single caret where it was.
        let mut exact = editor("Foo foo FOO");
        exact.set_caret(1);
        assert_eq!(exact.select_all_occurrences(true, true), 1);
    }

    #[test]
    fn multi_select_all_can_ignore_word_boundaries() {
        let mut ed = editor("foo foobar foo");
        ed.set_caret(1);
        // Whole word finds two; without the boundary it also finds the prefix.
        assert_eq!(ed.select_all_occurrences(true, true), 2);
        assert_eq!(ed.select_all_occurrences(true, false), 3);
    }

    #[test]
    fn multi_select_all_uses_the_selection_when_there_is_one() {
        let mut ed = editor("ab ab ab");
        ed.selections.set_single(Selection::new(0, 2));
        assert_eq!(ed.select_all_occurrences(true, true), 3);
    }

    #[test]
    fn multi_select_next_adds_one_caret_at_a_time() {
        let mut ed = editor("foo foo foo");
        ed.set_caret(1);
        assert!(ed.select_next_occurrence(true, true));
        assert_eq!(ed.caret_count(), 2);
        assert!(ed.select_next_occurrence(true, true));
        assert_eq!(ed.caret_count(), 3);
        // Nothing left after the last one.
        assert!(!ed.select_next_occurrence(true, true));
    }

    #[test]
    fn multi_select_next_with_nothing_to_find_is_refused() {
        let mut ed = editor("foo bar");
        ed.set_caret(1);
        assert!(!ed.select_next_occurrence(true, true));
    }

    #[test]
    fn undo_multi_select_drops_the_last_caret() {
        let mut ed = editor("foo foo foo");
        ed.set_caret(1);
        ed.select_all_occurrences(true, true);
        assert_eq!(ed.caret_count(), 3);
        assert!(ed.undo_multi_select());
        assert_eq!(ed.caret_count(), 2);
        assert!(ed.undo_multi_select());
        assert_eq!(ed.caret_count(), 1);
        assert!(!ed.undo_multi_select());
    }

    #[test]
    fn insert_at_caret() {
        let mut ed = editor("ac");
        ed.set_caret(1);
        ed.insert("b");
        assert_eq!(ed.doc.text(), "abc");
        assert_eq!(ed.caret(), 2);
    }

    #[test]
    fn insert_replaces_selection() {
        let mut ed = editor("hello world");
        ed.selections.set_single(Selection::new(0, 5));
        ed.insert("goodbye");
        assert_eq!(ed.doc.text(), "goodbye world");
        assert_eq!(ed.caret(), 7);
    }

    #[test]
    fn backspace_removes_previous_char() {
        let mut ed = editor("abc");
        ed.set_caret(2);
        ed.backspace();
        assert_eq!(ed.doc.text(), "ac");
        assert_eq!(ed.caret(), 1);
    }

    #[test]
    fn backspace_at_start_is_a_noop() {
        let mut ed = editor("abc");
        ed.backspace();
        assert_eq!(ed.doc.text(), "abc");
        assert_eq!(ed.caret(), 0);
    }

    #[test]
    fn backspace_deletes_selection() {
        let mut ed = editor("abcdef");
        ed.selections.set_single(Selection::new(1, 4));
        ed.backspace();
        assert_eq!(ed.doc.text(), "aef");
        assert_eq!(ed.caret(), 1);
    }

    #[test]
    fn delete_forward_removes_next_char() {
        let mut ed = editor("abc");
        ed.delete_forward();
        assert_eq!(ed.doc.text(), "bc");
        assert_eq!(ed.caret(), 0);
    }

    #[test]
    fn delete_forward_at_end_is_a_noop() {
        let mut ed = editor("abc");
        ed.set_caret(3);
        ed.delete_forward();
        assert_eq!(ed.doc.text(), "abc");
    }

    #[test]
    fn undo_restores_text_and_caret() {
        let mut ed = editor("ac");
        ed.set_caret(1);
        ed.insert("b");
        assert!(ed.undo());
        assert_eq!(ed.doc.text(), "ac");
        assert_eq!(ed.caret(), 1);
    }

    #[test]
    fn adopting_a_twin_keeps_the_caret_and_drops_the_history() {
        let mut ed = editor("alpha\nbeta\n");
        ed.set_caret(6);
        ed.insert("X");
        assert!(ed.can_undo());
        let mut twin = editor("one\ntwo\n");
        twin.doc.set_dirty(true);
        ed.adopt(&twin.doc);
        assert_eq!(ed.doc.text(), "one\ntwo\n");
        assert_eq!(ed.caret(), 7, "the caret stays where the user left it");
        assert!(ed.doc.is_dirty(), "the twin has unsaved edits, so this view does too");
        assert!(!ed.can_undo(), "the old ranges describe text that is gone");
    }

    #[test]
    fn adopting_a_twin_copies_its_styling() {
        let mut ed = editor("plain\n");
        let mut twin = editor("fn main() {}\n");
        twin.doc.set_style_range(0..2, 3);
        ed.adopt(&twin.doc);
        assert_eq!(ed.doc.style_at(0), 3, "the clone is styled without a re-lex");
        assert_eq!(ed.doc.style_at(2), 0);
    }

    #[test]
    fn adopting_a_shorter_text_pulls_the_caret_back_inside() {
        let mut ed = editor("alpha\nbeta\n");
        ed.set_caret(10);
        ed.adopt(&editor("ab").doc);
        assert_eq!(ed.caret(), 2);
        assert!(!ed.doc.is_dirty());
    }

    #[test]
    fn forgetting_the_history_keeps_the_text() {
        let mut ed = editor("ac");
        ed.set_caret(1);
        ed.insert("b");
        assert!(ed.can_undo());
        ed.forget_history();
        assert!(!ed.can_undo());
        assert!(!ed.can_redo());
        assert_eq!(ed.doc.text(), "abc");
        assert!(!ed.undo(), "there is nothing left to undo");
        assert_eq!(ed.doc.text(), "abc");
    }

    #[test]
    fn the_history_records_where_each_change_happened() {
        let mut ed = editor("one\ntwo\nthree\n");
        ed.set_caret(8);
        ed.insert("X");
        let history = ed.history();
        assert_eq!(history.len(), 1);
        // "one\ntwo\n" is eight characters, so offset 8 is the first character
        // of the third line.
        assert_eq!(history[0].line, 3);
        assert!(history[0].at > 0, "a recorded step carries a clock");
        assert_eq!(history[0].describe(), "Insert 1 char");
    }

    #[test]
    fn a_typing_run_is_one_history_entry() {
        let mut ed = editor("");
        for c in "hello".chars() {
            ed.insert(&c.to_string());
        }
        assert_eq!(ed.history().len(), 1);
        assert_eq!(ed.history()[0].describe(), "Insert 5 chars");
    }

    #[test]
    fn reverting_to_a_point_undoes_everything_after_it() {
        let mut ed = editor("");
        ed.insert("a");
        ed.break_undo_group();
        ed.insert("b");
        ed.break_undo_group();
        ed.insert("c");
        assert_eq!(ed.doc.text(), "abc");
        assert_eq!(ed.history().len(), 3);
        // Keep the first step: "b" and "c" are reverted.
        assert_eq!(ed.revert_to(1), 2);
        assert_eq!(ed.doc.text(), "a");
        assert_eq!(ed.history().len(), 1);
    }

    #[test]
    fn a_revert_can_be_walked_forward_again() {
        let mut ed = editor("");
        ed.insert("a");
        ed.break_undo_group();
        ed.insert("b");
        ed.revert_to(1);
        assert_eq!(ed.doc.text(), "a");
        assert_eq!(ed.redo_history().len(), 1);
        assert!(ed.redo());
        assert_eq!(ed.doc.text(), "ab");
    }

    #[test]
    fn reverting_to_the_current_depth_changes_nothing() {
        let mut ed = editor("abc");
        ed.set_caret(3);
        ed.insert("d");
        assert_eq!(ed.revert_to(1), 0);
        assert_eq!(ed.doc.text(), "abcd");
    }

    #[test]
    fn reverting_to_zero_empties_the_document() {
        let mut ed = editor("");
        ed.insert("a");
        ed.break_undo_group();
        ed.insert("b");
        assert_eq!(ed.revert_to(0), 2);
        assert_eq!(ed.doc.text(), "");
        assert!(!ed.can_undo());
    }

    #[test]
    fn redo_reapplies() {
        let mut ed = editor("ac");
        ed.set_caret(1);
        ed.insert("b");
        ed.undo();
        assert!(ed.redo());
        assert_eq!(ed.doc.text(), "abc");
        assert_eq!(ed.caret(), 2);
    }

    #[test]
    fn undo_of_a_delete_restores_the_text() {
        let mut ed = editor("abcdef");
        ed.selections.set_single(Selection::new(1, 4));
        ed.backspace();
        assert_eq!(ed.doc.text(), "aef");
        assert!(ed.undo());
        assert_eq!(ed.doc.text(), "abcdef");
    }

    #[test]
    fn typing_run_undoes_as_one_step() {
        let mut ed = editor("");
        for c in "hello".chars() {
            ed.insert(&c.to_string());
        }
        assert!(ed.undo());
        assert_eq!(ed.doc.text(), "");
    }

    #[test]
    fn move_char_left_and_right() {
        let mut ed = editor("abc");
        ed.move_caret(Motion::CharRight, false);
        assert_eq!(ed.caret(), 1);
        ed.move_caret(Motion::CharRight, false);
        assert_eq!(ed.caret(), 2);
        ed.move_caret(Motion::CharLeft, false);
        assert_eq!(ed.caret(), 1);
    }

    #[test]
    fn move_char_clamps_at_document_ends() {
        let mut ed = editor("ab");
        ed.move_caret(Motion::CharLeft, false);
        assert_eq!(ed.caret(), 0);
        ed.move_caret(Motion::DocEnd, false);
        ed.move_caret(Motion::CharRight, false);
        assert_eq!(ed.caret(), 2);
    }

    #[test]
    fn extend_grows_the_selection() {
        let mut ed = editor("abcdef");
        ed.move_caret(Motion::CharRight, true);
        ed.move_caret(Motion::CharRight, true);
        assert_eq!(ed.selections.primary().range(), 0..2);
        assert_eq!(ed.selected_text(), "ab");
    }

    #[test]
    fn horizontal_move_collapses_selection_to_edge() {
        let mut ed = editor("abcdef");
        ed.selections.set_single(Selection::new(1, 4));
        ed.move_caret(Motion::CharLeft, false);
        assert_eq!(ed.caret(), 1);
        assert!(ed.selections.primary().is_empty());

        ed.selections.set_single(Selection::new(1, 4));
        ed.move_caret(Motion::CharRight, false);
        assert_eq!(ed.caret(), 4);
    }

    #[test]
    fn line_up_and_down_clamp_to_short_lines() {
        let mut ed = editor("long line\nab\nanother long line");
        ed.set_caret(5);
        ed.move_caret(Motion::LineDown, false);
        assert_eq!(ed.caret_line(), 1);
        assert_eq!(ed.caret_column(), 2);
        ed.move_caret(Motion::LineDown, false);
        assert_eq!(ed.caret_line(), 2);
        // The desired column survives the short line.
        assert_eq!(ed.caret_column(), 5);
    }

    #[test]
    fn vertical_moves_remember_the_desired_column() {
        let mut ed = editor("0123456789\nab\n0123456789");
        ed.set_caret(8);
        ed.move_caret(Motion::LineDown, false);
        assert_eq!(ed.caret_column(), 2);
        ed.move_caret(Motion::LineDown, false);
        assert_eq!(ed.caret_column(), 8);
    }

    #[test]
    fn line_up_at_first_line_stays_put() {
        let mut ed = editor("abc\ndef");
        ed.set_caret(1);
        ed.move_caret(Motion::LineUp, false);
        assert_eq!(ed.caret(), 1);
    }

    #[test]
    fn word_movement() {
        let mut ed = editor("foo bar_baz qux");
        ed.move_caret(Motion::WordRight, false);
        assert_eq!(ed.caret(), 4);
        ed.move_caret(Motion::WordRight, false);
        assert_eq!(ed.caret(), 12);
        ed.move_caret(Motion::WordLeft, false);
        assert_eq!(ed.caret(), 4);
        ed.move_caret(Motion::WordLeft, false);
        assert_eq!(ed.caret(), 0);
    }

    #[test]
    fn line_start_and_end() {
        let mut ed = editor("abc\ndefg\nhi");
        ed.set_caret(6);
        ed.move_caret(Motion::LineStart, false);
        assert_eq!(ed.caret(), 4);
        ed.move_caret(Motion::LineEnd, false);
        assert_eq!(ed.caret(), 8);
    }

    #[test]
    fn the_caret_row_follows_the_wrap_breaks_and_not_a_division() {
        // Eleven columns, broken at spaces: the rows are 0..10, 10..20 and
        // 20..25. Dividing by the width instead would put column 10 in row 0 and
        // column 19 in row 1 only by luck; here row 1 is ten characters wide and
        // the row after it starts at twenty.
        let mut ed = editor("the quick brown fox jumps");
        ed.doc.set_wrap(11);
        let line = ed.doc.line_to_char(0);
        ed.set_caret(line + 9);
        assert_eq!(ed.caret_row(), Some(0));
        ed.set_caret(line + 10);
        assert_eq!(ed.caret_row(), Some(1), "the first character of row 1");
        ed.set_caret(line + 19);
        assert_eq!(ed.caret_row(), Some(1), "row 1 is ten wide, not eleven");
        ed.set_caret(line + 20);
        assert_eq!(ed.caret_row(), Some(2));
        ed.set_caret(line + 25);
        assert_eq!(ed.caret_row(), Some(2), "the end of the line");
    }

    #[test]
    fn a_click_lands_on_the_row_it_was_made_in() {
        let mut ed = editor("the quick brown fox jumps");
        ed.doc.set_wrap(11);
        // Row 1 starts at column 10 of the line, so a click two characters into
        // that row is column 12 -- which is neither 11 nor 13, the answers a
        // division by the width gives for the column and the row.
        assert_eq!(ed.char_at_point(2.0 * 8.0, 20.0), 12);
        // A click past the end of a short row stops at that row's end rather
        // than reaching into the text of the next one.
        assert_eq!(ed.char_at_point(40.0 * 8.0, 20.0), 20);
        // The first row is unchanged: a click and the caret still agree.
        assert_eq!(ed.char_at_point(4.0 * 8.0, 0.0), 4);
    }

    #[test]
    fn home_and_end_mean_the_visual_row() {
        let mut ed = editor("the quick brown fox jumps");
        ed.doc.set_wrap(11);
        let line = ed.doc.line_to_char(0);
        ed.set_caret(line + 15);
        ed.move_caret(Motion::LineStart, false);
        assert_eq!(ed.caret(), line + 10, "the start of the row, not of the line");
        ed.set_caret(line + 15);
        ed.move_caret(Motion::LineEnd, false);
        assert_eq!(ed.caret(), line + 19, "the end of the row, before its space");
        // The first row still starts where the line does, and ends before the
        // space its break consumed.
        ed.set_caret(line + 4);
        ed.move_caret(Motion::LineStart, false);
        assert_eq!(ed.caret(), line);
        ed.set_caret(line + 4);
        ed.move_caret(Motion::LineEnd, false);
        assert_eq!(ed.caret(), line + 9);
    }

    #[test]
    fn doc_start_and_end() {
        let mut ed = editor("abc\ndef");
        ed.move_caret(Motion::DocEnd, false);
        assert_eq!(ed.caret(), 7);
        ed.move_caret(Motion::DocStart, false);
        assert_eq!(ed.caret(), 0);
    }

    #[test]
    fn select_all_covers_the_document() {
        let mut ed = editor("abc\ndef");
        ed.select_all();
        assert_eq!(ed.selections.primary().range(), 0..7);
        assert_eq!(ed.selected_text(), "abc\ndef");
    }

    #[test]
    fn ensure_caret_visible_scrolls_down() {
        let text = (0..200)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut ed = editor(&text);
        ed.viewport.set_size(800.0, 400.0);
        ed.viewport.set_metrics(20.0, 8.0);
        ed.move_caret(Motion::DocEnd, false);
        ed.ensure_caret_visible();
        assert!(ed.viewport.first_line > 0);
        let line = ed.caret_line();
        let visible = ed.viewport.visible_lines(ed.doc.len_lines());
        assert!(visible.contains(&line));
    }

    #[test]
    fn caret_from_point_maps_to_a_position() {
        let mut ed = editor("abc\ndef");
        ed.viewport.set_metrics(20.0, 8.0);
        ed.set_caret_from_point(16.0, 25.0, false);
        assert_eq!(ed.caret_line(), 1);
        assert_eq!(ed.caret_column(), 2);
        assert_eq!(ed.caret(), 6);
    }

    #[test]
    fn caret_from_point_clamps_past_line_end() {
        let mut ed = editor("ab\nlonger line");
        ed.viewport.set_metrics(20.0, 8.0);
        ed.set_caret_from_point(500.0, 5.0, false);
        assert_eq!(ed.caret(), 2);
        // And with virtual space on it stands where the click was made.
        let mut ed = editor("ab\nlonger line");
        ed.viewport.set_metrics(20.0, 8.0);
        ed.set_virtual_space(true);
        // Eight characters wide, clicked eight columns in: `ab` holds two of
        // them and the caret stands in the six that are left.
        ed.set_caret_from_point(64.0, 5.0, false);
        assert_eq!(ed.caret(), 2, "the index is still the line's last character");
        assert_eq!(ed.caret_column(), 8);
        assert_eq!(ed.selections.primary().virtual_column, 6);
    }

    #[test]
    fn a_vertical_move_keeps_the_column_a_short_line_cannot_hold() {
        let text = "long line\nab\nlonger line\n";
        // Off: the caret is at the end of each line it crosses, which is what
        // this build always did and what every other test pins.
        let mut ed = editor(text);
        ed.set_caret(8);
        ed.move_caret(Motion::LineDown, false);
        assert_eq!(ed.caret_line(), 1);
        assert_eq!(ed.caret_column(), 2);
        assert_eq!(ed.selections.primary().virtual_column, 0);

        // On: the column survives the short line, in the selection and in what
        // `caret_column` answers.
        let mut ed = editor(text);
        ed.set_virtual_space(true);
        ed.set_caret(8);
        ed.move_caret(Motion::LineDown, false);
        assert_eq!(ed.caret_line(), 1);
        assert_eq!(ed.caret(), 12, "`ab` ends at index twelve");
        assert_eq!(ed.caret_column(), 8, "the column it was asked for");
        assert_eq!(ed.selections.primary().virtual_column, 6);
        // Down again lands on the column in real text.
        ed.move_caret(Motion::LineDown, false);
        assert_eq!(ed.caret_line(), 2);
        assert_eq!(ed.caret_column(), 8);
        assert_eq!(ed.selections.primary().virtual_column, 0);
        // And back up, which is the move the remembered column exists for.
        ed.move_caret(Motion::LineUp, false);
        assert_eq!(ed.caret_column(), 8);
        assert_eq!(ed.selections.primary().virtual_column, 6);
    }

    #[test]
    fn typing_in_virtual_space_pads_the_line_and_undoes_as_one_step() {
        let mut ed = editor("ab\nlonger line\n");
        ed.set_virtual_space(true);
        ed.set_caret_from_point(64.0, 5.0, false);
        assert_eq!(ed.caret_column(), 8);
        ed.insert("x");
        assert_eq!(ed.doc.text(), "ab      x\nlonger line\n");
        // The caret is on the character it typed, in real space.
        assert_eq!(ed.caret_column(), 9);
        assert_eq!(ed.selections.primary().virtual_column, 0);
        ed.undo();
        assert_eq!(ed.doc.text(), "ab\nlonger line\n", "one undo takes it all");
    }

    #[test]
    fn turning_virtual_space_off_pulls_a_standing_caret_back() {
        let mut ed = editor("ab\n");
        ed.set_virtual_space(true);
        ed.goto_position(0, 6);
        assert_eq!(ed.caret_column(), 6);
        ed.set_virtual_space(false);
        assert_eq!(ed.selections.primary().virtual_column, 0);
        assert_eq!(ed.caret_column(), 2, "the line's length");
        assert_eq!(ed.caret(), 2);
    }

    #[test]
    fn a_go_to_line_column_past_the_end_stands_only_when_it_may() {
        let mut ed = editor("ab\ncd\n");
        ed.goto_position(0, 5);
        assert_eq!(ed.caret_column(), 2, "clamped, as it always was");
        ed.set_virtual_space(true);
        ed.goto_position(0, 5);
        assert_eq!(ed.caret(), 2);
        assert_eq!(ed.caret_column(), 5);
        // Typing there pads with three spaces, and End still goes to the text.
        ed.move_caret(Motion::LineEnd, false);
        assert_eq!(ed.selections.primary().virtual_column, 0);
        assert_eq!(ed.caret_column(), 2);
    }

    #[test]
    fn every_caret_keeps_its_own_column_through_a_short_line() {
        // Column five of each of the first three lines, one caret each.
        let mut ed = editor("abcdef\nxy\nabcdef\nz\n");
        ed.set_virtual_space(true);
        ed.selections.set_selections(
            vec![
                Selection::caret(5),
                Selection::caret(8),
                Selection::caret(15),
            ],
            0,
        );
        assert_eq!(ed.caret_count(), 3);
        ed.move_caret(Motion::LineDown, false);
        // Each caret is at the end of its own new line, and each says how far
        // past it it stands: six columns of `abcdef`, none of `xy`, four past
        // the one-letter line.
        let columns: Vec<usize> = ed.selections.iter().map(|sel| sel.caret).collect();
        assert_eq!(columns, [9, 11, 18]);
        let standing: Vec<usize> = ed
            .selections
            .iter()
            .map(|sel| sel.virtual_column)
            .collect();
        assert_eq!(standing, [3, 0, 4]);
    }

    #[test]
    fn scroll_pixels_moves_the_viewport() {
        let text = (0..100)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut ed = editor(&text);
        ed.viewport.set_metrics(20.0, 8.0);
        ed.scroll_pixels(45.0);
        assert_eq!(ed.viewport.first_line, 2);
        assert_eq!(ed.viewport.top_offset, 5.0);
    }

    #[test]
    fn page_down_moves_by_a_screenful() {
        let text = (0..200)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut ed = editor(&text);
        ed.viewport.set_size(800.0, 400.0);
        ed.viewport.set_metrics(20.0, 8.0);
        let page = ed.viewport.full_line_count();
        ed.move_caret(Motion::PageDown, false);
        assert_eq!(ed.caret_line(), page);
    }

    #[test]
    fn a_block_selects_one_span_per_line() {
        let mut ed = editor("abcd\nefgh\nijkl");
        ed.select_block((0, 1), (2, 3));
        assert_eq!(ed.selections.len(), 3);
        assert_eq!(ed.selected_text(), "bc\nfg\njk");
    }

    #[test]
    fn a_block_clamps_to_short_lines() {
        let mut ed = editor("abcdef\nab\nxyz");
        ed.select_block((0, 2), (2, 5));
        assert_eq!(ed.selected_text(), "cde\nz");
    }

    #[test]
    fn typing_into_a_block_reaches_every_line() {
        let mut ed = editor("abcd\nefgh\nijkl");
        ed.select_block((0, 1), (2, 3));
        ed.insert("X");
        assert_eq!(ed.doc.text(), "aXd\neXh\niXl");
    }

    #[test]
    fn typing_into_a_block_keeps_the_carets() {
        let mut ed = editor("abcd\nefgh\nijkl");
        ed.select_block((0, 1), (2, 3));
        ed.insert("X");
        assert_eq!(ed.selections.len(), 3);
        ed.insert("Y");
        assert_eq!(ed.doc.text(), "aXYd\neXYh\niXYl");
        assert_eq!(ed.selections.len(), 3);
    }

    #[test]
    fn deleting_a_block_empties_every_line() {
        let mut ed = editor("abcd\nefgh\nijkl");
        ed.select_block((0, 1), (2, 3));
        assert!(ed.delete_all_selections());
        assert_eq!(ed.doc.text(), "ad\neh\nil");
    }

    #[test]
    fn deleting_with_nothing_selected_does_nothing() {
        let mut ed = editor("abc");
        assert!(!ed.delete_all_selections());
        assert_eq!(ed.doc.text(), "abc");
    }

    #[test]
    fn a_block_undoes_as_one_step() {
        let mut ed = editor("abcd\nefgh");
        ed.select_block((0, 1), (1, 3));
        ed.insert("X");
        assert_eq!(ed.doc.text(), "aXd\neXh");
        ed.undo();
        assert_eq!(ed.doc.text(), "abcd\nefgh");
    }

    #[test]
    fn goto_position_clamps_to_the_line() {
        let mut ed = editor("ab\ncdef");
        ed.goto_position(1, 99);
        assert_eq!(ed.caret(), 7);
        ed.goto_position(99, 0);
        assert_eq!(ed.caret_line(), 1);
    }

    #[test]
    fn transform_lines_touches_only_the_caret_line() {
        let mut ed = editor("a  \nb  ");
        ed.set_caret(0);
        assert!(ed.transform_lines(crate::lines::trim_trailing));
        assert_eq!(ed.doc.text(), "a\nb  ");
    }

    #[test]
    fn typing_in_a_read_only_document_leaves_the_caret_alone() {
        let mut ed = editor("one\ntwo\n");
        ed.set_caret(1);
        ed.doc.set_read_only(true);
        ed.insert("x");
        assert_eq!(ed.doc.text(), "one\ntwo\n");
        assert_eq!(ed.caret(), 1);
        ed.doc.set_read_only(false);
        ed.insert("x");
        assert_eq!(ed.doc.text(), "oxne\ntwo\n");
        assert_eq!(ed.caret(), 2);
    }

    #[test]
    fn a_line_transform_leaves_the_caret_on_its_line() {
        let mut ed = editor("ABCx\nline 1");
        ed.set_caret(3);
        assert!(ed.transform_lines_keeping_caret(str::to_lowercase));
        assert_eq!(ed.doc.text(), "abcx\nline 1");
        // The caret is still between the `c` and the `x`, not at the start of
        // the line after the block the transform rewrote.
        assert_eq!(ed.caret(), 3);
        assert_eq!(ed.desired_col, None);
    }

    #[test]
    fn a_line_transform_follows_the_indent_it_makes() {
        let mut ed = editor("a\nb");
        ed.set_caret(1);
        assert!(ed.transform_lines_keeping_caret(crate::lines::indent));
        assert_eq!(ed.doc.text(), "\ta\nb");
        // The caret sits after the `a` still, which is one further right.
        assert_eq!(ed.caret(), 2);
        assert!(ed.transform_lines_keeping_caret(|text| {
            crate::lines::unindent(text, 4)
        }));
        assert_eq!(ed.doc.text(), "a\nb");
        assert_eq!(ed.caret(), 1);
    }

    #[test]
    fn a_line_transform_that_drops_lines_leaves_the_caret_on_the_last_one() {
        let mut ed = editor("a\nb\nc");
        ed.set_caret(3);
        // A transform that takes the caret's line away, and nothing else.
        assert!(ed.transform_lines_keeping_caret(|_| String::new()));
        assert_eq!(ed.doc.text(), "a\nc");
        // The caret was on the line that went; it lands at its column on the
        // line that took its place, rather than past the end of the document.
        assert_eq!(ed.caret(), 3);
        assert_eq!(ed.caret(), ed.doc.len_chars());
    }

    #[test]
    fn a_line_transform_that_changes_nothing_does_not_move_the_caret() {
        let mut ed = editor("same\nother");
        ed.set_caret(3);
        assert!(!ed.transform_lines_keeping_caret(str::to_lowercase));
        assert_eq!(ed.caret(), 3);
    }

    #[test]
    fn transform_lines_covers_the_whole_selection() {
        let mut ed = editor("c\na\nb");
        ed.selections.set_single(Selection::new(0, 3));
        assert!(ed.transform_lines(|t| crate::lines::sort(t, Default::default())));
        assert_eq!(ed.doc.text(), "a\nc\nb");
    }

    #[test]
    fn transform_lines_ignores_the_line_a_selection_stops_at() {
        let mut ed = editor("c\na\nb\n");
        // Selects "c\na\n" and stops at the start of line 2.
        ed.selections.set_single(Selection::new(0, 4));
        assert!(ed.transform_lines(|t| crate::lines::sort(t, Default::default())));
        assert_eq!(ed.doc.text(), "a\nc\nb\n");
    }

    #[test]
    fn transform_lines_is_one_undo_step() {
        let mut ed = editor("c\na\nb");
        ed.selections.set_single(Selection::new(0, 5));
        ed.transform_lines(|t| crate::lines::sort(t, Default::default()));
        assert_eq!(ed.doc.text(), "a\nb\nc");
        assert!(ed.undo());
        assert_eq!(ed.doc.text(), "c\na\nb");
    }

    #[test]
    fn transform_lines_reports_no_change() {
        let mut ed = editor("a\nb");
        assert!(!ed.transform_lines(|t| crate::lines::sort(t, Default::default())));
        assert!(!ed.can_undo());
    }

    #[test]
    fn duplicate_lines_repeats_the_caret_line() {
        let mut ed = editor("a\nb");
        ed.set_caret(0);
        assert!(ed.duplicate_lines());
        assert_eq!(ed.doc.text(), "a\na\nb");
    }

    #[test]
    fn duplicate_lines_repeats_a_block() {
        let mut ed = editor("a\nb\nc");
        ed.selections.set_single(Selection::new(0, 3));
        assert!(ed.duplicate_lines());
        assert_eq!(ed.doc.text(), "a\nb\na\nb\nc");
    }

    #[test]
    fn move_lines_up_swaps_with_the_line_above() {
        let mut ed = editor("a\nb\nc");
        ed.set_caret(2);
        assert!(ed.move_lines(true));
        assert_eq!(ed.doc.text(), "b\na\nc");
    }

    #[test]
    fn move_lines_down_swaps_with_the_line_below() {
        let mut ed = editor("a\nb\nc");
        ed.set_caret(0);
        assert!(ed.move_lines(false));
        assert_eq!(ed.doc.text(), "b\na\nc");
    }

    #[test]
    fn move_lines_at_the_top_is_a_no_op() {
        let mut ed = editor("a\nb");
        ed.set_caret(0);
        assert!(!ed.move_lines(true));
        assert_eq!(ed.doc.text(), "a\nb");
    }

    #[test]
    fn move_lines_at_the_bottom_is_a_no_op() {
        let mut ed = editor("a\nb");
        ed.set_caret(2);
        assert!(!ed.move_lines(false));
        assert_eq!(ed.doc.text(), "a\nb");
    }

    #[test]
    fn move_lines_keeps_a_missing_final_newline() {
        let mut ed = editor("a\nb");
        ed.set_caret(0);
        assert!(ed.move_lines(false));
        assert_eq!(ed.doc.text(), "b\na");
    }

    #[test]
    fn auto_indent_keeps_the_current_indent() {
        let mut ed = editor("    abc");
        ed.set_caret(7);
        assert_eq!(ed.auto_indent(), "    ");
    }

    #[test]
    fn auto_indent_opens_a_level_after_a_brace() {
        let mut ed = editor("    if x {");
        ed.set_caret(10);
        assert_eq!(ed.auto_indent(), "        ");
    }

    #[test]
    fn auto_indent_ignores_trailing_space_after_a_brace() {
        let mut ed = editor("fn f() {   ");
        ed.set_caret(11);
        assert_eq!(ed.auto_indent(), "    ");
    }

    #[test]
    fn auto_indent_of_an_unindented_line_is_empty() {
        let mut ed = editor("abc");
        ed.set_caret(3);
        assert_eq!(ed.auto_indent(), "");
    }

    #[test]
    fn auto_indent_uses_the_line_start_not_the_caret_column() {
        let mut ed = editor("  abc");
        ed.set_caret(4);
        assert_eq!(ed.auto_indent(), "  ");
    }

    #[test]
    fn auto_indent_none_puts_nothing_on_the_next_line() {
        let mut ed = editor("    if x {");
        ed.set_caret(10);
        ed.set_indentation(Indent {
            auto: AutoIndent::None,
            ..Indent::default()
        });
        assert_eq!(ed.auto_indent(), "");
    }

    #[test]
    fn auto_indent_basic_keeps_the_indent_without_opening_a_level() {
        let mut ed = editor("    if x {");
        ed.set_caret(10);
        ed.set_indentation(Indent {
            auto: AutoIndent::Basic,
            ..Indent::default()
        });
        assert_eq!(ed.auto_indent(), "    ");
    }

    #[test]
    fn the_level_advanced_auto_indent_opens_is_typed_the_way_a_tab_is() {
        let mut ed = editor("if x {");
        ed.set_caret(6);
        ed.set_indentation(Indent {
            space: false,
            ..Indent::default()
        });
        assert_eq!(ed.auto_indent(), "\t");
    }

    #[test]
    fn a_tab_types_spaces_up_to_the_next_stop() {
        let mut ed = editor("abc");
        // The stop is a column of the page, so the count shrinks one per
        // character typed: four at the margin, then three, two, one.
        for (caret, spaces) in [(0, "    "), (1, "   "), (2, "  "), (3, " ")] {
            ed.set_caret(caret);
            assert_eq!(ed.indent_text(), spaces, "caret at {caret}");
        }
        // A line that already holds a tab starts on the stop the tab reached.
        let mut ed = editor("\tx");
        ed.set_caret(1);
        assert_eq!(ed.indent_text(), "    ");
    }

    #[test]
    fn indent_using_tab_types_a_tab_whatever_the_column_is() {
        let mut ed = editor("ab");
        ed.set_caret(1);
        ed.set_indentation(Indent {
            space: false,
            ..Indent::default()
        });
        assert_eq!(ed.indent_text(), "\t");
    }

    #[test]
    fn the_tab_width_is_what_a_stop_is() {
        let mut ed = editor("ab");
        ed.set_caret(0);
        ed.set_indentation(Indent {
            width: 8,
            ..Indent::default()
        });
        assert_eq!(ed.indent_text(), "        ");
    }

    #[test]
    fn backspace_over_indentation_goes_back_a_whole_stop() {
        let mut ed = editor("      abc");
        ed.set_caret(6);
        ed.set_indentation(Indent {
            backspace_unindents: true,
            ..Indent::default()
        });
        ed.backspace();
        assert_eq!(ed.doc.text(), "    abc");
        assert_eq!(ed.caret(), 4);
        // From the stop itself the press goes to the margin, not to column
        // three: the run it takes is the indentation, not half of it.
        ed.backspace();
        assert_eq!(ed.doc.text(), "abc");
        assert_eq!(ed.caret(), 0);
        // At the margin there is nothing left to unindent.
        ed.backspace();
        assert_eq!(ed.doc.text(), "abc");
    }

    #[test]
    fn an_unindent_takes_a_tab_with_it() {
        let mut ed = editor("\t\tx");
        ed.set_caret(2);
        ed.set_indentation(Indent {
            backspace_unindents: true,
            ..Indent::default()
        });
        ed.backspace();
        assert_eq!(ed.doc.text(), "\tx");
    }

    #[test]
    fn backspace_after_the_first_word_deletes_one_character() {
        let mut ed = editor("    ab");
        ed.set_caret(6);
        ed.set_indentation(Indent {
            backspace_unindents: true,
            ..Indent::default()
        });
        ed.backspace();
        assert_eq!(ed.doc.text(), "    a");
    }

    #[test]
    fn backspace_eats_one_space_when_unindenting_is_off() {
        let mut ed = editor("      abc");
        ed.set_caret(6);
        ed.backspace();
        assert_eq!(ed.doc.text(), "     abc");
    }

    #[test]
    fn matching_brace_finds_the_partner_after_the_caret() {
        let mut ed = editor("f(a)");
        ed.set_caret(2);
        assert_eq!(ed.matching_brace(), Some((1, 3)));
    }

    #[test]
    fn matching_brace_finds_the_partner_before_the_caret() {
        let mut ed = editor("f(a)");
        ed.set_caret(4);
        assert_eq!(ed.matching_brace(), Some((1, 3)));
    }

    #[test]
    fn matching_brace_counts_nesting() {
        let mut ed = editor("{a{b}c}");
        ed.set_caret(0);
        assert_eq!(ed.matching_brace(), Some((0, 6)));
    }

    #[test]
    fn matching_brace_handles_each_bracket_kind() {
        let mut ed = editor("[x]");
        ed.set_caret(0);
        assert_eq!(ed.matching_brace(), Some((0, 2)));
        let mut ed = editor("(x)");
        ed.set_caret(0);
        assert_eq!(ed.matching_brace(), Some((0, 2)));
    }

    #[test]
    fn matching_brace_is_none_away_from_a_bracket() {
        let mut ed = editor("abc");
        ed.set_caret(1);
        assert_eq!(ed.matching_brace(), None);
    }

    #[test]
    fn matching_brace_is_none_when_unbalanced() {
        let mut ed = editor("(abc");
        ed.set_caret(0);
        assert_eq!(ed.matching_brace(), None);
    }

    #[test]
    fn matching_brace_skips_a_mismatched_kind() {
        let mut ed = editor("(a]");
        ed.set_caret(0);
        assert_eq!(ed.matching_brace(), None);
    }

    #[test]
    fn selected_lines_of_a_caret_is_its_line() {
        let ed = editor("a\nb\nc");
        assert_eq!(ed.selected_lines(), (0, 0));
    }

    #[test]
    fn highlight_word_covers_the_word_under_the_caret() {
        let mut ed = editor("let total = 1;");
        ed.set_caret(6);
        assert_eq!(ed.highlight_word(), Some(4..9));
    }

    #[test]
    fn highlight_word_at_the_end_of_a_word_takes_that_word() {
        let mut ed = editor("let total = 1;");
        ed.set_caret(9);
        assert_eq!(ed.highlight_word(), Some(4..9));
    }

    #[test]
    fn highlight_word_at_the_start_of_a_word_takes_that_word() {
        let mut ed = editor("let total = 1;");
        ed.set_caret(4);
        assert_eq!(ed.highlight_word(), Some(4..9));
    }

    #[test]
    fn highlight_word_prefers_the_selection() {
        let mut ed = editor("let total = 1;");
        ed.selections.set_single(Selection::new(0, 3));
        assert_eq!(ed.highlight_word(), Some(0..3));
    }

    #[test]
    fn highlight_word_is_none_between_words() {
        let mut ed = editor("a  b");
        ed.set_caret(2);
        assert_eq!(ed.highlight_word(), None);
    }

    #[test]
    fn matching_finds_whole_words_only_when_asked_to() {
        let ed = editor("cat concat cat scatter cat");
        assert_eq!(
            ed.find_all_matching("cat", true, true, 10),
            vec![0..3, 11..14, 23..26]
        );
        // The same pattern with the boundary rule off takes the three words and
        // the halves of the two others, which is what the smart-highlighting row
        // that turns it off asks for.
        assert_eq!(
            ed.find_all_matching("cat", true, false, 10),
            vec![0..3, 7..10, 11..14, 16..19, 23..26]
        );
    }

    #[test]
    fn matching_respects_the_limit() {
        let ed = editor("a a a a a");
        assert_eq!(ed.find_all_matching("a", true, true, 2), vec![0..1, 2..3]);
    }

    #[test]
    fn matching_an_empty_needle_is_empty() {
        let ed = editor("abc");
        assert!(ed.find_all_matching("", true, true, 10).is_empty());
    }

    #[test]
    fn matching_returns_char_offsets_for_multibyte_text() {
        let ed = editor("éé x éé");
        assert_eq!(ed.find_all_matching("éé", true, true, 10), vec![0..2, 5..7]);
    }

    /// A document whose lowering changes its length is searched, not sliced.
    ///
    /// The Kelvin sign is three bytes and folds to one, so offsets taken from a
    /// lowered copy no longer described the text. With whole words off the old
    /// matcher answered a range two characters early -- the euro sign and the
    /// `a` -- and with whole words on it sliced `text[..start]` and panicked:
    /// `end byte index 4 is not a char boundary; it is inside '€'`.
    #[test]
    fn matching_survives_a_fold_that_changes_the_length_of_the_text() {
        let ed = editor("Kelvin \u{212A}\u{20ac}abc");
        assert_eq!(
            ed.find_all_matching("abc", false, true, 10),
            vec![9..12],
            "whole words on, offsets of the text itself"
        );
        assert_eq!(
            ed.find_all_matching("abc", false, false, 10),
            vec![9..12],
            "whole words off answers the same place"
        );
        // And the folded character is still found where it stands.
        assert_eq!(ed.find_all_matching("k", false, false, 10), vec![0..1, 7..8]);
    }

    #[test]
    fn matching_folds_case_when_asked_to() {
        let ed = editor("Foo foo FOO");
        assert_eq!(ed.find_all_matching("foo", true, true, 10), vec![4..7]);
        assert_eq!(
            ed.find_all_matching("foo", false, true, 10),
            vec![0..3, 4..7, 8..11]
        );
    }

    #[test]
    fn typed_opens_a_pair_for_a_bracket() {
        let mut ed = editor("");
        ed.set_caret(0);
        assert_eq!(ed.typed('('), Typed::Pair(')'));
    }

    #[test]
    fn typed_skips_a_closer_that_is_already_there() {
        let mut ed = editor("()");
        ed.set_caret(1);
        assert_eq!(ed.typed(')'), Typed::Skip);
    }

    #[test]
    fn typed_does_not_pair_a_bracket_before_a_word() {
        let mut ed = editor("abc");
        ed.set_caret(0);
        assert_eq!(ed.typed('('), Typed::Plain);
    }

    #[test]
    fn typed_does_not_pair_a_quote_inside_a_word() {
        let mut ed = editor("dont");
        ed.set_caret(2);
        assert_eq!(ed.typed('\''), Typed::Plain);
    }

    #[test]
    fn typed_steps_over_a_quote_that_is_already_there() {
        let mut ed = editor("don't");
        ed.set_caret(3);
        assert_eq!(ed.typed('\''), Typed::Skip);
    }

    #[test]
    fn typed_pairs_a_quote_at_a_word_boundary() {
        let mut ed = editor("x ");
        ed.set_caret(2);
        assert_eq!(ed.typed('"'), Typed::Pair('"'));
    }

    #[test]
    fn typed_wraps_a_selection_in_a_pair() {
        let mut ed = editor("abc");
        ed.selections.set_single(Selection::new(0, 3));
        assert_eq!(ed.typed('('), Typed::Pair(')'));
    }

    #[test]
    fn typed_follows_the_pairs_it_was_handed() {
        // `{}` is the only pair left on, so `(` is now an ordinary character.
        let mut ed = editor("");
        ed.set_auto_pairs(AutoPairs::parse("{}").expect("one pair"));
        ed.set_caret(0);
        assert_eq!(ed.typed('('), Typed::Plain);
        assert_eq!(ed.typed('{'), Typed::Pair('}'));
        // A pair the reader added closes too, and a closer that is off no
        // longer steps over the one in the text.
        let mut ed = editor("<>");
        ed.set_auto_pairs(AutoPairs::parse("<>").expect("one pair"));
        ed.set_caret(0);
        assert_eq!(ed.typed('<'), Typed::Pair('>'));
        ed.set_caret(1);
        assert_eq!(ed.typed('>'), Typed::Skip);
        ed.set_auto_pairs(AutoPairs::parse("()").expect("one pair"));
        assert_eq!(ed.typed('>'), Typed::Plain);
    }

    #[test]
    fn typed_is_plain_for_an_ordinary_letter() {
        let mut ed = editor("");
        ed.set_caret(0);
        assert_eq!(ed.typed('a'), Typed::Plain);
    }

    #[test]
    fn delete_lines_removes_the_caret_line() {
        let mut ed = editor("a\nb\nc");
        ed.set_caret(2);
        assert!(ed.delete_lines());
        assert_eq!(ed.doc.text(), "a\nc");
    }

    #[test]
    fn delete_lines_takes_the_whole_selection() {
        let mut ed = editor("a\nb\nc\nd");
        ed.select_range(0..4);
        assert!(ed.delete_lines());
        assert_eq!(ed.doc.text(), "c\nd");
    }

    #[test]
    fn delete_lines_on_the_last_line_keeps_the_document_whole() {
        let mut ed = editor("a\nb");
        ed.set_caret(2);
        assert!(ed.delete_lines());
        assert_eq!(ed.doc.text(), "a");
    }

    #[test]
    fn the_large_file_ceiling_is_the_preference_or_nothing() {
        // A short document is never large, whatever the ceiling is.
        let mut ed = editor("hello\nworld\n");
        assert!(!ed.is_large());
        assert_eq!(ed.large_limit(), LARGE_FILE_CHARS);
        // The ceiling itself is not large; one character past it is. Eighty
        // characters stand in for eighty megabytes here, because the question is
        // which side of the line a length falls on and not how long a line is.
        ed.set_large_limit(20);
        assert!(!ed.is_large(), "{} characters", ed.doc.len_chars());
        let mut big = editor(&"a".repeat(21));
        big.set_large_limit(20);
        assert!(big.is_large());
        big.set_large_limit(21);
        assert!(!big.is_large(), "the ceiling itself is not over it");
        // The switch turned off is the ceiling set out of reach: no document is
        // ever above `usize::MAX`.
        big.set_large_limit(usize::MAX);
        assert!(!big.is_large());
        assert_eq!(big.large_limit(), usize::MAX);
    }

    #[test]
    fn find_all_ignores_word_boundaries() {
        let ed = editor("foo( bar( baz");
        assert_eq!(ed.find_all("(", 10).len(), 2);
    }

    #[test]
    fn find_all_stops_at_the_limit() {
        let ed = editor("aaaa");
        assert_eq!(ed.find_all("a", 3).len(), 3);
    }

    #[test]
    fn find_all_of_nothing_is_empty() {
        let ed = editor("abc");
        assert!(ed.find_all("", 10).is_empty());
    }

    #[test]
    fn select_line_covers_the_line_without_its_terminator() {
        let mut ed = editor("ab\ncd");
        ed.set_caret(4);
        ed.select_line();
        assert_eq!(ed.selected_text(), "cd");
    }

    #[test]
    fn a_double_click_takes_the_word_under_the_pointer() {
        let mut ed = editor("foo bar");
        ed.select_word_at(6);
        assert_eq!(ed.selected_text(), "bar");
        assert_eq!(ed.word_range_at(6), Some(4..7));
    }

    #[test]
    fn a_double_click_on_punctuation_takes_only_the_punctuation() {
        let mut ed = editor("foo.bar");
        ed.select_word_at(3);
        assert_eq!(ed.selected_text(), ".");
    }

    #[test]
    fn the_word_character_list_moves_every_word_boundary() {
        // A dot in the Delimiter page's field is a dot in every one of the four
        // places a word is asked about, which is why they all read one list.
        let mut ed = editor("foo.bar baz.foo");
        ed.set_words(WordChars::new("."));
        // A double click inside `foo.bar` takes the whole of it rather than the
        // dot alone.
        ed.select_word_at(5);
        assert_eq!(ed.selected_text(), "foo.bar");
        // The word under the caret is then the same whole thing, which is what
        // Smart Highlighting lights up and what `$(CURRENT_WORD)` reads as.
        ed.set_caret(5);
        assert_eq!(ed.highlight_word(), Some(0..7));
        // And a whole-word search for `bar` finds nothing, because `bar` is now
        // the tail of `foo.bar` rather than a word of its own.
        assert!(ed.find_all_matching("bar", true, true, 10).is_empty());
        assert!(ed.find_all_matching("foo.bar", true, true, 10).len() == 1);
        // Without the dot the three answers are the ones this build had before
        // the list existed.
        ed.set_words(WordChars::default());
        ed.set_caret(5);
        assert_eq!(ed.highlight_word(), Some(4..7));
        assert_eq!(ed.find_all_matching("bar", true, true, 10).len(), 1);
    }

    #[test]
    fn a_double_click_on_whitespace_takes_the_run() {
        let mut ed = editor("a   b");
        ed.select_word_at(2);
        assert_eq!(ed.selected_text(), "   ");
    }

    #[test]
    fn a_whitespace_run_stops_at_the_line_ending() {
        let ed = editor("a \nb");
        assert_eq!(ed.word_range_at(1), Some(1..2));
    }

    #[test]
    fn a_double_click_past_the_end_takes_the_last_word_of_the_line() {
        let ed = editor("foo\nbar");
        // On the terminator, and one past the last character, are both a press
        // on the text the pointer is next to.
        assert_eq!(ed.word_range_at(3), Some(0..3));
        assert_eq!(ed.word_range_at(7), Some(4..7));
    }

    #[test]
    fn a_double_click_on_an_empty_line_selects_nothing() {
        let mut ed = editor("a\n\nb");
        assert_eq!(ed.word_range_at(2), None);
        ed.set_caret(3);
        ed.select_word_at(2);
        // The selection it already had is left alone rather than cleared.
        assert_eq!(ed.selected_text(), "");
        assert_eq!(ed.caret(), 3);
    }

    #[test]
    fn a_double_click_reads_non_ascii_words_whole() {
        let mut ed = editor("héllo wörld");
        ed.select_word_at(1);
        assert_eq!(ed.selected_text(), "héllo");
    }

    #[test]
    fn a_triple_click_takes_the_line_and_its_terminator() {
        let mut ed = editor("ab\ncd\nef");
        ed.select_line_at(4);
        assert_eq!(ed.selected_text(), "cd\n");
    }

    #[test]
    fn a_triple_click_on_the_last_line_takes_what_there_is() {
        let mut ed = editor("ab\ncd");
        ed.select_line_at(4);
        assert_eq!(ed.selected_text(), "cd");
    }

    #[test]
    fn a_triple_click_takes_both_halves_of_a_crlf_terminator() {
        let mut ed = editor("ab\r\ncd");
        ed.select_line_at(0);
        assert_eq!(ed.selected_text(), "ab\r\n");
    }

    #[test]
    fn overwrite_is_off_until_it_is_asked_for() {
        let mut ed = editor("abc");
        assert!(!ed.overwrite());
        assert!(ed.toggle_overwrite());
        assert!(ed.overwrite());
        assert!(!ed.toggle_overwrite());
    }

    #[test]
    fn overwrite_replaces_the_character_under_the_caret() {
        let mut ed = editor("abc");
        ed.set_caret(1);
        ed.overwrite_char('X');
        assert_eq!(ed.doc.text(), "aXc");
        assert_eq!(ed.caret(), 2);
    }

    #[test]
    fn overwrite_at_the_end_of_a_line_appends() {
        let mut ed = editor("ab");
        ed.set_caret(2);
        ed.overwrite_char('c');
        assert_eq!(ed.doc.text(), "abc");
        assert_eq!(ed.caret(), 3);
    }

    #[test]
    fn overwrite_never_eats_a_newline() {
        let mut ed = editor("ab\ncd");
        ed.set_caret(2);
        ed.overwrite_char('X');
        assert_eq!(ed.doc.text(), "abX\ncd");
    }

    #[test]
    fn overwrite_replaces_a_selection_rather_than_one_character() {
        let mut ed = editor("abcdef");
        ed.select_range(1..4);
        ed.overwrite_char('X');
        assert_eq!(ed.doc.text(), "aXef");
    }

    #[test]
    fn a_run_of_overwrites_undoes_as_one_step() {
        let mut ed = editor("abcde");
        ed.set_caret(0);
        ed.overwrite_char('X');
        ed.overwrite_char('Y');
        ed.overwrite_char('Z');
        assert_eq!(ed.doc.text(), "XYZde");
        assert!(ed.undo());
        assert_eq!(ed.doc.text(), "abcde");
    }

    #[test]
    fn redoing_a_run_of_overwrites_restores_all_of_it() {
        let mut ed = editor("abcde");
        ed.set_caret(0);
        ed.overwrite_char('X');
        ed.overwrite_char('Y');
        ed.undo();
        assert!(ed.redo());
        assert_eq!(ed.doc.text(), "XYcde");
    }

    #[test]
    fn overwrite_does_not_join_two_lines() {
        let mut ed = editor("a\nb");
        ed.set_caret(1);
        ed.overwrite_char('X');
        assert_eq!(ed.doc.text(), "aX\nb");
    }

    // ---- multiple carets ------------------------------------------------

    /// Every caret, in document order.
    fn carets(ed: &Editor) -> Vec<usize> {
        ed.selections.iter().map(|s| s.caret).collect()
    }

    #[test]
    fn add_caret_below_puts_a_second_caret_on_the_next_line() {
        let mut ed = editor("aa\nbb\ncc");
        assert!(ed.add_caret_below());
        assert_eq!(carets(&ed), vec![0, 3]);
        assert_eq!(ed.caret_count(), 2);
    }

    #[test]
    fn add_caret_below_keeps_the_column() {
        let mut ed = editor("abc\nx\nabc");
        ed.set_caret(2);
        assert!(ed.add_caret_below());
        // Column 2 does not exist on the one-character line, so it clamps.
        assert_eq!(carets(&ed), vec![2, 5]);
    }

    #[test]
    fn add_caret_below_stops_at_the_last_line() {
        let mut ed = editor("aa\nbb");
        ed.set_caret(3);
        assert!(!ed.add_caret_below());
        assert_eq!(ed.caret_count(), 1);
    }

    #[test]
    fn add_caret_above_stops_at_the_first_line() {
        let mut ed = editor("aa\nbb");
        assert!(!ed.add_caret_above());
        assert_eq!(ed.caret_count(), 1);
    }

    #[test]
    fn add_caret_above_grows_from_the_topmost_caret() {
        let mut ed = editor("aa\nbb\ncc");
        ed.set_caret(6);
        assert!(ed.add_caret_above());
        assert!(ed.add_caret_above());
        assert_eq!(carets(&ed), vec![0, 3, 6]);
    }

    #[test]
    fn a_click_on_a_new_place_makes_that_caret_the_primary_one() {
        let mut ed = editor("hello");
        assert!(ed.toggle_caret_at(4));
        assert_eq!(ed.caret_count(), 2);
        assert_eq!(ed.caret(), 4);
    }

    #[test]
    fn a_click_on_a_caret_that_is_there_takes_it_away() {
        let mut ed = editor("hello");
        ed.toggle_caret_at(4);
        assert_eq!(ed.caret_count(), 2);
        // The same click again removes it, which is what makes the gesture a
        // toggle rather than a way to fill the document with carets.
        assert!(!ed.toggle_caret_at(4));
        assert_eq!(ed.caret_count(), 1);
        assert_eq!(ed.caret(), 0);
        // A click on the one caret left is not a way to empty the set: a
        // document with no caret has nowhere to type.
        assert!(!ed.toggle_caret_at(0));
        assert_eq!(ed.caret_count(), 1);
    }

    #[test]
    fn removing_the_primary_caret_leaves_the_last_one_standing_as_primary() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![0, 3], 1);
        // The caret that leaves is the primary one, so the index has to be
        // brought back inside the set rather than run past its end.
        assert!(!ed.toggle_caret_at(3));
        assert_eq!(ed.caret_count(), 1);
        assert_eq!(ed.caret(), 0);
    }

    #[test]
    fn clear_extra_carets_keeps_the_primary_one() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![0, 3], 1);
        assert!(ed.clear_extra_carets());
        assert_eq!(ed.caret_count(), 1);
        assert_eq!(ed.caret(), 3);
    }

    #[test]
    fn clearing_a_single_caret_reports_nothing_to_do() {
        let mut ed = editor("aa");
        assert!(!ed.clear_extra_carets());
    }

    #[test]
    fn typing_lands_on_every_caret() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![0, 3], 0);
        ed.insert("X");
        assert_eq!(ed.doc.text(), "Xaa\nXbb");
        assert_eq!(carets(&ed), vec![1, 5]);
        assert_eq!(ed.caret(), 1);
    }

    #[test]
    fn a_multi_caret_insert_undoes_as_one_step() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![0, 3], 0);
        ed.insert("X");
        assert!(ed.undo());
        assert_eq!(ed.doc.text(), "aa\nbb");
    }

    #[test]
    fn backspace_deletes_at_every_caret() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![2, 5], 0);
        ed.backspace();
        assert_eq!(ed.doc.text(), "a\nb");
        assert_eq!(carets(&ed), vec![1, 3]);
    }

    #[test]
    fn delete_forward_deletes_at_every_caret() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![0, 3], 0);
        ed.delete_forward();
        assert_eq!(ed.doc.text(), "a\nb");
        assert_eq!(carets(&ed), vec![0, 2]);
    }

    #[test]
    fn backspace_skips_a_caret_with_nothing_before_it() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![0, 5], 0);
        ed.backspace();
        assert_eq!(ed.doc.text(), "aa\nb");
        assert_eq!(carets(&ed), vec![4]);
    }

    #[test]
    fn a_multi_caret_backspace_undoes_as_one_step() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![2, 5], 0);
        ed.backspace();
        assert!(ed.undo());
        assert_eq!(ed.doc.text(), "aa\nbb");
    }

    #[test]
    fn arrows_move_every_caret() {
        let mut ed = editor("aa\nbb\ncc");
        ed.selections.set_carets(vec![0, 3], 0);
        ed.move_caret(Motion::LineDown, false);
        assert_eq!(carets(&ed), vec![3, 6]);
    }

    #[test]
    fn shift_arrow_extends_every_caret() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![0, 3], 0);
        ed.move_caret(Motion::CharRight, true);
        let ranges: Vec<_> = ed.selections.iter().map(|s| s.range()).collect();
        assert_eq!(ranges, vec![0..1, 3..4]);
    }

    #[test]
    fn a_horizontal_move_collapses_every_selection_to_its_edge() {
        let mut ed = editor("aa\nbb");
        ed.selections
            .set_selections(vec![Selection::new(0, 2), Selection::new(3, 5)], 0);
        ed.move_caret(Motion::CharLeft, false);
        assert_eq!(carets(&ed), vec![0, 3]);
    }

    #[test]
    fn moving_every_caret_to_the_document_end_merges_them() {
        let mut ed = editor("aa\nbb");
        ed.selections.set_carets(vec![0, 3], 0);
        ed.move_caret(Motion::DocEnd, false);
        assert_eq!(ed.caret_count(), 1);
        assert_eq!(ed.caret(), 5);
    }
}
