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

//! Drives a [`Lexer`] over a [`Document`].
//!
//! The highlighter owns the policy the lexer deliberately does not: which lines
//! to re-lex after an edit, and when it is safe to stop.
//!
//! The stop rule is the whole point. Lexing line `n` produces the state that
//! line `n + 1` starts in. If that state is the one line `n + 1` already had,
//! then every line below it would be lexed identically, so the walk stops. In
//! ordinary code the state is `Normal` almost everywhere, so an edit re-lexes
//! one or two lines instead of the file. Only an edit that opens or closes a
//! block comment or a multi-line string walks further.

use crate::document::Document;
use crate::document::Style;
use crate::lexer::{LexState, Lexer};

/// The most characters of one line the highlighter reads, and the folder too.
///
/// A line is the unit a lexer works in, and its cost is the line's length: a
/// `Vec<char>` of it, a style per character, rules run over it. For ordinary
/// text that is a few hundred bytes. For a file that is *one* line -- a minified
/// bundle, a JSON dump, a CSV export -- it is the whole document, and the work
/// lands on the frame that opens the tab: opening a 20 MB single-line file cost
/// a `Vec<char>` of 20 M characters and coloured all of them, though the pane
/// shows eighty at a time. The brace folder reads the same line for its braces,
/// so it stops at the same place: one ceiling, because it is one question --
/// what a line nobody can read is worth.
///
/// Sixty-four thousand characters is a screenful a thousand times over. Past it
/// a line is left plain -- not coloured up to the ceiling -- for the reason
/// [`lexable_line`] gives: the colour of half a line would invent the state the
/// other half is read in. The large-file ceiling already does the same to a whole
/// document: the colour is a reading aid, and nobody reads a minified file by its
/// colours.
pub(crate) const MAX_LINE_CHARS: usize = 64 * 1024;

/// The text of one line to lex, or `None` when it is past [`MAX_LINE_CHARS`].
///
/// A line over the ceiling is left exactly as it is and the lexer state does not
/// move, which is the whole rule: colouring its head and stopping mid-token would
/// hand the next line a state the truncated text invented -- one unclosed quote
/// at the top of a minified file would paint every line below it as a string.
/// Plain and honest beats coloured and wrong, and the lines a reader actually
/// reads are nowhere near the ceiling.
fn lexable_line(doc: &Document, line: usize) -> Option<String> {
    (doc.line_len(line) <= MAX_LINE_CHARS).then(|| doc.line(line))
}

/// How many lines a re-lex reads and writes at a time.
const BATCH_LINES: usize = 512;

/// How many characters, at most, one batch of them holds.
///
/// A batch of five hundred lines of ordinary source is a few kilobytes; five
/// hundred lines of a generated table would be megabytes of text held at once
/// for no reason, so the batch also stops at this.
const BATCH_CHARS: usize = 256 * 1024;

/// The first line after `from` that the next batch begins at.
fn batch_end(doc: &Document, from: usize, total: usize) -> usize {
    let mut end = from;
    let mut span = 0usize;
    while end < total && end - from < BATCH_LINES {
        let len = doc.line_len(end) + 1;
        // A line past the ceiling is a batch of its own, which the walk steps over
        // without reading: in a batch it would be the whole line in the slice, and
        // skipping it *inside* a batch stops the walk on a state the next line
        // claims but never earned -- the lines after it would stay plain.
        if end > from && (span + len > BATCH_CHARS || len > MAX_LINE_CHARS) {
            break;
        }
        span += len;
        end += 1;
    }
    end.max(from + 1).min(total)
}

/// How many lines a batch's text holds.
///
/// The text ends at a line boundary, so every piece it splits into is a whole
/// line: the count is the terminators, plus one when the document's last line
/// has none.
fn offsets_used(text: &str) -> usize {
    let breaks = text.matches('\n').count();
    if text.ends_with('\n') || text.is_empty() {
        breaks
    } else {
        breaks + 1
    }
}

/// Applies a lexer to a document.
pub struct Highlighter {
    lexer: Box<dyn Lexer>,
}

impl Highlighter {
    /// Wraps `lexer`.
    pub fn new(lexer: Box<dyn Lexer>) -> Self {
        Self { lexer }
    }

    /// Replaces the lexer, e.g. when the language is switched.
    pub fn set_lexer(&mut self, lexer: Box<dyn Lexer>) {
        self.lexer = lexer;
    }

    /// Lexes the whole document.
    ///
    /// Used on load and after a language change, where no previous state can be
    /// trusted. The ceiling on one line's length holds here too, and this is the
    /// pass where it matters most: a document that is one line had all of itself
    /// lexed -- a `Vec<char>` of every character in the file and a style for each
    /// -- on the frame that opened the tab.
    pub fn highlight_all(&mut self, doc: &mut Document) {
        let total = doc.len_lines();
        let mut state = LexState::Normal;
        for line in 0..total {
            doc.set_lex_state(line, state.to_u8());
            if let Some(text) = lexable_line(doc, line) {
                let (styles, next) = self.lexer.lex_line(&text, state);
                doc.set_line_styles(line, &styles);
                state = next;
            }
        }
    }

    /// Lexes `count` lines from `from`, and stops there whether or not the rest
    /// still agrees with what it carried.
    ///
    /// [`Highlighter::highlight_from`] stops at the first line whose state comes
    /// out unchanged, which is what makes an edit cheap and is also why a fresh
    /// document would stop after one line: every line of a document nobody has
    /// coloured starts in the same state the walk is about to give it. A page
    /// being shown for the first time is not a convergence question, it is a
    /// range -- this one -- so it costs the page and nothing else.
    ///
    /// The state the walk ends in is recorded on the line after the range, so a
    /// pass that continues from there starts where this one left off. A range
    /// reached by scrolling into the middle of a block comment starts from the
    /// normal state, because nothing has read the lines above it, and shows the
    /// comment as code until the reader scrolls back up through it.
    pub fn highlight_lines(&mut self, doc: &mut Document, from: usize, count: usize) {
        let total = doc.len_lines();
        if total == 0 || count == 0 {
            return;
        }
        let mut line = from.min(total - 1);
        let end = line.saturating_add(count).min(total);
        let mut state = LexState::from_u8(doc.lex_state(line));
        while line < end {
            doc.set_lex_state(line, state.to_u8());
            if let Some(text) = lexable_line(doc, line) {
                let (styles, next) = self.lexer.lex_line(&text, state);
                doc.set_line_styles(line, &styles);
                state = next;
            }
            line += 1;
        }
        if line < total {
            doc.set_lex_state(line, state.to_u8());
        }
    }

    /// Re-lexes from `from` down, stopping as soon as the state converges.
    ///
    /// `from` is clamped to the document, so callers can pass a caret line
    /// without checking bounds.
    ///
    /// The lines come out of the rope a batch at a time rather than one at a
    /// time: a walk that visits every line of a 200 000-line file spent 217 ms of
    /// its 324 asking the rope for one line per descent, and one slice per batch
    /// is the same text for a fraction of it. The batch is lexed before any of it
    /// is written back, so a convergence check still reads the state the line
    /// below stored -- which is what stops the walk.
    pub fn highlight_from(&mut self, doc: &mut Document, from: usize) {
        let total = doc.len_lines();
        if total == 0 {
            return;
        }
        let mut line = from.min(total - 1);
        let mut state = LexState::from_u8(doc.lex_state(line));

        while line < total {
            let end = batch_end(doc, line, total);
            // A batch that is one line past the ceiling is not read at all -- the
            // rule `lexable_line` applies line by line -- and it must not be
            // sliced either: a document that is one line made this batch a copy of
            // the whole document, five megabytes of it, on every keystroke. The
            // line is marked with the state it entered in and the walk carries on:
            // plain and honest, and the next line still reads as code.
            if doc.line_len(line) > MAX_LINE_CHARS {
                // Nothing is written: setting an empty style set would allocate
                // the whole line's array to put nothing in it, which is the
                // allocation this branch exists to avoid.
                doc.set_lex_state(line, state.to_u8());
                line += 1;
                continue;
            }
            let last = if end < total {
                doc.line_to_char(end)
            } else {
                doc.len_chars()
            };
            let text = doc.slice(doc.line_to_char(line)..last);
            if text.is_empty() {
                // The document's last line can be an empty one with nothing after
                // it: a line to colour and no text to colour, which is where the
                // walk ends.
                let (styles, _) = self.lexer.lex_line("", state);
                doc.set_lex_state(line, state.to_u8());
                doc.set_line_styles(line, &styles);
                return;
            }
            // Lexed into here first, written back below: `doc` is borrowed by the
            // text until this loop is done with it.
            let mut lexed: Vec<(Vec<Style>, LexState)> = Vec::new();
            let mut next = state;
            let mut stop = false;
            for (offset, piece) in text.split_inclusive('\n').enumerate() {
                let at = line + offset;
                let body = piece.trim_end_matches(['\n', '\r']);
                if body.chars().count() <= MAX_LINE_CHARS && doc.line_len(at) <= MAX_LINE_CHARS {
                    let (styles, after) = self.lexer.lex_line(body, next);
                    lexed.push((styles, after));
                    next = after;
                } else {
                    // Past the ceiling: the line is left as it is and the state
                    // does not move, because a truncated line would invent one.
                    lexed.push((Vec::new(), next));
                }
                let following = at + 1;
                if following >= total {
                    stop = true;
                    break;
                }
                // The next line already starts in this state, so nothing below
                // it can change.
                if doc.lex_state(following) == next.to_u8() {
                    stop = true;
                    break;
                }
            }
            // Written back in the same order, so each line keeps the state it
            // was entered with, as one line at a time did.
            let mut entering = state;
            for (offset, (styles, after)) in lexed.into_iter().enumerate() {
                let at = line + offset;
                doc.set_lex_state(at, entering.to_u8());
                doc.set_line_styles(at, &styles);
                entering = after;
            }
            state = entering;
            line += offsets_used(&text);
            if stop {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::{style, CLikeLexer, ConfigLexer};

    fn doc(text: &str) -> Document {
        Document::from_text(text)
    }

    fn highlighter() -> Highlighter {
        Highlighter::new(Box::new(CLikeLexer))
    }

    /// The spec for a language the tests below name.
    fn spec(name: &str) -> &'static crate::lang::LangSpec {
        let index = crate::lang::by_name(name).unwrap_or_else(|| panic!("no language named {name}"));
        &crate::lang::LANGS[index]
    }

    fn styles_of(doc: &Document, line: usize) -> Vec<u8> {
        doc.line_styles(line).to_vec()
    }

    #[test]
    fn a_line_past_the_ceiling_is_left_plain_and_the_state_does_not_move() {
        // The one-line file that cost 4 GB at open: a minified bundle, a JSON
        // dump. Colouring it is worthless and, done by truncating, actively
        // wrong -- an unclosed quote in the head would paint every line below
        // it as a string. So the line is skipped whole.
        let long = format!("\"{}\"", "x".repeat(MAX_LINE_CHARS + 10));
        let mut d = doc(&format!("{long}\nfn after() {{}}\n"));
        highlighter().highlight_lines(&mut d, 0, 2);
        assert_eq!(styles_of(&d, 0)[0], style::DEFAULT, "the long line was coloured");
        assert_eq!(styles_of(&d, 0)[MAX_LINE_CHARS], style::DEFAULT);
        // The line after it is untouched by the skip: a keyword, not a string.
        assert_eq!(styles_of(&d, 1)[0], style::KEYWORD, "{:?}", styles_of(&d, 1));
    }

    #[test]
    fn the_whole_document_pass_honours_the_same_ceiling() {
        // The pass a tab opening runs: a document that is one line had every
        // character of it lexed here, which is the frame a minified file froze
        // on. The line is left plain and the line after it still reads as code,
        // so the skip did not invent a state.
        let long = format!("\"{}\"", "x".repeat(MAX_LINE_CHARS + 10));
        let mut d = doc(&format!("{long}\nfn after() {{}}\n"));
        highlighter().highlight_all(&mut d);
        assert_eq!(styles_of(&d, 0)[0], style::DEFAULT, "the long line was coloured");
        assert_eq!(styles_of(&d, 1)[0], style::KEYWORD, "{:?}", styles_of(&d, 1));
    }

    #[test]
    fn a_re_lex_steps_over_a_line_past_the_ceiling_without_copying_it() {
        // The keystroke path: `highlight_from` reads a batch of the document as
        // one slice, and a document that is one line made that slice the whole
        // file. The line is stepped over -- not sliced, not lexed -- and the line
        // below it still comes out as code.
        let long = format!("\"{}\"", "x".repeat(MAX_LINE_CHARS + 10));
        let mut d = doc(&format!("{long}\nfn after() {{}}\n"));
        highlighter().highlight_from(&mut d, 0);
        assert_eq!(styles_of(&d, 0)[0], style::DEFAULT, "the long line was coloured");
        assert_eq!(styles_of(&d, 1)[0], style::KEYWORD, "{:?}", styles_of(&d, 1));
    }

    #[test]
    fn a_comment_that_outlasts_a_batch_is_still_a_comment() {
        // The walk reads and writes the document a batch of lines at a time, so
        // a state that spans a batch boundary is where it can go wrong: a
        // comment opened on line 0 and closed past the end of the first batch
        // has to reach every line between, and the code after it has to be code.
        let mut text = String::from("/* opened on the first line\n");
        for i in 0..1500 {
            text.push_str(&format!(" * still inside the comment, line {i}\n"));
        }
        text.push_str(" */\nint after_the_comment = 1;\n");
        let mut d = doc(&text);
        highlighter().highlight_from(&mut d, 0);
        assert_eq!(styles_of(&d, 0)[0], style::COMMENT, "the line that opens it");
        assert_eq!(styles_of(&d, 5)[0], style::COMMENT, "inside the first batch");
        assert_eq!(
            styles_of(&d, 1200)[0],
            style::COMMENT,
            "past the first batch, and still inside the comment"
        );
        assert_eq!(styles_of(&d, 1501)[1], style::COMMENT, "the line that closes it");
        // The walk stops at the line whose stored state already agrees, which is
        // the one after the comment: that is the convergence, not a hole. Asking
        // again from there colours the code, which is what a scroll does.
        highlighter().highlight_from(&mut d, 1502);
        assert_eq!(
            styles_of(&d, 1502)[0],
            style::KEYWORD,
            "the line after the comment is code again"
        );
    }

    #[test]
    fn a_line_at_the_ceiling_is_still_coloured() {
        // The ceiling is inclusive, so ordinary long lines -- a wrapped
        // paragraph, a generated table -- keep their colours.
        let line = format!("\"{}\"", "x".repeat(MAX_LINE_CHARS - 2));
        let mut d = doc(&line);
        highlighter().highlight_lines(&mut d, 0, 1);
        assert_eq!(styles_of(&d, 0)[0], style::STRING);
    }

    #[test]
    fn highlights_every_line() {
        let mut d = doc("fn main() {\n    let x = 1;\n}\n");
        highlighter().highlight_all(&mut d);
        assert_eq!(styles_of(&d, 0)[0], style::KEYWORD);
        assert_eq!(styles_of(&d, 1)[4], style::KEYWORD);
    }

    #[test]
    fn records_state_at_start_of_each_line() {
        let mut d = doc("/* a\nb\nc */\nlet x = 1;\n");
        highlighter().highlight_all(&mut d);
        assert_eq!(d.lex_state(0), LexState::Normal.to_u8());
        assert_eq!(d.lex_state(1), LexState::BlockComment.to_u8());
        assert_eq!(d.lex_state(2), LexState::BlockComment.to_u8());
        assert_eq!(d.lex_state(3), LexState::Normal.to_u8());
    }

    #[test]
    fn a_page_is_lexed_without_walking_the_file() {
        let mut text = String::new();
        for line in 0..10_000 {
            text.push_str(&format!("let v{line} = {line};\n"));
        }
        let mut d = doc(&text);
        let mut h = highlighter();
        // Two lines out of ten thousand, and the walk stops there: `highlight_from`
        // would have stopped after one, because every line of a document nobody
        // has coloured already carries the state it is about to be given.
        h.highlight_lines(&mut d, 100, 2);
        assert_eq!(styles_of(&d, 100)[0], style::KEYWORD);
        assert_eq!(styles_of(&d, 101)[0], style::KEYWORD);
        // The lines outside the range were not touched, and the line after it
        // carries the state the walk ended in.
        assert_eq!(styles_of(&d, 102)[0], 0);
        assert_eq!(d.lex_state(102), LexState::Normal.to_u8());
        // A range that runs off the end stops at the end.
        h.highlight_lines(&mut d, 9_999, 500);
        assert_eq!(styles_of(&d, 9_999)[0], style::KEYWORD);
    }

    #[test]
    fn edit_inside_code_stops_immediately() {
        let mut d = doc("let a = 1;\nlet b = 2;\nlet c = 3;\n");
        let mut h = highlighter();
        h.highlight_all(&mut d);
        d.insert(10, "x");
        h.highlight_from(&mut d, 0);
        assert_eq!(styles_of(&d, 0)[0], style::KEYWORD);
        assert_eq!(styles_of(&d, 2)[0], style::KEYWORD);
    }

    #[test]
    fn opening_a_block_comment_recolours_the_rest() {
        let mut d = doc("let a = 1;\nlet b = 2;\nlet c = 3;\n");
        let mut h = highlighter();
        h.highlight_all(&mut d);
        // Turn line 0 into the start of a block comment.
        d.insert(0, "/*");
        h.highlight_from(&mut d, 0);
        assert_eq!(styles_of(&d, 1)[0], style::COMMENT);
        assert_eq!(styles_of(&d, 2)[0], style::COMMENT);
    }

    #[test]
    fn closing_a_block_comment_restores_code() {
        let mut d = doc("/*\nlet a = 1;\n*/\nlet b = 2;\n");
        let mut h = highlighter();
        h.highlight_all(&mut d);
        assert_eq!(styles_of(&d, 1)[0], style::COMMENT);
        // Remove the closing marker.
        let close = d.text().find("*/").unwrap();
        d.remove(close..close + 2);
        h.highlight_from(&mut d, 2);
        assert_eq!(styles_of(&d, 3)[0], style::COMMENT);
    }

    #[test]
    fn highlight_from_clamps_past_the_end() {
        let mut d = doc("let a = 1;\n");
        let mut h = highlighter();
        h.highlight_all(&mut d);
        h.highlight_from(&mut d, 999);
        assert_eq!(styles_of(&d, 0)[0], style::KEYWORD);
    }

    #[test]
    fn empty_document_is_safe() {
        let mut d = doc("");
        let mut h = highlighter();
        h.highlight_all(&mut d);
        h.highlight_from(&mut d, 0);
    }

    #[test]
    fn a_page_colours_its_script_and_its_style() {
        // The whole document path, not just the lexer: line 2 is JavaScript's
        // `var` and line 5 is CSS's `media`, and the lines the page owns stay
        // its own.
        let mut d = doc(
            "<html>\n<script>\nvar a = 1;\n</script>\n<style>\n@media screen {}\n</style>\n</html>\n",
        );
        let mut h = Highlighter::new(Box::new(ConfigLexer::new(spec("HTML"))));
        h.highlight_all(&mut d);
        assert_eq!(styles_of(&d, 2)[0], style::KEYWORD);
        assert_eq!(styles_of(&d, 5)[1], style::KEYWORD);
        assert_eq!(styles_of(&d, 7)[0], style::OPERATOR);
        assert!(!styles_of(&d, 0).contains(&style::KEYWORD));
        // The state the walk left on each line is the one it read back, so a
        // second pass over the same file changes nothing.
        let states: Vec<u8> = (0..d.len_lines()).map(|line| d.lex_state(line)).collect();
        h.highlight_all(&mut d);
        let again: Vec<u8> = (0..d.len_lines()).map(|line| d.lex_state(line)).collect();
        assert_eq!(states, again);
    }

    #[test]
    fn an_error_list_colours_each_line_by_the_tool_that_wrote_it() {
        // The whole document path, and no shell in it: the language reaches the
        // scanner through `ConfigLexer`, so opening a `.err` file is enough.
        let mut d = doc(
            "a.c:1:2: error: x\nfoo.obj : error LNK2019: unresolved\n--- a/x\n\
             +added\n-removed\njust prose\n",
        );
        let mut h = Highlighter::new(Box::new(ConfigLexer::new(spec("ErrorList"))));
        h.highlight_all(&mut d);
        assert_eq!(styles_of(&d, 0)[0], style::ERROR_GCC);
        assert_eq!(styles_of(&d, 1)[0], style::ERROR_MS);
        // A diff header has no row of its own in Notepad++'s table.
        assert_eq!(styles_of(&d, 2)[0], style::DEFAULT);
        assert_eq!(styles_of(&d, 3)[0], style::ERROR_DIFF_ADDITION);
        assert_eq!(styles_of(&d, 4)[0], style::ERROR_DIFF_DELETION);
        assert_eq!(styles_of(&d, 5)[0], style::DEFAULT);
        // No line opens anything the next one finishes, so the walk never
        // carries a state.
        for line in 0..d.len_lines() {
            assert_eq!(d.lex_state(line), LexState::Normal.to_u8(), "line {line}");
        }
    }

    #[test]
    fn an_edit_inside_a_script_leaves_the_lines_below_alone() {
        let mut d = doc("<script>\nvar a = 1;\nvar b = 2;\n</script>\n");
        let mut h = Highlighter::new(Box::new(ConfigLexer::new(spec("HTML"))));
        h.highlight_all(&mut d);
        let inside = LexState::Embedded { region: 0, inner: 0 }.to_u8();
        assert_eq!(d.lex_state(1), inside);
        assert_eq!(d.lex_state(2), inside);
        // Line 3 starts inside the script -- the closer stands on it -- and
        // line 4, past the closer, is the page's again.
        assert_eq!(d.lex_state(3), inside);
        assert_eq!(d.lex_state(4), LexState::Normal.to_u8());
        // Break a word on line 1. The line is re-lexed, and the walk stops
        // because line 2 already starts in the state the edit leaves behind.
        d.insert(12, "x");
        h.highlight_from(&mut d, 1);
        assert_eq!(styles_of(&d, 2)[0], style::KEYWORD);
        assert_eq!(d.lex_state(1), inside);
    }

    #[test]
    fn state_survives_line_insertion() {
        let mut d = doc("/*\n*/\nlet a = 1;\n");
        let mut h = highlighter();
        h.highlight_all(&mut d);
        // Insert a line inside the comment.
        d.insert(3, "still comment\n");
        h.highlight_from(&mut d, 1);
        assert_eq!(styles_of(&d, 1)[0], style::COMMENT);
        assert_eq!(styles_of(&d, 3)[0], style::KEYWORD);
    }
}
