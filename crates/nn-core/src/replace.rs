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

//! What a replacement string means.
//!
//! A replacement is not a literal: it can carry a capture group back into the
//! document, a character that cannot be typed into the field, or a stretch of
//! text said in the other case. Notepad++'s table is this one, and it is read
//! here rather than passed to the regex crate's own `expand`, which knows `$1`
//! and nothing else -- so a reader who typed `\n` in Replace with got a
//! backslash and an `n`, which is the kind of silence this crate exists to
//! avoid.
//!
//! The rules, in full:
//!
//! - `$1`..`$99`, `${name}` and `$0` name a capture group. `$$` is one `$`.
//! - `\1`..`\9` name the same groups, which is the spelling Boost's format
//!   strings use and therefore the one Notepad++'s own help shows.
//! - `\n`, `\r` and `\t` are the characters they name, and `\\` is one
//!   backslash. These read in Extended mode too, where there are no groups.
//! - `\U`, `\L` and `\E` start and end a stretch written in upper or lower case,
//!   and `\u` and `\l` change the case of the next character alone.
//! - `(?1yes:no)` is a conditional: `yes` when group 1 took part in this match
//!   and `no` when it did not. `(?{name}yes:no)` asks by name, `(?1yes)` writes
//!   nothing when the group did not take part, and either branch is read by
//!   these same rules, conditionals included.
//! - Anything else after a backslash is left as the two characters it was
//!   written with. A replacement is a user's text, and eating a `\d` that was
//!   meant literally is worse than leaving it to be found.
//!
//! A group that does not exist -- `$3` on a pattern with two -- is left as it
//! was written, for the same reason: a replacement that quietly drops text is a
//! replacement nobody can check.

use regex::{Captures, Regex};

/// The syntax, in one line, for a front-end with somewhere to put it.
///
/// One constant rather than a sentence written out twice. Nothing draws it yet:
/// neither bar has a help line, and the manual's table is in
/// `docs/nekopp-features.md`. The tests read it to check that every escape this
/// module knows is in the list, so the list cannot drift from the reader while
/// it waits for a place to stand.
pub const HELP: &str =
    "\\n \\t \\r \\\\ \\1..\\9 $1..$9 ${name} \\U \\L \\E \\u \\l (?1yes:no)";

/// What a replacement asks of the match it is written for.
///
/// A trait rather than the regex crate's `Captures`, because two engines find
/// matches now and a replacement has no business knowing which one did: all it
/// needs are the two questions below.
pub trait Groups {
    /// What group `index` found.
    ///
    /// `None` when the pattern has no such group, which is what keeps `$7` on a
    /// two-group pattern as written. An empty string when the group exists and
    /// took no part in this match -- `(a)|(b)` with `$2` when the first
    /// alternative matched -- which is what makes a replacement over an
    /// alternation predictable.
    fn text(&self, index: usize) -> Option<String>;

    /// The group `name` names, when the pattern names one.
    fn index_of(&self, name: &str) -> Option<usize>;

    /// Whether group `index` took part in this match.
    ///
    /// Two things can leave a group empty and only one of them is a match: in
    /// `(a)|(b)` against `a`, the second group exists -- the pattern has it --
    /// but took no part at all, and `(a*)` against `a` matched the empty string.
    /// A replacement reads the first as text either way, and
    /// [`conditional`]'s `(?1yes:no)` is the question that tells them apart.
    fn participated(&self, index: usize) -> bool {
        self.text(index).is_some()
    }
}

/// A match of a pattern the `regex` crate compiled.
///
/// Both halves are needed. The captures say what each group found, and the regex
/// says which groups there are: without the pattern, "a group that took no part"
/// and "a group that does not exist" are the same `None`, and one of them would
/// have to be guessed at.
#[derive(Clone, Copy)]
pub struct Match<'a> {
    /// The compiled pattern.
    pub regex: &'a Regex,
    /// Its groups, as this match found them.
    pub captures: &'a Captures<'a>,
}

impl Groups for Match<'_> {
    fn text(&self, index: usize) -> Option<String> {
        if index >= self.captures.len() {
            return None;
        }
        Some(
            self.captures
                .get(index)
                .map(|found| found.as_str().to_string())
                .unwrap_or_default(),
        )
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        self.regex
            .capture_names()
            .position(|named| named == Some(name))
    }

    fn participated(&self, index: usize) -> bool {
        // `get` answers `None` both for a group the pattern does not have and
        // for one that did not match, which is exactly the pair this asks about
        // being one of them.
        self.captures.get(index).is_some()
    }
}

/// `replacement` with its groups and escapes read.
///
/// `matched` is `None` when the pattern was not a regular expression, or when
/// the match it describes was not the one asked about: the escapes still read,
/// because `\n` means a line ending in every mode that reads escapes at all, but
/// a group reference stays literal, because there is no group to take.
///
/// `escapes` is whether the mode reads escapes at all. Normal mode is literal
/// text, and a reader who typed a backslash there meant the backslash.
pub fn format(replacement: &str, matched: Option<&dyn Groups>, escapes: bool) -> String {
    let mut out = String::with_capacity(replacement.len());
    let mut casing = Casing::default();
    expand_into(&mut out, &mut casing, replacement, matched, escapes, 0);
    out
}

/// How deep a conditional may nest before it is read as the text it was typed
/// with.
///
/// A replacement is written by a reader, so this is not a boundary against
/// anything: it is what stops a pathological string from recursing until the
/// stack ends, and it is deeper than any replacement that says something.
const MAX_NESTING: usize = 32;

/// `format`'s body.
///
/// A function with a state to append to rather than a loop inside `format`, so a
/// conditional's branch is read by the same rules as the whole string -- `$1`
/// inside `(?1$1:x)`, a nested conditional, a `\U` that started before it -- and
/// the casing in force carries into the branch instead of starting again.
fn expand_into(
    out: &mut String,
    casing: &mut Casing,
    replacement: &str,
    matched: Option<&dyn Groups>,
    escapes: bool,
    depth: usize,
) {
    let mut chars = replacement.char_indices().peekable();
    while let Some((_, ch)) = chars.next() {
        match ch {
            '$' => {
                let rest = &replacement[chars.peek().map_or(replacement.len(), |(at, _)| *at)..];
                if let Some((taken, text)) = group(rest, matched) {
                    for _ in rest[..taken].chars() {
                        chars.next();
                    }
                    casing.push(out, &text);
                } else {
                    // A `$$` is one `$`; anything else is the dollar it was.
                    if rest.starts_with('$') {
                        chars.next();
                    }
                    casing.push(out, "$");
                }
            }
            '(' if depth < MAX_NESTING => {
                let rest = &replacement[chars.peek().map_or(replacement.len(), |(at, _)| *at)..];
                // No groups at all -- Normal and Extended mode -- is no
                // conditional, and neither is a parenthesis that is not one.
                match matched.and_then(|groups| conditional(rest, groups)) {
                    Some((taken, branch)) => {
                        for _ in rest[..taken].chars() {
                            chars.next();
                        }
                        expand_into(out, casing, branch, matched, escapes, depth + 1);
                    }
                    // Not a conditional, or one over a group the pattern does
                    // not have: the parenthesis is the reader's own text, and so
                    // is everything after it.
                    None => casing.push(out, "("),
                }
            }
            '\\' if escapes => {
                let rest = &replacement[chars.peek().map_or(replacement.len(), |(at, _)| *at)..];
                let (taken, action) = escape(rest, matched);
                for _ in rest[..taken].chars() {
                    chars.next();
                }
                match action {
                    Action::Text(text) => casing.push(out, &text),
                    Action::Upper => casing.base = Case::Upper,
                    Action::Lower => casing.base = Case::Lower,
                    Action::End => casing.base = Case::AsIs,
                    Action::UpperOne => casing.one = Some(Case::Upper),
                    Action::LowerOne => casing.one = Some(Case::Lower),
                    Action::Literal => casing.push(out, "\\"),
                }
            }
            other => {
                let mut buffer = [0u8; 4];
                casing.push(out, other.encode_utf8(&mut buffer));
            }
        }
    }
}

/// The conditional at the start of `rest`, as the bytes it takes and the branch
/// to read.
///
/// `rest` is what follows the `(` the caller consumed, so a conditional is
/// `?1yes:no)` or `?{name}yes:no)`: a group, then the branch to use when it took
/// part, a `:` and the branch to use when it did not, and the `)` that closes it.
/// A conditional with no `:` writes nothing when the group took no part.
///
/// `None` when this is not a conditional at all, and in particular when it names
/// a group the pattern does not have: a reference that names nothing is left as
/// it was written, which is the rule `$9` on a two-group pattern already follows.
/// Either branch is a replacement in its own right -- groups, escapes and
/// conditionals -- and the caller reads it through the same loop.
///
/// A parenthesis inside a branch has to balance: `(?1(see $1):none)` closes at its
/// own `)`, because the count that finds the end of the conditional counts every
/// `(`. That is what lets a branch hold a nested conditional, and the price is
/// that a branch may not carry an unbalanced one.
fn conditional<'a>(rest: &'a str, matched: &dyn Groups) -> Option<(usize, &'a str)> {
    let body = rest.strip_prefix('?')?;
    // The group: `{name}` as `${name}` writes it, or one or more digits.
    let (index, at) = match body.strip_prefix('{') {
        Some(inner) => {
            let close = inner.find('}')?;
            let index = matched.index_of(&inner[..close])?;
            (index, 2 + close + 1)
        }
        None => {
            let digits: String = body.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() {
                return None;
            }
            // A number no group has leaves the whole thing as written, the way a
            // number no group has leaves `$9` as written.
            matched.text(digits.parse().ok()?)?;
            (digits.parse().ok()?, 1 + digits.len())
        }
    };
    let tail = &rest[at..];
    let mut depth = 0usize;
    let mut split = None;
    let mut close = None;
    for (offset, ch) in tail.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' if depth == 0 => {
                close = Some(offset);
                break;
            }
            ')' => depth -= 1,
            ':' if depth == 0 && split.is_none() => split = Some(offset),
            _ => {}
        }
    }
    // No closing parenthesis: this was a parenthesis in the reader's text.
    let close = close?;
    let (yes, no) = match split {
        Some(split) => (&tail[..split], &tail[split + 1..close]),
        None => (&tail[..close], ""),
    };
    let branch = if matched.participated(index) { yes } else { no };
    Some((at + close + 1, branch))
}

/// What a backslash sequence does.
enum Action {
    /// Inserts these characters.
    Text(String),
    Upper,
    Lower,
    End,
    UpperOne,
    LowerOne,
    /// A backslash that stands for nothing, left as itself.
    Literal,
}

/// The escape at the start of `rest`, as the bytes it takes and what it does.
fn escape(rest: &str, matched: Option<&dyn Groups>) -> (usize, Action) {
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return (0, Action::Literal);
    };
    let action = match first {
        'n' => Action::Text("\n".to_string()),
        'r' => Action::Text("\r".to_string()),
        't' => Action::Text("\t".to_string()),
        '\\' => Action::Text("\\".to_string()),
        'U' => Action::Upper,
        'L' => Action::Lower,
        'E' => Action::End,
        'u' => Action::UpperOne,
        'l' => Action::LowerOne,
        digit @ '1'..='9' => match group_of(digit.to_digit(10).unwrap_or(0) as usize, matched) {
            Some(text) => Action::Text(text),
            None => Action::Literal,
        },
        _ => Action::Literal,
    };
    let taken = match (&action, first) {
        // A literal keeps only the backslash: the letter after it is the
        // reader's own text and stays where it was.
        (Action::Literal, _) => 0,
        _ => first.len_utf8(),
    };
    (taken, action)
}

/// The group reference at the start of `rest`, as the bytes it takes and what
/// it stands for. `None` when there is no group reference there, or when it
/// names a group the pattern does not have.
fn group(rest: &str, matched: Option<&dyn Groups>) -> Option<(usize, String)> {
    let matched = matched?;
    if let Some(body) = rest.strip_prefix('{') {
        let close = body.find('}')?;
        let name = &body[..close];
        // `${2}` names a numbered group in braces, which is the regex crate's
        // own spelling and the one a reader copying its help will type.
        let text = match name.parse::<usize>() {
            Ok(index) => group_of(index, Some(matched))?,
            // A name the pattern does not have leaves the reference as it was.
            Err(_) => matched.text(matched.index_of(name)?)?,
        };
        return Some((2 + close, text));
    }
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let index: usize = digits.parse().ok()?;
    let text = group_of(index, Some(matched))?;
    Some((digits.len(), text))
}

/// The text of capture group `index`, when the pattern has such a group.
fn group_of(index: usize, matched: Option<&dyn Groups>) -> Option<String> {
    matched?.text(index)
}

/// The case a stretch of the replacement is written in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Case {
    #[default]
    AsIs,
    Upper,
    Lower,
}

/// The case in force, and the one character that changes before it does.
#[derive(Debug, Default)]
struct Casing {
    base: Case,
    one: Option<Case>,
}

impl Casing {
    /// Appends `text` in the case in force, consuming a one-character change.
    fn push(&mut self, out: &mut String, text: &str) {
        let Some(one) = self.one.take() else {
            push_in(out, text, self.base);
            return;
        };
        let mut chars = text.chars();
        if let Some(first) = chars.next() {
            push_in(out, &first.to_string(), one);
        }
        push_in(out, chars.as_str(), self.base);
    }
}

/// Appends `text` to `out` in `case`.
fn push_in(out: &mut String, text: &str, case: Case) {
    match case {
        Case::AsIs => out.push_str(text),
        Case::Upper => out.extend(text.chars().flat_map(char::to_uppercase)),
        Case::Lower => out.extend(text.chars().flat_map(char::to_lowercase)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regex(pattern: &str) -> regex::Regex {
        regex::Regex::new(pattern).expect("the test's own pattern")
    }

    /// `format` against the first match of `pattern` in `text`.
    fn expanded(pattern: &str, text: &str, replacement: &str) -> String {
        let re = regex(pattern);
        let caps = re.captures(text).expect("the test's own match");
        let matched = Match {
            regex: &re,
            captures: &caps,
        };
        format(replacement, Some(&matched), true)
    }

    #[test]
    fn a_group_can_be_written_either_way() {
        for replacement in ["$2 = $1", r"\2 = \1"] {
            assert_eq!(
                expanded(r"(\w+) = (\d+)", "x = 1", replacement),
                "1 = x",
                "for {replacement}"
            );
        }
        // The whole match is `$0`, and a number in braces is the same group.
        assert_eq!(expanded(r"(\w+) = (\d+)", "x = 1", "$0"), "x = 1");
        assert_eq!(expanded(r"(\w+) = (\d+)", "x = 1", "${2}"), "1");
    }

    #[test]
    fn a_named_group_is_read_by_its_name() {
        let pattern = r"(?P<left>\w+) = (?P<right>\d+)";
        assert_eq!(
            expanded(pattern, "x = 1", "${right} <- ${left}"),
            "1 <- x"
        );
        // A name the pattern does not have is left as written.
        assert_eq!(expanded(pattern, "x = 1", "${nope}"), "${nope}");
    }

    #[test]
    fn the_three_escapes_that_cannot_be_typed_are_read() {
        assert_eq!(
            expanded("a", "a", r"one\ntwo\tthree\rfour"),
            "one\ntwo\tthree\rfour"
        );
        // A `\\` is one backslash, and the letter after an escape nothing reads
        // stays where the reader put it.
        assert_eq!(expanded("a", "a", r"a\\b"), r"a\b");
        assert_eq!(expanded("a", "a", r"\d+"), r"\d+");
    }

    #[test]
    fn normal_mode_reads_no_escapes_at_all() {
        // A reader who typed a backslash in Normal mode meant the backslash.
        assert_eq!(format(r"a\nb", None, false), r"a\nb");
        assert_eq!(format("$1", None, false), "$1");
        // Extended mode reads the escapes but has no groups to take.
        assert_eq!(format(r"a\nb", None, true), "a\nb");
        assert_eq!(format("$1", None, true), "$1");
    }

    #[test]
    fn a_stretch_is_written_in_the_case_it_is_asked_for() {
        let pattern = r"(\w+) (\w+)";
        // Upper until `\E`, then as it was.
        assert_eq!(
            expanded(pattern, "hello world", r"\U$1 $2\E and $1"),
            "HELLO WORLD and hello"
        );
        assert_eq!(
            expanded(pattern, "HELLO WORLD", r"\L$1 $2\E"),
            "hello world"
        );
        // One character at a time, and the rest of the stretch keeps the case
        // the region asked for.
        assert_eq!(expanded(pattern, "hello world", r"\u$1 $2"), "Hello world");
        assert_eq!(expanded("H", "Hello", r"\lH"), "h");
        assert_eq!(
            expanded(pattern, "hello world", r"\U\u$1 $2\E"),
            "HELLO WORLD"
        );
    }

    #[test]
    fn a_group_the_pattern_does_not_have_is_left_as_written() {
        assert_eq!(expanded(r"(\w+)", "one", "$2"), "$2");
        assert_eq!(expanded(r"(\w+)", "one", r"\2"), r"\2");
        // A group that exists and did not take part is an empty string, which
        // is what makes a replacement over an alternation predictable.
        assert_eq!(expanded(r"(a)|(b)", "a", "[$2]"), "[]");
        assert_eq!(expanded(r"(a)|(b)", "a", r"[\2]"), "[]");
    }

    #[test]
    fn a_dollar_that_starts_nothing_is_a_dollar() {
        assert_eq!(expanded("a", "a", "cost: $$5"), "cost: $5");
        assert_eq!(expanded("a", "a", "$ and $x"), "$ and $x");
        // A trailing backslash is the backslash it was.
        assert_eq!(expanded("a", "a", "ends with \\"), "ends with \\");
    }

    #[test]
    fn a_conditional_picks_the_branch_the_group_earns() {
        // `(a)|(b)`: which alternative ran is the whole question.
        assert_eq!(expanded(r"(a)|(b)", "a", "(?1one:other)"), "one");
        assert_eq!(expanded(r"(a)|(b)", "b", "(?1one:other)"), "other");
        // A group that matched the empty string did take part, so it is the
        // `yes` branch -- the difference `participated` exists for.
        assert_eq!(expanded("(a*)", "a", "(?1matched:no)"), "matched");
        assert_eq!(expanded("(a*)", "a", "[$1]"), "[a]");
        // Either branch is a replacement of its own.
        assert_eq!(expanded(r"(a)|(b)", "a", "(?1[$1]:none)"), "[a]");
        assert_eq!(expanded(r"(a)|(b)", "b", r"(?1[$1]:(\2))"), "(b)");
    }

    #[test]
    fn a_conditional_can_ask_by_name_and_write_nothing() {
        let pattern = r"(?P<left>\w+)-(?P<right>\d+)?";
        assert_eq!(
            expanded(pattern, "x-1", "(?{right}number:word)"),
            "number"
        );
        assert_eq!(expanded(pattern, "x-", "(?{left}word:number)"), "word");
        assert_eq!(expanded(pattern, "x-", "(?{right}number:word)"), "word");
        // No colon: nothing at all when the group took no part.
        assert_eq!(expanded(pattern, "x-", "[$1(?{right}!)]"), "[x]");
    }

    #[test]
    fn a_conditional_that_names_no_group_is_left_as_written() {
        // The same rule as `$9` on a two-group pattern.
        assert_eq!(expanded(r"(a)", "a", "(?3yes:no)"), "(?3yes:no)");
        assert_eq!(expanded(r"(a)", "a", "(?{nope}yes:no)"), "(?{nope}yes:no)");
        // A parenthesis that is not a conditional is the reader's own text,
        // which is what keeps a replacement of prose from being eaten.
        assert_eq!(expanded(r"(a)", "a", "(see $1)"), "(see a)");
        assert_eq!(expanded(r"(a)", "a", "("), "(");
        // No groups to ask about at all: Normal and Extended leave it alone.
        assert_eq!(format("(?1yes:no)", None, true), "(?1yes:no)");
        assert_eq!(format("(?1yes:no)", None, false), "(?1yes:no)");
    }

    #[test]
    fn a_conditional_nests_and_carries_the_case_in_force() {
        // A conditional inside a branch, and a case region that was opened
        // before it: the branch is read by the same rules and does not start the
        // stretch again.
        assert_eq!(
            expanded(r"(a)(b)?", "ab", r"\U(?2[$2]:(?1[x]:y))\E"),
            "[B]"
        );
        // The inner conditional sees the outer one's group.
        assert_eq!(expanded(r"(a)(b)?", "a", "(?1(?2both:only):none)"), "only");
        // A `)` inside a branch is the reader's text when it balances.
        assert_eq!(expanded(r"(a)", "a", "(?1(yes):no)"), "(yes)");
    }

    #[test]
    fn the_help_names_every_escape_the_formatter_reads() {
        // The Find bar shows this line, so a syntax added above without a word
        // here would be a syntax nobody can find.
        for escape in ["\\n", "\\t", "\\r", "\\\\", "\\U", "\\L", "\\E", "\\u", "\\l"] {
            assert!(HELP.contains(escape), "{escape} is not in {HELP}");
        }
        assert!(HELP.contains("$1"), "{HELP}");
        assert!(HELP.contains("${name}"), "{HELP}");
        assert!(HELP.contains("(?1yes:no)"), "{HELP}");
    }
}
