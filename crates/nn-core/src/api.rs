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

//! Notepad++'s auto-completion files: the names and the signatures a language
//! offers before anything has been typed.
//!
//! The file is one language, one `Environment` element and one `KeyWord` per
//! name, in the shape the entry in the notes quotes:
//!
//! ```text
//! <NotepadPlus><AutoComplete language="C++">
//!     <Environment ignoreCase="no" startFunc="(" stopFunc=")" paramSeparator=","
//!                  terminal=";"/>
//!     <KeyWord name="printf" func="yes">
//!         <Overload retVal="int" descr="..."><Param name="const char *format"/></Overload>
//!     </KeyWord>
//! </AutoComplete></NotepadPlus>
//! ```
//!
//! **Why the file name decides.** The `language` attribute is not the key
//! Notepad++ loads by -- its own `cpp.xml` says as much in a comment beside the
//! element, "language doesnt really mean anything, its more of a comment" -- it
//! keys the folder by the file's name instead. So an [`Api`] keeps both: the
//! stem the caller read the file as, which is what a folder is indexed by, and
//! the label the file writes, which is what a menu would show. A folder matches
//! on the stem and on the language's extension first, and falls back to the
//! label only when neither of those names the file.
//!
//! **The folder, and which file answers.** [`ApiSet`] reads a folder of these
//! and answers per language through the same table the lexers use, so `cpp.xml`
//! answers for C++ without a second naming scheme to keep in step. Two folders
//! are read in the order the user-defined languages are: the shipped copy first
//! and the reader's own beside it, so a file beside the shipped one replaces it
//! rather than joining it.
//!
//! **What this module is not.** It does not merge what it finds into the
//! completion list, which is the caller's decision because the caller is the one
//! that knows whether a document has a list of its own to put first. The names
//! come back in file order, the order the file's author wrote them.
//!
//! **What a bad file does.** [`Api::read`] returns an [`std::io::Error`] when
//! the file cannot be read, with the path in the message, because a caller that
//! looked in a configuration directory needs to know which path it missed. A
//! file that opens and is malformed is not an error: the scanner stops at the
//! broken tag and hands back what it read before it, so the answer is the
//! keywords that were readable -- usually none -- and the default environment.
//! Both answers leave the caller working, with the words of the document itself
//! still there to offer, which is the whole of what this module promises about a
//! file it cannot use.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::lang::{self, LangSpec};
use crate::xml::{attribute, elements, unescape, Element};

/// How the list behaves while it is open: the file's `Environment` element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    /// Whether a name is matched without regard to case.
    pub ignore_case: bool,
    /// The character that opens a parameter list: `(` in every file that ships.
    pub start_func: String,
    /// The character that closes one: `)`.
    pub stop_func: String,
    /// What stands between two parameters: `,`.
    pub param_separator: String,
    /// The character that ends a call, `;` for most of the C-like files and
    /// empty for the languages where a call ends at the end of the line.
    pub terminal: String,
    /// The characters a word may hold beyond `A-Z a-z 0-9 _`.
    ///
    /// Empty in most files, `.$#` in a few of them, and it decides where a name
    /// ends when the call tip is looked for: a language whose names contain a
    /// `.` would otherwise have the tip start after the dot.
    pub additional_word_char: String,
}

impl Default for Environment {
    /// What a file that leaves an attribute out means.
    ///
    /// Two of the files Notepad++ ships carry nothing but
    /// `<Environment ignoreCase="yes" />`, so an absent attribute cannot be an
    /// error. The five values are the ones Notepad++ sets before it reads the
    /// element (`AutoCompletion.cpp:1154-1160`), not a guess: parentheses, a
    /// comma, a semicolon, and case folded.
    fn default() -> Self {
        Self {
            ignore_case: true,
            start_func: "(".to_string(),
            stop_func: ")".to_string(),
            param_separator: ",".to_string(),
            terminal: ";".to_string(),
            additional_word_char: String::new(),
        }
    }
}

impl Environment {
    /// The environment an `Environment` element describes.
    fn read(tag: &Element<'_>) -> Self {
        let defaults = Environment::default();
        let value = |name: &str, fallback: &str| match attribute(tag, name) {
            Some(text) => unescape(text),
            None => fallback.to_string(),
        };
        Self {
            // `ignoreCase="no"` is what turns the folding off, which is the
            // test Notepad++ makes (`AutoCompletion.cpp:1166`): a value it does
            // not expect leaves the default standing rather than reading as a
            // second way to say no.
            ignore_case: match attribute(tag, "ignoreCase") {
                None => true,
                Some(text) => !text.eq_ignore_ascii_case("no"),
            },
            start_func: value("startFunc", &defaults.start_func),
            stop_func: value("stopFunc", &defaults.stop_func),
            param_separator: value("paramSeparator", &defaults.param_separator),
            terminal: value("terminal", &defaults.terminal),
            additional_word_char: value("additionalWordChar", &defaults.additional_word_char),
        }
    }
}

/// One signature of a keyword: an `Overload` element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overload {
    /// The type the call returns, as the file writes it, or empty when it does
    /// not say -- an empty `retVal` is how the shipped files mark a procedure.
    pub ret_val: String,
    /// The description shown beside the signature. Often empty, and often
    /// several lines once the numeric references in it are expanded.
    pub descr: String,
    /// The parameter names, in the order the call takes them.
    pub params: Vec<String>,
}

impl Overload {
    /// One `Overload` element, its parameters and all.
    fn read(tag: &Element<'_>) -> Self {
        let params = elements(tag.body, "Param")
            .iter()
            .map(|param| attribute(param, "name").map(unescape).unwrap_or_default())
            .collect();
        Self {
            ret_val: attribute(tag, "retVal").map(unescape).unwrap_or_default(),
            descr: attribute(tag, "descr").map(unescape).unwrap_or_default(),
            params,
        }
    }
}

/// One name the file offers, and the signatures it gives for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyWord {
    /// The name as the file spells it.
    pub name: String,
    /// Whether the file marks it as a function, `func="yes"`.
    ///
    /// What separates `printf`, which has overloads and a call tip, from
    /// `private`, which is a word and nothing else.
    pub func: bool,
    /// The signatures, in file order. Empty for a plain word.
    pub overloads: Vec<Overload>,
}

impl KeyWord {
    /// One `KeyWord` element.
    fn read(tag: &Element<'_>) -> Self {
        Self {
            name: attribute(tag, "name").map(unescape).unwrap_or_default(),
            func: attribute(tag, "func").is_some_and(|text| text.eq_ignore_ascii_case("yes")),
            overloads: elements(tag.body, "Overload")
                .iter()
                .map(Overload::read)
                .collect(),
        }
    }
}

/// One `AutoComplete` file: the language it describes and everything it lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Api {
    /// The file this came from, without its extension: `cpp` for `cpp.xml`.
    ///
    /// The key a folder of these is indexed by, which is the name Notepad++
    /// itself loads by.
    pub stem: String,
    /// The label the file writes in `language="..."`, or the stem when it writes
    /// none. A comment more than a field, which is why it is not the key.
    pub language: String,
    /// How the list behaves while it is open.
    pub environment: Environment,
    /// Every name, in file order.
    pub keywords: Vec<KeyWord>,
}

impl Api {
    /// Reads the `AutoComplete` element of `text`, calling the file `stem`.
    ///
    /// Never fails. A file that was cut off before its wrapper closed still has
    /// its keywords read -- they are closed elements of their own -- so the half
    /// that was written is offered rather than lost; text that holds neither is
    /// an [`Api`] with no keywords and the default environment.
    pub fn parse(stem: &str, text: &str) -> Self {
        // Every element is read from the whole text rather than from the
        // wrapper's body, because a file cut off before `</AutoComplete>` has no
        // body at all and its keywords are complete elements of their own.
        let environment = elements(text, "Environment")
            .first()
            .map_or_else(Environment::default, Environment::read);
        let keywords = elements(text, "KeyWord")
            .iter()
            .map(KeyWord::read)
            // A `KeyWord` with no `name` cannot be offered or looked up: it
            // would be an empty row in the list.
            .filter(|keyword| !keyword.name.is_empty())
            .collect();
        let wrapper = elements(text, "AutoComplete").into_iter().next();
        let language = match wrapper.as_ref().and_then(|tag| attribute(tag, "language")) {
            Some(label) if !label.trim().is_empty() => unescape(label),
            _ => stem.to_string(),
        };
        Self {
            stem: stem.to_string(),
            language,
            environment,
            keywords,
        }
    }

    /// Reads the file at `path`.
    ///
    /// An [`io::Error`] when the file cannot be read -- missing, a directory, no
    /// permission -- with the path in the message. A file that opens and holds
    /// no `AutoComplete` element is [`Api::parse`]'s case and comes back as an
    /// empty list rather than as an error: an API file that is malformed is a
    /// list this build has nothing to add from, not a file it could not read.
    pub fn read(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        // The files carry an XML declaration and some carry a byte-order mark;
        // `detect` reads both, and a file that names a set this build has a
        // table for still opens as that set.
        let text = crate::encoding::Encoding::detect(&bytes).decode(&bytes);
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        Ok(Self::parse(stem, &text))
    }

    /// Every name the file offers, in file order, with a repeat kept once.
    ///
    /// A repeat is a file that lists a name twice, which a few of the shipped
    /// ones do. The popup shows one row per name, so a duplicate would be a row
    /// the reader cannot tell from a real second entry.
    pub fn names(&self) -> Vec<&str> {
        let mut seen = HashSet::with_capacity(self.keywords.len());
        let mut out = Vec::with_capacity(self.keywords.len());
        for keyword in &self.keywords {
            if seen.insert(keyword.name.as_str()) {
                out.push(keyword.name.as_str());
            }
        }
        out
    }

    /// The keyword called `name`, compared as the file's `ignoreCase` says.
    ///
    /// The first one, when the file lists the name more than once: seven of the
    /// shipped files do, and a caller that wants a name rather than a signature
    /// wants the entry the file's author put first.
    pub fn get(&self, name: &str) -> Option<&KeyWord> {
        self.keywords.iter().find(|keyword| self.matches(keyword, name))
    }

    /// The signatures the file gives `name`, one per overload, formatted the way
    /// a call tip shows them: `int printf(const char *format, ...)`.
    ///
    /// Every entry with that name, not just the first: `autoit.xml` lists
    /// `AutoItSetOption` thirty times with a different parameter list each time,
    /// and a call tip that showed one of them would be wrong twenty-nine times.
    /// Empty when the file does not know the name, or knows it as a word rather
    /// than a function. The return type is left out when the file has none, and
    /// the parameters are joined with the environment's own separator, so a file
    /// that separates with `;` reads back the way it was written.
    pub fn signatures(&self, name: &str) -> Vec<String> {
        let separator = format!("{} ", self.environment.param_separator);
        let mut out = Vec::new();
        for keyword in self
            .keywords
            .iter()
            .filter(|keyword| self.matches(keyword, name))
        {
            for overload in &keyword.overloads {
                let params = overload.params.join(&separator);
                let call = format!(
                    "{}{}{}{}",
                    keyword.name,
                    self.environment.start_func,
                    params,
                    self.environment.stop_func
                );
                out.push(if overload.ret_val.is_empty() {
                    call
                } else {
                    format!("{} {call}", overload.ret_val)
                });
            }
        }
        out
    }

    /// Whether `keyword` is the entry `name` asks for.
    ///
    /// Only ASCII case is folded, because that is what `ignoreCase` is about: a
    /// name in another script is compared as it stands.
    fn matches(&self, keyword: &KeyWord, name: &str) -> bool {
        if self.environment.ignore_case {
            keyword.name.eq_ignore_ascii_case(name)
        } else {
            keyword.name == name
        }
    }

    /// How well this file answers for `language`, the language a lexer knows:
    /// a rank, or `None` when it does not answer at all.
    ///
    /// Notepad++ names its API files after its lexers, and the four spellings
    /// below are what that naming comes to once the languages are this build's
    /// names rather than Notepad++'s: the lexer's key (`cplusplus`), the
    /// extension its files carry (`cpp`, `cs`, `vb`), the label the file itself
    /// writes (`C++`), and the language's name with the punctuation taken out
    /// (`javascript` for `JavaScript`, `nsis` for NSIS, whose extension is
    /// `nsi`).
    ///
    /// The rank is why this is not a yes or no. The bare name is the only one of
    /// the four that two languages can share -- `C`, `C#` and `C++` all lose
    /// their punctuation and become `c` -- so a file matched by `c.xml`'s bare
    /// name has to lose to one matched by an extension, or C++ would be offered
    /// C's words. Ranking is what makes the choice depend on the evidence rather
    /// than on which file the folder happened to list first.
    fn rank_for(&self, language: &LangSpec) -> Option<u8> {
        let stem = self.stem.to_ascii_lowercase();
        if stem == language.key() {
            return Some(KEY);
        }
        if lang::first_extension(language.name)
            .is_some_and(|extension| extension.eq_ignore_ascii_case(&stem))
        {
            return Some(EXTENSION);
        }
        if self.language.eq_ignore_ascii_case(language.name) {
            return Some(LABEL);
        }
        (stem == bare_name(language.name)).then_some(BARE)
    }
}

/// The ranks [`Api::rank_for`] hands back, strongest evidence first.
const KEY: u8 = 4;
const EXTENSION: u8 = 3;
const LABEL: u8 = 2;
const BARE: u8 = 1;

/// A name with everything but its letters and digits taken out, lowercased.
///
/// `JavaScript` is `javascript` and `ActionScript` is `actionscript`, which is
/// both how they spell themselves and how the file that answers for them is
/// named.
fn bare_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

/// A folder of `.api` files: the words each language offers before anything has
/// been typed.
///
/// This is the reader -- one file per language, keyed by the same language table
/// the lexers use -- and not the merge into the completion list, which belongs
/// to the caller that knows whether a document has an API file at all. The two
/// folders are read in the order the user-defined languages are read: the
/// shipped copy first and the reader's own beside it, so a user's `cpp.xml`
/// replaces the one that shipped rather than joining it, and one copy of a name
/// reaches the list.
#[derive(Debug, Clone, Default)]
pub struct ApiSet {
    files: Vec<Api>,
}

impl ApiSet {
    /// An empty set: the answer for a machine with no API folder installed.
    pub fn new() -> Self {
        Self::default()
    }

    /// The folder the reader's own files live in: `autoCompletion` inside the
    /// application's configuration directory.
    ///
    /// The same place Notepad++ keeps them, which is what makes an imported
    /// configuration usable without a second setting: a reader's `APIs` folder
    /// copied to this name is read, and its files win over the shipped ones.
    /// `None` when there is no configuration directory to speak of.
    pub fn user_dir() -> Option<PathBuf> {
        Some(crate::paths::config_app_dir()?.join("autoCompletion"))
    }

    /// Reads every `*.xml` in `dir`, in file-name order.
    ///
    /// A directory that is not there is an empty set rather than an error, and a
    /// file that cannot be read is skipped: these files add names to a list that
    /// already works from the document itself, so their absence must never be
    /// the reason a document fails to open. A file that opens and is malformed
    /// contributes whatever [`Api::parse`] could read of it.
    pub fn read_dir(dir: &Path) -> Self {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Self::new();
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("xml"))
            })
            .collect();
        // Sorted, so the set is the same on two machines and a menu built from
        // it does not move between runs.
        paths.sort();
        let mut set = Self::new();
        for path in paths {
            if let Ok(api) = Api::read(&path) {
                set.add(api);
            }
        }
        set
    }

    /// Reads a shipped folder and then the reader's own, so a copy beside it
    /// wins. Either may be absent.
    pub fn load(shipped: Option<&Path>, user: Option<&Path>) -> Self {
        let mut set = Self::new();
        if let Some(dir) = shipped {
            set.absorb(Self::read_dir(dir));
        }
        if let Some(dir) = user {
            set.absorb(Self::read_dir(dir));
        }
        set
    }

    /// Adds one file, replacing the file of the same stem.
    fn add(&mut self, api: Api) {
        match self
            .files
            .iter_mut()
            .find(|file| file.stem.eq_ignore_ascii_case(&api.stem))
        {
            Some(existing) => *existing = api,
            None => self.files.push(api),
        }
    }

    /// Takes everything `other` holds, one file per stem, so the caller that
    /// reads the folders decides which copy wins by the order it absorbs them
    /// in.
    pub fn absorb(&mut self, other: ApiSet) {
        for api in other.files {
            self.add(api);
        }
    }

    /// The file that answers for `language`, if one does.
    ///
    /// The strongest match wins, not the first one read: a folder holds both
    /// `c.xml` and `cpp.xml`, and C++ is answered by the extension match rather
    /// than by the earlier file whose bare name is also `c`. A tie -- two files
    /// with the same evidence, which a folder a reader added to can have -- goes
    /// to the one read first, and [`load`](Self::load) reads the shipped folder
    /// before the reader's own.
    pub fn get(&self, language: &LangSpec) -> Option<&Api> {
        let mut best: Option<(u8, &Api)> = None;
        for api in &self.files {
            let Some(rank) = api.rank_for(language) else {
                continue;
            };
            if best.is_none_or(|(ranked, _)| rank > ranked) {
                best = Some((rank, api));
            }
        }
        best.map(|(_, api)| api)
    }

    /// The words `language` offers before anything has been typed.
    ///
    /// Empty when no file answers for it, which is every language the shipped
    /// thirty-four do not cover and every language on a machine where the folder
    /// is not installed. An empty list is the state the editor was in before
    /// there were API files at all, so a caller needs no branch for it.
    pub fn words(&self, language: &LangSpec) -> Vec<&str> {
        self.get(language).map(Api::names).unwrap_or_default()
    }

    /// Every file, in the order they were read.
    pub fn iter(&self) -> impl Iterator<Item = &Api> {
        self.files.iter()
    }

    /// How many files the set holds.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory these tests own, removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("npp-api-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch directory");
            Self(dir)
        }

        /// Writes one file into `folder`, making the folder.
        fn write(&self, folder: &str, name: &str, text: &str) -> PathBuf {
            let dir = self.0.join(folder);
            std::fs::create_dir_all(&dir).expect("scratch folder");
            std::fs::write(dir.join(name), text).expect("scratch file");
            dir
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The language called `name`, looked up by name so a row moved in `lang.rs`
    /// fails here rather than silently.
    fn spec(name: &str) -> &'static LangSpec {
        let index = crate::lang::by_name(name).unwrap_or_else(|| panic!("no language {name}"));
        &crate::lang::LANGS[index]
    }

    /// One file per stem, as a folder of them would come back.
    fn set_of(files: &[(&str, &str)]) -> ApiSet {
        let mut set = ApiSet::new();
        for (stem, name) in files {
            set.files.push(Api::parse(
                stem,
                &format!(r#"<AutoComplete><KeyWord name="{name}" /></AutoComplete>"#),
            ));
        }
        set
    }

    /// The shape Notepad++ ships, cut down to what these tests need: a language,
    /// an environment, a word, and a function with two overloads.
    const SMALL: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <AutoComplete language="C++">
        <Environment ignoreCase="no" startFunc="(" stopFunc=")" paramSeparator=","
                     terminal=";" />
        <KeyWord name="abs" />
        <KeyWord name="printf" func="yes">
            <Overload retVal="int" descr="print to stdout">
                <Param name="const char *format" />
                <Param name="..." />
            </Overload>
            <Overload retVal="int">
                <Param name="FILE *stream" />
                <Param name="const char *format" />
            </Overload>
        </KeyWord>
    </AutoComplete>
</NotepadPlus>
"#;

    #[test]
    fn a_keyword_with_two_overloads_parses_into_a_name_and_its_signatures() {
        let api = Api::parse("cpp", SMALL);
        // The name of the file and the label the file writes are two things.
        assert_eq!(api.stem, "cpp");
        assert_eq!(api.language, "C++");
        assert_eq!(api.names(), vec!["abs", "printf"]);
        assert_eq!(
            api.signatures("printf"),
            vec![
                "int printf(const char *format, ...)",
                "int printf(FILE *stream, const char *format)",
            ]
        );
        // A word carries no signature, and the function flag is what says so.
        assert!(api.signatures("abs").is_empty());
        assert!(!api.get("abs").expect("the word").func);
        let printf = api.get("printf").expect("the function");
        assert!(printf.func);
        assert_eq!(printf.overloads[0].descr, "print to stdout");
        assert_eq!(printf.overloads[1].descr, "");
        // A name the file does not have is not an error either.
        assert!(api.get("strcpy").is_none());
    }

    #[test]
    fn ignore_case_is_honoured() {
        // `SMALL` says `ignoreCase="no"`, so only the spelling in the file
        // answers.
        let strict = Api::parse("cpp", SMALL);
        assert!(!strict.environment.ignore_case);
        assert!(strict.get("PrintF").is_none());
        assert!(strict.signatures("PRINTF").is_empty());
        let loose = SMALL.replace("ignoreCase=\"no\"", "ignoreCase=\"yes\"");
        let api = Api::parse("cpp", &loose);
        assert!(api.environment.ignore_case);
        assert_eq!(api.get("PrintF").map(|word| word.name.as_str()), Some("printf"));
        assert_eq!(
            api.signatures("PRINTF")[0],
            "int printf(const char *format, ...)"
        );
        // The signature is spelled as the file spells the name, not as the
        // caller did: the call tip is the file's, not the draft's.
        assert!(api.signatures("PRINTF")[0].contains("printf("));
    }

    #[test]
    fn the_environment_keeps_what_the_file_says_and_defaults_the_rest() {
        let api = Api::parse("c", SMALL);
        assert_eq!(
            api.environment,
            Environment {
                ignore_case: false,
                start_func: "(".to_string(),
                stop_func: ")".to_string(),
                param_separator: ",".to_string(),
                terminal: ";".to_string(),
                additional_word_char: String::new(),
            }
        );
        // `<Environment ignoreCase="yes" />` is what two of the shipped files
        // carry, and it has to mean the defaults with the case folded.
        let bare = Api::parse(
            "x",
            r#"<NotepadPlus><AutoComplete language="X"><Environment ignoreCase="yes" />
            <KeyWord name="a" /></AutoComplete></NotepadPlus>"#,
        );
        assert_eq!(bare.environment, Environment::default());
        // A separator that is not a comma is read, and the signature follows it.
        let semicolons = Api::parse(
            "pas",
            r#"<AutoComplete language="Pascal">
            <Environment paramSeparator=";" />
            <KeyWord name="writeln" func="yes"><Overload><Param name="a" />
            <Param name="b" /></Overload></KeyWord></AutoComplete>"#,
        );
        assert_eq!(semicolons.signatures("writeln"), vec!["writeln(a; b)"]);
        // `additionalWordChar` is kept rather than dropped: it is the file
        // saying what a word may contain.
        let extra = Api::parse(
            "y",
            r##"<AutoComplete language="Y"><Environment additionalWordChar=".$#" /></AutoComplete>"##,
        );
        assert_eq!(extra.environment.additional_word_char, ".$#");
        // Notepad++ turns the folding off on `no` and leaves the default
        // standing for anything else (`AutoCompletion.cpp:1166`), so a
        // hand-edited `NO` still turns it off and a typo still folds.
        let upper = Api::parse(
            "z",
            r#"<AutoComplete><Environment ignoreCase="NO" /></AutoComplete>"#,
        );
        assert!(!upper.environment.ignore_case);
        let typo = Api::parse(
            "z",
            r#"<AutoComplete><Environment ignoreCase="maybe" /></AutoComplete>"#,
        );
        assert!(typo.environment.ignore_case);
        // The terminal a bare `<Environment />` means is a semicolon, the value
        // Notepad++ starts from rather than an empty string.
        assert_eq!(Environment::default().terminal, ";");
    }

    #[test]
    fn a_name_listed_twice_appears_once() {
        let api = Api::parse(
            "dup",
            r#"<AutoComplete language="Dup"><KeyWord name="a" /><KeyWord name="b" />
            <KeyWord name="a" func="yes"><Overload retVal="void" /></KeyWord></AutoComplete>"#,
        );
        assert_eq!(api.names(), vec!["a", "b"]);
        // The first one is the one that answers, which is the file's order.
        assert!(!api.get("a").expect("the first").func);
        // The signatures do not stop at it, though: every entry with the name
        // contributes, which is what `autoit.xml`'s thirty `AutoItSetOption`s
        // need. The word `a` has no overload, so it adds nothing.
        assert_eq!(api.signatures("a"), vec!["void a()"]);
    }

    #[test]
    fn a_commented_out_keyword_is_not_a_word() {
        // Notepad++'s COBOL and PowerShell files comment keywords out. A comment
        // holding one tag is read correctly by a scanner that stops at its first
        // `>`, because what follows has no tag left in it; a comment holding two
        // is the case that reads the second as a word the file lists.
        let api = Api::parse(
            "cobol",
            r#"<AutoComplete><KeyWord name="a" />
            <!-- <KeyWord name="b" /> <KeyWord name="c" /> -->
            <KeyWord name="d" /></AutoComplete>"#,
        );
        assert_eq!(api.names(), vec!["a", "d"]);
        // A declaration and a doctype are skipped the same way, and a file whose
        // comment is never closed loses the keywords after it rather than
        // reading them out of the comment.
        let unclosed = Api::parse(
            "doc",
            r#"<AutoComplete><KeyWord name="a" /><!-- <KeyWord name="b" />"#,
        );
        assert_eq!(unclosed.names(), vec!["a"]);
    }

    #[test]
    fn the_strongest_evidence_names_the_file() {
        // A folder holds `c.xml`, `cpp.xml` and `cs.xml`, and all three
        // languages lose their punctuation to `c`, so the bare name alone would
        // answer C++ with C's words. The extension has to outrank it.
        let set = set_of(&[("c", "c_word"), ("cpp", "cpp_word"), ("cs", "cs_word")]);
        assert_eq!(set.get(spec("C++")).map(|api| api.stem.as_str()), Some("cpp"));
        assert_eq!(set.words(spec("C++")), vec!["cpp_word"]);
        assert_eq!(set.get(spec("C#")).map(|api| api.stem.as_str()), Some("cs"));
        assert_eq!(set.get(spec("C")).map(|api| api.stem.as_str()), Some("c"));
        // The key is the strongest of the four: a file named after the lexer
        // beats one named after an extension it shares.
        let keyed = set_of(&[("cplusplus", "keyed"), ("cpp", "extension")]);
        assert_eq!(keyed.words(spec("C++")), vec!["keyed"]);
        // The label the file writes answers when the name does not, which is
        // how a file renamed by its author still finds its language.
        let mut labelled = ApiSet::new();
        labelled.files.push(Api::parse(
            "perl5",
            r#"<AutoComplete language="Perl"><KeyWord name="say" /></AutoComplete>"#,
        ));
        assert_eq!(labelled.words(spec("Perl")), vec!["say"]);
        // A language no file names gets nothing, rather than the nearest name.
        assert!(set.get(spec("Ruby")).is_none());
        assert!(set.words(spec("Ruby")).is_empty());
        assert!(set.get(spec("Nim")).is_none());
    }

    #[test]
    fn the_users_folder_wins_and_the_shipped_one_survives() {
        let scratch = Scratch::new("folders");
        let shipped = scratch.write(
            "shipped",
            "cpp.xml",
            r#"<AutoComplete><KeyWord name="shipped" /></AutoComplete>"#,
        );
        scratch.write(
            "shipped",
            "lua.xml",
            r#"<AutoComplete><KeyWord name="lua_shipped" /></AutoComplete>"#,
        );
        let user = scratch.write(
            "user",
            "cpp.xml",
            r#"<AutoComplete><KeyWord name="mine" /></AutoComplete>"#,
        );
        // A file that is not an `.xml` is not read, which is what keeps a stray
        // note in the folder from being reported as a broken API file.
        std::fs::write(user.join("notes.txt"), b"not an api file").expect("a note");
        let set = ApiSet::load(Some(&shipped), Some(&user));
        assert_eq!(set.len(), 2);
        // The reader's copy replaces the shipped one rather than joining it,
        // and the file they did not touch is still the shipped one.
        assert_eq!(set.words(spec("C++")), vec!["mine"]);
        assert_eq!(set.words(spec("Lua")), vec!["lua_shipped"]);
        // A folder that is not there is an empty set, not an error and not a
        // panic: this is the state of a machine that installed neither copy.
        assert!(ApiSet::load(Some(&scratch.0.join("missing")), None).is_empty());
        assert!(ApiSet::load(None, None).is_empty());
    }

    #[test]
    fn the_users_folder_sits_beside_their_configuration() {
        let Some(path) = ApiSet::user_dir() else {
            return;
        };
        assert!(path.ends_with("npp/autoCompletion"), "{}", path.display());
    }

    #[test]
    fn a_missing_file_is_an_error_and_a_malformed_one_is_an_empty_list() {
        // This module must never be the reason a caller panics. A file that
        // cannot be read says which file, because a caller looking in a
        // configuration directory needs to know what it looked for.
        let missing = Path::new("/nonexistent/neko/api/cpp.xml");
        let error = Api::read(missing).expect_err("a file that is not there");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains("cpp.xml"), "{error}");
        // A file that opens and is not one of these is not an error: the answer
        // is an empty list and the defaults, and the caller keeps its own words.
        let garbage = Api::parse("junk", "this is not xml at all <<<");
        assert!(garbage.keywords.is_empty());
        assert!(garbage.names().is_empty());
        assert!(garbage.signatures("printf").is_empty());
        assert_eq!(garbage.environment, Environment::default());
        assert_eq!(garbage.language, "junk");
        // A file cut off in the middle keeps what it said before the break, and
        // the wrapper that never closed is not what loses it.
        let cut = Api::parse(
            "cut",
            "<NotepadPlus><AutoComplete language=\"C\"><KeyWord name=\"a\" /><KeyWord name=\"b\"",
        );
        assert_eq!(cut.names(), vec!["a"]);
        // With no wrapper at all the elements are still read, and the file is
        // named by the stem it was read as.
        let bare = Api::parse("bare", r#"<KeyWord name="a" /><KeyWord name="b" />"#);
        assert_eq!(bare.names(), vec!["a", "b"]);
        assert_eq!(bare.language, "bare");
    }

    /// Where the 34 files Notepad++ ships are, if they are anywhere.
    ///
    /// They are ignored by git (`/data/api/`), so this skips when they are not
    /// in the checkout -- the normal case for a clone. `NN_API_DIR` names them
    /// from somewhere else, which is how the reader is checked against the real
    /// set without copying 2.3 MiB into the tree.
    fn shipped_folder() -> Option<PathBuf> {
        let checkout = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/api");
        std::env::var_os("NN_API_DIR")
            .map(PathBuf::from)
            .into_iter()
            .chain([checkout])
            .find(|folder| folder.is_dir())
    }

    /// The 34 files Notepad++ ships are the only check that the reader has seen
    /// a file bigger than a fixture: `autoit.xml` is 706 KiB.
    #[test]
    fn the_files_notepad_shipped_parse_into_names() {
        let Some(folder) = shipped_folder() else {
            return;
        };
        let mut files = 0;
        let mut names = 0;
        for entry in std::fs::read_dir(&folder).expect("the api folder") {
            let path = entry.expect("a folder entry").path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("xml") {
                continue;
            }
            let api = Api::read(&path).unwrap_or_else(|error| {
                panic!("{} could not be read: {error}", path.display())
            });
            assert!(!api.keywords.is_empty(), "{}", path.display());
            // Seven of the files list a name twice, so the list is deduped and
            // the count is a lower bound on what the file holds.
            let names_in_file = api.names();
            let unique: HashSet<&str> = names_in_file.iter().copied().collect();
            assert_eq!(unique.len(), names_in_file.len(), "{}", path.display());
            files += 1;
            names += names_in_file.len();
        }
        assert_eq!(files, 34, "{files} files");
        assert!(names > 20_000, "{names} names");
    }

    /// The reader is keyed by the language table rather than by a second naming
    /// scheme, so this is the table it produces from the set Notepad++ ships:
    /// 35 languages over 33 of the 34 files, one row per language.
    const SHIPPED: [(&str, &str); 35] = [
        ("ActionScript", "actionscript"),
        ("AutoIt", "autoit"),
        ("BaanC", "BaanC"),
        ("Batch", "batch"),
        ("C", "c"),
        ("C#", "cs"),
        ("C++", "cpp"),
        ("CMake", "cmake"),
        ("COBOL", "cobol"),
        ("CoffeeScript", "coffee"),
        ("CSS", "css"),
        ("D", "d"),
        ("GDScript", "gdscript"),
        ("Go", "go"),
        ("HTML", "html"),
        ("Java", "java"),
        ("JavaScript", "javascript"),
        ("LaTeX", "tex"),
        ("LISP", "lisp"),
        ("Lua", "lua"),
        ("Microsoft Transact-SQL", "sql"),
        ("NSIS", "nsis"),
        ("Perl", "perl"),
        ("PHP", "php"),
        ("PowerShell", "powershell"),
        ("Python", "python"),
        ("Raku", "raku"),
        ("Rust", "rust"),
        ("SAS", "sas"),
        ("SQL", "sql"),
        ("TeX", "tex"),
        ("TypeScript", "typescript"),
        ("Visual Basic", "vb"),
        ("VHDL", "vhdl"),
        ("XML", "xml"),
    ];

    #[test]
    fn the_shipped_files_answer_for_the_languages_they_name() {
        let Some(folder) = shipped_folder() else {
            return;
        };
        let set = ApiSet::read_dir(&folder);
        assert_eq!(set.len(), 34, "every file in the folder is read");
        // Every language the table has, so that a file wrongly claiming one is
        // as loud as a file that stopped claiming its own.
        let mut answered: Vec<(&str, &str)> = crate::lang::LANGS
            .iter()
            .filter_map(|language| {
                set.get(language)
                    .map(|api| (language.name, api.stem.as_str()))
            })
            .collect();
        let mut expected = SHIPPED.to_vec();
        answered.sort_unstable();
        expected.sort_unstable();
        assert_eq!(answered, expected);
        // One file in the set answers for nothing: Notepad++'s `rc.xml` is its
        // RC lexer, which this build calls `Resource file` and ties to no
        // extension, so no language here asks for it.
        let answered_stems: HashSet<&str> = answered.iter().map(|(_, stem)| *stem).collect();
        assert!(!answered_stems.contains("rc"));
        assert_eq!(answered_stems.len(), 33);
        // And a name from the file is the file's own spelling: the list a
        // language gets is its keywords, not the stems of its neighbours'.
        let cpp = set.words(spec("C++"));
        assert!(cpp.contains(&"printf"), "{} words", cpp.len());
        assert!(cpp.contains(&"vector"));
    }
}

