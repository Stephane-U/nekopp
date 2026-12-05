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

//! The MS-DOS Style language: box drawing in a `.nfo` file.
//!
//! `MS-DOS Style` is the language of the scene's release notes, and a release
//! note is drawn rather than written: its title, its rule and its frame are
//! made of `|`, `-` and `+`, and the rest of the file is prose. That is the
//! whole of Scintilla's `LexNfo` -- two styles, `DEFAULT` and `DOS`, and a
//! character is one or the other -- so a [`LangSpec`](crate::lang::LangSpec),
//! which describes comments, quotes and keywords, has nothing to say about it.
//! It is a lexer of its own for the same reason [`crate::errorlist`] is.
//!
//! Two alphabets are read as box drawing. The three ASCII characters are
//! LexNfo's own. The Unicode block `U+2500..=U+257F` is the same drawing seen
//! after the file's bytes were read as the code page it was written in -- a
//! `.nfo` from 1994 is CP437, where `0xC9` is `╔` and `0xCD` is `═` -- and a
//! reader that painted the decoded characters as prose would colour the frame
//! of every real release note in the file's own default. Everything else is
//! text, including the words inside the frame.
//!
//! The file's encoding is part of the language too: MS-DOS Style opens a file
//! as OEM-US (CP437) unless the bytes say otherwise, which is
//! [`crate::lang::LangSpec::default_encoding`]'s answer and
//! [`Encoding::detect_with`](crate::encoding::Encoding::detect_with)'s use of
//! it.

use crate::document::Style;
use crate::lexer::{style, LexState, Lexer};

/// The language name this module reads, as [`crate::lang::LANGS`] spells it.
pub const LANGUAGE: &str = "MS-DOS Style";

/// The style box drawing wears.
///
/// Scintilla numbers it `SCE_NFO_DOS`, which is 1, and this build's slot 1 is
/// the keyword colour -- a colour the theme derives for every page and a style
/// set can name. Using the number Scintilla uses keeps the two tables
/// comparable, and the alternative, one of the free slots at 39 or above, is a
/// slot neither palette has a colour for.
pub const DOS: Style = style::KEYWORD;

/// The styles this language paints, with the name Notepad++'s table gives each.
///
/// Two rows, as `msdos` has in `stylers.model.xml`, and the second one's name
/// is Scintilla's own rather than a label a dialog may rewrite.
pub const STYLES: [(Style, &str); 2] = [(style::DEFAULT, "DEFAULT"), (DOS, "DOS")];

/// The name of a style of this language, or `None` for one it does not paint.
pub fn name(style: Style) -> Option<&'static str> {
    STYLES
        .iter()
        .find(|(slot, _)| *slot == style)
        .map(|(_, name)| *name)
}

/// The style a name stands for, matched without regard to case or surrounding
/// space, or `None` for a name that is not this language's.
pub fn slot(name: &str) -> Option<Style> {
    let name = name.trim();
    STYLES
        .iter()
        .find(|(_, known)| known.eq_ignore_ascii_case(name))
        .map(|(slot, _)| *slot)
}

/// Whether `c` is part of a drawing rather than part of a sentence.
///
/// The three ASCII characters are `LexNfo`'s: a release note drawn in ASCII art
/// is a grid of them. The block above `U+2500` is the same grid in the code
/// page such a file was written in, which is the one it is opened as.
pub fn is_box(c: char) -> bool {
    matches!(c, '|' | '-' | '+') || ('\u{2500}'..='\u{257F}').contains(&c)
}

/// The MS-DOS Style lexer.
///
/// Stateless: a line of a release note does not open anything the next line
/// finishes, so the previous line's state is answered and forgotten.
#[derive(Debug, Default, Clone, Copy)]
pub struct NfoLexer;

impl Lexer for NfoLexer {
    fn lex_line(&mut self, text: &str, _state: LexState) -> (Vec<Style>, LexState) {
        let styles = text
            .chars()
            .map(|c| if is_box(c) { DOS } else { style::DEFAULT })
            .collect();
        (styles, LexState::Normal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styles(text: &str) -> Vec<Style> {
        NfoLexer.lex_line(text, LexState::Normal).0
    }

    #[test]
    fn a_box_is_drawn_and_a_sentence_is_not() {
        // The shape of a release note's head: a rule of `-` and `+`, then the
        // title in prose.
        let rule = "+----------------+";
        assert!(styles(rule).iter().all(|one| *one == DOS));
        let title = "|  Neko++ 0.9.1  |";
        // The frame is drawn, the words between it are text.
        assert_eq!(styles(title)[0], DOS);
        assert_eq!(styles(title)[3], style::DEFAULT);
        assert!(styles("Just a line of prose.").iter().all(|one| *one == style::DEFAULT));
    }

    #[test]
    fn the_decoded_code_page_is_the_same_drawing() {
        // What a CP437 release note looks like after the reader has decoded it:
        // `0xC9 0xCD 0xBB` is the top of the frame.
        let top = "╔══╗";
        assert_eq!(styles(top), vec![DOS; 4]);
        assert_eq!(styles("║  hi  ║")[0], DOS);
        assert_eq!(styles("║  hi  ║")[4], style::DEFAULT);
        // A character just outside the block is text, and so is a space.
        assert!(!is_box('\u{24FF}'));
        assert!(!is_box(' '));
    }

    #[test]
    fn a_line_is_one_style_per_character_and_leaves_no_state_behind() {
        let text = "+-| │ café";
        let (one, state) = NfoLexer.lex_line(text, LexState::Normal);
        assert_eq!(one.len(), text.chars().count());
        assert_eq!(state, LexState::Normal);
        // Nothing the previous line did can change this one.
        let (again, _) = NfoLexer.lex_line(text, LexState::BlockComment);
        assert_eq!(one, again);
    }

    #[test]
    fn the_style_table_reads_both_ways() {
        for (slot_of_row, name_of_row) in STYLES {
            assert_eq!(name(slot_of_row), Some(name_of_row));
            assert_eq!(slot(name_of_row), Some(slot_of_row));
            assert!((slot_of_row as usize) < style::COUNT);
        }
        assert_eq!(slot(" dos "), Some(DOS));
        assert_eq!(slot("No Such Style"), None);
        assert_eq!(name(style::COMMENT), None);
    }

    #[test]
    fn the_language_name_is_the_one_the_menu_lists() {
        let index = crate::lang::by_name(LANGUAGE).expect("the menu lists it");
        assert!(crate::lang::LANGS[index].keywords.is_empty());
    }

    #[test]
    fn the_config_lexer_hands_the_ms_dos_style_here() {
        let spec = &crate::lang::LANGS[crate::lang::by_name(LANGUAGE).unwrap()];
        let mut lexer = crate::lexer::ConfigLexer::new(spec);
        let (one, state) = lexer.lex_line("+--+", LexState::Normal);
        assert_eq!(one, vec![DOS; 4]);
        assert_eq!(state, LexState::Normal);
        // A keyword its table does not have cannot colour a word here, which is
        // what the language was doing wrong: nothing said what it does colour.
        let (prose, _) = lexer.lex_line("if return", LexState::Normal);
        assert!(prose.iter().all(|one| *one == style::DEFAULT));
    }
}
