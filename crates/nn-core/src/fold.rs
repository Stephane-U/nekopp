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

//! Fold level computation.
//!
//! Fold levels are derived, not stored in the file: a folder walks the document
//! once and writes a level per line. The levels use Scintilla's bit layout so the
//! renderer can ask the same questions it would ask of Scintilla — is this line a
//! block header, is it blank, how deep is it.
//!
//! The brace folder reads the style array the highlighter already produced, so a
//! `{` inside a string or a comment does not open a block. That is the whole
//! reason folding runs after highlighting rather than during lexing.
//!
//! A user-defined language has words of its own instead of braces, and
//! [`UdlFolder`] is the folder driven by them. It reads the same style array for
//! the same reason, and it reads a document's own comment styles to tell a word
//! in the code from a word in a comment.

use crate::document::{
    fold_number, Document, FoldLevel, FOLD_LEVEL_BASE, FOLD_LEVEL_HEADERFLAG, FOLD_LEVEL_WHITEFLAG,
};
use crate::highlighter::MAX_LINE_CHARS;
use crate::lexer::style;
use crate::udl::{is_word_char, FoldSide, FoldWords, Udl};

/// Computes fold levels for brace-delimited languages.
#[derive(Debug, Default, Clone, Copy)]
pub struct BraceFolder;

impl BraceFolder {
    /// Rewrites every fold level in `doc`.
    ///
    /// Styles must already be up to date; run the highlighter first.
    pub fn apply(&self, doc: &mut Document) {
        self.run(doc, 0, false);
    }

    /// Rewrites fold levels from `start` down, stopping once the levels converge
    /// with what is already stored.
    ///
    /// This is the same trick the highlighter uses: a line's fold level depends
    /// only on the depth it starts at and its own text, so once a line comes out
    /// unchanged everything below it is still correct. Typing inside a function
    /// therefore costs a handful of lines, not the whole file.
    pub fn apply_from(&self, doc: &mut Document, start: usize) {
        self.run(doc, start, true);
    }

    /// Rewrites the fold levels of `count` lines from `start`, and stops there.
    ///
    /// The counterpart of `Highlighter::highlight_lines`: the page that is on
    /// screen is folded when it is shown, and the lines below it are folded when
    /// they are reached. A fresh document looks converged to [`apply_from`] --
    /// every level and depth is the base one -- so the converge trick cannot be
    /// what fills the page in.
    pub fn apply_lines(&self, doc: &mut Document, start: usize, count: usize) {
        let lines = doc.len_lines();
        if lines == 0 || count == 0 {
            return;
        }
        let line = start.min(lines - 1);
        let end = line.saturating_add(count).min(lines);
        let depth = self.walk(doc, line, end, false);
        // The depth this walk ended at belongs to the line after the range, so
        // the page that follows starts where this one stopped.
        if end < lines {
            doc.set_fold_depth(end, depth);
        }
    }

    /// The shared walk. `converge` is off for a full pass, because a fresh
    /// document already looks converged: every level is the base level and every
    /// depth is zero.
    fn run(&self, doc: &mut Document, start: usize, converge: bool) {
        let lines = doc.len_lines();
        if lines == 0 {
            return;
        }
        self.walk(doc, start.min(lines - 1), lines, converge);
    }

    /// Reads `start..end` a block of lines at a time, writing each line's level
    /// and the depth it starts at, and answers the depth the walk ended at.
    ///
    /// A block, not a line: the rope answers a line lookup with a walk of its own
    /// tree, which measured 341 ns a line on a fifteen megabyte file -- 191 ms
    /// for a pass over every line, before a single character was read. The lines
    /// of a block come out of one slice of the rope for the price of the copy.
    ///
    /// The two bounds on the block pull against each other: enough lines that the
    /// per-block lookups disappear, few enough bytes that a file of very long
    /// lines does not copy a megabyte to read one of them.
    fn walk(&self, doc: &mut Document, start: usize, end: usize, converge: bool) -> FoldLevel {
        const BLOCK_LINES: usize = 4096;
        const BLOCK_BYTES: usize = 256 * 1024;

        let mut depth = doc.fold_depth(start);
        let mut line = start;
        let mut block = String::new();
        while line < end {
            let mut block_end = line;
            let mut bytes = 0usize;
            while block_end < end
                && block_end - line < BLOCK_LINES
                && (block_end == line || bytes < BLOCK_BYTES)
            {
                bytes += doc.line_len(block_end) + 1;
                block_end += 1;
            }
            doc.copy_lines(line, block_end, &mut block);
            let mut index = line;
            let mut rest: &str = &block;
            while index < block_end {
                // The line's terminator comes with it, as it did when the scan
                // read the line from the rope: a newline is white space to both
                // readers, and leaving it out would move the ceiling by one.
                let (text, tail) = match rest.split_once('\n') {
                    Some((text, tail)) => (&rest[..text.len() + 1], tail),
                    None => (rest, ""),
                };
                let (level, end_depth) = self.scan_line(doc, index, text, depth);
                let converged = converge
                    && index > start
                    && doc.fold_depth(index) == depth
                    && doc.fold_level(index) == level;
                doc.set_fold_level(index, level);
                doc.set_fold_depth(index, depth);
                depth = end_depth;
                if converged {
                    return depth;
                }
                rest = tail;
                index += 1;
            }
            line = block_end;
        }
        depth
    }

    /// The fold level of `line` and the depth the next line starts at.
    ///
    /// `text` is the line as the walk read it, terminator included.
    fn scan_line(
        &self,
        doc: &Document,
        line: usize,
        text: &str,
        start_depth: FoldLevel,
    ) -> (FoldLevel, FoldLevel) {
        let styles = doc.line_styles(line);
        let mut depth = start_depth;
        let mut first_code: Option<char> = None;
        let mut blank = true;

        // Read as far as the ceiling and no further, which is the highlighter's
        // rule for the same reason: the cost of a line is its length, and a file
        // that is *one* line -- a minified bundle, a JSON dump -- made every
        // keystroke scan the whole document here, because the edited line is the
        // document. A brace past the ceiling is not counted, so a block opened
        // there is not folded; nobody reads a line that long, and the fold it
        // would have made is thousands of columns off the screen.
        //
        // An ASCII line is read as bytes: the characters of a line that arrived
        // as a `&str` are its bytes, and the decode back to `char` was most of
        // what a line cost this walk.
        //
        // The styles come along with the bytes when the two are the same length,
        // which is the state of a line the highlighter has just written: zipped,
        // neither slice is bounds-checked per character, and that check was a
        // third of what the walk cost. A line whose styling is shorter than it --
        // an edit the highlighter has not reached yet -- keeps the indexing,
        // because the characters past the styles still count towards `blank`.
        if !text.is_ascii() {
            for (i, ch) in text.chars().take(MAX_LINE_CHARS).enumerate() {
                if !ch.is_whitespace() {
                    blank = false;
                }
                let style = styles.get(i).copied().unwrap_or(style::DEFAULT);
                if style == style::STRING || style == style::COMMENT {
                    continue;
                }
                if first_code.is_none() && !ch.is_whitespace() {
                    first_code = Some(ch);
                }
                match ch {
                    '{' => depth = depth.saturating_add(1),
                    '}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
        } else if styles.len() >= text.len() {
            for (&byte, &style) in text.as_bytes().iter().take(MAX_LINE_CHARS).zip(styles) {
                if !byte.is_ascii_whitespace() {
                    blank = false;
                }
                if style == style::STRING || style == style::COMMENT {
                    continue;
                }
                if first_code.is_none() && !byte.is_ascii_whitespace() {
                    first_code = Some(char::from(byte));
                }
                match byte {
                    b'{' => depth = depth.saturating_add(1),
                    b'}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
        } else {
            for (i, &byte) in text.as_bytes().iter().take(MAX_LINE_CHARS).enumerate() {
                if !byte.is_ascii_whitespace() {
                    blank = false;
                }
                let style = styles.get(i).copied().unwrap_or(style::DEFAULT);
                if style == style::STRING || style == style::COMMENT {
                    continue;
                }
                if first_code.is_none() && !byte.is_ascii_whitespace() {
                    first_code = Some(char::from(byte));
                }
                match byte {
                    b'{' => depth = depth.saturating_add(1),
                    b'}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
        }

        // A line that closes a block belongs to the outer level, so the closing
        // brace lines up with the line that opened it.
        let base = if first_code == Some('}') {
            start_depth.saturating_sub(1)
        } else {
            start_depth
        };
        let mut level = FOLD_LEVEL_BASE + base;
        if depth > start_depth {
            level |= FOLD_LEVEL_HEADERFLAG;
        }
        if blank {
            level |= FOLD_LEVEL_WHITEFLAG;
        }
        (level, depth)
    }
}

/// A folder that never folds anything, for plain text.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoFolder;

impl NoFolder {
    /// Resets every fold level to the base.
    pub fn apply(&self, doc: &mut Document) {
        let levels = vec![FOLD_LEVEL_BASE; doc.len_lines()];
        doc.set_fold_levels(&levels);
    }
}

/// The depth a line sits at, ignoring the flag bits.
pub fn depth_of(level: FoldLevel) -> FoldLevel {
    fold_number(level).saturating_sub(FOLD_LEVEL_BASE)
}

/// One folding word, ready to compare against a line.
#[derive(Debug, Clone)]
struct FoldWord {
    parts: Vec<Vec<char>>,
    side: FoldSide,
}

/// A folder driven by a user-defined language's own folding words.
///
/// Notepad++ 2.1 gives a language three sets of them, and this reads all three:
/// two in the code and one in a comment. Each set has a word that opens a block,
/// one that closes it and opens the next in its place -- a middle, which is what
/// an `else` is -- and one that closes it. The two code sets differ in where a
/// word is read from: a code 1 word is found wherever it stands, even glued to
/// the character before or after it (`{` right after a `)`), while a code 2 word
/// has to stand with whitespace on both sides, which is the reference's
/// `#ifdef UNICODE` example. The comment set is read only inside a comment and
/// takes the code 2 rule.
///
/// Folding is derived from a walk of the document and the styles the highlighter
/// has already written, exactly as [`BraceFolder`] is: a word inside a comment is
/// not a code word and a word in the code is not a comment word, so the styles
/// are what decides which set may answer. A word never matches half of a longer
/// word: a word made of letters needs an edge before it and after it, which is
/// the one place this is stricter than a plain search for the text.
///
/// A middle word closes the block above it and starts the next at the same level,
/// so the line carrying it sits where a closing word would -- at the outer level
/// -- with the header flag on. That is what a `} else {` does in a brace
/// language, and it means an `if` folds down to the line before its `elsif`
/// rather than to the line before its `end if`.
///
/// A line that opens a block and closes it again is a header and nothing else:
/// the reference's middle point on one line, with nothing under it to hide, so
/// the fold margin draws no marker.
///
/// Two switches are read from the definition. `allowFoldOfComments` makes a
/// comment that spans lines a foldable block of its own: the line it opens on is
/// a header, and the line it closes on sits at the outer level.
/// `foldCompact` -- on when the definition is silent -- decides whether the blank
/// lines just above a closing word are folded with the block; with it off they
/// stay on screen.
#[derive(Debug, Clone, Default)]
pub struct UdlFolder {
    code1: Vec<FoldWord>,
    code2: Vec<FoldWord>,
    comment: Vec<FoldWord>,
    /// Whether the language reads its words without regard to case.
    folds_case: bool,
    fold_comments: bool,
    fold_compact: bool,
}

impl UdlFolder {
    /// The folder a language's definition asks for.
    pub fn new(udl: &Udl) -> Self {
        let words = |set: &FoldWords| -> Vec<FoldWord> {
            let mut words = Vec::new();
            for side in [FoldSide::Open, FoldSide::Middle, FoldSide::Close] {
                for keyword in set.side(side) {
                    let parts: Vec<Vec<char>> = keyword
                        .parts
                        .iter()
                        .map(|part| part.chars().collect::<Vec<char>>())
                        .filter(|part| !part.is_empty())
                        .collect();
                    if !parts.is_empty() {
                        words.push(FoldWord { parts, side });
                    }
                }
            }
            // The longest word first, so `end if` wins over `end` where both
            // stand at the same place.
            words.sort_by_key(|word| {
                std::cmp::Reverse(word.parts.iter().map(Vec::len).sum::<usize>())
            });
            words
        };
        UdlFolder {
            code1: words(&udl.folding.code1),
            code2: words(&udl.folding.code2),
            comment: words(&udl.folding.comment),
            folds_case: !udl.case_sensitive,
            fold_comments: udl.fold_comments,
            fold_compact: udl.fold_compact,
        }
    }

    /// Whether the language names no folding word and folds no comment.
    pub fn is_empty(&self) -> bool {
        self.code1.is_empty()
            && self.code2.is_empty()
            && self.comment.is_empty()
            && !self.fold_comments
    }

    /// Rewrites every fold level in `doc`.
    ///
    /// Styles must already be up to date; run the highlighter first.
    pub fn apply(&self, doc: &mut Document) {
        self.run(doc, 0, false);
    }

    /// Rewrites fold levels from `start` down, stopping once the levels converge
    /// with what is already stored.
    pub fn apply_from(&self, doc: &mut Document, start: usize) {
        self.run(doc, start, true);
    }

    /// Rewrites the fold levels of `count` lines from `start`, and stops there.
    pub fn apply_lines(&self, doc: &mut Document, start: usize, count: usize) {
        let lines = doc.len_lines();
        if lines == 0 || count == 0 {
            return;
        }
        let mut line = start.min(lines - 1);
        let end = line.saturating_add(count).min(lines);
        let mut depth = doc.fold_depth(line);
        let mut in_comment = self.comment_open_before(doc, line);
        while line < end {
            let folded = self.scan_line(doc, line, depth, in_comment);
            doc.set_fold_level(line, folded.level);
            doc.set_fold_depth(line, depth);
            if folded.closes && !self.fold_compact {
                self.keep_blanks_out(doc, line, folded.level);
            }
            depth = folded.depth;
            in_comment = folded.in_comment;
            line += 1;
        }
        // The depth this walk ended at belongs to the line after the range, so
        // the page that follows starts where this one stopped.
        if line < lines {
            doc.set_fold_depth(line, depth);
        }
    }

    /// The shared walk, with the converge trick [`BraceFolder`] uses.
    ///
    /// The depth is the whole of the state a line needs: an opening word adds
    /// one, a closing word takes one away and a middle word does neither, so a
    /// walk resumed from a stored depth continues exactly as one that started at
    /// the top would.
    fn run(&self, doc: &mut Document, start: usize, converge: bool) {
        let lines = doc.len_lines();
        if lines == 0 {
            return;
        }
        let mut line = start.min(lines - 1);
        let mut depth = doc.fold_depth(line);
        let mut in_comment = self.comment_open_before(doc, line);
        while line < lines {
            let folded = self.scan_line(doc, line, depth, in_comment);
            let converged = converge
                && line > start
                && doc.fold_depth(line) == depth
                && doc.fold_level(line) == folded.level;
            doc.set_fold_level(line, folded.level);
            doc.set_fold_depth(line, depth);
            if folded.closes && !self.fold_compact {
                self.keep_blanks_out(doc, line, folded.level);
            }
            depth = folded.depth;
            in_comment = folded.in_comment;
            if converged {
                break;
            }
            line += 1;
        }
    }

    /// The fold level of `line`, the depth the next line starts at, and whether
    /// the line closes a block.
    fn scan_line(
        &self,
        doc: &Document,
        line: usize,
        start_depth: FoldLevel,
        in_comment: bool,
    ) -> Folded {
        let styles = doc.line_styles(line);
        // The same ceiling as the brace folder, and there it is a `Vec<char>` of
        // the line rather than a walk over it: a five megabyte line was twenty
        // megabytes of `char` per keystroke here.
        let chars: Vec<char> = doc.line_chars(line).take(MAX_LINE_CHARS).collect();
        let blank = chars.iter().all(|ch| ch.is_whitespace());
        let mut depth = start_depth;
        let mut level = start_depth;
        let mut settled = false;
        let mut opens = false;
        let mut closes = false;

        // A comment that spans lines, when the definition folds them: the line it
        // opens on is a header, and the line it closes on sits outside.
        let still_inside = ends_in_comment(doc, line, in_comment);
        if self.fold_comments {
            let was_inside = in_comment;
            if !was_inside && still_inside {
                opens = true;
                level = depth;
                settled = true;
                depth = depth.saturating_add(1);
            } else if was_inside && !still_inside {
                closes = true;
                level = depth.saturating_sub(1);
                settled = true;
                depth = depth.saturating_sub(1);
            }
        }

        let mut at = 0;
        while at < chars.len() {
            let in_comment = styles.get(at).copied().unwrap_or(style::DEFAULT) == style::COMMENT;
            let found = if in_comment {
                self.word_at(&chars, at, &self.comment, true)
            } else {
                // The code 1 set first, then the whitespace-anchored code 2 one:
                // a word that both name is read from code 1, which is where the
                // looser rule belongs.
                self.word_at(&chars, at, &self.code1, false)
                    .or_else(|| self.word_at(&chars, at, &self.code2, true))
            };
            let Some((end, side)) = found else {
                at += 1;
                continue;
            };
            match side {
                FoldSide::Open => {
                    if !settled {
                        level = depth;
                        settled = true;
                    }
                    opens = true;
                    depth = depth.saturating_add(1);
                }
                FoldSide::Middle => {
                    if !settled {
                        level = depth.saturating_sub(1);
                        settled = true;
                    }
                    opens = true;
                }
                FoldSide::Close => {
                    closes = true;
                    if !settled {
                        level = depth.saturating_sub(1);
                        settled = true;
                    }
                    depth = depth.saturating_sub(1);
                }
            }
            at = end;
        }

        let mut level = FOLD_LEVEL_BASE + level;
        if opens {
            level |= FOLD_LEVEL_HEADERFLAG;
        }
        if blank {
            level |= FOLD_LEVEL_WHITEFLAG;
        }
        Folded {
            level,
            depth,
            closes,
            in_comment: still_inside,
        }
    }

    /// The folding word at `at`, with the index just past it and its side.
    ///
    /// `spaced` is the code 2 rule: the word has to stand with whitespace on both
    /// sides. Both rules require a word of letters to stand as a word, which is
    /// what keeps `endless` from closing a block.
    fn word_at(
        &self,
        chars: &[char],
        at: usize,
        words: &[FoldWord],
        spaced: bool,
    ) -> Option<(usize, FoldSide)> {
        for word in words {
            let Some(end) = match_parts(chars, at, &word.parts, self.folds_case) else {
                continue;
            };
            if !stands_alone(chars, at, end, &word.parts) {
                continue;
            }
            if spaced {
                let after_space = at == 0 || chars[at - 1].is_whitespace();
                let before_space = end >= chars.len() || chars[end].is_whitespace();
                if !(after_space && before_space) {
                    continue;
                }
            }
            return Some((end, word.side));
        }
        None
    }

    /// Moves the blank lines just above `line` out of the block it closes.
    ///
    /// The definition asked for it: with `foldCompact` off, folding a block hides
    /// its text and leaves the blank lines above the closing word on screen.
    fn keep_blanks_out(&self, doc: &mut Document, line: usize, level: FoldLevel) {
        let outer = fold_number(level) | FOLD_LEVEL_WHITEFLAG;
        let mut above = line;
        while above > 0 {
            above -= 1;
            let text: Vec<char> = doc.line_chars(above).collect();
            if !text.iter().all(|ch| ch.is_whitespace()) {
                break;
            }
            doc.set_fold_level(above, outer);
        }
    }
}

impl UdlFolder {
    /// Whether a comment is open when `line` starts.
    ///
    /// The first line of a page has no line above it in the walk, so the answer
    /// is read from the styles the highlighter wrote. A run of empty lines says
    /// nothing, and the first line above with any text answers for all of them.
    fn comment_open_before(&self, doc: &Document, line: usize) -> bool {
        if !self.fold_comments || line == 0 {
            return false;
        }
        comment_open_at(doc, line - 1)
    }
}

/// What one line came to.
struct Folded {
    /// The level to write.
    level: FoldLevel,
    /// The depth the next line starts at.
    depth: FoldLevel,
    /// Whether the line closes a block or a comment.
    closes: bool,
    /// Whether a comment is still open at the end of it.
    in_comment: bool,
}

/// Whether the word at `start..end` stands as a word of its own.
///
/// A part made of letters has to end where a word ends, and to begin where one
/// begins: `endif` is not the word `end` followed by `if`. A part made of
/// punctuation -- `{`, `#ifdef`'s `#` -- is matched as it stands, which is what
/// lets a code 1 word sit glued to the character beside it.
fn stands_alone(chars: &[char], start: usize, end: usize, parts: &[Vec<char>]) -> bool {
    let left = parts
        .first()
        .and_then(|part| part.first())
        .is_some_and(|ch| is_word_char(*ch));
    if left && start > 0 && is_word_char(chars[start - 1]) {
        return false;
    }
    let right = parts
        .last()
        .and_then(|part| part.last())
        .is_some_and(|ch| is_word_char(*ch));
    !(right && end < chars.len() && is_word_char(chars[end]))
}

/// The index just past `parts` when every part stands at `at`, separated by
/// whitespace the way a multi-part keyword is written.
fn match_parts(chars: &[char], at: usize, parts: &[Vec<char>], folds_case: bool) -> Option<usize> {
    let mut end = at;
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            let gap = end;
            while chars.get(end).is_some_and(|ch| ch.is_whitespace()) {
                end += 1;
            }
            if end == gap {
                return None;
            }
        }
        let run = chars.get(end..end + part.len())?;
        let same = run.iter().zip(part).all(|(&a, &b)| {
            if folds_case {
                a.eq_ignore_ascii_case(&b)
            } else {
                a == b
            }
        });
        if !same {
            return None;
        }
        end += part.len();
    }
    Some(end)
}

/// Whether a comment is still open at the end of `line`.
///
/// A block comment's style runs to the end of every line it covers, so the last
/// style byte is the answer. An empty line carries no style byte at all, and
/// neither opens nor closes a comment, so the answer is what the line before it
/// left.
fn ends_in_comment(doc: &Document, line: usize, in_comment: bool) -> bool {
    match doc.line_styles(line).last() {
        Some(&last) => last == style::COMMENT,
        None => in_comment,
    }
}

/// Whether a comment is open after `line`, found by walking back over the empty
/// lines that say nothing themselves.
fn comment_open_at(doc: &Document, line: usize) -> bool {
    let mut line = line;
    loop {
        match doc.line_styles(line).last() {
            Some(&last) => return last == style::COMMENT,
            None if line == 0 => return false,
            None => line -= 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::is_fold_header;
    use crate::highlighter::Highlighter;
    use crate::lexer::CLikeLexer;
    use crate::udl::Udl;

    fn folded(text: &str) -> Document {
        let mut doc = Document::from_text(text);
        let mut hl = Highlighter::new(Box::new(CLikeLexer));
        hl.highlight_all(&mut doc);
        BraceFolder.apply(&mut doc);
        doc
    }

    #[test]
    fn a_brace_block_is_a_header() {
        let doc = folded("fn main() {\n    body();\n}\n");
        assert!(is_fold_header(doc.fold_level(0)));
        assert!(!is_fold_header(doc.fold_level(1)));
        assert_eq!(doc.fold_end(0), 1);
    }

    #[test]
    fn a_line_past_the_ceiling_is_not_scanned_for_braces() {
        // The cost of a line is its length, and a file that is one line made
        // every keystroke scan the whole document: the ceiling is where the walk
        // stops. A `{` in the part nobody can read is not counted, so the line
        // below it starts at the depth the long line started at.
        let long = format!("const x = {}; {{", "x".repeat(MAX_LINE_CHARS));
        let doc = folded(&format!("{long}\nbody();\n"));
        assert_eq!(depth_of(doc.fold_level(0)), 0, "the head is still read");
        assert!(!is_fold_header(doc.fold_level(0)), "the brace past the ceiling was counted");
        assert_eq!(depth_of(doc.fold_level(1)), 0, "the line below starts where it began");
    }

    #[test]
    fn nested_blocks_nest() {
        let doc = folded("a {\nb {\nc\n}\n}\n");
        assert_eq!(depth_of(doc.fold_level(0)), 0);
        assert_eq!(depth_of(doc.fold_level(1)), 1);
        assert_eq!(depth_of(doc.fold_level(2)), 2);
        assert_eq!(depth_of(doc.fold_level(3)), 1);
        assert_eq!(depth_of(doc.fold_level(4)), 0);
        assert_eq!(doc.fold_end(0), 3);
        assert_eq!(doc.fold_end(1), 2);
    }

    #[test]
    fn braces_in_strings_and_comments_do_not_count() {
        let doc = folded("let s = \"{\";\n// {\nlet t = 1;\n");
        assert!(!is_fold_header(doc.fold_level(0)));
        assert!(!is_fold_header(doc.fold_level(1)));
        assert_eq!(depth_of(doc.fold_level(2)), 0);
    }

    #[test]
    fn a_closing_line_sits_at_the_outer_level() {
        let doc = folded("a {\nb\n}\n");
        assert_eq!(depth_of(doc.fold_level(2)), 0);
    }

    #[test]
    fn a_fold_that_spans_a_block_boundary_holds_its_depth_across_it() {
        // The walk reads the document a block of lines at a time, and the lines
        // either side of where one block ends are the ones a mistake in the
        // block's text would move. A block boundary is not a line boundary: the
        // depth runs through it.
        let text = format!("{{\n{}}}\n", "x\n".repeat(4096));
        let doc = folded(&text);
        assert!(is_fold_header(doc.fold_level(0)));
        for line in [1usize, 4095, 4096] {
            assert_eq!(
                depth_of(doc.fold_level(line)),
                1,
                "line {line} of {}",
                doc.len_lines()
            );
        }
        // The closing line sits at the outer level, on the far side of the same
        // boundary: it is 4096 that ends the first block, not the last line.
        assert_eq!(depth_of(doc.fold_level(4097)), 0);
    }

    #[test]
    fn a_block_of_lines_the_rope_holds_in_many_pieces_still_folds() {
        // A block stops at a quarter of a megabyte however few lines that is, so
        // a file of very long lines is read a line at a time: the depth has to
        // run through those blocks the same way.
        let long = "x".repeat(200 * 1024);
        let text = format!("{{\n{long}\n{long}\n{long}\n}}\n");
        let doc = folded(&text);
        assert!(is_fold_header(doc.fold_level(0)));
        assert_eq!(depth_of(doc.fold_level(2)), 1);
        assert_eq!(depth_of(doc.fold_level(3)), 1);
        assert_eq!(depth_of(doc.fold_level(4)), 0);
    }

    #[test]
    fn blank_lines_are_flagged() {
        let doc = folded("a {\n\n}\n");
        assert!(crate::document::is_fold_white(doc.fold_level(1)));
    }

    #[test]
    fn folding_hides_the_block_body() {
        let mut doc = folded("a {\nb\nc\n}\nd\n");
        assert_eq!(doc.visible_line_count(), 6);
        doc.fold(0);
        // The closing brace sits at the outer level, so it stays visible.
        assert_eq!(doc.visible_line_count(), 4);
        assert_eq!(doc.line_of_row(0), 0);
        assert_eq!(doc.line_of_row(1), 3);
        assert!(doc.is_hidden(1));
        assert!(!doc.is_hidden(0));
    }

    #[test]
    fn unfolding_restores_every_line() {
        let mut doc = folded("a {\nb\n}\n");
        doc.fold(0);
        doc.unfold(0);
        assert_eq!(doc.visible_line_count(), 4);
        assert_eq!(doc.row_of_line(1), Some(1));
    }

    #[test]
    fn reveal_line_expands_the_hiding_block() {
        let mut doc = folded("a {\nb\nc\n}\n");
        doc.fold(0);
        assert!(doc.is_hidden(2));
        doc.reveal_line(2);
        assert!(!doc.is_hidden(2));
    }

    #[test]
    fn fold_all_and_unfold_all_round_trip() {
        let mut doc = folded("a {\nb {\nc\n}\n}\n");
        doc.fold_all();
        assert_eq!(doc.visible_line_count(), 3);
        doc.unfold_all();
        assert_eq!(doc.visible_line_count(), 6);
    }

    #[test]
    fn editing_keeps_the_row_map_consistent() {
        let mut doc = folded("a {\nb\n}\n");
        doc.fold(0);
        assert_eq!(doc.visible_line_count(), 3);
        doc.insert(doc.len_chars(), "x\n");
        assert_eq!(doc.visible_line_count(), 4);
    }

    #[test]
    fn incremental_folding_matches_a_full_pass() {
        let mut doc = folded("a {\nb {\nc\n}\n}\nd {\ne\n}\n");
        let full: Vec<FoldLevel> = doc.fold_levels().to_vec();

        // Insert a line inside the first block and fold from there.
        let at = doc.line_to_char(2);
        doc.insert(at, "x {\n}\n");
        let mut hl = Highlighter::new(Box::new(CLikeLexer));
        hl.highlight_from(&mut doc, 2);
        BraceFolder.apply_from(&mut doc, 2);

        let mut reference = doc.clone();
        BraceFolder.apply(&mut reference);
        assert_eq!(doc.fold_levels(), reference.fold_levels());
        assert_ne!(doc.fold_levels(), full.as_slice());
    }

    #[test]
    fn a_page_of_folds_is_written_without_walking_the_file() {
        // A block whose header is on the page and whose body is not.
        let mut doc = Document::from_text("zero\nopen {\nbody\nbody\nclose\n}\nafter\n");
        let mut hl = Highlighter::new(Box::new(CLikeLexer));
        hl.highlight_lines(&mut doc, 1, 2);
        BraceFolder.apply_lines(&mut doc, 1, 2);
        // The page's header is a header, and the body it opened is one level in
        // even though neither line was scanned.
        assert!(doc.is_foldable(1), "the page's block was not folded");
        assert!(doc.fold_depth(3) > doc.fold_depth(0), "the depth was not carried"); 
        // A line past the page was not written at all.
        assert_eq!(doc.fold_level(5), FOLD_LEVEL_BASE);
    }

    #[test]
    fn no_folder_clears_every_level() {
        let mut doc = folded("a {\nb\n}\n");
        NoFolder.apply(&mut doc);
        assert!(!is_fold_header(doc.fold_level(0)));
    }
    /// The manual's C++ shape: braces in code 1, preprocessor words and an
    /// `if`/`elsif` block in code 2, and `@region`/`@end` in a comment.
    const BLOCKS: &str = r#"<UserLang name="Blocks" ext="blk">
        <Settings>
            <Global caseIgnored="no" allowFoldOfComments="no" foldCompact="yes" forcePureLC="0" decimalSeparator="0" />
        </Settings>
        <KeywordLists>
            <Keywords name="Comments">00// 01 02 03/* 04*/</Keywords>
            <Keywords name="Folders in code1, open">{</Keywords>
            <Keywords name="Folders in code1, close">}</Keywords>
            <Keywords name="Folders in code2, open">#ifdef if begin</Keywords>
            <Keywords name="Folders in code2, middle">#else elsif</Keywords>
            <Keywords name="Folders in code2, close">#endif "end if" end</Keywords>
            <Keywords name="Folders in comment, open">@region</Keywords>
            <Keywords name="Folders in comment, close">@end</Keywords>
        </KeywordLists>
    </UserLang>"#;

    fn blocks() -> Udl {
        Udl::parse(BLOCKS).remove(0)
    }

    /// A document highlighted and folded by a definition.
    fn udl_folded(udl: &Udl, text: &str) -> Document {
        let mut doc = Document::from_text(text);
        let mut hl = Highlighter::new(Box::new(udl.lexer()));
        hl.highlight_all(&mut doc);
        UdlFolder::new(udl).apply(&mut doc);
        doc
    }

    #[test]
    fn a_code1_word_opens_a_block_wherever_it_stands() {
        // The brace is glued to the `)` and the word still counts: that is what
        // the reference calls a forward search.
        let doc = udl_folded(&blocks(), "fn a() {\nbody\n}\n");
        assert!(is_fold_header(doc.fold_level(0)), "{:?}", doc.fold_levels());
        assert_eq!(depth_of(doc.fold_level(1)), 1);
        assert_eq!(depth_of(doc.fold_level(2)), 0);
        assert_eq!(doc.fold_end(0), 1);
    }

    #[test]
    fn a_code2_word_has_to_stand_between_spaces() {
        let udl = blocks();
        let doc = udl_folded(&udl, "#ifdef X\nbody\n#endif\n");
        assert!(is_fold_header(doc.fold_level(0)));
        assert_eq!(doc.fold_end(0), 1);
        // The same word glued to what stands beside it is not a folding word:
        // the reference's own `#ifdef UNICODE` example.
        for text in ["x#ifdef X\nbody\n#endif\n", "#ifdefX\nbody\n#endif\n"] {
            let doc = udl_folded(&udl, text);
            assert!(
                doc.fold_levels().iter().all(|&level| !is_fold_header(level)),
                "{text}"
            );
        }
    }

    #[test]
    fn a_middle_closes_one_block_and_opens_the_next() {
        let doc = udl_folded(&blocks(), "if a\nb\nelsif c\nd\nend if\ne\n");
        let levels = doc.fold_levels();
        // The `if`, the `elsif` and the `end if` all sit at the outer level, and
        // each of the two bodies is one deeper.
        assert!(is_fold_header(levels[0]));
        assert_eq!(depth_of(levels[1]), 1);
        assert!(is_fold_header(levels[2]), "the middle is a header");
        assert_eq!(depth_of(levels[2]), 0);
        assert_eq!(depth_of(levels[3]), 1);
        assert!(!is_fold_header(levels[4]));
        assert_eq!(depth_of(levels[4]), 0);
        assert_eq!(depth_of(levels[5]), 0);
        assert_eq!(doc.fold_end(0), 1);
        assert_eq!(doc.fold_end(2), 3);
    }

    #[test]
    fn a_folding_word_never_matches_half_a_longer_word() {
        let doc = udl_folded(&blocks(), "if a\nendless\nend if\n");
        // `endless` is not `end`, so the body runs over it.
        assert_eq!(depth_of(doc.fold_level(1)), 1);
        assert_eq!(depth_of(doc.fold_level(2)), 0);
    }

    #[test]
    fn a_comment_word_folds_only_inside_a_comment() {
        let udl = blocks();
        let doc = udl_folded(&udl, "// @region a\nx\n// @end\ny\n");
        assert!(is_fold_header(doc.fold_level(0)));
        assert_eq!(depth_of(doc.fold_level(1)), 1);
        assert_eq!(depth_of(doc.fold_level(2)), 0);
        // The same words in the code are not folding words at all.
        let doc = udl_folded(&udl, "@region a\nx\n@end\ny\n");
        assert!(doc
            .fold_levels()
            .iter()
            .all(|&level| !is_fold_header(level)));
    }

    #[test]
    fn a_multiline_comment_folds_when_the_definition_allows_it() {
        let text = "/* a\nb\nc */ x\ny\n";
        let allowed = BLOCKS.replace(r#"allowFoldOfComments="no""#, r#"allowFoldOfComments="yes""#);
        let doc = udl_folded(&Udl::parse(&allowed).remove(0), text);
        assert!(is_fold_header(doc.fold_level(0)), "{:?}", doc.fold_levels());
        assert_eq!(depth_of(doc.fold_level(1)), 1);
        assert_eq!(depth_of(doc.fold_level(2)), 0);
        assert_eq!(doc.fold_end(0), 1);
        // With the switch off the comment is not a block of its own.
        let doc = udl_folded(&blocks(), text);
        assert!(doc
            .fold_levels()
            .iter()
            .all(|&level| !is_fold_header(level)));
    }

    #[test]
    fn a_blank_line_inside_a_comment_does_not_close_it() {
        let allowed = BLOCKS.replace(r#"allowFoldOfComments="no""#, r#"allowFoldOfComments="yes""#);
        let doc = udl_folded(&Udl::parse(&allowed).remove(0), "/* a\n\nb\nc */ x\ny\n");
        assert!(is_fold_header(doc.fold_level(0)), "{:?}", doc.fold_levels());
        assert_eq!(depth_of(doc.fold_level(1)), 1, "the blank line is inside");
        assert_eq!(depth_of(doc.fold_level(2)), 1);
        assert_eq!(depth_of(doc.fold_level(3)), 0);
        assert_eq!(doc.fold_end(0), 2);
    }

    #[test]
    fn folding_a_block_hides_its_body() {
        let mut doc = udl_folded(&blocks(), "if a\nb\nc\nend if\nd\n");
        assert_eq!(doc.visible_line_count(), 6);
        doc.fold(0);
        // The body of the block is hidden and its closing word stays on screen,
        // as a brace language's closing brace does.
        assert_eq!(doc.visible_line_count(), 4);
        assert_eq!(doc.line_of_row(0), 0);
        assert_eq!(doc.line_of_row(1), 3);
        doc.unfold_all();
        assert_eq!(doc.visible_line_count(), 6);
    }

    #[test]
    fn a_definition_that_does_not_fold_blanks_leaves_them_visible() {
        let text = "if a\nb\n\nend if\n";
        let compact = udl_folded(&blocks(), text);
        assert_eq!(compact.fold_end(0), 2);
        let loose = BLOCKS.replace(r#"foldCompact="yes""#, r#"foldCompact="no""#);
        let loose = udl_folded(&Udl::parse(&loose).remove(0), text);
        assert_eq!(loose.fold_end(0), 1, "{:?}", loose.fold_levels());
        assert!(crate::document::is_fold_white(loose.fold_level(2)));
    }

    #[test]
    fn a_definition_with_no_words_folds_nothing() {
        let udl = Udl::parse(r#"<UserLang name="Plain" ext="txt" />"#).remove(0);
        let folder = UdlFolder::new(&udl);
        assert!(folder.is_empty());
        let doc = udl_folded(&udl, "a {\nb\n}\n");
        assert!(doc
            .fold_levels()
            .iter()
            .all(|&level| fold_number(level) == FOLD_LEVEL_BASE));
    }

    #[test]
    fn an_incremental_page_matches_a_full_pass() {
        let udl = blocks();
        let mut doc = udl_folded(&udl, "if a\nb\nend if\nif c\nd\nend if\n");
        let at = doc.line_to_char(2);
        doc.insert(at, "if x\ny\nend if\n");
        let mut hl = Highlighter::new(Box::new(udl.lexer()));
        hl.highlight_from(&mut doc, 2);
        UdlFolder::new(&udl).apply_from(&mut doc, 2);

        let mut reference = doc.clone();
        UdlFolder::new(&udl).apply(&mut reference);
        assert_eq!(doc.fold_levels(), reference.fold_levels());
        assert!(is_fold_header(doc.fold_level(2)));
    }

    #[test]
    fn a_page_of_a_udl_file_is_written_without_walking_the_rest() {
        let udl = blocks();
        let mut doc = Document::from_text("zero\nif a\nbody\nbody\nend if\nafter\n");
        let mut hl = Highlighter::new(Box::new(udl.lexer()));
        hl.highlight_lines(&mut doc, 1, 2);
        UdlFolder::new(&udl).apply_lines(&mut doc, 1, 2);
        assert!(doc.is_foldable(1), "{:?}", doc.fold_levels());
        assert_eq!(doc.fold_depth(3), doc.fold_depth(1) + 1);
        // A line past the page was not written at all.
        assert_eq!(doc.fold_level(5), FOLD_LEVEL_BASE);
    }

}
