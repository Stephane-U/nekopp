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
use std::hash::BuildHasherDefault;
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

/// The hasher the store is keyed with.
///
/// Keys are words, the store is walked one token at a time, and a hundred
/// megabyte document is eighteen million of those: SipHash costs 27 ns a token
/// there, this costs 16, and the difference is 200 ms on the save that learns
/// it. Nothing here faces a hostile party -- the keys come out of the reader's
/// own document -- and the worst a collision can do is make one save slower.
#[derive(Clone, Default)]
struct WordHasher(u64);

impl std::hash::Hasher for WordHasher {
    fn write(&mut self, bytes: &[u8]) {
        let mut hash = self.0 ^ 0x517c_c1b7_2722_0a95;
        for &byte in bytes {
            hash = (hash.rotate_left(5) ^ u64::from(byte)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        self.0 = hash;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// The store itself: a word to its entry, keyed with [`WordHasher`].
type WordMap = HashMap<String, Entry, BuildHasherDefault<WordHasher>>;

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
#[derive(Debug, Clone, Default)]
pub struct Vocabulary {
    entries: WordMap,
    /// The keys in order, for a prefix that does not have to walk the store.
    ///
    /// Built the first time a prefix is asked for after a change, and dropped
    /// when the store changes: `words` used to check every key against the
    /// prefix, which on a full store is fifty thousand comparisons and three
    /// sorts' worth of matches per keystroke while the completion list is open.
    /// A `RefCell` because asking is what a completion popup does with a
    /// vocabulary it borrows, not one it owns.
    ordered: std::cell::RefCell<Option<Vec<String>>>,
}

impl PartialEq for Vocabulary {
    fn eq(&self, other: &Self) -> bool {
        // The prefix index is a cache of `entries`: two stores holding the same
        // words are the same store whether or not one of them has been asked
        // for a prefix.
        self.entries == other.entries
    }
}

impl Eq for Vocabulary {}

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
        self.forget_order();
    }

    /// Throws the prefix index away, because the store it indexes has changed.
    fn forget_order(&mut self) {
        *self.ordered.get_mut() = None;
    }

    /// Counts the words of `text`, as a save does.
    ///
    /// `now` is the clock, handed in rather than read here so that a test can
    /// say what a week of editing looks like. Answers whether any of the words
    /// was new, which is the one change a reader can see reflected in a name it
    /// is offered rather than in a count.
    pub fn learn(&mut self, text: &str, now: u64) -> bool {
        let learned = self.count_text(text, now);
        self.evict();
        self.forget_order();
        learned
    }

    /// Counts the words of a document, a rope chunk at a time.
    ///
    /// The same words [`Vocabulary::learn`] counts from the whole text, without
    /// the whole text: a save used to copy the document into one string first,
    /// which on a 100 MB file is 39 ms and a hundred megabytes of transient
    /// allocation spent to reach a counter.
    ///
    /// The one thing chunking has to get right is a word that straddles a
    /// boundary: the tail of one chunk and the head of the next are one word,
    /// and it is counted once, when its end arrives.
    pub fn learn_document(&mut self, doc: &nn_core::Document, now: u64) -> bool {
        let mut learned = false;
        let mut carry = String::new();
        let mut joined = String::new();
        for chunk in doc.text_chunks() {
            // The carry is empty except at the boundary of a word, so this is
            // one string's worth of copy at the few chunks that split one.
            let body: &str = match carry.is_empty() {
                true => chunk,
                false => {
                    joined.clear();
                    joined.push_str(&carry);
                    joined.push_str(chunk);
                    &joined
                }
            };
            // Everything up to the last separator is whole words. What follows
            // it is this chunk's part of a word the next one continues -- or,
            // where no chunk follows, the document's last word.
            let cut = match body.rfind(|ch: char| !is_word_char(ch)) {
                Some(at) => at + body[at..].chars().next().map_or(1, char::len_utf8),
                None => 0,
            };
            learned |= self.count_text(&body[..cut], now);
            carry.clear();
            carry.push_str(&body[cut..]);
        }
        learned |= self.count_text(&carry, now);
        self.evict();
        self.forget_order();
        learned
    }

    /// Counts the words of `text` into the store, saying whether any was new.
    ///
    /// ASCII takes the byte table and everything else takes [`tokens`]: the
    /// character rule is the definition, and the byte table is the same rule
    /// answered more cheaply for the text where a byte is a character.
    fn count_text(&mut self, text: &str, now: u64) -> bool {
        if !text.is_ascii() {
            return self.count(tokens(text), now);
        }
        let mut learned = false;
        for_each_ascii_token(text, |word| {
            learned |= self.count_one(word, now);
        });
        learned
    }

    /// Counts `words` into the store, saying whether any of them was new.
    fn count<'a>(&mut self, words: impl Iterator<Item = &'a str>, now: u64) -> bool {
        let mut learned = false;
        for word in words {
            learned |= self.count_one(word, now);
        }
        learned
    }

    /// Counts one word, keyed by its lowercase form.
    ///
    /// A word with nothing to lower is already its own key, and lowering it
    /// would allocate a string per token to say the same thing: on a 100 MB file
    /// that is fourteen million allocations at forty nanoseconds each, which is
    /// more than the rest of the counting put together.
    fn count_one(&mut self, word: &str, now: u64) -> bool {
        let lowered;
        let plain = word
            .as_bytes()
            .iter()
            .all(|byte| byte.is_ascii() && !byte.is_ascii_uppercase());
        let key: &str = match plain {
            true => word,
            false => {
                lowered = word.to_lowercase();
                &lowered
            }
        };
        match self.entries.get_mut(key) {
            Some(entry) => {
                entry.count = entry.count.saturating_add(1);
                entry.last_seen = entry.last_seen.max(now);
                false
            }
            None => {
                self.entries.insert(
                    key.to_string(),
                    Entry {
                        word: word.to_string(),
                        count: 1,
                        last_seen: now,
                    },
                );
                true
            }
        }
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
        let excess = self.entries.len() - MAX_ENTRIES;
        // Oldest first, and by key inside one second so the result does not
        // depend on the hash map's order. Only the ones being lost have to be
        // ordered, so the store is partitioned rather than sorted: on a full
        // store that is fifty thousand comparisons instead of a sort of them,
        // and fifty strings cloned instead of fifty thousand.
        let mut keys: Vec<(u64, &str)> = self
            .entries
            .iter()
            .map(|(key, entry)| (entry.last_seen, key.as_str()))
            .collect();
        keys.select_nth_unstable_by(excess - 1, |a, b| a.cmp(b));
        let doomed: Vec<String> = keys[..excess].iter().map(|(_, key)| (*key).to_string()).collect();
        for key in doomed {
            self.entries.remove(&key);
        }
    }

    /// The words starting with `prefix`, best first, at most `limit` of them.
    ///
    /// Ranked by count and then by recency: the word the reader has typed most
    /// is the one they are most likely to type again, and two words with the
    /// same count are ordered by which was typed last.
    pub fn words(&self, prefix: &str, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let prefix = prefix.to_lowercase();
        if self.ordered.borrow().is_none() {
            let mut keys: Vec<String> = self.entries.keys().cloned().collect();
            keys.sort_unstable();
            *self.ordered.borrow_mut() = Some(keys);
        }
        let index = self.ordered.borrow();
        let keys = index.as_deref().unwrap_or_default();
        let from = keys.partition_point(|key| key.as_str() < prefix.as_str());
        let mut found: Vec<&Entry> = Vec::new();
        for key in &keys[from.min(keys.len())..] {
            if !key.starts_with(prefix.as_str()) {
                break;
            }
            if let Some(entry) = self.entries.get(key.as_str()) {
                found.push(entry);
            }
        }
        // The best `limit` of them, not a full sort of them: a prefix that
        // matches the whole store would otherwise order fifty thousand entries
        // to answer with twenty.
        let best = |a: &&Entry, b: &&Entry| {
            b.count
                .cmp(&a.count)
                .then(b.last_seen.cmp(&a.last_seen))
                .then(a.word.cmp(&b.word))
        };
        if found.len() > limit {
            found.select_nth_unstable_by(limit - 1, best);
            found.truncate(limit);
        }
        found.sort_by(best);
        found
            .into_iter()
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
        let mut entries = WordMap::default();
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
        let mut vocabulary = Self {
            entries,
            ordered: std::cell::RefCell::new(None),
        };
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
    text.split(|ch: char| !is_word_char(ch))
        .filter(|word| word.chars().count() >= MIN_CHARS)
        .filter(|word| !word.starts_with(|ch: char| ch.is_ascii_digit()))
}

/// Which bytes of an ASCII text can be part of a word.
///
/// `true` for a letter, a digit and the underscore, and `false` for everything
/// else, which is [`is_word_char`] asked of a byte.
const WORD_BYTE: [bool; 256] = {
    let mut table = [false; 256];
    let mut byte = 0usize;
    while byte < 256 {
        let at = byte as u8;
        table[byte] = (at >= b'0' && at <= b'9')
            || (at >= b'a' && at <= b'z')
            || (at >= b'A' && at <= b'Z')
            || at == b'_';
        byte += 1;
    }
    table
};

/// Calls `sink` with every word of `text`, which has to be ASCII.
///
/// The words [`tokens`] yields, without decoding: `split` reads a character at a
/// time and asks the Unicode tables whether it is alphanumeric, and on a hundred
/// megabyte file finding the spaces that way costs 375 ms of the 830 a save
/// spent learning. A byte of ASCII decides it alone.
fn for_each_ascii_token<'a>(text: &'a str, mut sink: impl FnMut(&'a str)) {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        while at < bytes.len() && !WORD_BYTE[bytes[at] as usize] {
            at += 1;
        }
        let start = at;
        while at < bytes.len() && WORD_BYTE[bytes[at] as usize] {
            at += 1;
        }
        if at - start < MIN_CHARS || bytes[start].is_ascii_digit() {
            continue;
        }
        sink(&text[start..at]);
    }
}

/// Whether `ch` can be part of a word.
///
/// One definition for the split and for the chunked learning's idea of where a
/// word ends: two copies of it would let a token be counted from the whole text
/// and not from the chunks.
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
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
    fn a_prefix_sees_a_word_learned_after_it_was_first_asked() {
        // The sorted key index is built on the first ask and dropped whenever
        // the store changes; a word learned afterwards has to be offered, and
        // a word forgotten has to stop being offered.
        let mut vocabulary = Vocabulary::new();
        assert!(vocabulary.words("al", 10).is_empty());
        vocabulary.learn("alpha", 10);
        assert_eq!(vocabulary.words("al", 10), ["alpha"]);
        vocabulary.learn("alpine", 20);
        assert_eq!(vocabulary.words("alp", 10), ["alpine", "alpha"]);
        vocabulary.forget();
        assert!(vocabulary.words("al", 10).is_empty());
        // The ordering survives the index: the count decides, as before.
        vocabulary.learn("beta beta", 30);
        vocabulary.learn("belta", 40);
        assert_eq!(vocabulary.words("be", 1), ["beta"]);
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
    fn the_byte_table_finds_the_same_words_as_the_character_rule() {
        // The table is an accelerator for the definition, so what it finds has
        // to be what `tokens` finds -- every one of these is ASCII, which is the
        // only thing the table is asked about.
        for text in [
            "",
            "the cat sat on the mat, 42 and 7th",
            "snake_case_name andCamelCase __dunder__ _x",
            "a aa aaa aaaa",
            "\t\n\r  \u{0b}\u{0c}",
            "x = 1; y = 22; zz = 333;",
            "trailing_word",
            "leading word",
        ] {
            let mut table: Vec<&str> = Vec::new();
            for_each_ascii_token(text, |word| table.push(word));
            let character: Vec<&str> = tokens(text).collect();
            assert_eq!(table, character, "on {text:?}");
        }
    }

    #[test]
    fn learning_a_document_a_chunk_at_a_time_counts_the_whole_text() {
        // A rope hands its text over in chunks, and a chunk boundary can fall
        // inside a word: the two ways in have to count the same store, or a save
        // would learn a word split in two and a count that depends on where the
        // rope happened to cut.
        for text in [
            "one two three".to_string(),
            "a".repeat(4096),
            "wordy ".repeat(2000),
            format!("{} {}", "x".repeat(1500), "y".repeat(1500)),
            ["alpha", "bravo", "charlie", "delta"]
                .iter()
                .map(|word| word.repeat(97))
                .collect::<Vec<String>>()
                .join("_"),
        ] {
            let document = nn_core::Document::from_text(&text);
            let mut whole = Vocabulary::new();
            whole.learn(&text, 50);
            let mut chunked = Vocabulary::new();
            chunked.learn_document(&document, 50);
            assert_eq!(whole, chunked, "on a document of {} bytes", text.len());
        }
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
