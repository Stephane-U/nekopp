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

//! Finding and replacing.
//!
//! The document addresses text by character index, but every fast string search
//! in Rust works on bytes. Rather than convert the whole document up front — a
//! four-byte-per-character allocation on every keystroke in the find bar — the
//! matches are found in bytes and translated to characters in a single forward
//! pass, which is O(n) regardless of how many matches there are.
//!
//! A [`Search`] is compiled once and reused. Compiling a regex per keystroke
//! would dominate the cost of searching a small file.
//!
//! Two engines read a regular expression. A pattern that spells a lookaround
//! assertion, an atomic group or a possessive repeat is compiled by
//! [`crate::backtrack`], which is a backtracking matcher and can therefore be
//! told how to reach a match as well as which strings it accepts; everything
//! else is compiled by the `regex` crate, whose linear scan is what makes a
//! plain search cheap. The choice is made from the text of the pattern, so a
//! reader can see which engine read theirs, and the row that wanted the three
//! constructs -- the manual's own worked examples use them -- is what put the
//! second engine here.

use std::ops::Range;

use crate::backtrack;
use crate::document::Document;
use crate::replace;
use crate::editor::Editor;
use crate::word::WordChars;

/// How many matches a step looks at before giving up.
///
/// A step only needs the match it lands on, but finding one means listing what
/// is there, and the list is the cost. The cap is the same for both front-ends
/// so that a document with millions of hits answers them alike.
pub const STEP_LIMIT: usize = 100_000;

/// The next match of `needle` at or after `from`, or before it going backwards.
///
/// Wraps at the ends, which is what every editor's Find Next does: a search that
/// stopped at the last match would make the user scroll back to the top by hand.
///
/// Both front-ends step from the selection this way -- the window's Select and
/// Find, its volatile find, and the terminal's two rows -- so the wrapping rule
/// is written once here rather than twice.
pub fn next_match(
    editor: &Editor,
    needle: &str,
    from: usize,
    forward: bool,
) -> Option<Range<usize>> {
    let all = editor.find_all(needle, STEP_LIMIT);
    if all.is_empty() {
        return None;
    }
    if forward {
        all.iter()
            .find(|range| range.start >= from)
            .or_else(|| all.first())
            .cloned()
    } else {
        all.iter()
            .rev()
            .find(|range| range.end <= from)
            .or_else(|| all.last())
            .cloned()
    }
}

/// How to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchOptions {
    /// Distinguish upper from lower case.
    pub case_sensitive: bool,
    /// Only match when the hit is not part of a longer word.
    pub whole_word: bool,
    /// How the pattern itself is read.
    pub mode: SearchMode,
    /// In [`SearchMode::Regex`], let `.` match a newline.
    ///
    /// Off is the default, and it is Notepad++'s ". matches newline" checkbox:
    /// with it off a pattern cannot cross a line ending by accident, which is
    /// what a search almost always wants.
    pub dot_matches_newline: bool,
}

/// How a pattern is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMode {
    /// Literal text, `*` and `\` being nothing but characters.
    #[default]
    Normal,
    /// Literal text with escapes: `\n`, `\r`, `\t`, `\0`, `\\`, `\xHH` and
    /// `\uHHHH`. Notepad++ calls this Extended, and it is how a pattern ever
    /// contains a tab or a line ending without being a regular expression.
    Extended,
    /// A regular expression.
    Regex,
}

impl SearchMode {
    /// The word a settings file stores for this mode.
    ///
    /// A name rather than a number: the file is read by people, and a mode
    /// inserted in the middle of the enum would renumber every saved file.
    pub fn key(self) -> &'static str {
        match self {
            SearchMode::Normal => "normal",
            SearchMode::Extended => "extended",
            SearchMode::Regex => "regex",
        }
    }

    /// The mode `key` names, if it names one.
    pub fn from_key(key: &str) -> Option<SearchMode> {
        match key.trim().to_ascii_lowercase().as_str() {
            "normal" => Some(SearchMode::Normal),
            "extended" => Some(SearchMode::Extended),
            "regex" => Some(SearchMode::Regex),
            _ => None,
        }
    }
}

/// Why a pattern could not be compiled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchError(pub String);

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SearchError {}

/// A compiled pattern.
pub struct Search {
    matcher: Matcher,
    whole_word: bool,
    /// Which characters a whole-word match may not be touching.
    ///
    /// Carried with the matcher rather than passed to each call, because the
    /// three ways a pattern can be read and the two switches over them are one
    /// compile: a `Search` that matched a different word boundary than the one
    /// it was built with would be a second, silent search.
    words: WordChars,
    /// How the pattern was read, which decides how a replacement is too.
    ///
    /// Kept because the two literal modes compile to the same matcher: Normal
    /// and Extended differ only in what escapes mean, and a replacement reads
    /// escapes in Extended and not in Normal, so `\n` in Replace with inserts a
    /// line ending in one mode and two characters in the other.
    mode: SearchMode,
}

enum Matcher {
    Literal {
        needle: String,
        case_sensitive: bool,
    },
    Regex(regex::Regex),
    /// A pattern read by the other engine, because it spells something the
    /// `regex` crate cannot express.
    Backtrack(backtrack::Pattern),
}

impl Search {
    /// Compiles `pattern`.
    ///
    /// An empty pattern compiles to a matcher that never matches, which keeps
    /// callers from special-casing the empty find field.
    pub fn new(pattern: &str, options: SearchOptions) -> Result<Self, SearchError> {
        let matcher = match options.mode {
            SearchMode::Regex if !pattern.is_empty() => {
                if backtrack::needs_backtracking(pattern) {
                    let program = backtrack::Pattern::new(
                        pattern,
                        backtrack::Flags {
                            case_insensitive: !options.case_sensitive,
                            dot_matches_newline: options.dot_matches_newline,
                            multi_line: true,
                        },
                    )
                    .map_err(SearchError)?;
                    Matcher::Backtrack(program)
                } else {
                    let re = regex::RegexBuilder::new(pattern)
                        .case_insensitive(!options.case_sensitive)
                        .dot_matches_new_line(options.dot_matches_newline)
                        // `^` and `$` are the ends of a *line*, which is what the
                        // manual's examples assume: `^int` finds a declaration on
                        // any line, not only the first. `\A` and `\z` are still
                        // the ends of the whole document for a pattern that wants
                        // those, and the other engine reads them the same way.
                        .multi_line(true)
                        .build()
                        .map_err(|e| SearchError(e.to_string()))?;
                    Matcher::Regex(re)
                }
            }
            // An empty pattern compiles to a matcher that never matches, which
            // keeps callers from special-casing the empty find field.
            SearchMode::Regex => Matcher::Literal {
                needle: String::new(),
                case_sensitive: true,
            },
            SearchMode::Extended => Matcher::Literal {
                needle: unescape(pattern),
                case_sensitive: options.case_sensitive,
            },
            SearchMode::Normal => Matcher::Literal {
                needle: pattern.to_string(),
                case_sensitive: options.case_sensitive,
            },
        };
        Ok(Self {
            matcher,
            whole_word: options.whole_word,
            words: WordChars::default(),
            mode: options.mode,
        })
    }

    /// The same pattern, with the reader's word-character list.
    ///
    /// Only the whole-word switch reads it. Chained rather than made a fourth
    /// field of [`SearchOptions`] because that struct is `Copy` and this list is
    /// not, and because the options are what the row says while this is what the
    /// document says.
    pub fn words(mut self, words: WordChars) -> Self {
        self.words = words;
        self
    }

    /// True if the pattern can never match.
    pub fn is_empty(&self) -> bool {
        match &self.matcher {
            Matcher::Literal { needle, .. } => needle.is_empty(),
            Matcher::Regex(_) | Matcher::Backtrack(_) => false,
        }
    }

    /// Every match in `doc`, in order, as character ranges.
    pub fn find_all(&self, doc: &Document) -> Vec<Range<usize>> {
        self.find_all_capped(doc, usize::MAX)
    }

    /// The first `cap` matches in `doc`, in order, as character ranges.
    ///
    /// A caller that shows ten thousand hits asked for all of them and threw the
    /// rest away: on a five megabyte file `alpha` matches 106 142 times, and the
    /// ranges for the ones nobody keeps were 1.7 MB of `Range` allocated per
    /// keystroke in the find bar. The cap goes into the matcher, so the walk stops
    /// where the answering stops.
    pub fn find_all_capped(&self, doc: &Document, cap: usize) -> Vec<Range<usize>> {
        let text = doc.text();
        // An ASCII document's byte offsets are its character offsets, and the
        // translation below walks every character of the file to answer a
        // question that was already right: on a five megabyte file that walk was
        // 13 of the 15.8 ms a find bar's keystroke cost, for 106 142 matches.
        if text.is_ascii() {
            return self.find_in_text_capped(&text, cap);
        }
        let mut mapper = ByteToChar::new(&text);
        self.find_in_text_capped(&text, cap)
            .into_iter()
            .map(|range| mapper.at(range.start)..mapper.at(range.end))
            .collect()
    }

    /// Every match in `text`, as byte ranges.
    ///
    /// Find-in-files searches files it has no `Document` for, so it needs the
    /// matcher without the character-index translation. `find_all` is this plus
    /// the translation, which keeps the two from drifting apart.
    pub fn find_in_text(&self, text: &str) -> Vec<Range<usize>> {
        self.find_in_text_capped(text, usize::MAX)
    }

    /// The first `cap` matches in `text`, and no more.
    ///
    /// What a search across a tree asks for: its hit cap is reached long before
    /// the file is exhausted, and materialising every match first -- eight million
    /// of them for `a` in an eight-megabyte file of `aaaa`, to report two thousand
    /// -- is the difference between a search and a stall. The cap counts matches
    /// that *pass* the whole-word rule, because that is what the caller counts.
    pub fn find_in_text_capped(&self, text: &str, cap: usize) -> Vec<Range<usize>> {
        if self.is_empty() || cap == 0 {
            return Vec::new();
        }
        // Asked for a few more than wanted: the whole-word filter may reject some
        // of what the matcher answers, and one extra pass over the matcher is
        // cheaper than a second scan of the file when the cap is nearly reached.
        let lookahead = cap.saturating_mul(2).max(cap).min(usize::MAX);
        self.byte_matches_capped(text, lookahead)
            .into_iter()
            .filter(|&(start, end)| {
                !self.whole_word || is_whole_word(text, start, end, &self.words)
            })
            .take(cap)
            .map(|(start, end)| start..end)
            .collect()
    }

    /// The first match starting at or after `from`.
    pub fn find_next(&self, doc: &Document, from: usize) -> Option<Range<usize>> {
        self.find_all(doc).into_iter().find(|m| m.start >= from)
    }

    /// The last match ending at or before `from`.
    pub fn find_prev(&self, doc: &Document, from: usize) -> Option<Range<usize>> {
        self.find_all(doc).into_iter().rfind(|m| m.end <= from)
    }

    /// The match containing `pos`, if any.
    pub fn find_at(&self, doc: &Document, pos: usize) -> Option<Range<usize>> {
        self.find_all(doc)
            .into_iter()
            .find(|m| m.start <= pos && pos < m.end)
    }

    /// The byte ranges of the first `cap` matches in `text`.
    ///
    /// `cap` goes into the matcher rather than being applied to its answer: a
    /// `collect` and a `truncate` would allocate the eight million ranges this
    /// exists to avoid.
    fn byte_matches_capped(&self, text: &str, cap: usize) -> Vec<(usize, usize)> {
        match &self.matcher {
            Matcher::Literal {
                needle,
                case_sensitive,
            } => literal_matches_capped(text, needle, *case_sensitive, cap),
            Matcher::Regex(re) => re
                .find_iter(text)
                .take(cap)
                .map(|m| (m.start(), m.end()))
                .collect(),
            Matcher::Backtrack(program) => program
                .find_all_capped(text, cap)
                .into_iter()
                .map(|range| (range.start, range.end))
                .collect(),
        }
    }

    /// Replaces every match in `text` with `replacement`, in one pass.
    ///
    /// Returns the new text and how many matches were replaced. A regex's `$1`
    /// groups are expanded, as they are in the dialog.
    ///
    /// The pass is what makes a bulk replace cheap: one scan for the matches, one
    /// `captures_at` per match over the same string, and one output buffer. Built
    /// the other way -- a call to [`Search::expand`] per match -- a document of
    /// ten megabytes with ten thousand matches copies the text ten thousand
    /// times, which is a freeze rather than a rewrite.
    /// `None` when nothing matched, so a replace that changes nothing does not
    /// copy the text to say so.
    pub fn replace_in_text(&self, text: &str, replacement: &str) -> Option<(String, usize)> {
        let matches = self.find_in_text(text);
        if matches.is_empty() {
            return None;
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for range in &matches {
            let Some(before) = text.get(last..range.start) else {
                continue;
            };
            out.push_str(before);
            out.push_str(&self.expand_in_text(text, range.clone(), replacement));
            last = range.end;
        }
        out.push_str(text.get(last..).unwrap_or_default());
        Some((out, matches.len()))
    }

    /// The replacement text for every match in `matches`, in one pass.
    ///
    /// [`Search::expand`] copies the whole document for each call, so a Replace All
    /// that maps over its matches copies the text once per match. This does the
    /// same work with one copy of the document and one walk of the byte offsets,
    /// which is what makes a replace across ten thousand matches a rewrite rather
    /// than a freeze.
    ///
    /// `matches` are character ranges, the unit [`Search::find_all`] answers in,
    /// and must be in order, which they are.
    pub fn expand_all(
        &self,
        doc: &Document,
        matches: &[Range<usize>],
        replacement: &str,
    ) -> Vec<String> {
        let text = doc.text();
        let mut mapper = ByteToChar::new(&text);
        matches
            .iter()
            .map(|range| {
                let bytes = mapper.byte_at(range.start)..mapper.byte_at(range.end);
                self.expand_in_text(&text, bytes, replacement)
            })
            .collect()
    }

    /// The replacement text for the match at `range` in `text`, reading its
    /// groups and escapes.
    ///
    /// What a replacement means is [`crate::replace`]'s, because it is not the
    /// regex crate's: `\n` is a line ending, `\U` starts a stretch in capitals,
    /// and `\1` names a group the same way `$1` does. This is only the part that
    /// finds the captures.
    pub fn expand_in_text(&self, text: &str, range: Range<usize>, replacement: &str) -> String {
        self.expand_at(text, range, replacement)
    }

    /// The replacement for the match at `range`, from whichever engine found it.
    ///
    /// `range` is a byte range, which is what both engines speak and what
    /// [`Search::find_in_text`] yields. The escapes read even when the groups
    /// cannot: a `\n` in a replacement is a line ending whether or not the match
    /// beside it was found.
    fn expand_at(&self, text: &str, range: Range<usize>, replacement: &str) -> String {
        let escapes = self.mode != SearchMode::Normal;
        match &self.matcher {
            // Neither literal mode has a group, so there is nothing to read but
            // the escapes.
            Matcher::Literal { .. } => replace::format(replacement, None, escapes),
            Matcher::Regex(re) => {
                let Some(captures) = re.captures_at(text, range.start) else {
                    return replace::format(replacement, None, escapes);
                };
                // `captures_at` may find a later match; only expand if it is ours.
                if captures.get(0).map(|m| (m.start(), m.end()))
                    != Some((range.start, range.end))
                {
                    return replace::format(replacement, None, escapes);
                }
                let groups = replace::Match {
                    regex: re,
                    captures: &captures,
                };
                replace::format(replacement, Some(&groups), escapes)
            }
            Matcher::Backtrack(program) => {
                let Some(found) = program.match_at(text, range.start) else {
                    return replace::format(replacement, None, escapes);
                };
                if found.groups[0].as_ref() != Some(&range) {
                    return replace::format(replacement, None, escapes);
                }
                let groups = FoundGroups {
                    pattern: program,
                    text,
                    found,
                };
                replace::format(replacement, Some(&groups), escapes)
            }
        }
    }

    /// The same, for a range counted in characters and a document rather than a
    /// string.
    pub fn expand(&self, doc: &Document, range: Range<usize>, replacement: &str) -> String {
        let text = doc.text();
        let mut mapper = ByteToChar::new(&text);
        let start = mapper.byte_at(range.start);
        let end = mapper.byte_at(range.end);
        self.expand_at(&text, start..end, replacement)
    }
}

/// The groups of a match the other engine found, as a replacement reads them.
struct FoundGroups<'a> {
    pattern: &'a backtrack::Pattern,
    text: &'a str,
    found: backtrack::Found,
}

impl replace::Groups for FoundGroups<'_> {
    fn text(&self, index: usize) -> Option<String> {
        // A group the pattern does not have answers `None`; one that exists and
        // took no part answers the empty string, which is the contract the trait
        // states and the one the other engine already keeps.
        let found = self.found.groups.get(index)?;
        Some(
            found
                .clone()
                .map(|range| self.text[range].to_string())
                .unwrap_or_default(),
        )
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        self.pattern
            .names()
            .iter()
            .find(|(named, _)| named == name)
            .map(|(_, index)| *index)
    }

    fn participated(&self, index: usize) -> bool {
        self.found
            .groups
            .get(index)
            .is_some_and(|range| range.is_some())
    }
}

/// The selected-text length at which a find bar lights "In selection" itself.
///
/// The manual's number: a window opened over more than 1024 characters of
/// selected text turns the option on, because a search for a block that long is
/// a search *inside* it rather than for it. Short enough to be the word the
/// reader highlighted, and the field is filled with that word instead.
pub const AUTO_IN_SELECTION: usize = 1024;

/// Whether `pattern` holds an escape Extended mode would read, anywhere in it.
///
/// A whole pattern arriving at once -- the word a reader highlighted, a paste --
/// is read as a whole, so an escape anywhere in it counts. Typing is read a
/// keystroke at a time, which is [`ends_with_escape`]'s question, and the
/// difference is what keeps a reader who picks Normal with an escape still in the
/// field from being switched back on the next letter.
pub fn holds_escape(pattern: &str) -> bool {
    unescape(pattern) != pattern
}

/// Whether `pattern` ends with an escape Extended mode would read.
/// Whether `pattern` ends with an escape Extended mode would read.
///
/// This is what makes typing a `\n` switch the reading: the pattern has just
/// grown an escape, and the person who typed it meant a line break. Only the
/// escapes that parse count -- `\p` and `\d` are left alone, because a reader
/// typing a path or a regex habit into a Normal-mode field means the two
/// characters, and the rule is the reading itself rather than a second list of
/// names beside it.
pub fn ends_with_escape(pattern: &str) -> bool {
    let mut chars = pattern.chars();
    let mut ends_with = false;
    while let Some(c) = chars.next() {
        if c != '\\' {
            ends_with = false;
            continue;
        }
        ends_with = match chars.next() {
            Some('n' | 'r' | 't' | '0' | '\\') => true,
            Some(letter @ ('x' | 'u')) => {
                let digits = if letter == 'x' { 2 } else { 4 };
                let mut read = 0;
                for digit in chars.by_ref().take(digits) {
                    if !digit.is_ascii_hexdigit() {
                        break;
                    }
                    read += 1;
                }
                read == digits
            }
            Some(_) | None => false,
        };
    }
    ends_with
}

/// Reads the escapes Notepad++ reads in Extended mode.
/// Reads the escapes Notepad++ reads in Extended mode.
///
/// `\n`, `\r`, `\t`, `\0`, `\\`, `\xHH` and `\uHHHH` are translated; anything
/// else is left as the two characters it was written with, because a pattern is
/// a user's text and guessing at an escape it did not mean is worse than leaving
/// it to match literally. `\xHH` is a character code, not a byte: `\xE9` is `é`,
/// which is what a user typing a Latin-1 code point expects.
fn unescape(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('0') => out.push('\0'),
            Some('\\') => out.push('\\'),
            Some(letter @ ('x' | 'u')) => {
                let digits = if letter == 'x' { 2 } else { 4 };
                let hex: String = chars.by_ref().take(digits).collect();
                let code = if hex.chars().count() == digits
                    && hex.chars().all(|c| c.is_ascii_hexdigit())
                {
                    u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                } else {
                    None
                };
                match code {
                    Some(c) => out.push(c),
                    None => push_literal(&mut out, letter, &hex),
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Puts an escape that did not parse back the way it was written.
fn push_literal(out: &mut String, letter: char, digits: &str) {
    out.push('\\');
    out.push(letter);
    out.push_str(digits);
}

/// Finds `needle` in `haystack`, returning byte ranges.
/// The byte ranges of `needle` in `haystack`, stopping after `cap` matches.
fn literal_matches_capped(
    haystack: &str,
    needle: &str,
    case_sensitive: bool,
    cap: usize,
) -> Vec<(usize, usize)> {
    if needle.is_empty() || cap == 0 {
        return Vec::new();
    }
    if case_sensitive {
        return haystack
            .match_indices(needle)
            .take(cap)
            .map(|(i, m)| (i, i + m.len()))
            .collect();
    }
    let pin = needle.to_lowercase();
    // An ASCII needle in an ASCII document needs no fold at all: `memchr` finds
    // the first byte in either case and the rest of the needle is compared where
    // it lies. Folding a 200 MB document into its lowercase is a copy of the
    // document, per search.
    if pin.is_ascii() && haystack.is_ascii() {
        return ascii_matches_capped(haystack.as_bytes(), pin.as_bytes(), cap, false);
    }
    match stable_fold(haystack) {
        Some(hay) => hay
            .match_indices(&pin)
            .take(cap)
            .map(|(i, m)| (i, i + m.len()))
            .collect(),
        None => folded_matches_capped(haystack, &pin, cap),
    }
}

/// Finds a lowercased ASCII needle in an ASCII haystack, where it lies.
///
/// `every_start` is the difference between the two callers: a find moves the scan
/// past the match it just took, a highlight finds the needle at every place it
/// starts. Neither builds a lowercased copy of the document, which is what the
/// folded path below costs and what the find bar used to pay twice per keystroke.
fn ascii_matches_capped(
    hay: &[u8],
    pin: &[u8],
    cap: usize,
    every_start: bool,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let Some(&first) = pin.first() else {
        return out;
    };
    let upper = first.to_ascii_uppercase();
    // One scan of the haystack, not one per candidate: `memchr2_iter` keeps the
    // search state across the answers it gives, where a `memchr2` call per
    // candidate paid its set-up again for every first letter of a needle that
    // starts with a common letter.
    let mut free_from = 0;
    for start in memchr::memchr2_iter(first, upper, hay) {
        if out.len() >= cap {
            break;
        }
        if start < free_from || start + pin.len() > hay.len() {
            continue;
        }
        if hay[start..start + pin.len()].eq_ignore_ascii_case(pin) {
            out.push((start, start + pin.len()));
            if !every_start {
                free_from = start + pin.len();
            }
        }
    }
    out
}

/// Finds `needle` in `haystack` with "match case" off, advancing one character
/// past each start.
///
/// The engine's own rule for a highlight or a multiple selection: a needle that
/// repeats inside itself is found at every place it starts, which `match_indices`
/// would skip. Every offset it answers is a byte index of `haystack`, never of a
/// folded copy -- which is the whole point of the function, since three callers
/// used to index the original with the copy's offsets and one of them panicked.
pub(crate) fn literal_matches_any(
    haystack: &str,
    needle: &str,
    case_sensitive: bool,
) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    if case_sensitive {
        return every_start(haystack, needle);
    }
    let pin = needle.to_lowercase();
    if pin.is_ascii() && haystack.is_ascii() {
        return ascii_matches_capped(haystack.as_bytes(), pin.as_bytes(), usize::MAX, true);
    }
    match stable_fold(haystack) {
        Some(hay) => every_start(&hay, &pin),
        None => folded_matches_capped(haystack, &pin, usize::MAX),
    }
}

/// Every place `needle` starts in `haystack`, one character apart.
fn every_start(haystack: &str, needle: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while from <= haystack.len() {
        let Some(rel) = haystack[from..].find(needle) else {
            break;
        };
        let start = from + rel;
        out.push((start, start + needle.len()));
        let step = haystack[start..]
            .chars()
            .next()
            .map_or(1, char::len_utf8);
        from = start + step;
    }
    out
}

/// A lowered copy of `text` whose byte layout matches `text`, when it has one.
///
/// Lowercasing is not byte-stable: `İ` is two bytes and folds to `i` plus U+0307,
/// the Kelvin sign is three and folds to `k`, `ẞ` is three and folds to one. A
/// copy that keeps every character's width can be indexed with the original's
/// offsets, which is the fast path for ASCII and for nearly every Greek, Cyrillic
/// and CJK document; the rest take [`folded_matches`].
fn stable_fold(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let mut lowered = c.to_lowercase();
        let first = lowered.next()?;
        if lowered.next().is_some() || first.len_utf8() != c.len_utf8() {
            return None;
        }
        out.push(first);
    }
    Some(out)
}

/// The matches of a lowered `pin` in `haystack`, as byte ranges of `haystack`.
///
/// The slow path, for a document whose lowering changes byte lengths. It walks
/// the original and compares lowered characters as it goes, so no offset it
/// answers can fall inside a character.
/// [`literal_matches_capped`]'s fallback for a haystack that holds characters
/// whose lowercase is not byte-stable: the walk is per character, so the cap stops
/// it rather than being applied to its answer.
fn folded_matches_capped(haystack: &str, pin: &str, cap: usize) -> Vec<(usize, usize)> {
    let pin: Vec<char> = pin.chars().collect();
    let mut out = Vec::new();
    if pin.is_empty() || cap == 0 {
        return out;
    }
    for (start, _) in haystack.char_indices() {
        if out.len() >= cap {
            break;
        }
        if let Some(end) = folded_match_at(haystack, start, &pin) {
            out.push((start, end));
        }
    }
    out
}

/// Where the match starting at `start` ends, if the characters from there lower
/// to `pin`.
fn folded_match_at(haystack: &str, start: usize, pin: &[char]) -> Option<usize> {
    let mut taken = 0;
    let mut end = start;
    for (offset, c) in haystack[start..].char_indices() {
        if taken == pin.len() {
            return Some(end);
        }
        for lowered in c.to_lowercase() {
            if taken >= pin.len() || pin[taken] != lowered {
                return None;
            }
            taken += 1;
        }
        end = start + offset + c.len_utf8();
    }
    (taken == pin.len()).then_some(end)
}

/// True if the match at `start..end` is not part of a longer word.
pub(crate) fn is_whole_word(text: &str, start: usize, end: usize, words: &WordChars) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    !before.is_some_and(|c| words.is_word(c)) && !after.is_some_and(|c| words.is_word(c))
}

/// Translates byte offsets to character offsets in one forward pass.
///
/// Offsets must be requested in non-decreasing order, which holds because
/// matches come out of the search sorted.
struct ByteToChar<'a> {
    iter: std::str::CharIndices<'a>,
    byte: usize,
    char_idx: usize,
}

impl<'a> ByteToChar<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            iter: text.char_indices(),
            byte: 0,
            char_idx: 0,
        }
    }

    /// The character index of the character starting at `target`.
    fn at(&mut self, target: usize) -> usize {
        while self.byte < target {
            match self.iter.next() {
                Some((b, c)) => {
                    self.byte = b + c.len_utf8();
                    self.char_idx += 1;
                }
                None => break,
            }
        }
        self.char_idx
    }

    /// The byte offset of the character at `target`.
    fn byte_at(&mut self, target: usize) -> usize {
        while self.char_idx < target {
            match self.iter.next() {
                Some((b, c)) => {
                    self.byte = b + c.len_utf8();
                    self.char_idx += 1;
                }
                None => break,
            }
        }
        self.byte
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        Document::from_text(text)
    }

    #[test]
    fn a_capped_search_answers_the_first_matches_and_the_same_ones() {
        // The cap goes into the matcher, so what it answers is what the whole
        // answer starts with: a bar that shows ten thousand hits must not show
        // ten thousand *different* ones.
        let text = "alpha beta alpha gamma alpha delta alpha\n";
        let d = doc(text);
        let s = search("alpha", SearchOptions::default());
        let all = s.find_all(&d);
        assert_eq!(all.len(), 4);
        assert_eq!(s.find_all_capped(&d, 2), all[..2]);
        assert!(s.find_all_capped(&d, 0).is_empty());
        assert_eq!(s.find_all_capped(&d, 99), all, "a cap past the last match");
        // The offsets are the document's characters on the non-ASCII path too,
        // where the byte-to-character translation runs.
        let wide = doc("é alpha é alpha\n");
        let s = search("alpha", SearchOptions::default());
        let hits = s.find_all_capped(&wide, 1);
        assert_eq!(hits, vec![2..7], "one hit, counted in characters");
        assert_eq!(s.find_all(&wide).len(), 2);
    }

    fn search(pattern: &str, options: SearchOptions) -> Search {
        Search::new(pattern, options).expect("compile")
    }

    fn plain(pattern: &str) -> Search {
        search(
            pattern,
            SearchOptions {
                case_sensitive: true,
                ..Default::default()
            },
        )
    }

    /// A case-folded character does not move the offsets it was found at.
    ///
    /// `İ` grows when it is lowered, the Kelvin sign and `ẞ` shrink, and a copy
    /// of the text lowered as a whole therefore cannot be indexed with offsets
    /// into the original. Whole-word filtering sliced `text[..start]` with such
    /// an offset and panicked on a character boundary; a plain case-insensitive
    /// search silently missed, because a length change made it fall back to
    /// exact matching.
    #[test]
    fn a_capped_search_answers_the_first_matches_and_no_more() {
        // A search across a tree stops at its hit cap, and the file it is reading
        // may match once per byte: the cap goes into the matcher so the ranges that
        // are never looked at are never built.
        let text = "aaaa";
        let search = Search::new("a", SearchOptions::default()).unwrap();
        assert_eq!(search.find_in_text_capped(text, 2), vec![0..1, 1..2]);
        assert!(search.find_in_text_capped(text, 0).is_empty());
        assert_eq!(search.find_in_text_capped(text, 9), search.find_in_text(text));
        // A whole-word rule counts matches that pass it, not matches the matcher
        // answered: `a` in `a ba` is one word.
        let words = Search::new(
            "a",
            SearchOptions {
                whole_word: true,
                ..SearchOptions::default()
            },
        )
        .unwrap()
        .words(WordChars::default());
        assert_eq!(words.find_in_text_capped("a ba a", 1), vec![0..1]);
        assert_eq!(words.find_in_text_capped("a ba a", 9).len(), 2);
        // The regex and backtracking engines are capped the same way.
        let regex = Search::new(
            "\\d",
            SearchOptions {
                mode: SearchMode::Regex,
                ..SearchOptions::default()
            },
        )
        .unwrap();
        assert_eq!(regex.find_in_text_capped("12345", 2), vec![0..1, 1..2]);
    }

    #[test]
    fn a_length_changing_fold_still_finds_and_still_bounds_its_matches() {
        // The Kelvin sign (U+212A) is three bytes and folds to `k`.
        let text = "Kelvin \u{212A} here";
        let found = literal_matches_capped(text, "k", false, usize::MAX);
        assert_eq!(found, vec![(0, 1), (7, 10)], "both Ks, at the text's own offsets");
        // Whole word, case-insensitive: `İéabcẞ` has one character that grows
        // and one that shrinks, so the two cancel and the length guard alone
        // would let the shifted offsets through.
        let text = "\u{130}\u{e9}abc\u{1e9e}";
        let found = literal_matches_capped(text, "ABC", false, usize::MAX);
        assert_eq!(found, vec![(4, 7)]);
        for (start, end) in found {
            assert!(text.is_char_boundary(start) && text.is_char_boundary(end));
        }
        // The search bar's path, which filters on whole words: the filter slices
        // `text[..start]` and `text[end..]`, and with offsets taken from a
        // lowered copy those slices land inside a character and panic. Here the
        // word stands alone, so the answer is the word and no panic.
        let text = "\u{130}\u{1e9e} abc";
        let options = SearchOptions {
            case_sensitive: false,
            whole_word: true,
            ..Default::default()
        };
        let hits = search("abc", options).find_in_text(text);
        assert_eq!(hits, vec![6..9]);
    }

    #[test]
    fn finds_every_occurrence() {
        let d = doc("foo bar foo baz foo");
        let hits = plain("foo").find_all(&d);
        assert_eq!(hits, vec![0..3, 8..11, 16..19]);
    }

    #[test]
    fn empty_pattern_matches_nothing() {
        let d = doc("anything");
        assert!(plain("").find_all(&d).is_empty());
        assert!(plain("").is_empty());
    }

    #[test]
    fn case_insensitive_finds_both_cases() {
        let d = doc("Foo foo FOO");
        let s = search(
            "foo",
            SearchOptions {
                case_sensitive: false,
                ..Default::default()
            },
        );
        assert_eq!(s.find_all(&d).len(), 3);
    }

    #[test]
    fn case_sensitive_skips_other_cases() {
        let d = doc("Foo foo FOO");
        assert_eq!(plain("foo").find_all(&d), vec![4..7]);
    }

    #[test]
    fn whole_word_rejects_substrings() {
        let d = doc("foo foobar barfoo foo");
        let s = search(
            "foo",
            SearchOptions {
                case_sensitive: true,
                whole_word: true,
                ..Default::default()
            },
        );
        assert_eq!(s.find_all(&d), vec![0..3, 18..21]);
    }

    #[test]
    fn whole_word_treats_underscore_as_a_word_char() {
        let d = doc("foo foo_bar");
        let s = search(
            "foo",
            SearchOptions {
                case_sensitive: true,
                whole_word: true,
                ..Default::default()
            },
        );
        assert_eq!(s.find_all(&d), vec![0..3]);
    }

    #[test]
    fn regex_matches() {
        let d = doc("let x = 1;\nlet y = 22;");
        let s = search(
            r"\d+",
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            },
        );
        assert_eq!(s.find_all(&d), vec![8..9, 19..21]);
    }

    #[test]
    fn regex_is_case_insensitive_when_asked() {
        let d = doc("Foo foo");
        let s = search(
            "foo",
            SearchOptions {
                mode: SearchMode::Regex,
                case_sensitive: false,
                ..Default::default()
            },
        );
        assert_eq!(s.find_all(&d).len(), 2);
    }

    #[test]
    fn invalid_regex_is_an_error() {
        assert!(Search::new(
            "(",
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            }
        )
        .is_err());
    }

    fn extended(pattern: &str) -> Search {
        search(
            pattern,
            SearchOptions {
                case_sensitive: true,
                mode: SearchMode::Extended,
                ..Default::default()
            },
        )
    }

    #[test]
    fn the_reading_switches_only_when_an_escape_has_just_been_typed() {
        // A recognised escape, in the keystroke that completes it.
        assert!(ends_with_escape(r"\n"));
        assert!(ends_with_escape(r"a\n"));
        assert!(ends_with_escape(r"\t"));
        assert!(ends_with_escape(r"caf\xE9"));
        assert!(ends_with_escape(r"\u20AC"));
        assert!(ends_with_escape(r"\\"));
        assert!(ends_with_escape(r"a\\"));
        // Text typed after it puts the escape behind the keystroke, so the
        // switch has already happened and nothing here fires again.
        assert!(!ends_with_escape(r"a\nb"));
        // A backslash that starts nothing Extended reads is the character it is,
        // which is what keeps a path being a path.
        assert!(!ends_with_escape(r"C:\path"));
        assert!(!ends_with_escape(r"\d+"));
        assert!(!ends_with_escape(r"\xZZ"));
        assert!(!ends_with_escape("plain"));
        assert!(!ends_with_escape(""));
        assert!(!ends_with_escape(r"trailing\"));
    }

    #[test]
    fn a_whole_pattern_holds_an_escape_anywhere_and_a_typed_one_ends_with_it() {
        assert!(holds_escape(r"a\tb"));
        assert!(holds_escape(r"\n"));
        assert!(holds_escape(r"caf\xE9!"));
        assert!(!holds_escape(r"C:\path"));
        assert!(!holds_escape(r"\d+"));
        assert!(!holds_escape("plain"));
        // The two questions are not the same one, which is why both exist.
        assert!(holds_escape(r"a\nb"));
        assert!(!ends_with_escape(r"a\nb"));
    }

    #[test]
    fn extended_reads_tab_and_newline_escapes() {
        let d = doc("a\tb\ncd");
        assert_eq!(extended(r"\t").find_all(&d), vec![1..2]);
        assert_eq!(extended(r"b\nc").find_all(&d), vec![2..5]);
    }

    #[test]
    fn extended_reads_a_hex_code_point() {
        let d = doc("caf\u{e9} \u{20ac}");
        assert_eq!(extended(r"caf\xE9").find_all(&d), vec![0..4]);
        assert_eq!(extended(r"\u20AC").find_all(&d), vec![5..6]);
    }

    #[test]
    fn extended_leaves_unknown_escapes_alone() {
        // A backslash a user did not mean as an escape has to stay one, or a
        // Windows path would be found only under some other name.
        for pattern in [r"\d", r"a\xZZ", r"a\u12", "trailing \\"] {
            assert_eq!(unescape(pattern), pattern);
        }
        assert_eq!(unescape(r"\x41"), "A");
        assert_eq!(unescape(r"\\"), "\\");
    }

    #[test]
    fn extended_still_honours_whole_word() {
        let d = doc("foo foobar foo");
        let s = search(
            "foo",
            SearchOptions {
                case_sensitive: true,
                whole_word: true,
                mode: SearchMode::Extended,
                ..Default::default()
            },
        );
        assert_eq!(s.find_all(&d), vec![0..3, 11..14]);
    }

    #[test]
    fn normal_mode_treats_escapes_as_text() {
        // Notepad++'s Normal mode is literal: a pattern with a backslash finds
        // the backslash, which is what makes it the safe default.
        let d = doc(r"a\n b");
        assert_eq!(plain(r"\n").find_all(&d), vec![1..3]);
    }

    #[test]
    fn expanding_a_whole_list_matches_expanding_one_at_a_time() {
        // A pattern with a group and a document whose matches sit after
        // multi-byte characters, which is where a byte-to-character walk that
        // went backwards would show up as the wrong text.
        let d = doc("caf\u{e9}: 12\nna\u{ef}ve: 3\nplain: 7\n");
        let s = search(
            r"^(\S+): (\d+)$",
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            },
        );
        let hits = s.find_all(&d);
        assert_eq!(hits.len(), 3);
        let one_at_a_time: Vec<String> = hits
            .iter()
            .map(|hit| s.expand(&d, hit.clone(), "$1=$2"))
            .collect();
        assert_eq!(s.expand_all(&d, &hits, "$1=$2"), one_at_a_time);
        assert_eq!(
            s.expand_all(&d, &hits, "$1=$2"),
            vec!["caf\u{e9}=12", "na\u{ef}ve=3", "plain=7"]
        );
        // And the one-pass replace agrees with them.
        let (text, count) = s.replace_in_text(&d.text(), "$1=$2").expect("matches");
        assert_eq!(count, 3);
        assert_eq!(text, "caf\u{e9}=12\nna\u{ef}ve=3\nplain=7\n");
    }

    #[test]
    fn a_dot_does_not_cross_a_line_break_by_default() {
        let d = doc("ab\ncd");
        let s = search(
            "a.+d",
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            },
        );
        assert!(s.find_all(&d).is_empty());
    }

    #[test]
    fn a_dot_crosses_a_line_break_when_asked() {
        let d = doc("ab\ncd");
        let s = search(
            "a.+d",
            SearchOptions {
                mode: SearchMode::Regex,
                dot_matches_newline: true,
                ..Default::default()
            },
        );
        assert_eq!(s.find_all(&d), vec![0..5]);
    }

    #[test]
    fn find_next_starts_at_the_offset() {
        let d = doc("foo foo foo");
        assert_eq!(plain("foo").find_next(&d, 1), Some(4..7));
        assert_eq!(plain("foo").find_next(&d, 4), Some(4..7));
        assert_eq!(plain("foo").find_next(&d, 5), Some(8..11));
        assert_eq!(plain("foo").find_next(&d, 9), None);
    }

    #[test]
    fn find_prev_ends_at_the_offset() {
        let d = doc("foo foo foo");
        assert_eq!(plain("foo").find_prev(&d, 11), Some(8..11));
        assert_eq!(plain("foo").find_prev(&d, 10), Some(4..7));
        assert_eq!(plain("foo").find_prev(&d, 3), Some(0..3));
        assert_eq!(plain("foo").find_prev(&d, 2), None);
    }

    #[test]
    fn find_at_covers_the_position() {
        let d = doc("foo foo");
        assert_eq!(plain("foo").find_at(&d, 0), Some(0..3));
        assert_eq!(plain("foo").find_at(&d, 2), Some(0..3));
        assert_eq!(plain("foo").find_at(&d, 3), None);
    }

    #[test]
    fn offsets_are_characters_not_bytes() {
        // Each of these is multi-byte in UTF-8, so a byte offset would be wrong.
        let d = doc("héllo wörld héllo");
        let hits = plain("héllo").find_all(&d);
        assert_eq!(hits, vec![0..5, 12..17]);
    }

    #[test]
    fn matches_across_a_line_break() {
        let d = doc("one\ntwo");
        assert_eq!(plain("e\nt").find_all(&d), vec![2..5]);
    }

    #[test]
    fn expand_substitutes_capture_groups() {
        let d = doc("let x = 1;");
        let s = search(
            r"(\w+) = (\d+)",
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            },
        );
        let hit = s.find_all(&d)[0].clone();
        assert_eq!(s.expand(&d, hit, "$2 = $1"), "1 = x");
    }

    #[test]
    fn expand_without_regex_returns_the_literal() {
        let d = doc("abc");
        let hit = plain("abc").find_all(&d)[0].clone();
        assert_eq!(plain("abc").expand(&d, hit, "$1"), "$1");
    }

    #[test]
    fn a_replacement_reads_escapes_in_the_modes_that_read_them() {
        let d = doc("a");
        let hit = plain("a").find_all(&d)[0].clone();
        // Extended reads a backslash-n as the line ending it names; Normal has
        // no escapes, so the same replacement is the two characters typed.
        let extended = search(
            "a",
            SearchOptions {
                mode: SearchMode::Extended,
                ..Default::default()
            },
        );
        assert_eq!(extended.expand(&d, hit.clone(), r"a\nb"), "a\nb");
        assert_eq!(plain("a").expand(&d, hit, r"a\nb"), r"a\nb");
    }

    #[test]
    fn a_replacement_names_a_group_either_way() {
        let d = doc("id (42)");
        let s = search(
            r"(\w+) \((\d+)\)",
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            },
        );
        let hit = s.find_all(&d)[0].clone();
        assert_eq!(s.expand(&d, hit.clone(), "$2=$1"), "42=id");
        // A backslash-number is the same group, and `${n}` disambiguates one
        // that runs into a digit of the text after it.
        assert_eq!(s.expand(&d, hit.clone(), r"\2=$1"), "42=id");
        assert_eq!(s.expand(&d, hit, "${2}0"), "420");
    }

    #[test]
    fn a_conditional_replacement_picks_its_branch_in_both_engines() {
        let regex = || SearchOptions {
            mode: SearchMode::Regex,
            ..Default::default()
        };
        // The `regex` crate's engine.
        let d = doc("foo bar");
        let s = search(r"(foo)|(bar)", regex());
        let hits = s.find_all(&d);
        assert_eq!(s.expand(&d, hits[0].clone(), "(?1F:B)"), "F");
        assert_eq!(s.expand(&d, hits[1].clone(), "(?1F:B)"), "B");
        // The backtracking engine, which a lookbehind sends the pattern to: the
        // same replacement, the same answer.
        let d = doc("xfoo bar");
        let s = search(r"(?<=x)(foo)|(?<= )(bar)", regex());
        let hits = s.find_all(&d);
        assert_eq!(hits.len(), 2);
        assert_eq!(s.expand(&d, hits[0].clone(), "(?1F:B)"), "F");
        assert_eq!(s.expand(&d, hits[1].clone(), "(?1F:B)"), "B");
        // Both branches expand through the same rules in both engines, which
        // only shows when a branch names a group of its own.
        assert_eq!(s.expand(&d, hits[1].clone(), "(?1<$1>:<$2>)"), "<bar>");
    }

    #[test]
    fn a_replacement_can_fold_the_case_of_what_it_inserts() {
        let d = doc("hello");
        let s = search(
            r"(\w+)",
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            },
        );
        let hit = s.find_all(&d)[0].clone();
        assert_eq!(s.expand(&d, hit.clone(), r"\U$1\E $1"), "HELLO hello");
        assert_eq!(s.expand(&d, hit, r"\u$1"), "Hello");
    }

    fn reading(pattern: &str) -> Search {
        search(
            pattern,
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            },
        )
    }

    #[test]
    fn the_three_constructs_are_found_through_a_search() {
        let d = doc("price: $12\nprice: 34\n");
        // A look-behind: the number after a dollar sign and not the other one.
        assert_eq!(reading(r"(?<=\$)\d+").find_all(&d), vec![8..10]);
        // A look-ahead, negative: the lines that do not start with `price`.
        let d = doc("price: 12\nother: 34\n");
        assert_eq!(reading(r"^(?!price)\w+").find_all(&d), vec![10..15]);
        // A possessive repeat cannot give a digit back, so the digit after it
        // has nothing to match and only the plain repeat finds the number.
        let d = doc("123");
        assert_eq!(reading(r"\d+\d").find_all(&d), vec![0..3]);
        assert!(reading(r"\d++\d").find_all(&d).is_empty());
        // An atomic group, which is the same promise written another way.
        assert!(reading(r"(?>a+)a").find_all(&doc("aaaa")).is_empty());
    }

    #[test]
    fn a_replacement_reads_a_group_from_inside_an_assertion() {
        let d = doc("<b>bold</b>");
        let s = reading(r"(?<=<b>)(\w+)(?=</b>)");
        let hit = s.find_all(&d)[0].clone();
        assert_eq!(hit, 3..7);
        assert_eq!(s.expand(&d, hit.clone(), "[$1]"), "[bold]");
        assert_eq!(s.expand(&d, hit, r"[\1]"), "[bold]");

        // A named group in a pattern the other engine reads.
        let d = doc("x = 1");
        let s = reading(r"(?<key>\w+) = (?<value>\d+)(?=$)");
        let hit = s.find_all(&d)[0].clone();
        assert_eq!(s.expand(&d, hit, "${value} <- ${key}"), "1 <- x");
        // A name the pattern does not have stays as it was written.
        let hit = s.find_all(&d)[0].clone();
        assert_eq!(s.expand(&d, hit, "${nope}"), "${nope}");
    }

    #[test]
    fn a_replacement_over_an_assertion_pattern_writes_every_match_at_once() {
        let d = doc("a: 1\nb: 22\n");
        let s = reading(r"^(\w): (?=\d)(\d+)$");
        let (text, count) = s
            .replace_in_text(&d.text(), "$1=$2")
            .expect("two matches");
        assert_eq!(count, 2);
        assert_eq!(text, "a=1\nb=22\n");
        // The same through the document, where offsets are characters.
        let hits = s.find_all(&d);
        assert_eq!(s.expand_all(&d, &hits, "$2:$1"), vec!["1:a", "22:b"]);
    }

    #[test]
    fn a_plain_pattern_is_still_read_by_the_regex_crate() {
        // `\p{Greek}` is a class only the crate knows, so a search that finds
        // it proves the routing is by the text of the pattern and that ordinary
        // patterns did not move to the other engine.
        let d = doc("abc αβγ");
        assert_eq!(reading(r"\p{Greek}+").find_all(&d), vec![4..7]);
        assert!(!backtrack::needs_backtracking(r"\p{Greek}+"));
        assert!(backtrack::needs_backtracking(r"(?=\p{Greek})"));
        // And a pattern the crate refuses is refused, as it was before.
        assert!(Search::new(
            r"\p{NoSuchClass}",
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            }
        )
        .is_err());
    }

    #[test]
    fn an_assertion_pattern_keeps_the_switches_a_bar_sets() {
        // Whole word, case and the assertion in one pattern: the number after
        // `Total:` and not the one after `subtotal:`, either spelling of the
        // word.
        let d = doc("Total: 1\nsubtotal: 2\nTOTAL: 3\n");
        let s = search(
            r"(?<=^|\n)(?i:total): (\d+)",
            SearchOptions {
                mode: SearchMode::Regex,
                case_sensitive: false,
                whole_word: true,
                ..Default::default()
            },
        );
        assert_eq!(s.find_all(&d), vec![0..8, 21..29]);
    }

    #[test]
    fn what_the_other_engine_cannot_read_is_an_error_in_the_bar() {
        let error = match Search::new(
            r"(?=a)\q",
            SearchOptions {
                mode: SearchMode::Regex,
                ..Default::default()
            },
        ) {
            Ok(_) => panic!("the engine read a pattern it does not know"),
            Err(error) => error,
        };
        assert!(error.0.contains(r"`\q`"), "{error}");
        assert!(error.0.contains("not an escape"), "{error}");
    }

    #[test]
    fn byte_to_char_handles_multibyte() {
        let text = "aé€𝄞b";
        let mut m = ByteToChar::new(text);
        assert_eq!(m.at(0), 0);
        assert_eq!(m.at(1), 1); // é
        assert_eq!(m.at(3), 2); // €
        assert_eq!(m.at(6), 3); // 𝄞
        assert_eq!(m.at(10), 4); // b
    }
}
