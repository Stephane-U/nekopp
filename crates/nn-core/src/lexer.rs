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

//! Syntax highlighting.
//!
//! A lexer turns one line of text into one style byte per character. It is
//! stateful because constructs span lines: a block comment opened on line 3 is
//! still a comment on line 400. The state is carried in and out of `lex_line`,
//! which is what lets the highlighter resume from any line without re-reading
//! the file from the top.
//!
//! The lexer is deliberately not a parser. It does not build a tree, resolve
//! types, or understand scope. It recognises the handful of token classes that
//! carry colour, which is all highlighting needs and all it can afford at
//! keystroke latency.
//!
//! A file is not always one language. [`ConfigLexer`] reads the table in
//! [`crate::embedded`] and hands a `<script>` body, a `<style>` body and a
//! `<?php` block to the language written there, so a page's JavaScript is
//! coloured as JavaScript rather than as the text around it.

use crate::document::Style;
use crate::embedded::{self, Embedding, Region, Shape};
use crate::lang::Apostrophe;

/// The style indices the default theme knows how to colour.
pub mod style {
    use crate::document::Style;

    /// Unstyled text.
    pub const DEFAULT: Style = 0;
    /// Language keywords: `fn`, `if`, `return`.
    pub const KEYWORD: Style = 1;
    /// Built-in type names: `u32`, `String`, `Vec`.
    pub const TYPE: Style = 2;
    /// String and character literals.
    pub const STRING: Style = 3;
    /// Line and block comments.
    pub const COMMENT: Style = 4;
    /// Numeric literals.
    pub const NUMBER: Style = 5;
    /// An identifier immediately followed by `(`.
    pub const FUNCTION: Style = 6;
    /// Punctuation and operators.
    pub const OPERATOR: Style = 7;
    /// A preprocessor directive.
    pub const PREPROCESSOR: Style = 8;

    /// The first of the eight keyword groups a user-defined language can
    /// declare. The groups are separate styles rather than one, because
    /// Notepad++ colours them separately and a language that uses two groups
    /// for two kinds of word relies on the difference.
    pub const UDL_KEYWORD1: Style = 16;
    pub const UDL_KEYWORD2: Style = 17;
    pub const UDL_KEYWORD3: Style = 18;
    pub const UDL_KEYWORD4: Style = 19;
    pub const UDL_KEYWORD5: Style = 20;
    pub const UDL_KEYWORD6: Style = 21;
    pub const UDL_KEYWORD7: Style = 22;
    pub const UDL_KEYWORD8: Style = 23;

    /// The first of the eight delimiter pairs a user-defined language can
    /// declare. Separate styles for the same reason as the keyword groups.
    pub const UDL_DELIMITER1: Style = 24;
    pub const UDL_DELIMITER2: Style = 25;
    pub const UDL_DELIMITER3: Style = 26;
    pub const UDL_DELIMITER4: Style = 27;
    pub const UDL_DELIMITER5: Style = 28;
    pub const UDL_DELIMITER6: Style = 29;
    pub const UDL_DELIMITER7: Style = 30;
    pub const UDL_DELIMITER8: Style = 31;

    /// The first of the seven styles an error list paints.
    ///
    /// A compiler's output is not a token language: one line is one tool's
    /// message, so these are one style per tool rather than per token class,
    /// and the seven names are Notepad++'s own. [`crate::errorlist`] is what
    /// decides which of them a line wears.
    pub const ERROR_PYTHON: Style = 32;
    pub const ERROR_GCC: Style = 33;
    pub const ERROR_MS: Style = 34;
    pub const ERROR_CTAG: Style = 35;
    pub const ERROR_DIFF_CHANGED: Style = 36;
    pub const ERROR_DIFF_ADDITION: Style = 37;
    pub const ERROR_DIFF_DELETION: Style = 38;

    /// One past the highest style index any lexer emits.
    ///
    /// The blocks above leave 9 to 15 and 39 free: the escape-sequence
    /// language needs a table of its own rather than one style each, so room is
    /// kept for it. MS-DOS Style needs no room of that sort -- it paints two
    /// styles and the second is Scintilla's own number, 1 -- which is
    /// [`crate::nfo::DOS`].
    pub const COUNT: usize = 40;
}

/// What the lexer was in the middle of when the previous line ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LexState {
    /// Ordinary code.
    #[default]
    Normal,
    /// Inside a `/* ... */` block.
    BlockComment,
    /// Inside a string opened with the given quote character.
    String(char),
    /// Inside a line comment that carries onto this line, because the line
    /// before it ended with the language's continue string.
    UdlLineComment,
    /// Inside construct `n` of a user-defined language.
    ///
    /// A user-defined language can open any of a dozen constructs -- two block
    /// comments and eight delimiter pairs -- and the state has to say which one
    /// is open, because the close marker differs. `String(char)` cannot: two
    /// delimiters can share an opening character and differ in their close.
    Udl(u8),
    /// Inside a stretch of the file that a second language owns.
    ///
    /// `region` is which of the language's regions, in the order
    /// [`crate::embedded::Embedding::regions`] lists them, and `inner` is what
    /// that sub-language was in the middle of. Two numbers in one variant
    /// rather than a state inside a state, because a document keeps one byte
    /// per line and that byte has to hold both.
    Embedded {
        /// Which region of the language, from zero.
        region: u8,
        /// What the sub-language is in the middle of, one of the `SUB_` codes.
        inner: u8,
    },
}

/// The first byte a [`LexState::Embedded`] can take.
///
/// A user-defined language's constructs stop at 15 and a carried line comment
/// is 200, so 64 leaves room for eight regions of sixteen inner states without
/// colliding with either -- which is what lets a document that was coloured by
/// an older version read back exactly as it was.
const EMBEDDED_BASE: u8 = 64;

/// The sub-language is back in code.
const SUB_NORMAL: u8 = 0;
/// The sub-language is inside a `/* ... */` block.
const SUB_BLOCK: u8 = 1;
/// The sub-language is inside a string opened with `"`.
const SUB_DOUBLE: u8 = 2;
/// The sub-language is inside a string opened with `'`.
const SUB_SINGLE: u8 = 3;
/// The sub-language is inside a string opened with a backtick, which only
/// JavaScript and its relatives have.
const SUB_TEMPLATE: u8 = 4;
/// The region's opening tag has not reached its `>` yet, so the text up to that
/// `>` is still the outer language's: `<script` on one line and
/// `type="module">` on the next.
const SUB_OPEN_TAG: u8 = 5;

impl LexState {
    /// Encodes the state as the byte stored per line in the document.
    pub const fn to_u8(self) -> u8 {
        match self {
            LexState::Normal => 0,
            LexState::BlockComment => 1,
            LexState::String('"') => 2,
            LexState::String('\'') => 3,
            // A backtick has a byte of its own, past the user-defined constructs.
            // It used to fall through to `2`, so a JavaScript template literal that
            // ran past the end of a line came back as a `"` string and the rest of
            // the template was coloured as ordinary code until a `"` appeared.
            LexState::String('`') => 16,
            LexState::String(_) => 2,
            // Constructs are numbered from zero and there are at most a dozen,
            // so the byte has room for all of them; the carried line comment
            // is put past them so the two cannot be confused.
            LexState::Udl(n) => 4u8.saturating_add(n),
            LexState::UdlLineComment => 200,
            // A region in the high four bits and the sub-language's state in
            // the low ones: one byte, and every one of them under 200.
            LexState::Embedded { region, inner } => {
                EMBEDDED_BASE + ((region & 0x07) << 4 | (inner & 0x0F))
            }
        }
    }

    /// Decodes a byte written by [`LexState::to_u8`].
    pub const fn from_u8(byte: u8) -> Self {
        match byte {
            1 => LexState::BlockComment,
            2 => LexState::String('"'),
            3 => LexState::String('\''),
            16 => LexState::String('`'),
            200 => LexState::UdlLineComment,
            byte if byte >= EMBEDDED_BASE && byte < EMBEDDED_BASE + 128 => LexState::Embedded {
                region: (byte - EMBEDDED_BASE) >> 4,
                inner: (byte - EMBEDDED_BASE) & 0x0F,
            },
            // A construct number stops at twelve, so anything past it was
            // written by nothing this build knows and reads as ordinary code.
            byte if byte >= 4 && byte < 16 => LexState::Udl(byte - 4),
            _ => LexState::Normal,
        }
    }

    /// The state of a line that is inside `region`, with the sub-language in
    /// the middle of `inner`.
    const fn inside(region: usize, inner: u8) -> Self {
        LexState::Embedded {
            region: (region & 0x07) as u8,
            inner,
        }
    }
}

/// A line-at-a-time tokeniser.
pub trait Lexer {
    /// Styles `text`, continuing from `state`, and reports the state at the end.
    fn lex_line(&mut self, text: &str, state: LexState) -> (Vec<Style>, LexState);
}

/// A lexer that highlights nothing.
///
/// Notepad++'s Language menu offers "Plain Text", and it means exactly this:
/// every character in the default style. It is a lexer rather than a special
/// case in the highlighter so that switching to it costs the same as switching
/// to any other language, and so that a document that was highlighted before
/// loses its colours on the next pass rather than keeping stale ones.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlainLexer;

impl Lexer for PlainLexer {
    fn lex_line(&mut self, text: &str, _state: LexState) -> (Vec<Style>, LexState) {
        (vec![style::DEFAULT; text.chars().count()], LexState::Normal)
    }
}

/// A lexer for the C family: Rust, C, C++, Java, JavaScript, Go, C#.
///
/// Also handles Python and shell well enough to be useful, since their comments
/// and strings follow the same rules.
#[derive(Debug, Default, Clone, Copy)]
pub struct CLikeLexer;

impl Lexer for CLikeLexer {
    fn lex_line(&mut self, text: &str, state: LexState) -> (Vec<Style>, LexState) {
        let chars: Vec<char> = text.chars().collect();
        let mut styles = vec![style::DEFAULT; chars.len()];
        let mut i = 0;

        // Finish whatever the previous line left open.
        match state {
            LexState::BlockComment => match find_block_end(&chars, 0) {
                Some(end) => {
                    styles[..end].fill(style::COMMENT);
                    i = end;
                }
                None => {
                    styles.fill(style::COMMENT);
                    return (styles, LexState::BlockComment);
                }
            },
            LexState::String(quote) => match find_string_end(&chars, 0, quote) {
                Some(end) => {
                    styles[..end].fill(style::STRING);
                    i = end;
                }
                None => {
                    styles.fill(style::STRING);
                    return (styles, LexState::String(quote));
                }
            },
            // A user-defined language's construct is not this lexer's to
            // finish; treat it as ordinary text rather than guessing.
            LexState::Normal
            | LexState::Udl(_)
            | LexState::UdlLineComment
            | LexState::Embedded { .. } => {}
        }

        while i < chars.len() {
            let c = chars[i];
            match c {
                '/' if chars.get(i + 1) == Some(&'/') => {
                    styles[i..].fill(style::COMMENT);
                    return (styles, LexState::Normal);
                }
                '/' if chars.get(i + 1) == Some(&'*') => match find_block_end(&chars, i) {
                    Some(end) => {
                        styles[i..end].fill(style::COMMENT);
                        i = end;
                    }
                    None => {
                        styles[i..].fill(style::COMMENT);
                        return (styles, LexState::BlockComment);
                    }
                },
                '"' => match find_string_end(&chars, i, '"') {
                    Some(end) => {
                        styles[i..end].fill(style::STRING);
                        i = end;
                    }
                    None => {
                        styles[i..].fill(style::STRING);
                        return (styles, LexState::String('"'));
                    }
                },
                '\'' => {
                    // A character literal closes within a few characters. If it
                    // does not, this is a lifetime or a lone quote, not a string.
                    match find_char_literal_end(&chars, i) {
                        Some(end) => {
                            styles[i..end].fill(style::STRING);
                            i = end;
                        }
                        None => {
                            styles[i] = style::OPERATOR;
                            i += 1;
                        }
                    }
                }
                '#' if chars[..i].iter().all(|c| c.is_whitespace()) => {
                    styles[i..].fill(style::PREPROCESSOR);
                    return (styles, LexState::Normal);
                }
                c if c.is_ascii_digit() => {
                    let j = number_end(&chars, i);
                    styles[i..j].fill(style::NUMBER);
                    i = j;
                }
                c if c.is_alphabetic() || c == '_' => {
                    let mut j = i;
                    while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                        j += 1;
                    }
                    let word: String = chars[i..j].iter().collect();
                    let call = declares_a_function(&chars, i) || is_called(&chars, j);
                    let style = classify(&word, call);
                    styles[i..j].fill(style);
                    i = j;
                }
                c if is_operator(c) => {
                    styles[i] = style::OPERATOR;
                    i += 1;
                }
                _ => i += 1,
            }
        }

        (styles, LexState::Normal)
    }
}

/// A lexer driven by a [`LangSpec`](crate::lang::LangSpec).
///
/// Ninety-odd languages differ in four things a line-at-a-time tokeniser can
/// see: their comment markers, their quote characters, how an apostrophe ends,
/// and their keyword list. Writing ninety lexers would produce ninety files that
/// differ only in their tables, so the tables live in `lang` and this one lexer
/// reads them.
///
/// The order of the checks is the whole design:
///
/// 1. A block-comment opener is tested before a line-comment marker, because
///    several languages make one a prefix of the other. Lua's `--[[` must win
///    over `--`, Nim's `#[` over `#`, CoffeeScript's `###` over `#`, Matlab's
///    `%{` over `%`. Testing the line marker first would swallow the block
///    opener and colour the rest of the file as a comment.
/// 2. Quotes are tested after comments, so a `"` inside a comment stays a
///    comment and a `//` inside a string stays a string.
/// 3. An apostrophe is only a string where the language says so, and only
///    while it still closes on the line. `&'a str` is a lifetime, `x'` is an
///    identifier and `don't` is prose; colouring any of them as the start of a
///    string would carry that string into every line below.
/// 4. Numbers before identifiers, so `0x1f` is one number rather than a number
///    and a word.
///
/// What it cannot do is context. `*` is a comment in SAS only at the start of a
/// statement, and an apostrophe in HTML prose is not an attribute quote; those
/// languages declare no marker rather than a wrong one.
///
/// A fifth thing it reads is [`crate::embedded`]: a language can hand a stretch
/// of the file to another one, and this lexer walks the line as a sequence of
/// stretches -- the outer language up to an opener, the sub-language until its
/// closer, the outer language again. Nothing else in the editor has to know.
pub struct ConfigLexer {
    /// The language this lexer was made for.
    spec: &'static crate::lang::LangSpec,
    /// What this language hands to another, if anything.
    embedding: Option<&'static Embedding>,
    /// The language that paints everything outside the regions. The same as
    /// `spec` for a page, and HTML for a PHP file, whose prose is markup.
    outside: &'static crate::lang::LangSpec,
    /// Whether this is the error list, whose lines are messages rather than
    /// tokens. A field rather than a name compared on every line.
    error_list: bool,
    /// Whether this is MS-DOS Style, whose lines are a drawing and a sentence
    /// rather than tokens. A field for the same reason.
    ms_dos: bool,
    /// Whether this is Markdown, whose prose declares no token class at all and
    /// is therefore not read by the table below: [`crate::markdown`] is the
    /// lexer, and it says there why a page of English needs one of its own.
    markdown: bool,
    /// Whether this language declares nothing for the walk below to recognise.
    ///
    /// No keyword, no line comment and no quote is a language of text: a diff,
    /// a hex record, a page of prose. Its punctuation is part of the text and
    /// not a token class, so painting `|`, `(` and `,` in the operator colour
    /// and the digits between them in the number colour is one colour per few
    /// characters -- which is what shipped for Markdown in 0.16.0, where one
    /// table row of a report wore sixteen colours on seventy-two characters.
    /// Such a language is read as prose: its block markers, if it declares
    /// any, and nothing else.
    prose: bool,
    /// The words the user added to this language, if any.
    ///
    /// One `Arc` shared with the layer read at startup, not a copy of the
    /// compiled table: the table is matched where it already was, and this is
    /// the handful of words beside it. Taken once, here, because that is where
    /// the language is chosen -- a set rebuilt on every line or every document
    /// would be the same answer paid for again and again.
    words: std::sync::Arc<[String]>,
}

impl ConfigLexer {
    /// A lexer for `spec`.
    pub fn new(spec: &'static crate::lang::LangSpec) -> Self {
        match embedded::embedding(spec.name) {
            Some(embedding) => Self {
                spec,
                embedding: Some(embedding),
                outside: embedded::language(embedding.outside).unwrap_or(spec),
                error_list: false,
                ms_dos: false,
                markdown: false,
                prose: declares_nothing(spec),
                words: crate::lang::user_words(spec),
            },
            None => Self::plain(spec),
        }
    }

    /// A lexer for `spec` that reads no sub-language.
    ///
    /// A region is lexed by the language it names and this is what builds that
    /// lexer, so a language that names itself -- PHP inside a PHP file -- reads
    /// its own text instead of opening the region again and again. Nesting
    /// stops one level down by construction rather than by a depth counter.
    fn plain(spec: &'static crate::lang::LangSpec) -> Self {
        Self {
            spec,
            embedding: None,
            outside: spec,
            error_list: spec.name == crate::errorlist::LANGUAGE,
            ms_dos: spec.name == crate::nfo::LANGUAGE,
            markdown: spec.name == crate::markdown::LANGUAGE,
            prose: declares_nothing(spec),
            words: crate::lang::user_words(spec),
        }
    }

    /// Whether `word` is drawn as a keyword here.
    ///
    /// The compiled table's words, then the user's, matched the way the
    /// language matches them: case is the table's business, so a user word in
    /// a language that folds case folds with it.
    fn is_keyword(&self, word: &str) -> bool {
        if self.spec.is_keyword(word) {
            return true;
        }
        if self.words.is_empty() {
            return false;
        }
        if self.spec.fold_case {
            self.words.iter().any(|one| one.eq_ignore_ascii_case(word))
        } else {
            self.words.iter().any(|one| one == word)
        }
    }

    /// What this language hands to another, if anything.
    pub fn embedding(&self) -> Option<&'static Embedding> {
        self.embedding
    }

    /// The lexer for the outside of the file.
    ///
    /// Always plain: what is outside a region is the language this lexer
    /// already is, and a page's own tags must not be searched for openers a
    /// second time.
    fn outside_lexer(&self) -> Self {
        Self::plain(self.outside)
    }

    /// The lexer for the inside of `region`.
    fn region_lexer(&self, region: &Region) -> Self {
        Self::plain(embedded::language(region.language).unwrap_or(self.outside))
    }

    /// Whether `marker` occurs at `at`.
    fn starts_with(&self, chars: &[char], at: usize, marker: &str) -> bool {
        marker
            .chars()
            .enumerate()
            .all(|(offset, m)| chars.get(at + offset) == Some(&m))
    }

    /// Whether a line comment starts at `at`.
    fn line_comment_at(&self, chars: &[char], at: usize) -> bool {
        self.spec
            .line
            .iter()
            .any(|marker| self.starts_with(chars, at, marker))
    }

    /// The index just past the literal opened by `quote` at `at`.
    ///
    /// `None` means the literal does not end on this line, which is a string
    /// carried into the next one for `"` and for an apostrophe the language
    /// lets run on.
    fn literal_end(&self, chars: &[char], at: usize, quote: char) -> Option<usize> {
        match self.spec.apostrophe {
            Apostrophe::Char if quote == '\'' => find_char_literal_end(chars, at),
            _ => find_string_end(chars, at, quote),
        }
    }

    /// Whether a literal opened by an apostrophe may cross into the next line.
    fn apostrophe_runs_on(&self) -> bool {
        self.spec.quotes.contains(&'\'') && self.spec.apostrophe == Apostrophe::Multiline
    }

    /// The index just past a block-comment opener at `at`, if one starts there.
    fn block_open_at(&self, chars: &[char], at: usize) -> Option<usize> {
        let (open, _) = self.spec.block?;
        if self.starts_with(chars, at, open) {
            Some(at + open.chars().count())
        } else {
            None
        }
    }

    /// The index just past the block-comment closer at or after `from`.
    fn find_block_close(&self, chars: &[char], from: usize) -> Option<usize> {
        let (_, close) = self.spec.block?;
        let close: Vec<char> = close.chars().collect();
        let mut j = from;
        while j + close.len() <= chars.len() {
            if chars[j..j + close.len()] == close[..] {
                return Some(j + close.len());
            }
            j += 1;
        }
        None
    }
}

impl Lexer for ConfigLexer {
    fn lex_line(&mut self, text: &str, state: LexState) -> (Vec<Style>, LexState) {
        // The error list is not a token language: one line is one tool's
        // message, read whole rather than walked for keywords.
        if self.error_list {
            return crate::errorlist::ErrorListLexer.lex_line(text, state);
        }
        // MS-DOS Style is not one either: a line is a drawing and the words
        // inside it, and neither is a token class.
        if self.ms_dos {
            return crate::nfo::NfoLexer.lex_line(text, state);
        }
        // Markdown is prose: its markers are headings, fences, emphasis and
        // links, not the punctuation a code language calls an operator.
        if self.markdown {
            return crate::markdown::MarkdownLexer.lex_line(text, state);
        }
        let chars: Vec<char> = text.chars().collect();
        match self.embedding {
            Some(embedding) => self.lex_embedded(&chars, state, embedding),
            None => self.lex_chars(&chars, state),
        }
    }
}

impl ConfigLexer {
    /// One line, with the sub-language ranges read as the outer language's.
    fn lex_chars(&self, chars: &[char], state: LexState) -> (Vec<Style>, LexState) {
        let mut styles = vec![style::DEFAULT; chars.len()];
        let mut i = 0;

        // Finish whatever the previous line left open.
        match state {
            LexState::BlockComment => match self.find_block_close(chars, 0) {
                Some(end) => {
                    styles[..end].fill(style::COMMENT);
                    i = end;
                }
                None => {
                    styles.fill(style::COMMENT);
                    return (styles, LexState::BlockComment);
                }
            },
            // A carried apostrophe is only resumable in the languages that let
            // one run on; anywhere else it was never a string to begin with,
            // and falls through below.
            LexState::String(quote) if quote != '\'' || self.apostrophe_runs_on() => {
                match find_string_end(chars, 0, quote) {
                    Some(end) => {
                        styles[..end].fill(style::STRING);
                        i = end;
                    }
                    None => {
                        styles.fill(style::STRING);
                        return (styles, LexState::String(quote));
                    }
                }
            }
            // A construct of a user-defined language is not this lexer's to
            // finish, and an apostrophe it never opened is not a literal:
            // both are ordinary text here, and so is a region that belongs to
            // another language -- this lexer paints only its own stretches.
            LexState::Normal
            | LexState::String(_)
            | LexState::Udl(_)
            | LexState::UdlLineComment
            | LexState::Embedded { .. } => {}
        }

        while i < chars.len() {
            if let Some(open_end) = self.block_open_at(chars, i) {
                match self.find_block_close(chars, open_end) {
                    Some(end) => {
                        styles[i..end].fill(style::COMMENT);
                        i = end;
                    }
                    None => {
                        styles[i..].fill(style::COMMENT);
                        return (styles, LexState::BlockComment);
                    }
                }
                continue;
            }
            if self.line_comment_at(chars, i) {
                styles[i..].fill(style::COMMENT);
                return (styles, LexState::Normal);
            }
            // A language of text has nothing below to find: what is left of the
            // line is the text itself, and the styles stay as they were made.
            if self.prose {
                i += 1;
                continue;
            }

            let c = chars[i];
            if self.spec.quotes.contains(&c) {
                match self.literal_end(chars, i, c) {
                    Some(end) => {
                        styles[i..end].fill(style::STRING);
                        i = end;
                    }
                    // An apostrophe that does not close on its own line is
                    // only a string where the language lets one run on. The
                    // rest of the time it is the quote in `don't`, a lifetime,
                    // or a transpose, and drawing it as punctuation keeps it
                    // out of the lines below.
                    None if c == '\'' && !self.apostrophe_runs_on() => {
                        styles[i] = style::OPERATOR;
                        i += 1;
                    }
                    None => {
                        styles[i..].fill(style::STRING);
                        return (styles, LexState::String(c));
                    }
                }
                continue;
            }
            if c.is_ascii_digit() {
                let j = number_end(chars, i);
                styles[i..j].fill(style::NUMBER);
                i = j;
                continue;
            }
            if c.is_alphabetic() || c == '_' {
                let mut j = i;
                while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                let word: String = chars[i..j].iter().collect();
                let call = declares_a_function(chars, i) || is_called(chars, j);
                let style = if self.is_keyword(&word) {
                    style::KEYWORD
                } else if call {
                    style::FUNCTION
                } else {
                    style::DEFAULT
                };
                styles[i..j].fill(style);
                i = j;
                continue;
            }
            if is_operator(c) {
                styles[i] = style::OPERATOR;
            }
            i += 1;
        }

        (styles, LexState::Normal)
    }

    /// One line that this language shares with another.
    ///
    /// The line is walked as a sequence of stretches: the outer language up to
    /// an opener, the sub-language until its closer, the outer language again.
    /// The walk goes round until the line is spent, so a line that opens and
    /// closes a region -- `<script>var a = 1;</script>` -- is read in one pass
    /// and the lines below it start where it left off.
    ///
    /// The outside is lexed first and the opener searched for afterwards, in
    /// the styles the outer language gave it: an opener inside a comment or an
    /// attribute string is not an opener, and reading the line twice is what
    /// buys that without a second grammar.
    fn lex_embedded(
        &self,
        chars: &[char],
        state: LexState,
        embedding: &Embedding,
    ) -> (Vec<Style>, LexState) {
        let mut styles = vec![style::DEFAULT; chars.len()];
        let mut at = 0usize;
        let mut state = state;

        loop {
            if at >= chars.len() {
                return (styles, state);
            }

            match state {
                LexState::Embedded { region, inner } => {
                    let Some(area) = embedding.regions.get(region as usize) else {
                        // A byte from a version that knew more regions than
                        // this one. Paint the rest as the outer language
                        // rather than guess at what the region was.
                        let (part, next) =
                            self.outside_lexer().lex_chars(&chars[at..], LexState::Normal);
                        styles[at..].copy_from_slice(&part);
                        return (styles, next);
                    };

                    // The opening tag did not reach its `>` on the line that
                    // opened it, so the rest of the tag is still the outer
                    // language's: `<script` here and `type="module">` below.
                    if inner == SUB_OPEN_TAG {
                        let (part, _) = self
                            .outside_lexer()
                            .lex_chars(&chars[at..], LexState::Normal);
                        styles[at..].copy_from_slice(&part);
                        // The tag began on an earlier line, so the first
                        // `>` on this one ends it: a quote left open across
                        // the break belongs to the tag it was opened in, not
                        // to a value that could hide the bracket.
                        match (at..chars.len()).find(|&end| chars[end] == '>') {
                            Some(end) => {
                                at = end + 1;
                                state = LexState::inside(region as usize, SUB_NORMAL);
                            }
                            None => return (styles, state),
                        }
                        continue;
                    }

                    match self.region_close(chars, at, area, inner_state(inner)) {
                        Some(close) => {
                            let (part, _) = self
                                .region_lexer(area)
                                .lex_chars(&chars[at..close], inner_state(inner));
                            styles[at..close].copy_from_slice(&part);
                            // The closer is the outer language's, and a tag is
                            // code: the walk resumes in the normal state.
                            at = close;
                            state = LexState::Normal;
                        }
                        None => {
                            let (part, next) = self
                                .region_lexer(area)
                                .lex_chars(&chars[at..], inner_state(inner));
                            styles[at..].copy_from_slice(&part);
                            return (styles, LexState::inside(region as usize, inner_code(next)));
                        }
                    }
                }

                // Outside a region, which is where a line that opens one
                // starts.
                _ => {
                    let (part, next) = self.outside_lexer().lex_chars(&chars[at..], state);
                    styles[at..].copy_from_slice(&part);
                    let Some((marker, index)) = first_region(chars, &part, at, embedding) else {
                        return (styles, next);
                    };
                    match region_start(chars, &styles, marker, &embedding.regions[index]) {
                        Some(start) => {
                            at = start;
                            state = LexState::inside(index, SUB_NORMAL);
                        }
                        // The tag has not finished on this line, so what is
                        // left of it is the outer language's and the region
                        // begins after the `>` on a later one.
                        None => return (styles, LexState::inside(index, SUB_OPEN_TAG)),
                    }
                }
            }
        }
    }

    /// Where the closer of `area` stands on the rest of the line, if anywhere.
    ///
    /// A closer inside a string of the sub-language does not end the region:
    /// `$s = "?>"` is a PHP string and `var s = "</script>"` a JavaScript one,
    /// and cutting the stretch there would colour the lines below as the wrong
    /// language. A closer inside a comment does end it, which is what PHP does
    /// with a `?>` in a `//` comment.
    fn region_close(
        &self,
        chars: &[char],
        at: usize,
        area: &Region,
        inner: LexState,
    ) -> Option<usize> {
        let lexer = self.region_lexer(area);
        let mut search = at;
        let mut from = at;
        let mut state = inner;
        loop {
            let found = find_marker(chars, search, area.close, area.shape)?;
            let (_, next) = lexer.lex_chars(&chars[from..found], state);
            if !matches!(next, LexState::String(_)) {
                return Some(found);
            }
            search = found + area.close.chars().count();
            from = search;
            state = next;
        }
    }
}

/// The first opener on the rest of the line that stands in code, and which
/// region it opens.
///
/// `styles` is what the outer language made of `chars[from..]`, so a `<script>`
/// in a comment or between the quotes of an attribute is skipped rather than
/// opened: it is text there, not a tag.
fn first_region(
    chars: &[char],
    styles: &[Style],
    from: usize,
    embedding: &Embedding,
) -> Option<(usize, usize)> {
    for (index, style) in styles.iter().enumerate() {
        if *style == style::COMMENT || *style == style::STRING {
            continue;
        }
        let at = from + index;
        for (number, area) in embedding.regions.iter().enumerate() {
            if opens_at(chars, at, area) {
                return Some((at, number));
            }
        }
    }
    None
}

/// Where the region opened at `marker` begins.
///
/// A tag's region begins after the `>` that ends the opening tag, so `None`
/// means the tag has not finished on this line. A bare marker's begins right
/// after the marker itself.
fn region_start(chars: &[char], styles: &[Style], marker: usize, area: &Region) -> Option<usize> {
    match area.shape {
        Shape::Marker => Some(marker + area.open.chars().count()),
        Shape::Tag => tag_end(chars, styles, marker + area.open.chars().count()).map(|end| end + 1),
    }
}

/// The `>` that ends an opening tag at or after `from`.
///
/// One inside an attribute's quotes is part of the value, as
/// `<script data-x="a>b">` shows, so the outer language's own reading of the
/// line is what decides which `>` is the one that ends the tag.
fn tag_end(chars: &[char], styles: &[Style], from: usize) -> Option<usize> {
    (from.min(chars.len())..chars.len())
        .find(|&at| chars[at] == '>' && styles.get(at) != Some(&style::STRING))
}

/// Whether `area` opens at `at`.
fn opens_at(chars: &[char], at: usize, area: &Region) -> bool {
    marker_at(chars, at, area.open, area.shape)
        // `<?php` has to be a word of its own, where `<?phpx` is text.
        && (area.shape == Shape::Tag || at_is_end_or_space(chars, at + area.open.chars().count()))
}

/// Whether `marker` stands at `at`, ignoring case, and ends where a marker of
/// that shape ends.
fn marker_at(chars: &[char], at: usize, marker: &str, shape: Shape) -> bool {
    let mut offset = 0;
    for m in marker.chars() {
        match chars.get(at + offset) {
            Some(c) if c.eq_ignore_ascii_case(&m) => offset += 1,
            _ => return false,
        }
    }
    match shape {
        // `<script>` and `</script>` end at `>`, at a space or at the end of
        // the line, so `<scriptlet>` is not a `<script>`.
        Shape::Tag => match chars.get(at + offset) {
            None => true,
            Some(c) => *c == '>' || c.is_whitespace(),
        },
        // `?>` is followed by whatever comes next, and `<?php` is held to the
        // space rule by `opens_at`.
        Shape::Marker => true,
    }
}

/// Whether `at` is past the end of the line or stands on a space.
fn at_is_end_or_space(chars: &[char], at: usize) -> bool {
    match chars.get(at) {
        None => true,
        Some(c) => c.is_whitespace(),
    }
}

/// The first place `marker` stands at or after `from`.
fn find_marker(chars: &[char], from: usize, marker: &str, shape: Shape) -> Option<usize> {
    (from.min(chars.len())..chars.len()).find(|&at| marker_at(chars, at, marker, shape))
}

/// The sub-language state a `SUB_` code stands for.
fn inner_state(code: u8) -> LexState {
    match code {
        SUB_BLOCK => LexState::BlockComment,
        SUB_DOUBLE => LexState::String('"'),
        SUB_SINGLE => LexState::String('\''),
        SUB_TEMPLATE => LexState::String('`'),
        // `SUB_NORMAL`, `SUB_OPEN_TAG` -- which is the outer language's, not
        // the sub-language's -- and a code nothing this build writes.
        _ => LexState::Normal,
    }
}

/// The `SUB_` code for the state a sub-language ended a line in.
///
/// A region is read by a built-in language, whose only carried states are a
/// block comment and a string, so four codes cover every one of them; anything
/// else is code.
fn inner_code(state: LexState) -> u8 {
    match state {
        LexState::BlockComment => SUB_BLOCK,
        LexState::String('"') => SUB_DOUBLE,
        LexState::String('\'') => SUB_SINGLE,
        LexState::String('`') => SUB_TEMPLATE,
        _ => SUB_NORMAL,
    }
}

/// The index just past the `*/` that closes a block comment starting at `from`.
fn find_block_end(chars: &[char], from: usize) -> Option<usize> {
    let mut j = from;
    while j + 1 < chars.len() {
        if chars[j] == '*' && chars[j + 1] == '/' {
            return Some(j + 2);
        }
        j += 1;
    }
    None
}

/// The index just past the quote that closes a string starting at `from`.
fn find_string_end(chars: &[char], from: usize, quote: char) -> Option<usize> {
    let mut j = from + 1;
    while j < chars.len() {
        match chars[j] {
            '\\' => j += 2,
            c if c == quote => return Some(j + 1),
            _ => j += 1,
        }
    }
    None
}

/// The index just past a character literal starting at `from`, if it is one.
///
/// A character literal holds one character or one escape: `'a'`, `'\n'`,
/// `'\''`, `'\u{1F600}'`. A longer run is not a literal -- it is a lifetime, a
/// type parameter, a quote macro or a transpose -- and pairing its opening
/// quote with the next apostrophe on the line would colour code as a string.
fn find_char_literal_end(chars: &[char], from: usize) -> Option<usize> {
    if chars.get(from + 1) == Some(&'\\') {
        // An escape: scan a few characters for the closing quote, stepping
        // over the backslash pairs on the way.
        let mut j = from + 1;
        while j < chars.len() && j <= from + 12 {
            match chars[j] {
                '\\' => j += 2,
                '\'' if j > from + 1 => return Some(j + 1),
                _ => j += 1,
            }
        }
        return None;
    }
    // One character, then the closing quote, and nothing else.
    (chars.get(from + 2) == Some(&'\'')).then_some(from + 3)
}

/// The words that name the word after them as a function.
///
/// A definition is the one place a function name is not followed by `(`, so
/// without these `fn f<'a>(` and `def f` would lose their colour. The list
/// holds no language's name: the declaration words are the same word in a dozen
/// languages, shortened or not.
const DECLARES_A_FUNCTION: &[&str] = &[
    "def",
    "defmacro",
    "defn",
    "defp",
    "defun",
    "fn",
    "func",
    "fun",
    "function",
    "procedure",
    "proc",
    "sub",
    "subroutine",
];

/// The index just past a numeric literal starting at `at`.
///
/// The scan is fine-grained for the stop rather than for the start: `4..end` is
/// a range, and a literal that swallows what follows it takes the identifier
/// after the dots with it, which is how a method call lost its colour.
fn number_end(chars: &[char], at: usize) -> usize {
    let digit = |c: char| c.is_ascii_digit() || c == '_';
    let mut j = at;
    while j < chars.len() && digit(chars[j]) {
        j += 1;
    }
    // A fraction only where a digit follows the dot: `1.5` is one number,
    // `4..end` and `1.foo()` are a number and punctuation.
    if chars.get(j) == Some(&'.') && chars.get(j + 1).is_some_and(|c| c.is_ascii_digit()) {
        j += 1;
        while j < chars.len() && digit(chars[j]) {
            j += 1;
        }
    }
    // An exponent, which is a sign and digits.
    if matches!(chars.get(j), Some('e' | 'E')) {
        let mut k = j + 1;
        if matches!(chars.get(k), Some('+' | '-')) {
            k += 1;
        }
        if chars.get(k).is_some_and(|c| c.is_ascii_digit()) {
            j = k;
            while j < chars.len() && digit(chars[j]) {
                j += 1;
            }
        }
    }
    // A suffix or a radix marker: `0x1f`, `0b1010`, `1u8`, `1.5f32`, `10L`.
    while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
        j += 1;
    }
    j
}

/// Whether the word ending at `end` is used as a function: followed by `(`,
/// or by a list of type arguments and then `(`.
fn is_called(chars: &[char], end: usize) -> bool {
    let mut j = end;
    while chars.get(j).is_some_and(|c| c.is_whitespace()) {
        j += 1;
    }
    if chars.get(j) == Some(&'(') {
        return true;
    }
    // A turbofish: `collect::<Vec<_>>()`.
    if chars.get(j) == Some(&':') && chars.get(j + 1) == Some(&':') {
        j += 2;
    }
    chars.get(j) == Some(&'<')
        && generic_end(chars, j).is_some_and(|after| chars.get(after) == Some(&'('))
}

/// The index just past the `>` that closes the `<` at `open`, when what stands
/// between them can be a list of type arguments.
///
/// The test is deliberately narrow. `<` is a comparison in every language here,
/// so `a < b && c > (d)` must not read as a call: a type argument list holds
/// letters, digits, spaces, commas, `:`, `'`, `*`, `.`, brackets, `!`, `+`, `-`
/// and parentheses, and it is short.
fn generic_end(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = open;
    while j < chars.len() && j - open <= 60 {
        match chars[j] {
            '<' => depth += 1,
            '>' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            // `&&` is a comparison in C and the family; a single `&` is a
            // reference in the type arguments of Rust and C++.
            '&' if chars.get(j + 1) != Some(&'&') => {}
            c if c.is_alphanumeric() || c == ' ' || "_:,'*.[]()!#+-".contains(c) => {}
            _ => return None,
        }
        j += 1;
    }
    None
}

/// Whether the word before `at` declares the word at `at` as a function.
fn declares_a_function(chars: &[char], at: usize) -> bool {
    let mut back = at;
    while back > 0 && chars[back - 1].is_whitespace() {
        back -= 1;
    }
    let mut begin = back;
    while begin > 0 && (chars[begin - 1].is_alphanumeric() || chars[begin - 1] == '_') {
        begin -= 1;
    }
    if begin == back {
        return false;
    }
    let word: String = chars[begin..back].iter().collect();
    DECLARES_A_FUNCTION
        .iter()
        .any(|declares| declares.eq_ignore_ascii_case(&word))
}

/// Whether `c` is drawn as punctuation.
/// Whether a language's entry declares no token class at all.
///
/// Three markers decide it: the words that carry a colour, the line comment,
/// and the quotes. A language with none of the three has nothing for the walk
/// to recognise, so it is read as prose -- see [`ConfigLexer::prose`]. A block
/// comment does not count: it is the one marker prose really has (`<!-- -->`),
/// and painting its pair is the difference between a comment and a sentence.
fn declares_nothing(spec: &crate::lang::LangSpec) -> bool {
    spec.keywords.is_empty() && spec.line.is_empty() && spec.quotes.is_empty()
}

fn is_operator(c: char) -> bool {
    "(){}[]<>+-*/%=!&|^~?:;,.@$".contains(c)
}

/// The style for an identifier, given whether a `(` follows it.
fn classify(word: &str, is_call: bool) -> Style {
    if let Some(style) = keyword_style(word) {
        return style;
    }
    if is_call {
        return style::FUNCTION;
    }
    style::DEFAULT
}

/// The style for a keyword or built-in type, if `word` is one.
fn keyword_style(word: &str) -> Option<Style> {
    let style = match word {
        // Rust
        "fn" | "let" | "mut" | "if" | "else" | "for" | "while" | "loop" | "match" | "return"
        | "break" | "continue" | "struct" | "enum" | "impl" | "trait" | "pub" | "use" | "mod"
        | "const" | "static" | "unsafe" | "async" | "await" | "move" | "ref" | "where" | "as"
        | "in" | "dyn" | "crate" | "super" | "self" | "Self" | "type" | "extern" | "true"
        | "false" | "macro_rules" | "union" | "yield" | "box" => style::KEYWORD,
        // C family
        "class" | "public" | "private" | "protected" | "void" | "int" | "char" | "float"
        | "double" | "new" | "delete" | "this" | "namespace" | "template" | "virtual"
        | "override" | "final" | "nullptr" | "null" | "switch" | "case" | "default" | "do"
        | "goto" | "sizeof" | "typedef" | "using" | "operator" | "friend" | "explicit"
        | "inline" | "volatile" | "register" | "auto" | "long" | "short" | "signed"
        | "unsigned" | "throw" | "try" | "catch" | "finally" | "extends" | "implements"
        | "interface" | "package" | "import" | "abstract" | "instanceof" | "var" | "function"
        | "typeof" | "of" | "get" | "set" => style::KEYWORD,
        // Python
        "def" | "from" | "elif" | "with" | "lambda" | "global" | "nonlocal" | "pass" | "raise"
        | "assert" | "del" | "and" | "or" | "not" | "is" | "None" | "True" | "False" | "except" => {
            style::KEYWORD
        }
        // Built-in types
        "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64" | "u128"
        | "usize" | "f32" | "f64" | "bool" | "str" | "String" | "Vec" | "Option" | "Result"
        | "Box" | "Rc" | "Arc" | "HashMap" | "HashSet" | "BTreeMap" | "VecDeque" | "Cow"
        | "Path" | "PathBuf" | "Duration" | "Instant" => style::TYPE,
        _ => return None,
    };
    Some(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lex(text: &str) -> Vec<Style> {
        CLikeLexer.lex_line(text, LexState::Normal).0
    }

    fn lex_from(text: &str, state: LexState) -> (Vec<Style>, LexState) {
        CLikeLexer.lex_line(text, state)
    }

    #[test]
    fn keywords_are_recognised() {
        let styles = lex("fn main");
        assert_eq!(styles[0], style::KEYWORD);
        assert_eq!(styles[1], style::KEYWORD);
        // The name after a declaration keyword is a function, not plain text.
        assert_eq!(styles[3], style::FUNCTION);
    }

    #[test]
    fn built_in_types_are_recognised() {
        let styles = lex("let x: u32");
        assert_eq!(styles[0], style::KEYWORD);
        assert_eq!(styles[7], style::TYPE);
    }

    #[test]
    fn calls_are_recognised() {
        let styles = lex("foo(1)");
        assert_eq!(styles[0], style::FUNCTION);
        assert_eq!(styles[4], style::NUMBER);
    }

    #[test]
    fn line_comments_run_to_the_end() {
        let styles = lex("x // fn");
        assert_eq!(styles[0], style::DEFAULT);
        assert!(styles[2..].iter().all(|&s| s == style::COMMENT));
    }

    #[test]
    fn block_comments_close_on_the_same_line() {
        let styles = lex("a /* b */ c");
        assert_eq!(styles[0], style::DEFAULT);
        assert_eq!(styles[2], style::COMMENT);
        assert_eq!(styles[6], style::COMMENT);
        assert_eq!(styles[10], style::DEFAULT);
    }

    #[test]
    fn block_comments_carry_across_lines() {
        let (styles, state) = lex_from("a /* b", LexState::Normal);
        assert_eq!(state, LexState::BlockComment);
        assert_eq!(styles[2], style::COMMENT);

        let (styles, state) = lex_from("still comment", state);
        assert_eq!(state, LexState::BlockComment);
        assert!(styles.iter().all(|&s| s == style::COMMENT));

        let (styles, state) = lex_from("end */ x", state);
        assert_eq!(state, LexState::Normal);
        assert_eq!(styles[5], style::COMMENT);
        assert_eq!(styles[7], style::DEFAULT);
    }

    #[test]
    fn strings_are_recognised() {
        let styles = lex(r#"let s = "hi";"#);
        assert_eq!(styles[8], style::STRING);
        assert_eq!(styles[11], style::STRING);
        assert_eq!(styles[12], style::OPERATOR);
    }

    #[test]
    fn escaped_quotes_do_not_close_a_string() {
        let styles = lex(r#""a\"b""#);
        assert!(styles.iter().all(|&s| s == style::STRING));
    }

    #[test]
    fn unterminated_strings_carry_across_lines() {
        let (styles, state) = lex_from(r#"s = "abc"#, LexState::Normal);
        assert_eq!(state, LexState::String('"'));
        assert_eq!(styles[4], style::STRING);

        let (styles, state) = lex_from(r#"def""#, state);
        assert_eq!(state, LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::STRING));
    }

    #[test]
    fn char_literals_are_strings() {
        let styles = lex("let c = 'x';");
        assert_eq!(styles[8], style::STRING);
        assert_eq!(styles[10], style::STRING);
    }

    #[test]
    fn lifetimes_are_not_strings() {
        let styles = lex("fn f<'a>(x: &'a str)");
        assert_eq!(styles[5], style::OPERATOR);
        assert_eq!(styles[6], style::DEFAULT);
        assert_eq!(styles[7], style::OPERATOR);
    }

    #[test]
    fn numbers_are_recognised() {
        let styles = lex("x = 42 + 3.5");
        assert_eq!(styles[4], style::NUMBER);
        assert_eq!(styles[5], style::NUMBER);
        assert_eq!(styles[10], style::NUMBER);
    }

    #[test]
    fn preprocessor_directives_are_recognised() {
        let styles = lex("#include <stdio.h>");
        assert!(styles.iter().all(|&s| s == style::PREPROCESSOR));
    }

    #[test]
    fn a_hash_mid_line_is_not_a_directive() {
        let styles = lex("x = a # b");
        assert_eq!(styles[6], style::DEFAULT);
    }

    #[test]
    fn operators_are_recognised() {
        let styles = lex("a+b");
        assert_eq!(styles[1], style::OPERATOR);
    }

    #[test]
    fn style_count_matches_char_count() {
        for text in ["", "a", "héllo", "fn main() {}", "// ünïcode"] {
            assert_eq!(lex(text).len(), text.chars().count(), "for {text:?}");
        }
    }

    #[test]
    fn the_plain_lexer_styles_nothing() {
        let text = "fn main() { /* x */ }";
        let (styles, state) = PlainLexer.lex_line(text, LexState::BlockComment);
        assert_eq!(styles.len(), text.chars().count());
        assert!(styles.iter().all(|&s| s == style::DEFAULT));
        // A plain document has no constructs, so it never carries state.
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_user_defined_state_byte_round_trips() {
        for number in 0..12u8 {
            assert_eq!(LexState::from_u8(LexState::Udl(number).to_u8()), LexState::Udl(number));
        }
        // The three built-in states keep their bytes, so a document highlighted
        // before this existed still reads back the same.
        assert_eq!(LexState::Normal.to_u8(), 0);
        assert_eq!(LexState::BlockComment.to_u8(), 1);
        assert_eq!(LexState::String('"').to_u8(), 2);
        assert_eq!(LexState::String('\'').to_u8(), 3);
        // A carried line comment is past the constructs, so no byte a UDL
        // construct can take reads back as one.
        assert_eq!(
            LexState::from_u8(LexState::UdlLineComment.to_u8()),
            LexState::UdlLineComment
        );
        assert_eq!(LexState::Udl(11).to_u8(), 15);
        // And a backtick string keeps a byte of its own: squashed onto `"` it came
        // back as the wrong string, and a JavaScript template that ran past the end
        // of a line was coloured as ordinary code from there on.
        assert_eq!(
            LexState::from_u8(LexState::String('`').to_u8()),
            LexState::String('`')
        );
        assert_ne!(
            LexState::String('`').to_u8(),
            LexState::String('"').to_u8()
        );
    }

    #[test]
    fn empty_line_is_normal_state() {
        let (styles, state) = lex_from("", LexState::Normal);
        assert!(styles.is_empty());
        assert_eq!(state, LexState::Normal);
    }

    /// The spec for a language the tests below name.
    fn spec(name: &str) -> &'static crate::lang::LangSpec {
        let index = crate::lang::by_name(name).unwrap_or_else(|| panic!("no language named {name}"));
        &crate::lang::LANGS[index]
    }

    fn config(name: &str, text: &str) -> Vec<Style> {
        ConfigLexer::new(spec(name)).lex_line(text, LexState::Normal).0
    }

    #[test]
    fn a_block_opener_wins_over_a_line_marker_that_prefixes_it() {
        // Lua's `--[[` starts with `--`. Testing the line marker first would
        // colour the rest of the file as a comment instead of the block.
        let text = "--[[ a block ]] code";
        let styles = config("Lua", text);
        let chars: Vec<char> = text.chars().collect();
        let close = chars.windows(2).position(|w| w == [']', ']']).unwrap() + 2;
        assert!(styles[..close].iter().all(|&s| s == style::COMMENT));
        assert_eq!(styles[close], style::DEFAULT);

        // The plain line comment still works.
        let styles = config("Lua", "-- just a line");
        assert!(styles.iter().all(|&s| s == style::COMMENT));
    }

    #[test]
    fn a_block_comment_carries_across_lines() {
        let mut lexer = ConfigLexer::new(spec("Lua"));
        let (styles, state) = lexer.lex_line("--[[ opened", LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::COMMENT));
        assert_eq!(state, LexState::BlockComment);

        let (styles, state) = lexer.lex_line("still ]] after", state);
        let chars: Vec<char> = "still ]] after".chars().collect();
        let close = chars.windows(2).position(|w| w == [']', ']']).unwrap() + 2;
        assert!(styles[..close].iter().all(|&s| s == style::COMMENT));
        assert_eq!(styles[close + 1], style::DEFAULT);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_multi_character_block_close_is_matched_whole() {
        // Nim closes with `]#`, not `]`. A single-character close would end the
        // comment one character early and leave the `#` unstyled.
        let mut lexer = ConfigLexer::new(spec("Nim"));
        let (styles, state) = lexer.lex_line("#[ open", LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::COMMENT));
        assert_eq!(state, LexState::BlockComment);

        let (styles, state) = lexer.lex_line("x ]# y", state);
        assert_eq!(styles[0], style::COMMENT);
        assert_eq!(styles[3], style::COMMENT);
        assert_eq!(styles[4], style::DEFAULT);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn keywords_fold_case_only_where_the_spec_says_so() {
        // Pascal was designed before case mattered.
        let styles = config("Pascal", "BEGIN");
        assert!(styles.iter().all(|&s| s == style::KEYWORD));
        // C was not: `BEGIN` is an identifier there.
        let styles = config("C", "BEGIN");
        assert!(styles.iter().all(|&s| s == style::DEFAULT));
    }

    #[test]
    fn a_string_continues_to_the_next_line() {
        let mut lexer = ConfigLexer::new(spec("Python"));
        let (styles, state) = lexer.lex_line("x = \"open", LexState::Normal);
        assert_eq!(styles[0], style::DEFAULT);
        assert_eq!(styles[4], style::STRING);
        assert_eq!(state, LexState::String('"'));

        let (styles, state) = lexer.lex_line("close\" y", state);
        assert_eq!(styles[0], style::STRING);
        assert_eq!(styles[6], style::DEFAULT);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn an_apostrophe_that_does_not_close_is_not_a_string() {
        // YAML's apostrophe is the one in `don't`. Calling it the start of a
        // string coloured every line below the value as a string until the next
        // apostrophe in the file.
        let mut lexer = ConfigLexer::new(spec("YAML"));
        let (styles, state) = lexer.lex_line("name: don't panic", LexState::Normal);
        assert!(!styles.contains(&style::STRING));
        assert_eq!(state, LexState::Normal);

        let (styles, state) = lexer.lex_line("version: 3", state);
        assert_eq!(styles[0], style::DEFAULT);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_single_quoted_string_still_closes_on_its_own_line() {
        let styles = config("YAML", "note: 'quoted here'");
        assert_eq!(styles.len(), 19);
        assert_eq!(styles[6], style::STRING);
        assert_eq!(styles[18], style::STRING);
    }

    #[test]
    fn a_rust_lifetime_is_not_a_string() {
        // `'` is a quote in Rust, for the character literal. A lifetime is the
        // other use of the same character, and it must not open anything.
        for text in [
            "fn f<'a>(x: &'a str)",
            "fn f<'a, 'b>(a: &'a str, b: &'b str)",
        ] {
            let mut lexer = ConfigLexer::new(spec("Rust"));
            let (styles, state) = lexer.lex_line(text, LexState::Normal);
            assert!(!styles.contains(&style::STRING), "for {text:?}");
            assert_eq!(state, LexState::Normal, "for {text:?}");
        }
    }

    #[test]
    fn a_rust_character_literal_is_a_string() {
        let styles = config("Rust", "let c = 'x';");
        assert_eq!(styles[8], style::STRING);
        assert_eq!(styles[10], style::STRING);
        // An escape holds more than one character and still closes.
        let styles = config("Rust", "let c = '\\n';");
        assert_eq!(styles[8], style::STRING);
        assert_eq!(styles[11], style::STRING);
    }

    #[test]
    fn a_prime_belongs_to_the_word() {
        // Haskell's `x'` is an identifier, and `'` quotes nothing there.
        let mut lexer = ConfigLexer::new(spec("Haskell"));
        let (styles, state) = lexer.lex_line("let x' = 1 in x'", LexState::Normal);
        assert!(!styles.contains(&style::STRING));
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_transpose_is_not_a_string() {
        let mut lexer = ConfigLexer::new(spec("Julia"));
        let (styles, state) = lexer.lex_line("b = a'", LexState::Normal);
        assert!(!styles.contains(&style::STRING));
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_shell_string_still_runs_across_lines() {
        // The rule is per language, not one rule for all of them: a shell
        // string opens with an apostrophe and legitimately ends on a later
        // line, and must keep doing so.
        let mut lexer = ConfigLexer::new(spec("Shell"));
        let (styles, state) = lexer.lex_line("msg='line one", LexState::Normal);
        assert_eq!(styles[4], style::STRING);
        assert_eq!(state, LexState::String('\''));

        let (styles, state) = lexer.lex_line("line two' end", state);
        assert_eq!(styles[8], style::STRING);
        assert_eq!(styles[10], style::DEFAULT);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_stray_apostrophe_never_reaches_the_next_line() {
        // The rules live in the tables, and the tables are data. This walks all
        // of them: a word holding one apostrophe either opens a string the
        // language says may run on, or opens nothing at all.
        //
        // A language whose prose belongs to another one -- PHP, whose file is
        // HTML outside its tag -- is walked through the table that paints what
        // is outside, because that is the lexer the line reaches.
        for spec in crate::lang::LANGS.iter() {
            let outside = crate::embedded::embedding(spec.name)
                .and_then(|table| crate::embedded::language(table.outside))
                .unwrap_or(spec);
            let allowed = outside.quotes.contains(&'\'')
                && outside.apostrophe == crate::lang::Apostrophe::Multiline;
            let (styles, state) = ConfigLexer::new(spec).lex_line("don't", LexState::Normal);
            assert_eq!(styles.len(), 5, "{}", spec.name);
            if allowed {
                assert_eq!(state, LexState::String('\''), "{}", spec.name);
            } else {
                assert_eq!(state, LexState::Normal, "{}", spec.name);
                assert!(!styles.contains(&style::STRING), "{}", spec.name);
            }
        }
    }

    #[test]
    fn a_language_that_does_not_quote_with_an_apostrophe_does_not_list_it() {
        // The table promises that `quotes` is what can open a literal, so the
        // languages where an apostrophe is a prime or an operator leave it out.
        for name in ["Haskell", "Julia", "Makefile", "Dockerfile", "NSIS"] {
            assert!(!spec(name).quotes.contains(&'\''), "{name}");
        }
    }

    #[test]
    fn a_generic_definition_is_a_function() {
        // A definition is the one place a function name is not followed by
        // `(`, and a lifetime or a type parameter can stand between the two.
        let styles = config("Rust", "fn markup<'a>(text: &'a str)");
        assert_eq!(styles[3], style::FUNCTION);
        let styles = config("Rust", "fn f<T>(x: T)");
        assert_eq!(styles[3], style::FUNCTION);
        // A language that declares with a word of its own.
        let styles = config("Perl", "sub foo {");
        assert_eq!(styles[4], style::FUNCTION);
        let styles = config("TCL", "proc foo {}");
        assert_eq!(styles[5], style::FUNCTION);
    }

    #[test]
    fn a_turbofish_call_is_a_function() {
        let text = "let v: Vec<_> = names.collect::<Vec<_>>();";
        let styles = config("Rust", text);
        let at = text.find("collect").unwrap();
        assert_eq!(styles[at], style::FUNCTION);
    }

    #[test]
    fn a_type_argument_list_is_not_a_call() {
        // `Vec<u8>` is a type: nothing follows the `>` but a name.
        let styles = config("Rust", "let v: Vec<u8> = value;");
        assert_eq!(styles[7], style::DEFAULT);
        assert!(!styles.contains(&style::FUNCTION));
    }

    #[test]
    fn a_comparison_is_not_a_call() {
        // `<` and `>` are operators here, and a rule that reads them as type
        // arguments colours `a` as a function.
        let styles = config("C", "if (a < b && c > (d)) {");
        assert!(!styles.contains(&style::FUNCTION));
    }

    #[test]
    fn a_number_stops_where_the_number_stops() {
        // `4..end.len()` is a range and a call, not one long number; the old
        // rule took everything alphanumeric and dotted with it, so `len` was
        // painted as a number and the call lost its colour.
        let text = "let tail = &s[4..end.len()];";
        let styles = config("Rust", text);
        let four = text.find('4').unwrap();
        assert_eq!(styles[four], style::NUMBER);
        assert_eq!(styles[four + 1], style::OPERATOR);
        let end = text.find("end").unwrap();
        assert_eq!(styles[end], style::DEFAULT);
        assert_eq!(styles[end + 4], style::FUNCTION);
        // The forms that are one number stay whole.
        for (text, number) in [
            ("x = 1.5f32;", "1.5f32"),
            ("x = 0x1f;", "0x1f"),
            ("x = 1e-9;", "1e-9"),
            ("x = 1_000u64;", "1_000u64"),
        ] {
            let styles = config("Rust", text);
            let start = text.find(number).unwrap();
            let painted = &styles[start..start + number.len()];
            assert!(painted.iter().all(|&s| s == style::NUMBER), "for {text:?}");
        }
    }

    #[test]
    fn an_identifier_before_a_paren_is_a_function() {
        let styles = config("Python", "foo(1)");
        assert_eq!(styles[0], style::FUNCTION);
        assert_eq!(styles[3], style::OPERATOR);
        assert_eq!(styles[4], style::NUMBER);
    }

    #[test]
    fn a_comment_hides_the_quotes_inside_it() {
        // The quote is inside a comment, so it must not open a string that
        // swallows the next line.
        let (styles, state) = ConfigLexer::new(spec("C")).lex_line("// \"unclosed", LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::COMMENT));
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_language_with_no_comment_markers_styles_none() {
        let plain = crate::lang::LANGS
            .iter()
            .find(|s| s.line.is_empty() && s.block.is_none())
            .expect("some language declares no comments");
        let text = "// not a comment";
        let styles = ConfigLexer::new(plain).lex_line(text, LexState::Normal).0;
        assert!(styles.iter().all(|&s| s != style::COMMENT));
    }

    #[test]
    fn every_language_lexes_a_line_without_panicking() {
        // The tables are data, and data can be wrong. This walks all of them
        // over text that exercises every branch: a comment, a quote, a digit,
        // a word and an operator.
        let text = "x = 1 // \"s\" /* b */";
        for spec in crate::lang::LANGS.iter() {
            let (styles, _) = ConfigLexer::new(spec).lex_line(text, LexState::Normal);
            assert_eq!(styles.len(), text.chars().count(), "{}", spec.name);
        }
    }

    // -- Embedded sub-languages -------------------------------------------

    /// One line of a page, with the state the line before it left.
    fn page(text: &str, state: LexState) -> (Vec<Style>, LexState) {
        ConfigLexer::new(spec("HTML")).lex_line(text, state)
    }

    /// One line of a PHP file.
    fn php(text: &str, state: LexState) -> (Vec<Style>, LexState) {
        ConfigLexer::new(spec("PHP")).lex_line(text, state)
    }

    /// The style at the first character of `marker` in `text`.
    fn at(text: &str, styles: &[Style], marker: &str) -> Style {
        styles[text.find(marker).unwrap_or_else(|| panic!("{marker} in {text:?}"))]
    }

    #[test]
    fn a_script_block_is_read_as_javascript() {
        let (styles, state) = page("<script>", LexState::Normal);
        // The tag itself is the page's: `<` and `>` are punctuation there.
        assert_eq!(styles[0], style::OPERATOR);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });

        let text = "var n = 1; // note";
        let (styles, state) = page(text, state);
        // JavaScript's rules, not the page's: `var` is a keyword, `1` a number
        // and `// note` a comment. Read as HTML every one of them is plain.
        assert_eq!(at(text, &styles, "var"), style::KEYWORD);
        assert_eq!(at(text, &styles, "1"), style::NUMBER);
        assert_eq!(at(text, &styles, "//"), style::COMMENT);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });

        let (styles, state) = page("</script>", state);
        assert_eq!(styles[0], style::OPERATOR);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_style_block_is_read_as_css() {
        let (_, state) = page("<style>", LexState::Normal);
        assert_eq!(state, LexState::Embedded { region: 1, inner: SUB_NORMAL });
        let text = "@media screen { /* x */ }";
        let (styles, state) = page(text, state);
        // `media` is a CSS keyword and a comment opens with `/*`; HTML has
        // neither.
        assert_eq!(at(text, &styles, "media"), style::KEYWORD);
        assert_eq!(at(text, &styles, "/*"), style::COMMENT);
        assert_eq!(state, LexState::Embedded { region: 1, inner: SUB_NORMAL });
        let (_, state) = page("</style>", state);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_php_tag_inside_a_page_is_php() {
        let text = "<?php echo \"x\"; ?>";
        let (styles, state) = page(text, LexState::Normal);
        // The tag is the page's, the body is PHP's, and the closer hands the
        // rest of the line back.
        assert_eq!(styles[0], style::OPERATOR);
        assert_eq!(at(text, &styles, "echo"), style::KEYWORD);
        assert_eq!(at(text, &styles, "\"x\""), style::STRING);
        assert_eq!(at(text, &styles, "?>"), style::OPERATOR);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_php_file_is_html_until_its_tag_opens() {
        // The other way up: what is outside the tag is markup, so `echo` there
        // is a word and not a keyword.
        let (styles, state) = php("<p>echo</p>", LexState::Normal);
        assert!(!styles.contains(&style::KEYWORD));
        assert_eq!(state, LexState::Normal);

        let text = "<?php echo 1; ?>";
        let (styles, state) = php(text, LexState::Normal);
        assert_eq!(at(text, &styles, "echo"), style::KEYWORD);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_block_comment_inside_a_script_carries_across_lines() {
        let (_, state) = page("<script>", LexState::Normal);
        let (styles, state) = page("/* open", state);
        assert!(styles.iter().all(|&s| s == style::COMMENT));
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_BLOCK });

        let text = "still */ var x";
        let (styles, state) = page(text, state);
        assert_eq!(at(text, &styles, "*/"), style::COMMENT);
        assert_eq!(at(text, &styles, "var"), style::KEYWORD);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });

        let (_, state) = page("</script>", state);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_template_literal_inside_a_script_carries_across_lines() {
        // A backtick string is the one JavaScript string that runs on, and the
        // state byte has a code for it.
        let (_, state) = page("<script>", LexState::Normal);
        let (styles, state) = page("const s = `one", state);
        assert_eq!(styles[11], style::STRING);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_TEMPLATE });

        let text = "two` + 1";
        let (styles, state) = page(text, state);
        assert_eq!(styles[0], style::STRING);
        assert_eq!(styles[3], style::STRING);
        assert_eq!(at(text, &styles, "1"), style::NUMBER);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });
    }

    #[test]
    fn a_template_string_carries_its_backtick_across_a_line() {
        // JavaScript is the one C-family language whose strings may be opened with
        // a backtick and run past the end of the line. The state byte squashed that
        // onto `"`, so the next line of the template was read as a double-quoted
        // string: it ended at the first `"` in the template and the rest of it was
        // coloured as code.
        let mut lexer = ConfigLexer::new(spec("JavaScript"));
        let (styles, state) = lexer.lex_line("const s = `one", LexState::Normal);
        assert_eq!(styles[11], style::STRING);
        assert_eq!(state, LexState::String('`'));
        // What the document stores per line is the byte, so the round trip is what
        // decides how the next line is read.
        let carried = LexState::from_u8(state.to_u8());
        assert_eq!(carried, LexState::String('`'));
        let text = "two` + 1";
        let (styles, state) = lexer.lex_line(text, carried);
        // The template's tail is a string, which is the whole point: read as a
        // `"` string instead, this line has nothing to close it on and is coloured
        // as code.
        assert_eq!(at(text, &styles, "two"), style::STRING);
        assert_eq!(state, LexState::Normal);
        assert_eq!(at(text, &styles, "1"), style::NUMBER);
    }

    #[test]
    fn an_opener_inside_an_attribute_is_text() {
        // The page colours the attribute as a string, and a tag inside a string
        // is a string, not a tag.
        let text = "<div data-x=\"<script>\">";
        let (styles, state) = page(text, LexState::Normal);
        assert_eq!(at(text, &styles, "<script>"), style::STRING);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn an_opener_inside_a_comment_is_text() {
        let text = "<!-- <script> -->";
        let (styles, state) = page(text, LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::COMMENT));
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn the_closer_ends_the_region_on_the_line_it_stands_on() {
        let text = "<script>var a = 1; // c</script>";
        let (styles, state) = page(text, LexState::Normal);
        assert_eq!(at(text, &styles, "// c"), style::COMMENT);
        // The comment stops at the tag, which is the page's again.
        assert_eq!(at(text, &styles, "</script>"), style::OPERATOR);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_closer_inside_a_script_string_does_not_end_the_region() {
        let (_, state) = page("<script>", LexState::Normal);
        let text = "var s = \"</script>\";";
        let (styles, state) = page(text, state);
        assert_eq!(at(text, &styles, "</script>"), style::STRING);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });
        // Still JavaScript on the next line, and the real closer ends it.
        let (styles, _) = page("var t = 1;", state);
        assert_eq!(styles[0], style::KEYWORD);
        let (_, state) = page("</script>", state);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_closer_inside_a_php_string_does_not_end_the_region() {
        let text = "<?php $s = \"?>\"; $t = 1;";
        let (styles, state) = php(text, LexState::Normal);
        assert_eq!(at(text, &styles, "\"?>\""), style::STRING);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });
        // The line below is still PHP: `echo` is a keyword there.
        let text = "$y = 2; echo $y; ?>";
        let (styles, state) = php(text, state);
        assert_eq!(at(text, &styles, "echo"), style::KEYWORD);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn an_opening_tag_that_does_not_close_yet_carries() {
        // `<script` here and `type="module">` below: the rest of the tag is
        // still the page's, and only what follows the `>` is JavaScript.
        let (styles, state) = page("<script type=\"module\"", LexState::Normal);
        assert_eq!(at("<script type=\"module\"", &styles, "module"), style::STRING);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_OPEN_TAG });

        let text = ">var a = 1;";
        let (styles, state) = page(text, state);
        assert_eq!(styles[0], style::OPERATOR);
        assert_eq!(at(text, &styles, "var"), style::KEYWORD);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });
    }

    #[test]
    fn a_tag_ends_at_its_own_angle_bracket() {
        // The `>` inside the attribute's quotes is part of the value, so the
        // tag ends at the second one and the script begins after it.
        let text = "<script data-x=\"a>b\">var a = 1;";
        let (styles, state) = page(text, LexState::Normal);
        assert_eq!(at(text, &styles, "a>b"), style::STRING);
        assert_eq!(at(text, &styles, "var"), style::KEYWORD);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });
    }

    #[test]
    fn a_tag_broken_across_lines_still_finds_its_end() {
        let (_, state) = page("<script data-x=\"a", LexState::Normal);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_OPEN_TAG });
        let text = "b\">var a = 1;";
        let (styles, state) = page(text, state);
        assert_eq!(at(text, &styles, "var"), style::KEYWORD);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });
    }

    #[test]
    fn a_script_tag_spelled_in_capitals_still_opens_and_closes() {
        let (_, state) = page("<SCRIPT>", LexState::Normal);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });
        let (_, state) = page("</Script >", state);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_word_that_only_starts_like_a_tag_is_not_one() {
        for text in ["<scriptlet>", "<styles>", "<?phpx"] {
            let (_, state) = page(text, LexState::Normal);
            assert_eq!(state, LexState::Normal, "for {text}");
        }
    }

    #[test]
    fn an_empty_line_inside_a_script_keeps_its_state() {
        let (_, state) = page("<script>", LexState::Normal);
        let (styles, next) = page("", state);
        assert!(styles.is_empty());
        assert_eq!(next, state);
        // And a blank line in the file is not the end of the script: the line
        // after it is still JavaScript.
        let text = "var a = 1;";
        let (styles, _) = page(text, next);
        assert_eq!(at(text, &styles, "var"), style::KEYWORD);
    }

    #[test]
    fn a_script_that_never_closes_stays_open() {
        let (_, state) = page("<script>", LexState::Normal);
        let (_, state) = page("var a = 1;", state);
        let (styles, state) = page("var b = 2;", state);
        assert_eq!(styles[0], style::KEYWORD);
        assert_eq!(state, LexState::Embedded { region: 0, inner: SUB_NORMAL });
    }

    #[test]
    fn a_language_written_in_one_language_is_untouched() {
        // The walk is only on the path of a language the table names. `<script>`
        // in a Rust file is a comparison and a word, and `//` still starts a
        // comment.
        let text = "<script> // fn";
        let (styles, state) = ConfigLexer::new(spec("Rust")).lex_line(text, LexState::Normal);
        assert_eq!(styles[0], style::OPERATOR);
        assert_eq!(at(text, &styles, "//"), style::COMMENT);
        assert_eq!(state, LexState::Normal);
        assert!(ConfigLexer::new(spec("Rust")).embedding().is_none());
        assert!(ConfigLexer::new(spec("HTML")).embedding().is_some());
    }

    #[test]
    fn every_region_lexes_every_part_of_the_file_without_panicking() {
        // The table is data and the walk has four states of its own. This opens
        // each region, reads a body line, closes it and reads a line after it,
        // and holds the one invariant every lexer owes its caller: one style
        // per character.
        for spec in crate::lang::LANGS.iter() {
            let Some(table) = crate::embedded::embedding(spec.name) else {
                continue;
            };
            for area in table.regions {
                // A tag's markers stop before their `>`, so the lines this
                // walk feeds carry the one the marker leaves out.
                let (open, close) = match area.shape {
                    Shape::Tag => (format!("{}>", area.open), format!("{}>", area.close)),
                    Shape::Marker => (area.open.to_string(), area.close.to_string()),
                };
                let mut lexer = ConfigLexer::new(spec);
                let mut state = LexState::Normal;
                for line in [
                    open,
                    "x = 1 // \"s\" /* b */ `".to_string(),
                    String::new(),
                    close,
                    "x".to_string(),
                ] {
                    let (styles, next) = lexer.lex_line(&line, state);
                    assert_eq!(
                        styles.len(),
                        line.chars().count(),
                        "{line:?} in {}",
                        spec.name
                    );
                    state = next;
                }
                assert_eq!(state, LexState::Normal, "{}", spec.name);
            }
        }
    }

    #[test]
    fn an_embedded_state_byte_round_trips() {
        for region in 0..8u8 {
            for inner in 0..6u8 {
                let state = LexState::Embedded { region, inner };
                assert_eq!(LexState::from_u8(state.to_u8()), state);
                // Past every byte a user-defined language can write, and short
                // of the one a carried line comment uses.
                assert!(state.to_u8() > LexState::Udl(11).to_u8());
                assert!(state.to_u8() < LexState::UdlLineComment.to_u8());
            }
        }
        // A byte from a version with more regions reads as an embedded state
        // rather than as a user-defined construct of the same number.
        assert!(matches!(LexState::from_u8(191), LexState::Embedded { .. }));
        // A byte nothing writes reads as ordinary code.
        assert_eq!(LexState::from_u8(20), LexState::Normal);
        assert_eq!(LexState::from_u8(255), LexState::Normal);
    }

    #[test]
    fn markdown_is_read_by_its_own_lexer() {
        // In a code language the table paints `(`, `,` and `:` as operators and
        // the numbers between them as numbers. In a page of Markdown that is one
        // colour per few characters, which is the scramble this delegation ends.
        let mut lexer = ConfigLexer::new(spec(crate::markdown::LANGUAGE));
        let text = "| **CRITICAL** | Reachable abort (panic = abort), 60,237 lines |";
        let (styles, state) = lexer.lex_line(text, LexState::Normal);
        assert_eq!(state, LexState::Normal);
        assert_eq!(styles.len(), text.chars().count());
        assert_eq!(styles.iter().filter(|s| **s == style::OPERATOR).count(), 0);
        assert_eq!(styles.iter().filter(|s| **s == style::NUMBER).count(), 0);
        assert_eq!(styles.iter().filter(|s| **s == style::FUNCTION).count(), 0);
        // The emphasis the page wrote is still painted.
        assert_eq!(
            styles.iter().filter(|s| **s == crate::markdown::EMPHASIS).count(),
            "**CRITICAL**".chars().count()
        );
    }

    #[test]
    fn a_markdown_fence_carries_the_byte_a_backtick_run_uses() {
        let mut lexer = ConfigLexer::new(spec(crate::markdown::LANGUAGE));
        let (styles, state) = lexer.lex_line("```rust", LexState::Normal);
        assert_eq!(state, LexState::String('`'));
        assert!(styles.iter().all(|&s| s == crate::markdown::CODE));
        // The state survives the byte the document stores it as.
        let again = LexState::from_u8(state.to_u8());
        let (styles, state) = lexer.lex_line("closes here", again);
        assert_eq!(state, LexState::String('`'));
        assert!(styles.iter().all(|&s| s == crate::markdown::CODE));
    }

    /// The languages whose entry declares no token class, so they are prose.
    ///
    /// Written out rather than derived, so that adding a language with nothing
    /// to recognise is a decision somebody makes here and not an accident: the
    /// test below holds this list against the table, and the walk that paints
    /// punctuation never sees these. Markdown is not on it because it has a
    /// lexer of its own ([`crate::markdown`]); nor are the error list and
    /// MS-DOS Style, for the same reason.
    const PROSE: [&str; 4] = [
        "Diff",
        "Intel HEX",
        "S-Record",
        "Tektronix extended HEX",
    ];

    #[test]
    fn the_prose_languages_are_the_ones_that_declare_nothing() {
        let mut table: Vec<&str> = crate::lang::LANGS
            .iter()
            .filter(|spec| spec.keywords.is_empty() && spec.line.is_empty() && spec.quotes.is_empty())
            .map(|spec| spec.name)
            .filter(|name| {
                *name != crate::errorlist::LANGUAGE
                    && *name != crate::nfo::LANGUAGE
                    && *name != crate::markdown::LANGUAGE
            })
            .collect();
        table.sort_unstable();
        let mut listed = PROSE.to_vec();
        listed.sort_unstable();
        assert_eq!(table, listed);
    }

    #[test]
    fn a_prose_language_paints_no_punctuation() {
        // The row that made Markdown look scrambled: sixteen of its seventy-two
        // characters wore a colour when the walk painted code.
        let text = "| **CRITICAL** | Reachable abort (panic = abort), 60,237 lines |";
        for name in PROSE {
            let mut lexer = ConfigLexer::new(spec(name));
            let (styles, state) = lexer.lex_line(text, LexState::Normal);
            assert_eq!(state, LexState::Normal, "{name}");
            assert_eq!(styles.len(), text.chars().count(), "{name}");
            let painted: String = text
                .chars()
                .zip(&styles)
                .filter(|(_, style)| **style != style::DEFAULT)
                .map(|(c, _)| c)
                .collect();
            assert_eq!(painted, "", "{name} painted {painted:?}");
        }
    }

    #[test]
    fn every_language_with_keywords_paints_one_of_its_own() {
        // A table entry whose words never match is a language that highlights
        // nothing, which is the same class of surprise as one that highlights
        // everything. The first word of the entry is the cheapest witness.
        //
        // A language with a region -- PHP, HTML, a page's JavaScript -- is
        // skipped: its words only apply inside the region, and this test has no
        // way to spell the opener. `every_region_lexes_every_part_of_the_file_
        // without_panicking` walks those instead.
        for spec in crate::lang::LANGS.iter() {
            if crate::embedded::embedding(spec.name).is_some() {
                continue;
            }
            let Some(word) = spec.keywords.first() else {
                continue;
            };
            let mut lexer = ConfigLexer::new(spec);
            let (styles, _) = lexer.lex_line(word, LexState::Normal);
            assert_eq!(styles.len(), word.chars().count(), "{}", spec.name);
            assert!(
                styles.iter().all(|&style| style != style::DEFAULT),
                "{} does not paint its own keyword {word:?}",
                spec.name
            );
        }
    }
}
