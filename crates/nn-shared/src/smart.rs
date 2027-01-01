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

//! What smart highlighting lights up, and with which two rules.
//!
//! Notepad++'s Highlighting page puts two highlighters over one pair of
//! switches: standing on a word lights up every other occurrence of it, and
//! `Style All Occurrences of Token` paints them in a numbered style. Both
//! answer to Match case and Match whole word only, which are rows of the
//! preferences dialog, and both are drawn by both front-ends. So the rules are
//! decided here and each front-end keeps only the drawing.
//!
//! The pair is one pair, not two. The page shows the two checkboxes twice, once
//! under each highlighter, but they mean the same thing in both places: a reader
//! who says case matters for the word under the caret has said it for the style
//! the Style menu paints too, and a second stored pair that always agreed with
//! the first would be a second way to say one thing.
//!
//! The third switch on that page, `Use Find dialog settings`, hands the decision
//! to the search bar's own two boxes: a reader who is already running a match
//! case search should not have to tick the same box a second time.
//!
//! A front-end that wants the highlight asks for a [`Key`] first and the ranges
//! second. The key is everything the answer depends on -- the revision, the
//! word, and the rules, with the switch that turns the whole thing off folded
//! into `rules` being `None` -- so a window and a terminal that cache the ranges
//! between frames cannot cache them past a change one of them forgot to ask
//! about. That is the one bug this shape exists to make impossible.

use std::ops::Range;

use nn_core::editor::Editor;
use nn_core::WordChars;

use crate::settings::Settings;

/// The most occurrences smart highlighting ever lights up.
///
/// Bounded because a one-letter word in a large file would otherwise queue a
/// rectangle per character in the window and recolour a cell per character in
/// the terminal, and past a few hundred the highlight stops being information.
pub const LIMIT: usize = 2000;

/// The shortest word smart highlighting will light up.
///
/// Two, because a single letter stands on every other line of a program: one
/// occurrence of `i` tells a reader nothing they did not already know.
pub const MIN_WORD: usize = 2;

/// The two rules the highlight is built with: `(match_case, whole_word)`.
///
/// `find` is the search bar's own pair, which is only read when the third switch
/// is on. Both are plain flags rather than a [`MatchMode`], because the four
/// combinations are exactly the four the multi-select menu already carries and a
/// second name for the same pair would drift.
///
/// [`MatchMode`]: crate::action::MatchMode
pub fn rules(settings: &Settings, find: (bool, bool)) -> (bool, bool) {
    if settings.smart_follow_find {
        find
    } else {
        (settings.smart_case, settings.smart_word)
    }
}

/// The two rules, or `None` when smart highlighting is switched off.
fn lit_rules(settings: &Settings, find: (bool, bool)) -> Option<(bool, bool)> {
    settings.smart_highlight.then(|| rules(settings, find))
}

/// Everything the highlight's answer depends on.
///
/// `revision` is the document's, so an edit rebuilds the ranges; `word` is the
/// word under the caret, so moving to another word does too; `rules` is the two
/// matching rules, and `None` when the switch is off -- which is also why the
/// two rows that change the rules cannot leave a stale answer behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// The document's revision when the ranges were built.
    pub revision: u64,
    /// The word under the caret, or the selection, as it was written.
    pub word: String,
    /// The two matching rules, or `None` when there is nothing to light up.
    pub rules: Option<(bool, bool)>,
    /// The word-character list the occurrences were counted with.
    ///
    /// Part of the key because the whole-word rule reads it: a reader who adds
    /// `.` in Preferences has changed which occurrences count, without touching
    /// the document or the switches.
    pub words: WordChars,
    /// The characters the occurrences were looked for in.
    ///
    /// Part of the key because the answer depends on it: a frame that scrolled
    /// asks about other rows, and a cache keyed on everything but the window
    /// would keep drawing the highlights of where the reader used to be.
    pub window: Range<usize>,
}

impl Default for Key {
    /// A key no document and no caret can produce, which is what a front-end
    /// caches on before its first frame.
    fn default() -> Self {
        Key {
            revision: u64::MAX,
            word: String::new(),
            rules: None,
            words: WordChars::default(),
            window: 0..0,
        }
    }
}

/// The key the word under the caret answers to right now.
///
/// A selection wins over the word, like the window's own rule: a reader who
/// selected a phrase meant that phrase.
pub fn key(settings: &Settings, find: (bool, bool), editor: &Editor) -> Key {
    key_in(settings, find, editor, 0..editor.doc.len_chars())
}

/// The key the word under the caret answers to, for a window of the document.
///
/// The window is what [`occurrences`] searches, and the front-ends pass the
/// screenful they are about to draw: lighting up a word means one pass over the
/// text, and a pass over the whole document on every keystroke that changes the
/// word is what made typing in a fifteen megabyte file cost ten milliseconds a
/// character.
pub fn key_in(
    settings: &Settings,
    find: (bool, bool),
    editor: &Editor,
    window: Range<usize>,
) -> Key {
    let word = editor
        .highlight_word()
        .map(|range| editor.doc.slice(range))
        .unwrap_or_default();
    // A document over the ceiling asks the Performance page first, and the
    // answer is folded into `rules` for the reason the switch is: it is part of
    // what the ranges depend on, so a reader who ticks the box sees the tint on
    // the next frame instead of on their next keystroke.
    let rules = if editor.is_large() && !settings.large_allow_smart {
        None
    } else {
        lit_rules(settings, find)
    };
    Key {
        revision: editor.doc.revision(),
        word,
        rules,
        words: editor.words().clone(),
        window,
    }
}

/// The most characters a window may hold.
///
/// A window is counted in lines, because lines are what a screen is made of in
/// both front-ends -- and in the ordinary document a line is eighty characters,
/// so four screenfuls are a few thousand and the ceiling never comes up. A
/// document of very long lines makes the count meaningless: four screens of a
/// file whose lines are five hundred thousand characters is *sixty million*
/// characters, and [`occurrences`] read every one of them on every keystroke that
/// changed the word, to light occurrences that a hundred-cell row cannot show.
/// The terminal answered a key in 19 ms on such a file and in 0.8 ms on one with
/// ordinary lines, all of it this pass.
///
/// A hundred and twenty-eight thousand characters is four screens of a very wide
/// terminal (300 columns by 60 rows is 72 000) with room to spare, so the ceiling
/// is above anything a screen of readable lines can hold.
pub const MAX_WINDOW_CHARS: usize = 128 * 1024;

/// The characters a screenful of `doc` covers, with a screen either side.
///
/// One helper for both front-ends: the window highlight is a property of what is
/// drawn, and two of them counted two ways would light different text in the two
/// programs for the same document. The margin is what makes a scroll of one line
/// a scroll rather than a rescan of the whole screen twice.
///
/// The window stops at [`MAX_WINDOW_CHARS`], counted from its top: what it leaves
/// out is the tail of a line too long to read across, which no row on the screen
/// is drawing.
pub fn window(doc: &mut nn_core::Document, scroll_line: usize, rows: usize) -> Range<usize> {
    let rows = rows.max(1);
    let lines = doc.visible_line_count().max(1);
    let first = scroll_line.saturating_sub(rows).min(lines - 1);
    let last = scroll_line.saturating_add(rows.saturating_mul(2)).min(lines - 1);
    let start = doc.line_to_char(first);
    let end = doc.line_to_char(last) + doc.line_len(last);
    let end = end.min(start.saturating_add(MAX_WINDOW_CHARS));
    start..end
}

/// Every occurrence `key` names, as character ranges, in document order.
///
/// Empty when the switch is off -- which includes a document over the ceiling
/// whose `Allow Smart Highlighting` box is clear, since [`key`] reads that box --
/// and empty when the word is shorter than [`MIN_WORD`]. Every occurrence means
/// one pass over the text, which is why the pass is over the window in the key
/// rather than the whole document: the renderer only asks about the rows it
/// draws, and a word lit two thousand lines off the screen is a word nobody
/// sees.
pub fn occurrences(editor: &Editor, key: &Key) -> Vec<Range<usize>> {
    let Some((match_case, whole_word)) = key.rules else {
        return Vec::new();
    };
    if key.word.chars().count() < MIN_WORD {
        return Vec::new();
    }
    editor.find_all_matching_in(
        &key.word,
        match_case,
        whole_word,
        LIMIT,
        key.window.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::document::Document;
    use nn_core::selection::Selection;

    fn editor(text: &str) -> Editor {
        Editor::new(Document::from_text(text))
    }

    /// Puts the caret on the first `needle`, which is where a reader clicking a
    /// word ends up.
    fn lit(settings: &Settings, editor: &mut Editor, needle: &str) -> Vec<String> {
        let at = editor.doc.text().find(needle).expect("the needle is there");
        editor.set_caret(editor.doc.byte_to_char(at));
        let key = key(settings, (false, false), editor);
        occurrences(editor, &key)
            .into_iter()
            .map(|range| editor.doc.slice(range))
            .collect()
    }

    #[test]
    fn a_window_stops_at_its_ceiling_rather_than_at_a_screen_of_long_lines() {
        // Four screens of a document whose lines are very long is tens of
        // megabytes of text, and the pass over it ran on every keystroke that
        // changed the word -- 19 ms a key in the terminal against 0.8 ms on
        // ordinary lines. The ceiling is counted from the top of the window.
        let mut doc = Document::from_text(&("x".repeat(500_000) + "\n").repeat(30));
        let window = window(&mut doc, 0, 30);
        assert_eq!(
            window.len(),
            MAX_WINDOW_CHARS,
            "a screen of long lines is not bounded by its lines"
        );
        assert!(window.end < doc.len_chars(), "the ceiling did not bite");
    }

    #[test]
    fn a_window_of_ordinary_lines_is_the_screens_it_says_it_is() {
        // The ceiling is above any screen of readable lines, so it must not
        // change what an ordinary document's window is: three screens of lines,
        // starting one screen above the scroll.
        let mut doc = Document::from_text(&("word and more words here\n").repeat(400));
        let window = window(&mut doc, 100, 20);
        let first = doc.line_to_char(80);
        let last = 100 + 40;
        let end = doc.line_to_char(last) + doc.line_len(last);
        assert_eq!(window, first..end);
        assert!(window.len() < MAX_WINDOW_CHARS);
    }

    #[test]
    fn a_window_lights_up_only_what_it_covers() {
        // The tint is asked about for the rows that are drawn, and a word lit a
        // thousand lines off the screen is a word nobody sees: the answer is the
        // window's, and the same word outside it is not in it.
        let settings = Settings::default();
        let mut text = String::new();
        for line in 0..300 {
            match line {
                0 | 150 | 299 => text.push_str("foo and padding\n"),
                _ => text.push_str("padding and more padding\n"),
            }
        }
        let mut doc = editor(&text);
        doc.set_caret(1);
        let whole = key(&settings, (false, false), &doc);
        assert_eq!(occurrences(&doc, &whole).len(), 3, "the whole document");
        // Lines 140 to 200, which hold the second `foo` and nothing else.
        let start = doc.doc.line_to_char(140);
        let end = doc.doc.line_to_char(200);
        let near = key_in(&settings, (false, false), &doc, start..end);
        let found = occurrences(&doc, &near);
        assert_eq!(found.len(), 1, "the window lit {found:?}");
        assert_eq!(doc.doc.slice(found[0].clone()), "foo");
        // The window is part of the key, so a frame that scrolled must not keep
        // the answer it had.
        assert_ne!(whole, near);
    }

    #[test]
    fn the_window_helper_covers_the_screen_and_one_either_side() {
        let text = "x\n".repeat(1000);
        let mut doc = Document::from_text(&text);
        // Ten rows at line 500: from 490 to 520, in characters -- two per line.
        let range = window(&mut doc, 500, 10);
        assert_eq!(range, doc.line_to_char(490)..doc.line_to_char(520) + 1);
        // At the top there is no room above, and at the bottom none below.
        assert_eq!(window(&mut doc, 0, 10).start, 0);
        let last = doc.visible_line_count() - 1;
        let bottom = window(&mut doc, last, 10);
        assert_eq!(bottom.end, doc.line_to_char(last) + doc.line_len(last));
    }

    #[test]
    fn a_word_lights_up_everywhere_it_stands() {
        let settings = Settings::default();
        let mut doc = editor("foo bar foo Foo foobar\nfoo");
        // Whole words only, and case matters: `Foo` and the `foo` inside
        // `foobar` are different words.
        assert_eq!(lit(&settings, &mut doc, "foo"), vec!["foo", "foo", "foo"]);
    }

    #[test]
    fn the_two_rows_say_which_words_count() {
        let mut settings = Settings::default();
        let mut doc = editor("foo bar foo Foo foobar\nfoo");
        // Case folded: `Foo` joins the set.
        settings.smart_case = false;
        assert_eq!(
            lit(&settings, &mut doc, "foo"),
            vec!["foo", "foo", "Foo", "foo"]
        );
        // Word boundaries dropped: the `foo` inside `foobar` joins it too.
        settings.smart_word = false;
        assert_eq!(
            lit(&settings, &mut doc, "foo"),
            vec!["foo", "foo", "Foo", "foo", "foo"]
        );
    }

    #[test]
    fn the_third_switch_hands_the_choice_to_the_search_bar() {
        let mut settings = Settings::default();
        let mut doc = editor("foo Foo");
        settings.smart_case = true;
        // Following the bar: the bar is case-insensitive, so both are lit even
        // though the row above says case matters.
        settings.smart_follow_find = true;
        assert_eq!(
            lit(&settings, &mut doc, "foo"),
            vec!["foo", "Foo"],
            "the bar's rules win"
        );
        // And it wins in the other direction too: the bar's match case hides
        // `Foo` although the row says case does not matter.
        settings.smart_case = false;
        let at = doc.doc.text().find("foo").expect("the word");
        doc.set_caret(doc.doc.byte_to_char(at));
        let strict = key(&settings, (true, true), &doc);
        assert_eq!(occurrences(&doc, &strict).len(), 1);
    }

    #[test]
    fn a_large_file_lights_nothing_until_the_performance_box_is_ticked() {
        let mut settings = Settings::default();
        let mut doc = editor("foo bar foo\n");
        // A ceiling of zero rather than sixteen megabytes: the same answer, and
        // the test stays a line long.
        doc.set_large_limit(0);
        assert!(doc.is_large());
        // The key carries the answer, so a front-end's cache cannot outlive the
        // box -- the same reason the on/off switch is folded into `rules`.
        assert!(lit(&settings, &mut doc, "foo").is_empty(), "the ceiling was ignored");
        settings.large_allow_smart = true;
        assert_eq!(lit(&settings, &mut doc, "foo"), vec!["foo", "foo"]);
    }

    #[test]
    fn nothing_is_lit_when_the_switch_is_off_or_the_word_is_one_letter() {
        let mut settings = Settings::default();
        let mut doc = editor("i = i + 1; foo foo");
        settings.smart_highlight = false;
        assert!(lit(&settings, &mut doc, "foo").is_empty());
        // The key says so as well, which is what keeps a front-end's cache from
        // outliving the switch.
        settings.smart_highlight = true;
        assert!(key(&settings, (false, false), &doc).rules.is_some());
        settings.smart_highlight = false;
        assert_eq!(key(&settings, (false, false), &doc).rules, None);
        settings.smart_highlight = true;
        assert!(lit(&settings, &mut doc, "i").is_empty());
        assert_eq!(lit(&settings, &mut doc, "foo"), vec!["foo", "foo"]);
    }

    #[test]
    fn a_selection_wins_over_the_word_under_the_caret() {
        let settings = Settings::default();
        let mut doc = editor("total count total");
        doc.selections.set_single(Selection::new(0, 5));
        let key = key(&settings, (false, false), &doc);
        assert_eq!(key.word, "total");
        assert_eq!(occurrences(&doc, &key).len(), 2, "`total` twice, not `count`");
    }

    #[test]
    fn the_word_character_list_is_part_of_the_key() {
        // A list that changes which occurrences count has to change the key, or
        // a front-end keeps the ranges it cached under the old list.
        let settings = Settings::default();
        let mut doc = editor("foo.bar bar");
        let at = doc.doc.text().find("bar").expect("the word");
        doc.set_caret(doc.doc.byte_to_char(at));
        let before = key(&settings, (false, false), &doc);
        // With the default list the caret stands on `bar`, twice, once inside
        // `foo.bar` and once on its own.
        assert_eq!(before.word, "bar");
        assert_eq!(occurrences(&doc, &before).len(), 2);
        doc.set_words(nn_core::WordChars::new("."));
        let after = key(&settings, (false, false), &doc);
        assert_ne!(before, after);
        // With the dot added the caret stands on `foo.bar` instead, which is one
        // occurrence, and the `bar` on its own is a different word.
        assert_eq!(after.word, "foo.bar");
        assert_eq!(occurrences(&doc, &after).len(), 1);
    }

    #[test]
    fn the_default_key_matches_nothing() {
        let settings = Settings::default();
        let doc = editor("foo foo");
        assert_ne!(key(&settings, (false, false), &doc), Key::default());
        assert_eq!(Key::default().rules, None);
        assert_eq!(Key::default().revision, u64::MAX);
    }
}
