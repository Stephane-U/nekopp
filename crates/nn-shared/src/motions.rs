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

//! The motions a cell grid and a window both reach, and the arithmetic each
//! of them needs.
//!
//! Scintilla's command list has thirteen motions this build did not answer.
//! Four of them turned out to be rows it already had: `SCI_LINECOPY` is what
//! `Copy` does with nothing selected in both front-ends -- the caret's line,
//! terminator included -- and `SCI_HOMEDISPLAY` and `SCI_LINEENDDISPLAY` are
//! what `Home` and `End` mean here, since both go to the edge of the *wrapped*
//! row rather than of the line (see `nn_core`'s `row_of`). The nine that were
//! left are below, with the three the audit named beside them.
//!
//! The arithmetic is here rather than in either shell because a target
//! position is a fact about the text and both front-ends would otherwise work
//! it out twice. `Motion` lives in `nn_core` and is a closed set of twelve, so
//! a paragraph or a word part cannot be one of its variants: what is here is
//! the calculation, and the shell is left with the two things that are its own
//! -- where the view is scrolled to, and what the clipboard is.
//!
//! Two of the rows are deliberately about a *line*, not about the document: a
//! word part never crosses the end of its line, which is the rule
//! `Editor::word_range_at` already follows for a double click, and a paragraph
//! is a run of non-blank lines. A terminal wraps a long line into several rows
//! and a window does not, so neither uses the row for either of these.

use nn_core::document::Document;
use nn_core::{Editor, WordChars};

/// One motion from the Scintilla command list, as the menus name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// `SCI_PARAUP`: the start of this paragraph, then of the one above.
    ParagraphUp,
    /// `SCI_PARADOWN`: the end of this paragraph, then of the one below.
    ParagraphDown,
    /// `SCI_WORDPARTLEFT`: the start of the word part to the left.
    WordPartLeft,
    /// `SCI_WORDPARTRIGHT`: the end of the word part to the right.
    WordPartRight,
    /// `SCI_LINETRANSPOSE`: this line and the one above exchange places.
    LineTranspose,
    /// `SCI_FORMFEED`: a form feed, at the caret.
    FormFeed,
    /// `SCI_LINESCROLLUP`: the view, one line up. The caret stays.
    LineScrollUp,
    /// `SCI_LINESCROLLDOWN`: the view, one line down. The caret stays.
    LineScrollDown,
    /// `SCI_STUTTEREDPAGEUP`: the view, a page up, less one line of overlap.
    StutteredPageUp,
    /// `SCI_STUTTEREDPAGEDOWN`: the same, downwards.
    StutteredPageDown,
    /// `SCI_VERTICALCENTRECARET`: the caret's line in the middle of the view.
    VerticalCentre,
}

impl Step {
    /// Every motion, in the order the menus list them.
    pub const ALL: [Step; 11] = [
        Step::ParagraphUp,
        Step::ParagraphDown,
        Step::WordPartLeft,
        Step::WordPartRight,
        Step::LineTranspose,
        Step::FormFeed,
        Step::LineScrollUp,
        Step::LineScrollDown,
        Step::StutteredPageUp,
        Step::StutteredPageDown,
        Step::VerticalCentre,
    ];

    /// The words the menu row carries, without the chord.
    pub fn label(self) -> &'static str {
        match self {
            Step::ParagraphUp => "Paragraph Up",
            Step::ParagraphDown => "Paragraph Down",
            Step::WordPartLeft => "Word Part Left",
            Step::WordPartRight => "Word Part Right",
            Step::LineTranspose => "Transpose Lines",
            Step::FormFeed => "Insert Form Feed",
            Step::LineScrollUp => "Scroll Line Up",
            Step::LineScrollDown => "Scroll Line Down",
            Step::StutteredPageUp => "Scroll Page Up",
            Step::StutteredPageDown => "Scroll Page Down",
            Step::VerticalCentre => "Centre the Caret's Line",
        }
    }

    /// Whether the row scrolls the view rather than moving the caret.
    ///
    /// The five that do are answered by the shell, because where the view
    /// stands is the one thing the two front-ends do not share: the window has
    /// a pixel offset in the editor's own viewport, and the terminal has a line
    /// index on the tab.
    pub fn scrolls(self) -> bool {
        matches!(
            self,
            Step::LineScrollUp
                | Step::LineScrollDown
                | Step::StutteredPageUp
                | Step::StutteredPageDown
                | Step::VerticalCentre
        )
    }

    /// How many lines down the row asks the view to move, for the four that are
    /// a distance. `None` for the row that is a position rather than a move.
    ///
    /// `rows` is how many lines the view holds. A page less one line is what
    /// Scintilla means by a stuttered page: the one line of overlap is what
    /// keeps a reader from losing their place between two presses.
    pub fn lines(self, rows: usize) -> Option<i64> {
        let page = rows.saturating_sub(1).max(1) as i64;
        match self {
            Step::LineScrollUp => Some(-1),
            Step::LineScrollDown => Some(1),
            Step::StutteredPageUp => Some(-page),
            Step::StutteredPageDown => Some(page),
            _ => None,
        }
    }
}

/// What one press of a motion did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The caret moved, or the text changed.
    Done,
    /// There was nothing to do: the caret is already where the motion would put
    /// it, or the first line has no line above it to swap with.
    Nothing,
    /// The view moves; the caret stays where it is.
    Scroll(i64),
    /// The view puts the caret's line in the middle.
    Centre,
}

/// Runs a motion, leaving the shell the part that is about its own view.
///
/// `rows` is the height of the view in lines, which the two scrolling pages
/// need and the other rows ignore.
pub fn apply(editor: &mut Editor, step: Step, rows: usize) -> Effect {
    if step.scrolls() {
        return match step.lines(rows) {
            Some(lines) => Effect::Scroll(lines),
            None => Effect::Centre,
        };
    }
    match step {
        Step::ParagraphUp | Step::ParagraphDown | Step::WordPartLeft | Step::WordPartRight => {
            let words = editor.words().clone();
            let target = match step {
                Step::ParagraphUp => paragraph_start(&editor.doc, editor.caret()),
                Step::ParagraphDown => paragraph_end(&editor.doc, editor.caret()),
                Step::WordPartLeft => word_part_left(&editor.doc, editor.caret(), &words),
                _ => word_part_right(&editor.doc, editor.caret(), &words),
            };
            if editor.caret() == target && editor.selection_len() == 0 {
                return Effect::Nothing;
            }
            editor.set_caret(target);
            Effect::Done
        }
        Step::LineTranspose => {
            let line = editor.caret_line();
            if line == 0 {
                return Effect::Nothing;
            }
            let column = editor.caret_column();
            // Two lines is the block `shift` rotates: for a block of two, a
            // rotation up is the swap the row is named for.
            let swapped =
                editor.transform_span(line - 1, line, |text| nn_core::lines::shift(text, true));
            if !swapped {
                return Effect::Nothing;
            }
            // The text moved and the caret did not: the row is about the line
            // standing where it stands, so the caret keeps its line and its
            // column, shortened only when the line that arrived is shorter.
            let start = editor.doc.line_to_char(line);
            let len = editor.doc.line_len(line);
            editor.set_caret(start + column.min(len));
            Effect::Done
        }
        Step::FormFeed => {
            editor.insert("\u{c}");
            Effect::Done
        }
        // Answered above, and the compiler is what asks a new row to say which
        // half of this function it belongs to.
        Step::LineScrollUp
        | Step::LineScrollDown
        | Step::StutteredPageUp
        | Step::StutteredPageDown
        | Step::VerticalCentre => unreachable!("a scrolling row is answered first"),
    }
}

/// Where the top of the view has to stand for the caret's line to be centred.
///
/// A view shorter than the gap above the caret cannot centre it, so the answer
/// is the top of the document: half a page of blank space above the first line
/// would be a scroll position with nothing behind it.
pub fn centred(rows: usize, caret_line: usize) -> usize {
    caret_line.saturating_sub(rows / 2)
}

/// Whether `line` holds nothing but whitespace.
fn blank(doc: &Document, line: usize) -> bool {
    doc.line(line).trim().is_empty()
}

/// The character index of the first line of the paragraph `line` is in, or of
/// the paragraph below a blank `line`.
fn paragraph_start(doc: &Document, caret: usize) -> usize {
    let line = doc.char_to_line(caret);
    let mut at = line;
    if !blank(doc, at) {
        let first = first_line_of_run(doc, at);
        if caret != doc.line_to_char(first) {
            return doc.line_to_char(first);
        }
        // Already at the start of this paragraph: the one above it.
    }
    // Step over the blanks above, then to the first line of the run above
    // those. Nothing above the caret at all leaves it at the top.
    while at > 0 && blank(doc, at - 1) {
        at -= 1;
    }
    if at == 0 {
        return 0;
    }
    doc.line_to_char(first_line_of_run(doc, at - 1))
}

/// The character index of the last character of the paragraph `line` is in, or
/// of the one below a blank `line`.
fn paragraph_end(doc: &Document, caret: usize) -> usize {
    let line = doc.char_to_line(caret);
    let mut at = line;
    if !blank(doc, at) {
        let end = doc.line_range(last_line_of_run(doc, at)).end;
        if caret != end {
            return end;
        }
        // Already at the end of this paragraph: the one below it.
    }
    let last_line = doc.len_lines().saturating_sub(1);
    while at < last_line && blank(doc, at + 1) {
        at += 1;
    }
    if at >= last_line {
        return doc.len_chars();
    }
    doc.line_range(last_line_of_run(doc, at + 1)).end
}

/// The first line of the run of non-blank lines `line` is in, walking up.
fn first_line_of_run(doc: &Document, line: usize) -> usize {
    let mut first = line;
    while first > 0 && !blank(doc, first - 1) {
        first -= 1;
    }
    first
}

/// The last line of the run of non-blank lines `line` is in, walking down.
fn last_line_of_run(doc: &Document, line: usize) -> usize {
    let last = doc.len_lines().saturating_sub(1);
    let mut end = line;
    while end < last && !blank(doc, end + 1) {
        end += 1;
    }
    end
}

/// Which of the three kinds a character is: a word, a space, or punctuation.
///
/// The same three classes `nn_core` sorts a double click by, repeated here
/// because the function that names them there is private and this is a
/// question about a position rather than about a selection.
fn class(c: char, words: &WordChars) -> u8 {
    if words.is_word(c) {
        0
    } else if c.is_whitespace() {
        1
    } else {
        2
    }
}

/// The character `index` through `text`, or `None` past its end.
fn at(text: &str, index: usize) -> Option<char> {
    text.chars().nth(index)
}

/// The start of the word part to the left of `caret`, inside the caret's line.
fn word_part_left(doc: &Document, caret: usize, words: &WordChars) -> usize {
    let line = doc.char_to_line(caret);
    let bounds = doc.line_range(line);
    let text = doc.slice(bounds.clone());
    let mut column = caret.clamp(bounds.start, bounds.end) - bounds.start;
    while column > 0 && at(&text, column - 1).is_some_and(|c| c.is_whitespace()) {
        column -= 1;
    }
    if let Some(kind) = column
        .checked_sub(1)
        .and_then(|index| at(&text, index))
        .map(|c| class(c, words))
    {
        while column > 0 && at(&text, column - 1).is_some_and(|c| class(c, words) == kind) {
            column -= 1;
        }
    }
    bounds.start + column
}

/// The end of the word part to the right of `caret`, inside the caret's line.
fn word_part_right(doc: &Document, caret: usize, words: &WordChars) -> usize {
    let line = doc.char_to_line(caret);
    let bounds = doc.line_range(line);
    let text = doc.slice(bounds.clone());
    let mut column = caret.clamp(bounds.start, bounds.end) - bounds.start;
    let len = bounds.end - bounds.start;
    while column < len && at(&text, column).is_some_and(|c| c.is_whitespace()) {
        column += 1;
    }
    if let Some(kind) = at(&text, column).map(|c| class(c, words)) {
        while column < len && at(&text, column).is_some_and(|c| class(c, words) == kind) {
            column += 1;
        }
    }
    bounds.start + column
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::document::Document;

    fn editor(text: &str) -> Editor {
        Editor::new(Document::from_text(text))
    }

    /// The caret's line and column, which is what most of these rows are about.
    fn place(ed: &Editor) -> (usize, usize) {
        (ed.caret_line(), ed.caret_column())
    }

    /// Three paragraphs, the last of them with two lines.
    const PROSE: &str = "one\ntwo\nthree\n\nfour\nfive\n";

    #[test]
    fn a_paragraph_ends_where_the_blank_line_is() {
        let mut ed = editor(PROSE);
        // From the middle of the first paragraph, up goes to its first line and
        // down to the end of its last one.
        ed.set_caret(ed.doc.line_to_char(1) + 1);
        assert_eq!(paragraph_start(&ed.doc, ed.caret()), ed.doc.line_to_char(0));
        assert_eq!(
            paragraph_end(&ed.doc, ed.caret()),
            ed.doc.line_range(2).end,
            "the end of the paragraph, not of the document"
        );
    }

    #[test]
    fn a_second_press_goes_to_the_paragraph_beyond_this_one() {
        let mut ed = editor(PROSE);
        ed.set_caret(0);
        assert_eq!(apply(&mut ed, Step::ParagraphUp, 0), Effect::Nothing);
        assert_eq!(ed.caret(), 0);
        // At the end of the first paragraph, down is the end of the second.
        ed.set_caret(ed.doc.line_range(2).end);
        assert_eq!(apply(&mut ed, Step::ParagraphDown, 0), Effect::Done);
        assert_eq!(place(&ed), (5, 4));
        // And up from there is the start of that second paragraph, then the
        // start of the first, then the top.
        assert_eq!(apply(&mut ed, Step::ParagraphUp, 0), Effect::Done);
        assert_eq!(place(&ed), (4, 0));
        assert_eq!(apply(&mut ed, Step::ParagraphUp, 0), Effect::Done);
        assert_eq!(place(&ed), (0, 0));
        assert_eq!(apply(&mut ed, Step::ParagraphUp, 0), Effect::Nothing);
    }

    #[test]
    fn a_blank_line_is_the_gap_between_two_paragraphs() {
        let mut ed = editor(PROSE);
        ed.set_caret(ed.doc.line_to_char(3));
        assert_eq!(apply(&mut ed, Step::ParagraphUp, 0), Effect::Done);
        assert_eq!(place(&ed), (0, 0), "the paragraph above the gap");
        ed.set_caret(ed.doc.line_to_char(3));
        assert_eq!(apply(&mut ed, Step::ParagraphDown, 0), Effect::Done);
        assert_eq!(place(&ed), (5, 4), "the paragraph below it");
    }

    #[test]
    fn a_word_part_is_a_run_of_one_class_and_stops_at_the_line() {
        let text = "foo.bar  baz\nqux\n";
        let ed = editor(text);
        // `foo.bar` is three parts -- two words and the dot -- and the two
        // spaces are a part that is skipped rather than landed in.
        assert_eq!(word_part_left(&ed.doc, 12, ed.words()), 9);
        assert_eq!(word_part_left(&ed.doc, 9, ed.words()), 4);
        assert_eq!(word_part_left(&ed.doc, 4, ed.words()), 3);
        assert_eq!(word_part_left(&ed.doc, 3, ed.words()), 0);
        assert_eq!(word_part_left(&ed.doc, 0, ed.words()), 0);
        assert_eq!(word_part_right(&ed.doc, 0, ed.words()), 3);
        assert_eq!(word_part_right(&ed.doc, 3, ed.words()), 4);
        assert_eq!(word_part_right(&ed.doc, 4, ed.words()), 7);
        // Past the spaces and to the end of the last word, which is the line's
        // own end rather than the next line's start.
        assert_eq!(word_part_right(&ed.doc, 7, ed.words()), 12);
        assert_eq!(word_part_right(&ed.doc, 12, ed.words()), 12);
    }

    #[test]
    fn the_word_part_motion_moves_the_caret_itself() {
        let mut ed = editor("let mut value = 1;\n");
        ed.set_caret(ed.doc.line_range(0).end);
        assert_eq!(apply(&mut ed, Step::WordPartLeft, 0), Effect::Done);
        assert_eq!(ed.caret(), 17, "the semicolon");
        assert_eq!(apply(&mut ed, Step::WordPartLeft, 0), Effect::Done);
        assert_eq!(ed.caret(), 16, "the `1`");
        assert_eq!(apply(&mut ed, Step::WordPartRight, 0), Effect::Done);
        assert_eq!(ed.caret(), 17);
    }

    #[test]
    fn transposing_swaps_two_lines_and_leaves_the_caret_where_it_stood() {
        let mut ed = editor("alpha\nbeta\ngamma\n");
        // The caret is in the middle of `beta`; after the swap the same place on
        // the same line holds the same column, because the text moved and the
        // caret did not.
        ed.set_caret(ed.doc.line_to_char(1) + 2);
        assert_eq!(apply(&mut ed, Step::LineTranspose, 0), Effect::Done);
        assert_eq!(ed.doc.text(), "beta\nalpha\ngamma\n");
        assert_eq!(place(&ed), (1, 2));
    }

    #[test]
    fn the_first_line_has_nothing_above_it_to_swap_with() {
        let mut ed = editor("alpha\nbeta\n");
        ed.set_caret(1);
        assert_eq!(apply(&mut ed, Step::LineTranspose, 0), Effect::Nothing);
        assert_eq!(ed.doc.text(), "alpha\nbeta\n");
    }

    #[test]
    fn a_form_feed_is_one_character_at_the_caret() {
        let mut ed = editor("one\ntwo\n");
        ed.set_caret(2);
        assert_eq!(apply(&mut ed, Step::FormFeed, 0), Effect::Done);
        assert_eq!(ed.doc.text(), "on\u{c}e\ntwo\n");
        assert_eq!(ed.caret(), 3);
    }

    #[test]
    fn the_five_scrolling_rows_ask_for_a_distance_and_do_not_move_the_caret() {
        let mut ed = editor(PROSE);
        ed.set_caret(ed.doc.line_to_char(2));
        assert_eq!(apply(&mut ed, Step::LineScrollUp, 10), Effect::Scroll(-1));
        assert_eq!(apply(&mut ed, Step::LineScrollDown, 10), Effect::Scroll(1));
        // A page less one line, which is the line of overlap the row exists for.
        assert_eq!(
            apply(&mut ed, Step::StutteredPageUp, 10),
            Effect::Scroll(-9)
        );
        assert_eq!(
            apply(&mut ed, Step::StutteredPageDown, 10),
            Effect::Scroll(9)
        );
        assert_eq!(apply(&mut ed, Step::VerticalCentre, 10), Effect::Centre);
        // A view of one line cannot stutter to nothing.
        assert_eq!(apply(&mut ed, Step::StutteredPageUp, 1), Effect::Scroll(-1));
        assert_eq!(ed.caret(), ed.doc.line_to_char(2), "the caret stayed");
    }

    #[test]
    fn centring_puts_the_caret_half_a_page_down_and_no_further_up_than_the_top() {
        assert_eq!(centred(10, 20), 15);
        assert_eq!(centred(10, 3), 0);
        assert_eq!(centred(10, 0), 0);
        assert_eq!(centred(1, 7), 7);
    }

    #[test]
    fn every_row_says_whether_it_scrolls_and_what_it_asks_for() {
        for step in Step::ALL {
            assert!(!step.label().is_empty());
            assert_eq!(
                step.scrolls(),
                step.lines(10).is_some() || step == Step::VerticalCentre,
                "{step:?}"
            );
        }
    }
}
