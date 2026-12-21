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

//! The second matcher: assertions, atomic groups and possessive repeats.
//!
//! The `regex` crate is the engine for most patterns, and it stays that way.
//! It matches in linear time because it cannot do the three things this module
//! exists for: a lookaround assertion asks about text the match does not
//! consume, an atomic group throws away the choices it made inside itself, and
//! a possessive repeat never gives a character back. Each of those is a promise
//! about *how* a match is reached rather than about which strings it accepts,
//! so no automaton over the accepted strings can express them. Notepad++ gets
//! them from Boost.Regex, whose help pages the manual quotes; the manual's own
//! worked examples use `(?=...)` and `(?<=...)`.
//!
//! So there are two engines, and a pattern is sent to this one only when it
//! spells one of the three constructs -- [`needs_backtracking`] is the test, and
//! it is deliberately syntactic, so that a reader can tell which engine read a
//! pattern by looking at it. Everything else keeps the crate's linear scan: a
//! plain search, which is what a find bar does on every keystroke, is not
//! slower for this module existing.
//!
//! What a pattern may say here: literals; `.`; character classes with ranges,
//! `\d`, `\w`, `\s` and `\p{...}`; the anchors `^`, `$`, `\A`, `\z`, `\Z`,
//! `\b` and `\B`; groups that capture, `(?:...)`, `(?P<name>...)`, `(?<name>...)`,
//! `(?>...)`, the four assertions, and the flag groups `(?i)`, `(?m)`, `(?s)`,
//! `(?x)` with `-` to turn one off, either bare or followed by `:`; alternation;
//! the repeats `*`, `+`, `?` and `{n}`, `{n,}`, `{n,m}` in greedy, lazy (`*?`)
//! and possessive (`*+`) form; the back references `\1`..`\9`; and `\K`.
//! Anything else is refused with a sentence naming it, because a pattern that
//! silently matched something else is worse than a pattern that says what it
//! cannot do.
//!
//! **The two the crate does not read.** `\K` moves where the match starts, which
//! a replacement needs to leave a prefix alone, and `(?x)` takes the whitespace
//! and `#` comments out of a pattern so that a long one can be laid out over
//! lines. Notepad++'s function-list definitions use both -- `cpp.xml` writes
//! `(?x)` in front of a `mainExpr` that spans four lines and `\K` in front of a
//! class name -- so [`crate::functionlist`] hands those expressions here. A
//! search pattern reaches this engine only through [`needs_backtracking`], which
//! does not look for either, so the find bar's reading of a pattern is
//! unchanged.
//!
//! The reading of a few characters is this engine's own rather than Unicode's:
//! `\d` is [`char::is_numeric`], `\p{Nd}` the same, `\w` is letters, digits and
//! `_`, and `\p{P}` is not read at all -- Rust's `char` answers the alphabetic,
//! numeric and whitespace questions and not the punctuation one. A pattern that
//! needs the exact category still has the `regex` crate, one construct away.

use std::ops::Range;

/// How many instructions one attempt at one starting position may run.
///
/// A backtracking matcher can be made to run for the life of the process by a
/// pattern like `(a+)+b` over a long run of `a`, and an editor that hangs is
/// worse than an editor that says "no match". A million steps is around ten
/// milliseconds: no pattern that a person means needs that many at one place,
/// and the search stops rather than trying the next position, so the cost of a
/// pathological pattern is one attempt rather than one per character.
pub const MATCH_LIMIT: usize = 1_000_000;

/// How many instructions a pattern may compile to.
///
/// A counted repeat is written out rather than looped -- `a{4}` is four
/// instructions, `a{10000}` ten thousand -- so the count in the pattern is the
/// size of the program. The cap is what keeps `a{1000000}` from turning into a
/// compile the reader cannot interrupt.
const PROGRAM_LIMIT: usize = 100_000;

/// Whether `pattern` spells something only a backtracking matcher can read.
///
/// A lookaround, an atomic group, or a possessive repeat. The test looks at the
/// text of the pattern and not at a parse of it, because that is the rule the
/// search documents: what a reader sees is what chooses the engine.
pub fn needs_backtracking(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut at = 0;
    let mut in_class = false;
    while at < chars.len() {
        match chars[at] {
            // An escape hides whatever it escapes, which is what keeps `\(?=`
            // a literal parenthesis and a question mark.
            '\\' => {
                at += 1;
            }
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '(' if !in_class && chars.get(at + 1) == Some(&'?') => match chars.get(at + 2) {
                Some('=') | Some('!') | Some('>') => return true,
                Some('<') => {
                    if matches!(chars.get(at + 3), Some('=') | Some('!')) {
                        return true;
                    }
                }
                _ => {}
            },
            // `a*+`, `a++`, `a{2,3}+`: a repeat followed by another `+`. A
            // `}` only ends a count when what is in front of it is one, so a
            // `\p{Greek}+` is not read as a possessive repeat.
            '*' | '+' | '?' if !in_class => {
                if chars.get(at + 1) == Some(&'+') {
                    return true;
                }
            }
            '}' if !in_class => {
                let counted = matches!(chars.get(at.wrapping_sub(1)),
                    Some(digit) if digit.is_ascii_digit() || *digit == ',');
                if counted && chars.get(at + 1) == Some(&'+') {
                    return true;
                }
            }
            _ => {}
        }
        at += 1;
    }
    false
}

/// The switches a pattern is compiled under.
///
/// Baked into the program rather than carried into the match, because the
/// inline groups (`(?i)`, `(?s:...)`) can change them part way through a
/// pattern and the change is scoped to the group it is written in.
#[derive(Debug, Clone, Copy, Default)]
pub struct Flags {
    /// Match letters without regard to case, which is the find bar's `Aa` off.
    pub case_insensitive: bool,
    /// Let `.` match a newline, which is the find bar's `\n` chip on.
    pub dot_matches_newline: bool,
    /// Read `^` and `$` as the ends of a line rather than of the text.
    ///
    /// On for every search: the manual's examples assume a declaration on any
    /// line, and `\A` and `\z` are there for a pattern that wants the ends of
    /// the document.
    pub multi_line: bool,
}

/// A compiled pattern.
pub struct Pattern {
    insts: Vec<Inst>,
    classes: Vec<Class>,
    /// How many groups there are, the whole match included.
    groups: usize,
    /// How many scratch positions the repeats need.
    marks: usize,
    names: Vec<(String, usize)>,
}

/// The groups of one match, as byte ranges into the text that was searched.
///
/// Index 0 is the whole match. `None` is a group that took no part in this
/// match, which a replacement writes as an empty string.
pub struct Found {
    pub groups: Vec<Option<Range<usize>>>,
}

/// One instruction.
///
/// Copied rather than borrowed while a match runs, so that the machine can
/// write a capture on the same line it reads the instruction from.
#[derive(Clone, Copy)]
enum Inst {
    Char { c: char, fold: bool },
    Any { newline: bool },
    Class { index: usize },
    Start { line: bool },
    End { line: bool },
    TextStart,
    TextEnd { final_newline: bool },
    Boundary { negated: bool },
    Save(usize),
    /// Try `first`; if that fails, try `second` from here.
    Split { first: usize, second: usize },
    Jmp(usize),
    Backref { group: usize, fold: bool },
    /// Run the sub-program at `sub` and keep its first answer: no coming back.
    Commit { sub: usize, next: usize },
    /// Ask the sub-program at `sub` whether it matches here, or before here.
    ///
    /// `reach` is the most characters the sub-program can consume, which is what
    /// bounds a look-behind's walk backwards: the assertion has to end at the
    /// position the run is at, so a sub-program that can consume at most `reach`
    /// characters cannot have started further back than that. `None` is a
    /// sub-program that can consume any number of them.
    Look {
        sub: usize,
        next: usize,
        ahead: bool,
        positive: bool,
        reach: Option<usize>,
    },
    SetMark(usize),
    CheckMark(usize),
    /// The end of a sub-program: its answer is the position it reached.
    Return,
    /// The end of the pattern.
    Match,
}

/// A character set, which is a list of members and whether the list is inverted.
#[derive(Clone)]
struct Class {
    negated: bool,
    members: Vec<(bool, Member)>,
    fold: bool,
}

impl Class {
    fn matches(&self, c: char) -> bool {
        let hit = if self.fold {
            self.holds(c)
                || c.to_lowercase()
                    .any(|other| other != c && self.holds(other))
                || c.to_uppercase()
                    .any(|other| other != c && self.holds(other))
        } else {
            self.holds(c)
        };
        hit != self.negated
    }

    /// Whether one member holds, ignoring the set's own inversion.
    fn holds(&self, c: char) -> bool {
        self.members
            .iter()
            .any(|(inverted, member)| member.holds(c) != *inverted)
    }
}

/// One entry of a character set.
#[derive(Clone, Copy)]
enum Member {
    Range(char, char),
    Digit,
    Word,
    Space,
    Property(Prop),
}

impl Member {
    fn holds(self, c: char) -> bool {
        match self {
            Member::Range(first, last) => (first..=last).contains(&c),
            Member::Digit => c.is_numeric(),
            Member::Word => is_word(c),
            Member::Space => c.is_whitespace(),
            Member::Property(prop) => prop.holds(c),
        }
    }
}

/// A Unicode class, as far as Rust's `char` can answer one.
#[derive(Clone, Copy)]
enum Prop {
    Letter,
    Uppercase,
    Lowercase,
    Number,
    Space,
}

impl Prop {
    fn holds(self, c: char) -> bool {
        match self {
            Prop::Letter => c.is_alphabetic(),
            Prop::Uppercase => c.is_uppercase(),
            Prop::Lowercase => c.is_lowercase(),
            Prop::Number => c.is_numeric(),
            Prop::Space => c.is_whitespace(),
        }
    }

    /// The class a name stands for, which is the list this engine reads.
    fn named(name: &str) -> Option<Prop> {
        Some(match name {
            "L" | "Letter" | "Alphabetic" => Prop::Letter,
            "Lu" | "Uppercase" | "Upper" => Prop::Uppercase,
            "Ll" | "Lowercase" | "Lower" => Prop::Lowercase,
            "N" | "Nd" | "Number" | "Digit" => Prop::Number,
            "Z" | "Zs" | "Space" | "White_Space" => Prop::Space,
            _ => return None,
        })
    }
}

/// Letters, digits and `_`, which is the `\w` and the `\b` of this engine.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// One member written as a set of its own, which `\d` and `\p{L}` are.
fn one_of(negated: bool, member: Member) -> Ast {
    Ast::Set(Class {
        negated,
        members: vec![(false, member)],
        fold: false,
    })
}

// ---------------------------------------------------------------------------
// The pattern, as it is written, before it is a program.
// ---------------------------------------------------------------------------

enum Ast {
    Empty,
    Char { c: char, fold: bool },
    Any { newline: bool },
    Set(Class),
    Start { line: bool },
    End { line: bool },
    TextStart,
    TextEnd { final_newline: bool },
    Boundary { negated: bool },
    Group { index: usize, node: Box<Ast> },
    Concat(Vec<Ast>),
    Alt(Vec<Ast>),
    Repeat {
        node: Box<Ast>,
        min: usize,
        max: Option<usize>,
        greedy: bool,
        possessive: bool,
    },
    Backref { group: usize, fold: bool },
    Look { ahead: bool, positive: bool, node: Box<Ast> },
    Atomic(Box<Ast>),
    /// `\K`: the match starts where this was reached, not where it began.
    ///
    /// The function-list definitions use it to trim the text in front of a name
    /// (`((class|struct)\s+\K\w+)`), which is what the manual recommends in
    /// place of a look-behind, and the manual's own search chapter documents it
    /// for a replacement that leaves the prefix alone.
    ResetStart,
}

/// One item of a character set while it is being read.
enum Piece {
    /// A character, which may start or end a range.
    One(char),
    /// A whole class in one item: `\d`, `\p{L}`, and their negations.
    Set(bool, Member),
}

/// The flags in force while a group is being read.
#[derive(Clone, Copy)]
struct Inline {
    fold: bool,
    dot_newline: bool,
    line: bool,
    /// `(?x)`: whitespace and `#` comments are not part of the pattern.
    ///
    /// The switch exists here because the function-list definitions use it --
    /// `cpp.xml` writes `(?x)` in front of a multi-line `mainExpr` -- and a
    /// pattern carrying both that and a `\K` has nowhere else to go. A search
    /// pattern keeps the `regex` crate's reading of the same flag.
    spaced: bool,
}

/// The reader: pattern text to [`Ast`], one group at a time.
struct Reader {
    chars: Vec<char>,
    at: usize,
    groups: usize,
    names: Vec<(String, usize)>,
    flags: Inline,
}

impl Reader {
    fn new(pattern: &str, flags: Flags) -> Reader {
        Reader {
            chars: pattern.chars().collect(),
            at: 0,
            groups: 0,
            names: Vec::new(),
            flags: Inline {
                fold: flags.case_insensitive,
                dot_newline: flags.dot_matches_newline,
                line: flags.multi_line,
                spaced: false,
            },
        }
    }

    /// The whole pattern, with the one error a pattern can end on.
    fn read(&mut self) -> Result<Ast, String> {
        let node = self.alternation()?;
        if let Some(c) = self.peek() {
            // The only way out of the alternation with text left is a `)` that
            // no group opened.
            return Err(self.complain(&format!("`{c}` closes nothing")));
        }
        Ok(node)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn peek_at(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.at += 1;
        }
        c
    }

    fn complain(&self, what: &str) -> String {
        format!("{what}, at character {}", self.at.min(self.chars.len()) + 1)
    }

    fn alternation(&mut self) -> Result<Ast, String> {
        let mut branches = vec![self.concat()?];
        while self.peek() == Some('|') {
            self.bump();
            branches.push(self.concat()?);
        }
        if branches.len() == 1 {
            return Ok(branches.pop().expect("one branch"));
        }
        Ok(Ast::Alt(branches))
    }

    fn concat(&mut self) -> Result<Ast, String> {
        let mut items = Vec::new();
        loop {
            self.skip_ignorable();
            let Some(c) = self.peek() else { break };
            if c == '|' || c == ')' {
                break;
            }
            items.push(self.repeated()?);
        }
        match items.len() {
            0 => Ok(Ast::Empty),
            1 => Ok(items.pop().expect("one item")),
            _ => Ok(Ast::Concat(items)),
        }
    }

    /// One atom, and the repeat that may follow it.
    fn repeated(&mut self) -> Result<Ast, String> {
        let atom = self.atom()?;
        // A space between an atom and its repeat means nothing under `(?x)`, so
        // `a *` is `a*` rather than a `*` that repeats the space.
        self.skip_ignorable();
        let Some((min, max)) = self.count()? else {
            return Ok(atom);
        };
        let (greedy, possessive) = match self.peek() {
            Some('?') => {
                self.bump();
                (false, false)
            }
            Some('+') => {
                self.bump();
                (true, true)
            }
            _ => (true, false),
        };
        Ok(Ast::Repeat {
            node: Box::new(atom),
            min,
            max,
            greedy,
            possessive,
        })
    }

    /// The repeat written here, if one is.
    fn count(&mut self) -> Result<Option<(usize, Option<usize>)>, String> {
        let counted = match self.peek() {
            Some('*') => {
                self.bump();
                Some((0, None))
            }
            Some('+') => {
                self.bump();
                Some((1, None))
            }
            Some('?') => {
                self.bump();
                Some((0, Some(1)))
            }
            Some('{') => self.braced()?,
            _ => None,
        };
        Ok(counted)
    }

    /// `{n}`, `{n,}` and `{n,m}`.
    ///
    /// A `{` that does not begin a count is the character, which is what
    /// Notepad++ does with `a{x}` and what keeps a C block out of the way.
    fn braced(&mut self) -> Result<Option<(usize, Option<usize>)>, String> {
        let start = self.at;
        self.bump();
        let Some(min) = self.number() else {
            self.at = start;
            return Ok(None);
        };
        let max = match self.bump() {
            Some('}') => Some(min),
            Some(',') => match self.peek() {
                Some('}') => {
                    self.bump();
                    None
                }
                _ => match self.number() {
                    Some(max) => {
                        if self.bump() != Some('}') {
                            self.at = start;
                            return Ok(None);
                        }
                        Some(max)
                    }
                    None => {
                        self.at = start;
                        return Ok(None);
                    }
                },
            },
            _ => {
                self.at = start;
                return Ok(None);
            }
        };
        if let Some(max) = max {
            if max < min {
                return Err(self.complain("this count runs downwards"));
            }
        }
        Ok(Some((min, max)))
    }

    fn number(&mut self) -> Option<usize> {
        let start = self.at;
        let mut digits = String::new();
        while let Some(c) = self.peek() {
            if !c.is_ascii_digit() {
                break;
            }
            digits.push(c);
            self.bump();
        }
        if self.at == start {
            return None;
        }
        digits.parse().ok()
    }

    fn atom(&mut self) -> Result<Ast, String> {
        let Some(c) = self.bump() else {
            return Err(self.complain("the pattern ends where something belongs"));
        };
        match c {
            '(' => self.group(),
            '[' => self.class(),
            '.' => Ok(Ast::Any {
                newline: self.flags.dot_newline,
            }),
            '^' => Ok(Ast::Start {
                line: self.flags.line,
            }),
            '$' => Ok(Ast::End {
                line: self.flags.line,
            }),
            '\\' => self.escape(),
            '*' | '+' | '?' => Err(self.complain(&format!("`{c}` repeats nothing"))),
            _ => Ok(Ast::Char {
                c,
                fold: self.flags.fold,
            }),
        }
    }

    /// Everything after a `(`.
    fn group(&mut self) -> Result<Ast, String> {
        if self.peek() != Some('?') {
            let index = self.capture();
            let saved = self.flags;
            let node = self.body(index)?;
            self.flags = saved;
            return Ok(node);
        }
        self.bump();
        let saved = self.flags;
        let Some(marker) = self.bump() else {
            return Err(self.complain("a `(?` ends the pattern"));
        };
        let node = match marker {
            ':' => {
                let inner = self.alternation()?;
                self.close()?;
                inner
            }
            '=' => self.assertion(true, true)?,
            '!' => self.assertion(true, false)?,
            '>' => {
                let inner = self.alternation()?;
                self.close()?;
                Ast::Atomic(Box::new(inner))
            }
            '<' => match self.bump() {
                Some('=') => self.assertion(false, true)?,
                Some('!') => self.assertion(false, false)?,
                Some(first) => self.named(first)?,
                None => return Err(self.complain("a `(?<` ends the pattern")),
            },
            'P' => {
                if self.bump() != Some('<') {
                    return Err(self.complain("`(?P` is a named group, so `<` follows it"));
                }
                match self.bump() {
                    Some(first) => self.named(first)?,
                    None => return Err(self.complain("a group name is missing")),
                }
            }
            // A flag group changes what follows it, so it hands back without
            // restoring the flags the way the groups above do.
            'i' | 'm' | 's' | 'x' | '-' => return self.flags_group(marker),
            other => {
                let what = format!("`(?{other}` is not a group this engine reads");
                return Err(self.complain(&what));
            }
        };
        self.flags = saved;
        Ok(node)
    }

    fn assertion(&mut self, ahead: bool, positive: bool) -> Result<Ast, String> {
        let inner = self.alternation()?;
        self.close()?;
        Ok(Ast::Look {
            ahead,
            positive,
            node: Box::new(inner),
        })
    }

    /// The number the next capturing group takes.
    fn capture(&mut self) -> usize {
        self.groups += 1;
        self.groups
    }

    fn body(&mut self, index: usize) -> Result<Ast, String> {
        let inner = self.alternation()?;
        self.close()?;
        Ok(Ast::Group {
            index,
            node: Box::new(inner),
        })
    }

    fn named(&mut self, first: char) -> Result<Ast, String> {
        let mut name = String::from(first);
        loop {
            match self.bump() {
                Some('>') => break,
                Some(c) if c.is_alphanumeric() || c == '_' => name.push(c),
                _ => return Err(self.complain("a group name is letters, digits and `_`")),
            }
        }
        if self.names.iter().any(|(other, _)| *other == name) {
            return Err(self.complain(&format!("`{name}` names two groups")));
        }
        let index = self.capture();
        self.names.push((name, index));
        self.body(index)
    }

    /// Whitespace and `#` comments, which `(?x)` keeps out of the pattern.
    ///
    /// Only where the switch is in force, and only outside a character set: a
    /// space inside `[...]` is still the space, and a `#` there is still the
    /// character. Nothing here reads a `{n,m}` either, so a count keeps its
    /// digits.
    fn skip_ignorable(&mut self) {
        if !self.flags.spaced {
            return;
        }
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => {
                    self.bump();
                }
                Some('#') => {
                    while let Some(c) = self.bump() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn close(&mut self) -> Result<(), String> {
        if self.peek() != Some(')') {
            return Err(self.complain("a group opened here is never closed"));
        }
        self.bump();
        Ok(())
    }

    /// `(?i)`, `(?im-s)` and `(?i:...)`.
    fn flags_group(&mut self, first: char) -> Result<Ast, String> {
        let outer = self.flags;
        let mut on = true;
        let mut next = Some(first);
        loop {
            match next {
                Some('i') => self.flags.fold = on,
                Some('m') => self.flags.line = on,
                Some('s') => self.flags.dot_newline = on,
                Some('x') => self.flags.spaced = on,
                Some('-') => on = false,
                // A bare flag group changes the rest of the group it is written
                // in, and the reader of that group restores what it saved.
                Some(')') => return Ok(Ast::Empty),
                Some(':') => {
                    let inner = self.alternation()?;
                    self.close()?;
                    self.flags = outer;
                    return Ok(inner);
                }
                Some(other) => {
                    let what = format!("`{other}` is not a flag this engine reads");
                    return Err(self.complain(&what));
                }
                None => return Err(self.complain("a flag group is never closed")),
            }
            next = self.bump();
        }
    }

    fn escape(&mut self) -> Result<Ast, String> {
        let Some(c) = self.bump() else {
            return Err(self.complain("the pattern ends in a backslash"));
        };
        let fold = self.flags.fold;
        let node = match c {
            'd' => one_of(false, Member::Digit),
            'D' => one_of(true, Member::Digit),
            'w' => one_of(false, Member::Word),
            'W' => one_of(true, Member::Word),
            's' => one_of(false, Member::Space),
            'S' => one_of(true, Member::Space),
            'p' => one_of(false, Member::Property(self.property()?)),
            'P' => one_of(true, Member::Property(self.property()?)),
            'b' => Ast::Boundary { negated: false },
            'B' => Ast::Boundary { negated: true },
            'A' => Ast::TextStart,
            'K' => Ast::ResetStart,
            'z' => Ast::TextEnd {
                final_newline: false,
            },
            'Z' => Ast::TextEnd {
                final_newline: true,
            },
            '1'..='9' => {
                let mut digits = String::from(c);
                while let Some(d) = self.peek() {
                    if !d.is_ascii_digit() {
                        break;
                    }
                    digits.push(d);
                    self.bump();
                }
                let group = digits.parse().unwrap_or(0);
                Ast::Backref { group, fold }
            }
            _ => Ast::Char {
                c: self.escaped(c)?,
                fold,
            },
        };
        Ok(node)
    }

    /// The character an escape stands for, or the sentence saying it is not one.
    ///
    /// Escaped punctuation is the character itself, which is how a pattern says
    /// `\.` or `\(`. An escaped letter is a name, and a name this engine does
    /// not know is refused rather than matched as the letter: `\q` was meant as
    /// something, and answering with `q` is a guess.
    fn escaped(&mut self, c: char) -> Result<char, String> {
        Ok(match c {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'f' => '\u{c}',
            'v' => '\u{b}',
            'a' => '\u{7}',
            'e' => '\u{1b}',
            '0' => '\0',
            'x' => self.hex(2)?,
            'u' => self.hex(4)?,
            other if other.is_ascii_alphanumeric() => {
                let what = format!("`\\{other}` is not an escape this engine reads");
                return Err(self.complain(&what));
            }
            other => other,
        })
    }

    fn hex(&mut self, digits: usize) -> Result<char, String> {
        if self.peek() == Some('{') {
            self.bump();
            let mut hex = String::new();
            while let Some(c) = self.peek() {
                if c == '}' {
                    break;
                }
                hex.push(c);
                self.bump();
            }
            if self.bump() != Some('}') {
                return Err(self.complain("a `\\x{` is never closed"));
            }
            return self.code(&hex);
        }
        let mut hex = String::new();
        for _ in 0..digits {
            match self.bump() {
                Some(c) => hex.push(c),
                None => return Err(self.complain("a hex escape is shorter than it should be")),
            }
        }
        self.code(&hex)
    }

    fn code(&self, hex: &str) -> Result<char, String> {
        if hex.is_empty() || hex.len() > 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(self.complain(&format!("`{hex}` is not a hex code point")));
        }
        u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or_else(|| self.complain(&format!("`{hex}` is not a character")))
    }

    /// The class of a `\p{...}` or `\pL`.
    fn property(&mut self) -> Result<Prop, String> {
        let name = if self.peek() == Some('{') {
            self.bump();
            let mut name = String::new();
            while let Some(c) = self.peek() {
                if c == '}' {
                    break;
                }
                name.push(c);
                self.bump();
            }
            if self.bump() != Some('}') {
                return Err(self.complain("a `\\p{` is never closed"));
            }
            name
        } else {
            match self.bump() {
                Some(c) => c.to_string(),
                None => return Err(self.complain("`\\p` names no class")),
            }
        };
        Prop::named(&name).ok_or_else(|| {
            self.complain(&format!(
                "`{name}` is not a class this engine reads, which are L, Lu, Ll, N, Nd and Z"
            ))
        })
    }

    fn class(&mut self) -> Result<Ast, String> {
        let fold = self.flags.fold;
        let mut negated = false;
        if self.peek() == Some('^') {
            self.bump();
            negated = true;
        }
        let mut members = Vec::new();
        // A `]` first is the character, which is how a set says it holds one.
        if self.peek() == Some(']') {
            self.bump();
            members.push((false, Member::Range(']', ']')));
        }
        loop {
            match self.peek() {
                None => return Err(self.complain("a `[` opened here is never closed")),
                Some(']') => {
                    self.bump();
                    break;
                }
                Some(_) => {}
            }
            match self.piece()? {
                Piece::One(first) => {
                    let ranged = self.peek() == Some('-')
                        && !matches!(self.peek_at(1), None | Some(']'));
                    if !ranged {
                        members.push((false, Member::Range(first, first)));
                        continue;
                    }
                    self.bump();
                    match self.piece()? {
                        Piece::One(last) if last < first => {
                            return Err(self.complain("this range runs downwards"))
                        }
                        Piece::One(last) => members.push((false, Member::Range(first, last))),
                        Piece::Set(_, _) => {
                            return Err(self.complain("a class cannot end a range"))
                        }
                    }
                }
                Piece::Set(inverted, member) => members.push((inverted, member)),
            }
        }
        Ok(Ast::Set(Class {
            negated,
            members,
            fold,
        }))
    }

    fn piece(&mut self) -> Result<Piece, String> {
        let Some(c) = self.bump() else {
            return Err(self.complain("a character set ends in the middle of one"));
        };
        if c != '\\' {
            return Ok(Piece::One(c));
        }
        let Some(e) = self.bump() else {
            return Err(self.complain("a character set ends in a backslash"));
        };
        Ok(match e {
            'd' => Piece::Set(false, Member::Digit),
            'D' => Piece::Set(true, Member::Digit),
            'w' => Piece::Set(false, Member::Word),
            'W' => Piece::Set(true, Member::Word),
            's' => Piece::Set(false, Member::Space),
            'S' => Piece::Set(true, Member::Space),
            'p' => Piece::Set(false, Member::Property(self.property()?)),
            'P' => Piece::Set(true, Member::Property(self.property()?)),
            // Inside a set `\b` is the backspace character, not a boundary.
            'b' => Piece::One('\u{8}'),
            other => Piece::One(self.escaped(other)?),
        })
    }
}

// ---------------------------------------------------------------------------
// The program.
// ---------------------------------------------------------------------------

/// The writer: [`Ast`] to instructions.
struct Writer {
    insts: Vec<Inst>,
    classes: Vec<Class>,
    marks: usize,
}

impl Writer {
    fn emit(&mut self, inst: Inst) -> usize {
        self.insts.push(inst);
        self.insts.len() - 1
    }

    fn compile(&mut self, ast: &Ast) -> Result<(), String> {
        match ast {
            Ast::Empty => {}
            Ast::Char { c, fold } => {
                self.emit(Inst::Char { c: *c, fold: *fold });
            }
            Ast::Any { newline } => {
                self.emit(Inst::Any { newline: *newline });
            }
            Ast::Set(class) => {
                let index = self.classes.len();
                self.classes.push(class.clone());
                self.emit(Inst::Class { index });
            }
            Ast::Start { line } => {
                self.emit(Inst::Start { line: *line });
            }
            Ast::End { line } => {
                self.emit(Inst::End { line: *line });
            }
            Ast::TextStart => {
                self.emit(Inst::TextStart);
            }
            Ast::TextEnd { final_newline } => {
                self.emit(Inst::TextEnd {
                    final_newline: *final_newline,
                });
            }
            Ast::Boundary { negated } => {
                self.emit(Inst::Boundary { negated: *negated });
            }
            Ast::Group { index, node } => {
                self.emit(Inst::Save(2 * index));
                self.compile(node)?;
                self.emit(Inst::Save(2 * index + 1));
            }
            Ast::Concat(items) => {
                for item in items {
                    self.compile(item)?;
                }
            }
            Ast::Alt(branches) => self.alt(branches)?,
            Ast::Repeat {
                node,
                min,
                max,
                greedy,
                possessive,
            } => self.repeat(node, *min, *max, *greedy, *possessive)?,
            Ast::Backref { group, fold } => {
                self.emit(Inst::Backref {
                    group: *group,
                    fold: *fold,
                });
            }
            Ast::Look {
                ahead,
                positive,
                node,
            } => {
                let here = self.emit(Inst::Look {
                    sub: 0,
                    next: 0,
                    ahead: *ahead,
                    positive: *positive,
                    reach: None,
                });
                let sub = self.insts.len();
                self.compile(node)?;
                self.emit(Inst::Return);
                let next = self.insts.len();
                self.insts[here] = Inst::Look {
                    sub,
                    next,
                    ahead: *ahead,
                    positive: *positive,
                    reach: self.reach(sub),
                };
            }
            Ast::Atomic(node) => {
                let at = self.emit(Inst::Commit { sub: 0, next: 0 });
                let sub = self.insts.len();
                self.compile(node)?;
                self.emit(Inst::Return);
                let next = self.insts.len();
                self.insts[at] = Inst::Commit { sub, next };
            }
            // Group 0's start is what `\K` moves, and a save on that slot is all
            // it takes: the trail puts the earlier position back when the
            // attempt backs out of this branch.
            Ast::ResetStart => {
                self.emit(Inst::Save(0));
            }
        }
        self.limit()?;
        Ok(())
    }

    /// The most characters the sub-program at `sub` can consume before its
    /// `Return`, or `None` if it can consume any number of them.
    ///
    /// What it is for: a look-behind asks whether the sub-program matches text
    /// *ending* at the position the run is at, and the walk backwards tries every
    /// start point. A three-character assertion was therefore three characters'
    /// worth of work per start point, back to the beginning of the document, at
    /// every position of the document: `(?<=fn )handler` on a megabyte did not
    /// finish in five minutes. With this, the walk starts `reach` characters back
    /// and no further.
    ///
    /// Conservative on purpose: a branch, a loop or a back-reference that could
    /// run any number of times answers `None`, and the walk is the one it always
    /// was. Only the bounded shapes -- literals, sets, short alternations -- get
    /// the bound, and those are what a look-behind is normally written with.
    fn reach(&self, sub: usize) -> Option<usize> {
        // Depth-first over the instruction graph, counting the consuming
        // instructions along the longest path. A node met twice is a loop, and a
        // loop can run any number of times.
        let mut seen: Vec<usize> = Vec::new();
        self.reach_from(sub, &mut seen)
    }

    fn reach_from(&self, pc: usize, seen: &mut Vec<usize>) -> Option<usize> {
        if seen.contains(&pc) {
            return None;
        }
        seen.push(pc);
        let answer = match self.insts.get(pc)? {
            Inst::Char { .. }
            | Inst::Any { .. }
            | Inst::Class { .. }
            | Inst::SetMark(_)
            | Inst::CheckMark(_) => {
                // The last three consume nothing and are not reached here; the
                // three that do consume are one character each.
                let rest = self.reach_from(pc + 1, seen);
                match (matches!(self.insts[pc], Inst::SetMark(_) | Inst::CheckMark(_)), rest) {
                    (true, Some(n)) => Some(n),
                    (true, None) => None,
                    (false, Some(n)) => n.checked_add(1),
                    (false, None) => None,
                }
            }
            Inst::Start { .. }
            | Inst::End { .. }
            | Inst::TextStart
            | Inst::TextEnd { .. }
            | Inst::Boundary { .. }
            | Inst::Save(_) => self.reach_from(pc + 1, seen),
            Inst::Jmp(to) => self.reach_from(*to, seen),
            Inst::Split { first, second } => {
                let a = self.reach_from(*first, seen);
                let b = self.reach_from(*second, seen);
                a.zip(b).map(|(a, b)| a.max(b))
            }
            Inst::Backref { .. } => None,
            Inst::Commit { sub, next } | Inst::Look { sub, next, .. } => {
                let inside = self.reach_from(*sub, seen);
                let after = self.reach_from(*next, seen);
                inside.zip(after).map(|(inside, after)| inside + after)
            }
            Inst::Return => Some(0),
            Inst::Match => Some(0),
        };
        seen.pop();
        answer
    }

    fn alt(&mut self, branches: &[Ast]) -> Result<(), String> {
        let mut exits = Vec::new();
        for (index, branch) in branches.iter().enumerate() {
            if index + 1 == branches.len() {
                self.compile(branch)?;
                break;
            }
            let split = self.emit(Inst::Split {
                first: 0,
                second: 0,
            });
            let body = self.insts.len();
            self.compile(branch)?;
            exits.push(self.emit(Inst::Jmp(0)));
            let next = self.insts.len();
            self.insts[split] = Inst::Split {
                first: body,
                second: next,
            };
        }
        let end = self.insts.len();
        for exit in exits {
            self.insts[exit] = Inst::Jmp(end);
        }
        Ok(())
    }

    fn repeat(
        &mut self,
        node: &Ast,
        min: usize,
        max: Option<usize>,
        greedy: bool,
        possessive: bool,
    ) -> Result<(), String> {
        if possessive {
            // A possessive repeat is an atomic group around the greedy one: the
            // choices the count made are thrown away, which is the whole of it.
            let at = self.emit(Inst::Commit { sub: 0, next: 0 });
            let sub = self.insts.len();
            self.repeat(node, min, max, greedy, false)?;
            self.emit(Inst::Return);
            let next = self.insts.len();
            self.insts[at] = Inst::Commit { sub, next };
            self.limit()?;
            return Ok(());
        }
        for _ in 0..min {
            self.compile(node)?;
        }
        match max {
            Some(max) => {
                // `x{2,5}` is three optional copies after the two required
                // ones, each of which either takes the body or leaves.
                let mut splits = Vec::new();
                for _ in min..max.max(min) {
                    let split = self.emit(Inst::Split {
                        first: 0,
                        second: 0,
                    });
                    let body = self.insts.len();
                    self.compile(node)?;
                    splits.push((split, body));
                }
                let out = self.insts.len();
                for (split, body) in splits {
                    self.insts[split] = if greedy {
                        Inst::Split {
                            first: body,
                            second: out,
                        }
                    } else {
                        Inst::Split {
                            first: out,
                            second: body,
                        }
                    };
                }
            }
            None => {
                let mark = self.marks;
                self.marks += 1;
                let split = self.emit(Inst::Split {
                    first: 0,
                    second: 0,
                });
                let body = self.insts.len();
                self.emit(Inst::SetMark(mark));
                self.compile(node)?;
                // A repeat whose body matched nothing would go round for ever,
                // so the mark is where the last turn started and a turn that
                // ends on it is not taken.
                self.emit(Inst::CheckMark(mark));
                self.emit(Inst::Jmp(split));
                let out = self.insts.len();
                self.insts[split] = if greedy {
                    Inst::Split {
                        first: body,
                        second: out,
                    }
                } else {
                    Inst::Split {
                        first: out,
                        second: body,
                    }
                };
            }
        }
        self.limit()?;
        Ok(())
    }

    fn limit(&self) -> Result<(), String> {
        if self.insts.len() > PROGRAM_LIMIT {
            return Err("this pattern repeats too many times to compile".to_string());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The match.
// ---------------------------------------------------------------------------

/// The characters a position is judged by.
fn char_at(text: &str, at: usize) -> Option<char> {
    text.get(at..).and_then(|rest| rest.chars().next())
}

fn char_before(text: &str, at: usize) -> Option<char> {
    text.get(..at).and_then(|head| head.chars().next_back())
}

/// The position after the character at `at`.
fn forward(text: &str, at: usize) -> usize {
    at + char_at(text, at).map_or(1, char::len_utf8)
}

/// The position of the character before `at`, if there is one.
fn backward(text: &str, at: usize) -> Option<usize> {
    text.get(..at)
        .and_then(|head| head.char_indices().next_back())
        .map(|(index, _)| index)
}

/// Whether two characters are the same letter, folded if asked.
fn same(a: char, b: char, fold: bool) -> bool {
    a == b || (fold && a.to_lowercase().eq(b.to_lowercase()))
}

/// One place a match was at, and the frame to come back to.
struct Frame {
    pc: usize,
    pos: usize,
    trail: usize,
}

/// A pattern being run over one text.
struct Machine<'a> {
    pattern: &'a Pattern,
    text: &'a str,
    caps: Vec<Option<usize>>,
    marks: Vec<usize>,
    /// Every capture written, and what it was, so a branch can be undone.
    trail: Vec<(usize, Option<usize>)>,
    steps: usize,
}

impl<'a> Machine<'a> {
    fn new(pattern: &'a Pattern, text: &'a str) -> Self {
        Self {
            pattern,
            text,
            caps: vec![None; 2 * pattern.groups],
            marks: vec![0; pattern.marks],
            trail: Vec::new(),
            steps: 0,
        }
    }

    /// Puts the machine back to the state a fresh one would be in.
    ///
    /// A scan tries every position in the text, and each try used to build a
    /// machine of its own: three allocations and three zeroings per character of
    /// the document, which on a megabyte of text is where a lookaround search
    /// spent most of its time. The vectors keep their capacity, so a position
    /// costs a `fill` rather than an allocation.
    fn reset(&mut self, pattern: &'a Pattern, text: &'a str) {
        self.pattern = pattern;
        self.text = text;
        self.steps = 0;
        self.caps.clear();
        self.caps.resize(2 * pattern.groups, None);
        self.marks.clear();
        self.marks.resize(pattern.marks, 0);
        self.trail.clear();
    }

    /// The end of the first match starting at `from`, in the order the pattern
    /// prefers them.
    ///
    /// `end_at` is set for a look-behind, which asks whether the text *ending*
    /// here matches: a sub-program that ends anywhere else is a failure and the
    /// machine keeps looking, which is what makes a look-behind of any length
    /// work.
    fn exec(&mut self, start: usize, from: usize, end_at: Option<usize>) -> Option<usize> {
        let mut frames: Vec<Frame> = Vec::new();
        let mut pc = start;
        let mut pos = from;
        'run: loop {
            self.steps += 1;
            if self.steps > MATCH_LIMIT {
                return None;
            }
            // Copied, so that the arms below are free to write a capture.
            let inst = self.pattern.insts[pc];
            match inst {
                Inst::Char { c, fold } => {
                    if let Some(got) = char_at(self.text, pos) {
                        if same(got, c, fold) {
                            pos = forward(self.text, pos);
                            pc += 1;
                            continue 'run;
                        }
                    }
                }
                Inst::Any { newline } => {
                    if let Some(got) = char_at(self.text, pos) {
                        if newline || got != '\n' {
                            pos = forward(self.text, pos);
                            pc += 1;
                            continue 'run;
                        }
                    }
                }
                Inst::Class { index } => {
                    if let Some(got) = char_at(self.text, pos) {
                        if self.pattern.classes[index].matches(got) {
                            pos = forward(self.text, pos);
                            pc += 1;
                            continue 'run;
                        }
                    }
                }
                Inst::Start { line } => {
                    if pos == 0 || (line && char_before(self.text, pos) == Some('\n')) {
                        pc += 1;
                        continue 'run;
                    }
                }
                Inst::End { line } => {
                    let at_end = pos == self.text.len()
                        || (line && char_at(self.text, pos) == Some('\n'));
                    if at_end {
                        pc += 1;
                        continue 'run;
                    }
                }
                Inst::TextStart => {
                    if pos == 0 {
                        pc += 1;
                        continue 'run;
                    }
                }
                Inst::TextEnd { final_newline } => {
                    let holds = pos == self.text.len()
                        || (final_newline
                            && char_at(self.text, pos) == Some('\n')
                            && pos + 1 == self.text.len());
                    if holds {
                        pc += 1;
                        continue 'run;
                    }
                }
                Inst::Boundary { negated } => {
                    let before = char_before(self.text, pos).is_some_and(is_word);
                    let after = char_at(self.text, pos).is_some_and(is_word);
                    if (before != after) != negated {
                        pc += 1;
                        continue 'run;
                    }
                }
                Inst::Save(slot) => {
                    self.trail.push((slot, self.caps[slot]));
                    self.caps[slot] = Some(pos);
                    pc += 1;
                    continue 'run;
                }
                Inst::Split { first, second } => {
                    frames.push(Frame {
                        pc: second,
                        pos,
                        trail: self.trail.len(),
                    });
                    pc = first;
                    continue 'run;
                }
                Inst::Jmp(target) => {
                    pc = target;
                    continue 'run;
                }
                Inst::Backref { group, fold } => {
                    let bounds = (self.caps[2 * group], self.caps[2 * group + 1]);
                    let taken = match bounds {
                        (Some(start), Some(end)) => {
                            backref_end(self.text, pos, start, end, fold)
                        }
                        _ => None,
                    };
                    if let Some(end) = taken {
                        pos = end;
                        pc += 1;
                        continue 'run;
                    }
                }
                Inst::Commit { sub, next } => {
                    if let Some(end) = self.exec(sub, pos, None) {
                        pos = end;
                        pc = next;
                        continue 'run;
                    }
                }
                Inst::Look {
                    sub,
                    next,
                    ahead,
                    positive,
                    reach,
                } => {
                    let kept = self.trail.len();
                    let holds = if ahead {
                        self.exec(sub, pos, None).is_some()
                    } else {
                        self.look_behind(sub, pos, reach)
                    };
                    // A positive assertion keeps what it captured, because a
                    // reader who wrote `(?=(\d+))` meant that group; a negative
                    // one matched in order to fail and leaves nothing behind.
                    if !(holds && positive) {
                        self.rollback(kept);
                    }
                    if holds == positive {
                        pc = next;
                        continue 'run;
                    }
                }
                Inst::SetMark(slot) => {
                    self.marks[slot] = pos;
                    pc += 1;
                    continue 'run;
                }
                Inst::CheckMark(slot) => {
                    if self.marks[slot] != pos {
                        pc += 1;
                        continue 'run;
                    }
                }
                Inst::Return => match end_at {
                    Some(end) if pos != end => {}
                    _ => return Some(pos),
                },
                Inst::Match => return Some(pos),
            }
            // Nothing above took the match on from here, so undo back to the
            // last place a choice was made and try the other way.
            let frame = frames.pop()?;
            self.rollback(frame.trail);
            pc = frame.pc;
            pos = frame.pos;
        }
    }

    /// Whether the text ending at `pos` matches the sub-program at `sub`.
    ///
    /// The walk stops `reach` characters back: a sub-program that consumes at
    /// most that many cannot start further away and still end here. `None` is a
    /// sub-program that can consume any number of characters, and then every
    /// start point is tried, as before.
    fn look_behind(&mut self, sub: usize, pos: usize, reach: Option<usize>) -> bool {
        let mut start = Some(pos);
        let mut left = reach;
        while let Some(from) = start {
            if left == Some(0) {
                // One more try at the furthest start the assertion can reach.
                let kept = self.trail.len();
                if self.exec(sub, from, Some(pos)).is_some() {
                    return true;
                }
                self.rollback(kept);
                return false;
            }
            let kept = self.trail.len();
            if self.exec(sub, from, Some(pos)).is_some() {
                return true;
            }
            self.rollback(kept);
            left = left.map(|n| n.saturating_sub(1));
            start = backward(self.text, from);
        }
        false
    }

    /// Undoes every capture written since the trail was `kept` long.
    fn rollback(&mut self, kept: usize) {
        while self.trail.len() > kept {
            if let Some((slot, was)) = self.trail.pop() {
                self.caps[slot] = was;
            }
        }
    }
}

/// The end of a back reference that holds at `pos`, if it does.
fn backref_end(text: &str, pos: usize, start: usize, end: usize, fold: bool) -> Option<usize> {
    let piece = text.get(start..end)?;
    let rest = text.get(pos..)?;
    let mut taken = 0;
    for want in piece.chars() {
        let got = rest.get(taken..)?.chars().next()?;
        if !same(got, want, fold) {
            return None;
        }
        taken += got.len_utf8();
    }
    Some(pos + taken)
}

impl Pattern {
    /// Compiles `pattern`, which must be non-empty and use [`needs_backtracking`]'s
    /// syntax to be worth reading here -- or `\K` or `(?x)`, which only the
    /// function-list reader asks for.
    pub fn new(pattern: &str, flags: Flags) -> Result<Pattern, String> {
        let mut reader = Reader::new(pattern, flags);
        let ast = reader.read()?;
        let groups = reader.groups;
        let names = reader.names;
        let mut writer = Writer {
            insts: Vec::new(),
            classes: Vec::new(),
            marks: 0,
        };
        writer.emit(Inst::Save(0));
        writer.compile(&ast)?;
        writer.emit(Inst::Save(1));
        writer.emit(Inst::Match);
        writer.limit()?;
        let pattern = Pattern {
            insts: writer.insts,
            classes: writer.classes,
            groups: groups + 1,
            marks: writer.marks,
            names,
        };
        for inst in &pattern.insts {
            if let Inst::Backref { group, .. } = inst {
                if *group >= pattern.groups {
                    return Err(format!(
                        "`\\{group}` names a group this pattern does not have"
                    ));
                }
            }
        }
        Ok(pattern)
    }

    /// How many groups there are, the whole match included, which is what a
    /// replacement asks before it reaches for `$7`.
    pub fn group_count(&self) -> usize {
        self.groups
    }

    /// The names written with `(?P<name>...)`, and the group each names.
    pub fn names(&self) -> &[(String, usize)] {
        &self.names
    }

    /// The match starting exactly at `at`, with its groups, as byte ranges.
    pub fn match_at(&self, text: &str, at: usize) -> Option<Found> {
        match self.attempt(text, at) {
            Attempt::Hit(found) => Some(found),
            Attempt::Miss | Attempt::GaveUp => None,
        }
    }

    /// One attempt at one position, which can also say that it ran out of steps.
    fn attempt(&self, text: &str, at: usize) -> Attempt {
        let mut machine = Machine::new(self, text);
        self.attempt_on(&mut machine, text, at)
    }

    /// The same, with the machine a scan reuses between positions.
    fn attempt_on<'m>(&'m self, machine: &mut Machine<'m>, text: &'m str, at: usize) -> Attempt {
        if at > text.len() || !text.is_char_boundary(at) {
            return Attempt::Miss;
        }
        machine.reset(self, text);
        let over = |machine: &Machine<'_>| machine.steps > MATCH_LIMIT;
        if machine.exec(0, at, None).is_none() {
            return if over(&machine) {
                Attempt::GaveUp
            } else {
                Attempt::Miss
            };
        }
        let mut groups = Vec::with_capacity(self.groups);
        for group in 0..self.groups {
            let (start, end) = (machine.caps[2 * group], machine.caps[2 * group + 1]);
            let (Some(start), Some(end)) = (start, end) else {
                groups.push(None);
                continue;
            };
            groups.push(Some(start..end));
        }
        Attempt::Hit(Found { groups })
    }

    /// Every match in `text`, leftmost first and none of them overlapping.
    ///
    /// A position that runs out of steps ends the walk rather than passing to
    /// the next one: a pattern that needed a million steps at one place needs
    /// them at the next place too, and trying the whole document that way is
    /// the freeze the budget exists to prevent.
    pub fn find_all(&self, text: &str) -> Vec<Range<usize>> {
        self.find_all_capped(text, usize::MAX)
    }

    /// The first `cap` matches in `text`.
    ///
    /// The engine walks the text until it runs out of it, so a pattern that
    /// matches everywhere -- `a` in a file of `aaaa` -- builds one range per byte
    /// before a caller that only wanted the first few thousand sees any of them.
    pub fn find_all_capped(&self, text: &str, cap: usize) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        let mut at = 0;
        // One machine for the whole walk rather than one per position: the walk
        // visits every character of the text, and building a machine at each of
        // them was the allocation cost of a lookaround search.
        let mut machine = Machine::new(self, text);
        while found.len() < cap {
            match self.attempt_on(&mut machine, text, at) {
                Attempt::Hit(hit) => {
                    let range = hit.groups[0].clone().expect("the whole match");
                    let start = range.start;
                    let end = range.end;
                    found.push(range);
                    // An empty match has to move on a character, or the next
                    // match would start where this one did.
                    at = if end > start {
                        end
                    } else {
                        match char_at(text, at) {
                            Some(c) => at + c.len_utf8(),
                            None => break,
                        }
                    };
                }
                Attempt::Miss => match char_at(text, at) {
                    Some(c) => at += c.len_utf8(),
                    None => break,
                },
                Attempt::GaveUp => break,
            }
        }
        found
    }
}

/// What one attempt at one position came to.
enum Attempt {
    Hit(Found),
    Miss,
    /// The pattern needed more than [`MATCH_LIMIT`] steps here.
    GaveUp,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flags a search uses: line anchors, and nothing else on.
    fn flags() -> Flags {
        Flags {
            case_insensitive: false,
            dot_matches_newline: false,
            multi_line: true,
        }
    }

    fn pattern(text: &str) -> Pattern {
        Pattern::new(text, flags()).expect("the test's own pattern")
    }

    /// Every match of `pattern` in `text`, as the strings themselves.
    fn hits(pattern_text: &str, text: &str) -> Vec<String> {
        pattern(pattern_text)
            .find_all(text)
            .into_iter()
            .map(|range| text[range].to_string())
            .collect()
    }

    /// The groups of the first match, as strings.
    fn groups(pattern_text: &str, text: &str) -> Vec<Option<String>> {
        let found = pattern(pattern_text)
            .match_at(text, 0)
            .expect("the test's own match");
        found
            .groups
            .into_iter()
            .map(|range| range.map(|range| text[range].to_string()))
            .collect()
    }

    #[test]
    fn the_three_constructs_are_what_sends_a_pattern_here() {
        for pattern in [
            r"(?=a)",
            r"(?!a)",
            r"(?<=a)",
            r"(?<!a)",
            r"(?>a)",
            r"a*+",
            r"a++",
            r"a?+",
            r"a{2,3}+",
        ] {
            assert!(needs_backtracking(pattern), "{pattern}");
        }
        // A named group is not a look-behind, and an escaped `(?=` is text.
        for pattern in [
            r"(?P<name>a)",
            r"(?<name>a)",
            r"\(\?=",
            r"[+*]",
            r"a+",
            r"a*?",
            r"(?:a)",
            r"\+",
            "",
        ] {
            assert!(!needs_backtracking(pattern), "{pattern}");
        }
    }

    #[test]
    fn a_lookahead_asks_about_what_comes_next_and_consumes_nothing() {
        // The semicolon is asked about and not taken: the match is the word.
        assert_eq!(hits(r"\w+(?=;)", "a; bb;"), vec!["a", "bb"]);
        assert_eq!(hits(r"\w+(?=;)", "a,"), Vec::<String>::new());
        // A group inside the assertion still captures, because the assertion
        // held: `(?=...)` is the manual's way of saying look but do not take.
        assert_eq!(
            groups(r"(?=(\d+))", "12x")[1],
            Some("12".to_string()),
            "the group is the text the assertion read"
        );
    }

    #[test]
    fn a_negative_lookahead_keeps_the_lines_that_are_not_comments() {
        let text = "// one\nlet x = 1;\n// two\nlet y = 2;\n";
        assert_eq!(
            hits(r"^(?!//)\w+", text),
            vec!["let", "let"],
            "only the two lines that are not comments"
        );
        // And a blank line is refused by the assertion a reader writes for it.
        assert_eq!(hits(r"^(?!\s*$).+", text).len(), 4);
    }

    #[test]
    fn a_lookbehind_reads_behind_the_match_without_moving_it() {
        assert_eq!(hits(r"(?<=\$)\d+", "$12 and 34"), vec!["12"]);
        assert_eq!(hits(r"(?<=<b>)\w+(?=</b>)", "<b>bold</b> x"), vec!["bold"]);
        // A negative one, and the manual's own shape: a word not after a space.
        assert_eq!(hits(r"(?<!\s)cat", "cat a cat"), vec!["cat"]);
    }

    #[test]
    fn a_lookbehind_of_more_than_one_length_still_ends_where_it_must() {
        // Boost allows this; PCRE would refuse a look-behind of two lengths,
        // and a reader who wrote it means "either of these, ending here".
        assert_eq!(hits(r"(?<=ab|xab)c", "abc"), vec!["c"]);
        assert_eq!(hits(r"(?<=ab|xab)c", "xabc"), vec!["c"]);
        assert_eq!(hits(r"(?<=ab|xab)c", "zzc"), Vec::<String>::new());
        // Every alternative is tried until one ends at the right place, not
        // only the one the pattern prefers: at 0 the `a` matches first and ends
        // a byte early, and the `aab` behind it is what holds here.
        assert_eq!(hits(r"(?<=a|aab)c", "aabc"), vec!["c"]);
    }

    #[test]
    fn an_atomic_group_keeps_the_choices_it_made_inside_it() {
        // `a+a` finds a match because the last `a` can be given back; the same
        // in an atomic group cannot, and the pattern fails.
        assert_eq!(hits(r"a+a", "aaaa"), vec!["aaaa"]);
        assert_eq!(hits(r"(?>a+)a", "aaaa"), Vec::<String>::new());
        // The commit is inside the group only: what follows may still choose.
        assert_eq!(hits(r"(?>a+)b", "aaab"), vec!["aaab"]);
        assert_eq!(hits(r"(?>a|ab)c", "abc"), Vec::<String>::new());
        assert_eq!(hits(r"(a|ab)c", "abc"), vec!["abc"]);
        // What the group found inside is still there to be read: an atomic
        // group throws away the choices, not the text.
        assert_eq!(
            groups(r"(?>(\d+))", "123")[1],
            Some("123".to_string())
        );
    }

    #[test]
    fn a_possessive_repeat_never_gives_a_character_back() {
        assert_eq!(hits(r"\d+\d", "123"), vec!["123"]);
        assert_eq!(hits(r"\d++\d", "123"), Vec::<String>::new());
        assert_eq!(hits(r"\d++x", "123x"), vec!["123x"]);
        // `".*"` walks back to the last quote; `".*+"` cannot walk anywhere, so
        // it finds nothing at all. That difference is the whole feature.
        assert_eq!(hits(r#"".*""#, "\"one\" and \"two\""), vec!["\"one\" and \"two\""]);
        assert_eq!(hits(r#"".*+""#, "\"one\" and \"two\""), Vec::<String>::new());
    }

    #[test]
    fn a_lazy_repeat_stops_at_the_first_chance() {
        assert_eq!(hits(r"a.*?b", "axbxb"), vec!["axb"]);
        assert_eq!(hits(r"\{.*?\}", "{a} {b}"), vec!["{a}", "{b}"]);
        assert_eq!(hits(r"a{2,3}", "aaaa"), vec!["aaa"]);
        // The shortest the count allows, twice over: two matches, not one.
        assert_eq!(hits(r"a{2,3}?", "aaaa"), vec!["aa", "aa"]);
    }

    #[test]
    fn a_group_inside_an_assertion_is_a_group_a_replacement_can_name() {
        assert_eq!(
            groups(r"(?=(\d+))", "123abc"),
            vec![Some(String::new()), Some("123".to_string())]
        );
        // A negative assertion that holds leaves its groups empty.
        assert_eq!(
            groups(r"(?!(x))(\d)", "1"),
            vec![
                Some("1".to_string()),
                None,
                Some("1".to_string())
            ]
        );
    }

    #[test]
    fn the_kinds_of_group_all_read() {
        assert_eq!(groups(r"(a)(?:b)(?P<n>c)", "abc").len(), 3);
        assert_eq!(groups(r"(a)(?:b)(?P<n>c)", "abc")[2], Some("c".to_string()));
        assert_eq!(
            pattern(r"(?P<left>\w+) (?P<right>\w+)").names(),
            &[("left".to_string(), 1), ("right".to_string(), 2)]
        );
        assert_eq!(groups(r"(?<n>a)", "a")[1], Some("a".to_string()));
    }

    #[test]
    fn a_back_reference_is_the_text_the_group_found() {
        assert_eq!(hits(r"(\w)\1", "hello"), vec!["ll"]);
        // Two words that are the same word, which is what a back reference is
        // for. `one two one` does not hold: `\w+` gives back letters one at a
        // time and lands on the `o` of `two` instead.
        assert_eq!(hits(r"(\w+) \1", "one one two"), vec!["one one"]);
        assert_eq!(hits(r"(\w+) \1", "one two one"), vec!["o o"]);
        // Folded when the pattern is, and refused when the group took nothing.
        let folded = Pattern::new(
            r"(a)\1",
            Flags {
                case_insensitive: true,
                ..flags()
            },
        )
        .expect("compile");
        assert_eq!(folded.find_all("aA").len(), 1);
        assert_eq!(hits(r"(x)?\1", "x"), Vec::<String>::new());
        assert!(Pattern::new(r"(a)\2", flags()).is_err());
    }

    #[test]
    fn the_flags_of_a_group_are_scoped_to_it() {
        let folded = |text: &str| {
            Pattern::new(
                text,
                Flags {
                    case_insensitive: true,
                    ..flags()
                },
            )
            .expect("compile")
        };
        assert_eq!(folded("a").find_all("A").len(), 1);
        // `(?-i)` turns the case back on for the rest of the pattern.
        assert_eq!(folded("(?-i:a)").find_all("A").len(), 0);
        assert_eq!(folded("(?-i)a").find_all("A").len(), 0);
        // And a scoped group leaves the flags as they were after it closes.
        assert_eq!(folded("(?i:a)A").find_all("aA").len(), 1);
        // `(?s)` lets the dot cross a line ending.
        assert_eq!(pattern("a(?s:.)c").find_all("a\nc").len(), 1);
        assert_eq!(pattern("a.c").find_all("a\nc").len(), 0);
    }

    #[test]
    fn the_anchors_read_the_line_and_the_text() {
        assert_eq!(hits(r"^b", "a\nb"), vec!["b"]);
        assert_eq!(hits(r"a$", "a\nb"), vec!["a"]);
        assert_eq!(hits(r"\Ab", "b\na"), vec!["b"]);
        assert_eq!(hits(r"\Ab", "a\nb"), Vec::<String>::new());
        assert_eq!(hits(r"a\z", "a\nb"), Vec::<String>::new());
        assert_eq!(hits(r"b\z", "a\nb"), vec!["b"]);
        // `\Z` is the end of the text, or the line ending just before it.
        assert_eq!(hits(r"b\Z", "a\nb\n"), vec!["b"]);
        assert_eq!(hits(r"a\Z", "a\n"), vec!["a"]);
        assert_eq!(hits(r"a\Z", "a\n\n"), Vec::<String>::new());
    }

    #[test]
    fn a_word_boundary_is_where_a_word_starts_or_stops() {
        assert_eq!(hits(r"\bcat\b", "cat concat cat."), vec!["cat", "cat"]);
        assert_eq!(hits(r"\Bcat", "concat"), vec!["cat"]);
        assert_eq!(hits(r"\Bcat", "cat"), Vec::<String>::new());
        assert_eq!(hits(r"\bé\b", "é"), vec!["é"]);
    }

    #[test]
    fn a_class_reads_ranges_negation_and_the_class_escapes() {
        assert_eq!(hits(r"[a-c]+", "abcd"), vec!["abc"]);
        assert_eq!(hits(r"[^a-c]+", "abcd"), vec!["d"]);
        assert_eq!(hits(r"[]]+", "a]]b"), vec!["]]"]);
        assert_eq!(hits(r"[\d]+", "a12b"), vec!["12"]);
        assert_eq!(hits(r"[\w-]+", "a-b c"), vec!["a-b", "c"]);
        assert_eq!(hits(r"[^\d\s]+", "ab 12"), vec!["ab"]);
        assert_eq!(hits(r"\p{L}+", "ab 12"), vec!["ab"]);
        assert_eq!(hits(r"\P{L}+", "ab 12"), vec![" 12"]);
        assert_eq!(hits(r"[\p{Lu}]+", "aBC"), vec!["BC"]);
        // A class is folded when the pattern is.
        let folded = Pattern::new(
            r"[a-c]+",
            Flags {
                case_insensitive: true,
                ..flags()
            },
        )
        .expect("compile");
        assert_eq!(folded.find_all("ABC").len(), 1);
    }

    #[test]
    fn an_empty_match_moves_on_one_character_at_a_time() {
        // Three places an empty match sits, and no fourth at the end.
        assert_eq!(pattern(r"(?=a)").find_all("aaa").len(), 3);
        assert_eq!(pattern(r"\b").find_all("ab cd").len(), 4);
        assert_eq!(pattern(r"(?=b)").find_all("ab").len(), 1);
    }

    #[test]
    fn a_repeat_of_something_that_matches_nothing_ends() {
        // Without the mark a repeat whose body matched empty would go round for
        // ever; with it, the loop stops and the pattern still matches.
        assert_eq!(hits(r"(a?)*b", "aab"), vec!["aab"]);
        assert_eq!(hits(r"(?:)*x", "x"), vec!["x"]);
        assert_eq!(hits(r"(?:\b)*x", "x"), vec!["x"]);
        // The whole run, then the empty match at its end, as any engine counts.
        assert_eq!(pattern(r"(a*)*").find_all("aaa").len(), 2);
    }

    #[test]
    fn the_pattern_prefers_the_first_branch_where_perl_would() {
        assert_eq!(hits(r"a|ab", "ab"), vec!["a"]);
        assert_eq!(hits(r"ab|a", "ab"), vec!["ab"]);
        assert_eq!(hits(r"(a|ab)c", "abc"), vec!["abc"]);
    }

    #[test]
    fn a_catastrophic_pattern_stops_rather_than_hang() {
        // The one pattern every backtracking engine is measured on. It would
        // need 2^40 steps to fail; the budget answers first.
        let text = "a".repeat(40);
        assert!(pattern(r"(a+)+b").find_all(&text).is_empty());
        assert!(pattern(r"(a|a)*b").find_all(&text).is_empty());
    }

    #[test]
    fn what_the_reader_refuses_says_so() {
        for (pattern, says) in [
            (r"(?q)", "not a group this engine reads"),
            (r"(?<", "ends the pattern"),
            (r"a)", "closes nothing"),
            (r"(a", "never closed"),
            (r"[a", "never closed"),
            (r"*a", "repeats nothing"),
            (r"\q", "not an escape"),
            (r"\x4", "shorter than it should be"),
            (r"\p{P}", "not a class"),
            (r"a{3,1}", "runs downwards"),
            (r"(a)\3", "does not have"),
        ] {
            let error = match Pattern::new(pattern, flags()) {
                Ok(_) => panic!("{pattern} compiled"),
                Err(error) => error,
            };
            assert!(error.contains(says), "{pattern}: {error}");
        }
    }

    #[test]
    fn a_brace_that_is_not_a_count_is_the_character() {
        assert_eq!(hits(r"a{x}", "a{x}"), vec!["a{x}"]);
        assert_eq!(hits(r"a{2", "a{2"), vec!["a{2"]);
        assert_eq!(hits(r"}b", "}b"), vec!["}b"]);
    }

    #[test]
    fn group_numbers_are_the_order_the_groups_open() {
        let one = pattern(r"((a)(b))");
        assert_eq!(one.group_count(), 4);
        let found = one.match_at("ab", 0).expect("match");
        assert_eq!(found.groups[0], Some(0..2));
        assert_eq!(found.groups[1], Some(0..2));
        assert_eq!(found.groups[2], Some(0..1));
        assert_eq!(found.groups[3], Some(1..2));
    }

    #[test]
    fn the_match_is_the_leftmost_one_from_where_the_search_stands() {
        let one = pattern(r"(?<=a)b");
        assert_eq!(one.match_at("ab", 1).and_then(|f| f.groups[0].clone()), Some(1..2));
        // Anchored: a match that would start later is not this one.
        assert!(one.match_at("ab", 0).is_none());
        assert!(one.match_at("ab", 2).is_none());
    }

    #[test]
    fn every_position_is_tried_and_a_multibyte_character_moves_whole() {
        assert_eq!(hits(r"(?<=é)x", "éx ex"), vec!["x"]);

        // The walk backwards is bounded by what the assertion can consume, which
        // is what keeps a look-behind from trying every start point in the
        // document at every position of it.
        let bounded = pattern(r"(?<=fn )handler");
        let reach = bounded.insts.iter().find_map(|inst| match inst {
            Inst::Look { reach, .. } => Some(*reach),
            _ => None,
        });
        assert_eq!(reach, Some(Some(3)), "a three character assertion");
        let loosened = pattern(r"(?<=\w+)x");
        let reach = loosened.insts.iter().find_map(|inst| match inst {
            Inst::Look { reach, .. } => Some(*reach),
            _ => None,
        });
        assert_eq!(reach, Some(None), "a loop can consume any number of them");
        assert_eq!(hits(r"(?<!é)x", "éx ex"), vec!["x"]);
        // An offset inside a character is not a place a match can start.
        assert!(pattern("x").match_at("é", 1).is_none());
    }

    #[test]
    fn a_gain_resets_where_the_match_starts() {
        // The manual's own use for it: trim the words in front of a name and
        // keep the name. `class Widget` is matched whole, and reported from the
        // space before the name.
        assert_eq!(hits(r"class \K\w+", "class Widget"), vec!["Widget"]);
        // Everything before `\K` still has to match: resetting the start does
        // not unread it.
        assert!(hits(r"struct \K\w+", "class Widget").is_empty());
        // The groups in front of it keep what they captured.
        let found = pattern(r"(class) \K(\w+)")
            .match_at("class Widget", 0)
            .expect("a match");
        assert_eq!(found.groups[0], Some(6..12));
        assert_eq!(found.groups[1], Some(0..5));
        assert_eq!(found.groups[2], Some(6..12));
        // Two of them: the match starts at the last one reached.
        assert_eq!(hits(r"a\Kb\Kc", "abc"), vec!["c"]);
        // Backing out of a branch puts the earlier start back, which is what
        // the trail is for: the first branch resets and then fails, so the
        // second one is reported from where the match really began.
        assert_eq!(hits(r"(?:a\KbX|ab)", "ab"), vec!["ab"]);
        // A `\K` outside the search's idea of `needs_backtracking`, still read
        // here: that is the function list's way in.
        assert!(!needs_backtracking(r"a\Kb"));
        assert_eq!(hits(r"a\Kb", "ab"), vec!["b"]);
    }

    #[test]
    fn the_spacing_flag_takes_the_whitespace_out_of_a_pattern() {
        // A definition laid out over several lines reads as the one line it
        // means, which is what `cpp.xml`'s `mainExpr` relies on.
        let spread = r"(?x)
            (a)   # the first
            b     # then
        ";
        assert_eq!(hits(spread, "ab"), vec!["ab"]);
        // A space before a repeat is not a space to repeat.
        assert_eq!(hits(r"(?x)a +", "  aaa"), vec!["aaa"]);
        assert_eq!(hits(r"(?x)a {2}", "aaa"), vec!["aa"]);
        // ... and one in front of an atom is not a space to match: the switch
        // takes the whitespace out of the *pattern*, not out of the text.
        assert_eq!(hits(r"(?x)  a  b", "ab"), vec!["ab"]);
        assert!(hits(r"(?x)a b", "a b").is_empty());
        // A class keeps its spaces and its `#`, which the switch is not about.
        assert_eq!(hits(r"(?x)[ #]", "a # b"), vec![" ", "#", " "]);
        // The switch is scoped to its group, and `-x` turns it back off.
        let scoped = pattern(r"(?x:a b)c d");
        assert_eq!(scoped.find_all("abc d").len(), 1);
        assert_eq!(hits(r"(?x)a(?-x: )b", "a b"), vec!["a b"]);
        // An escaped space is the space, switch or no switch.
        assert_eq!(hits(r"(?x)a\ b", "a b"), vec!["a b"]);
        // A `#` with no newline after it runs to the end of the pattern.
        assert_eq!(hits(r"(?x)a # trailing", "a"), vec!["a"]);
    }
}
