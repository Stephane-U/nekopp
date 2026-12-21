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

//! Notepad++'s function-list definitions: what counts as a function, per
//! language.
//!
//! The Function List panel has always shown what one compiled matcher found,
//! which is a dozen shapes of declaration and nothing about a shell script, a
//! Makefile or a `.sql` file. Notepad++ does not compile the shapes in: it reads
//! a definition per language out of `functionList/`, and this module reads the
//! same files. One file is one language:
//!
//! ```text
//! <NotepadPlus><functionList>
//!     <parser id="c" displayName="C" comment="((/\*.*?\*/)|(//.*?$))">
//!         <classRange mainExpr="..." openSymbole="{" closeSymbole="}">
//!             <className><nameExpr expr="\w+" /></className>
//!             <function mainExpr="...">
//!                 <functionName><functionNameExpr expr="\w+" /></functionName>
//!             </function>
//!         </classRange>
//!         <function mainExpr="(?x)(?<!\w)(?<Name>\w+)\s*\(">
//!             <functionName><nameExpr expr="\w+" /></functionName>
//!         </function>
//!     </parser>
//! </functionList></NotepadPlus>
//! ```
//!
//! **The three shapes of parser.** A *function* parser holds only `<function>`
//! nodes and finds declarations anywhere in the file. A *class* parser holds
//! only a `<classRange>` and finds declarations inside a class's braces. A
//! *mixed* parser holds both, and the manual's rule is the one implemented
//! here: the class zones are found first, and the functions beside them are
//! looked for in the text those zones left over. A class with no function under
//! it is not shown, which the manual says twice.
//!
//! **A name is dug out in series.** `mainExpr` finds the whole declaration;
//! every expression in its `functionName` is then applied to what the one before
//! it matched, the first match each time, and the last match is the name. A
//! `<function>` with no `functionName` is named by the text `mainExpr` matched,
//! trimmed. A class parser spells the inner element `functionNameExpr` where a
//! function parser spells it `nameExpr`; both are read.
//!
//! **Which expressions are read.** Whichever of the two engines can read one:
//! the `regex` crate first, because it runs in linear time, and the backtracking
//! matcher of [`crate::backtrack`] second, which is what an expression with an
//! assertion, an atomic group or a possessive repeat needs. Two constructs only
//! that second engine reads are worth naming, because Notepad++'s own files use
//! them: `\K` (a match that starts part way through what it matched, which is
//! how `cpp.xml` trims `class Widget` down to `Widget`) and `(?x)` (a pattern
//! laid out over several lines). An expression neither engine can read is not
//! fatal: [`Parser::check`] names it, and a scan finds nothing with it, which is
//! the state the panel was in before there were definitions at all.
//!
//! `.` matches a newline and `^`/`$` are the ends of a line, which is what the
//! manual says the parser does unless the expression says `(?-s)`.
//!
//! **What is not read.** Notepad++'s `langID="1"`-style association selects a
//! language by its numeric id; this build has no such table, so an association
//! that names nothing else is kept and cannot be honoured -- the file-name
//! fallback is what answers instead, which is how Notepad++ finds a parser whose
//! override was never written. The pre-8.0 single `functionList.xml` is not read,
//! because Notepad++ 8 does not read it either: its own upgrade note says to
//! split it by hand. `\h` is an escape neither engine reads. And the manual's
//! warning that look-behind is refused applies to Boost; both engines here read
//! it, so a definition that uses one works.
//!
//! **What a folder is.** [`FunctionLists`] is a folder of these files plus
//! `overrideMap.xml`, read the way the API folder is: the shipped copy first and
//! the reader's own beside it, one definition per file name, and the reader's
//! copy of a file replaces the shipped one rather than joining it.

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::backtrack;
use crate::lang::{self, LangSpec};
use crate::symbols::{Kind, Symbol};
use crate::xml::{attribute, children, elements, unescape, Element};

/// The file an association map is read from, without its extension.
const OVERRIDE_MAP: &str = "overrideMap";

/// One `<function>`: what a declaration looks like, and how to name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// The expression that finds a whole declaration.
    pub main_expr: String,
    /// `displayMode`, kept as written. Notepad++ documents it as reserved for
    /// future use, and this build does not interpret it.
    pub display_mode: String,
    /// The expressions that dig the name out, in the order they are applied.
    pub function_name: Vec<String>,
    /// The expressions that dig a class name out of the same match. A function
    /// parser may carry them too, and a row whose class is found is labelled
    /// `Class::name`.
    pub class_name: Vec<String>,
}

/// One `<classRange>`: a class's opening, and the functions inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassRange {
    /// The expression that finds the class declaration.
    pub main_expr: String,
    /// `displayMode`, kept as written.
    pub display_mode: String,
    /// Where the class body opens, `openSymbole` in the file's own spelling.
    pub open_symbol: String,
    /// Where it closes, `closeSymbole`.
    pub close_symbol: String,
    /// The expressions that dig the class's name out.
    pub class_name: Vec<String>,
    /// The functions looked for inside the class's braces.
    pub functions: Vec<Function>,
}

/// One `<parser>`: a language's rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parser {
    /// The id the file gives it, or the file's own stem when it gives none.
    pub id: String,
    /// The label the file writes in `displayName`, often empty.
    pub display_name: String,
    /// `comment`: the zones whose text is not looked at for declarations.
    pub comment: String,
    /// The functions looked for anywhere outside a class.
    pub functions: Vec<Function>,
    /// The classes, and the functions inside each.
    pub ranges: Vec<ClassRange>,
}

/// One definition file: `<Language>.xml`, and every parser it holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Definition {
    /// The file's own name without its extension: `php` for `php.xml`.
    ///
    /// Notepad++ keys a folder by this rather than by a label, the way the API
    /// files are keyed, so it is the key here too.
    pub stem: String,
    /// Every `<parser>` in the file, in file order. Notepad++ writes one; a file
    /// that writes several keeps them all, and the first is the one a language
    /// resolves to.
    pub parsers: Vec<Parser>,
}

/// One `<association>`: which definition file answers for which language.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Association {
    /// The definition file this association points at, as the file writes it:
    /// `php.xml`, or `myPerlRule.xml`.
    pub id: String,
    /// `langID`: Notepad++'s numeric language id, kept and not interpreted --
    /// see the module notes.
    pub lang_id: Option<u32>,
    /// `userDefinedLangName`: the name of a user-defined language.
    pub user_defined_lang_name: Option<String>,
    /// `langName`: the label a built-in language answers to.
    pub lang_name: Option<String>,
    /// `ext`: a file extension, with or without its dot.
    pub ext: Option<String>,
}

impl Association {
    /// The association one `<association>` element describes.
    fn read(tag: &Element<'_>) -> Self {
        let text = |name: &str| attribute(tag, name).map(unescape);
        Self {
            id: text("id").unwrap_or_default(),
            lang_id: attribute(tag, "langID").and_then(|id| id.trim().parse::<u32>().ok()),
            user_defined_lang_name: text("userDefinedLangName"),
            lang_name: text("langName"),
            ext: text("ext"),
        }
    }

    /// The definition file this names, without its extension.
    pub fn stem(&self) -> &str {
        self.id
            .strip_suffix(".xml")
            .or_else(|| self.id.strip_suffix(".XML"))
            .unwrap_or(&self.id)
    }

    /// Whether this association is about `language`.
    fn targets(&self, language: &LangSpec) -> bool {
        if self
            .lang_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(language.name))
        {
            return true;
        }
        if self
            .user_defined_lang_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(language.name))
        {
            return true;
        }
        self.ext
            .as_deref()
            .is_some_and(|ext| names_extension(ext, language))
    }
}

/// Whether an association's `ext` names the extension `language`'s files carry.
fn names_extension(ext: &str, language: &LangSpec) -> bool {
    let ext = ext.trim().trim_start_matches('.');
    lang::first_extension(language.name).is_some_and(|first| first.eq_ignore_ascii_case(ext))
}

/// One `overrideMap.xml`: the associations a folder carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverrideMap {
    associations: Vec<Association>,
}

impl OverrideMap {
    /// Reads the `<association>` elements of `text`.
    ///
    /// The elements Notepad++ ships are commented out on purpose -- the file's
    /// whole list sits inside one `<!-- -->` block, with only the reader's own
    /// additions outside it -- and the scanner steps over comments, so a folder
    /// that was never edited answers with an empty map rather than with ninety
    /// associations nobody asked for.
    pub fn parse(text: &str) -> Self {
        Self {
            associations: elements(text, "association")
                .iter()
                .map(Association::read)
                .filter(|association| !association.id.trim().is_empty())
                .collect(),
        }
    }

    /// Reads the map at `path`, with the path in the error when it cannot be.
    pub fn read(path: &Path) -> io::Result<Self> {
        Ok(Self::parse(&read_text(path)?))
    }

    /// The association that answers for `language`, if one does.
    ///
    /// The first one written wins, so a reader who adds an association for a
    /// language already mapped puts theirs above the old one.
    pub fn for_language(&self, language: &LangSpec) -> Option<&Association> {
        self.associations
            .iter()
            .find(|association| association.targets(language))
    }

    /// The association that answers for the user-defined language `name`.
    pub fn for_udl(&self, name: &str) -> Option<&Association> {
        self.associations.iter().find(|association| {
            association
                .user_defined_lang_name
                .as_deref()
                .is_some_and(|mapped| mapped.eq_ignore_ascii_case(name))
        })
    }

    /// The association that answers for the file extension `ext`.
    pub fn for_extension(&self, ext: &str) -> Option<&Association> {
        let ext = ext.trim().trim_start_matches('.');
        self.associations.iter().find(|association| {
            association.ext.as_deref().is_some_and(|mapped| {
                mapped
                    .trim()
                    .trim_start_matches('.')
                    .eq_ignore_ascii_case(ext)
            })
        })
    }

    /// Every association, in file order.
    pub fn iter(&self) -> impl Iterator<Item = &Association> {
        self.associations.iter()
    }

    /// How many associations the map holds.
    pub fn len(&self) -> usize {
        self.associations.len()
    }

    /// Whether the map holds none, which is the shipped file's shape.
    pub fn is_empty(&self) -> bool {
        self.associations.is_empty()
    }

    /// Takes everything `other` holds, above what is here, so the caller that
    /// reads two folders decides which copy wins by the order it absorbs them
    /// in.
    fn absorb(&mut self, other: OverrideMap) {
        let mut merged = other.associations;
        merged.append(&mut self.associations);
        self.associations = merged;
    }
}

impl Parser {
    /// The parser one `<parser>` element describes, called `stem` when it has no
    /// id of its own.
    fn read(tag: &Element<'_>, stem: &str) -> Self {
        let text = |name: &str| attribute(tag, name).map(unescape);
        // A definition's children are read one level down, because a
        // `<function>` is a child of `<parser>` and of `<classRange>` both, and
        // the two are told apart by which body they were found in.
        let functions = children(tag.body, "function")
            .iter()
            .map(Function::read)
            .collect();
        let ranges = children(tag.body, "classRange")
            .iter()
            .map(ClassRange::read)
            .collect();
        Self {
            id: text("id")
                .filter(|id| !id.trim().is_empty())
                .unwrap_or_else(|| stem.to_string()),
            display_name: text("displayName").unwrap_or_default(),
            // The manual calls the attribute `comment`; the files written before
            // the rename call it `commentExpr`, and both mean the same thing.
            comment: text("comment")
                .or_else(|| text("commentExpr"))
                .unwrap_or_default(),
            functions,
            ranges,
        }
    }

    /// Whether this parser looks for classes at all.
    pub fn is_class_parser(&self) -> bool {
        !self.ranges.is_empty()
    }

    /// Whether this parser looks for functions outside a class.
    pub fn is_function_parser(&self) -> bool {
        !self.functions.is_empty()
    }

    /// The expression of the first function node, which is what a test or a
    /// menu shows when it wants one line about the parser.
    pub fn main_expr(&self) -> &str {
        self.functions
            .first()
            .or_else(|| self.ranges.first().and_then(|range| range.functions.first()))
            .map(|function| function.main_expr.as_str())
            .unwrap_or_default()
    }

    /// Names every expression this parser holds that neither engine can read.
    ///
    /// The empty answer is the good one. A definition is not an error when it
    /// cannot be used -- a panel with no rows is the state the editor was in
    /// before there were definitions -- so this is the question a caller asks to
    /// say *why* a list is empty rather than to refuse the file.
    pub fn check(&self) -> Result<(), String> {
        if !self.comment.is_empty() {
            Expr::compile(&self.comment)?;
        }
        for function in &self.functions {
            function.check()?;
        }
        for range in &self.ranges {
            Expr::compile(&range.main_expr)?;
            for expr in &range.class_name {
                Expr::compile(expr)?;
            }
            for function in &range.functions {
                function.check()?;
            }
        }
        Ok(())
    }

    /// The list this parser finds in `text`, in document order.
    ///
    /// A class is a row of its own at depth zero and its functions are rows at
    /// depth one, which is the tree the panel draws; the functions of a function
    /// parser are rows at depth zero. A row inside a comment zone is dropped, and
    /// so is a class row with nothing under it.
    pub fn scan(&self, text: &str) -> Vec<Symbol> {
        let comments = zones(&self.comment, text);
        let mut rows: Vec<Row> = Vec::new();
        let mut compiled = Compiled::default();
        // The class bodies, which the functions beside them are kept out of.
        let mut classes: Vec<Range<usize>> = Vec::new();
        for range in &self.ranges {
            let Some(main) = compiled.get(&range.main_expr) else {
                continue;
            };
            for decl in main.spans(text) {
                let Some(zone) = range.zone(text, decl) else {
                    continue;
                };
                if covered(&comments, zone.decl.start) {
                    continue;
                }
                let mut inner = Vec::new();
                for function in &range.functions {
                    inner.extend(function.rows(text, &zone.body, 1, &mut compiled));
                }
                if inner.is_empty() {
                    continue;
                }
                let name = pick(&range.class_name, &text[zone.decl.clone()], &mut compiled)
                    .unwrap_or_else(|| text[zone.decl.clone()].trim().to_string());
                rows.push(Row {
                    at: zone.decl.start,
                    symbol: Symbol {
                        name,
                        kind: Kind::Class,
                        line: 0,
                        depth: 0,
                    },
                });
                rows.extend(inner);
                classes.push(zone.region);
            }
        }
        for function in &self.functions {
            for row in function.rows(text, &(0..text.len()), 0, &mut compiled) {
                if covered(&comments, row.at) || covered(&classes, row.at) {
                    continue;
                }
                rows.push(row);
            }
        }
        rows.sort_by_key(|row| (row.at, row.symbol.depth));
        // One walk for every line number, rather than one per row: the rows come
        // back in document order, so each one is counted from where the last one
        // stopped.
        let mut out = Vec::with_capacity(rows.len());
        let mut line = 0;
        let mut cursor = 0;
        for mut row in rows {
            let at = row.at.min(text.len());
            if at > cursor {
                line += text[cursor..at].matches('\n').count();
                cursor = at;
            }
            row.symbol.line = line;
            out.push(row.symbol);
        }
        out
    }
}

impl ClassRange {
    /// The range one `<classRange>` element describes.
    fn read(tag: &Element<'_>) -> Self {
        let text = |name: &str| attribute(tag, name).map(unescape);
        Self {
            main_expr: text("mainExpr").unwrap_or_default(),
            display_mode: text("displayMode").unwrap_or_default(),
            // Notepad++ spells these two with an `e` and reads nothing else; the
            // other spelling is accepted for a hand-written file.
            open_symbol: text("openSymbole")
                .or_else(|| text("openSymbol"))
                .unwrap_or_default(),
            close_symbol: text("closeSymbole")
                .or_else(|| text("closeSymbol"))
                .unwrap_or_default(),
            class_name: name_exprs(&children(tag.body, "className")),
            functions: children(tag.body, "function")
                .iter()
                .map(Function::read)
                .collect(),
        }
    }

    /// Where one class declaration puts its body.
    ///
    /// The manual's algorithm: the open symbol is found from the end of what
    /// `mainExpr` matched, and the body runs to the close symbol that brings the
    /// nesting back to zero. A range that names no symbols is just its match. A
    /// body that never closes has no zone, so a class that was never finished is
    /// not drawn with the rest of the file under it.
    fn zone(&self, text: &str, decl: Range<usize>) -> Option<Zone> {
        if self.open_symbol.is_empty() || self.close_symbol.is_empty() {
            return Some(Zone {
                region: decl.clone(),
                body: decl.clone(),
                decl,
            });
        }
        let from = decl.end.saturating_sub(1).max(decl.start);
        let open_at = from + text[from..].find(&self.open_symbol)?;
        let body_start = open_at + self.open_symbol.len();
        let mut depth = 1usize;
        let mut at = body_start;
        let mut region_end = None;
        while at <= text.len() {
            let next_open = text[at..].find(&self.open_symbol).map(|i| at + i);
            let close_at = text[at..].find(&self.close_symbol).map(|i| at + i)?;
            match next_open {
                Some(open) if open < close_at => {
                    depth += 1;
                    at = open + self.open_symbol.len();
                }
                _ => {
                    depth -= 1;
                    at = close_at + self.close_symbol.len();
                    if depth == 0 {
                        region_end = Some(at);
                        break;
                    }
                }
            }
        }
        let end = region_end?;
        Some(Zone {
            region: decl.start..end,
            body: body_start..(end - self.close_symbol.len()),
            decl,
        })
    }
}

/// One class declaration: what was matched, what it covers, and its body.
struct Zone {
    /// From the start of `mainExpr`'s match to the end of the closing symbol:
    /// the region the functions beside the class are kept out of.
    region: Range<usize>,
    /// What `mainExpr` matched, which is what the class's name is dug out of --
    /// the manual's rule, and the same rule a function's name follows.
    decl: Range<usize>,
    /// The text between the two symbols, which is where a class's functions are
    /// looked for.
    body: Range<usize>,
}

impl Function {
    /// The function one `<function>` element describes.
    fn read(tag: &Element<'_>) -> Self {
        let text = |name: &str| attribute(tag, name).map(unescape);
        Self {
            main_expr: text("mainExpr").unwrap_or_default(),
            display_mode: text("displayMode").unwrap_or_default(),
            function_name: name_exprs(&children(tag.body, "functionName")),
            class_name: name_exprs(&children(tag.body, "className")),
        }
    }

    /// Whether every expression this function holds can be read.
    fn check(&self) -> Result<(), String> {
        Expr::compile(&self.main_expr)?;
        for expr in self.function_name.iter().chain(&self.class_name) {
            Expr::compile(expr)?;
        }
        Ok(())
    }

    /// The rows this function finds in `within`, at `depth`.
    fn rows(
        &self,
        text: &str,
        within: &Range<usize>,
        depth: u8,
        compiled: &mut Compiled,
    ) -> Vec<Row> {
        let body = &text[within.clone()];
        let Some(main) = compiled.get(&self.main_expr) else {
            return Vec::new();
        };
        let spans = main.spans(body);
        let mut out = Vec::new();
        for span in spans {
            let matched = &body[span.clone()];
            let Some(name) = pick(&self.function_name, matched, compiled) else {
                continue;
            };
            // No `className` at all means no class to name: `pick` answers with
            // the whole match when it is given no expression, which is what a
            // `<function>` without a `functionName` wants and what this is not.
            let class = if self.class_name.is_empty() {
                None
            } else {
                pick(&self.class_name, matched, compiled)
            };
            let name = match class {
                Some(class) => format!("{class}::{name}"),
                None => name,
            };
            out.push(Row {
                at: within.start + span.start,
                symbol: Symbol {
                    name,
                    kind: Kind::Function,
                    line: 0,
                    depth,
                },
            });
        }
        out
    }
}

impl Definition {
    /// Reads `text` as the definition file called `stem`.
    ///
    /// Never fails: a file whose wrapper was cut off still has parsers that are
    /// complete elements of their own, so the readable half is kept, and text
    /// that holds no parser is an empty definition.
    pub fn parse(stem: &str, text: &str) -> Self {
        Self {
            stem: stem.to_string(),
            parsers: elements(text, "parser")
                .iter()
                .map(|tag| Parser::read(tag, stem))
                .collect(),
        }
    }

    /// Reads the file at `path`, with the path in the error when it cannot be.
    pub fn read(path: &Path) -> io::Result<Self> {
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        Ok(Self::parse(stem, &read_text(path)?))
    }

    /// The parser a language resolves to: the file's first one.
    pub fn parser(&self) -> Option<&Parser> {
        self.parsers.first()
    }

    /// The parser called `id`, if the file holds one.
    pub fn get(&self, id: &str) -> Option<&Parser> {
        self.parsers
            .iter()
            .find(|parser| parser.id.eq_ignore_ascii_case(id))
    }

    /// How well this definition answers for `language`.
    ///
    /// The same four pieces of evidence the API folder ranks: the lexer's key
    /// (`cplusplus`), the language's extension (`cpp`), the label the parser
    /// writes (`C++`), and the name with its punctuation taken out
    /// (`javascript`). The bare name loses to the others because `C`, `C#` and
    /// `C++` all reduce to `c`.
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
        if self
            .parser()
            .is_some_and(|parser| parser.display_name.eq_ignore_ascii_case(language.name))
        {
            return Some(LABEL);
        }
        (stem == bare_name(language.name)).then_some(BARE)
    }
}

/// The ranks [`Definition::rank_for`] hands back, strongest evidence first.
const KEY: u8 = 4;
const EXTENSION: u8 = 3;
const LABEL: u8 = 2;
const BARE: u8 = 1;

/// A name with everything but its letters and digits taken out, lowercased.
fn bare_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

/// A folder of definitions, and the map that points a language at one.
///
/// This is the reader -- one file per language, keyed by the same language table
/// the lexers use -- and the scan a panel draws. It is not the panel.
#[derive(Debug, Clone, Default)]
pub struct FunctionLists {
    definitions: Vec<Definition>,
    map: OverrideMap,
}

impl FunctionLists {
    /// An empty set: the answer for a machine with no `functionList` folder.
    pub fn new() -> Self {
        Self::default()
    }

    /// The folder the reader's own definitions live in: `functionList` inside
    /// the application's configuration directory.
    ///
    /// The same place Notepad++ keeps them, which is what makes an imported
    /// configuration usable without a second setting. `None` when there is no
    /// configuration directory to speak of.
    pub fn user_dir() -> Option<PathBuf> {
        Some(crate::paths::config_app_dir()?.join("functionList"))
    }

    /// Reads every `*.xml` in `dir`, in file-name order.
    ///
    /// `overrideMap.xml` is the map rather than a definition. A directory that
    /// is not there is an empty set rather than an error, and a file that cannot
    /// be read is skipped: these files fill a panel, so their absence must never
    /// be the reason a document fails to open.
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
        // Sorted, so the set is the same on two machines and a choice between
        // two files of equal evidence does not move between runs.
        paths.sort();
        let mut set = Self::new();
        for path in paths {
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default();
            if stem.eq_ignore_ascii_case(OVERRIDE_MAP) {
                if let Ok(map) = OverrideMap::read(&path) {
                    set.map = map;
                }
                continue;
            }
            if let Ok(definition) = Definition::read(&path) {
                set.add(definition);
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

    /// Adds one file, replacing the file of the same name.
    fn add(&mut self, definition: Definition) {
        match self
            .definitions
            .iter_mut()
            .find(|file| file.stem.eq_ignore_ascii_case(&definition.stem))
        {
            Some(existing) => *existing = definition,
            None => self.definitions.push(definition),
        }
    }

    /// Takes everything `other` holds, one file per name, and puts its
    /// associations first so that the copy read later wins.
    pub fn absorb(&mut self, other: FunctionLists) {
        for definition in other.definitions {
            self.add(definition);
        }
        self.map.absorb(other.map);
    }

    /// The definition `language` resolves to: the map's association first, then
    /// the file whose name is the best evidence.
    pub fn definition(&self, language: &LangSpec) -> Option<&Definition> {
        if let Some(association) = self.map.for_language(language) {
            if let Some(named) = self.named(association.stem()) {
                return Some(named);
            }
        }
        let mut best: Option<(u8, &Definition)> = None;
        for definition in &self.definitions {
            let Some(rank) = definition.rank_for(language) else {
                continue;
            };
            if best.is_none_or(|(ranked, _)| rank > ranked) {
                best = Some((rank, definition));
            }
        }
        best.map(|(_, definition)| definition)
    }

    /// The definition the user-defined language `name` resolves to.
    ///
    /// An association is the only way in, because a UDL has no extension table
    /// here to fall back on: Notepad++ says as much, that the association's
    /// `userDefinedLangName` is what links a UDL to its parser.
    pub fn definition_for_udl(&self, name: &str) -> Option<&Definition> {
        let association = self.map.for_udl(name)?;
        self.named(association.stem())
    }

    /// The definition the file extension `ext` resolves to.
    pub fn definition_for_extension(&self, ext: &str) -> Option<&Definition> {
        let association = self.map.for_extension(ext)?;
        self.named(association.stem())
    }

    /// The definition whose file is called `stem`, ignoring case and a `.xml`
    /// suffix the caller may have left on.
    fn named(&self, stem: &str) -> Option<&Definition> {
        let stem = stem
            .strip_suffix(".xml")
            .or_else(|| stem.strip_suffix(".XML"))
            .unwrap_or(stem);
        self.definitions
            .iter()
            .find(|definition| definition.stem.eq_ignore_ascii_case(stem))
    }

    /// The parser `language` resolves to, if a definition answers for it.
    pub fn get(&self, language: &LangSpec) -> Option<&Parser> {
        self.definition(language).and_then(Definition::parser)
    }

    /// The list `language` gets from `text`.
    ///
    /// Empty when no definition answers for the language, which is every
    /// language the reader has no file for -- the state the panel was in before
    /// there were definitions, so a caller needs no branch for it.
    pub fn scan(&self, language: &LangSpec, text: &str) -> Vec<Symbol> {
        self.get(language)
            .map(|parser| parser.scan(text))
            .unwrap_or_default()
    }

    /// The list a user-defined language called `name` gets from `text`.
    pub fn scan_udl(&self, name: &str, text: &str) -> Vec<Symbol> {
        self.definition_for_udl(name)
            .and_then(Definition::parser)
            .map(|parser| parser.scan(text))
            .unwrap_or_default()
    }

    /// Every definition, in the order they were read.
    pub fn iter(&self) -> impl Iterator<Item = &Definition> {
        self.definitions.iter()
    }

    /// The association map the folder carries.
    pub fn map(&self) -> &OverrideMap {
        &self.map
    }

    /// How many definitions the folder holds.
    pub fn len(&self) -> usize {
        self.definitions.len()
    }

    /// Whether the folder holds none.
    pub fn is_empty(&self) -> bool {
        self.definitions.is_empty()
    }
}

/// A row and where it was found, before the line number is worked out.
struct Row {
    at: usize,
    symbol: Symbol,
}

/// The expressions a `<functionName>` or `<className>` element carries.
///
/// A wrapper holds its expressions in `nameExpr` children, which a class parser
/// spells `functionNameExpr`, or in an `expr` attribute of its own. The two
/// spellings are never mixed in one wrapper, and the file order of the children
/// is kept because the expressions are applied in series.
fn name_exprs(wrappers: &[Element<'_>]) -> Vec<String> {
    let mut out = Vec::new();
    for wrapper in wrappers {
        if let Some(expr) = attribute(wrapper, "expr") {
            out.push(unescape(expr));
        }
        for child in children(wrapper.body, "nameExpr") {
            if let Some(expr) = attribute(&child, "expr") {
                out.push(unescape(expr));
            }
        }
        for child in children(wrapper.body, "functionNameExpr") {
            if let Some(expr) = attribute(&child, "expr") {
                out.push(unescape(expr));
            }
        }
    }
    out
}

/// The name `exprs` digs out of `text`, in series.
///
/// `None` when there are expressions and one of them finds nothing, or when the
/// name would be empty -- a row with no name is not a row.
fn pick(exprs: &[String], text: &str, compiled: &mut Compiled) -> Option<String> {
    if exprs.is_empty() {
        // The manual: with no `functionName`, what `mainExpr` matched is the
        // name.
        let trimmed = text.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let mut current = text.to_string();
    for expr in exprs {
        let span = compiled.get(expr)?.spans(&current).into_iter().next()?;
        current = current[span].to_string();
    }
    let trimmed = current.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// The zones the expression `expr` matches in `text`, or none when it is empty
/// or unreadable.
fn zones(expr: &str, text: &str) -> Vec<Range<usize>> {
    if expr.is_empty() {
        return Vec::new();
    }
    Expr::compile(expr)
        .map(|compiled| compiled.spans(text))
        .unwrap_or_default()
}

/// Whether `at` stands inside one of `zones`.
///
/// The zones come back in order from every caller, and this is a scan rather
/// than a binary search because there are usually none.
fn covered(zones: &[Range<usize>], at: usize) -> bool {
    zones.iter().any(|zone| zone.start <= at && at < zone.end)
}

/// Reads one file as text, with the path in the error when it cannot be.
fn read_text(path: &Path) -> io::Result<String> {
    let bytes = std::fs::read(path)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
    // The files carry an XML declaration and may carry a byte-order mark;
    // `detect` reads both, and a file that names a set this build has a table
    // for still opens as that set.
    Ok(crate::encoding::Encoding::detect(&bytes).decode(&bytes).into_owned())
}

/// Every expression a scan needs, compiled once.
///
/// A parser names its expressions by string, and the scan used to compile them
/// where it met them: the name expression was compiled again for every row it
/// named, so a five thousand function file paid five thousand compiles of the
/// same two lines of regex -- 382 ms of a scan that is 30 ms of work. One hash
/// lookup per use replaces it, and the expressions that will not compile are
/// kept as `None` so a broken one is not retried per row either.
#[derive(Default)]
struct Compiled {
    cache: std::collections::HashMap<String, Option<Expr>>,
}

impl Compiled {
    /// The compiled form of `expression`, or `None` when neither engine reads it.
    fn get(&mut self, expression: &str) -> Option<&Expr> {
        self.cache
            .entry(expression.to_string())
            .or_insert_with(|| Expr::compile(expression).ok())
            .as_ref()
    }
}

/// One expression, read by whichever engine can.
///
/// The `regex` crate is asked first because it runs in linear time over the
/// document. What it refuses is handed to the backtracking matcher, which is
/// where an assertion, an atomic group, a possessive repeat, `\K` and `(?x)` are
/// read. An expression neither engine can read is reported and then skipped.
enum Expr {
    Crate(regex::Regex),
    Backtrack(backtrack::Pattern),
}

impl Expr {
    /// Compiles `expression`, or says why neither engine can read it.
    fn compile(expression: &str) -> Result<Expr, String> {
        if expression.is_empty() {
            return Err("the definition gives no expression here".to_string());
        }
        match regex::RegexBuilder::new(expression)
            .case_insensitive(false)
            // The manual: a parser's `.` matches a newline unless the
            // expression says `(?-s)`, and `^`/`$` are the ends of a line.
            .dot_matches_new_line(true)
            .multi_line(true)
            .build()
        {
            Ok(re) => Ok(Expr::Crate(re)),
            Err(from_crate) => {
                let flags = backtrack::Flags {
                    case_insensitive: false,
                    dot_matches_newline: true,
                    multi_line: true,
                };
                backtrack::Pattern::new(expression, flags)
                    .map(Expr::Backtrack)
                    .map_err(|from_backtrack| {
                        format!(
                            "`{expression}` is not an expression either engine reads: \
                             {from_crate} (the linear engine), {from_backtrack} \
                             (the backtracking one)"
                        )
                    })
            }
        }
    }

    /// Every match in `text`, leftmost first and none of them overlapping.
    fn spans(&self, text: &str) -> Vec<Range<usize>> {
        match self {
            Expr::Crate(re) => re
                .find_iter(text)
                .map(|hit| hit.start()..hit.end())
                .collect(),
            Expr::Backtrack(program) => program.find_all(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory these tests own, removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("npp-fnlist-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch directory");
            Self(dir)
        }

        /// Writes one file into `folder`, making the folder, and answers it.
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

    /// The parser one definition text holds, cloned so a test can keep it.
    fn parser_of(text: &str) -> Parser {
        Definition::parse("test", text)
            .parser()
            .cloned()
            .expect("a parser")
    }

    /// The names a scan found, which is what most of these tests ask about.
    fn names(found: &[Symbol]) -> Vec<&str> {
        found.iter().map(|symbol| symbol.name.as_str()).collect()
    }

    /// Python's, whose name is behind a look-behind: the second engine reads it.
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

    /// Java's: a class parser, whose inner element is spelled differently.
    const JAVA: &str = r#"<NotepadPlus><functionList>
        <parser id="java" displayName="Java" comment="((/\*.*?\*/)|(//.*?$))">
            <classRange mainExpr="(?x)(^|\s)(class|interface)\s+\w+" openSymbole="{" closeSymbole="}">
                <className>
                    <nameExpr expr="(?&lt;=class\s)\w+" />
                </className>
                <function mainExpr="(?m)^[ \t]*[A-Za-z_][\w\s\*\[\]&lt;,&gt;]*\s+(\w+)\s*\(">
                    <functionName>
                        <functionNameExpr expr="\w+(?=\s*\()" />
                    </functionName>
                </function>
            </classRange>
        </parser>
    </functionList></NotepadPlus>
"#;

    /// C's, cut down to what the scan tests need: a declaration, and a name dug
    /// out of it in two steps.
    const C: &str = r#"<functionList>
        <parser id="c" displayName="C" comment="((/\*[\s\S]*?\*/)|(//.*?$))">
            <function mainExpr="(?x)^[ \t]*(?&lt;!\w)
                    [A-Za-z_][\w \t\*]*\s+(?&lt;Name&gt;[A-Za-z_]\w*)\s*\([^;{}]*\)\s*\{">
                <functionName>
                    <nameExpr expr="\w+(?=\s*\()" />
                </functionName>
            </function>
        </parser>
    </functionList>"#;

    const C_TEXT: &str = "\
// int commented(int a) {
int main(int argc) {
    return 0;
}

/* void also_commented() {
} */
static int name_of(int i) {
    return 0;
}
";



    #[test]
    fn a_function_parser_reads_what_the_file_says() {
        let definition = Definition::parse("c", C);
        assert_eq!(definition.stem, "c");
        let parser = definition.parser().expect("a parser");
        assert_eq!(parser.id, "c");
        assert_eq!(parser.display_name, "C");
        assert!(parser.comment.starts_with("((/\\*"));
        assert!(parser.ranges.is_empty());
        assert!(parser.is_function_parser());
        assert!(!parser.is_class_parser());
        let function = &parser.functions[0];
        assert!(function.main_expr.contains("(?<Name>"));
        assert_eq!(function.display_mode, "");
        assert_eq!(function.function_name, vec![r"\w+(?=\s*\()"]);
        assert!(function.class_name.is_empty());
        assert_eq!(parser.main_expr(), function.main_expr);
    }

    #[test]
    fn a_class_parser_keeps_its_range_and_the_functions_inside_it() {
        let definition = Definition::parse("java", JAVA);
        let parser = definition.parser().expect("a parser");
        assert!(parser.functions.is_empty());
        assert!(parser.is_class_parser());
        let range = &parser.ranges[0];
        assert_eq!(range.open_symbol, "{");
        assert_eq!(range.close_symbol, "}");
        assert_eq!(range.class_name, vec![r"(?<=class\s)\w+"]);
        assert_eq!(range.functions.len(), 1);
        // The inner element is `functionNameExpr` in a class parser, and it is
        // read into the same field `nameExpr` fills.
        assert_eq!(range.functions[0].function_name, vec![r"\w+(?=\s*\()"]);
        assert!(range.display_mode.is_empty());
    }

    #[test]
    fn a_mixed_parser_keeps_each_function_with_its_own_body() {
        // A `<function>` is a child of `<parser>` and of `<classRange>`; the one
        // inside the class is not one of the parser's own.
        let text = r#"<NotepadPlus><functionList>
            <parser id="cpp" displayName="C++">
                <classRange mainExpr="class" openSymbole="{" closeSymbole="}">
                    <function mainExpr="inside"><functionName /></function>
                </classRange>
                <function mainExpr="outside"><functionName /></function>
            </parser>
        </functionList></NotepadPlus>"#;
        let parser = parser_of(text);
        assert_eq!(parser.functions.len(), 1);
        assert_eq!(parser.functions[0].main_expr, "outside");
        assert_eq!(parser.ranges[0].functions.len(), 1);
        assert_eq!(parser.ranges[0].functions[0].main_expr, "inside");
        assert!(parser.is_class_parser() && parser.is_function_parser());
    }

    #[test]
    fn the_comment_attribute_is_read_in_both_of_its_spellings() {
        let old = Definition::parse(
            "x",
            r#"<functionList><parser id="x" commentExpr="(//.*?$)"><function mainExpr="a" /></parser></functionList>"#,
        );
        assert_eq!(old.parser().expect("a parser").comment, "(//.*?$)");
        // `comment` wins when a file carries both, which is the manual's name.
        let both = Definition::parse(
            "x",
            r#"<functionList><parser id="x" comment="(new)" commentExpr="(old)" /></functionList>"#,
        );
        assert_eq!(both.parser().expect("a parser").comment, "(new)");
    }

    #[test]
    fn a_file_that_holds_no_parser_is_an_empty_definition() {
        for text in ["", "<NotepadPlus />", "<functionList></functionList>", "not xml"] {
            let definition = Definition::parse("empty", text);
            assert!(definition.parsers.is_empty(), "{text:?}");
            assert!(definition.parser().is_none());
        }
        // A wrapper that was cut off still leaves the parsers before it.
        let cut = r#"<NotepadPlus><functionList><parser id="a"><function mainExpr="x" /></parser>"#;
        let definition = Definition::parse("a", cut);
        assert_eq!(definition.parsers.len(), 1);
        assert_eq!(definition.parsers[0].functions.len(), 1);
    }

    #[test]
    fn a_parser_with_no_id_takes_the_file_name_and_an_old_style_file_reads() {
        let definition = Definition::parse(
            "php",
            r#"<functionList><parser displayName="PHP"><function mainExpr="function" /></parser></functionList>"#,
        );
        assert_eq!(definition.parser().expect("a parser").id, "php");
        // The pre-8.0 shape wrapped every parser in `<Parsers>`; a reader that
        // finds a parser at any depth still reads one.
        let old = Definition::parse(
            "old",
            r#"<functionList><Parsers>
                <parser id="first"><function mainExpr="a" /></parser>
                <parser id="second"><function mainExpr="b" /></parser>
            </Parsers></functionList>"#,
        );
        assert_eq!(old.parsers.len(), 2);
        assert_eq!(old.parser().expect("the first").id, "first");
        assert_eq!(old.get("SECOND").map(|parser| parser.main_expr()), Some("b"));
    }

    #[test]
    fn the_override_map_reads_the_associations_that_are_not_commented_out() {
        // The shipped file's shape: the whole list sits inside one comment block
        // and only a reader's own additions stand outside it.
        let text = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <functionList>
        <associationMap>
            <!--
            <association id="php.xml" langID="1" />
            <association id="java.xml" langID="6" />
            -->
            <association id="myPerlRule.xml" langID="21" />
            <association id="krl.xml" userDefinedLangName="KRL" />
            <association id="mylang.xml" ext=".mylang" langName="MyLanguage" />
        </associationMap>
    </functionList>
</NotepadPlus>
"#;
        let map = OverrideMap::parse(text);
        assert_eq!(map.len(), 3, "the two commented-out ones are not associations");
        let ids: Vec<&str> = map.iter().map(|association| association.id.as_str()).collect();
        assert_eq!(ids, vec!["myPerlRule.xml", "krl.xml", "mylang.xml"]);
        assert_eq!(map.iter().next().expect("one").stem(), "myPerlRule");
        assert_eq!(map.iter().next().expect("one").lang_id, Some(21));
        // `langID` alone is kept and not interpreted: this build has no table of
        // Notepad++'s numbers, so it cannot say which language 21 is.
        assert!(map.for_language(spec("Perl")).is_none());
        assert_eq!(map.for_udl("krl").map(Association::stem), Some("krl"));
        assert_eq!(
            map.for_extension("MYLANG").map(Association::stem),
            Some("mylang")
        );
        // The shipped file's own shape: an empty map, not a hundred entries.
        let shipped = OverrideMap::parse(
            r#"<NotepadPlus><functionList><associationMap>
                <!-- <association id="php.xml" langID="1" /> -->
            </associationMap></functionList></NotepadPlus>"#,
        );
        assert!(shipped.is_empty());
        // An association with no `id` names no file, so it is dropped.
        assert_eq!(OverrideMap::parse(r#"<associationMap><association langID="1" /></associationMap>"#).len(), 0);
    }

    #[test]
    fn an_association_answers_by_label_extension_or_udl_name() {
        let map = OverrideMap::parse(
            r#"<associationMap>
                <association id="cpp.xml" langName="C++" />
                <association id="rs.xml" ext="rs" />
                <association id="ahk.xml" userDefinedLangName="AutoHotKey" />
            </associationMap>"#,
        );
        assert_eq!(
            map.for_language(spec("C++")).map(Association::stem),
            Some("cpp")
        );
        assert_eq!(map.for_language(spec("Rust")).map(Association::stem), Some("rs"));
        assert_eq!(
            map.for_udl("autohotkey").map(Association::stem),
            Some("ahk")
        );
        assert!(map.for_language(spec("Python")).is_none());
        // The first association written wins, so a reader's addition above the
        // old one is the one that answers.
        let twice = OverrideMap::parse(
            r#"<associationMap>
                <association id="mine.xml" langName="Rust" />
                <association id="rs.xml" ext="rs" />
            </associationMap>"#,
        );
        assert_eq!(
            twice.for_language(spec("Rust")).map(Association::stem),
            Some("mine")
        );
    }

    #[test]
    fn a_folder_answers_by_file_name_when_the_map_says_nothing() {
        let scratch = Scratch::new("names");
        scratch.write(
            "functionList",
            "cpp.xml",
            r#"<functionList><parser id="cpp" displayName="C++"><function mainExpr="a" /></parser></functionList>"#,
        );
        scratch.write(
            "functionList",
            "c.xml",
            r#"<functionList><parser id="c" displayName="C"><function mainExpr="b" /></parser></functionList>"#,
        );
        scratch.write(
            "functionList",
            "javascript.xml",
            r#"<functionList><parser id="js" displayName="JavaScript"><function mainExpr="c" /></parser></functionList>"#,
        );
        let folder = FunctionLists::read_dir(&scratch.0.join("functionList"));
        assert_eq!(folder.len(), 3);
        assert!(folder.map().is_empty());
        // `c.xml` and `cpp.xml` both lose their punctuation to `c`, and the
        // extension match is what tells C++ from C.
        assert_eq!(
            folder.get(spec("C++")).map(|parser| parser.id.as_str()),
            Some("cpp")
        );
        assert_eq!(folder.get(spec("C")).map(|parser| parser.id.as_str()), Some("c"));
        // The label is the only evidence for JavaScript's file name.
        assert_eq!(
            folder.get(spec("JavaScript")).map(|parser| parser.id.as_str()),
            Some("js")
        );
        // A language with no file at all, and a scan that then finds nothing.
        assert!(folder.get(spec("Rust")).is_none());
        assert!(folder.scan(spec("Rust"), "fn main() {}").is_empty());
        assert_eq!(folder.scan(spec("C"), "b").len(), 1);
    }

    #[test]
    fn the_maps_association_beats_the_file_name() {
        let scratch = Scratch::new("override");
        scratch.write(
            "functionList",
            "perl.xml",
            r#"<functionList><parser id="perl" displayName="Perl"><function mainExpr="default" /></parser></functionList>"#,
        );
        scratch.write(
            "functionList",
            "myPerlRule.xml",
            r#"<functionList><parser id="mine" displayName="Perl"><function mainExpr="mine" /></parser></functionList>"#,
        );
        scratch.write(
            "functionList",
            "overrideMap.xml",
            r#"<NotepadPlus><functionList><associationMap>
                <association id="myPerlRule.xml" ext="pl" />
            </associationMap></functionList></NotepadPlus>"#,
        );
        let folder = FunctionLists::read_dir(&scratch.0.join("functionList"));
        assert_eq!(folder.map().len(), 1);
        // Perl's first extension is `pl`, which the association names, so the
        // reader's own file answers rather than `perl.xml`.
        assert_eq!(
            folder.get(spec("Perl")).map(|parser| parser.main_expr()),
            Some("mine")
        );
        assert_eq!(
            folder
                .definition_for_extension(".PL")
                .and_then(Definition::parser)
                .map(|parser| parser.main_expr()),
            Some("mine")
        );

        // A UDL association names its file, and nothing else does.
        let ahk = Scratch::new("override-udl");
        ahk.write(
            "functionList",
            "ahk.xml",
            r#"<functionList><parser id="ahk"><function mainExpr="udl" /></parser></functionList>"#,
        );
        ahk.write(
            "functionList",
            "overrideMap.xml",
            r#"<associationMap><association id="ahk.xml" userDefinedLangName="AutoHotKey" /></associationMap>"#,
        );
        let folder = FunctionLists::read_dir(&ahk.0.join("functionList"));
        assert_eq!(
            folder
                .definition_for_udl("autohotkey")
                .and_then(Definition::parser)
                .map(|parser| parser.main_expr()),
            Some("udl")
        );
        assert!(folder.definition_for_udl("Something else").is_none());
        assert_eq!(names(&folder.scan_udl("AutoHotKey", "udl")), vec!["udl"]);
    }

    #[test]
    fn the_reader_own_folder_wins_over_the_one_that_shipped() {
        let scratch = Scratch::new("order");
        let shipped = scratch.write(
            "shipped",
            "php.xml",
            r#"<functionList><parser id="shipped"><function mainExpr="shipped" /></parser></functionList>"#,
        );
        let user = scratch.write(
            "user",
            "php.xml",
            r#"<functionList><parser id="mine"><function mainExpr="mine" /></parser></functionList>"#,
        );
        let folder = FunctionLists::load(Some(&shipped), Some(&user));
        assert_eq!(folder.len(), 1, "one file per name, not two");
        assert_eq!(
            folder.get(spec("PHP")).map(|parser| parser.id.as_str()),
            Some("mine")
        );
        // Either folder may be absent, which is a machine with no definitions.
        let none = FunctionLists::load(None, None);
        assert!(none.is_empty());
        assert!(none.get(spec("PHP")).is_none());
        // A folder that is not there reads as empty rather than failing.
        assert!(FunctionLists::read_dir(&scratch.0.join("nope")).is_empty());
    }

    #[test]
    fn the_override_map_is_not_a_definition() {
        let scratch = Scratch::new("skipmap");
        let dir = scratch.write("functionList", "overrideMap.xml", r#"<associationMap />"#);
        scratch.write(
            "functionList",
            "lua.xml",
            r#"<functionList><parser id="lua"><function mainExpr="function" /></parser></functionList>"#,
        );
        let folder = FunctionLists::read_dir(&dir);
        assert_eq!(folder.len(), 1);
        assert_eq!(folder.iter().next().expect("one").stem, "lua");
        // A file that is not `.xml` is not read either.
        std::fs::write(dir.join("notes.txt"), "hello").expect("scratch file");
        assert_eq!(FunctionLists::read_dir(&dir).len(), 1);
    }

    #[test]
    fn a_scan_finds_the_functions_a_function_parser_describes() {
        let parser = parser_of(C);
        assert!(parser.check().is_ok(), "{:?}", parser.check());
        let found = parser.scan(C_TEXT);
        // The commented-out declarations are not rows, and neither is the one
        // inside the block comment.
        assert_eq!(names(&found), vec!["main", "name_of"]);
        assert_eq!(found[0].line, 1);
        assert_eq!(found[1].line, 7);
        assert_eq!(found[0].kind, Kind::Function);
        assert_eq!(found[0].depth, 0);
    }

    #[test]
    fn a_scan_reads_a_name_behind_a_look_behind() {
        // `(?<=def[ \t]+)` is the `regex` crate's refusal and the second
        // engine's ordinary work, so this tests the engine choice and not only
        // the expression.
        let parser = parser_of(PYTHON);
        // The crate alone refuses a look-behind, which is why the expression has
        // to reach the second engine at all.
        assert!(
            matches!(
                Expr::compile(r"(?<=def[ \t]+)\w+"),
                Ok(Expr::Backtrack(_))
            ),
            "a look-behind is the second engine's work"
        );
        let found = parser.scan(
            "def outer():\n    pass\n\nclass K:\n    async def inner(self):\n        pass\n",
        );
        assert_eq!(names(&found), vec!["outer", "inner"]);
        assert_eq!(found[1].line, 4);
        // A commented-out definition is not a row, which is what `comment` is
        // for.
        let found = parser.scan("def real():\n    pass\n# def commented():\n");
        assert_eq!(names(&found), vec!["real"]);
    }

    #[test]
    fn a_scan_shows_a_class_around_its_functions_and_not_on_its_own() {
        let parser = parser_of(JAVA);
        let found = parser.scan(
            "class Widget extends Base {\n    public void paint(int x) {\n    }\n\n    private int size() {\n        return 0;\n    }\n}\n\nclass Empty {\n}\n",
        );
        let rows: Vec<(&str, Kind, usize, u8)> = found
            .iter()
            .map(|symbol| (symbol.name.as_str(), symbol.kind, symbol.line, symbol.depth))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("Widget", Kind::Class, 0, 0),
                ("paint", Kind::Function, 1, 1),
                ("size", Kind::Function, 4, 1),
            ]
        );
        // A class with no function under it is not a row, which the manual says
        // twice: the class is a container and never stands on its own.
        assert!(!found.iter().any(|symbol| symbol.name == "Empty"));
    }

    #[test]
    fn a_mixed_parser_keeps_the_functions_beside_a_class_out_of_it() {
        let text = r#"<functionList>
            <parser id="cpp" displayName="C++">
                <classRange mainExpr="(?m)^[ \t]*class\s+\w+" openSymbole="{" closeSymbole="}">
                    <className><nameExpr expr="(?&lt;=class\s)\w+" /></className>
                    <function mainExpr="(?m)^[ \t]*void\s+(\w+)\s*\(">
                        <functionName><functionNameExpr expr="\w+(?=\()" /></functionName>
                    </function>
                </classRange>
                <function mainExpr="(?m)^[ \t]*int\s+(\w+)\s*\(">
                    <functionName><nameExpr expr="\w+(?=\()" /></functionName>
                </function>
            </parser>
        </functionList>"#;
        let parser = parser_of(text);
        let found = parser.scan(
            "class A {\n    void inside() {\n        int nested();\n    }\n}\nint outside() {\n}\n",
        );
        // `inside` is the one method; `nested` is an `int` declaration inside
        // the class zone, so it is not a function beside the class.
        assert_eq!(names(&found), vec!["A", "inside", "outside"]);
        assert_eq!(found[2].depth, 0);
        assert_eq!(found[2].line, 5);
    }

    #[test]
    fn a_nested_braces_class_runs_to_the_brace_that_closes_it() {
        let text = r#"<functionList>
            <parser id="js" displayName="JavaScript">
                <classRange mainExpr="class\s+\w+" openSymbole="{" closeSymbole="}">
                    <className><nameExpr expr="(?&lt;=class\s)\w+" /></className>
                    <function mainExpr="(?m)^\s+(\w+)\s*\(\s*\)">
                        <functionName><functionNameExpr expr="\w+" /></functionName>
                    </function>
                </classRange>
            </parser>
        </functionList>"#;
        let parser = parser_of(text);
        let found = parser.scan(
            "class Deep {\n  outer() {\n    if (x) { y(); }\n  }\n  inner() {}\n}\nafter();\n",
        );
        assert_eq!(names(&found), vec!["Deep", "outer", "inner"]);
        // A class that never closes has no zone, so nothing is drawn under it,
        // and a declaration after the close is not inside it.
        assert!(parser.scan("class Open {\n  only() {}\n").is_empty());
        // A range that names no symbols is just its match.
        let plain = parser_of(
            r#"<functionList><parser id="p">
                <classRange mainExpr="class \w+">
                    <className><nameExpr expr="\w+" /></className>
                    <function mainExpr="void"><functionName /></function>
                </classRange>
            </parser></functionList>"#,
        );
        assert!(plain.scan("class NoBrace\n").is_empty());
    }

    #[test]
    fn a_scan_reads_the_two_constructs_only_the_second_engine_knows() {
        let text = r#"<functionList>
            <parser id="cpp" displayName="C++">
                <classRange mainExpr="(\bclass\s+\w+)" openSymbole="{" closeSymbole="}">
                    <className><nameExpr expr="(?x) (\bclass) \s+ \K\w+" /></className>
                    <function mainExpr="(?m)^[ \t]*void\s+(\w+)\s*\(">
                        <functionName><functionNameExpr expr="\w+(?=\()" /></functionName>
                    </function>
                </classRange>
            </parser>
        </functionList>"#;
        let parser = parser_of(text);
        assert!(parser.check().is_ok(), "{:?}", parser.check());
        let found = parser.scan("class Painter {\n  void draw() {}\n}\n");
        // `\K` trimmed `class ` and `(?x)` ignored the spaces around it, so the
        // class's name is the word alone.
        assert_eq!(found[0].name, "Painter");
        assert_eq!(found[0].kind, Kind::Class);
        assert_eq!(names(&found), vec!["Painter", "draw"]);
    }

    #[test]
    fn an_expression_neither_engine_reads_is_named_and_then_skipped() {
        let text = r#"<functionList>
            <parser id="x" displayName="X">
                <function mainExpr="a\h+b">
                    <functionName><nameExpr expr="\w+" /></functionName>
                </function>
            </parser>
        </functionList>"#;
        let parser = parser_of(text);
        let why = parser
            .check()
            .expect_err("`\\h` is not an escape either engine reads");
        assert!(why.contains(r"a\h+b"), "{why}");
        assert!(why.contains("engine"), "{why}");
        // The scan says nothing rather than guessing, which is what the panel
        // showed before there were definitions.
        assert!(parser.scan("a b").is_empty());
        // A definition whose expressions are fine answers with an empty error.
        assert!(parser_of(C).check().is_ok());
    }

    #[test]
    fn a_row_whose_name_cannot_be_dug_out_is_not_a_row() {
        // `mainExpr` matches, and the name expression finds nothing in it.
        let text = r#"<functionList><parser id="x">
            <function mainExpr="int \w+"><functionName><nameExpr expr="zzz" /></functionName></function>
        </parser></functionList>"#;
        let parser = parser_of(text);
        assert!(parser.scan("int main").is_empty());
        // With no `functionName` at all, the matched text is the name.
        let bare = r#"<functionList><parser id="y">
            <function mainExpr="[a-z]+" />
        </parser></functionList>"#;
        assert_eq!(names(&parser_of(bare).scan("abc 123 def")), vec!["abc", "def"]);
    }

    #[test]
    fn the_class_name_expressions_label_a_function_that_stands_alone() {
        // A function parser may carry `className` too; the manual says so, and
        // the row is then written `Class::name`.
        let text = r#"<functionList><parser id="x">
            <function mainExpr="(\w+)::(\w+)\(\)">
                <functionName><nameExpr expr="\w+(?=\()" /></functionName>
                <className><nameExpr expr="\w+(?=::)" /></className>
            </function>
        </parser></functionList>"#;
        let parser = parser_of(text);
        assert_eq!(names(&parser.scan("Widget::size()")), vec!["Widget::size"]);
    }

    #[test]
    fn a_name_is_dug_out_in_series() {
        // Two steps: the call before the parenthesis, then one letter of it. A
        // single step would answer the whole word, so what comes back is the
        // second step's answer and the series is what is being tested.
        let text = r#"<functionList><parser id="x">
            <function mainExpr="[a-z]+\(\)">
                <functionName>
                    <nameExpr expr="[a-z]+(?=\()" />
                    <nameExpr expr="\w" />
                </functionName>
            </function>
        </parser></functionList>"#;
        let parser = parser_of(text);
        assert_eq!(names(&parser.scan("abc() xyz()")), vec!["a", "x"]);
    }

    #[test]
    fn a_definition_reads_from_disk_with_its_own_name() {
        let scratch = Scratch::new("read");
        let dir = scratch.write("functionList", "c.xml", C);
        let definition = Definition::read(&dir.join("c.xml")).expect("the file reads");
        assert_eq!(definition.stem, "c");
        assert_eq!(definition.parsers.len(), 1);
        // A file with a byte-order mark and a declaration opens as the set it
        // names.
        let bytes = "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\" ?><functionList><parser id=\"bom\"><function mainExpr=\"a\" /></parser></functionList>";
        std::fs::write(dir.join("bom.xml"), bytes).expect("scratch file");
        let bom = Definition::read(&dir.join("bom.xml")).expect("the file reads");
        assert_eq!(bom.parser().expect("a parser").id, "bom");
        // A path that is not there names itself in the error.
        let missing = Definition::read(&dir.join("nope.xml")).expect_err("not there");
        assert!(missing.to_string().contains("nope.xml"), "{missing}");
        let map = OverrideMap::read(&dir.join("nope.xml")).expect_err("not there");
        assert!(map.to_string().contains("nope.xml"), "{map}");
    }

    #[test]
    fn the_folder_of_definitions_has_a_home() {
        let dir = FunctionLists::user_dir().expect("a configuration directory");
        assert!(dir.ends_with("npp/functionList"), "{}", dir.display());
    }

    #[test]
    fn a_parser_with_no_parsers_yields_no_rows() {
        let empty = FunctionLists::new();
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert!(empty.definition(spec("C")).is_none());
        assert!(empty.scan(spec("C"), C_TEXT).is_empty());
        // A definition whose file has no parser at all answers the same way.
        let scratch = Scratch::new("noparser");
        let dir = scratch.write("functionList", "cpp.xml", "<NotepadPlus />");
        let folder = FunctionLists::read_dir(&dir);
        assert_eq!(folder.len(), 1);
        assert!(folder.get(spec("C++")).is_none());
        assert!(folder.scan(spec("C++"), "int main() {}").is_empty());
    }
}
