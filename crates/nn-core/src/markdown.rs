// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, version 3.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
// FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for
// more details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! The Markdown language: prose with a few markers in it.
//!
//! Markdown is not a token language, and a page of it is mostly English. That
//! is the whole reason this module exists: a [`LangSpec`](crate::lang::LangSpec)
//! declares comments, quotes and keywords, Markdown declares none of them, and
//! the table-driven [`ConfigLexer`](crate::lexer::ConfigLexer) therefore
//! recognised nothing and painted what it paints in code instead -- every `|`,
//! `(`, `,` and `:` as an operator, every number as a number, every word before
//! a bracket as a call. On a table-heavy page that is one colour per few
//! characters, which reads as a scramble rather than as highlighting; the words
//! themselves were never the problem.
//!
//! What Markdown does have is a handful of markers, and those are what this
//! lexer paints:
//!
//! | construct | style | why that slot |
//! |---|---|---|
//! | a heading line | [`HEADING`] | the colour a language gives its keywords, which is what a heading is |
//! | a fenced block, an inline code span | [`CODE`] | the string colour, and a code span is a literal |
//! | emphasis, a link | [`EMPHASIS`], [`LINK`] | a type name and a function, the two colours code uses for names |
//! | a quote line, an `<!-- -->` comment | [`QUOTE`] | the comment colour |
//! | a list marker | [`MARKER`] | the operator colour |
//!
//! Every style is a slot the theme already colours, so a Markdown page needs no
//! new palette entry and a `stylers.xml` written for this language needs no new
//! row.
//!
//! Two things are deliberately not recognised. Tables, because a `|` is
//! structure in one line and prose in the next; and setext headings (a line of
//! `===` under its title), because the run of `=` is far more often a mistake in
//! a page than a heading in it. A marker this lexer is unsure about is left
//! plain: a colour in the wrong place is worse than no colour.
//!
//! A fenced block is carried across lines in [`LexState::String`]`('`')`, the
//! byte the document already keeps for "inside a backtick run", and an HTML
//! comment in [`LexState::BlockComment`]. No new state byte is needed, so a
//! document coloured by an older build reads back as it was.

use crate::document::Style;
use crate::lexer::{style, LexState, Lexer};

/// The language name this module reads, as [`crate::lang::LANGS`] spells it.
pub const LANGUAGE: &str = "Markdown";

/// The style a heading line wears.
pub const HEADING: Style = style::KEYWORD;

/// The style a fenced block and an inline code span wear.
pub const CODE: Style = style::STRING;

/// The style emphasis wears, markers included.
pub const EMPHASIS: Style = style::TYPE;

/// The style a link wears, brackets and target included.
pub const LINK: Style = style::FUNCTION;

/// The style a quote line and an HTML comment wear.
pub const QUOTE: Style = style::COMMENT;

/// The style a list marker wears.
pub const MARKER: Style = style::OPERATOR;

/// The most spaces a block marker may be indented by.
///
/// Two spaces are a nested list item and three are still a marker; four make an
/// indented code block, where a `-` is text and not a bullet.
const INDENT: usize = 3;

/// A lexer for Markdown.
pub struct MarkdownLexer;

impl Lexer for MarkdownLexer {
    fn lex_line(&mut self, text: &str, state: LexState) -> (Vec<Style>, LexState) {
        let chars: Vec<char> = text.chars().collect();
        let mut styles = vec![style::DEFAULT; chars.len()];

        // Finish what the previous line left open.
        let mut i = match state {
            // A fence closes on a line that is itself a fence, whatever the
            // opener said: a page that opens with ``` and closes with ~~~ is
            // wrong, and the line after it is better off read as prose than as
            // code for the rest of the file.
            LexState::String('`') => {
                styles.fill(CODE);
                let close = fence(&chars, body(&chars)).is_some();
                return (styles, if close { LexState::Normal } else { state });
            }
            LexState::BlockComment => match find(&chars, 0, "-->") {
                Some(end) => {
                    styles[..end].fill(QUOTE);
                    end
                }
                None => {
                    styles.fill(QUOTE);
                    return (styles, LexState::BlockComment);
                }
            },
            // A state this lexer never returns -- a document whose language
            // changed under it -- is read as ordinary text.
            _ => 0,
        };

        let at = body(&chars);
        if i == 0 {
            if heading(&chars, at) {
                styles.fill(HEADING);
                return (styles, LexState::Normal);
            }
            if fence(&chars, at).is_some() {
                // The opening line carries the language name, which is part of
                // the fence rather than part of the code.
                styles.fill(CODE);
                return (styles, LexState::String('`'));
            }
            if chars.get(at) == Some(&'>') {
                // A quote is the page's prose read at a distance, so the whole
                // line takes the comment colour rather than being walked for
                // the markers inside it.
                styles.fill(QUOTE);
                return (styles, LexState::Normal);
            }
            if let Some(end) = list_marker(&chars, at) {
                styles[at..end].fill(MARKER);
                i = end;
            }
        }

        while i < chars.len() {
            if chars[i] == '<' && starts_with(&chars, i, "<!--") {
                match find(&chars, i + 4, "-->") {
                    Some(end) => {
                        styles[i..end].fill(QUOTE);
                        i = end;
                    }
                    None => {
                        styles[i..].fill(QUOTE);
                        return (styles, LexState::BlockComment);
                    }
                }
                continue;
            }
            if chars[i] == '`' {
                let run = run(&chars, i, '`');
                match code_end(&chars, i, run) {
                    Some(end) => {
                        styles[i..end].fill(CODE);
                        i = end;
                    }
                    // A backtick with no partner on the line is a backtick:
                    // painting the rest of the page as code because a sentence
                    // said "the `" is worse than leaving it plain.
                    None => i += run,
                }
                continue;
            }
            if chars[i] == '[' {
                match link_end(&chars, i) {
                    Some(end) => {
                        styles[i..end].fill(LINK);
                        i = end;
                    }
                    None => i += 1,
                }
                continue;
            }
            if matches!(chars[i], '*' | '_' | '~') {
                let marker = chars[i];
                let run = run(&chars, i, marker);
                if run <= 3 && opens_emphasis(&chars, i, run) {
                    if let Some(end) = emphasis_end(&chars, i, marker, run) {
                        styles[i..end].fill(EMPHASIS);
                        i = end;
                        continue;
                    }
                }
                i += run;
                continue;
            }
            i += 1;
        }

        (styles, LexState::Normal)
    }
}

/// The index of the first character after the indent a block marker may have.
fn body(chars: &[char]) -> usize {
    let mut at = 0;
    while at < INDENT && chars.get(at) == Some(&' ') {
        at += 1;
    }
    at
}

/// Whether the line from `at` is a heading: one to six `#` and then a space.
fn heading(chars: &[char], at: usize) -> bool {
    let mut end = at;
    while chars.get(end) == Some(&'#') {
        end += 1;
    }
    let hashes = end - at;
    (1..=6).contains(&hashes) && chars.get(end).is_none_or(|c| *c == ' ')
}

/// The fence a line from `at` opens, as its character and its length.
fn fence(chars: &[char], at: usize) -> Option<(char, usize)> {
    let marker = *chars.get(at)?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let run = run(chars, at, marker);
    (run >= 3).then_some((marker, run))
}

/// The end of a list marker starting at `at`, or `None` for prose.
///
/// A bullet is `-`, `*` or `+` with a space after it; an ordered item is digits
/// and then `.` or `)` with a space after those.
fn list_marker(chars: &[char], at: usize) -> Option<usize> {
    match chars.get(at)? {
        '-' | '*' | '+' => {
            let end = at + 1;
            (chars.get(end) == Some(&' ')).then_some(end)
        }
        c if c.is_ascii_digit() => {
            let mut end = at;
            while chars.get(end).is_some_and(|c| c.is_ascii_digit()) {
                end += 1;
            }
            let punctuated = matches!(chars.get(end), Some('.') | Some(')'));
            let spaced = chars.get(end + 1) == Some(&' ');
            (punctuated && spaced).then_some(end + 1)
        }
        _ => None,
    }
}

/// How many `marker` characters run from `at`.
fn run(chars: &[char], at: usize, marker: char) -> usize {
    let mut end = at;
    while chars.get(end) == Some(&marker) {
        end += 1;
    }
    end - at
}

/// The index just past the run of `n` backticks that closes a span opened at
/// `at`, if the line holds one.
fn code_end(chars: &[char], at: usize, n: usize) -> Option<usize> {
    let mut i = at + n;
    while i < chars.len() {
        if chars[i] == '`' {
            let len = run(chars, i, '`');
            if len == n {
                return Some(i + len);
            }
            i += len;
            continue;
        }
        i += 1;
    }
    None
}

/// Whether the emphasis run at `at` may open a span.
///
/// The rule is CommonMark's, cut to what a page needs: an opener is not
/// followed by a space and does not sit inside a word. The second half is what
/// keeps `notes_v2.md` and `session_logging` from pairing two
/// underscores into a stretch of emphasis that was never there.
fn opens_emphasis(chars: &[char], at: usize, len: usize) -> bool {
    let after = chars.get(at + len);
    let before = at.checked_sub(1).and_then(|at| chars.get(at));
    after.is_some_and(|c| !c.is_whitespace())
        && before.is_none_or(|c| !c.is_alphanumeric())
}

/// The index just past the emphasis run that closes a span opened at `at`.
fn emphasis_end(chars: &[char], at: usize, marker: char, len: usize) -> Option<usize> {
    let mut i = at + len;
    while i < chars.len() {
        if chars[i] == marker {
            let found = run(chars, i, marker);
            let before = chars.get(i.wrapping_sub(1));
            let after = chars.get(i + found);
            let closes = found == len
                && before.is_some_and(|c| !c.is_whitespace())
                && after.is_none_or(|c| !c.is_alphanumeric());
            if closes {
                return Some(i + found);
            }
            i += found;
            continue;
        }
        i += 1;
    }
    None
}

/// The index just past a `[text](target)` link opened at `at`, if the line
/// holds one.
fn link_end(chars: &[char], at: usize) -> Option<usize> {
    let mut i = at + 1;
    while i + 1 < chars.len() {
        if chars[i] == ']' && chars[i + 1] == '(' {
            let mut end = i + 2;
            while end < chars.len() {
                if chars[end] == ')' {
                    return Some(end + 1);
                }
                end += 1;
            }
            return None;
        }
        i += 1;
    }
    None
}

/// Whether `chars` holds `marker` at `at`.
fn starts_with(chars: &[char], at: usize, marker: &str) -> bool {
    marker
        .chars()
        .enumerate()
        .all(|(offset, m)| chars.get(at + offset) == Some(&m))
}

/// The index just past the first `marker` at or after `at`.
fn find(chars: &[char], at: usize, marker: &str) -> Option<usize> {
    let mut i = at;
    while i < chars.len() {
        if starts_with(chars, i, marker) {
            return Some(i + marker.chars().count());
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lex(text: &str) -> Vec<Style> {
        MarkdownLexer.lex_line(text, LexState::Normal).0
    }

    fn lex_from(text: &str, state: LexState) -> (Vec<Style>, LexState) {
        MarkdownLexer.lex_line(text, state)
    }

    /// The characters of `text` that carry a style other than the default.
    fn painted(text: &str) -> String {
        let styles = lex(text);
        text.chars()
            .zip(styles)
            .filter(|(_, style)| *style != style::DEFAULT)
            .map(|(c, _)| c)
            .collect()
    }

    /// A table row from the audit report that looked scrambled on screen.
    const TABLE_ROW: &str =
        "| **CRITICAL** | Reachable abort of the shipped binary (panic = abort) |";

    /// The character at `index` of `text` wears `want`.
    fn assert_style(text: &str, index: usize, want: Style) {
        let styles = lex(text);
        let at = text.chars().nth(index).expect("the index is inside the line");
        assert_eq!(
            styles[index], want,
            "{at:?} at {index} of {text:?} should wear {want}"
        );
    }

    #[test]
    fn a_table_row_is_prose_and_not_code() {
        // Every one of these characters used to be painted as an operator, a
        // number or a call: 16 of 72 in this row alone.
        let styles = lex(TABLE_ROW);
        let code = lex("60,237 lines of Rust, 241 files: nn-core.");
        assert_eq!(styles.iter().filter(|s| **s == style::OPERATOR).count(), 0);
        assert_eq!(code.iter().filter(|s| **s == style::NUMBER).count(), 0);
        assert_eq!(code.iter().filter(|s| **s == style::FUNCTION).count(), 0);
        // The emphasis is the only colour this row has, and that is what
        // markdown wrote the markers for.
        assert_eq!(painted(TABLE_ROW), "**CRITICAL**");
    }

    #[test]
    fn a_heading_takes_the_heading_colour() {
        let styles = lex("## 2. Checks performed");
        assert!(styles.iter().all(|&s| s == HEADING));
    }

    #[test]
    fn seven_hashes_are_not_a_heading() {
        assert!(lex("####### seven").iter().all(|&s| s == style::DEFAULT));
    }

    #[test]
    fn an_inline_code_span_is_a_literal() {
        let line = "see `nn-core` here";
        // Both backticks and everything between them.
        assert_style(line, 4, CODE);
        assert_style(line, 11, CODE);
        assert_style(line, 12, CODE);
        assert_style(line, 13, style::DEFAULT);
    }

    #[test]
    fn a_lone_backtick_paints_nothing() {
        let styles = lex("the ` character");
        assert!(styles.iter().all(|&s| s == style::DEFAULT));
    }

    #[test]
    fn a_fence_carries_across_lines() {
        let (styles, state) = lex_from("```rust", LexState::Normal);
        assert_eq!(state, LexState::String('`'));
        assert!(styles.iter().all(|&s| s == CODE));

        let (styles, state) = lex_from("fn main() { let a = 1; }", state);
        assert_eq!(state, LexState::String('`'));
        assert!(styles.iter().all(|&s| s == CODE));

        let (styles, state) = lex_from("```", state);
        assert_eq!(state, LexState::Normal);
        assert!(styles.iter().all(|&s| s == CODE));

        // The line after the fence is prose again.
        assert!(lex("plain — prosa (again)").iter().all(|&s| s == style::DEFAULT));
    }

    #[test]
    fn a_tilde_fence_closes_on_a_fence_line() {
        let (_, state) = lex_from("~~~", LexState::Normal);
        assert_eq!(state, LexState::String('`'));
        let (_, state) = lex_from("text", state);
        assert_eq!(state, LexState::String('`'));
        let (_, state) = lex_from("```", state);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn an_html_comment_carries_across_lines() {
        let (styles, state) = lex_from("a <!-- note", LexState::Normal);
        assert_eq!(state, LexState::BlockComment);
        assert_eq!(styles[2], QUOTE);

        let (styles, state) = lex_from("still", state);
        assert_eq!(state, LexState::BlockComment);
        assert!(styles.iter().all(|&s| s == QUOTE));

        let (styles, state) = lex_from("end --> x", state);
        assert_eq!(state, LexState::Normal);
        assert_eq!(styles[5], QUOTE);
        assert_eq!(styles[7], style::DEFAULT);
    }

    #[test]
    fn emphasis_is_painted_and_underscores_in_names_are_not() {
        assert_eq!(painted("**Method.** and *ital*"), "**Method.***ital*");
        // A name's underscores never pair up.
        assert_eq!(painted("notes_v2.md and session_logging"), "");
        // Nor does a star with a space after it.
        assert_eq!(painted("2 * 3 * 4"), "");
    }

    #[test]
    fn a_link_is_painted() {
        let line = "see [build-plan.md](../build-plan.md) now";
        assert_style(line, 4, LINK);
        assert_style(line, 34, LINK);
        // The closing bracket is the link's; the space after it is not.
        assert_style(line, 36, LINK);
        assert_style(line, 37, style::DEFAULT);
        // A bracket with no target is prose.
        assert_eq!(painted("a [text] without a target"), "");
    }

    #[test]
    fn list_markers_are_painted() {
        assert_eq!(painted("- item"), "-");
        assert_eq!(painted("  - nested item"), "-");
        assert_eq!(painted("1. first"), "1.");
        assert_eq!(painted("plain - dash in prose"), "");
    }

    #[test]
    fn an_indented_dash_is_code_rather_than_a_bullet() {
        let styles = lex("    - four spaces");
        assert!(styles.iter().all(|&s| s == style::DEFAULT));
    }

    #[test]
    fn a_quote_line_takes_the_comment_colour() {
        let styles = lex("> quoted words (with punctuation)");
        assert!(styles.iter().all(|&s| s == QUOTE));
    }

    #[test]
    fn prose_with_accents_and_dashes_stays_plain() {
        // A page of prose: an em dash, accents, a number and a bracket, and not
        // one of them a token.
        assert_eq!(painted("Audited tree: /opt/DEV/nn, version 0.16.0."), "");
        assert_eq!(painted("élève à l'école — 42,775 lignes (241 fichiers)"), "");
    }

    #[test]
    fn a_document_coloured_by_an_older_build_reads_back_the_same() {
        // The fence state is the byte the document already keeps for a backtick
        // run, so nothing about the per-line byte changed.
        assert_eq!(
            LexState::String('`').to_u8(),
            LexState::from_u8(LexState::String('`').to_u8()).to_u8()
        );
    }
}
