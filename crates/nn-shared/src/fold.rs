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

//! Which folder a document is folded by.
//!
//! A built-in language is folded by its brackets, which is what this editor has
//! always done. A user-defined language may name folding words of its own -- the
//! nine lists of `Folders in code1`, `code2` and `comment` -- and then it is
//! folded by those instead: `if`/`elsif`/`end if`, or whatever the definition
//! says. The choice is made once per document, when its language is set, and it
//! is made here so both shells make it the same way.
//!
//! **The empty case is the whole reason this type exists.** A user-defined
//! language that names no folding word is folded by brackets today, and handing
//! it to a folder that folds nothing would take folds away from a document that
//! has them. So `is_empty` decides: a definition with no words of its own keeps
//! the bracket folder.

use nn_core::fold::{BraceFolder, UdlFolder};
use nn_core::{Document, UdlSet};

use crate::language::Language;

/// The folder a document uses.
#[derive(Debug, Clone, Default)]
pub enum Folder {
    /// Brackets and quotes, which is every built-in language.
    #[default]
    Braces,
    /// A user-defined language's own words.
    Udl(UdlFolder),
}

impl Folder {
    /// What `language` is folded by.
    ///
    /// A user-defined language with no folding words of its own answers
    /// [`Folder::Braces`], which is the folder it had before this choice
    /// existed. Every other language, and a language index past the end of the
    /// set, does the same: a document never loses a fold it already had.
    pub fn for_language(langs: &UdlSet, language: Language) -> Folder {
        match language {
            Language::Udl(index) => match langs.get(index) {
                Some(udl) => {
                    let folder = UdlFolder::new(udl);
                    if folder.is_empty() {
                        Folder::Braces
                    } else {
                        Folder::Udl(folder)
                    }
                }
                None => Folder::Braces,
            },
            _ => Folder::Braces,
        }
    }

    /// Rewrites every fold level in `doc`.
    pub fn apply(&self, doc: &mut Document) {
        match self {
            Folder::Braces => BraceFolder.apply(doc),
            Folder::Udl(folder) => folder.apply(doc),
        }
    }

    /// Rewrites fold levels from `start` down.
    pub fn apply_from(&self, doc: &mut Document, start: usize) {
        match self {
            Folder::Braces => BraceFolder.apply_from(doc, start),
            Folder::Udl(folder) => folder.apply_from(doc, start),
        }
    }

    /// Rewrites the fold levels of `count` lines from `start`.
    pub fn apply_lines(&self, doc: &mut Document, start: usize, count: usize) {
        match self {
            Folder::Braces => BraceFolder.apply_lines(doc, start, count),
            Folder::Udl(folder) => folder.apply_lines(doc, start, count),
        }
    }

    /// Whether this folder folds nothing at all.
    ///
    /// The bracket folder always folds something, because every language has
    /// brackets; a definition that names no word does not, which is why it is
    /// never chosen.
    pub fn is_empty(&self) -> bool {
        match self {
            Folder::Braces => false,
            Folder::Udl(folder) => folder.is_empty(),
        }
    }

    /// Whether this folder reads a user-defined language's words.
    pub fn is_udl(&self) -> bool {
        matches!(self, Folder::Udl(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn udl(text: &str) -> UdlSet {
        let mut set = UdlSet::new();
        set.add(nn_core::Udl::parse(text).remove(0));
        set
    }

    #[test]
    fn a_built_in_language_is_folded_by_brackets() {
        let langs = UdlSet::new();
        let folder = Folder::for_language(&langs, Language::BuiltIn);
        assert!(matches!(folder, Folder::Braces));
        assert!(!folder.is_empty(), "the bracket folder always folds");
        assert!(!folder.is_udl());
    }

    #[test]
    fn a_language_that_names_no_folding_word_keeps_the_bracket_folder() {
        // The empty case: before this choice, every user-defined language was
        // folded by brackets, and one that names no word must stay that way.
        let langs = udl(r#"<UserLang name="Plain" ext="pl" />"#);
        let folder = Folder::for_language(&langs, Language::Udl(0));
        assert!(matches!(folder, Folder::Braces));
    }

    #[test]
    fn a_language_with_folding_words_of_its_own_uses_them() {
        let langs = udl(
            r#"<UserLang name="Block" ext="blk">
                 <KeywordLists>
                   <Keywords name="Folders in code1, open">If</Keywords>
                   <Keywords name="Folders in code1, middle">Else</Keywords>
                   <Keywords name="Folders in code1, close">End If</Keywords>
                 </KeywordLists>
               </UserLang>"#,
        );
        let folder = Folder::for_language(&langs, Language::Udl(0));
        assert!(folder.is_udl(), "the definition's own words answer");
        assert!(!folder.is_empty());

        // And it folds by them: the `End If` line closes the block `If` opened.
        // The definition's own lexer runs first, because the folder reads the
        // style array to tell code from a comment -- the same order both shells
        // use, and the one the core's own tests keep.
        let udl = langs.get(0).expect("the language just added");
        let mut doc = Document::from_text("If x\n  body\nEnd If\n");
        let mut highlighter = nn_core::Highlighter::new(Box::new(udl.lexer()));
        highlighter.highlight_all(&mut doc);
        folder.apply(&mut doc);
        let depth = |line: usize| nn_core::fold::depth_of(doc.fold_level(line));
        assert!(
            nn_core::is_fold_header(doc.fold_level(0)),
            "the `If` line opens a block"
        );
        assert_eq!(depth(1), 1, "the body is inside it");
        assert_eq!(depth(2), 0, "the close brings the depth back");
        assert_eq!(doc.fold_end(0), 1, "the block holds the one body line");
    }

    #[test]
    fn an_index_past_the_end_of_the_set_is_the_bracket_folder() {
        // A language can disappear when the configuration is re-imported, and a
        // tab that pointed at it should lose its colours rather than take the
        // editor down -- the folder follows the lexer's rule.
        let langs = UdlSet::new();
        assert!(matches!(
            Folder::for_language(&langs, Language::Udl(7)),
            Folder::Braces
        ));
    }

}
