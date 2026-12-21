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

//! What a completion list decides, on either front-end.
//!
//! The window draws the list as shaped glyphs in a floating box and the
//! terminal draws it as cells in a box of its own, but which words are offered,
//! what accepting one inserts, how far the caret steps back, how many rows show
//! at once, and which keys refilter are one set of decisions. They live here so
//! a fix to the plural in a label or to the wrapping at the top of the list
//! cannot land in one front-end and be forgotten in the other.
//!
//! The engine does the searching: `nn_core` collects the words and matches a
//! prefix against them. What is here is the composition -- take the prefix at
//! the caret, ask the engine for candidates, turn them into rows -- and the
//! list's own state, which is a cursor and a scroll offset.

use std::path::Path;

use nn_core::paths::{complete_path, resolve_dir, split_fragment};
use nn_core::{
    collect_words_many, matching_words, path_prefix, prefix_range, scan_functions,
    WordChars,
};

/// When the list opens on its own, which is the manual's Auto-Completion page.
///
/// The four numbers and switches are one struct rather than five settings read
/// one at a time, because the answer they give is a single answer: whether the
/// list should appear under the caret now. Both front-ends ask
/// [`AutoOptions::opens`] and nothing else, so a box ticked in one shell means
/// the same keystroke in the other.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct AutoOptions {
    /// Whether it opens by itself at all.
    pub enabled: bool,
    /// How many characters of the word have to be typed first.
    pub chars: usize,
    /// Whether it opens with the caret inside a word rather than at its end.
    pub middle: bool,
    /// Whether a word that starts with a digit is left alone.
    pub ignore_numbers: bool,
    /// Whether a list with one candidate is taken without being shown.
    pub single: bool,
}

impl AutoOptions {
    /// Whether the list should open for `prefix`, typed up to the caret.
    ///
    /// `ends_word` is whether the caret stands at the end of the word it is in
    /// rather than inside it, which is what the manual's "in the middle of a
    /// word" box decides. A prefix of fewer characters than the page asks for
    /// never opens anything, and neither does one beginning with a digit when
    /// the page says to ignore numbers.
    pub fn opens(&self, prefix: &str, ends_word: bool) -> bool {
        if !self.enabled {
            return false;
        }
        if prefix.chars().count() < self.chars.max(1) {
            return false;
        }
        if !self.middle && !ends_word {
            return false;
        }
        if self.ignore_numbers && prefix.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
            return false;
        }
        true
    }
}

/// The most rows the list shows at once.
///
/// Ten, in both front-ends: a prefix that matches two hundred words still has to
/// give a box you can read, and the reader is choosing from it, not studying it.
pub const VISIBLE_ROWS: usize = 10;

/// Which completion the list is serving.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompletionMode {
    /// Words already in the active document.
    Word,
    /// Words from every open document.
    Document,
    /// Function declarations in the active document.
    Function,
    /// The names the language's API file carries, and nothing else.
    Api,
    /// Filesystem paths.
    Path,
}

impl CompletionMode {
    /// The word the status bar uses while the list is up.
    pub fn label(self) -> &'static str {
        match self {
            CompletionMode::Word => "Word completion",
            CompletionMode::Document => "Document completion",
            CompletionMode::Function => "Function completion",
            CompletionMode::Api => "Function completion from file",
            CompletionMode::Path => "Path completion",
        }
    }

    /// Whether typing `c` should refilter the list.
    ///
    /// Path completion refilters on every character, because a filename can hold
    /// dots and dashes that are not word characters. The other three only
    /// refilter on word characters: typing `(` after a half-typed word means you
    /// are done with the word, not that the word grew.
    pub fn refilters_on(self, c: char, words: &WordChars) -> bool {
        match self {
            CompletionMode::Path => !c.is_whitespace(),
            _ => words.is_word(c),
        }
    }
}

/// One row of the completion list.
///
/// A row is not a string because the four completion modes disagree about what
/// accepting one means. Word completion inserts the word it shows. Function
/// completion shows `save(path: &Path)` but inserts `save()` and leaves the
/// caret between the parentheses, because the parameters are a reminder, not
/// text you asked for. Keeping the label and the insertion apart is what lets
/// one list serve all of them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Item {
    /// What the row shows.
    pub label: String,
    /// What accepting the row inserts.
    pub insert: String,
    /// How far to move the caret back after inserting.
    pub back: usize,
}

impl Item {
    /// A row that inserts exactly what it shows.
    pub fn word(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            label: text.clone(),
            insert: text,
            back: 0,
        }
    }

    /// A row for a function: shows the signature, inserts the call.
    pub fn function(name: &str, params: &str) -> Self {
        Self {
            label: format!("{name}({params})"),
            insert: format!("{name}()"),
            back: 1,
        }
    }
}

/// The list itself: its rows, the cursor, and how far it is scrolled.
///
/// Drawn by whichever front-end owns it; this type never measures anything.
#[derive(Clone, Debug, Default)]
pub struct Candidates {
    items: Vec<Item>,
    /// Index into `items` of the highlighted row.
    selected: usize,
    /// Index of the first visible row.
    scroll: usize,
    open: bool,
}

impl Candidates {
    /// An empty, closed list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `items`. An empty list stays closed: a box with nothing in it says
    /// the wrong thing about what was found.
    pub fn show(&mut self, items: Vec<Item>) {
        self.open = !items.is_empty();
        self.items = items;
        self.selected = 0;
        self.scroll = 0;
    }

    /// Hides the list and drops the rows.
    pub fn close(&mut self) {
        self.open = false;
        self.items.clear();
        self.selected = 0;
        self.scroll = 0;
    }

    /// Whether the list is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The rows, for a front-end that draws them.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The row at `index`, if the list is that long.
    pub fn item(&self, index: usize) -> Option<&Item> {
        self.items.get(index)
    }

    /// The highlighted row, for the accept handler.
    pub fn selected(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    /// The label of the highlighted row, for a test or a status line.
    pub fn selected_label(&self) -> Option<&str> {
        self.selected().map(|item| item.label.as_str())
    }

    /// Which row is highlighted.
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// The first visible row.
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// The number of candidates.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether there is nothing to show.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The most rows a list ever shows.
    pub fn visible_rows(&self) -> usize {
        VISIBLE_ROWS
    }

    /// Moves the highlight by `delta` rows, wrapping at both ends.
    ///
    /// Wrapping rather than clamping: `Up` on the first row should reach the
    /// last one, which is what every completion list does.
    pub fn move_selection(&mut self, delta: isize) {
        if self.items.is_empty() {
            return;
        }
        let n = self.items.len() as isize;
        self.selected = (((self.selected as isize + delta) % n + n) % n) as usize;
        self.scroll_to_selection();
    }

    /// Highlights `index`, for a click on the list.
    pub fn set_selected(&mut self, index: usize) {
        if index < self.items.len() {
            self.selected = index;
            self.scroll_to_selection();
        }
    }

    /// Keeps the highlighted row inside the visible window.
    fn scroll_to_selection(&mut self) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + VISIBLE_ROWS {
            self.scroll = self.selected + 1 - VISIBLE_ROWS;
        }
    }
}


/// The word before the caret, and the characters it covers, read from the
/// document itself.
///
/// The same answer as [`prefix_range`] over a copy of the document, without the
/// copy: completion runs on a keystroke, and a fifteen megabyte document cost
/// 6.4 ms of copying to look at the twenty characters before the caret. A window
/// of [`PREFIX_WINDOW`] characters is more than any word anybody completes.
pub fn prefix_at(
    doc: &nn_core::Document,
    caret: usize,
    words: &WordChars,
) -> Option<(std::ops::Range<usize>, String)> {
    /// The furthest back a prefix is looked for.
    const PREFIX_WINDOW: usize = 256;
    let caret = caret.min(doc.len_chars());
    let from = caret.saturating_sub(PREFIX_WINDOW);
    let tail = doc.slice(from..caret);
    let range = prefix_range(&tail, caret - from, words)?;
    let prefix = tail.get(range.clone())?.to_string();
    Some((from + range.start..caret, prefix))
}

/// Whether the caret stands at the end of the word it is in.
pub fn ends_word_at(doc: &nn_core::Document, caret: usize, words: &WordChars) -> bool {
    doc.char_at(caret).is_none_or(|ch| !words.is_word(ch))
}

/// The rows word completion offers, from the document itself.
///
/// [`word_items`] for a caller that holds the document rather than a copy of its
/// text: the words are read out of a window of the document, so nothing the size
/// of the document is built to answer with at most `limit` words.
pub fn word_items_of(
    doc: &nn_core::Document,
    caret: usize,
    words: &WordChars,
    limit: usize,
) -> Vec<Item> {
    let Some((_, prefix)) = prefix_at(doc, caret, words) else {
        return Vec::new();
    };
    // A window of the document rather than all of it: the list is re-read on
    // every keystroke while it is open, and walking a fifteen megabyte file to
    // answer with at most two hundred words was 125 ms of that keystroke. A
    // document smaller than the window is read whole, which is most of them; a
    // bigger one is read around the caret, where the words being typed are.
    let text = doc.slice(word_window(doc.len_chars(), caret));
    let words = nn_core::collect_words(&text, 20_000);
    matching_items(&prefix, &words, limit)
}

/// How much of a document a word list is read from, in characters.
///
/// Two hundred and fifty-six kilobytes: several thousand distinct words of
/// source, and about a millisecond of walking.
pub const WORD_WINDOW: usize = 256 * 1024;

/// The part of a document of `chars` characters that a word list is read from.
///
/// Centred on the caret, so the words either side of the one being typed are in
/// it, and slid back at the end of a long document rather than shrinking there.
pub fn word_window(chars: usize, caret: usize) -> std::ops::Range<usize> {
    if chars <= WORD_WINDOW {
        return 0..chars;
    }
    let caret = caret.min(chars);
    let from = caret
        .saturating_sub(WORD_WINDOW / 2)
        .min(chars - WORD_WINDOW);
    from..from + WORD_WINDOW
}

/// [`vocabulary_items`] for a caller that holds the document rather than a copy
/// of its text.
pub fn vocabulary_items_of(
    doc: &nn_core::Document,
    caret: usize,
    words: &WordChars,
    vocabulary: &crate::vocabulary::Vocabulary,
    limit: usize,
) -> Vec<Item> {
    let mut items = word_items_of(doc, caret, words, limit);
    if vocabulary.is_empty() || items.len() >= limit {
        return items;
    }
    let Some((_, prefix)) = prefix_at(doc, caret, words) else {
        return items;
    };
    for word in vocabulary.words(&prefix, limit) {
        if word == prefix || items.len() >= limit {
            break;
        }
        let lower = word.to_lowercase();
        if items.iter().any(|item| item.label.to_lowercase() == lower) {
            continue;
        }
        items.push(Item::word(word));
    }
    items
}


/// The rows document completion offers: the same words, from every open
/// document.
///
/// `text` is the document being typed in, which is where the prefix comes from;
/// `pool` is the words of every open document, gathered by the front-end because
/// it is the one that knows which documents exist.
pub fn pooled_items(
    text: &str,
    caret: usize,
    words: &WordChars,
    pool: &[&str],
    limit: usize,
) -> Vec<Item> {
    let Some(range) = prefix_range(text, caret, words) else {
        return Vec::new();
    };
    let prefix = &text[range];
    let words = collect_words_many(pool, 20_000);
    matching_items(prefix, &words, limit)
}

/// The rows function completion offers: declarations in `text` whose names start
/// with the word before `caret`.
///
/// A function whose name is exactly what is typed is not offered: the reader has
/// finished that name, and `save(save(...))` is not what a completion is for.
pub fn function_items(
    text: &str,
    caret: usize,
    words: &WordChars,
    limit: usize,
) -> Vec<Item> {
    let Some(range) = prefix_range(text, caret, words) else {
        return Vec::new();
    };
    let prefix = text[range].to_lowercase();
    let mut seen: Vec<String> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    for function in scan_functions(text) {
        let name = function.name.to_lowercase();
        if name == prefix || !name.starts_with(&prefix) || seen.contains(&function.name) {
            continue;
        }
        seen.push(function.name.clone());
        items.push(Item::function(&function.name, &function.params));
        if items.len() >= limit {
            break;
        }
    }
    items
}

/// The rows a language's API file offers for the word before `caret`.
///
/// The `.api` files are one language's names, written by Notepad++ and read by
/// `nn_core::api`; they carry no signature this list can show, so a row inserts
/// the bare name and the caller decides whether to write the brackets. The
/// document's own declarations are not consulted here: this is the source on its
/// own, which is what the `Function Completion from File` row asks for.
pub fn api_items(
    text: &str,
    caret: usize,
    words: &WordChars,
    names: &[&str],
    limit: usize,
) -> Vec<Item> {
    let Some(range) = prefix_range(text, caret, words) else {
        return Vec::new();
    };
    let prefix = text[range].to_lowercase();
    let mut seen: Vec<String> = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    for name in names {
        let lower = name.to_lowercase();
        if lower == prefix || !lower.starts_with(&prefix) || seen.contains(&lower) {
            continue;
        }
        seen.push(lower);
        items.push(Item::word(*name));
        if items.len() >= limit {
            break;
        }
    }
    items
}

/// Function completion with the API file's names filling what is left.
///
/// The document first, the file second: a declaration in front of the reader is
/// the one they are looking at, and the file is a list of names the language is
/// known to have. A name both hold is offered once, from the document, because
/// that row carries the parameters.
pub fn function_items_with_api(
    text: &str,
    caret: usize,
    words: &WordChars,
    names: &[&str],
    limit: usize,
) -> Vec<Item> {
    let mut items = function_items(text, caret, words, limit);
    if names.is_empty() || items.len() >= limit {
        return items;
    }
    let Some(range) = prefix_range(text, caret, words) else {
        return items;
    };
    let prefix = text[range].to_lowercase();
    for name in names {
        if items.len() >= limit {
            break;
        }
        let lower = name.to_lowercase();
        if lower == prefix || !lower.starts_with(&prefix) {
            continue;
        }
        let shown = format!("{name}(").to_lowercase();
        if items
            .iter()
            .any(|item| item.label.to_lowercase().starts_with(&shown))
        {
            continue;
        }
        items.push(Item::word(*name));
    }
    items
}

/// The rows path completion offers for the fragment before `caret`.
///
/// `base` is the directory a relative fragment is measured from, which only the
/// front-end knows: both pass the directory of the document in front, so `src/ma`
/// in `/home/me/project/main.rs` lists `/home/me/project/src`. A directory row
/// carries its separator in the label, so taking one leaves the caret where the
/// next step of the path starts rather than at the end of a word.
pub fn path_items(text: &str, caret: usize, base: Option<&Path>, limit: usize) -> Vec<Item> {
    let Some(range) = path_prefix(text, caret) else {
        return Vec::new();
    };
    let fragment = text.get(range).unwrap_or_default();
    let (dir, stem) = split_fragment(fragment);
    let resolved = resolve_dir(base, dir);
    complete_path(&resolved, stem, limit)
        .into_iter()
        .map(|name| Item {
            label: name.clone(),
            insert: format!("{dir}{name}"),
            back: 0,
        })
        .collect()
}

/// The rows for `prefix` out of `words`, as list rows.
fn matching_items(prefix: &str, words: &[String], limit: usize) -> Vec<Item> {
    matching_words(prefix, words, limit)
        .into_iter()
        .map(Item::word)
        .collect()
}

    #[test]
    fn a_learned_word_is_offered_after_the_documents_own() {
        use crate::vocabulary::Vocabulary;
        let mut vocabulary = Vocabulary::new();
        vocabulary.learn("alphabet alphabet alphabet alphabetic alphanumeric", 10);
        let words = WordChars::default();
        // `alpha` is in the document and comes first, because it is the word the
        // reader can see; the store fills what is left, best first.
        let doc = nn_core::Document::from_text("alpha and alph");
        let items = vocabulary_items_of(&doc, doc.len_chars(), &words, &vocabulary, 10);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            ["alpha", "alphabet", "alphabetic", "alphanumeric"],
            "{labels:?}"
        );
        // An empty store leaves the document's own list alone.
        let plain = vocabulary_items_of(&doc, doc.len_chars(), &words, &Vocabulary::new(), 10);
        assert_eq!(plain.len(), 1);
        // A word already offered is not offered twice, whatever its case.
        let mut doubled = Vocabulary::new();
        doubled.learn("Alpha", 10);
        let items = vocabulary_items_of(&doc, doc.len_chars(), &words, &doubled, 10);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["alpha"], "{labels:?}");
        // And the limit is the list's limit, not one source's.
        let one = vocabulary_items_of(&doc, doc.len_chars(), &words, &vocabulary, 1);
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn the_list_opens_on_its_own_only_when_the_page_says_so() {
        let on = AutoOptions {
            enabled: true,
            chars: 3,
            middle: false,
            ignore_numbers: true,
            single: false,
        };
        // Off is off, whatever the word is.
        assert!(!AutoOptions::default().opens("abcdef", true));
        // Two letters are too few, three are enough.
        assert!(!on.opens("ab", true), "two letters opened the list");
        assert!(on.opens("abc", true));
        // Inside a word it stays shut, unless the page says otherwise -- and
        // then it is the same word that opens it.
        assert!(!on.opens("abcd", false));
        assert!(AutoOptions { middle: true, ..on }.opens("abcd", false));
        // A word that starts with a digit is a number.
        assert!(!on.opens("123", true));
        assert!(AutoOptions {
            ignore_numbers: false,
            ..on
        }
        .opens("123", true));
        // A page that asks for nothing still asks for one character: the list is
        // not meant to open on an empty word.
        let none = AutoOptions { chars: 0, ..on };
        assert!(!none.opens("", true));
        assert!(none.opens("a", true));
    }

#[cfg(test)]
mod tests {
    #[test]
    fn the_api_words_fill_what_the_document_leaves() {
        let words = WordChars::default();
        let text = "int main() {}\npri";
        let caret = text.len();
        let names = ["printf", "puts", "pri"];
        // The name being typed is not offered back, and the two that start with
        // the prefix are.
        let items = api_items(text, caret, &words, &names, 10);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["printf"]);
        // A row inserts the bare name: the file carries no signature to show.
        assert_eq!(items[0].insert, "printf");

        // The document's declarations come first and a name both hold is offered
        // once, from the document, because that row carries the parameters.
        let text = "int printf_like(int a) {}\npri";
        let caret = text.len();
        let items = function_items_with_api(text, caret, &words, &names, 10);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["printf_like(int a)", "printf"]);
    }

    #[test]
    fn an_api_name_matches_without_case_and_stops_at_the_limit() {
        let words = WordChars::default();
        let text = "int main() {}\nPR";
        let caret = text.len();
        // The file spells one name twice, in two cases: the list is about names
        // rather than about spelling, so `PR` finds it once.
        let names = ["printf", "PRINTF", "print", "puts"];
        let items = api_items(text, caret, &words, &names, 2);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["printf", "print"]);
        // A language with no file is no list, not the document's words under
        // another row's name.
        assert!(api_items(text, caret, &words, &[], 10).is_empty());
    }

    use super::*;

    fn words(names: &[&str]) -> Vec<Item> {
        names.iter().map(|name| Item::word(*name)).collect()
    }

    #[test]
    fn a_new_list_is_closed_and_showing_items_opens_it() {
        let mut list = Candidates::new();
        assert!(!list.is_open());
        list.show(words(&["alpha", "beta"]));
        assert!(list.is_open());
        assert_eq!(list.len(), 2);
        assert_eq!(list.selected_label(), Some("alpha"));
        // Nothing found is a closed list rather than an empty box.
        list.show(Vec::new());
        assert!(!list.is_open());
    }

    #[test]
    fn the_selection_wraps_at_both_ends() {
        let mut list = Candidates::new();
        list.show(words(&["a", "b", "c"]));
        list.move_selection(-1);
        assert_eq!(list.selected_label(), Some("c"));
        list.move_selection(1);
        assert_eq!(list.selected_label(), Some("a"));
        list.move_selection(2);
        assert_eq!(list.selected_label(), Some("c"));
        // A closed list has nothing to move through.
        let mut closed = Candidates::new();
        closed.move_selection(1);
        assert_eq!(closed.selected_label(), None);
    }

    #[test]
    fn the_selection_scrolls_into_view() {
        let names: Vec<String> = (0..20).map(|n| format!("word{n:02}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut list = Candidates::new();
        list.show(words(&refs));
        assert_eq!(list.scroll(), 0);
        for _ in 0..VISIBLE_ROWS {
            list.move_selection(1);
        }
        // The eleventh row is one past the window, so the window moves by one.
        assert_eq!(list.selected_index(), VISIBLE_ROWS);
        assert_eq!(list.scroll(), 1);
        // And back up again follows it.
        for _ in 0..VISIBLE_ROWS {
            list.move_selection(-1);
        }
        assert_eq!(list.scroll(), 0);
    }

    #[test]
    fn set_selected_highlights_a_row_within_the_list() {
        let mut list = Candidates::new();
        list.show(words(&["a", "b", "c"]));
        list.set_selected(2);
        assert_eq!(list.selected_label(), Some("c"));
        // An index past the end is not a selection.
        list.set_selected(9);
        assert_eq!(list.selected_label(), Some("c"));
        assert_eq!(list.item(1).map(|item| item.label.as_str()), Some("b"));
        assert!(list.item(9).is_none());
    }

    #[test]
    fn closing_drops_the_rows() {
        let mut list = Candidates::new();
        list.show(words(&["a"]));
        list.close();
        assert!(!list.is_open());
        assert!(list.is_empty());
        assert_eq!(list.selected(), None);
    }

    #[test]
    fn a_word_row_inserts_what_it_shows_and_a_function_row_inserts_the_call() {
        let word = Item::word("document");
        assert_eq!(word.label, "document");
        assert_eq!(word.insert, "document");
        assert_eq!(word.back, 0);
        let call = Item::function("save", "path: &Path");
        assert_eq!(call.label, "save(path: &Path)");
        assert_eq!(call.insert, "save()");
        assert_eq!(call.back, 1);
        // A function with no parameters still inserts its parentheses, because
        // that is where the arguments would go.
        let bare = Item::function("now", "");
        assert_eq!(bare.label, "now()");
        assert_eq!(bare.insert, "now()");
    }

    #[test]
    fn every_mode_has_a_label_and_its_own_refilter_rule() {
        assert_eq!(CompletionMode::Word.label(), "Word completion");
        assert_eq!(CompletionMode::Document.label(), "Document completion");
        assert_eq!(CompletionMode::Function.label(), "Function completion");
        assert_eq!(CompletionMode::Path.label(), "Path completion");
        // The three word modes refilter on word characters only: a `(` ends the
        // word rather than growing it.
        for mode in [
            CompletionMode::Word,
            CompletionMode::Document,
            CompletionMode::Function,
        ] {
            assert!(mode.refilters_on('a', &WordChars::default()));
            assert!(mode.refilters_on('_', &WordChars::default()));
            assert!(mode.refilters_on('7', &WordChars::default()));
            assert!(!mode.refilters_on('(', &WordChars::default()));
            assert!(!mode.refilters_on(' ', &WordChars::default()));
        }
        // Path completion refilters on the punctuation a filename can hold.
        assert!(CompletionMode::Path.refilters_on('.', &WordChars::default()));
        assert!(CompletionMode::Path.refilters_on('-', &WordChars::default()));
        assert!(!CompletionMode::Path.refilters_on(' ', &WordChars::default()));
    }

    #[test]
    fn word_completion_offers_the_words_that_extend_the_prefix() {
        let text = "document the documenter, Document and doc\n";
        let doc = nn_core::Document::from_text(text);
        // The caret is just after `doc`.
        let caret = text.find("doc\n").expect("the word") + 3;
        let items = word_items_of(&doc, caret, &WordChars::default(), 200);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        // Case-exact matches first, then the case-insensitive ones, and the word
        // being typed is never offered as its own completion.
        assert_eq!(labels, vec!["document", "documenter", "Document"]);
    }

    #[test]
    fn completion_extends_the_run_of_word_characters_that_ends_at_the_caret() {
        let doc = nn_core::Document::from_text("document\n");
        // A caret inside a word extends the part before it, which is what the
        // reader sees in front of them.
        let items = word_items_of(&doc, 3, &WordChars::default(), 200);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "document");
        // After the newline there is no word to extend, and a field of spaces is
        // not a prefix either.
        assert!(word_items_of(&doc, doc.len_chars(), &WordChars::default(), 200).is_empty());
        let blank = nn_core::Document::from_text("a \nb\n");
        assert!(word_items_of(&blank, 3, &WordChars::default(), 200).is_empty());
    }

    #[test]
    fn document_completion_pools_the_words_of_every_document() {
        let active = "sav\n";
        let pool = ["save\n", "saved = 1\n"];
        let items = pooled_items(active, 3, &WordChars::default(), &pool, 200);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, vec!["save", "saved"]);
    }

    #[test]
    fn function_completion_shows_the_signature_and_skips_a_name_already_typed() {
        let text = concat!(
            "fn save(path: &Path) {}\n",
            "fn saved(path: &Path) {}\n",
            "fn other() {}\n",
            "save\n",
        );
        let caret = text.len() - 1;
        let items = function_items(text, caret, &WordChars::default(), 200);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        // `save` is what is typed, so it is not offered; `saved` is.
        assert_eq!(labels, vec!["saved(path: &Path)"]);
        assert_eq!(items[0].insert, "saved()");
    }

    /// A scratch directory that removes itself, so the path test does not leak.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("npp-completion-{name}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch directory");
            Self(dir)
        }

        fn file(&self, name: &str) {
            std::fs::write(self.0.join(name), b"x").expect("scratch file");
        }

        fn dir(&self, name: &str) {
            std::fs::create_dir_all(self.0.join(name)).expect("scratch subdirectory");
        }

        /// A file inside a subdirectory, which is what a path fragment with a
        /// directory part in it is listing.
        fn file_in(&self, dir: &str, name: &str) {
            let dir = self.0.join(dir);
            std::fs::create_dir_all(&dir).expect("scratch subdirectory");
            std::fs::write(dir.join(name), b"x").expect("scratch file");
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn path_completion_lists_the_directory_and_splices_the_step_back_in() {
        let scratch = Scratch::new("paths");
        scratch.file("main.rs");
        scratch.file("other.txt");
        scratch.dir("src");
        scratch.file_in("src", "mod.rs");

        // A fragment has to carry a separator to be a path at all -- a bare word
        // is a word, and word completion is what offers those.
        assert!(path_items("open ma", 7, Some(&scratch.0), 200).is_empty());

        // With one, the row is the name and the insert is the name behind the
        // directory part the fragment already had.
        let text = "open ./ma";
        let items = path_items(text, text.len(), Some(&scratch.0), 200);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, vec!["main.rs"]);
        assert_eq!(items[0].insert, "./main.rs");
        assert_eq!(items[0].back, 0);

        // A directory carries its separator in the label and in the insert, so
        // taking it leaves the caret ready for the next step of the path.
        let text = "open ./sr";
        let items = path_items(text, text.len(), Some(&scratch.0), 200);
        assert_eq!(items[0].label, "src/");
        assert_eq!(items[0].insert, "./src/");

        // And a fragment with a directory part in it is resolved against the
        // document rather than against the working directory of the process.
        let text = "open src/m";
        let items = path_items(text, text.len(), Some(&scratch.0), 200);
        assert_eq!(items[0].label, "mod.rs");
        assert_eq!(items[0].insert, "src/mod.rs");

        // A directory that is not there is a closed list rather than a failure.
        let missing = scratch.0.join("nowhere/");
        assert!(path_items("open nowhere/x", 14, Some(&missing), 200).is_empty());
    }

    #[test]
    fn a_list_of_candidates_is_capped_by_the_caller() {
        let text: String = (0..50).map(|n| format!("word{n:02} ")).collect();
        let doc = nn_core::Document::from_text(&format!("{text}word"));
        let caret = text.chars().count() + 4;
        let items = word_items_of(&doc, caret, &WordChars::default(), 3);
        assert_eq!(items.len(), 3);
    }
}
