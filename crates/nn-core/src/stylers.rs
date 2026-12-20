// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, version 3.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
// FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for
// more details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! Per-language colours: one style table per language, read from a stylers
//! file.
//!
//! The editor draws every language with one palette today. A theme is nine
//! syntax colours and about fifty chrome colours, and a Python document and a
//! C++ document are coloured by the same nine. Notepad++'s model is the other
//! way round: `stylers.xml` holds a table per lexer, each table one style per
//! category that lexer has, and a theme is that file. Changing the keyword
//! colour of Python alone is editing one row of one table, and that is what the
//! Style Configurator edits.
//!
//! This module is the model: [`Stylers`] is one such file, [`LangStyles`] is a
//! table, and [`Category`] is one style in it -- a colour, a background, a face,
//! a size, and the three attributes Notepad++ carries. Reading is
//! [`Stylers::parse`], writing is [`Stylers::render`], and the two round trip, so
//! a file the dialog saves is a file this reads back.
//!
//! The face is two more fields, `fontName` and `fontSize`, and they belong to
//! the category rather than to the table: Notepad++ writes them on every
//! `<WordsStyle>` row, so a language may draw its comment in nine-point
//! monospace and its keyword in eleven-point something else. The size is in
//! *points*, which is the number Notepad++'s own dialog shows and not the pixels
//! this editor draws in; [`Category::size_pixels`] is the conversion, and getting
//! it wrong makes every style a few fractions of its size off. A name the
//! machine has not installed is kept as written and drawn in the document's own
//! face, which is what makes an imported file readable rather than refused.
//!
//! Three things are deliberately not here.
//!
//! The *chrome* is not coloured per language and never was. `stylers.xml`
//! carries a `<GlobalStyles>` block as well -- the caret, the selection, the
//! margins -- and this module keeps those rows as it read them, [`WidgetStyle`],
//! without interpreting any of them: a widget style is a fact about the window,
//! and the theme is what knows what to do with it. Keeping them is what makes
//! the round trip honest; a file saved here does not lose the rows it did not
//! understand.
//!
//! The *categories* are this editor's nine, not Notepad++'s per-lexer ones.
//! Every built-in lexer here paints the same nine classes -- see
//! [`crate::lexer::style`] -- so a table has nine rows and a file that names
//! `INSTRUCTION WORD`, `KEYWORDS` or `KEYWORD` fills the same one. An
//! `ErrorList` table is the one exception: that lexer paints seven classes
//! rather than token categories -- `PYTHON Error` through `DIFF Deletion`, see
//! [`crate::errorlist`] -- so a table holds those seven rows after the nine,
//! and a `<WordsStyle>` naming one is read rather than dropped. The seven
//! unused slots between the nine and a user-defined language's first keyword
//! group are not here: a UDL's colours come from the language file that defines
//! the words, and two places to colour one group would be one too many.
//!
//! The *painting* is not here either. [`Stylers::colour`] answers `None` for a
//! category no table names, which is the signal to draw it with the theme's
//! slot, and the fallback chain is the theme's own -- a language table, then the
//! named default below, then `Theme::style_color`. Nothing in this module knows
//! what a pixel or a cell is.
//!
//! # The page is not the file's to choose
//!
//! A style file carries a page of its own -- `<WidgetStyle name="GlobalStyles"
//! bgColor=…>` and, in a Notepad++ file, a `bgColor` on every row -- and in
//! Notepad++ that page and the ink together *are* the theme, so a light file
//! makes a light editor and the two can never disagree. Here they can: the page
//! belongs to the theme, the chrome belongs to the theme, and the file is asked
//! only for its colours. The gap that opens is a file written for white paper
//! whose plain-text row is `1F1F1F`, drawn on a near-black page: invisible, and
//! the whole document only readable by selecting it.
//!
//! Two answers were possible. Take the file's page as well, which copies
//! Notepad++ and means a stray file in the configuration directory silently
//! repaints the editor light; or keep the theme's page and rewrite the file's
//! colours for it. This module does the second, in [`fitted`], and the rule is
//! one sentence: *a colour keeps the contrast it was drawn with, measured
//! against the page it is actually drawn on.* A comment that was dim on white
//! paper stays dim on a dark one, an accent stays an accent, a neutral
//! plain-text row becomes the theme's own ink at the strength the file gave it.
//! The file itself is never rewritten -- the dialog shows and saves exactly what
//! the file says -- so nothing here is a loss, and importing a whole scheme,
//! page included, stays what it should be: an explicit act, not a side effect of
//! installing a table.

use std::path::Path;

use crate::document::Style;
use crate::lang;
use crate::lexer::style;
use crate::udl::Rgb8;
use crate::xml::{attribute, elements, escape, unescape};

/// The categories a table paints: the nine style slots every built-in lexer
/// emits.
pub const COUNT: usize = 9;

/// The name written for each category, in slot order.
pub const NAMES: [&str; COUNT] = [
    "DEFAULT",
    "KEYWORD",
    "TYPE",
    "STRING",
    "COMMENT",
    "NUMBER",
    "FUNCTION",
    "OPERATOR",
    "PREPROCESSOR",
];

/// The rows a table holds beyond the nine categories: the seven classes an
/// `ErrorList` lexer paints.
///
/// That lexer's table names one row per tool that spoke rather than per token
/// class, so the seven are [`crate::errorlist::STYLES`] above `DEFAULT` and
/// their styles are [`style::ERROR_PYTHON`] through
/// [`style::ERROR_DIFF_DELETION`].
pub const ERROR_COUNT: usize = 7;

/// The rows one table holds: the nine categories, then the seven an error list
/// paints.
///
/// A [`Style`] is not a row number -- an error-list style is 32, not 9 -- so
/// [`LangStyles`] stores them compacted and `row` is the one place that knows
/// how the two numberings meet.
pub const SLOTS: usize = COUNT + ERROR_COUNT;

/// The other names a file may use for a category.
///
/// Notepad++ names one class differently from lexer to lexer -- C's keywords
/// are `INSTRUCTION WORD`, Python's are `KEYWORDS`, PHP's are `KEYWORD` -- and
/// it tells apart things this editor does not: a character literal is a string,
/// a line comment and a block comment are one comment, an identifier is plain
/// text. Each row is read as its category, so a file written by Notepad++
/// colours a document here without being edited. A name in neither list is
/// dropped rather than guessed at: there is no colour for it to land on.
const ALIASES: [(&str, Style); 29] = [
    ("IDENTIFIER", style::DEFAULT),
    ("KEYWORDS", style::KEYWORD),
    ("INSTRUCTION WORD", style::KEYWORD),
    ("RESERVED WORD", style::KEYWORD),
    ("WORD", style::KEYWORD),
    ("TYPE WORD", style::TYPE),
    ("DATA TYPE", style::TYPE),
    ("DATATYPE", style::TYPE),
    ("CLASSNAME", style::TYPE),
    ("CHAR", style::STRING),
    ("CHARACTER", style::STRING),
    ("STRING EOL", style::STRING),
    ("TRIPLE", style::STRING),
    ("TRIPLE DOUBLE", style::STRING),
    ("VERBATIM STRING", style::STRING),
    ("SINGLE QUOTES", style::STRING),
    ("DOUBLE QUOTES", style::STRING),
    ("LITERAL", style::STRING),
    ("COMMENT LINE", style::COMMENT),
    ("COMMENT BLOCK", style::COMMENT),
    ("COMMENT DOC", style::COMMENT),
    ("COMMENT LINEDOC", style::COMMENT),
    ("COMMENT DOC KEYWORD", style::COMMENT),
    ("LINE COMMENT", style::COMMENT),
    ("HEX NUMBER", style::NUMBER),
    ("OCTAL NUMBER", style::NUMBER),
    ("DEFNAME", style::FUNCTION),
    ("OPERATORS", style::OPERATOR),
    ("PREPROC", style::PREPROCESSOR),
];

/// The name of the table a language without one of its own is drawn with.
pub const DEFAULT_KEY: &str = "normal";

/// The least distance a drawn colour keeps from the page's brightness.
///
/// Forty of 255 is about a sixth of the range: enough that a near-black row of
/// a style file written for a light page cannot be mistaken for the page ink
/// itself, small enough that a deliberately dim comment colour stays dim. It is
/// a floor rather than a test -- [`fitted`] walks a colour out to it, and the
/// same distance holds for a user-defined language's colours, which is why the
/// number lives here rather than in either front-end.
pub const MIN_CONTRAST: i32 = 40;

/// How many blends [`fitted`] may take before it gives up and answers the pole.
///
/// Sixty-four steps of `1/64` between a colour and the ink it is fitted to is
/// finer than a channel's own rounding for most of the range, so the first step
/// that clears the floor is within a shade of the closest one that does. The
/// walk runs when a palette is built, not when a row is drawn.
const STEPS: u16 = 64;

/// A channel spread at or below this is a grey rather than a hue.
///
/// Eighteen of 255: a hand-written `C0C0C0` and a theme's faintly blue
/// `D6DEEB` are both grey by this measure, while a comment's `6A9955` and a
/// keyword's `569CD6` are not.
const NEUTRAL: u8 = 18;

/// What that table is called, which is what Notepad++ calls plain text.
pub const DEFAULT_LABEL: &str = "Normal Text";

/// The lexer names Notepad++ writes for a language this editor names
/// differently.
///
/// A real file carries a `desc` as well -- `name="cpp" desc="C++"` -- and the
/// label is the better of the two, so this table only decides the files that
/// left the label out. Each key is checked against [`crate::lang`] by a test, so
/// a typo is a red test rather than a language that never gets its colours.
const NOTEPAD_KEYS: [(&str, &str); 8] = [
    ("asm", "assembly"),
    ("cpp", "cplusplus"),
    ("cs", "csharp"),
    ("escseq", "escape_sequence_ansi"),
    ("md", "markdown"),
    ("objc", "objective_c"),
    ("rc", "resource_file"),
    ("vb", "visual_basic"),
];

/// The slot a style table's row name stands for, or `None` for a name this
/// editor has no colour for.
///
/// The name is matched without regard to case or surrounding space, so a
/// hand-edited `Keyword` fills the same row as `KEYWORD`. The seven names an
/// error list's table writes -- `GCC Error`, `DIFF Addition` and the rest --
/// are answered by [`crate::errorlist::slot`], which is the module that owns
/// them.
pub fn slot(name: &str) -> Option<Style> {
    let name = name.trim().to_ascii_uppercase();
    if let Some(at) = NAMES.iter().position(|known| *known == name) {
        return Some(at as Style);
    }
    if let Some((_, slot)) = ALIASES.iter().find(|(known, _)| *known == name) {
        return Some(*slot);
    }
    crate::errorlist::slot(&name)
}

/// The name written for a row, or `None` for a slot no lexer paints.
pub fn name(slot: Style) -> Option<&'static str> {
    NAMES
        .get(slot as usize)
        .copied()
        .or_else(|| crate::errorlist::name(slot))
}

/// The row of [`LangStyles::categories`] a style is kept in, or `None` for a
/// style a table has no row for.
///
/// The nine categories are their own rows, in slot order. The seven error-list
/// styles follow them compacted rather than at their own numbers: indexed by
/// style, a table would be sixteen rows of which twenty-three were holes
/// nothing can ever write.
fn row(slot: Style) -> Option<usize> {
    let at = slot as usize;
    if at < COUNT {
        return Some(at);
    }
    let offset = at.checked_sub(style::ERROR_PYTHON as usize)?;
    (offset < ERROR_COUNT).then_some(COUNT + offset)
}

/// The style a row of [`LangStyles::categories`] stands for, or `None` for a
/// row past the last.
fn style_of(row: usize) -> Option<Style> {
    if row < COUNT {
        return Some(row as Style);
    }
    let offset = row.checked_sub(COUNT)?;
    (offset < ERROR_COUNT).then(|| style::ERROR_PYTHON + offset as Style)
}

/// One style of one table: the colour of a category, its face, and its
/// attributes.
///
/// Every field is optional in the sense that only what a file names is set. A
/// `None` colour is not black -- it is "this table has no opinion", and the
/// caller draws it with the theme's slot instead. A `None` family or size is the
/// same kind of answer: the document's own face and size.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Category {
    /// The colour of the text.
    pub foreground: Option<Rgb8>,
    /// The colour behind it, when the file names one that is not the page.
    pub background: Option<Rgb8>,
    /// The face this category is drawn in, as Notepad++'s `fontName` spells it.
    ///
    /// `None` is the document's own family, which is what a table that says
    /// nothing means. The name is kept exactly as the file wrote it -- a row the
    /// dialog did not touch comes back spelled the same -- and whether the
    /// machine has that face is the renderer's question, not this module's: a
    /// family that is not installed falls back to the document's face rather
    /// than refusing the file.
    pub family: Option<String>,
    /// The size this category is drawn at, in **points**, as Notepad++'s
    /// `fontSize` spells it.
    ///
    /// Points, not pixels: Notepad++ writes the number its own dialog shows,
    /// which is a point size, and a point is 1/72 of an inch while a pixel is
    /// 1/96 of one at the 96 dpi this editor works in. Taking `10` for ten
    /// pixels would draw every style about three quarters of its size.
    /// [`Category::size_pixels`] is the conversion, the same 4/3 that
    /// `nn_shared::nppconfig` applies to the font size of a `config.xml`.
    ///
    /// `None` is the document's own size.
    pub size: Option<f32>,
    /// Drawn in the bold face.
    pub bold: bool,
    /// Drawn in the italic face.
    pub italic: bool,
    /// Drawn underlined.
    pub underline: bool,
}

impl Category {
    /// The bit that says bold, in Notepad++'s `fontStyle`.
    const BOLD: u8 = 1;
    /// The bit that says italic.
    const ITALIC: u8 = 2;
    /// The bit that says underline.
    const UNDERLINE: u8 = 4;

    /// The smallest size a file may name, in points: a size of nothing would
    /// draw nothing, and a negative one is not a size at all.
    const MIN_SIZE: f32 = 1.0;
    /// The largest, which is beyond any dialog's list and short of a number a
    /// renderer would have to allocate a page of texture for.
    const MAX_SIZE: f32 = 200.0;

    /// A category that only names colours.
    pub fn new(foreground: Option<Rgb8>, background: Option<Rgb8>) -> Category {
        Category {
            foreground,
            background,
            ..Category::default()
        }
    }

    /// The same category with its attributes read from a `fontStyle` value.
    ///
    /// The value is a bit mask: 1 bold, 2 italic, 4 underline. A bit this
    /// editor has no face for is ignored, which is what makes a file with an
    /// unknown attribute readable rather than refused.
    pub fn with_font_style(mut self, code: u8) -> Category {
        self.bold = code & Self::BOLD != 0;
        self.italic = code & Self::ITALIC != 0;
        self.underline = code & Self::UNDERLINE != 0;
        self
    }

    /// The same category drawn in `family`, or in the document's face for
    /// `None`.
    ///
    /// A name of nothing but spaces is `None`: `fontName=""` is what Notepad++
    /// writes for a row that has no face of its own, and it means the same as
    /// the attribute being absent.
    pub fn with_family(mut self, family: Option<&str>) -> Category {
        self.family = family
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        self
    }

    /// The same category drawn at `points`, or at the document's size for
    /// `None`.
    ///
    /// A size outside [`Category::MIN_SIZE`]..=[`Category::MAX_SIZE`] is no size
    /// at all rather than a number to work around: a file naming `0` is a row a
    /// user cleared, and one naming `400` is a decimal point in the wrong place.
    pub fn with_size(mut self, points: Option<f32>) -> Category {
        self.size = points.filter(|points| {
            points.is_finite() && (Self::MIN_SIZE..=Self::MAX_SIZE).contains(points)
        });
        self
    }

    /// The size in pixels, or `None` for the document's own.
    ///
    /// The conversion from the points a file carries to the pixels a renderer
    /// works in, at the 96 dpi this editor draws at: a pixel is 3/4 of a point,
    /// so twelve points is sixteen pixels. Rounded, because a size of 10.7
    /// pixels is a fraction of a pixel nobody can see and every metric in the
    /// view is a whole one.
    pub fn size_pixels(&self) -> Option<f32> {
        self.size.map(|points| (points * 4.0 / 3.0).round())
    }

    /// The `fontStyle` value these attributes are.
    pub fn font_style(&self) -> u8 {
        let mut code = 0;
        if self.bold {
            code |= Self::BOLD;
        }
        if self.italic {
            code |= Self::ITALIC;
        }
        if self.underline {
            code |= Self::UNDERLINE;
        }
        code
    }

    /// Whether this says anything at all.
    ///
    /// A `<WordsStyle>` with no colour, no face and no attribute says nothing,
    /// and reading it as an override would paint the category in the file's
    /// foreground -- which is how a row a user cleared comes back black.
    pub fn is_empty(&self) -> bool {
        self.foreground.is_none()
            && self.background.is_none()
            && self.family.is_none()
            && self.size.is_none()
            && !self.bold
            && !self.italic
            && !self.underline
    }

    /// The colour the text is drawn in, which is the foreground.
    pub fn colour(&self) -> Option<Rgb8> {
        self.foreground
    }
}

/// One language's table: a style per row, `None` where the file said nothing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LangStyles {
    /// The language, as its key: `cplusplus` rather than `C++`.
    ///
    /// The key is what [`crate::lang::LangSpec::key`] derives from a label, so a
    /// table survives the label being translated and a language named twice by
    /// two spellings is one table.
    pub name: String,
    /// What the file calls the language, which is what a dialog shows.
    pub label: String,
    /// One style per row -- the nine categories, then the seven an error list
    /// paints -- and `None` where the table has no opinion.
    categories: [Option<Category>; SLOTS],
}

impl LangStyles {
    /// An empty table for a language.
    pub fn new(name: &str, label: &str) -> LangStyles {
        LangStyles {
            name: name.to_string(),
            label: label.to_string(),
            categories: [const { None }; SLOTS],
        }
    }

    /// The style for a row, if this table names one.
    pub fn category(&self, slot: Style) -> Option<Category> {
        self.categories.get(row(slot)?).cloned().flatten()
    }

    /// Sets or clears one row, answering whether `slot` is one this table can
    /// hold.
    pub fn set(&mut self, slot: Style, category: Option<Category>) -> bool {
        let Some(row) = row(slot).and_then(|row| self.categories.get_mut(row)) else {
            return false;
        };
        *row = category.filter(|style| !style.is_empty());
        true
    }

    /// The colour of a row, if this table names one.
    pub fn colour(&self, slot: Style) -> Option<Rgb8> {
        self.category(slot).and_then(|category| category.colour())
    }

    /// Whether the table holds nothing, which is a language the file only
    /// mentions.
    pub fn is_empty(&self) -> bool {
        self.categories.iter().all(Option::is_none)
    }

    /// The rows this table names, in row order.
    pub fn named(&self) -> impl Iterator<Item = (Style, Category)> + '_ {
        self.categories
            .iter()
            .enumerate()
            .filter_map(|(row, style)| Some((style_of(row)?, style.clone()?)))
    }

    /// This table as a `<LexerType>` element, indented by `indent`.
    fn render(&self, indent: &str) -> String {
        let mut out = format!(
            "{indent}<LexerType name=\"{}\" desc=\"{}\" excluded=\"no\">\n",
            escape(&self.name),
            escape(&self.label)
        );
        for (slot, category) in self.named() {
            out.push_str(&format!(
                "{indent}    <WordsStyle name=\"{}\" styleID=\"{slot}\"",
                name(slot).unwrap_or("DEFAULT"),
            ));
            if let Some(colour) = category.foreground {
                out.push_str(&format!(" fgColor=\"{}\"", hex(colour)));
            }
            if let Some(colour) = category.background {
                out.push_str(&format!(" bgColor=\"{}\"", hex(colour)));
            }
            if let Some(family) = &category.family {
                out.push_str(&format!(" fontName=\"{}\"", escape(family)));
            }
            if let Some(points) = category.size {
                out.push_str(&format!(" fontSize=\"{}\"", points_text(points)));
            }
            out.push_str(&format!(" fontStyle=\"{}\" />\n", category.font_style()));
        }
        out.push_str(&format!("{indent}</LexerType>\n"));
        out
    }
}

/// One `<WidgetStyle>`: a chrome colour, kept as the file wrote it.
///
/// Not interpreted here, because the theme is what knows which row is the
/// caret and which is the margin. Kept so that a file read and written back
/// does not lose what this module did not use.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WidgetStyle {
    /// The row's name: `Caret colour`, `Line number margin`, and so on.
    pub name: String,
    /// The colour it names as foreground, often absent.
    pub foreground: Option<Rgb8>,
    /// The colour it names as background, often absent.
    pub background: Option<Rgb8>,
}

impl WidgetStyle {
    /// This row as a `stylers.xml` line, indented by `indent`.
    fn render(&self, indent: &str) -> String {
        let mut line = format!("{indent}<WidgetStyle name=\"{}\"", escape(&self.name));
        if let Some(colour) = self.foreground {
            line.push_str(&format!(" fgColor=\"{}\"", hex(colour)));
        }
        if let Some(colour) = self.background {
            line.push_str(&format!(" bgColor=\"{}\"", hex(colour)));
        }
        line.push_str(" />\n");
        line
    }
}

/// A stylers file: a named set of tables, one per language, and the named
/// default a language without a table is drawn with.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stylers {
    /// What the set is called, which is the file's stem: `stylers` for
    /// `stylers.xml`, `stylers_dark` for the dark one.
    pub name: String,
    /// The table every language without one of its own is drawn with, and the
    /// one a table's own silence falls back to, category by category.
    pub default: LangStyles,
    /// The chrome rows, in file order.
    pub widgets: Vec<WidgetStyle>,
    /// One table per language the file names, in file order.
    pub tables: Vec<LangStyles>,
}

impl Stylers {
    /// An empty set, named `name`, with the named default ready to fill.
    pub fn new(name: &str) -> Stylers {
        Stylers {
            name: name.to_string(),
            default: LangStyles::new(DEFAULT_KEY, DEFAULT_LABEL),
            widgets: Vec::new(),
            tables: Vec::new(),
        }
    }

    /// Every table a `stylers.xml` holds.
    ///
    /// `name` is what the set is called, which comes from the file's name
    /// rather than from its contents: Notepad++ has no element for it, because
    /// the file name *is* the theme's name there too.
    ///
    /// Nothing fails. A file that is not XML reads as an empty set, and a
    /// half-written one keeps the half it got. What is dropped is a
    /// `<WordsStyle>` whose name is no row this editor paints -- not one of the
    /// nine categories nor one of the seven an error list has: it cannot be
    /// drawn, and inventing a slot for it would paint something else.
    pub fn parse(text: &str, name: &str) -> Stylers {
        let mut set = Stylers::new(name);
        for element in elements(text, "WidgetStyle") {
            let Some(widget) = attribute(&element, "name") else {
                continue;
            };
            set.widgets.push(WidgetStyle {
                name: unescape(widget),
                foreground: attribute(&element, "fgColor").and_then(Rgb8::from_hex),
                background: attribute(&element, "bgColor").and_then(Rgb8::from_hex),
            });
        }

        for element in elements(text, "LexerType") {
            let written = attribute(&element, "name").unwrap_or("").trim();
            let label = match attribute(&element, "desc") {
                Some(desc) => unescape(desc),
                None => written.to_string(),
            };
            let key = key_for(written, &label);
            if key.is_empty() {
                continue;
            }
            // The default is a table of its own rather than one row of
            // `tables`, so that a language keyed `normal` cannot be mistaken
            // for it -- and so that the fallback exists before any file is
            // read.
            let table = if key == DEFAULT_KEY {
                &mut set.default
            } else {
                if !set.tables.iter().any(|table| table.name == key) {
                    set.tables.push(LangStyles::new(&key, &label));
                }
                let at = set
                    .tables
                    .iter()
                    .position(|table| table.name == key)
                    .unwrap_or(0);
                &mut set.tables[at]
            };
            if !label.is_empty() {
                table.label = label;
            }
            for words_style in elements(element.body, "WordsStyle") {
                let Some(words) = attribute(&words_style, "name") else {
                    continue;
                };
                let Some(slot) = slot(words) else {
                    continue;
                };
                let code = attribute(&words_style, "fontStyle")
                    .and_then(|code| code.trim().parse().ok())
                    .unwrap_or(0);
                let category = Category::new(
                    attribute(&words_style, "fgColor").and_then(Rgb8::from_hex),
                    attribute(&words_style, "bgColor").and_then(Rgb8::from_hex),
                )
                .with_family(attribute(&words_style, "fontName").map(unescape).as_deref())
                .with_size(
                    attribute(&words_style, "fontSize")
                        .map(str::trim)
                        .and_then(|points| points.parse::<f32>().ok()),
                )
                .with_font_style(code);
                table.set(slot, Some(category));
            }
        }
        set
    }

    /// The set a file holds, named after the file.
    pub fn read(path: &Path) -> Result<Stylers, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("stylers");
        Ok(Stylers::parse(&text, name))
    }

    /// The table a language is drawn with: its own, or the named default.
    pub fn table(&self, language: &str) -> &LangStyles {
        self.own(language).unwrap_or(&self.default)
    }

    /// The table the file names for a language, if it names one.
    ///
    /// `language` may be a label (`C++`), a key (`cplusplus`) or the name
    /// Notepad++ writes (`cpp`); all three find the same table, because the
    /// caller has a name from a menu and a file has a name from its own
    /// vocabulary.
    pub fn own(&self, language: &str) -> Option<&LangStyles> {
        let key = key_for(language, language);
        self.tables.iter().find(|table| table.name == key)
    }

    /// The page the file was written against, when it says.
    ///
    /// Three places, nearest first: the `<GlobalStyles>` widget, the
    /// `Default Style` widget older files write instead, then the background of
    /// the named default's own rows -- a table that marks every row `FFFFFF` is
    /// a file for white paper whether or not its chrome says so.
    ///
    /// `None` is a file that never says: a hand-written table, or one whose
    /// rows carry only a foreground. [`Stylers::resolve`] then falls back to the
    /// conservative rule, because guessing a page would be inventing the one
    /// fact the whole fit hangs on.
    pub fn page(&self) -> Option<Rgb8> {
        for name in ["GlobalStyles", "Default Style"] {
            let found = self
                .widgets
                .iter()
                .find(|widget| widget.name == name)
                .and_then(|widget| widget.background);
            if found.is_some() {
                return found;
            }
        }
        self.default
            .category(style::DEFAULT)
            .and_then(|category| category.background)
            .or_else(|| self.default.named().find_map(|(_, category)| category.background))
    }

    /// The style for one row of one language.
    ///
    /// The language's own table first, then the named default, and `None` when
    /// neither names the row -- which is the caller's signal to use the theme's
    /// slot. A row is one of the nine categories or one of the seven classes an
    /// error list paints. A style is taken whole from the nearer table rather
    /// than mixed field by field: a table that sets `bold` and no colour means
    /// bold in whatever the caller draws with.
    pub fn category(&self, language: &str, slot: Style) -> Option<Category> {
        self.own(language)
            .and_then(|table| table.category(slot))
            .or_else(|| self.default.category(slot))
    }

    /// The colour for one row of one language, if a table names one.
    ///
    /// Styles 32 to 38 -- the seven an error list paints -- are answered from
    /// the table that names them and with `None` from one that does not.
    pub fn colour(&self, language: &str, slot: Style) -> Option<Rgb8> {
        self.category(language, slot)
            .and_then(|category| category.colour())
    }

    /// The colour a category is drawn in, given what the theme would use.
    ///
    /// The whole chain in one call, which is what a renderer wants: the
    /// language's own table, then the named default, then the theme's slot. A
    /// set read from a file that names nothing colours nothing, which is why
    /// the fallback is an argument rather than a default.
    ///
    /// The colour comes back fitted to [`background`]: the page the row was
    /// written against is the row's own `bgColor`, then its table's, then the
    /// file's -- see [`Stylers::page`] -- and [`fitted`] keeps the contrast the
    /// file drew at against the page this row is really on. A file that never
    /// says which page it was for keeps the older, cruder rule: a colour within
    /// [`MIN_CONTRAST`] of the page is not drawn at all and `fallback` stands,
    /// because without a page there is nothing to preserve and no guess worth
    /// making.
    ///
    /// [`background`]: Stylers::resolve
    pub fn resolve(
        &self,
        language: &str,
        slot: Style,
        fallback: Rgb8,
        background: Rgb8,
    ) -> Rgb8 {
        let Some(category) = self.category(language, slot) else {
            return fallback;
        };
        let Some(colour) = category.colour() else {
            return fallback;
        };
        let fitted = match category.background.or_else(|| self.page()) {
            Some(from) => fitted(colour, from, background, fallback),
            None if close(colour, background) => fallback,
            None => colour,
        };
        // The fit aims at the floor; a theme whose own ink sits below it would
        // otherwise be able to pull a colour back under. The last word stays
        // the distance test, so no row is ever drawn unreadable.
        if close(fitted, background) {
            return fallback;
        }
        fitted
    }

    /// The table to edit, made when the file does not name the language yet.
    ///
    /// The dialog's path: it picks a language, changes one row, and the table
    /// it edits either exists or is created with the language's own label --
    /// `C++` rather than `cplusplus` -- so the file stays readable.
    pub fn table_mut(&mut self, language: &str) -> &mut LangStyles {
        let key = key_for(language, language);
        if key == DEFAULT_KEY {
            return &mut self.default;
        }
        if let Some(at) = self.tables.iter().position(|table| table.name == key) {
            return &mut self.tables[at];
        }
        let label = label_of(&key, language);
        self.tables.push(LangStyles::new(&key, &label));
        self.tables.last_mut().expect("the table just pushed")
    }

    /// The whole set as a `stylers.xml` document.
    ///
    /// The rows come out in the order they were read, so reading a file and
    /// writing it back gives the model it started from -- which is the property
    /// a dialog needs, since it saves the whole file and not one row.
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>\n");
        out.push_str("<NotepadPlus>\n");
        out.push_str("    <GlobalStyles>\n");
        for widget in &self.widgets {
            out.push_str(&widget.render("        "));
        }
        out.push_str("    </GlobalStyles>\n");
        out.push_str("    <LexerStyles>\n");
        out.push_str(&self.default.render("        "));
        for table in &self.tables {
            out.push_str(&table.render("        "));
        }
        out.push_str("    </LexerStyles>\n");
        out.push_str("</NotepadPlus>\n");
        out
    }

    /// Writes the set where `path` says, as [`Stylers::render`] renders it.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, self.render())
            .map_err(|error| format!("Cannot write {}: {error}", path.display()))
    }
}


/// The key a language is stored under.
///
/// A label, a key and Notepad++'s lexer name all name a language; this is the
/// one reading that turns any of them into the key a table is filed under. A
/// name nothing knows is kept as itself, lowercased, so a file written by a
/// later version is read without being refused.
pub fn key_for(name: &str, label: &str) -> String {
    for candidate in [name, label] {
        // The default is a table like any other, and its label names it.
        if candidate.trim().eq_ignore_ascii_case(DEFAULT_LABEL) {
            return DEFAULT_KEY.to_string();
        }
        if let Some(index) = lang::by_key(candidate) {
            return lang::LANGS[index].key();
        }
        if let Some(index) = lang::by_name(candidate) {
            return lang::LANGS[index].key();
        }
    }
    let lower = name.trim().to_ascii_lowercase();
    match NOTEPAD_KEYS.iter().find(|(theirs, _)| *theirs == lower) {
        Some((_, ours)) => (*ours).to_string(),
        None => lower,
    }
}

/// What to call a language whose key is `key`: its own label when the table
/// knows it, and the caller's word for it otherwise.
fn label_of(key: &str, language: &str) -> String {
    for candidate in [key, language] {
        if let Some(index) = lang::by_key(candidate) {
            return lang::LANGS[index].name.to_string();
        }
        if let Some(index) = lang::by_name(candidate) {
            return lang::LANGS[index].name.to_string();
        }
    }
    language.to_string()
}

/// `RRGGBB`, the one spelling Notepad++ writes and reads.
fn hex(colour: Rgb8) -> String {
    format!("{:02X}{:02X}{:02X}", colour.r, colour.g, colour.b)
}

/// A point size as Notepad++ writes it: `10`, not `10.0`.
///
/// The attribute is a number and Notepad++'s own dialog offers whole points, so a
/// whole size comes out as the integer it is. A size that is not whole keeps its
/// fraction rather than being rounded away: a file that names `9.5` reads back as
/// `9.5`, which is what the round trip promises.
fn points_text(points: f32) -> String {
    if points.fract() == 0.0 {
        format!("{}", points as i64)
    } else {
        format!("{points}")
    }
}

/// Whether `colour` is too close to `page` to be drawn at all.
fn close(colour: Rgb8, page: Rgb8) -> bool {
    (colour.luminance() as i32 - page.luminance() as i32).abs() < MIN_CONTRAST
}

/// Whether a colour is a grey rather than a hue.
fn neutral(colour: Rgb8) -> bool {
    let high = colour.r.max(colour.g).max(colour.b);
    let low = colour.r.min(colour.g).min(colour.b);
    high - low <= NEUTRAL
}

/// One channel moved `t` of the way from `a` to `b`.
///
/// Rounded rather than truncated, so walking back and forth between two colours
/// cannot drift a channel by one per step.
fn blend_channel(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8
}

/// `colour` moved `t` of the way towards `towards`.
///
/// The whole fit is built from this one move: a blend keeps the hue and gives up
/// saturation gradually, which is what a dark theme does to a light theme's
/// colours when it does it well, and it needs no colour space of its own.
fn blend(colour: Rgb8, towards: Rgb8, t: f32) -> Rgb8 {
    Rgb8::new(
        blend_channel(colour.r, towards.r, t),
        blend_channel(colour.g, towards.g, t),
        blend_channel(colour.b, towards.b, t),
    )
}

/// Relative luminance as WCAG defines it, 0.0 for black and 1.0 for white.
///
/// The sRGB curve and the linear weights, which is the number the contrast ratio
/// is defined on. [`Rgb8::luminance`] is the cheaper Rec. 601 brightness used
/// for the floor; this one is used for the fit because it is the one that is
/// about legibility rather than about how bright a colour feels.
fn relative_luminance(colour: Rgb8) -> f32 {
    let linear = |channel: u8| {
        let value = channel as f32 / 255.0;
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(colour.r) + 0.7152 * linear(colour.g) + 0.0722 * linear(colour.b)
}

/// How far apart two colours are on the WCAG scale: 1.0 for none, 21.0 for
/// black against white.
fn contrast(a: Rgb8, b: Rgb8) -> f32 {
    let (first, second) = (relative_luminance(a), relative_luminance(b));
    let (high, low) = if first > second {
        (first, second)
    } else {
        (second, first)
    };
    (high + 0.05) / (low + 0.05)
}

/// `colour`, written for `from`, as it should be drawn on `to`.
///
/// The rule is that a colour keeps the contrast it was drawn with, measured
/// against the page it is really on: the ratio between `colour` and `from` is
/// the ratio the same row is given against `to`. So a file's hierarchy survives
/// the move -- a faint comment stays faint, a loud keyword stays loud, and the
/// plain-text row of a light file lands as bright on a dark page as it was dark
/// on the light one.
///
/// What it moves towards is the part that keeps it from being a wash:
///
/// * a colour with a hue moves towards white on a dark page and towards black on
///   a light one, whichever pole is further from the page. Hue survives at the
///   near end of the walk, and the walk stops at the first step that reaches the
///   ratio, so the colour comes back as the closest readable shade of itself;
/// * a grey moves towards `ink`, the theme's colour for the same role, because a
///   grey row is saying "plain text, this strongly" and the theme knows what
///   plain text is on its own page. `1F1F1F` on white paper is that sentence,
///   and answered in pure grey on a dark page it would be the one row of the
///   window not in the theme's ink.
///
/// The walk never goes below [`MIN_CONTRAST`], and it stops at the pole's own
/// contrast, so a row is never louder than the strongest ink the page offers. A
/// file written for the page it is drawn on comes back byte for byte: at zero
/// steps the ratio already matches.
pub fn fitted(colour: Rgb8, from: Rgb8, to: Rgb8, ink: Rgb8) -> Rgb8 {
    // A grey goes to the theme's ink when that ink can be seen on this page, so
    // the sentence "plain text, this strongly" is answered in the theme's own
    // hand. An ink that cannot be seen here is no pole at all.
    let pole = if neutral(colour) && !close(ink, to) {
        ink
    } else if to.luminance() < 128 {
        Rgb8::new(0xFF, 0xFF, 0xFF)
    } else {
        Rgb8::new(0, 0, 0)
    };
    if pole == to || pole == colour {
        return colour;
    }
    // Ask for what the file drew, but no more than the pole can give: a target
    // above the pole's own contrast has no answer and would walk to the end.
    let want = contrast(colour, from).min(contrast(pole, to));
    for step in 0..=STEPS {
        let shade = blend(colour, pole, f32::from(step) / f32::from(STEPS));
        if !close(shade, to) && contrast(shade, to) + 0.01 >= want {
            return shade;
        }
    }
    pole
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `stylers.xml` with the elements the reader takes.
    const STYLERS: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <GlobalStyles>
        <WidgetStyle name="GlobalStyles" fgColor="C0C0C0" bgColor="101820" />
        <WidgetStyle name="Current line background colour" bgColor="1A2430" />
    </GlobalStyles>
    <LexerStyles>
        <LexerType name="normal" desc="Normal Text" excluded="no">
            <WordsStyle name="DEFAULT" styleID="0" fgColor="C0C0C0" bgColor="101820" fontStyle="0" />
        </LexerType>
        <LexerType name="python" desc="Python" ext="py" excluded="no">
            <WordsStyle name="DEFAULT" styleID="0" fgColor="C0C0C0" bgColor="101820" fontStyle="0" />
            <WordsStyle name="KEYWORDS" styleID="5" fgColor="569CD6" bgColor="101820" fontStyle="1" />
            <WordsStyle name="COMMENT" styleID="1" fgColor="6A9955" bgColor="101820" fontName="DejaVu Sans Mono" fontSize="9" fontStyle="2" />
            <WordsStyle name="DEFNAME" styleID="9" fgColor="DCDCAA" bgColor="101820" fontStyle="0" />
            <WordsStyle name="URL" styleID="15" fgColor="FF0000" bgColor="101820" fontStyle="0" />
        </LexerType>
        <LexerType name="cpp" desc="C++" excluded="no">
            <WordsStyle name="INSTRUCTION WORD" styleID="5" fgColor="C586C0" bgColor="101820" fontStyle="0" />
            <WordsStyle name="TYPE WORD" styleID="16" fgColor="4EC9B0" bgColor="101820" fontStyle="0" />
            <WordsStyle name="COMMENT LINE" styleID="2" fgColor="6A9955" bgColor="101820" fontStyle="0" />
            <WordsStyle name="CHAR" styleID="7" fgColor="CE9178" bgColor="101820" fontStyle="0" />
        </LexerType>
    </LexerStyles>
</NotepadPlus>"#;

    /// A `stylers.xml` whose `ErrorList` table names one of the seven classes
    /// an error list paints, and whose Python table names another.
    const ERRORS: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <LexerStyles>
        <LexerType name="errorlist" desc="ErrorList" excluded="no">
            <WordsStyle name="DEFAULT" styleID="0" fgColor="D0D0D0" fontStyle="0" />
            <WordsStyle name="GCC Error" styleID="33" fgColor="FF5555" fontStyle="0" />
        </LexerType>
        <LexerType name="python" desc="Python" ext="py" excluded="no">
            <WordsStyle name="KEYWORDS" styleID="1" fgColor="569CD6" fontStyle="0" />
            <WordsStyle name="PYTHON Error" styleID="32" fgColor="00FF00" fontStyle="0" />
        </LexerType>
    </LexerStyles>
</NotepadPlus>"#;

    /// A folder of this test's own, holding `text` as `stylers.xml`.
    fn scratch(name: &str, text: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "npp-stylers-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("stylers.xml");
        std::fs::write(&path, text).expect("the file");
        path
    }

    #[test]
    fn the_categories_are_the_nine_slots_a_built_in_lexer_paints() {
        assert_eq!(COUNT, style::PREPROCESSOR as usize + 1);
        for at in 0..COUNT as Style {
            let written = name(at).expect("a name for every category");
            assert_eq!(slot(written), Some(at));
        }
        assert_eq!(name(COUNT as Style), None);
        assert_eq!(slot("not a category"), None);
    }

    #[test]
    fn a_table_holds_the_nine_categories_and_the_seven_error_rows() {
        assert_eq!(COUNT, 9);
        assert_eq!(ERROR_COUNT, 7);
        assert_eq!(SLOTS, COUNT + ERROR_COUNT);
        assert_eq!(SLOTS, 16);
        // The seven are the contiguous styles an error list paints, which is
        // what lets the table store them compacted.
        assert_eq!(
            style::ERROR_DIFF_DELETION as usize - style::ERROR_PYTHON as usize + 1,
            ERROR_COUNT
        );
        // Every row holds a style, and the styles are the nine and then the
        // seven in slot order.
        let mut expected: Vec<Style> = (0..COUNT as Style).collect();
        expected.extend(style::ERROR_PYTHON..=style::ERROR_DIFF_DELETION);
        let rows: Vec<Style> = (0..SLOTS).filter_map(style_of).collect();
        assert_eq!(rows, expected);
        for at in 0..SLOTS {
            let style = style_of(at).expect("a style for every row");
            assert_eq!(row(style), Some(at), "row {at}");
        }
        // And a row past the last is no row, as a style with none of its own
        // is no style a table keeps.
        assert_eq!(style_of(SLOTS), None);
        assert_eq!(style_of(usize::MAX), None);
        assert_eq!(row(COUNT as Style), None);
        assert_eq!(row(style::UDL_KEYWORD1), None);
        assert_eq!(row(style::ERROR_DIFF_DELETION + 1), None);
        let mut table = LangStyles::new("errorlist", "ErrorList");
        let bold = Category::default().with_font_style(1);
        assert!(table.set(style::ERROR_GCC, Some(bold)));
        assert!(!table.set(style::UDL_KEYWORD1, Some(Category::default())));
    }

    #[test]
    fn the_seven_error_slots_round_trip_through_their_names() {
        let seven: [(Style, &str); ERROR_COUNT] = [
            (style::ERROR_PYTHON, "PYTHON Error"),
            (style::ERROR_GCC, "GCC Error"),
            (style::ERROR_MS, "MS Error"),
            (style::ERROR_CTAG, "CTAG Error"),
            (style::ERROR_DIFF_CHANGED, "DIFF Changed"),
            (style::ERROR_DIFF_ADDITION, "DIFF Addition"),
            (style::ERROR_DIFF_DELETION, "DIFF Deletion"),
        ];
        for (at, written) in seven {
            assert_eq!(name(at), Some(written));
            assert_eq!(slot(written), Some(at));
            // Hand-typed the way a real file spells it: any case, any padding.
            let padded = format!("  {} ", written.to_ascii_uppercase());
            assert_eq!(slot(&padded), Some(at));
            assert_eq!(style_of(row(at).expect("a row for every error")), Some(at));
        }
        // The seven are the lexer's own names, so a rename there is a red test
        // rather than a row that silently stops being read.
        assert_eq!(
            crate::errorlist::STYLES
                .iter()
                .skip(1)
                .copied()
                .collect::<Vec<_>>(),
            seven.to_vec()
        );
        assert_eq!(name(style::ERROR_DIFF_DELETION + 1), None);
        assert_eq!(slot("no such error class"), None);
        // A row this build writes for an error class is a row it reads back.
        let set = Stylers::parse(ERRORS, "stylers");
        let text = set.render();
        assert!(
            text.contains(r#"<WordsStyle name="GCC Error" styleID="33" fgColor="FF5555""#),
            "{text}"
        );
        assert_eq!(Stylers::parse(&text, "stylers"), set);
    }

    #[test]
    fn an_error_row_colours_its_own_class_and_leaves_the_others_to_the_theme() {
        let set = Stylers::parse(ERRORS, "stylers");
        assert_eq!(
            set.colour("ErrorList", style::ERROR_GCC),
            Some(Rgb8::new(0xFF, 0x55, 0x55))
        );
        // The six classes the table does not name are the theme's, and none of
        // them borrows the row next door.
        let theme = Rgb8::new(0x01, 0x02, 0x03);
        for slot in [
            style::ERROR_PYTHON,
            style::ERROR_MS,
            style::ERROR_CTAG,
            style::ERROR_DIFF_CHANGED,
            style::ERROR_DIFF_ADDITION,
            style::ERROR_DIFF_DELETION,
        ] {
            assert_eq!(set.colour("ErrorList", slot), None, "slot {slot}");
            assert_eq!(set.resolve("ErrorList", slot, theme, theme), theme, "slot {slot}");
        }
        assert_eq!(
            set.resolve("ErrorList", style::ERROR_GCC, theme, theme),
            Rgb8::new(0xFF, 0x55, 0x55)
        );
    }

    #[test]
    fn an_error_row_in_one_languages_table_does_not_colour_another() {
        let set = Stylers::parse(ERRORS, "stylers");
        // Python's table carries a `PYTHON Error` row, so a file that names it
        // is read: the row answers for the language that wrote it.
        assert_eq!(
            set.colour("Python", style::ERROR_PYTHON),
            Some(Rgb8::new(0x00, 0xFF, 0x00))
        );
        // And for nobody else: an error-list line, or a language whose table
        // says nothing, is drawn with the theme's colour.
        let theme = Rgb8::new(0x0A, 0x0B, 0x0C);
        assert_eq!(set.colour("ErrorList", style::ERROR_PYTHON), None);
        assert_eq!(set.resolve("ErrorList", style::ERROR_PYTHON, theme, theme), theme);
        assert_eq!(set.colour("Rust", style::ERROR_PYTHON), None);
        // The row is in the error slot and not on a category of Python's,
        // which is what a collision between the two numberings would do: its
        // keyword is still the colour the file wrote for it.
        assert_eq!(
            set.colour("Python", style::KEYWORD),
            Some(Rgb8::new(0x56, 0x9C, 0xD6))
        );
        assert_eq!(set.colour("Python", style::ERROR_GCC), None);
        assert!(set.category("Python", style::ERROR_MS).is_none());
    }

    #[test]
    fn a_name_is_matched_without_regard_to_case_or_space() {
        assert_eq!(slot("  keyword "), Some(style::KEYWORD));
        assert!(slot("Keyword").is_some());
        assert_eq!(slot("instruction word"), Some(style::KEYWORD));
        assert_eq!(slot("Type Word"), Some(style::TYPE));
    }

    #[test]
    fn notepads_names_reach_our_categories() {
        for (written, expected) in [
            ("DEFAULT", style::DEFAULT),
            ("IDENTIFIER", style::DEFAULT),
            ("INSTRUCTION WORD", style::KEYWORD),
            ("KEYWORDS", style::KEYWORD),
            ("TYPE WORD", style::TYPE),
            ("CHAR", style::STRING),
            ("TRIPLE DOUBLE", style::STRING),
            ("COMMENT LINE", style::COMMENT),
            ("COMMENT DOC KEYWORD", style::COMMENT),
            ("HEX NUMBER", style::NUMBER),
            ("DEFNAME", style::FUNCTION),
            ("OPERATORS", style::OPERATOR),
            ("PREPROC", style::PREPROCESSOR),
        ] {
            assert_eq!(slot(written), Some(expected), "{written}");
        }
    }

    #[test]
    fn a_row_reads_the_family_and_the_size_it_names() {
        let set = Stylers::parse(STYLERS, "stylers");
        let comment = set
            .category("Python", style::COMMENT)
            .expect("the comment row");
        assert_eq!(comment.family.as_deref(), Some("DejaVu Sans Mono"));
        assert_eq!(comment.size, Some(9.0));
        // Beside the row's own colour and its two bits, not instead of them.
        assert_eq!(comment.foreground, Some(Rgb8::new(0x6A, 0x99, 0x55)));
        assert!(comment.italic);
        // A row that says nothing about a face is the document's, which is what
        // an absent attribute means.
        let keyword = set
            .category("Python", style::KEYWORD)
            .expect("the keyword row");
        assert_eq!(keyword.family, None);
        assert_eq!(keyword.size, None);
    }

    #[test]
    fn the_size_is_in_points_and_grows_by_four_thirds_into_pixels() {
        // Notepad++ writes the number its own dialog shows, which is a point
        // size: a point is 1/72 inch and a pixel is 1/96 of one, so twelve
        // points is sixteen pixels. Reading the twelve as pixels would draw
        // every style a quarter small, which is the mistake this pins.
        let set = Stylers::parse(STYLERS, "stylers");
        let comment = set
            .category("Python", style::COMMENT)
            .expect("the comment row");
        assert_eq!(comment.size, Some(9.0), "nine points, as the file says");
        assert_eq!(comment.size_pixels(), Some(12.0), "9 * 4/3");
        let nine = Category::default().with_size(Some(12.0));
        assert_eq!(nine.size_pixels(), Some(16.0));
        // A size that is not whole is kept as written and still converted.
        let half = Category::default().with_size(Some(10.5));
        assert_eq!(half.size, Some(10.5));
        assert_eq!(half.size_pixels(), Some(14.0), "10.5 * 4/3, rounded");
        // And a category that names no size is the document's, in either unit.
        assert_eq!(Category::default().size_pixels(), None);
    }

    #[test]
    fn rendering_writes_the_family_and_the_size_in_notepads_spelling() {
        let set = Stylers::parse(STYLERS, "stylers");
        let text = set.render();
        assert!(
            text.contains(
                r#"<WordsStyle name="COMMENT" styleID="4" fgColor="6A9955" bgColor="101820" fontName="DejaVu Sans Mono" fontSize="9" fontStyle="2" />"#
            ),
            "{text}"
        );
        // A row with neither writes neither attribute, so a file this build
        // saves does not grow two empty ones on every row.
        let plain = r#"<NotepadPlus><LexerStyles>
            <LexerType name="c" desc="C">
                <WordsStyle name="KEYWORD" fgColor="111111" fontStyle="1" />
            </LexerType>
        </LexerStyles></NotepadPlus>"#;
        let rendered = Stylers::parse(plain, "stylers").render();
        assert!(!rendered.contains("fontName"), "{rendered}");
        assert!(!rendered.contains("fontSize"), "{rendered}");
        // A whole size is written as the integer it is, a fraction as itself.
        let whole = Category::default().with_size(Some(10.0));
        assert_eq!(points_text(whole.size.expect("a size")), "10");
        let fraction = Category::default().with_size(Some(9.5));
        assert_eq!(points_text(fraction.size.expect("a size")), "9.5");
    }

    #[test]
    fn a_family_or_a_size_that_names_nothing_is_absent() {
        // Every spelling of "this row has no face of its own": the empty
        // attribute Notepad++ writes, a name of spaces, a size that is not a
        // number, a zero, a negative and a decimal point in the wrong place.
        let silent = r#"<NotepadPlus><LexerStyles>
            <LexerType name="c" desc="C">
                <WordsStyle name="KEYWORD" fontName="" fontSize="" />
                <WordsStyle name="COMMENT" fontName="   " fontSize="abc" />
                <WordsStyle name="STRING" fontSize="0" />
                <WordsStyle name="NUMBER" fontSize="-3" />
                <WordsStyle name="TYPE" fontSize="400" />
            </LexerType>
        </LexerStyles></NotepadPlus>"#;
        let set = Stylers::parse(silent, "stylers");
        for slot in [
            style::KEYWORD,
            style::COMMENT,
            style::STRING,
            style::NUMBER,
            style::TYPE,
        ] {
            let category = set.category("C", slot);
            assert_eq!(
                category.as_ref().and_then(|style| style.family.clone()),
                None,
                "slot {slot} kept a family"
            );
            assert_eq!(
                category.as_ref().and_then(|style| style.size),
                None,
                "slot {slot} kept a size"
            );
        }
        // A family is an XML attribute, so a name carrying an ampersand has to
        // come back as the name it is.
        let named = Category::default().with_family(Some("A & B Mono"));
        assert_eq!(named.family.as_deref(), Some("A & B Mono"));
        let mut set = Stylers::parse(STYLERS, "stylers");
        set.table_mut("C")
            .set(style::KEYWORD, Some(named.clone()));
        let again = Stylers::parse(&set.render(), "stylers");
        assert_eq!(
            again
                .category("C", style::KEYWORD)
                .and_then(|style| style.family),
            Some("A & B Mono".to_string())
        );
    }

    #[test]
    fn the_font_style_bits_are_bold_italic_and_underline() {
        let all = Category::default().with_font_style(7);
        assert!(all.bold && all.italic && all.underline);
        assert_eq!(all.font_style(), 7);
        let italic = Category::default().with_font_style(2);
        assert!(!italic.bold && italic.italic && !italic.underline);
        // A bit this editor has no face for is ignored rather than refused.
        let extra = Category::default().with_font_style(0b1000_0001);
        assert!(extra.bold && !extra.italic && !extra.underline);
        assert_eq!(extra.font_style(), 1);
    }

    #[test]
    fn a_table_reads_the_categories_of_one_language() {
        let set = Stylers::parse(STYLERS, "stylers");
        let python = set.own("python").expect("a Python table");
        assert_eq!(python.label, "Python");
        assert_eq!(
            python.colour(style::KEYWORD),
            Some(Rgb8::new(0x56, 0x9C, 0xD6))
        );
        assert_eq!(python.category(style::KEYWORD).map(|s| s.bold), Some(true));
        assert_eq!(
            python.colour(style::COMMENT),
            Some(Rgb8::new(0x6A, 0x99, 0x55))
        );
        assert_eq!(python.category(style::COMMENT).map(|s| s.italic), Some(true));
        // A name no category covers is dropped, and leaves the slot empty
        // rather than filling it with the next row's colour.
        assert_eq!(python.colour(style::NUMBER), None);
    }

    #[test]
    fn a_language_is_named_by_its_label_its_key_or_notepads_word_for_it() {
        let set = Stylers::parse(STYLERS, "stylers");
        let by_label = set.table("C++");
        let by_key = set.table("cplusplus");
        assert_eq!(by_label.name, "cplusplus");
        assert_eq!(by_label, by_key);
        // The file says `name="cpp"`, which is neither our label nor our key,
        // and both halves of the file agree on the table they mean.
        assert_eq!(
            by_label.colour(style::KEYWORD),
            Some(Rgb8::new(0xC5, 0x86, 0xC0))
        );
        assert_eq!(
            by_label.colour(style::TYPE),
            Some(Rgb8::new(0x4E, 0xC9, 0xB0))
        );
        assert_eq!(
            by_label.colour(style::STRING),
            Some(Rgb8::new(0xCE, 0x91, 0x78))
        );
    }

    #[test]
    fn a_language_named_twice_is_one_table() {
        let twice = r#"<NotepadPlus><LexerStyles>
            <LexerType name="cpp" desc="C++">
                <WordsStyle name="KEYWORD" fgColor="111111" />
            </LexerType>
            <LexerType name="cplusplus" desc="C++">
                <WordsStyle name="COMMENT" fgColor="222222" />
            </LexerType>
        </LexerStyles></NotepadPlus>"#;
        let set = Stylers::parse(twice, "stylers");
        assert_eq!(set.tables.len(), 1, "{:?}", set.tables);
        assert_eq!(
            set.colour("C++", style::KEYWORD),
            Some(Rgb8::new(0x11, 0x11, 0x11))
        );
        assert_eq!(
            set.colour("C++", style::COMMENT),
            Some(Rgb8::new(0x22, 0x22, 0x22))
        );
    }

    #[test]
    fn the_named_default_answers_where_a_language_says_nothing() {
        let set = Stylers::parse(STYLERS, "stylers");
        assert_eq!(set.default.name, DEFAULT_KEY);
        assert_eq!(set.default.label, "Normal Text");
        // Rust has no table of its own, so the default's text colour is what
        // answers -- and its keyword colour is nothing, because the default
        // names no keyword.
        assert_eq!(
            set.colour("Rust", style::DEFAULT),
            Some(Rgb8::new(0xC0, 0xC0, 0xC0))
        );
        assert_eq!(set.colour("Rust", style::KEYWORD), None);
        // A language with a table of its own still borrows the categories it
        // leaves out, and never the ones it sets.
        assert_eq!(
            set.colour("C++", style::DEFAULT),
            Some(Rgb8::new(0xC0, 0xC0, 0xC0))
        );
        // The default is not one of the languages.
        assert!(set.tables.iter().all(|table| table.name != DEFAULT_KEY));
    }

    #[test]
    fn a_category_the_file_leaves_out_is_absent_rather_than_black() {
        let set = Stylers::parse(STYLERS, "stylers");
        assert_eq!(set.category("Python", style::OPERATOR), None);
        assert_eq!(set.colour("Python", style::OPERATOR), None);
        // And a row that says nothing sets nothing, which is how a cleared row
        // stays cleared instead of coming back as the file's foreground.
        let silent = r#"<NotepadPlus><LexerStyles>
            <LexerType name="c" desc="C">
                <WordsStyle name="KEYWORD" fontStyle="0" />
            </LexerType>
        </LexerStyles></NotepadPlus>"#;
        let set = Stylers::parse(silent, "stylers");
        assert_eq!(set.colour("C", style::KEYWORD), None);
    }

    #[test]
    fn a_colour_the_page_cannot_show_is_the_theme_s() {
        // A file written for Notepad++'s light page: near-black plain text and
        // a green comment. On a dark page the first is the paper's own
        // brightness and must not be drawn -- the theme's ink stands -- while
        // the second is dim but readable and is kept.
        let file = r#"<NotepadPlus>
            <LexerStyles>
                <LexerType name="normal" desc="Normal Text">
                    <WordsStyle name="DEFAULT" styleID="0" fgColor="1F1F1F" />
                    <WordsStyle name="COMMENT" styleID="1" fgColor="008000" />
                </LexerType>
            </LexerStyles>
        </NotepadPlus>"#;
        let set = Stylers::parse(file, "stylers");
        let page = Rgb8::new(0x01, 0x16, 0x27);
        let ink = Rgb8::new(0xD6, 0xDE, 0xEB);
        // Markdown has no table of its own, so the named default answers.
        assert_eq!(set.resolve("Markdown", style::DEFAULT, ink, page), ink);
        assert_eq!(
            set.resolve("Markdown", style::COMMENT, Rgb8::new(0x63, 0x77, 0x77), page),
            Rgb8::new(0x00, 0x80, 0x00)
        );
        // The same row on the page it was written for is drawn as written.
        let light = Rgb8::new(0xFF, 0xFF, 0xFF);
        assert_eq!(
            set.resolve("Markdown", style::DEFAULT, Rgb8::new(0x1F, 0x1F, 0x1F), light),
            Rgb8::new(0x1F, 0x1F, 0x1F)
        );
    }

    #[test]
    fn a_row_as_bright_as_the_page_is_refused_in_both_directions() {
        // A light page with a white row is the same mistake the other way
        // round, and the rule is a distance rather than a direction.
        let file = r#"<NotepadPlus>
            <LexerStyles>
                <LexerType name="normal" desc="Normal Text">
                    <WordsStyle name="DEFAULT" styleID="0" fgColor="F8F8F8" />
                </LexerType>
            </LexerStyles>
        </NotepadPlus>"#;
        let set = Stylers::parse(file, "stylers");
        let page = Rgb8::new(0xFC, 0xFC, 0xFC);
        let ink = Rgb8::new(0x1F, 0x1F, 0x1F);
        assert_eq!(set.resolve("Markdown", style::DEFAULT, ink, page), ink);
    }

    /// A file the shape Notepad++ writes: a page in the chrome, and a
    /// `bgColor` on the plain-text row saying the same.
    const LIGHT_FILE: &str = r#"<NotepadPlus>
        <GlobalStyles>
            <WidgetStyle name="GlobalStyles" fgColor="1F1F1F" bgColor="FCFCFC" />
        </GlobalStyles>
        <LexerStyles>
            <LexerType name="normal" desc="Normal Text" excluded="no">
                <WordsStyle name="DEFAULT" styleID="0" fgColor="1F1F1F" bgColor="FFFFFF" />
                <WordsStyle name="COMMENT" styleID="1" fgColor="008000" bgColor="FFFFFF" />
            </LexerType>
        </LexerStyles>
    </NotepadPlus>"#;

    #[test]
    fn a_light_files_plain_text_is_the_themes_ink_at_the_strength_it_asked_for() {
        // The row that made a document unreadable: near-black text written for
        // white paper. It is neither refused nor drawn as near-black on a dark
        // page -- it is the theme's own ink, because a grey row is saying
        // "plain text, this strongly" and the theme knows what plain text is.
        let set = Stylers::parse(LIGHT_FILE, "stylers");
        let page = Rgb8::new(0x01, 0x16, 0x27);
        let ink = Rgb8::new(0xD6, 0xDE, 0xEB);
        let drawn = set.resolve("Markdown", style::DEFAULT, ink, page);
        assert!(!close(drawn, page), "{drawn:?} on {page:?}");
        // Near the ink rather than a neutral grey: the page stays one colour.
        for (drawn, ink) in [(drawn.r, ink.r), (drawn.g, ink.g), (drawn.b, ink.b)] {
            assert!(
                drawn.abs_diff(ink) <= 8,
                "{drawn} is not the {ink} the theme draws plain text in"
            );
        }
    }

    #[test]
    fn a_light_files_hue_keeps_the_contrast_it_was_drawn_at() {
        // A comment that was dim on white paper stays dim on a dark one: the
        // ratio the file drew at is the ratio it is given, so the file's own
        // hierarchy survives the move rather than being flattened.
        let set = Stylers::parse(LIGHT_FILE, "stylers");
        let page = Rgb8::new(0x01, 0x16, 0x27);
        let ink = Rgb8::new(0x63, 0x77, 0x77);
        let drawn = set.resolve("Markdown", style::COMMENT, ink, page);
        let drew = contrast(Rgb8::new(0x00, 0x80, 0x00), Rgb8::new(0xFF, 0xFF, 0xFF));
        assert!(!close(drawn, page), "{drawn:?} on {page:?}");
        assert!(
            (contrast(drawn, page) - drew).abs() < 0.4,
            "{drawn:?} is {}:1 where the file drew {drew}:1",
            contrast(drawn, page)
        );
        // And it is still green: the walk towards white gives up saturation
        // slowly rather than replacing the hue with the theme's.
        assert!(drawn.g > drawn.r && drawn.g > drawn.b, "{drawn:?}");
    }

    #[test]
    fn a_dark_files_hue_is_darkened_for_a_light_page() {
        // The other direction, which a hand-edited dark table on a light theme
        // gets wrong: a pale blue that is the paper's own brightness.
        let file = r#"<NotepadPlus>
            <GlobalStyles>
                <WidgetStyle name="GlobalStyles" fgColor="C0C0C0" bgColor="101820" />
            </GlobalStyles>
            <LexerStyles>
                <LexerType name="c" desc="C">
                    <WordsStyle name="KEYWORD" fgColor="569CD6" bgColor="101820" />
                </LexerType>
            </LexerStyles>
        </NotepadPlus>"#;
        let set = Stylers::parse(file, "stylers");
        let page = Rgb8::new(0xFC, 0xFC, 0xFC);
        let ink = Rgb8::new(0x1F, 0x1F, 0x1F);
        let drawn = set.resolve("C", style::KEYWORD, ink, page);
        let written = Rgb8::new(0x56, 0x9C, 0xD6);
        assert!(!close(drawn, page), "{drawn:?} on {page:?}");
        assert!(drawn.b > drawn.r, "{drawn:?} is no longer blue");
        assert!(drawn.luminance() < written.luminance(), "{drawn:?}");
        let drew = contrast(written, Rgb8::new(0x10, 0x18, 0x20));
        assert!(
            (contrast(drawn, page) - drew).abs() < 0.4,
            "{drawn:?} is {}:1 where the file drew {drew}:1",
            contrast(drawn, page)
        );
    }

    #[test]
    fn a_file_written_for_this_page_is_drawn_exactly_as_written() {
        // The property that keeps the fit from being a filter: a set whose page
        // is the theme's own comes back byte for byte, so no colour drifts when
        // it has no reason to.
        let set = Stylers::parse(STYLERS, "stylers");
        let page = Rgb8::new(0x10, 0x18, 0x20);
        let ink = Rgb8::new(0xD6, 0xDE, 0xEB);
        let mut checked = 0;
        for table in std::iter::once(&set.default).chain(&set.tables) {
            for (slot, category) in table.named() {
                let Some(written) = category.colour() else {
                    continue;
                };
                let drawn = set.resolve(&table.name, slot, ink, page);
                assert_eq!(drawn, written, "{} row {slot}", table.name);
                checked += 1;
            }
        }
        assert!(checked > 8, "only {checked} rows were checked");
    }

    #[test]
    fn the_page_a_file_was_written_against_is_read_from_three_places() {
        let set = Stylers::parse(STYLERS, "stylers");
        assert_eq!(set.page(), Some(Rgb8::new(0x10, 0x18, 0x20)), "GlobalStyles");
        // Notepad++'s older name for the same row.
        let older = r#"<NotepadPlus><GlobalStyles>
            <WidgetStyle name="Default Style" bgColor="FCFCFC" />
        </GlobalStyles></NotepadPlus>"#;
        assert_eq!(
            Stylers::parse(older, "stylers").page(),
            Some(Rgb8::new(0xFC, 0xFC, 0xFC))
        );
        // And a file whose chrome says nothing, whose rows carry the page.
        let rows = r#"<NotepadPlus><LexerStyles>
            <LexerType name="normal" desc="Normal Text">
                <WordsStyle name="DEFAULT" fgColor="1F1F1F" bgColor="FFFFFF" />
            </LexerType>
        </LexerStyles></NotepadPlus>"#;
        assert_eq!(
            Stylers::parse(rows, "stylers").page(),
            Some(Rgb8::new(0xFF, 0xFF, 0xFF))
        );
        // A hand-written set names no page at all, which is what makes the
        // older rule the safe one for it.
        let hand = r#"<NotepadPlus><LexerStyles>
            <LexerType name="c" desc="C">
                <WordsStyle name="KEYWORD" fgColor="FF00AA" />
            </LexerType>
        </LexerStyles></NotepadPlus>"#;
        assert_eq!(Stylers::parse(hand, "stylers").page(), None);
    }

    #[test]
    fn the_theme_is_the_last_word_where_no_table_speaks() {
        let set = Stylers::parse(STYLERS, "stylers");
        let theme = Rgb8::new(0x01, 0x02, 0x03);
        // Python names its keyword, so the table wins.
        assert_eq!(
            set.resolve("Python", style::KEYWORD, theme, theme),
            Rgb8::new(0x56, 0x9C, 0xD6)
        );
        // Python names no operator, and neither does the default, so the
        // theme's colour is what a document is drawn in.
        assert_eq!(set.resolve("Python", style::OPERATOR, theme, theme), theme);
        // Rust has no table at all, so the default's text colour answers.
        assert_eq!(
            set.resolve("Rust", style::DEFAULT, theme, theme),
            Rgb8::new(0xC0, 0xC0, 0xC0)
        );
    }

    #[test]
    fn a_colour_that_is_not_six_hex_digits_is_left_out() {
        let bad = r#"<NotepadPlus><LexerStyles>
            <LexerType name="c" desc="C">
                <WordsStyle name="KEYWORD" fgColor="FFF" bgColor="00FF00" />
            </LexerType>
        </LexerStyles></NotepadPlus>"#;
        let set = Stylers::parse(bad, "stylers");
        let keyword = set.category("C", style::KEYWORD).expect("a row");
        assert_eq!(keyword.foreground, None);
        assert_eq!(keyword.background, Some(Rgb8::new(0, 0xFF, 0)));
    }

    #[test]
    fn the_widget_styles_are_kept_as_read() {
        let set = Stylers::parse(STYLERS, "stylers");
        assert_eq!(set.widgets.len(), 2);
        assert_eq!(set.widgets[0].name, "GlobalStyles");
        assert_eq!(
            set.widgets[0].foreground,
            Some(Rgb8::new(0xC0, 0xC0, 0xC0))
        );
        assert_eq!(
            set.widgets[0].background,
            Some(Rgb8::new(0x10, 0x18, 0x20))
        );
        assert_eq!(set.widgets[1].name, "Current line background colour");
        assert_eq!(set.widgets[1].foreground, None);
        assert_eq!(
            set.widgets[1].background,
            Some(Rgb8::new(0x1A, 0x24, 0x30))
        );
    }

    #[test]
    fn a_file_read_and_written_back_gives_the_same_model() {
        let sample = Stylers::parse(STYLERS, "stylers");
        assert_eq!(
            Stylers::parse(&sample.render(), "stylers"),
            sample,
            "the sample"
        );
        let empty = Stylers::new("stylers");
        assert_eq!(Stylers::parse(&empty.render(), "stylers"), empty, "an empty set");
    }

    #[test]
    fn a_file_saved_and_read_gives_the_same_model() {
        let set = Stylers::parse(STYLERS, "stylers");
        let path = scratch("roundtrip", &set.render());
        let again = Stylers::read(&path).expect("the file");
        assert_eq!(again, set);
        // The name comes from the file's own name.
        assert_eq!(again.name, "stylers");
    }

    #[test]
    fn a_file_that_is_not_a_stylers_file_reads_as_an_empty_set() {
        for text in [
            "",
            "not xml at all",
            "<NotepadPlus><LexerStyles></LexerStyles></NotepadPlus>",
        ] {
            let set = Stylers::parse(text, "stylers");
            assert_eq!(set.name, "stylers");
            assert!(set.tables.is_empty(), "{text}");
            assert!(set.default.is_empty(), "{text}");
        }
    }

    #[test]
    fn reading_a_file_that_is_not_there_says_so() {
        let missing = std::env::temp_dir().join("npp-stylers-no-such-file.xml");
        let error = Stylers::read(&missing).expect_err("no such file");
        assert!(error.starts_with("Cannot read "), "{error}");
        assert!(error.contains("no-such-file"), "{error}");
    }

    #[test]
    fn a_language_the_file_never_named_can_be_given_a_table() {
        let mut set = Stylers::parse(STYLERS, "stylers");
        assert!(set.own("Rust").is_none());
        let colour = Rgb8::new(0xDE, 0xA5, 0x84);
        set.table_mut("Rust")
            .set(style::KEYWORD, Some(Category::new(Some(colour), None)));
        assert_eq!(set.colour("Rust", style::KEYWORD), Some(colour));
        // Filed under the key, and labelled the way the menu spells it.
        let rust = set.own("rust").expect("a Rust table");
        assert_eq!(rust.label, "Rust");
        // Clearing a row clears it.
        set.table_mut("Rust").set(style::KEYWORD, None);
        assert_eq!(set.colour("Rust", style::KEYWORD), None);
    }

    #[test]
    fn the_default_is_the_table_a_language_called_normal_edits() {
        let mut set = Stylers::new("stylers");
        let colour = Rgb8::new(0x12, 0x34, 0x56);
        set.table_mut("normal")
            .set(style::COMMENT, Some(Category::new(Some(colour), None)));
        assert_eq!(set.default.colour(style::COMMENT), Some(colour));
        assert!(set.tables.is_empty(), "the default is not a language");
        // `Normal Text` is the label the file gives it, and it is the same
        // table.
        set.table_mut("Normal Text")
            .set(style::STRING, Some(Category::new(Some(colour), None)));
        assert_eq!(set.default.colour(style::STRING), Some(colour));
    }

    #[test]
    fn a_rendered_table_writes_the_slot_each_category_belongs_to() {
        let set = Stylers::parse(STYLERS, "stylers");
        let text = set.render();
        assert!(
            text.contains(r#"<WordsStyle name="KEYWORD" styleID="1" fgColor="C586C0""#),
            "{text}"
        );
        assert!(text.contains("<LexerType name=\"normal\" desc=\"Normal Text\""), "{text}");
        // The attributes are written as the bit mask they came from.
        let python = Stylers::parse(&text, "stylers");
        assert_eq!(
            python
                .category("Python", style::COMMENT)
                .map(|category| category.font_style()),
            Some(2)
        );
    }

    #[test]
    fn every_notepad_lexer_name_points_at_a_language_this_editor_has() {
        for (theirs, ours) in NOTEPAD_KEYS {
            assert!(
                lang::by_key(ours).is_some(),
                "{theirs} points at {ours}, which is no language"
            );
        }
    }

    #[test]
    fn a_name_nothing_knows_is_kept_as_written_in_lowercase() {
        assert_eq!(key_for("SomeFutureLanguage", ""), "somefuturelanguage");
        // A language's own label wins over the lexer name Notepad++ uses.
        assert_eq!(key_for("cpp", "C++"), "cplusplus");
        assert_eq!(key_for("c", "C"), "c");
        // A user-defined language is not in the built-in table and is filed
        // under its own name.
        assert_eq!(key_for("My Language", "My Language"), "my language");
    }
}
