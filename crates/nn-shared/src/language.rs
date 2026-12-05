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

//! Which lexer highlights a document, and what that choice is called.
//!
//! Both front-ends ask the same four questions about the same four answers: what
//! a file opens as, what the Language menu says is in force, what a name in a
//! menu means when a row is chosen, and which lexer draws the colours. Written
//! twice, the third of those is the one that drifts -- the window's menu would
//! offer a row the terminal spells differently, and a session written by one
//! would not be read by the other.
//!
//! The order of the four answers is the decision worth stating: a user-defined
//! language wins over a built-in one for the same file, because it is the more
//! specific claim -- a user who wrote one for `.log` meant it -- and `Plain` is
//! the row that turns highlighting off, whatever the name or the extension say.
//!
//! A language is *named* here rather than by index because a name is what
//! survives a restart: the table of built-in languages is compiled in, so an
//! index is stable, but a user-defined one can be added, renamed or removed
//! between two runs, and a session that stored `Udl(3)` would open somebody
//! else's language. [`Language::by_name`] is the way back, and it answers `None`
//! for a language that has gone, which leaves the extension's answer in place.

use std::path::Path;

use nn_core::{CLikeLexer, ConfigLexer, Document, Lexer, PlainLexer, UdlSet};

/// The name a document gets when no language claims it.
pub const BUILT_IN_NAME: &str = "C-like";

/// The name of the answer that turns highlighting off.
pub const PLAIN_NAME: &str = "Plain Text";

/// The name a user-defined language answers to once it has been removed, so a
/// tab that pointed at it still has something to say in the Language menu.
pub const REMOVED_NAME: &str = "User Defined";

/// Which lexer highlights a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// No highlighting at all.
    Plain,
    /// The built-in C-like lexer, which is what a document gets by default.
    BuiltIn,
    /// Built-in language `n` of [`nn_core::LANGS`], described by its table.
    Spec(usize),
    /// User-defined language `n`.
    Udl(usize),
    /// The lexer of the plugin in inventory slot `n`.
    ///
    /// The slot rather than the name, because the name is what a session stores
    /// and an index is what the host asks for: `nn_shared::pluginlang` holds the
    /// list both are read against, so a name and a slot are two spellings of one
    /// plugin.
    Plugin(usize),
}

impl Language {
    /// The language a document opens with, and the one Save As re-reads.
    ///
    /// The name, the extension and the `#!` line are `nn_core`'s decision --
    /// `for_path` -- so the two shells pick the same language for the same file
    /// without a second table. A user-defined language is checked first, because
    /// it is the more specific claim.
    pub fn for_path(langs: &UdlSet, path: Option<&Path>, head: &str) -> Language {
        match path.and_then(|path| langs.by_extension(path)) {
            Some(index) => Language::Udl(index),
            None => match path.and_then(|path| nn_core::lang_for_path(path, head)) {
                Some(index) => Language::Spec(index),
                None => Language::BuiltIn,
            },
        }
    }

    /// The language of `doc`, read from its path and its first line.
    ///
    /// The first line only, because a script with no extension is read from its
    /// `#!` line: one line of one file, read once, at the moment it opens.
    pub fn for_document(langs: &UdlSet, doc: &Document) -> Language {
        let head = doc.line(0);
        Language::for_path(langs, doc.path(), &head)
    }

    /// The name this language answers to, as the Language menus show it.
    ///
    /// The user-defined set is passed in because a tab stores an index rather
    /// than a name: the definitions can be reloaded while the tab is open, and
    /// the name has to be read out of the current ones.
    pub fn name(self, langs: &UdlSet) -> String {
        match self {
            Language::BuiltIn => BUILT_IN_NAME.to_string(),
            Language::Plain => PLAIN_NAME.to_string(),
            Language::Spec(index) => nn_core::LANGS
                .get(index)
                .map(|spec| spec.name.to_string())
                .unwrap_or_else(|| BUILT_IN_NAME.to_string()),
            Language::Udl(index) => match langs.get(index) {
                Some(udl) => udl.name.clone(),
                None => REMOVED_NAME.to_string(),
            },
            Language::Plugin(index) => {
                crate::pluginlang::name_of(index).unwrap_or_else(|| crate::pluginlang::REMOVED_NAME.to_string())
            }
        }
    }

    /// The language a name stands for, or `None` when nothing answers to it.
    ///
    /// The two names that are not in a table come first, then the built-in
    /// languages, then the user-defined ones: a user is allowed to name a
    /// language `Rust`, and the built-in one is what the menus have always
    /// shown, so it is what a session written before the user's file existed
    /// means. `None` is not an error -- a language file can be deleted between
    /// two runs, and the caller has the document's extension to fall back on.
    pub fn by_name(langs: &UdlSet, name: &str) -> Option<Language> {
        match name {
            PLAIN_NAME => return Some(Language::Plain),
            BUILT_IN_NAME => return Some(Language::BuiltIn),
            _ => {}
        }
        if let Some(index) = nn_core::lang_by_name(name) {
            return Some(Language::Spec(index));
        }
        // A plugin's own name comes before a user-defined language's: a plugin
        // that calls itself `Rust` is a plugin the reader installed, and the
        // menu it was chosen from says so.
        if let Some(index) = crate::pluginlang::index_of(name) {
            return Some(Language::Plugin(index));
        }
        langs.by_name(name).map(Language::Udl)
    }

    /// The first extension this language's files carry.
    ///
    /// Asked by Save As, which appends the extension of the type it is saving:
    /// the type is this language, and the answer is the first suffix the
    /// language claims -- `.cpp` for C++, the one Notepad++ would add. `None`
    /// for the two choices that name no extension, and for a user-defined
    /// language that declares none.
    pub fn first_extension(self, langs: &UdlSet) -> Option<String> {
        match self {
            Language::Plain | Language::BuiltIn => None,
            Language::Spec(index) => nn_core::LANGS
                .get(index)
                .and_then(|spec| nn_core::lang_first_extension(spec.name))
                .map(str::to_string),
            Language::Udl(index) => langs
                .get(index)
                .and_then(|udl| udl.extensions.first().cloned()),
            // A plugin's lexer claims no suffix: this ABI has no export for one,
            // and the shell decides which documents wear it.
            Language::Plugin(_) => None,
        }
    }

    /// The lexer for this choice.
    ///
    /// An index past the end of the set falls back to the built-in lexer rather
    /// than panicking: a language can disappear when a configuration is
    /// re-imported, and a tab that pointed at it should lose its colours rather
    /// than take the editor down.
    pub fn lexer(self, langs: &UdlSet) -> Box<dyn Lexer> {
        match self {
            Language::Plain => Box::new(PlainLexer),
            Language::BuiltIn => Box::new(CLikeLexer),
            Language::Spec(index) => match nn_core::LANGS.get(index) {
                Some(spec) => Box::new(ConfigLexer::new(spec)),
                None => Box::new(CLikeLexer),
            },
            Language::Udl(index) => match langs.get(index) {
                Some(udl) => Box::new(udl.lexer()),
                None => Box::new(CLikeLexer),
            },
            // A plugin's lexer cannot be owned -- the handle borrows the running
            // plugin -- so a document wearing one is coloured by the walk in
            // `nn_shared::pluginlang`, which the shells call while they hold the
            // host. This is the answer for a caller with no host to hand: plain
            // text, which is what a plugin that has gone leaves behind.
            Language::Plugin(_) => Box::new(PlainLexer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::LexState;

    /// The language with this name, as the Language menu would choose it.
    fn spec(name: &str) -> Language {
        Language::Spec(nn_core::lang_by_name(name).expect("a language with that name"))
    }

    /// One user-defined language that claims `.log`.
    fn logs() -> UdlSet {
        let mut langs = UdlSet::new();
        let udl = nn_core::Udl::parse(r#"<UserLang name="Log" ext="log" />"#).remove(0);
        langs.add(udl);
        langs
    }

    #[test]
    fn a_name_an_extension_and_a_first_line_each_can_decide() {
        let langs = UdlSet::new();
        assert_eq!(
            Language::for_path(&langs, Some(Path::new("/x/Makefile")), ""),
            spec("Makefile")
        );
        assert_eq!(
            Language::for_path(&langs, Some(Path::new("/x/a.rs")), ""),
            spec("Rust")
        );
        assert_eq!(
            Language::for_path(&langs, Some(Path::new("/x/tool")), "#!/usr/bin/env python3"),
            spec("Python")
        );
        // An untitled buffer, and a file nothing names, are highlighted as code.
        assert_eq!(
            Language::for_path(&langs, None, "#!/bin/sh"),
            Language::BuiltIn
        );
        assert_eq!(
            Language::for_path(&langs, Some(Path::new("/x/notes")), ""),
            Language::BuiltIn
        );
    }

    #[test]
    fn a_user_defined_language_wins_over_the_name_and_the_first_line() {
        let langs = logs();
        assert_eq!(
            Language::for_path(&langs, Some(Path::new("/x/a.log")), ""),
            Language::Udl(0)
        );
        assert_eq!(
            Language::for_path(&langs, Some(Path::new("/x/Makefile.log")), "#!/bin/sh"),
            Language::Udl(0)
        );
    }

    #[test]
    fn a_language_s_first_extension_is_what_save_as_appends() {
        let langs = logs();
        assert_eq!(spec("C++").first_extension(&langs).as_deref(), Some("cpp"));
        assert_eq!(spec("Python").first_extension(&langs).as_deref(), Some("py"));
        assert_eq!(spec("Ada").first_extension(&langs).as_deref(), Some("ada"));
        // A user-defined language answers with the first suffix it declares, and
        // the two choices that name no language answer with nothing.
        assert_eq!(Language::Udl(0).first_extension(&langs).as_deref(), Some("log"));
        assert_eq!(Language::Plain.first_extension(&langs), None);
        assert_eq!(Language::BuiltIn.first_extension(&langs), None);
        assert_eq!(Language::Udl(usize::MAX).first_extension(&langs), None);
        // A built-in language whose files carry no suffix appends nothing rather
        // than the previous language's.
        assert_eq!(spec("TeX").first_extension(&langs), None);
    }

    #[test]
    fn a_language_s_name_is_what_the_menus_show() {
        let langs = logs();
        assert_eq!(Language::BuiltIn.name(&langs), BUILT_IN_NAME);
        assert_eq!(Language::Plain.name(&langs), PLAIN_NAME);
        assert_eq!(spec("Rust").name(&langs), "Rust");
        assert_eq!(Language::Udl(0).name(&langs), "Log");
        // An index that has gone says so rather than panicking.
        assert_eq!(Language::Spec(usize::MAX).name(&langs), BUILT_IN_NAME);
        assert_eq!(Language::Udl(usize::MAX).name(&langs), REMOVED_NAME);
    }

    #[test]
    fn a_release_note_opens_as_ms_dos_style_and_its_frame_is_drawn() {
        let langs = UdlSet::new();
        // The suffix is what names the language on open, and the name is what
        // the Language menu row says, so the row a reader picks and the language
        // the file opens as are one answer.
        assert_eq!(
            Language::for_path(&langs, Some(Path::new("/x/FILE_ID.DIZ.nfo")), ""),
            spec("MS-DOS Style")
        );
        assert_eq!(spec("MS-DOS Style").name(&langs), "MS-DOS Style");
        // Scintilla's two styles: the three ASCII characters of a drawing, and
        // the words inside it. `style_of` walks the line through the lexer the
        // shells build, so this is the pane's colour rather than the module's.
        let nfo = spec("MS-DOS Style");
        assert_eq!(style_of(nfo, &[], "+---+", "+"), nn_core::style::KEYWORD);
        assert_eq!(style_of(nfo, &[], "| a |", "a"), nn_core::style::DEFAULT);
        // And the same frame once the bytes were read as CP437, which is the
        // encoding this language names for its files.
        assert_eq!(style_of(nfo, &[], "╔══╗", "╔"), nn_core::style::KEYWORD);
    }

    #[test]
    fn a_name_resolves_back_to_the_language_it_names() {
        let langs = logs();
        assert_eq!(Language::by_name(&langs, PLAIN_NAME), Some(Language::Plain));
        assert_eq!(Language::by_name(&langs, BUILT_IN_NAME), Some(Language::BuiltIn));
        assert_eq!(Language::by_name(&langs, "Rust"), Some(spec("Rust")));
        assert_eq!(Language::by_name(&langs, "Log"), Some(Language::Udl(0)));
        // A language nobody has is nothing, which is what a session file written
        // before a language file was deleted hands over.
        assert_eq!(Language::by_name(&langs, "Klingon"), None);
        // Every choice survives a round trip through its own name, which is what
        // the session relies on.
        for language in [
            Language::Plain,
            Language::BuiltIn,
            spec("Rust"),
            Language::Udl(0),
        ] {
            let name = language.name(&langs);
            assert_eq!(Language::by_name(&langs, &name), Some(language), "{name}");
        }
    }

    #[test]
    fn an_index_past_the_end_of_a_table_is_highlighted_as_plain_code() {
        let langs = logs();
        // The fallback is the built-in lexer, and the test is that asking
        // answers rather than panicking: what a `Box<dyn Lexer>` *is* cannot be
        // compared, and a tab pointing at a language that has gone is the case
        // that matters.
        for language in [
            Language::Spec(usize::MAX),
            Language::Udl(usize::MAX),
            Language::Plain,
            Language::BuiltIn,
            spec("Rust"),
        ] {
            let mut lexer = language.lexer(&langs);
            let (styles, _) = lexer.lex_line("fn main() {}", LexState::Normal);
            // One style per character, which is the contract of the trait: a
            // fallback that answered a short row would shift every colour after
            // it.
            assert_eq!(styles.len(), "fn main() {}".chars().count(), "{language:?}");
        }
    }

    /// The style `language` gives `word` on `line`, after the lines above it.
    ///
    /// A page's colours depend on what was open before, so a fixture that lexed
    /// one line in isolation could not see a region at all.
    fn style_of(language: Language, above: &[&str], line: &str, word: &str) -> nn_core::Style {
        let langs = UdlSet::new();
        let mut lexer = language.lexer(&langs);
        let mut state = LexState::Normal;
        for prior in above {
            let (_, next) = lexer.lex_line(prior, state);
            state = next;
        }
        let (styles, _) = lexer.lex_line(line, state);
        assert_eq!(styles.len(), line.chars().count(), "{line:?}");
        let at = line.find(word).expect("the word is on the line");
        styles[line[..at].chars().count()]
    }

    #[test]
    fn a_page_s_script_body_is_javascript_and_the_page_around_it_is_not() {
        let html = spec("HTML");
        // The page's own table has no keywords at all, so `var` outside a region
        // is text; the same three characters inside a `<script>` body are
        // JavaScript's keyword, and the second line of the fixture finds them
        // because the state carried the region down from the opener.
        assert_eq!(
            style_of(html, &[], "<p>var x = 1;</p>", "var"),
            nn_core::style::DEFAULT
        );
        assert_eq!(
            style_of(html, &["<script>"], "var x = 1;", "var"),
            nn_core::style::KEYWORD
        );
    }

    #[test]
    fn a_php_file_is_markup_outside_its_tag_and_php_inside() {
        let php = spec("PHP");
        // The same characters on either side of the marker: `x` after a `//` is
        // text in the page and a comment in the tag, and `echo` is PHP's word.
        assert_eq!(
            style_of(php, &[], "<p>// x</p>", "x"),
            nn_core::style::DEFAULT
        );
        assert_eq!(
            style_of(php, &["<?php"], "// x", "x"),
            nn_core::style::COMMENT
        );
        assert_eq!(
            style_of(php, &["<?php"], "echo 1;", "echo"),
            nn_core::style::KEYWORD
        );
    }

    #[test]
    fn a_stretch_does_not_hand_a_part_of_itself_on_again() {
        // Nesting stops one level down: a `<?php` marker inside a `<script>`
        // body is JavaScript's text, so `echo` keeps the page's colour instead of
        // becoming PHP's keyword. This is the sentence the reference prints.
        assert_eq!(
            style_of(spec("HTML"), &["<script>"], "<?php echo 1; ?>", "echo"),
            nn_core::style::DEFAULT
        );
    }

    #[test]
    fn a_single_file_component_is_one_language_rather_than_a_page_with_three() {
        // A `.vue`, `.svelte` or `.astro` file holds markup, script and style in
        // one file, and this build reads each with one table: the region table
        // names HTML and PHP and nothing else.
        assert_eq!(
            Language::for_path(&UdlSet::new(), Some(Path::new("/x/a.vue")), ""),
            spec("Vue")
        );
        for name in ["Vue", "Svelte", "Astro"] {
            assert!(
                nn_core::embedded::embedding(name).is_none(),
                "{name} is read as one language"
            );
        }
    }
}
