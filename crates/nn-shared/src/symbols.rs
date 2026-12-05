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

//! What a function list says about itself.
//!
//! Both front-ends list what `nn_core::symbols::scan` found in the document in
//! front: a column down the right edge in the window, a list over the bottom of
//! the screen in the terminal. The shapes differ -- one is clicked, the other
//! is walked -- but what a row says and what the header above the rows counts
//! is one decision, and it lives here. A second wording would drift the first
//! time a plural was fixed in one of them, and the drift would be invisible
//! until someone ran both programs side by side.

use nn_core::functionlist::FunctionLists;
use nn_core::symbols::scan;
use nn_core::Symbol;

use crate::language::Language;
use nn_core::UdlSet;
use crate::results::truncate;

/// How far a nested symbol is indented, in spaces.
const INDENT: &str = "  ";

/// `symbol` as one row of the list, cut to `columns`.
///
/// Indented one step when the scan found it nested, and no further. The scan
/// knows indentation, not scope, so a method inside an `impl` and a closure
/// inside that method both read as "nested" -- which is true, and a tree that
/// claimed more than that would be lying.
pub fn row(symbol: &Symbol, columns: usize) -> String {
    let indent = if symbol.depth > 0 { INDENT } else { "" };
    truncate(&format!("{indent}{}", symbol.name), columns)
}

/// What the function list shows for a document.
///
/// The definition file comes first: `functionList/<Language>.xml` for a
/// built-in language, and `overrideMap.xml`'s association for a user-defined
/// one -- Notepad++ links a UDL to its parser through that map and through
/// nothing else, which is why a UDL's own name is what is looked up. When the
/// folder has nothing to say about this language -- no file, or a file whose
/// expressions found nothing -- the compiled scan answers instead, so no
/// document that listed its symbols before this row existed stops listing them.
///
/// The folder is read once at start, by both shells, from
/// `FunctionLists::user_dir()`; there is no preference and nothing in the
/// session, because a definition is per language and the folder is the
/// configuration's own.
pub fn scan_with(
    lists: &FunctionLists,
    langs: &UdlSet,
    language: Language,
    text: &str,
) -> Vec<Symbol> {
    let found = match language {
        Language::Udl(index) => match langs.get(index) {
            Some(udl) => lists.scan_udl(&udl.name, text),
            None => Vec::new(),
        },
        Language::Spec(index) => match nn_core::LANGS.get(index) {
            Some(spec) => lists.scan(spec, text),
            None => Vec::new(),
        },
        // The choices that name no table: a definition could still have been
        // written for them under their own name, and `Plain` has none. A
        // plugin's language has no definition file either -- the ABI has no
        // export for one -- so it falls through to the compiled matcher.
        Language::BuiltIn | Language::Plain | Language::Plugin(_) => Vec::new(),
    };
    if found.is_empty() {
        scan(text)
    } else {
        found
    }
}

/// The folder a language's own definition file belongs in, made and named.
///
/// `FunctionLists::user_dir()` is `<config>/npp/functionList`, and this answers
/// it after making it: the row that asks is the one a reader uses to put a file
/// there by hand, and a row that opened a folder nobody had created yet would
/// open nothing. The desktop call stays with the shell, which owns its message
/// line -- this answers a path, not a promise that a file manager appeared. A
/// machine with no configuration directory gets the sentence the folder row of
/// the languages has always given.
pub fn definitions_folder() -> Result<std::path::PathBuf, String> {
    made(FunctionLists::user_dir())
}

/// The same rule over a folder handed in.
///
/// Split from the line above so a test can name a scratch folder instead of
/// moving the process's configuration directory, which every test in the crate
/// would then share.
fn made(dir: Option<std::path::PathBuf>) -> Result<std::path::PathBuf, String> {
    let Some(dir) = dir else {
        return Err("No configuration directory".to_string());
    };
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("cannot make {}: {err}", dir.display()))?;
    Ok(dir)
}

/// "No symbols", "1 symbol" or "3 symbols", for the header above the list.
/// Nothing found is said in words rather than counted as nought: the list is
/// opened by a command, and a header reading "0 symbols" under a command that
/// was just run looks like the command failed.
pub fn header(count: usize) -> String {
    match count {
        0 => "No symbols".to_string(),
        1 => "1 symbol".to_string(),
        n => format!("{n} symbols"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::SymbolKind;

    fn symbol(name: &str, depth: u8) -> Symbol {
        Symbol {
            name: name.to_string(),
            kind: SymbolKind::Function,
            line: 0,
            depth,
        }
    }

    #[test]
    fn a_nested_symbol_is_indented_one_step_and_no_more() {
        assert_eq!(row(&symbol("outer", 0), 40), "outer");
        assert_eq!(row(&symbol("inner", 1), 40), "  inner");
        // A deeper declaration is drawn where a nested one is: the scan knows
        // indentation, not scope.
        assert_eq!(row(&symbol("deeper", 3), 40), "  deeper");
    }

    #[test]
    fn a_long_name_is_cut_with_a_mark() {
        assert_eq!(row(&symbol("a_very_long_function_name", 0), 10), "a_very_lo…");
        // The cut counts the indent, because the indent is on the row.
        assert_eq!(row(&symbol("a_very_long_function_name", 1), 10), "  a_very_…");
    }

    #[test]
    fn the_header_counts_symbols_and_names_none() {
        assert_eq!(header(0), "No symbols");
        assert_eq!(header(1), "1 symbol");
        assert_eq!(header(2), "2 symbols");
        assert_eq!(header(11), "11 symbols");
    }

    /// A directory this test owns, removed when it ends.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("npp-symbols-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch directory");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_definitions_folder_is_made_where_it_is_asked_for() {
        let scratch = Scratch::new("definitions");
        let folder = scratch.0.join("functionList");
        // Not there yet: the row that opens it is a reader's way of putting a
        // file in, and a row that opened a folder nobody had made would open
        // nothing.
        assert_eq!(made(Some(folder.clone())), Ok(folder.clone()));
        assert!(folder.is_dir(), "the folder was not made");
        // The row is one a reader presses more than once, and a press on a
        // folder that is already there must neither fail nor empty it.
        std::fs::write(folder.join("python.xml"), PYTHON).expect("a definition");
        assert_eq!(made(Some(folder.clone())), Ok(folder.clone()));
        assert!(folder.join("python.xml").is_file(), "a definition was lost");
        // A machine with no configuration directory is told so in the words the
        // folder row of the languages has always used.
        assert_eq!(
            made(None),
            Err("No configuration directory".to_string())
        );
    }

    /// Python's definition, whose name sits behind a look-behind.
    const PYTHON: &str = r#"<NotepadPlus><functionList>
        <parser id="python" displayName="Python" comment="(#.*?$)">
            <function mainExpr="^[ \t]*((async[ \t]+)?def[ \t]+\w+)">
                <functionName>
                    <nameExpr expr="(?&lt;=def[ \t]+)\w+" />
                </functionName>
            </function>
        </parser>
    </functionList></NotepadPlus>
"#;

    /// A definition of `Log`, reached through `overrideMap.xml`, that reads a
    /// line starting with `@@` as a symbol.
    const LOG: &str = r##"<NotepadPlus><functionList>
        <parser id="log" displayName="Log">
            <function mainExpr="^@@ [^\n]*">
                <functionName>
                    <nameExpr expr="(?&lt;=@@ )[^\n]*" />
                </functionName>
            </function>
        </parser>
    </functionList></NotepadPlus>
"##;

    const MAP: &str = r#"<NotepadPlus><functionList>
        <associationMap>
            <association userDefinedLangName="Log" id="log.xml" />
        </associationMap>
    </functionList></NotepadPlus>
"#;

    fn python() -> Language {
        Language::Spec(nn_core::lang_by_name("Python").expect("Python is a language"))
    }

    #[test]
    fn a_definition_file_is_what_the_list_shows_and_the_scan_is_the_fallback() {
        let scratch = Scratch::new("python");
        std::fs::write(scratch.0.join("python.xml"), PYTHON).expect("a definition");
        let lists = FunctionLists::read_dir(&scratch.0);
        let langs = UdlSet::new();

        let text = "def alpha():\n    pass\ndef beta():\n    pass\n";
        let found = scan_with(&lists, &langs, python(), text);
        assert_eq!(
            found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["alpha", "beta"],
            "the file's own name expression answered"
        );

        // A language the folder says nothing about falls back to the compiled
        // scan, which is what this editor listed before the folder existed: a
        // document that showed its symbols must not go blank because a folder is
        // missing.
        let rust = Language::Spec(nn_core::lang_by_name("Rust").expect("Rust"));
        let source = "fn main() {}\nstruct Thing;\n";
        let found = scan_with(&lists, &langs, rust, source);
        assert!(found.iter().any(|s| s.name == "main"), "{found:?}");
    }

    #[test]
    fn a_user_defined_language_reaches_its_parser_through_the_override_map() {
        let scratch = Scratch::new("log");
        std::fs::write(scratch.0.join("log.xml"), LOG).expect("a definition");
        std::fs::write(scratch.0.join("overrideMap.xml"), MAP).expect("a map");
        let lists = FunctionLists::read_dir(&scratch.0);
        let mut langs = UdlSet::new();
        langs.add(nn_core::Udl::parse(r#"<UserLang name="Log" ext="log" />"#).remove(0));

        let text = "@@ first report\nnoise\n@@ second report\n";
        let found = scan_with(&lists, &langs, Language::Udl(0), text);
        assert_eq!(
            found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["first report", "second report"],
            "the map is how a UDL finds its parser"
        );
    }
}
