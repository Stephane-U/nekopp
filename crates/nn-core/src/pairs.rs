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

//! Which brackets and quotes close themselves as they are typed.
//!
//! Five pairs are built in -- `()`, `[]`, `{}`, `""` and `''` -- and each one
//! has a switch of its own, because a reader who wants `{` closed rarely wants
//! `'` closed in prose. On top of them sit up to [`MAX_CUSTOM`] pairs the reader
//! names, `<>` and `«»` being the two that come up.
//!
//! The backtick pair this program closed before the preference existed is a
//! custom pair by default rather than a sixth built-in: it is a markup and shell
//! habit, and the settings file that says `() [] {} "" ''` + `` `` `` is a file
//! whose every entry the reader can see and delete.
//!
//! The whole answer is one line of text -- the pairs themselves, spaced --
//! because that is what a text field in the preferences can take and what the
//! settings file can hold. [`AutoPairs::parse`] reads it, [`AutoPairs::describe`]
//! writes it, and the two round-trip: `() [] {} "" ''` is the default, an empty
//! line closes nothing.

/// The five pairs every build closes, in the order [`AutoPairs::describe`]
/// writes them.
pub const DEFAULTS: [(char, char); 5] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
];

/// How many pairs a reader can add on top of [`DEFAULTS`].
pub const MAX_CUSTOM: usize = 3;

/// The one pair this program closed before the preference existed, kept so a
/// build that upgrades does not stop closing backticks under its reader.
pub const BACKTICK: (char, char) = ('`', '`');

/// The sentence for a pair that is not two characters long.
pub const PAIR_LENGTH: &str = "a pair is two characters, like ()";

/// The sentence for a pair that is already in the list.
pub const PAIR_TAKEN: &str = "that pair is already in the list";

/// The sentence for an opener that already opens a pair.
pub const PAIR_OPENER: &str = "that character already opens a pair";

/// The sentence for a pair made of letters or digits.
pub const PAIR_LETTER: &str = "a pair cannot be made of letters";

/// The sentence for a fourth custom pair.
pub const PAIR_FULL: &str = "three custom pairs at most";

/// The pairs a document closes as it is typed.
///
/// Cloned per editor and read once per keystroke, so it is a small flat value
/// rather than a handle: five flags and at most three pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoPairs {
    /// One flag per [`DEFAULTS`] entry, in that order.
    enabled: [bool; DEFAULTS.len()],
    /// The pairs the reader added, in the order they are written, and in the
    /// order they are tried: the first opener that matches wins.
    custom: Vec<(char, char)>,
}

impl Default for AutoPairs {
    /// The five built-in pairs, plus the backtick this program has always
    /// closed: upgrading changes nothing about what typing does.
    fn default() -> Self {
        Self {
            enabled: [true; DEFAULTS.len()],
            custom: vec![BACKTICK],
        }
    }
}

impl AutoPairs {
    /// The same five pairs with nothing added.
    pub fn built_in() -> Self {
        Self {
            enabled: [true; DEFAULTS.len()],
            custom: Vec::new(),
        }
    }

    /// The pairs from one line of the settings file.
    ///
    /// Every whitespace-separated token is a pair written as its two
    /// characters, so the line reads like the pairs it holds: `() [] {} "" ''`.
    /// A token that matches a built-in pair sets its switch; any other pair is
    /// added, and refuses the same things [`AutoPairs::add`] refuses. A pair
    /// written twice is refused rather than folded in, because the reader who
    /// wrote it twice is asking whether it took.
    pub fn parse(spec: &str) -> Result<Self, &'static str> {
        let mut pairs = Self {
            enabled: [false; DEFAULTS.len()],
            custom: Vec::new(),
        };
        for token in spec.split_whitespace() {
            let mut chars = token.chars();
            let (Some(open), Some(close), None) = (chars.next(), chars.next(), chars.next()) else {
                return Err(PAIR_LENGTH);
            };
            if let Some(index) = DEFAULTS.iter().position(|&pair| pair == (open, close)) {
                if pairs.enabled[index] {
                    return Err(PAIR_TAKEN);
                }
                pairs.enabled[index] = true;
                continue;
            }
            pairs.add(open, close)?;
        }
        Ok(pairs)
    }

    /// The pairs as one line, in the form [`AutoPairs::parse`] reads back.
    pub fn describe(&self) -> String {
        let mut out = String::new();
        for (index, &(open, close)) in DEFAULTS.iter().enumerate() {
            if self.enabled[index] {
                push_pair(&mut out, open, close);
            }
        }
        for &(open, close) in &self.custom {
            push_pair(&mut out, open, close);
        }
        out
    }

    /// What the preferences row shows: how much of the list is on.
    ///
    /// A count rather than the pair list, because the row is one line in a
    /// panel and the pair list is what the field behind it is for.
    pub fn summary(&self) -> String {
        let on = self.enabled.iter().filter(|&&flag| flag).count();
        let built_in = DEFAULTS.len();
        match self.custom.len() {
            0 => format!("{on} of {built_in}"),
            added => format!("{on} of {built_in} + {added}"),
        }
    }

    /// Whether this is what a document that never read the preference gets.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether nothing is closed at all.
    pub fn is_empty(&self) -> bool {
        !self.enabled.iter().any(|&flag| flag) && self.custom.is_empty()
    }

    /// The closer for `open`, when that pair is on.
    ///
    /// A built-in pair is tried first and answered by its switch, so a reader
    /// who turned `(` off does not get it back from a custom pair: [`add`]
    /// refuses an opener a built-in already holds.
    ///
    /// [`add`]: AutoPairs::add
    pub fn close_for(&self, open: char) -> Option<char> {
        if let Some(index) = DEFAULTS.iter().position(|&(built_in, _)| built_in == open) {
            return self.enabled[index].then(|| DEFAULTS[index].1);
        }
        self.custom
            .iter()
            .find(|&&(custom, _)| custom == open)
            .map(|&(_, close)| close)
    }

    /// Whether `close` closes something that is on, which is what makes typing
    /// it step over one already in the text.
    pub fn closes(&self, close: char) -> bool {
        DEFAULTS
            .iter()
            .enumerate()
            .any(|(index, &(_, built_in))| self.enabled[index] && built_in == close)
            || self.custom.iter().any(|&(_, custom)| custom == close)
    }

    /// Adds a pair, or says why it cannot be added.
    pub fn add(&mut self, open: char, close: char) -> Result<(), &'static str> {
        if open.is_alphanumeric() || close.is_alphanumeric() {
            return Err(PAIR_LETTER);
        }
        if DEFAULTS.iter().any(|&(built_in, _)| built_in == open)
            || self.custom.iter().any(|&(custom, _)| custom == open)
        {
            return Err(PAIR_OPENER);
        }
        if self.custom.len() >= MAX_CUSTOM {
            return Err(PAIR_FULL);
        }
        self.custom.push((open, close));
        Ok(())
    }

    /// The pairs a reader added, in the order they were written.
    pub fn custom(&self) -> &[(char, char)] {
        &self.custom
    }
}

/// `open` and `close` appended to `out` as one token.
fn push_pair(out: &mut String, open: char, close: char) {
    if !out.is_empty() {
        out.push(' ');
    }
    out.push(open);
    out.push(close);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_closes_the_five_pairs_and_the_backtick() {
        let pairs = AutoPairs::default();
        assert_eq!(pairs.close_for('('), Some(')'));
        assert_eq!(pairs.close_for('['), Some(']'));
        assert_eq!(pairs.close_for('{'), Some('}'));
        assert_eq!(pairs.close_for('"'), Some('"'));
        assert_eq!(pairs.close_for('\''), Some('\''));
        // The backtick is a custom pair, not a sixth built-in, but it closes.
        assert_eq!(pairs.close_for('`'), Some('`'));
        assert_eq!(pairs.close_for('a'), None);
        assert!(pairs.is_default());
        assert_eq!(pairs.summary(), "5 of 5 + 1");
    }

    #[test]
    fn the_line_round_trips_through_parsing() {
        let written = AutoPairs::default().describe();
        assert_eq!(written, "() [] {} \"\" '' ``");
        assert_eq!(AutoPairs::parse(&written), Ok(AutoPairs::default()));
        // Nothing on is an empty line, and it reads back as nothing on.
        assert!(AutoPairs::parse("").expect("empty").is_empty());
        assert!(AutoPairs::default().is_default());
        let none = AutoPairs::parse("").expect("empty");
        assert_eq!(none.describe(), "");
        assert!(!none.is_default());
    }

    #[test]
    fn a_built_in_pair_that_is_left_out_is_not_closed() {
        let pairs = AutoPairs::parse("() []").expect("two pairs");
        assert_eq!(pairs.close_for('{'), None);
        assert_eq!(pairs.close_for('"'), None);
        assert!(!pairs.closes('}'));
        assert!(pairs.closes(']'));
        assert_eq!(pairs.summary(), "2 of 5");
    }

    #[test]
    fn a_custom_pair_closes_its_own_rule() {
        let mut pairs = AutoPairs::parse("()").expect("one pair");
        pairs.add('<', '>').expect("nothing holds `<`");
        assert_eq!(pairs.close_for('<'), Some('>'));
        assert!(pairs.closes('>'));
        assert_eq!(pairs.custom(), &[('<', '>')]);
        // And the pair comes back from the line it wrote.
        let written = pairs.describe();
        assert_eq!(written, "() <>");
        assert_eq!(AutoPairs::parse(&written), Ok(pairs));
    }

    #[test]
    fn a_pair_is_refused_for_the_reason_it_is_wrong() {
        assert_eq!(AutoPairs::parse("("), Err(PAIR_LENGTH));
        assert_eq!(AutoPairs::parse("(())"), Err(PAIR_LENGTH));
        // A closer is fine on its own; an opener that is already taken is not.
        // An opener a built-in pair already holds cannot be re-paired.
        assert_eq!(AutoPairs::parse("(>"), Err(PAIR_OPENER));
        assert!(matches!(AutoPairs::parse("ab"), Err(PAIR_LETTER)));
        assert!(matches!(AutoPairs::parse("<> ab"), Err(PAIR_LETTER)));
        // One pair of the three is on already, so two more fit and a third is
        // refused.
        let mut pairs = AutoPairs::parse("()").expect("one pair");
        pairs.add('<', '>').expect("first custom");
        pairs.add('«', '»').expect("second custom");
        pairs.add('‹', '›').expect("third custom");
        assert_eq!(pairs.add('«', '»'), Err(PAIR_OPENER));
        assert_eq!(pairs.add('‹', '›'), Err(PAIR_OPENER));
        assert!(matches!(pairs.add('|', '|'), Err(PAIR_FULL)));
        assert_eq!(pairs.custom().len(), MAX_CUSTOM);
        // A pair written twice is named, rather than quietly folded in.
        assert_eq!(AutoPairs::parse("() [] ()"), Err(PAIR_TAKEN));
        assert_eq!(AutoPairs::parse("<> <>"), Err(PAIR_OPENER));
    }

    #[test]
    fn the_same_closer_can_close_two_pairs() {
        // `"` and `'` close themselves, so a custom pair may share a closer.
        let mut pairs = AutoPairs::built_in();
        pairs.add('«', '»').expect("free opener");
        assert!(pairs.closes('»'));
        assert!(pairs.closes('"'));
        // The quote's own opener still answers with the quote.
        assert_eq!(pairs.close_for('"'), Some('"'));
    }
}
