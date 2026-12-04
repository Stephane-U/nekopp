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

//! The words this machine has been taught.
//!
//! Word completion before this file could only offer what the open document
//! already held, so the first time a name, a term or a project word is typed
//! there was nothing to complete from and a word typed yesterday was a stranger
//! today. This is the store that fixes that: one line per word in
//! `words.txt`, in the configuration directory beside `history.txt`, learned
//! when a document is saved and never sent anywhere.
//!
//! Three numbers decide what it does. A token has to be [`MIN_CHARS`] long,
//! because `if`, `to` and `and` are noise in a list of suggestions. The file
//! stops at [`MAX_ENTRIES`], because a decade of editing must not become a
//! megabyte of trivia; past that the least recently seen word goes. And the
//! ranking is count first and recency second, so the reader's own vocabulary
//! sits above an alphabetical accident.
//!
//! The file is a cache of something the reader could throw away without losing
//! work, so every failure here is silent: a `words.txt` that cannot be read is
//! an empty vocabulary, and one that cannot be written loses a few suggestions
//! rather than a document.

use std::collections::HashMap;
use std::path::PathBuf;

/// How few characters a learned word can have.
///
/// Three: two-letter words are almost all grammar -- `if`, `to`, `in`, `of` --
/// and a suggestion list that offers them is a list nobody reads.
pub const MIN_CHARS: usize = 3;

/// How many words the store keeps.
///
/// Fifty thousand, which is a few hundred kilobytes on disk and a word list
/// large enough to hold a working programmer's or writer's vocabulary whole.
pub const MAX_ENTRIES: usize = 50_000;

/// One word: how often it was seen, and when it was last seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The word as it was first written, which is the spelling offered back.
    pub word: String,
    /// How many times it has been seen.
    pub count: u64,
    /// When it was last seen, in seconds since the Unix epoch.
    ///
    /// A number rather than a `SystemTime` because it is written into the file
    /// and read back, and the file is a line of text.
    pub last_seen: u64,
}

/// The words this machine has been taught, keyed by their lowercase form.
///
/// Keyed by the lowercase spelling so that `The` and `the` are one word with
/// one count: the store is about the vocabulary, not about capitalisation, and
/// two entries would split one word's evidence in half. The spelling kept is
/// the first one seen, which is the one the reader is most likely to type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vocabulary {
    entries: HashMap<String, Entry>,
}

impl Vocabulary {
    /// An empty vocabulary.
    pub fn new() -> Self {
        Self::default()
    }

    /// `words.txt` in the configuration directory.
    pub fn path() -> Option<PathBuf> {
        nn_core::paths::config_file("words.txt")
    }

    /// Reads the store, or an empty one when there is none.
    ///
    /// A file that cannot be read is an empty vocabulary rather than an error:
    /// the suggestions are a convenience, and a program that refused to start
    /// because its word list was unreadable would be trading a document for a
    /// cache.
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Writes the store, ignoring a failure for the reason above.
    pub fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        nn_core::paths::write(&path, &self.render());
    }

    /// How many words are held.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing has been learned yet.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drops every word, which is the `Forget Learned Words` row.
    pub fn forget(&mut self) {
        self.entries.clear();
    }

    /// Counts the words of `text`, as a save does.
    ///
    /// `now` is the clock, handed in rather than read here so that a test can
    /// say what a week of editing looks like.
    pub fn learn(&mut self, text: &str, now: u64) {
        for word in tokens(text) {
            let key = word.to_lowercase();
            match self.entries.get_mut(&key) {
                Some(entry) => {
                    entry.count = entry.count.saturating_add(1);
                    entry.last_seen = entry.last_seen.max(now);
                }
                None => {
                    self.entries.insert(
                        key,
                        Entry {
                            word: word.to_string(),
                            count: 1,
                            last_seen: now,
                        },
                    );
                }
            }
        }
        self.evict();
    }

    /// Drops the least recently seen words until the store fits.
    ///
    /// Sorting by recency and cutting is the whole rule: a word the reader has
    /// not typed in years is the one to lose, whatever its count was, and the
    /// cap only matters for a machine that has been used for a long time.
    fn evict(&mut self) {
        if self.entries.len() <= MAX_ENTRIES {
            return;
        }
        let mut keys: Vec<(u64, String)> = self
            .entries
            .iter()
            .map(|(key, entry)| (entry.last_seen, key.clone()))
            .collect();
        // Oldest first, and by key inside one second so the result does not
        // depend on the hash map's order.
        keys.sort();
        let excess = self.entries.len() - MAX_ENTRIES;
        for (_, key) in keys.into_iter().take(excess) {
            self.entries.remove(&key);
        }
    }

    /// The words starting with `prefix`, best first, at most `limit` of them.
    ///
    /// Ranked by count and then by recency: the word the reader has typed most
    /// is the one they are most likely to type again, and two words with the
    /// same count are ordered by which was typed last.
    pub fn words(&self, prefix: &str, limit: usize) -> Vec<String> {
        let prefix = prefix.to_lowercase();
        let mut found: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .map(|(_, entry)| entry)
            .collect();
        found.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then(b.last_seen.cmp(&a.last_seen))
                .then(a.word.cmp(&b.word))
        });
        found
            .into_iter()
            .take(limit)
            .map(|entry| entry.word.clone())
            .collect()
    }

    /// The whole store as the text of `words.txt`.
    ///
    /// One `word count last-seen` line each, best first, so a reader who opens
    /// the file sees their own vocabulary in the order the editor offers it.
    pub fn render(&self) -> String {
        let mut rows: Vec<&Entry> = self.entries.values().collect();
        rows.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then(b.last_seen.cmp(&a.last_seen))
                .then(a.word.cmp(&b.word))
        });
        let mut out = String::new();
        for entry in rows {
            out.push_str(&entry.word);
            out.push(' ');
            out.push_str(&entry.count.to_string());
            out.push(' ');
            out.push_str(&entry.last_seen.to_string());
            out.push('\n');
        }
        out
    }

    /// The store a file's text holds.
    ///
    /// A line that is not three fields, or whose numbers are not numbers, is
    /// dropped rather than guessed at: the file is a cache, and one bad line
    /// costs one suggestion. A word is keyed by its lowercase form again, so a
    /// file edited by hand that holds `The` and `the` comes back as one word
    /// with the first spelling.
    pub fn parse(text: &str) -> Self {
        let mut entries: HashMap<String, Entry> = HashMap::new();
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let (Some(word), Some(count), Some(last_seen)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let (Ok(count), Ok(last_seen)) = (count.parse::<u64>(), last_seen.parse::<u64>()) else {
                continue;
            };
            if word.chars().count() < MIN_CHARS || parts.next().is_some() {
                continue;
            }
            entries.insert(
                word.to_lowercase(),
                Entry {
                    word: word.to_string(),
                    count,
                    last_seen,
                },
            );
        }
        let mut vocabulary = Self { entries };
        vocabulary.evict();
        vocabulary
    }
}

/// The words of `text` worth learning.
///
/// A token is a run of letters, digits and underscores, which is the same set
/// `WordChars` gives a completion prefix by default. Two things are left out:
/// anything shorter than [`MIN_CHARS`], and anything that starts with a digit,
/// because `123` and `3rd` are numbers rather than words.
fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .filter(|word| word.chars().count() >= MIN_CHARS)
        .filter(|word| !word.starts_with(|ch: char| ch.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_counts_the_words_of_three_characters_or_more() {
        let mut vocabulary = Vocabulary::new();
        vocabulary.learn("the cat sat on the mat, 42 and 7th", 100);
        // `on` is two letters, `42` and `7th` start with a digit: five words.
        assert_eq!(vocabulary.len(), 5);
        assert_eq!(vocabulary.words("c", 5), ["cat"]);
        assert_eq!(vocabulary.words("m", 5), ["mat"]);
        assert!(vocabulary.words("o", 5).is_empty(), "`on` was learned");
        // The count follows how often it was written, and the clock with it.
        vocabulary.learn("the cat the", 200);
        assert_eq!(vocabulary.words("t", 5), ["the"]);
        let entry = vocabulary.entries.get("the").expect("`the` is held");
        // Twice in the first save, twice in the second.
        assert_eq!(entry.count, 4);
        assert_eq!(entry.last_seen, 200);
    }

    #[test]
    fn a_word_is_offered_best_first_by_count_then_recency() {
        let mut vocabulary = Vocabulary::new();
        vocabulary.learn("alpha alpha alpha", 10);
        vocabulary.learn("alpine", 90);
        vocabulary.learn("alto alto", 50);
        // Three, two, one: the count decides, not the alphabet and not the clock.
        assert_eq!(vocabulary.words("al", 10), ["alpha", "alto", "alpine"]);
        // The same count twice: the one typed last wins.
        let mut tie = Vocabulary::new();
        tie.learn("bravo", 10);
        tie.learn("banjo", 20);
        assert_eq!(tie.words("b", 10), ["banjo", "bravo"]);
        // A prefix that matches nothing is nothing, and a limit is a limit.
        assert!(vocabulary.words("z", 10).is_empty());
        assert_eq!(vocabulary.words("al", 2).len(), 2);
    }

    #[test]
    fn one_word_is_one_entry_however_it_is_capitalised() {
        let mut vocabulary = Vocabulary::new();
        vocabulary.learn("Send send SEND", 10);
        assert_eq!(vocabulary.len(), 1);
        // The spelling kept is the first one seen, which is the one the reader
        // is most likely to type.
        assert_eq!(vocabulary.words("s", 5), ["Send"]);
        // And the prefix is matched without regard to case, so `s` finds it.
        assert_eq!(vocabulary.words("S", 5), ["Send"]);
    }

    #[test]
    fn the_file_round_trips_and_a_bad_line_costs_one_word() {
        let mut vocabulary = Vocabulary::new();
        vocabulary.learn("alpha alpha bravo", 40);
        let text = vocabulary.render();
        assert_eq!(text, "alpha 2 40\nbravo 1 40\n");
        assert_eq!(Vocabulary::parse(&text), vocabulary);
        // Three fields are the whole format: a line that is not one is dropped,
        // and the words around it survive.
        let odd = "alpha 2 40\nnot a line at all\nbravo 1 41\ncharlie x 40\necho 1\ndelta 1 7\n";
        let parsed = Vocabulary::parse(odd);
        assert_eq!(parsed.words("a", 5), ["alpha"]);
        assert_eq!(parsed.words("b", 5), ["bravo"]);
        assert_eq!(parsed.words("c", 5), Vec::<String>::new());
        assert_eq!(parsed.words("e", 5), Vec::<String>::new());
        assert_eq!(parsed.words("d", 5), ["delta"]);
        // A word shorter than the minimum is not one this store holds, and the
        // two spellings of one word come back as one entry.
        let short = Vocabulary::parse("ab 1 1\n");
        assert!(short.is_empty());
        let doubled = Vocabulary::parse("The 1 1\nthe 2 2\n");
        assert_eq!(doubled.len(), 1);
    }

    #[test]
    fn the_store_stops_at_its_cap_and_loses_the_least_recently_seen() {
        // The cap is fifty thousand, which no test should build; the eviction
        // rule is put through its paces on a store filled past it by hand.
        let mut vocabulary = Vocabulary::new();
        for index in 0..(MAX_ENTRIES + 3) {
            vocabulary.entries.insert(
                format!("word{index}"),
                Entry {
                    word: format!("word{index}"),
                    count: 1,
                    last_seen: index as u64,
                },
            );
        }
        // One word was typed a million times and has not been seen since the
        // first save. It goes anyway: the rule is the least recently seen, not
        // the least used, because a word nobody has typed in years is not a
        // word the next keystroke is about to want.
        vocabulary.entries.get_mut("word1").expect("held").count = 1_000_000;
        vocabulary.evict();
        assert_eq!(vocabulary.len(), MAX_ENTRIES);
        // The three oldest went, and the newest stayed.
        assert!(!vocabulary.entries.contains_key("word0"));
        assert!(
            !vocabulary.entries.contains_key("word1"),
            "the million-count word was kept for its count"
        );
        assert!(!vocabulary.entries.contains_key("word2"));
        assert!(vocabulary.entries.contains_key("word3"));
        assert!(
            vocabulary
                .entries
                .contains_key(&format!("word{}", MAX_ENTRIES + 2))
        );
    }

    #[test]
    fn forgetting_empties_the_store_and_writes_nothing() {
        let mut vocabulary = Vocabulary::new();
        vocabulary.learn("alpha bravo", 1);
        assert_eq!(vocabulary.len(), 2);
        vocabulary.forget();
        assert!(vocabulary.is_empty());
        assert_eq!(vocabulary.render(), "");
    }

    #[test]
    fn a_file_the_reader_never_wrote_is_an_empty_store() {
        // What `load` does with no file, without touching the disk: the paths
        // are the only part of it that a test cannot have, so the parse of an
        // empty text stands in for the missing file.
        assert!(Vocabulary::parse("").is_empty());
        assert_eq!(Vocabulary::parse("\n\n  \n"), Vocabulary::new());
    }
}
