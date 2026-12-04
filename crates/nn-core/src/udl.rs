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

//! User-defined languages: Notepad++'s `userDefineLang.xml`.
//!
//! A user-defined language is a lexer described by data rather than by code.
//! Notepad++ ships a dialog that writes one, and the file it writes is the
//! format this module reads: a name, a list of extensions, up to two line
//! comments, up to two block comments, up to eight delimiter pairs, a set of
//! operator characters, eight keyword groups, what a number may look like, and a
//! colour per role.
//!
//! The point of reading it is that a user who has spent an afternoon defining a
//! language for their log format should not have to define it again. The point
//! of writing it is that the definition survives a reinstall.
//!
//! The folding keywords and the nesting mask are read. [`Folding`] holds the
//! three sets -- code 1, code 2 and comment -- each in three lists, and
//! [`crate::fold::UdlFolder`] is the folder driven by them. [`nesting`] holds
//! the bits of a `WordsStyle`'s `nesting` attribute, which say what may keep its
//! own colour inside a comment or a delimiter pair; [`UdlLexer`] honours them
//! inside a span.
//!
//! What is still not implemented: a nested span that runs past the end of a line
//! stops there. A line's state byte names one construct, so the outer one is
//! what the next line resumes; the nested span's colour is not carried over the
//! line break. The section of this module on [`UdlLexer`] says so at the code.
//!
//! A multi-part keyword is recognised while its parts stand on one line. The
//! reference goes further and lets them be split by a line break, which this
//! lexer cannot see: it is handed one line at a time and hands back one state
//! byte, and "half of a phrase" is not a thing that byte can say without a table
//! of pending phrases whose numbering would have to survive a change to the
//! definition. The definition's own quoting is kept, so a file written by
//! Notepad++ survives a round trip anyway.

use std::collections::HashMap;
use std::path::Path;

use crate::document::Style;
use crate::lexer::{style, LexState, Lexer};
use crate::xml::{attribute, elements, unescape, Element};

/// A colour as a Notepad++ style writes it: six hex digits, `RRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb8 {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Reads `RRGGBB`, ignoring case.
    ///
    /// Exactly six digits: Notepad++ writes no `#` and no alpha, and accepting
    /// a short form would mean guessing which end was truncated.
    pub fn from_hex(text: &str) -> Option<Rgb8> {
        let text = text.trim();
        if text.len() != 6 || !text.is_ascii() {
            return None;
        }
        let byte = |at: usize| u8::from_str_radix(&text[at..at + 2], 16).ok();
        Some(Rgb8 {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
        })
    }

    /// Perceived brightness, 0 for black and 255 for white.
    ///
    /// The Rec. 601 weights rather than a plain average, because the eye is far
    /// more sensitive to green than to blue: an average calls a saturated blue
    /// as bright as a yellow, and the whole point of this number is deciding
    /// whether a colour is readable on a background.
    pub fn luminance(self) -> u16 {
        // The weights are three digits, so the sum reaches 255_000 and needs
        // more room than the result does.
        let weighted =
            299 * self.r as u32 + 587 * self.g as u32 + 114 * self.b as u32;
        (weighted / 1000) as u16
    }
}

/// The style slots a user-defined language can colour.
///
/// These index [`Udl::colours`], not the editor's style space. The mapping from
/// a slot to a style index happens in the lexer, because a language with three
/// keyword groups should colour them with the first three keyword styles rather
/// than with whichever three the file happened to name.
pub mod slot {
    /// Ordinary text.
    pub const DEFAULT: usize = 0;
    /// Block comments.
    pub const COMMENT: usize = 1;
    /// Line comments.
    pub const LINE_COMMENT: usize = 2;
    /// Numeric literals.
    pub const NUMBER: usize = 3;
    /// The first of the eight keyword groups.
    pub const KEYWORD1: usize = 4;
    /// Operators and punctuation.
    pub const OPERATOR: usize = 12;
    /// The first of the eight delimiter pairs.
    pub const DELIMITER1: usize = 13;
    /// One past the last slot.
    pub const COUNT: usize = 21;
}

/// The bits of a `WordsStyle`'s `nesting` attribute.
///
/// A style says what may keep its own colour inside its span: the attribute is
/// the sum of a bit per style that nests, and the values are Notepad++'s own
/// (`SCE_USER_MASK_NESTING_*` in its `LexUser`): a delimiter pair is one bit in
/// slot order, then the two comment styles, then the eight keyword groups, then
/// -- after the folding and operator bits, which are kept and not acted on --
/// the numbers.
///
/// Only the four groups this lexer can paint inside a span are named: a
/// delimiter, a comment, a keyword group and a number. A bit that is set for a
/// category outside those is read and written back, and changes nothing, since
/// a category the lexer never paints inside a span has nothing to keep.
pub mod nesting {
    /// Delimiter pair 1. Pair `n` is one bit further on, up to pair 8.
    pub const DELIMITER1: u32 = 0x01;
    /// A comment that spans lines.
    pub const COMMENT: u32 = 0x100;
    /// A comment that runs to the end of the line.
    pub const COMMENT_LINE: u32 = 0x200;
    /// Keyword group 1. Group `n` is one bit further on, up to group 8.
    pub const KEYWORD1: u32 = 0x400;
    /// Numbers.
    pub const NUMBERS: u32 = 0x400_0000;

    /// The bit for delimiter `pair`, counted from zero.
    pub const fn delimiter(pair: usize) -> u32 {
        DELIMITER1 << if pair > 7 { 7 } else { pair }
    }

    /// The bit for keyword group `group`, counted from zero.
    pub const fn keyword(group: usize) -> u32 {
        KEYWORD1 << if group > 7 { 7 } else { group }
    }
}

/// One of the eight delimiter pairs a language can open.
///
/// A pair is written in three slots -- opening, escape and closing marker --
/// and a slot can hold more than one marker, so each side is a list rather than
/// a string. The shipped Markdown language closes its second pair with
/// `05((EOL `))`, a close list of the three line endings and a backtick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Delimiter {
    /// Which of the eight pairs this is, counted from zero.
    ///
    /// Kept because a language that defines only its third pair colours that
    /// pair with the third `DELIMITERS` style, not the first: Notepad++ numbers
    /// the styles by slot, not by order of definition.
    pub pair: usize,
    /// Every string that opens the span.
    pub opens: Vec<String>,
    /// Every string that escapes the character after it inside the span.
    pub escapes: Vec<String>,
    /// Every string that closes it. An empty list runs to the end of the line.
    pub closes: Vec<String>,
}

/// Where a language lets a line comment start, its `forcePureLC` property.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LineCommentAt {
    /// Anywhere a marker appears.
    #[default]
    Anywhere,
    /// Only at the start of a line.
    Start,
    /// Only at the start of a line or after whitespace.
    AfterSpace,
}

impl LineCommentAt {
    /// The number Notepad++ writes in the `<Global>` element.
    fn code(self) -> u8 {
        match self {
            LineCommentAt::Anywhere => 0,
            LineCommentAt::Start => 1,
            LineCommentAt::AfterSpace => 2,
        }
    }

    /// The property a number in the file names.
    fn from_code(code: u8) -> Self {
        match code {
            1 => LineCommentAt::Start,
            2 => LineCommentAt::AfterSpace,
            _ => LineCommentAt::Anywhere,
        }
    }
}

/// The three markers of a line comment.
///
/// Not one string but three: what opens the comment, what carries it onto the
/// next line and what ends it before the line ends. A shell script's comment is
/// `#`, a backslash and nothing; a Markdown language built on the model closes
/// its comment at a line ending and has no continuation at all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineComment {
    /// Every string that starts a comment.
    pub opens: Vec<String>,
    /// Every string that, at the end of a line, makes the next line part of the
    /// same comment.
    pub continues: Vec<String>,
    /// Every string that ends the comment before the line does.
    pub closes: Vec<String>,
}

/// What a definition says a number may look like.
///
/// Seven lists, each a set of short strings rather than characters, because a
/// prefix is `0x` as often as it is `B`. The reference's names are kept:
/// `prefix1` carries digits only, `prefix2` carries [`Self::extras1`] as well,
/// `suffix1` carries [`Self::extras2`], `suffix2` carries digits only, and
/// [`Self::range`] is what may stand between the two halves of a range.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Numbers {
    /// Prefixes with digits after them: `B1011`.
    pub prefix1: Vec<String>,
    /// Prefixes with digits or [`Self::extras1`] after them: `0x1F`.
    pub prefix2: Vec<String>,
    /// Characters that may follow a [`Self::prefix2`]: the hex letters.
    pub extras1: Vec<String>,
    /// Characters that may stand before a [`Self::suffix1`].
    pub extras2: Vec<String>,
    /// Suffixes whose body may carry [`Self::extras2`]: `1F'H`.
    pub suffix1: Vec<String>,
    /// Suffixes after digits only: `1011B`, `100€`.
    pub suffix2: Vec<String>,
    /// What may stand between the two numbers of a range: `100-200`.
    pub range: Vec<String>,
    /// Which character a fraction is written with.
    pub separator: Decimal,
}

/// Which character separates a number from its fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Decimal {
    /// `1.5`, which is what a definition written without the attribute means.
    #[default]
    Dot,
    /// `1,5`.
    Comma,
    /// Either, in the same file.
    Both,
}

impl Decimal {
    /// Whether `ch` may be the separator.
    pub fn accepts(self, ch: char) -> bool {
        match self {
            Decimal::Dot => ch == '.',
            Decimal::Comma => ch == ',',
            Decimal::Both => ch == '.' || ch == ',',
        }
    }

    /// The code Notepad++ writes in `<Global decimalSeparator="...">`.
    pub fn code(self) -> u8 {
        match self {
            Decimal::Dot => 0,
            Decimal::Comma => 1,
            Decimal::Both => 2,
        }
    }

    /// The separator a code names, or `None` when it names none of the three.
    pub fn from_code(code: &str) -> Option<Decimal> {
        match code.trim() {
            "0" => Some(Decimal::Dot),
            "1" => Some(Decimal::Comma),
            "2" => Some(Decimal::Both),
            _ => None,
        }
    }
}

/// One keyword of a group: one word, or a phrase of several.
///
/// Notepad++ writes a phrase in quotes -- `"else if"` -- and the parts may then
/// be separated by any run of whitespace. Single quotes do the same and add that
/// the parts may not be split by a line break, which is the whole difference
/// between the two spellings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyword {
    /// The parts in order. One part for an ordinary keyword.
    pub parts: Vec<String>,
    /// Whether a line break may stand between the parts.
    pub across_lines: bool,
}

impl Keyword {
    /// An ordinary one-word keyword.
    pub fn word(text: impl Into<String>) -> Self {
        Keyword {
            parts: vec![text.into()],
            across_lines: false,
        }
    }

    /// The keyword as a definition writes it.
    ///
    /// A phrase is quoted, because an unquoted one would read back as two
    /// keywords; a single word is quoted only when it was quoted to begin with.
    pub fn definition(&self) -> String {
        let text = self.parts.join(" ");
        match (self.parts.len(), self.across_lines) {
            (1, false) => text,
            (_, true) => format!("\"{text}\""),
            _ => format!("'{text}'"),
        }
    }
}

/// One folding set: the words that open a block, the ones that close it and open
/// the next in its place, and the ones that close it.
///
/// Notepad++ 2.1 replaced the single `Folder+`/`Folder-` pair of 1.0 with three
/// of these -- two in code and one in a comment -- and each of them has a middle,
/// which is what an `else` is: the end of one block and the start of the next at
/// the same level. Every side is a list of [`Keyword`], so `"end if"` and
/// `'end if'` are one folding word of two parts, as they are for a keyword group.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldWords {
    /// The words that start a block.
    pub open: Vec<Keyword>,
    /// The words that end a block and start the next at the same level.
    pub middle: Vec<Keyword>,
    /// The words that end a block.
    pub close: Vec<Keyword>,
}

impl FoldWords {
    /// Whether the definition names no word at all in this set.
    pub fn is_empty(&self) -> bool {
        self.open.is_empty() && self.middle.is_empty() && self.close.is_empty()
    }

    /// One of the three sides.
    pub fn side(&self, side: FoldSide) -> &[Keyword] {
        match side {
            FoldSide::Open => &self.open,
            FoldSide::Middle => &self.middle,
            FoldSide::Close => &self.close,
        }
    }

    /// One of the three sides, to be written.
    pub fn side_mut(&mut self, side: FoldSide) -> &mut Vec<Keyword> {
        match side {
            FoldSide::Open => &mut self.open,
            FoldSide::Middle => &mut self.middle,
            FoldSide::Close => &mut self.close,
        }
    }
}

/// The three folding sets of a language, and the two switches that go with them.
///
/// Code 1 is the reference's *forward* search and code 2 its *backward* one: a
/// code 1 word is found wherever it stands, even glued to the character before or
/// after it (`{` right after a `)`), while a code 2 word has to stand with space
/// on both sides. The comment set is read only inside a comment, and its words
/// take the backward rule too. [`crate::fold::UdlFolder`] is the folder that
/// reads this.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folding {
    /// The set read anywhere in the code.
    pub code1: FoldWords,
    /// The set read only where whitespace stands on both sides of it.
    pub code2: FoldWords,
    /// The set read only inside a comment.
    pub comment: FoldWords,
}

impl Folding {
    /// Whether the definition names no folding word anywhere.
    pub fn is_empty(&self) -> bool {
        self.code1.is_empty() && self.code2.is_empty() && self.comment.is_empty()
    }

    /// One of the three sets.
    pub fn words(&self, set: FoldSet) -> &FoldWords {
        match set {
            FoldSet::Code1 => &self.code1,
            FoldSet::Code2 => &self.code2,
            FoldSet::Comment => &self.comment,
        }
    }

    /// One of the three sets, to be written.
    pub fn words_mut(&mut self, set: FoldSet) -> &mut FoldWords {
        match set {
            FoldSet::Code1 => &mut self.code1,
            FoldSet::Code2 => &mut self.code2,
            FoldSet::Comment => &mut self.comment,
        }
    }
}

/// Which of a language's three folding sets a list belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldSet {
    /// Read anywhere in the code, glued to its neighbours if it sits so.
    Code1,
    /// Read in the code only where whitespace stands on both sides.
    Code2,
    /// Read only inside a comment.
    Comment,
}

/// Which side of a block one folding word stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldSide {
    /// Starts a block.
    Open,
    /// Ends one block and starts the next at the same level.
    Middle,
    /// Ends a block.
    Close,
}

/// The set and side a `Keywords` list names, if it names a folding one.
///
/// Notepad++ writes nine lists: `Folders in code1, open`, `..., middle`,
/// `..., close`, then the same for `code2`, then for `comment`. A file from
/// version 1 carries the older single pair instead -- `Folder+` and `Folder-` --
/// and that pair is code 1's open and close, which is where the reference's
/// mapping puts it.
fn fold_list(name: &str) -> Option<(FoldSet, FoldSide)> {
    let name = name.trim().to_ascii_lowercase();
    match name.as_str() {
        "folder+" => return Some((FoldSet::Code1, FoldSide::Open)),
        "folder-" => return Some((FoldSet::Code1, FoldSide::Close)),
        _ => {}
    }
    let (set, side) = name.strip_prefix("folders in ")?.split_once(',')?;
    let set = match set.trim() {
        "code1" => FoldSet::Code1,
        "code2" => FoldSet::Code2,
        "comment" => FoldSet::Comment,
        _ => return None,
    };
    let side = match side.trim() {
        "open" => FoldSide::Open,
        "middle" => FoldSide::Middle,
        "close" => FoldSide::Close,
        _ => return None,
    };
    Some((set, side))
}

/// A language defined by data.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Udl {
    /// The name shown in the Language menu.
    pub name: String,
    /// The file extensions it claims, lowercased and without the dot.
    pub extensions: Vec<String>,
    /// Whether keywords are matched case-sensitively.
    pub case_sensitive: bool,
    /// The comment that runs to the end of a line, when the file defines one.
    pub line_comment: Option<LineComment>,
    /// Where that comment may start.
    pub line_comment_at: LineCommentAt,
    /// The open and close markers of a comment that spans lines.
    pub block_comment: Option<(String, String)>,
    /// Up to eight pairs that mark a string-like span.
    pub delimiters: Vec<Delimiter>,
    /// The characters drawn as punctuation.
    pub operators: Vec<char>,
    /// The eight keyword groups.
    pub keywords: [Vec<Keyword>; 8],
    /// For each group, whether its words match the start of a longer word
    /// rather than the whole of a word.
    pub keyword_prefix: [bool; 8],
    /// What a number looks like in this language.
    pub numbers: Numbers,
    /// The folding sets, and which side of the line each word is read from.
    pub folding: Folding,
    /// The `allowFoldOfComments` switch: whether a comment that spans lines is a
    /// foldable block of its own.
    pub fold_comments: bool,
    /// The `foldCompact` switch: whether the blank lines just above a block's
    /// closing word are folded with the block.
    pub fold_compact: bool,
    /// One colour per [`slot`], `None` where the file named none.
    pub colours: [Option<Rgb8>; slot::COUNT],
    /// What each slot's style lets keep its own colour inside it, as the sum of
    /// [`nesting`] bits. Zero is the ordinary answer: the span is one colour from
    /// its opening marker to its closing one.
    pub nesting: [u32; slot::COUNT],
}

impl Udl {
    /// Every `<UserLang>` in `text`, in file order.
    pub fn parse(text: &str) -> Vec<Udl> {
        elements(text, "UserLang")
            .iter()
            .map(Udl::parse_one)
            .collect()
    }

    /// One `<UserLang>` element.
    fn parse_one(element: &Element) -> Udl {
        let mut udl = Udl {
            name: attribute(element, "name").unwrap_or("").to_string(),
            extensions: attribute(element, "ext")
                .map(|ext| {
                    ext.split_whitespace()
                        .map(|one| one.trim_start_matches('.').to_ascii_lowercase())
                        .filter(|one| !one.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            // Notepad++'s own default is to respect case, and a language that
            // wants otherwise says so.
            case_sensitive: true,
            // A definition that says nothing about blank lines folds them with
            // the block above, which is what a walk that only counts depth does
            // whether it is asked or not.
            fold_compact: true,
            ..Udl::default()
        };

        for global in elements(element.body, "Global") {
            if let Some(ignored) = attribute(&global, "caseIgnored") {
                udl.case_sensitive = !ignored.eq_ignore_ascii_case("yes");
            }
            if let Some(code) = attribute(&global, "forcePureLC").and_then(|code| code.parse().ok())
            {
                udl.line_comment_at = LineCommentAt::from_code(code);
            }
            if let Some(separator) =
                attribute(&global, "decimalSeparator").and_then(Decimal::from_code)
            {
                udl.numbers.separator = separator;
            }
            if let Some(word) = attribute(&global, "allowFoldOfComments") {
                udl.fold_comments = word.eq_ignore_ascii_case("yes");
            }
            if let Some(word) = attribute(&global, "foldCompact") {
                udl.fold_compact = word.eq_ignore_ascii_case("yes");
            }
        }

        // A 2.0 file names its groups `Keywords1`..`Keywords8`, an older one
        // `words1`..`words4`. Both spellings are read whichever version the
        // element claims, because a file that carries one does not carry the
        // other and a name that is absent reads as "no".
        for prefix in elements(element.body, "Prefix") {
            for (group, yes) in udl.keyword_prefix.iter_mut().enumerate() {
                let modern = attribute(&prefix, &format!("Keywords{}", group + 1));
                let old = attribute(&prefix, &format!("words{}", group + 1));
                if let Some(word) = modern.or(old) {
                    *yes = word.eq_ignore_ascii_case("yes");
                }
            }
        }

        for list in elements(element.body, "Keywords") {
            let Some(name) = attribute(&list, "name") else {
                continue;
            };
            let body = unescape(list.body);
            match name {
                "Comments" => udl.read_comments(&body),
                "Operators" | "Operators1" | "Operators2" => {
                    udl.read_operators(&body);
                }
                "Delimiters" => udl.read_delimiters(&body),
                _ => {
                    if let Some(rest) = name.strip_prefix("Numbers,") {
                        read_numbers(&mut udl.numbers, rest.trim(), &body);
                    } else if let Some((set, side)) = fold_list(name) {
                        let words = udl.folding.words_mut(set);
                        *words.side_mut(side) = read_keywords(&body);
                    } else if let Some(group) = keyword_group(name) {
                        udl.keywords[group] = read_keywords(&body);
                    }
                }
            }
        }

        for words_style in elements(element.body, "WordsStyle") {
            let Some(name) = attribute(&words_style, "name") else {
                continue;
            };
            let Some(slot) = style_slot(name) else {
                continue;
            };
            if let Some(colour) = attribute(&words_style, "fgColor").and_then(Rgb8::from_hex) {
                udl.colours[slot] = Some(colour);
            }
            if let Some(mask) = attribute(&words_style, "nesting")
                .and_then(|mask| mask.trim().parse::<u32>().ok())
            {
                udl.nesting[slot] = mask;
            }
        }

        udl
    }

    /// Reads one of the operator lists.
    ///
    /// Notepad++ writes the operators as `Operators1` and `Operators2` and only
    /// its oldest files carry the single `Operators`, so all three names are
    /// read here and merged into one list. This lexer paints every operator as
    /// the same punctuation style, which is why merging loses nothing: a
    /// character in both lists would be drawn twice the same way.
    fn read_operators(&mut self, body: &str) {
        for ch in body.chars().filter(|ch| !ch.is_whitespace()) {
            if !self.operators.contains(&ch) {
                self.operators.push(ch);
            }
        }
    }

    /// Reads the `Comments` slots.
    ///
    /// Five slots, two groups: `00` opens a line comment, `01` carries it onto
    /// the next line, `02` closes it before the line does, `03` and `04` open
    /// and close a comment that spans lines. Notepad++ has one line comment and
    /// one block comment per language, and each of the five slots may hold more
    /// than one marker.
    fn read_comments(&mut self, body: &str) {
        let slots = slot_list(body);
        let line = LineComment {
            opens: slot_entries(&slots, 0),
            continues: slot_entries(&slots, 1),
            closes: slot_entries(&slots, 2),
        };
        if !line.opens.is_empty() {
            self.line_comment = Some(line);
        }
        let open = slot_entries(&slots, 3);
        let close = slot_entries(&slots, 4);
        if let (Some(open), Some(close)) = (open.first(), close.first()) {
            self.block_comment = Some((open.clone(), close.clone()));
        }
    }

    /// Reads the `Delimiters` list.
    ///
    /// Eight pairs of three slots: opening marker, escape marker, closing
    /// marker, so `00" 01\ 02"` is the first pair. A slot may hold more than one
    /// marker, and a marker may be written as a `(( ... ))` group whose words
    /// are alternatives, in which the word `EOL` stands for the three line
    /// endings.
    fn read_delimiters(&mut self, body: &str) {
        let slots = slot_list(body);
        for pair in 0..8 {
            let delimiter = Delimiter {
                pair,
                opens: slot_entries(&slots, pair * 3),
                escapes: slot_entries(&slots, pair * 3 + 1),
                closes: slot_entries(&slots, pair * 3 + 2),
            };
            if !delimiter.opens.is_empty() {
                self.delimiters.push(delimiter);
            }
        }
    }

    /// A lexer driven by this language.
    pub fn lexer(&self) -> UdlLexer {
        UdlLexer::new(self.clone())
    }

    /// The colour for a slot, if the file named one.
    pub fn colour(&self, slot: usize) -> Option<Rgb8> {
        self.colours.get(slot).copied().flatten()
    }

    /// What may keep its own colour inside the span painted by `slot`.
    ///
    /// A zero mask -- the usual one -- means the span is one colour from its
    /// opening marker to its closing one. The bits are the ones in [`nesting`].
    pub fn nesting_of(&self, slot: usize) -> u32 {
        self.nesting.get(slot).copied().unwrap_or(0)
    }

    /// What may keep its own colour inside the span a construct paints.
    pub fn nesting_of_style(&self, style: Style) -> u32 {
        Udl::slot_of_style(style).map_or(0, |slot| self.nesting_of(slot))
    }

    /// The colour slot a painted style answers with.
    ///
    /// The two families whose slot follows the style number -- the eight keyword
    /// groups and the eight delimiter pairs -- and the two single styles a span
    /// can be painted with. A style that has no slot of its own answers `None`,
    /// which is every style this lexer paints but those.
    pub fn slot_of_style(style: Style) -> Option<usize> {
        if style == style::COMMENT {
            return Some(slot::COMMENT);
        }
        if style == style::NUMBER {
            return Some(slot::NUMBER);
        }
        if (style::UDL_KEYWORD1..=style::UDL_KEYWORD8).contains(&style) {
            return Some(slot::KEYWORD1 + (style - style::UDL_KEYWORD1) as usize);
        }
        if (style::UDL_DELIMITER1..=style::UDL_DELIMITER8).contains(&style) {
            return Some(slot::DELIMITER1 + (style - style::UDL_DELIMITER1) as usize);
        }
        None
    }

    /// Whether `extension` (without the dot) is one of this language's.
    pub fn claims(&self, extension: &str) -> bool {
        let extension = extension.trim_start_matches('.').to_ascii_lowercase();
        self.extensions.contains(&extension)
    }
}

/// Every marker written in one numbered slot, with the groups expanded.
///
/// A group is `((word word ...))`, and its words are alternatives rather than
/// one marker with spaces in it: the delimiters list cannot otherwise hold a
/// marker spelled with a space, and the line endings need it -- `EOL` in a group
/// is not two characters but the three ways a line can end.
fn slot_entries(slots: &[(usize, String)], index: usize) -> Vec<String> {
    let mut out = Vec::new();
    for (at, text) in slots {
        if *at != index {
            continue;
        }
        let group = text
            .strip_prefix("((")
            .and_then(|rest| rest.strip_suffix("))"));
        let Some(group) = group else {
            if !text.is_empty() {
                out.push(text.clone());
            }
            continue;
        };
        for word in group.split(' ').filter(|word| !word.is_empty()) {
            if word == "EOL" {
                for ending in ["\r\n", "\n", "\r"] {
                    out.push(ending.to_string());
                }
            } else {
                out.push(word.to_string());
            }
        }
    }
    out
}

/// The `NNtext` entries in a keyword list, each with its slot number.
///
/// The two-digit prefix is the slot number. A token shorter than that, or one
/// whose prefix is not a number, is skipped rather than guessed at: a
/// mis-numbered slot would put a comment marker in the wrong place, which is
/// worse than dropping it.
///
/// A token can hold spaces when it is a `(( ... ))` group, so the list is split
/// by hand rather than on whitespace.
fn slot_list(body: &str) -> Vec<(usize, String)> {
    let bytes = body.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        while bytes.get(at).is_some_and(|&byte| byte.is_ascii_whitespace()) {
            at += 1;
        }
        let start = at;
        let mut depth = 0usize;
        while let Some(&byte) = bytes.get(at) {
            if depth == 0 && byte.is_ascii_whitespace() {
                break;
            }
            let pair = (bytes.get(at), bytes.get(at + 1));
            if pair == (Some(&b'('), Some(&b'(')) {
                depth += 1;
                at += 2;
                continue;
            }
            if depth > 0 && pair == (Some(&b')'), Some(&b')')) {
                depth -= 1;
                at += 2;
                continue;
            }
            at += 1;
        }
        let token = body.get(start..at).unwrap_or_default();
        if let Some((index, text)) = numbered(token) {
            out.push((index, text));
        }
    }
    out
}

/// The slot number and the text of one `NNtext` token.
fn numbered(token: &str) -> Option<(usize, String)> {
    if token.len() < 2 || !token.is_char_boundary(2) {
        return None;
    }
    let (head, tail) = token.split_at(2);
    let index = head.parse::<usize>().ok()?;
    Some((index, tail.to_string()))
}

/// The keyword group a `KeywordsN` list names, zero-based.
fn keyword_group(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("Keywords")?;
    let number: usize = rest.parse().ok()?;
    if !(1..=8).contains(&number) {
        return None;
    }
    Some(number - 1)
}

/// Fills one list of [`Numbers`] from a `Numbers, <name>` element.
///
/// A name this build does not know is dropped: the seven lists are the seven the
/// reference defines, and a definition that spelled one differently would
/// otherwise be read as another.
fn read_numbers(numbers: &mut Numbers, name: &str, body: &str) {
    let tokens: Vec<String> = body.split_whitespace().map(str::to_string).collect();
    let list = match name {
        "prefix1" => &mut numbers.prefix1,
        "prefix2" => &mut numbers.prefix2,
        "extras1" => &mut numbers.extras1,
        "extras2" => &mut numbers.extras2,
        "suffix1" => &mut numbers.suffix1,
        "suffix2" => &mut numbers.suffix2,
        "range" => &mut numbers.range,
        _ => return,
    };
    *list = tokens;
}

/// The keywords of one `KeywordsN` list, in the order the definition lists them.
///
/// A word is a keyword, unless it stands in quotes: `"else if"` and `'else if'`
/// are one keyword of two parts each, and the difference between the two spellings
/// is only whether a line break may stand between them. A quote that is never
/// closed is read to the end of the list rather than dropped, because a
/// hand-written definition with a stray quote still means what it says.
fn read_keywords(body: &str) -> Vec<Keyword> {
    let mut keywords = Vec::new();
    let mut chars = body.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' || ch == '\'' {
            chars.next();
            let mut phrase = String::new();
            for ch in chars.by_ref() {
                if ch == '"' || ch == '\'' {
                    break;
                }
                phrase.push(ch);
            }
            let parts: Vec<String> = phrase.split_whitespace().map(str::to_string).collect();
            if !parts.is_empty() {
                keywords.push(Keyword {
                    parts,
                    across_lines: ch == '"',
                });
            }
            continue;
        }
        let mut word = String::with_capacity(8);
        while let Some(&ch) = chars.peek() {
            if ch.is_whitespace() {
                break;
            }
            word.push(ch);
            chars.next();
        }
        keywords.push(Keyword::word(word));
    }
    keywords
}

/// The colour slot a `WordsStyle` name fills.
fn style_slot(name: &str) -> Option<usize> {
    let upper = name.to_ascii_uppercase();
    let slot = match upper.as_str() {
        "DEFAULT" => slot::DEFAULT,
        "COMMENTS" => slot::COMMENT,
        "LINE COMMENTS" => slot::LINE_COMMENT,
        "NUMBERS" => slot::NUMBER,
        // Notepad++'s two operator sets share one slot here, for the reason
        // `read_operators` gives.
        "OPERATORS" | "OPERATORS1" | "OPERATORS2" => slot::OPERATOR,
        _ => {
            let (rest, first) = upper
                .strip_prefix("KEYWORDS")
                .map(|rest| (rest, slot::KEYWORD1))
                .or_else(|| {
                    upper
                        .strip_prefix("DELIMITERS")
                        .map(|rest| (rest, slot::DELIMITER1))
                })?;
            let number: usize = rest.parse().ok().filter(|n| (1..=8).contains(n))?;
            first + number - 1
        }
    };
    Some(slot)
}

/// One construct a language can open: a block comment or a delimiter pair.
///
/// Every side is a list, because a slot of a user-defined language may hold more
/// than one marker and a delimiter pair carries an escape marker besides its
/// opening and closing ones. Held as characters rather than as strings because
/// the lexer compares it against a character slice at every position of every
/// line, and converting on each comparison would allocate once per character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Construct {
    pub opens: Vec<Vec<char>>,
    pub escapes: Vec<Vec<char>>,
    pub closes: Vec<Vec<char>>,
    pub style: Style,
    /// What may keep its own colour inside this span, as the sum of [`nesting`]
    /// bits. Zero means the span is one colour, which is the ordinary answer.
    pub nests: u32,
    /// This construct's own bit in a nesting mask, so a span can ask its parent
    /// whether it is allowed inside.
    pub bit: u32,
}

impl Construct {
    /// Whether a line ending closes this construct.
    ///
    /// The Markdown language writes `((EOL `))` as a close, which is a marker
    /// made of nothing but line endings: a span that meets one ends there rather
    /// than carrying the colour onto the next line.
    fn closes_at_line_end(&self) -> bool {
        self.closes
            .iter()
            .any(|close| !close.is_empty() && close.iter().all(|ch| *ch == '\n' || *ch == '\r'))
    }
}

/// The markers of one slot as character slices, the empty ones dropped.
fn marker_chars(markers: &[String]) -> Vec<Vec<char>> {
    markers
        .iter()
        .map(|marker| marker.chars().collect::<Vec<char>>())
        .filter(|marker| !marker.is_empty())
        .collect()
}

/// The length of the longest opening marker of `construct`.
fn longest_open(construct: &Construct) -> usize {
    construct.opens.iter().map(Vec::len).max().unwrap_or(0)
}

/// A line comment's markers as characters, ready to compare.
#[derive(Debug, Clone, Default)]
struct LineMarkers {
    opens: Vec<Vec<char>>,
    continues: Vec<Vec<char>>,
    closes: Vec<Vec<char>>,
}

impl LineMarkers {
    /// The marker opening at `at`, if one does.
    fn open_at(&self, chars: &[char], at: usize) -> Option<usize> {
        self.opens
            .iter()
            .find(|marker| !marker.is_empty() && chars[at..].starts_with(marker))
            .map(Vec::len)
    }

    /// The index just past the first close marker at or after `from`.
    ///
    /// No close marker is the ordinary case: a line comment ends where the line
    /// does. `02((EOL))` in a language file is exactly the three line endings,
    /// which never stand inside a line, so it closes nothing here and the
    /// comment runs to the end -- which is what writing it means.
    fn close_at(&self, chars: &[char], from: usize) -> Option<usize> {
        let mut at = from;
        while at < chars.len() {
            if let Some(marker) = self
                .closes
                .iter()
                .find(|marker| !marker.is_empty() && chars[at..].starts_with(marker))
            {
                return Some(at + marker.len());
            }
            at += 1;
        }
        None
    }

    /// Whether the line ends with a continue marker, which carries the comment
    /// onto the next line.
    fn continues(&self, chars: &[char]) -> bool {
        self.continues
            .iter()
            .any(|marker| !marker.is_empty() && chars.ends_with(marker))
    }
}

/// What a span's walk paints into, and the nested spans it still has to paint.
///
/// A struct rather than three parameters because a span's walk hands the same
/// pair down at every step, and a nested construct is answered by pushing its
/// range here instead of recursing into it: a page of `((( ` cannot then run the
/// stack out.
struct Nest<'a> {
    /// The style byte per character of the line.
    styles: &'a mut [Style],
    /// The spans still to paint, as the construct's index and its range.
    pending: Vec<(usize, usize, usize)>,
}

/// A lexer driven by a [`Udl`].
///
/// The language is owned rather than borrowed because a [`crate::Highlighter`]
/// holds a boxed lexer with no lifetime, and a language is a few hundred words:
/// cloning it once when the language is chosen is cheaper than threading a
/// lifetime through the highlighter, the editor, and every document.
///
/// A span -- a block comment or a delimiter pair -- is painted in one fill unless
/// its style's [`nesting`] mask ticks a category that may keep its own colour
/// inside it, in which case the span is walked a second time for those. A nested
/// span with no close before the end of the line stops there, because the state
/// byte the next line resumes from names the outer construct.
pub struct UdlLexer {
    udl: Udl,
    /// Block comments first, then delimiter pairs. The index is the number the
    /// lexer state carries, so this order must not change after construction.
    constructs: Vec<Construct>,
    /// Indices into `constructs`, longest opening marker first, so `"""` wins
    /// over `"` at the same position.
    order: Vec<usize>,
    /// The line comment's three marker lists, as characters.
    line_comment: LineMarkers,
    /// Where the language lets one start.
    line_comment_at: LineCommentAt,
    /// Every keyword, mapped to the style of the group it belongs to.
    keywords: HashMap<String, Style>,
    /// The words of the groups that match a prefix rather than a whole word,
    /// longest first so `iff` wins over `if` at the same place.
    prefix_keywords: Vec<(String, Style)>,
    /// The keywords of two parts or more, longest first so `else if then` wins
    /// over `else if` where both would fit.
    phrases: Vec<Phrase>,
}

/// A multi-part keyword, ready to match.
struct Phrase {
    /// The parts, in the case the language reads them in.
    parts: Vec<String>,
    /// The style of the group this keyword belongs to.
    style: Style,
    /// Whether the group asked for prefix matching, which for a phrase means the
    /// word after it is part of the keyword too.
    prefix: bool,
}

impl UdlLexer {
    /// Builds a lexer for `udl`.
    pub fn new(udl: Udl) -> Self {
        let mut constructs = Vec::new();
        for (open, close) in udl.block_comment.iter() {
            constructs.push(Construct {
                opens: marker_chars(std::slice::from_ref(open)),
                escapes: Vec::new(),
                closes: marker_chars(std::slice::from_ref(close)),
                style: style::COMMENT,
                nests: udl.nesting_of(slot::COMMENT),
                bit: nesting::COMMENT,
            });
        }
        for delimiter in &udl.delimiters {
            let pair = delimiter.pair.min(7);
            let style = style::UDL_DELIMITER1 + pair as Style;
            constructs.push(Construct {
                opens: marker_chars(&delimiter.opens),
                escapes: marker_chars(&delimiter.escapes),
                closes: marker_chars(&delimiter.closes),
                style,
                nests: udl.nesting_of(slot::DELIMITER1 + pair),
                bit: nesting::delimiter(pair),
            });
        }
        let mut order: Vec<usize> = (0..constructs.len()).collect();
        order.sort_by_key(|&index| std::cmp::Reverse(longest_open(&constructs[index])));

        let mut keywords = HashMap::new();
        let mut prefix_keywords: Vec<(String, Style)> = Vec::new();
        let mut phrases: Vec<Phrase> = Vec::new();
        for (group, words) in udl.keywords.iter().enumerate() {
            let style = style::UDL_KEYWORD1 + group as Style;
            let prefix = udl.keyword_prefix[group];
            for keyword in words {
                let parts: Vec<String> = keyword
                    .parts
                    .iter()
                    .map(|part| {
                        if udl.case_sensitive {
                            part.clone()
                        } else {
                            part.to_lowercase()
                        }
                    })
                    .collect();
                let Some(first) = parts.first() else {
                    continue;
                };
                if parts.len() > 1 {
                    phrases.push(Phrase {
                        parts,
                        style,
                        prefix,
                    });
                    continue;
                }
                if prefix {
                    prefix_keywords.push((first.clone(), style));
                }
                keywords.insert(first.clone(), style);
            }
        }
        prefix_keywords.sort_by_key(|(word, _)| std::cmp::Reverse(word.chars().count()));
        phrases.sort_by_key(|phrase| {
            std::cmp::Reverse(phrase.parts.iter().map(String::len).sum::<usize>())
        });

        let line_comment = udl
            .line_comment
            .as_ref()
            .map(|line| LineMarkers {
                opens: marker_chars(&line.opens),
                continues: marker_chars(&line.continues),
                closes: marker_chars(&line.closes),
            })
            .unwrap_or_default();
        Self {
            line_comment,
            line_comment_at: udl.line_comment_at,
            udl,
            constructs,
            order,
            keywords,
            prefix_keywords,
            phrases,
        }
    }

    /// The language this lexer was built from.
    pub fn udl(&self) -> &Udl {
        &self.udl
    }

    /// The construct opening at `at`, with the length of its opening marker.
    fn construct_at(&self, chars: &[char], at: usize) -> Option<(usize, usize)> {
        for &index in &self.order {
            for open in &self.constructs[index].opens {
                if chars[at..].starts_with(open) {
                    return Some((index, open.len()));
                }
            }
        }
        None
    }

    /// Paints `from..to` as span `index`, letting whatever the span nests keep
    /// its own colour.
    ///
    /// The span is filled with its own style first, then walked again for the
    /// categories its `nesting` mask ticks: a number, a keyword of a group the
    /// mask names, a comment, or another delimiter pair. A nested construct is
    /// pushed as a span of its own rather than recursed into, so a page of
    /// `((( ` cannot run the stack out.
    ///
    /// A nested span with no close inside the range stops at the end of it. The
    /// line after starts in the outer construct, because a line's state byte
    /// names one construct and the outer one is what it holds; that is the one
    /// thing nesting does not carry over a line break.
    fn paint_span(
        &self,
        chars: &[char],
        from: usize,
        to: usize,
        index: usize,
        styles: &mut [Style],
    ) {
        // The ordinary span nests nothing, and is painted in one fill.
        if let Some(construct) = self.constructs.get(index) {
            if construct.nests == 0 {
                let to = to.min(chars.len()).min(styles.len());
                styles[from.min(to)..to].fill(construct.style);
                return;
            }
        }
        let mut paint = Nest {
            styles,
            pending: vec![(index, from, to)],
        };
        while let Some((index, from, to)) = paint.pending.pop() {
            let Some(construct) = self.constructs.get(index) else {
                continue;
            };
            let style = construct.style;
            let mask = construct.nests;
            let to = to.min(chars.len()).min(paint.styles.len());
            let from = from.min(to);
            paint.styles[from..to].fill(style);
            if mask == 0 {
                continue;
            }
            let mut at = from;
            while at < to {
                match self.nest_at(chars, at, to, mask, index, &mut paint) {
                    Some(end) => at = end.max(at + 1),
                    None => at += 1,
                }
            }
        }
    }

    /// Whatever the mask lets keep its own colour, standing at `at`.
    ///
    /// Answers the index just past it. A nested construct goes on `pending` for
    /// the caller to paint and to step over; a line comment, a number and a
    /// keyword are painted here, and the rest of the range is left to the span's
    /// own colour.
    fn nest_at(
        &self,
        chars: &[char],
        at: usize,
        to: usize,
        mask: u32,
        outer: usize,
        paint: &mut Nest,
    ) -> Option<usize> {
        // A construct before a word: a delimiter's opening marker can be several
        // characters where a keyword is made of letters.
        for &index in &self.order {
            if index == outer {
                continue;
            }
            let construct = &self.constructs[index];
            if mask & construct.bit == 0 {
                continue;
            }
            for open in &construct.opens {
                if open.is_empty() || !chars[at..to].starts_with(open) {
                    continue;
                }
                let end = find_close(chars, at + open.len(), &construct.closes, &construct.escapes)
                    .unwrap_or(to)
                    .min(to);
                paint.pending.push((index, at, end));
                return Some(end.max(at + open.len()));
            }
        }
        if mask & nesting::COMMENT_LINE != 0 {
            if let Some(open) = self.line_comment_len(chars, at) {
                let end = self.line_comment.close_at(chars, at + open).unwrap_or(to).min(to);
                paint.styles[at..end].fill(style::COMMENT);
                return Some(end.max(at + open));
            }
        }
        if mask & nesting::NUMBERS != 0 {
            if let Some(length) = self.number_len(chars, at) {
                let end = (at + length).min(to).max(at + 1);
                paint.styles[at..end].fill(style::NUMBER);
                return Some(end);
            }
        }
        let ch = chars[at];
        if !(ch.is_alphabetic() || ch == '_') {
            return None;
        }
        // A word, whatever it turns out to be: the walk steps over the whole of
        // it either way, so half of `iffy` is never read as the keyword `if`.
        let mut j = at;
        while j < to && is_word_char(chars[j]) {
            j += 1;
        }
        if let Some((end, style)) = self.phrase_at(chars, at) {
            let end = end.min(to);
            if self.nests_keyword(mask, style) {
                paint.styles[at..end].fill(style);
            }
            return Some(end);
        }
        let word: String = chars[at..j].iter().collect();
        if let Some(style) = self.keyword_style(&word) {
            if self.nests_keyword(mask, style) {
                paint.styles[at..j].fill(style);
            }
            return Some(j);
        }
        if let Some((length, style)) = self.prefix_style(&word) {
            let end = (at + length).min(to);
            if self.nests_keyword(mask, style) {
                paint.styles[at..end].fill(style);
            }
            return Some(end);
        }
        Some(j)
    }

    /// Whether the mask lets a keyword group keep its own colour.
    fn nests_keyword(&self, mask: u32, style: Style) -> bool {
        if !(style::UDL_KEYWORD1..=style::UDL_KEYWORD8).contains(&style) {
            return false;
        }
        let group = (style - style::UDL_KEYWORD1) as usize;
        mask & nesting::keyword(group) != 0
    }

    /// The length of the line-comment marker starting at `at`, or `None`.
    ///
    /// The language's own `forcePureLC` decides where a marker counts: anywhere,
    /// only in the first column, or only where nothing but whitespace stands
    /// before it. `#` in a Markdown title is a heading only at the start of a
    /// line, which is the point of the property.
    fn line_comment_len(&self, chars: &[char], at: usize) -> Option<usize> {
        let len = self.line_comment.open_at(chars, at)?;
        let allowed = match self.line_comment_at {
            LineCommentAt::Anywhere => true,
            LineCommentAt::Start => at == 0,
            LineCommentAt::AfterSpace => chars[..at].iter().all(|ch| ch.is_whitespace()),
        };
        allowed.then_some(len)
    }

    /// The style for `word`, if it is one of the language's keywords.
    fn keyword_style(&self, word: &str) -> Option<Style> {
        if self.udl.case_sensitive {
            self.keywords.get(word).copied()
        } else {
            self.keywords.get(&word.to_lowercase()).copied()
        }
    }

    /// How many characters of the number at `at` there are, or `None`.
    ///
    /// A transcription of the reference's own number reader, kept in its shape
    /// rather than tidied into something shorter: the states it carries --
    /// whether a separator was seen, whether this is a prefixed or a suffixed
    /// number, whether the last thing read was a range marker -- are what decides
    /// which of the seven lists may match next, and a rewrite that looked simpler
    /// would answer differently on the examples the chapter gives.
    ///
    /// Two deviations, both deliberate: a number ends at the end of the line,
    /// which the reference cannot see and does not need to; and the leading `-`
    /// or `+` of a signed number is part of it only where no digit stands before
    /// it, so `a-1` is a number and `1-2` is a range only when `-` is one of the
    /// language's range markers.
    fn number_len(&self, chars: &[char], at: usize) -> Option<usize> {
        let numbers = &self.udl.numbers;
        let mut has_separator = false;
        let mut has_prefix1 = false;
        let mut has_prefix2 = false;
        let mut has_suffix1 = false;
        let mut has_suffix2 = false;
        let mut has_extras2 = false;
        let mut has_range = false;
        let mut has_exponent = false;
        let mut was_range = false;
        let mut offset = 0usize;

        // `.1234` is a number with no whole part, which is a thing languages
        // write and a reader should not have to write `0.1234` to see coloured.
        if chars
            .get(at)
            .is_some_and(|&ch| numbers.separator.accepts(ch))
            && is_digit(chars.get(at + 1))
        {
            has_separator = true;
            offset = 2;
        } else {
            // A prefixed number: the marker, then a digit or one of the extra
            // characters it is allowed to carry.
            if let Some(length) = self.tokens_at(chars, at, &numbers.prefix2) {
                let after = self
                    .tokens_at(chars, at + length, &numbers.extras1)
                    .or_else(|| is_digit(chars.get(at + length)).then_some(1));
                if let Some(step) = after {
                    offset = length + step;
                    has_prefix2 = true;
                    // A hex number never carries a scientific exponent: `0x1E5`
                    // is one number and its `E` is a digit.
                    has_exponent = true;
                }
            }
            if offset == 0 {
                if let Some(length) = self.tokens_at(chars, at, &numbers.prefix1) {
                    if is_digit(chars.get(at + length)) {
                        offset = length + 1;
                        has_prefix1 = true;
                        has_exponent = true;
                    }
                }
            }
            if offset == 0 {
                // A suffixed number that starts with an extra character, like the
                // `A` of `ABC'H`: the suffix is what makes it a number.
                if let Some(length) = self.tokens_at(chars, at, &numbers.extras2) {
                    offset = length;
                    has_extras2 = true;
                    has_exponent = true;
                }
            }
        }

        if offset == 0 {
            if is_digit(chars.get(at)) {
                offset = 1;
            } else if matches!(chars.get(at), Some('-' | '+'))
                && is_digit(chars.get(at + 1))
                && !is_digit(at.checked_sub(1).and_then(|before| chars.get(before)))
            {
                offset = 2;
            }
            if offset == 0 {
                return None;
            }
        }

        loop {
            // What ends a number ends it as a number: whitespace, the end of the
            // line, and the start of anything the lexer would colour on its own.
            if self.stops_number(chars, at + offset) {
                if has_extras2 && !has_suffix1 {
                    return None;
                }
                return Some(offset);
            }
            if !has_range {
                if let Some(length) = self.tokens_at(chars, at + offset, &numbers.range) {
                    if has_extras2 && !has_suffix1 {
                        return None;
                    }
                    offset += length;
                    has_suffix1 = false;
                    has_suffix2 = false;
                    has_separator = false;
                    has_range = true;
                    has_exponent = false;
                    has_extras2 = false;
                    was_range = true;
                    continue;
                }
            }
            // After a suffix2 only a range marker may follow.
            if has_suffix2 {
                return None;
            }
            if has_prefix2 {
                if let Some(length) = self.tokens_at(chars, at + offset, &numbers.extras1) {
                    offset += length;
                    continue;
                }
            }
            if !has_suffix1 && !has_prefix1 && !has_prefix2 {
                if let Some(length) = self.tokens_at(chars, at + offset, &numbers.suffix1) {
                    offset += length;
                    has_extras2 = false;
                    has_suffix1 = true;
                    continue;
                }
                if let Some(length) = self.tokens_at(chars, at + offset, &numbers.extras2) {
                    offset += length;
                    has_extras2 = true;
                    has_exponent = true;
                    continue;
                }
            }
            if !has_suffix2 {
                if let Some(length) = self.tokens_at(chars, at + offset, &numbers.suffix2) {
                    offset += length;
                    has_suffix2 = true;
                    continue;
                }
            }
            // The second half of a range may carry its own prefix: `0x10--0x15`.
            if was_range {
                if let Some(length) = self.tokens_at(chars, at + offset, &numbers.prefix2) {
                    offset += length;
                    has_exponent = false;
                    has_prefix2 = true;
                    continue;
                }
                if let Some(length) = self.tokens_at(chars, at + offset, &numbers.prefix1) {
                    offset += length;
                    has_exponent = false;
                    has_prefix1 = true;
                    continue;
                }
            }
            if is_digit(chars.get(at + offset)) {
                offset += 1;
                continue;
            }
            // A separator counts only inside a number, and only once: a second
            // one starts something else, which is what keeps `1.2.3` from being
            // one number.
            if !has_separator
                && numbers.separator.accepts(chars[at + offset])
                && is_digit(chars.get(at + offset + 1))
                && (is_digit(chars.get(at + offset - 1)) || was_range)
            {
                offset += 2;
                has_separator = true;
                continue;
            }
            if !has_exponent && chars.get(at + offset).is_some_and(|&ch| ch == 'e' || ch == 'E') {
                let next = chars.get(at + offset + 1).copied();
                let after_next = chars.get(at + offset + 2).copied();
                let step = match next {
                    Some(ch) if is_digit_char(ch) => 1,
                    Some('-' | '+') if is_digit_char(after_next.unwrap_or(' ')) => 2,
                    _ => 0,
                };
                if step > 0 && is_digit(chars.get(at + offset - 1)) {
                    offset += step;
                    has_prefix2 = false;
                    has_separator = false;
                    has_exponent = true;
                    continue;
                }
            }
            return None;
        }
    }

    /// The length of the first token of `list` standing at `at`, if one does.
    ///
    /// Longest first, so a list holding both `-->` and `-` reads the range
    /// marker the definition meant rather than its first character.
    fn tokens_at(&self, chars: &[char], at: usize, list: &[String]) -> Option<usize> {
        let mut best: Option<usize> = None;
        for token in list {
            if token.is_empty() {
                continue;
            }
            let length = token.chars().count();
            if best.is_some_and(|found| found >= length) {
                continue;
            }
            let matches = token.chars().enumerate().all(|(offset, wanted)| {
                let Some(&found) = chars.get(at + offset) else {
                    return false;
                };
                if self.udl.case_sensitive {
                    found == wanted
                } else {
                    found.eq_ignore_ascii_case(&wanted)
                }
            });
            if matches {
                best = Some(length);
            }
        }
        best
    }

    /// Whether nothing stands at `at`, or what stands there is not part of a
    /// number.
    ///
    /// The reference passes the same twelve lists here -- the eight delimiter
    /// pairs, two comment openers and the operator list -- and the operator list
    /// is why a number in a language that calls `-` an operator ends before it:
    /// `100-200` is two numbers there and, in a language that calls it nothing,
    /// not a number at all.
    fn stops_number(&self, chars: &[char], at: usize) -> bool {
        match chars.get(at) {
            None => true,
            Some(ch) if is_space_char(*ch) => true,
            Some(&ch) if self.udl.operators.contains(&ch) => true,
            _ => {
                self.construct_at(chars, at).is_some() || self.line_comment_len(chars, at).is_some()
            }
        }
    }

    /// The index just past `part` when that whole word stands at `at`.
    ///
    /// How the language reads case decides the comparison, and the character
    /// after the word decides whether it was a word at all: `iff` is not the
    /// keyword `if`, which is what keeps a phrase from matching half of a longer
    /// word.
    fn word_at(&self, chars: &[char], at: usize, part: &str) -> Option<usize> {
        let end = at + part.chars().count();
        let run: String = chars.get(at..end)?.iter().collect();
        let same = if self.udl.case_sensitive {
            run == *part
        } else {
            run.to_lowercase() == *part
        };
        if !same {
            return None;
        }
        match chars.get(end) {
            Some(ch) if is_word_char(*ch) => None,
            _ => Some(end),
        }
    }

    /// The multi-part keyword at `at`, with the index just past it and its style.
    ///
    /// The parts are separated by whitespace: `else if` is one keyword and
    /// `else(if` is not, which the whole-word rule on each part already decides,
    /// because a part ending where another letter begins is not a word. A phrase
    /// in a group that asked for prefix matching then takes the word after it,
    /// which is what the manual means by "the next word will be highlighted too".
    fn phrase_at(&self, chars: &[char], at: usize) -> Option<(usize, Style)> {
        for phrase in &self.phrases {
            let mut parts = phrase.parts.iter();
            let Some(first) = parts.next() else {
                continue;
            };
            let Some(mut end) = self.word_at(chars, at, first) else {
                continue;
            };
            let mut matched = true;
            for part in parts {
                let mut gap = end;
                while chars.get(gap).is_some_and(|ch| ch.is_whitespace()) {
                    gap += 1;
                }
                match self.word_at(chars, gap, part) {
                    Some(next) => end = next,
                    None => {
                        matched = false;
                        break;
                    }
                }
            }
            if !matched {
                continue;
            }
            if phrase.prefix {
                let mut gap = end;
                while chars.get(gap).is_some_and(|ch| ch.is_whitespace()) {
                    gap += 1;
                }
                let mut word = gap;
                while chars.get(word).is_some_and(|ch| is_word_char(*ch)) {
                    word += 1;
                }
                if word > gap {
                    end = word;
                }
            }
            return Some((end, phrase.style));
        }
        None
    }

    /// The longest keyword that `word` starts with, in a group that asked for
    /// prefix matching, with how many characters of `word` it covers.
    ///
    /// Prefix mode exists for languages whose keywords are stems -- a rule
    /// language where `if` is a word, `iffy` a word that begins with it. The
    /// covered characters are painted and the rest of the word is looked at
    /// again, which is what Notepad++ does with its forward move after a
    /// prefixed match.
    fn prefix_style(&self, word: &str) -> Option<(usize, Style)> {
        let word = if self.udl.case_sensitive {
            word.to_string()
        } else {
            word.to_lowercase()
        };
        self.prefix_keywords
            .iter()
            .find(|(keyword, _)| word.starts_with(keyword))
            .map(|(keyword, style)| (keyword.chars().count(), *style))
    }
}

impl Lexer for UdlLexer {
    fn lex_line(&mut self, text: &str, state: LexState) -> (Vec<Style>, LexState) {
        let chars: Vec<char> = text.chars().collect();
        let mut styles = vec![style::DEFAULT; chars.len()];
        let mut i = 0;

        // A comment the line before carried onto this one: all of this line is
        // inside it until one of its close markers stands, and it carries on
        // again only if this line ends with a continue marker too.
        if state == LexState::UdlLineComment {
            match self.line_comment.close_at(&chars, 0) {
                Some(end) => {
                    styles[..end].fill(style::COMMENT);
                    i = end;
                }
                None => {
                    styles.fill(style::COMMENT);
                    let next = if self.line_comment.continues(&chars) {
                        LexState::UdlLineComment
                    } else {
                        LexState::Normal
                    };
                    return (styles, next);
                }
            }
        }

        // Finish whatever the previous line left open.
        if let LexState::Udl(number) = state {
            if let Some(construct) = self.constructs.get(number as usize) {
                match find_close(&chars, 0, &construct.closes, &construct.escapes) {
                    Some(end) => {
                        self.paint_span(&chars, 0, end, number as usize, &mut styles);
                        i = end;
                    }
                    None => {
                        self.paint_span(&chars, 0, chars.len(), number as usize, &mut styles);
                        return (styles, LexState::Udl(number));
                    }
                }
            }
        }

        while i < chars.len() {
            if let Some((index, open_len)) = self.construct_at(&chars, i) {
                let construct = &self.constructs[index];
                // A construct with no close marker runs to the end of the line,
                // which is what Notepad++ means by an empty close.
                if construct.closes.is_empty() {
                    self.paint_span(&chars, i, chars.len(), index, &mut styles);
                    return (styles, LexState::Normal);
                }
                match find_close(&chars, i + open_len, &construct.closes, &construct.escapes)
                {
                    Some(end) => {
                        self.paint_span(&chars, i, end, index, &mut styles);
                        i = end;
                    }
                    None => {
                        self.paint_span(&chars, i, chars.len(), index, &mut styles);
                        // A close list that holds a line ending ends the span
                        // here: the span cannot run past the line it is on.
                        let next = if construct.closes_at_line_end() {
                            LexState::Normal
                        } else {
                            LexState::Udl(index as u8)
                        };
                        return (styles, next);
                    }
                }
                continue;
            }

            if let Some(open_len) = self.line_comment_len(&chars, i) {
                match self.line_comment.close_at(&chars, i + open_len) {
                    // A close marker ends the comment before the line does, and
                    // what follows it is read as ordinary text again.
                    Some(end) => {
                        styles[i..end].fill(style::COMMENT);
                        i = end;
                    }
                    None => {
                        styles[i..].fill(style::COMMENT);
                        // A line ending with a continue marker carries the
                        // comment onto the next line.
                        let next = if self.line_comment.continues(&chars) {
                            LexState::UdlLineComment
                        } else {
                            LexState::Normal
                        };
                        return (styles, next);
                    }
                }
                continue;
            }

            let c = chars[i];
            if let Some(length) = self.number_len(&chars, i) {
                styles[i..i + length].fill(style::NUMBER);
                i += length;
                continue;
            }
            if c.is_alphabetic() || c == '_' {
                // A phrase first: `else if` is one keyword where `else` alone is
                // default text, so looking the first word up on its own would
                // colour half of it and leave the rest plain.
                if let Some((end, style)) = self.phrase_at(&chars, i) {
                    styles[i..end].fill(style);
                    i = end;
                    continue;
                }
                let mut j = i;
                while j < chars.len() && is_word_char(chars[j]) {
                    j += 1;
                }
                let word: String = chars[i..j].iter().collect();
                if let Some(style) = self.keyword_style(&word) {
                    styles[i..j].fill(style);
                    i = j;
                    continue;
                }
                if let Some((len, style)) = self.prefix_style(&word) {
                    styles[i..i + len].fill(style);
                    i += len;
                    continue;
                }
                i = j;
                continue;
            }
            if self.udl.operators.contains(&c) {
                styles[i] = style::OPERATOR;
            }
            i += 1;
        }

        (styles, LexState::Normal)
    }
}

/// Whether `ch` is one of the ten digits a number is written with.
///
/// ASCII only: the reference's reader is, and a definition's number lists are
/// built out of ASCII, so a `٣` from an Arabic keyboard is a word here rather
/// than half a number.
fn is_digit(ch: Option<&char>) -> bool {
    ch.is_some_and(|&ch| is_digit_char(ch))
}

fn is_digit_char(ch: char) -> bool {
    ch.is_ascii_digit()
}

/// Whether `ch` is whitespace, which is what ends a number.
fn is_space_char(ch: char) -> bool {
    ch.is_whitespace()
}

/// Whether `ch` can stand inside a word.
///
/// The same test the lexer's own word run makes, in one place: a keyword's part
/// has to end where a word ends, and two answers to that would highlight half a
/// word at one end of a line and the whole of it at the other. The folder of
/// [`crate::fold::UdlFolder`] reads it for the same reason.
pub(crate) fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// The index just past the close marker at or after `from`.
///
/// An escape marker wins over a close marker at the same position and skips the
/// character it escapes, so a delimiter can hold its own close: `"a\"b"` is one
/// span. Only the markers the pair declares escape anything -- a language that
/// names no escape marker has no escaping at all, which is why `\` inside a pair
/// that does not list it is an ordinary character.
///
/// No close marker never matches: the caller reads an empty list as "to the end
/// of the line" rather than as a zero-length match, which would loop forever.
fn find_close(
    chars: &[char],
    from: usize,
    closes: &[Vec<char>],
    escapes: &[Vec<char>],
) -> Option<usize> {
    if closes.is_empty() {
        return None;
    }
    let mut j = from;
    while j < chars.len() {
        if let Some(escape) = escapes
            .iter()
            .find(|mark| !mark.is_empty() && chars[j..].starts_with(mark))
        {
            j += escape.len() + 1;
            continue;
        }
        if let Some(close) = closes
            .iter()
            .find(|mark| !mark.is_empty() && chars[j..].starts_with(mark))
        {
            return Some(j + close.len());
        }
        j += 1;
    }
    None
}

/// The user-defined languages an installation has, and what the file held that
/// no language could be made of.
///
/// The two travel together because the menu needs both: a language that is
/// installed and a line of XML that was refused are two things a reader has to
/// be able to see, and a set that dropped the second would make a broken file
/// look like an empty one. Notepad++ greys the entry it cannot use rather than
/// leaving the gap unexplained, and so does this.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UdlSet {
    langs: Vec<Udl>,
    problems: Vec<String>,
}

impl UdlSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// The set a file that could not be read gives.
    ///
    /// The name is what the reader recognises -- the file they edited, not the
    /// error the operating system gave -- because the row it becomes sits in a
    /// menu beside the languages.
    pub fn unreadable(name: &str) -> Self {
        UdlSet {
            langs: Vec::new(),
            problems: vec![format!("{name} could not be read")],
        }
    }

    /// What could not be read as a language, one sentence each.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    pub fn is_empty(&self) -> bool {
        self.langs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.langs.len()
    }

    pub fn get(&self, index: usize) -> Option<&Udl> {
        self.langs.get(index)
    }

    /// Every language, in file order.
    pub fn langs(&self) -> &[Udl] {
        &self.langs
    }

    /// The names, in file order.
    pub fn names(&self) -> Vec<&str> {
        self.langs.iter().map(|udl| udl.name.as_str()).collect()
    }

    /// The language claiming `path`'s extension, if any.
    ///
    /// The first match wins, so a language defined earlier in the file takes
    /// precedence over one defined later. That is the order the user sees in
    /// Notepad++'s own list, and picking the last would make the visible order
    /// a lie.
    pub fn by_extension(&self, path: &Path) -> Option<usize> {
        let extension = path.extension()?.to_str()?;
        self.langs.iter().position(|udl| udl.claims(extension))
    }

    /// The language with this name, ignoring case.
    pub fn by_name(&self, name: &str) -> Option<usize> {
        self.langs
            .iter()
            .position(|udl| udl.name.eq_ignore_ascii_case(name))
    }

    /// Adds `udl`, replacing a language of the same name in place.
    ///
    /// Replacing rather than appending is what makes re-importing a language
    /// after editing it in Notepad++ update it instead of leaving two copies
    /// with the same name in the menu.
    pub fn add(&mut self, udl: Udl) -> usize {
        if let Some(index) = self.by_name(&udl.name) {
            self.langs[index] = udl;
            return index;
        }
        self.langs.push(udl);
        self.langs.len() - 1
    }

    /// Words every problem with the document it came from.
    ///
    /// A folder of one document per language has to say which of them is the
    /// broken one: the rows a problem becomes sit in a menu beside the
    /// languages, and "a `<UserLang>` has no name" in a folder full of them
    /// would be a riddle rather than a report.
    pub fn name_source(&mut self, name: &str) {
        for problem in &mut self.problems {
            *problem = format!("{name}: {problem}");
        }
    }

    /// Takes everything `other` holds, keeping what is here.
    ///
    /// A language of the same name replaces the one here, which is `add`'s rule
    /// and the reason the folder cannot shadow the single file silently: the
    /// file is read first, so a copy in `userDefineLangs` is the one that wins,
    /// and a reader who renamed nothing sees one entry rather than two with the
    /// same name in a menu.
    pub fn absorb(&mut self, other: UdlSet) {
        for udl in other.langs {
            self.add(udl);
        }
        self.problems.extend(other.problems);
    }

    /// Reads every `<UserLang>` in `text`.
    ///
    /// An element with no `name` is not a language: it cannot be picked from a
    /// menu, saved back, or told apart from another nameless one, so it is left
    /// out and said so in [`problems`](Self::problems).
    pub fn parse(text: &str) -> UdlSet {
        let mut set = UdlSet::new();
        for (index, element) in elements(text, "UserLang").iter().enumerate() {
            let udl = Udl::parse_one(element);
            if udl.name.trim().is_empty() {
                set.problems.push(format!(
                    "`<UserLang>` number {} has no name",
                    index + 1
                ));
                continue;
            }
            set.langs.push(udl);
        }
        set
    }

    /// Writes the set back as a `userDefineLang.xml`.
    ///
    /// The output is the format Notepad++ reads, so an imported language can be
    /// edited here and taken back. Only what this module models is written: the
    /// number formats and folding keywords are absent because they were never
    /// read, and writing an empty element for them would claim otherwise.
    pub fn render(&self) -> String {
        let mut out = document_start();
        for udl in &self.langs {
            out.push_str(&render_lang(udl));
        }
        out.push_str("</NotepadPlus>\n");
        out
    }

    /// Writes the set's `index`th language out as a document of its own.
    ///
    /// One `<UserLang>` in the same wrapper, which is what a file in the
    /// `userDefineLangs` folder is: the form a reader hands a language to
    /// somebody else in. `None` when the set has no such language, so a caller
    /// holding a stale index cannot write an empty document over a real one.
    pub fn render_one(&self, index: usize) -> Option<String> {
        let udl = self.get(index)?;
        let mut out = document_start();
        out.push_str(&render_lang(udl));
        out.push_str("</NotepadPlus>\n");
        Some(out)
    }
}

/// The declaration and the wrapper every one of these documents opens with.
fn document_start() -> String {
    String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>\n<NotepadPlus>\n")
}

/// One `<UserLang>` block, indented as it stands inside the wrapper.
fn render_lang(udl: &Udl) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "    <UserLang name=\"{}\" ext=\"{}\" udlVersion=\"2.1\">\n",
        crate::xml::escape(&udl.name),
        crate::xml::escape(&udl.extensions.join(" ")),
    ));
    out.push_str("        <Settings>\n");
    out.push_str(&format!(
        "            <Global caseIgnored=\"{}\" allowFoldOfComments=\"{}\" foldCompact=\"{}\" forcePureLC=\"{}\" decimalSeparator=\"{}\" />\n",
        if udl.case_sensitive { "no" } else { "yes" },
        yes_no(udl.fold_comments),
        yes_no(udl.fold_compact),
        udl.line_comment_at.code(),
        udl.numbers.separator.code()
    ));
    let prefix: Vec<String> = udl
        .keyword_prefix
        .iter()
        .enumerate()
        .map(|(group, yes)| {
            format!("Keywords{}=\"{}\"", group + 1, if *yes { "yes" } else { "no" })
        })
        .collect();
    out.push_str(&format!(
        "            <Prefix {} />\n",
        prefix.join(" ")
    ));
    out.push_str("        </Settings>\n");
    out.push_str("        <KeywordLists>\n");

    let mut comments = String::new();
    let mut add = |slot: usize, markers: &[String]| {
        let text = slot_markers(markers);
        if !text.is_empty() {
            comments.push_str(&format!("{slot:02}{text} "));
        }
    };
    if let Some(line) = &udl.line_comment {
        add(0, &line.opens);
        add(1, &line.continues);
        add(2, &line.closes);
    }
    if let Some((open, close)) = &udl.block_comment {
        add(3, std::slice::from_ref(open));
        add(4, std::slice::from_ref(close));
    }
    out.push_str(&format!(
        "            <Keywords name=\"Comments\">{}</Keywords>\n",
        crate::xml::escape(comments.trim_end())
    ));

    // The seven number lists, always written, because a definition that names
    // none of them is a definition Notepad++ writes with seven empty rows.
    let numbers: [(&str, &[String]); 7] = [
        ("prefix1", &udl.numbers.prefix1),
        ("prefix2", &udl.numbers.prefix2),
        ("extras1", &udl.numbers.extras1),
        ("extras2", &udl.numbers.extras2),
        ("suffix1", &udl.numbers.suffix1),
        ("suffix2", &udl.numbers.suffix2),
        ("range", &udl.numbers.range),
    ];
    for (name, list) in numbers {
        out.push_str(&format!(
            "            <Keywords name=\"Numbers, {name}\">{}</Keywords>\n",
            crate::xml::escape(&list.join(" "))
        ));
    }

    let operators: String = udl
        .operators
        .iter()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    out.push_str(&format!(
        "            <Keywords name=\"Operators1\">{}</Keywords>\n",
        crate::xml::escape(&operators)
    ));

    let mut delimiters = String::new();
    for delimiter in udl.delimiters.iter().take(8) {
        let slots = [
            delimiter.opens.as_slice(),
            delimiter.escapes.as_slice(),
            delimiter.closes.as_slice(),
        ];
        for (slot, markers) in slots.iter().enumerate() {
            let text = slot_markers(markers);
            if !text.is_empty() {
                let number = delimiter.pair * 3 + slot;
                delimiters.push_str(&format!("{number:02}{text} "));
            }
        }
    }
    out.push_str(&format!(
        "            <Keywords name=\"Delimiters\">{}</Keywords>\n",
        crate::xml::escape(delimiters.trim_end())
    ));

    // The nine folding lists, always written, the way Notepad++ writes them: a
    // definition that names no folding word has nine empty rows in its dialog.
    for set in [FoldSet::Code1, FoldSet::Code2, FoldSet::Comment] {
        for side in [FoldSide::Open, FoldSide::Middle, FoldSide::Close] {
            let definitions: Vec<String> = udl
                .folding
                .words(set)
                .side(side)
                .iter()
                .map(Keyword::definition)
                .collect();
            out.push_str(&format!(
                "            <Keywords name=\"Folders in {}, {}\">{}</Keywords>\n",
                set_prefix(set),
                side_name(side),
                crate::xml::escape(&definitions.join(" "))
            ));
        }
    }

    for (group, words) in udl.keywords.iter().enumerate() {
        if words.is_empty() {
            continue;
        }
        let definitions: Vec<String> = words.iter().map(Keyword::definition).collect();
        out.push_str(&format!(
            "            <Keywords name=\"Keywords{}\">{}</Keywords>\n",
            group + 1,
            crate::xml::escape(&definitions.join(" "))
        ));
    }
    out.push_str("        </KeywordLists>\n");

    out.push_str("        <Styles>\n");
    for index in 0..slot::COUNT {
        let mask = udl.nesting[index];
        let colour = udl.colours[index];
        if mask == 0 && colour.is_none() {
            continue;
        }
        let mut attributes = String::new();
        if let Some(colour) = colour {
            attributes.push_str(&format!(
                " fgColor=\"{:02X}{:02X}{:02X}\"",
                colour.r, colour.g, colour.b
            ));
        }
        if mask != 0 {
            attributes.push_str(&format!(" nesting=\"{mask}\""));
        }
        out.push_str(&format!(
            "            <WordsStyle name=\"{}\"{} />\n",
            slot_name(index),
            attributes
        ));
    }
    out.push_str("        </Styles>\n");
    out.push_str("    </UserLang>\n");
    out
}

/// The text of one slot, the inverse of [`slot_entries`].
///
/// The three line endings are written back as the one word `EOL`, and a slot
/// holding more than one marker as a `(( ... ))` group: a space outside a group
/// would split the marker in two when the file is read again.
fn slot_markers(markers: &[String]) -> String {
    let endings = ["\r\n", "\n", "\r"];
    let mut words: Vec<String> = Vec::new();
    let mut index = 0;
    while index < markers.len() {
        let three = markers.get(index..index + 3);
        let is_ending = three.is_some_and(|three| {
            three
                .iter()
                .zip(endings)
                .all(|(marker, ending)| marker.as_str() == ending)
        });
        if is_ending {
            words.push("EOL".to_string());
            index += 3;
            continue;
        }
        words.push(markers[index].clone());
        index += 1;
    }
    if words.is_empty() {
        return String::new();
    }
    if words.len() == 1 && words[0] != "EOL" {
        return words.remove(0);
    }
    format!("(({}))", words.join(" "))
}

/// The `WordsStyle` name for a slot, the inverse of [`style_slot`].
/// The word Notepad++ writes in a `<Global>` attribute for a switch.
fn yes_no(yes: bool) -> &'static str {
    if yes {
        "yes"
    } else {
        "no"
    }
}

/// The middle word of a folding list's name.
fn set_prefix(set: FoldSet) -> &'static str {
    match set {
        FoldSet::Code1 => "code1",
        FoldSet::Code2 => "code2",
        FoldSet::Comment => "comment",
    }
}

/// The last word of a folding list's name.
fn side_name(side: FoldSide) -> &'static str {
    match side {
        FoldSide::Open => "open",
        FoldSide::Middle => "middle",
        FoldSide::Close => "close",
    }
}

fn slot_name(slot: usize) -> String {
    match slot {
        slot::DEFAULT => "DEFAULT".into(),
        slot::COMMENT => "COMMENTS".into(),
        slot::LINE_COMMENT => "LINE COMMENTS".into(),
        slot::NUMBER => "NUMBERS".into(),
        // The name a 2.1 file carries, and the one Notepad++ reads back: the
        // single `OPERATORS` belongs to the oldest format.
        slot::OPERATOR => "OPERATORS1".into(),
        other if (slot::KEYWORD1..slot::KEYWORD1 + 8).contains(&other) => {
            format!("KEYWORDS{}", other - slot::KEYWORD1 + 1)
        }
        other if (slot::DELIMITER1..slot::DELIMITER1 + 8).contains(&other) => {
            format!("DELIMITERS{}", other - slot::DELIMITER1 + 1)
        }
        _ => "DEFAULT".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <UserLang name="Logfile" ext="log txt" udlVersion="2.1">
        <Settings>
            <Global caseIgnored="yes" />
        </Settings>
        <KeywordLists>
            <Keywords name="Comments">00# 01 02 03/* 04*/</Keywords>
            <Keywords name="Operators1">- + = &gt; &lt; [ ]</Keywords>
            <Keywords name="Delimiters">00&quot; 01\ 02&quot; 03' 04\ 05'</Keywords>
            <Keywords name="Keywords1">ERROR WARN</Keywords>
            <Keywords name="Keywords2">started stopped</Keywords>
        </KeywordLists>
        <Styles>
            <WordsStyle name="DEFAULT" fgColor="D4D4D4" />
            <WordsStyle name="COMMENTS" fgColor="6A9955" />
            <WordsStyle name="KEYWORDS1" fgColor="F44747" />
            <WordsStyle name="DELIMITERS1" fgColor="CE9178" />
        </Styles>
    </UserLang>
</NotepadPlus>
"#;

    fn sample() -> Udl {
        Udl::parse(SAMPLE).remove(0)
    }

    fn lex(udl: &Udl, text: &str) -> Vec<Style> {
        udl.lexer().lex_line(text, LexState::Normal).0
    }

    #[test]
    fn a_language_carries_its_name_and_extensions() {
        let udl = sample();
        assert_eq!(udl.name, "Logfile");
        assert_eq!(udl.extensions, vec!["log", "txt"]);
        assert!(udl.claims("LOG"));
        assert!(udl.claims(".txt"));
        assert!(!udl.claims("rs"));
    }

    #[test]
    fn case_ignored_flips_the_case_sensitivity() {
        assert!(!sample().case_sensitive);
        let text = SAMPLE.replace(r#"caseIgnored="yes""#, r#"caseIgnored="no""#);
        assert!(Udl::parse(&text).remove(0).case_sensitive);
    }

    #[test]
    fn a_language_with_no_global_element_respects_case() {
        let text = r#"<UserLang name="X" ext="x"><KeywordLists /></UserLang>"#;
        assert!(Udl::parse(text).remove(0).case_sensitive);
    }

    #[test]
    fn the_comment_slots_split_into_line_and_block_markers() {
        let udl = sample();
        assert_eq!(
            udl.line_comment,
            Some(LineComment {
                opens: vec!["#".to_string()],
                continues: Vec::new(),
                closes: Vec::new(),
            })
        );
        assert_eq!(
            udl.block_comment,
            Some(("/*".to_string(), "*/".to_string()))
        );
        assert_eq!(udl.line_comment_at, LineCommentAt::Anywhere);
    }

    #[test]
    fn a_continue_string_is_not_a_second_marker() {
        // `01--` is not a second kind of comment: it is what carries the
        // comment onto the next line when a line ends with it.
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Comments">00// 01-- 02 03 04</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        let line = udl.line_comment.clone().expect("a line comment");
        assert_eq!(line.opens, vec!["//".to_string()]);
        assert_eq!(line.continues, vec!["--".to_string()]);
        assert!(line.closes.is_empty());
        assert!(udl.block_comment.is_none());
        // `--` at the head of a line does not start a comment of its own.
        assert_eq!(lex(&udl, "-- not a comment")[0], style::DEFAULT);
    }

    #[test]
    fn a_block_comment_is_read_from_the_third_and_fourth_slots() {
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Comments">00 01 02 03&lt;!-- 04--&gt;</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        assert_eq!(
            udl.block_comment,
            Some(("<!--".to_string(), "-->".to_string()))
        );
        assert!(udl.line_comment.is_none());
    }

    #[test]
    fn force_pure_lc_says_where_a_line_comment_may_start() {
        let text = r#"<UserLang name="X" ext="x">
            <Settings><Global forcePureLC="2" /></Settings>
            <KeywordLists><Keywords name="Comments">00# 01 02 03 04</Keywords></KeywordLists>
        </UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        assert_eq!(udl.line_comment_at, LineCommentAt::AfterSpace);
        // `a#b` is not a comment: only whitespace may stand before the marker.
        assert!(lex(&udl, "a#b").iter().all(|&s| s == style::DEFAULT));
        let styles = lex(&udl, "  # a heading");
        assert!(styles[2..].iter().all(|&s| s == style::COMMENT));

        // `forcePureLC="1"` is stricter still: the first column only.
        let strict = Udl::parse(&text.replace(r#"forcePureLC="2""#, r#"forcePureLC="1""#))
            .remove(0);
        assert_eq!(strict.line_comment_at, LineCommentAt::Start);
        assert!(lex(&strict, "  # x").iter().all(|&s| s == style::DEFAULT));
        assert_eq!(lex(&strict, "# x")[0], style::COMMENT);
    }


    #[test]
    fn the_operator_list_is_unescaped() {
        let udl = sample();
        assert!(udl.operators.contains(&'>'));
        assert!(udl.operators.contains(&'<'));
        assert!(udl.operators.contains(&'='));
        assert!(!udl.operators.contains(&' '));
    }

    #[test]
    fn both_operator_lists_of_a_current_file_become_one() {
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Operators1">+ -</Keywords>
            <Keywords name="Operators2">* / +</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        // Merged in the order they were read, and a character in both lists is
        // not listed twice.
        assert_eq!(udl.operators, vec!['+', '-', '*', '/']);
        let styles = lex(&udl, "a*b");
        assert_eq!(styles[1], style::OPERATOR);
    }

    #[test]
    fn the_single_list_of_an_old_file_is_read_the_same_way() {
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Operators">^ ~</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        assert_eq!(udl.operators, vec!['^', '~']);
    }

    #[test]
    fn the_operator_colour_is_read_from_either_list() {
        let text = r#"<UserLang name="X" ext="x">
            <KeywordLists><Keywords name="Operators1">+</Keywords></KeywordLists>
            <Styles><WordsStyle name="OPERATORS2" fgColor="569CD6" /></Styles>
        </UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        assert_eq!(udl.colours[slot::OPERATOR], Some(Rgb8::new(0x56, 0x9C, 0xD6)));
    }

    #[test]
    fn the_delimiter_slots_pair_up() {
        let udl = sample();
        let pair = |pair: usize, open: &str, escape: &str, close: &str| Delimiter {
            pair,
            opens: vec![open.to_string()],
            escapes: vec![escape.to_string()],
            closes: vec![close.to_string()],
        };
        assert_eq!(
            udl.delimiters,
            vec![
                pair(0, "\"", "\\", "\""),
                pair(1, "'", "\\", "'"),
            ]
        );
    }

    #[test]
    fn the_keyword_groups_are_separate() {
        let udl = sample();
        assert_eq!(
            udl.keywords[0],
            vec![Keyword::word("ERROR"), Keyword::word("WARN")]
        );
        assert_eq!(
            udl.keywords[1],
            vec![Keyword::word("started"), Keyword::word("stopped")]
        );
        assert!(udl.keywords[2].is_empty());
    }

    #[test]
    fn the_colours_land_in_their_slots() {
        let udl = sample();
        assert_eq!(udl.colour(slot::DEFAULT), Some(Rgb8::new(0xd4, 0xd4, 0xd4)));
        assert_eq!(udl.colour(slot::COMMENT), Some(Rgb8::new(0x6a, 0x99, 0x55)));
        assert_eq!(udl.colour(slot::KEYWORD1), Some(Rgb8::new(0xf4, 0x47, 0x47)));
        assert_eq!(udl.colour(slot::DELIMITER1), Some(Rgb8::new(0xce, 0x91, 0x78)));
        assert_eq!(udl.colour(slot::NUMBER), None);
    }

    #[test]
    fn a_hex_colour_needs_exactly_six_digits() {
        assert_eq!(Rgb8::from_hex("FFFFFF"), Some(Rgb8::new(255, 255, 255)));
        assert_eq!(Rgb8::from_hex("00ff00"), Some(Rgb8::new(0, 255, 0)));
        assert_eq!(Rgb8::from_hex("FFF"), None);
        assert_eq!(Rgb8::from_hex("#FFFFFF"), None);
        assert_eq!(Rgb8::from_hex("GGGGGG"), None);
        assert_eq!(Rgb8::from_hex(""), None);
    }

    #[test]
    fn luminance_weights_green_above_blue() {
        assert_eq!(Rgb8::new(0, 0, 0).luminance(), 0);
        assert_eq!(Rgb8::new(255, 255, 255).luminance(), 255);
        assert!(Rgb8::new(0, 255, 0).luminance() > Rgb8::new(0, 0, 255).luminance());
    }

    #[test]
    fn keywords_are_coloured_by_their_group() {
        let udl = sample();
        let styles = lex(&udl, "ERROR started");
        assert_eq!(styles[0], style::UDL_KEYWORD1);
        assert_eq!(styles[6], style::UDL_KEYWORD2);
    }

    #[test]
    fn keywords_ignore_case_when_the_language_does() {
        let udl = sample();
        assert_eq!(lex(&udl, "error")[0], style::UDL_KEYWORD1);
        let text = SAMPLE.replace(r#"caseIgnored="yes""#, r#"caseIgnored="no""#);
        let strict = Udl::parse(&text).remove(0);
        assert_eq!(lex(&strict, "error")[0], style::DEFAULT);
        assert_eq!(lex(&strict, "ERROR")[0], style::UDL_KEYWORD1);
    }

    /// A language whose first keyword group is `list` under `prefix`.
    ///
    /// Written out rather than built by hand so that every phrase test goes
    /// through the reader, which is half of what this pass changed: a definition
    /// read wrong would otherwise be tested against a definition built right.
    fn group(prefix: bool, list: &str) -> Udl {
        let text = format!(
            concat!(
                r#"<NotepadPlus><UserLang name="Phrases" ext="ph" udlVersion="2.1">"#,
                r#"<Settings><Global caseIgnored="yes" /><Prefix Keywords1="{}" /></Settings>"#,
                r#"<KeywordLists><Keywords name="Keywords1">{}</Keywords></KeywordLists>"#,
                r#"</UserLang></NotepadPlus>"#,
            ),
            if prefix { "yes" } else { "no" },
            list
        );
        Udl::parse(&text).remove(0)
    }

    #[test]
    fn a_multi_part_keyword_needs_every_part_and_they_are_joined_by_spaces() {
        let udl = group(false, r#""else if""#);
        assert_eq!(
            udl.keywords[0],
            vec![Keyword {
                parts: vec!["else".to_string(), "if".to_string()],
                across_lines: true,
            }]
        );
        // The whole phrase is one keyword, whatever separates the two words.
        for text in ["else if", "else   if", "else\tif"] {
            let styles = lex(&udl, text);
            assert!(styles.iter().all(|&s| s == style::UDL_KEYWORD1), "{text:?}");
        }
        // Half of it is default text, because neither word is a keyword of its
        // own -- which is what the manual says and the reason a phrase exists.
        for text in ["else", "if", "else iffy", "else(if"] {
            let styles = lex(&udl, text);
            assert!(styles.iter().all(|&s| s == style::DEFAULT), "{text:?}");
        }
    }

    #[test]
    fn a_single_quoted_phrase_is_the_same_one_line_at_a_time() {
        let udl = group(false, "'else if'");
        assert!(!udl.keywords[0][0].across_lines);
        assert!(lex(&udl, "else if").iter().all(|&s| s == style::UDL_KEYWORD1));
        // The reference lets a double-quoted phrase be split by a line break and
        // a single-quoted one not. This lexer is handed one line at a time and
        // cannot see the second half, so both spellings stop at the line's end;
        // the gap is named in the module documentation rather than left to be
        // discovered.
        let mut lexer = udl.lexer();
        let (styles, state) = lexer.lex_line("else", LexState::Normal);
        assert_eq!(state, LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::DEFAULT));
        let (styles, state) = lexer.lex_line("if", state);
        assert_eq!(state, LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::DEFAULT));
    }

    #[test]
    fn prefix_mode_carries_a_phrase_over_the_word_that_follows_it() {
        let udl = group(true, r#""else if""#);
        // The manual's words: "the next word will be highlighted too".
        let styles = lex(&udl, "else if then x");
        assert!(
            styles[..12].iter().all(|&s| s == style::UDL_KEYWORD1),
            "{styles:?}"
        );
        assert_eq!(styles[13], style::DEFAULT);
        // A phrase with nothing after it is still the phrase.
        let styles = lex(&udl, "else if");
        assert!(styles.iter().all(|&s| s == style::UDL_KEYWORD1));
        // And the group's plain words keep their own prefix rule.
        let udl = group(true, "iffy if");
        let styles = lex(&udl, "iffiest");
        assert_eq!(styles[0], style::UDL_KEYWORD1);
        assert_eq!(styles[1], style::UDL_KEYWORD1);
        assert_eq!(styles[3], style::DEFAULT);
    }

    #[test]
    fn a_phrase_keeps_its_quoting_when_the_definition_is_written_back() {
        let set = UdlSet::parse(
            r#"<UserLang name="P" ext="p"><KeywordLists>
            <Keywords name="Keywords1">else "else if" 'else  if' end</Keywords>
            </KeywordLists></UserLang>"#,
        );
        let text = set.render();
        // The two spellings stay apart: one may cross a line, the other may not.
        // The quotes themselves go through the XML escape, which is what makes
        // the element's own text carry them at all.
        assert!(
            text.contains(
                "else &quot;else if&quot; &apos;else if&apos; end"
            ),
            "{text}"
        );
        assert_eq!(UdlSet::parse(&text), set);
    }

    /// A language whose `KeywordLists` are `lists` and whose decimal separator
    /// is `separator`.
    fn numbered(separator: u8, lists: &[(&str, &str)]) -> Udl {
        let body: String = lists
            .iter()
            .map(|(name, words)| format!(r#"<Keywords name="{name}">{words}</Keywords>"#))
            .collect();
        let text = format!(
            concat!(
                r#"<NotepadPlus><UserLang name="Numbers" ext="nb" udlVersion="2.1">"#,
                r#"<Settings><Global caseIgnored="yes" decimalSeparator="{}" /></Settings>"#,
                r#"<KeywordLists>{}</KeywordLists></UserLang></NotepadPlus>"#,
            ),
            separator, body
        );
        Udl::parse(&text).remove(0)
    }

    /// Whether every character of `text` is part of a number.
    fn number(udl: &Udl, text: &str) -> bool {
        let styles = lex(udl, text);
        !styles.is_empty() && styles.iter().all(|&s| s == style::NUMBER)
    }

    #[test]
    fn the_seven_number_lists_are_read_by_their_own_names() {
        let udl = numbered(
            2,
            &[
                ("Numbers, prefix1", "B O D"),
                ("Numbers, prefix2", "0x"),
                ("Numbers, extras1", "A B C D E F"),
                ("Numbers, extras2", "a b c"),
                ("Numbers, suffix1", "'H"),
                ("Numbers, suffix2", "€ $"),
                ("Numbers, range", "- :: --&gt;"),
            ],
        );
        assert_eq!(udl.numbers.prefix1, vec!["B", "O", "D"]);
        assert_eq!(udl.numbers.prefix2, vec!["0x"]);
        assert_eq!(udl.numbers.extras1, vec!["A", "B", "C", "D", "E", "F"]);
        assert_eq!(udl.numbers.extras2, vec!["a", "b", "c"]);
        assert_eq!(udl.numbers.suffix1, vec!["'H"]);
        assert_eq!(udl.numbers.suffix2, vec!["€", "$"]);
        assert_eq!(udl.numbers.range, vec!["-", "::", "-->"]);
        assert_eq!(udl.numbers.separator, Decimal::Both);
        // A definition that names no separator is a dot one, and a code out of
        // range leaves the default alone rather than guessing.
        assert_eq!(numbered(0, &[]).numbers.separator, Decimal::Dot);
        assert_eq!(numbered(9, &[]).numbers.separator, Decimal::Dot);
        assert_eq!(Decimal::Both.code(), 2);
    }

    #[test]
    fn the_reference_examples_of_a_prefixed_number_are_numbers() {
        // Prefix 1 accepts digits only; prefix 2 accepts extras1 as well.
        let one = numbered(0, &[("Numbers, prefix1", "B O D")]);
        for text in ["B1011", "O12345670", "D1234567890"] {
            assert!(number(&one, text), "{text}");
        }
        for text in ["B", "Bx", "B1011x"] {
            assert!(!number(&one, text), "{text}");
        }
        let two = numbered(
            0,
            &[
                ("Numbers, prefix2", "0x"),
                ("Numbers, extras1", "A B C D E F a b c d e f"),
            ],
        );
        for text in ["0x1234", "0xABC", "0xdeadbeef"] {
            assert!(number(&two, text), "{text}");
        }
        for text in ["0x", "0xyz"] {
            assert!(!number(&two, text), "{text}");
        }
    }

    #[test]
    fn the_reference_examples_of_a_suffixed_number_are_numbers() {
        let one = numbered(
            0,
            &[
                ("Numbers, suffix1", "'H"),
                ("Numbers, extras2", "A B C D E F"),
            ],
        );
        for text in ["1234567890ABCDEF'H", "ABC'H", "123'H"] {
            assert!(number(&one, text), "{text}");
        }
        // An extra character with no suffix after it is not a number.
        assert!(!number(&one, "ABC"), "a bare extra is not a number");
        let two = numbered(0, &[("Numbers, suffix2", "B O D €")]);
        for text in ["1011B", "01234567O", "0123456789D", "100€"] {
            assert!(number(&two, text), "{text}");
        }
        // After a suffix2 only a range marker may follow.
        assert!(!number(&two, "1011BX"), "nothing may follow a suffix2");
    }

    #[test]
    fn a_range_marker_joins_two_numbers_and_its_longest_spelling_wins() {
        for (marker, text) in [
            ("-", "100-200"),
            ("::", "200::300"),
            ("--&gt;", "300-->400"),
        ] {
            let udl = numbered(0, &[("Numbers, range", marker)]);
            assert!(number(&udl, text), "{marker} {text}");
        }
        // Only one range per number, and only where the definition allows one.
        assert!(!number(&numbered(0, &[("Numbers, range", "-")]), "1-2-3"));
        // What ends a number is the language's own list of punctuation: with `-`
        // as an operator the two numbers are coloured and the marker between them
        // is punctuation, and without it the first number cannot end and is lost
        // -- which is what the reference's reader answers too, its operator list
        // being one of the twelve lists it stops at.
        let dashed = numbered(0, &[("Operators1", "-")]);
        assert_eq!(
            lex(&dashed, "100-200"),
            vec![
                style::NUMBER,
                style::NUMBER,
                style::NUMBER,
                style::OPERATOR,
                style::NUMBER,
                style::NUMBER,
                style::NUMBER
            ]
        );
        assert_eq!(
            lex(&numbered(0, &[]), "100-200"),
            vec![
                style::DEFAULT,
                style::DEFAULT,
                style::DEFAULT,
                style::DEFAULT,
                style::NUMBER,
                style::NUMBER,
                style::NUMBER
            ]
        );
    }

    #[test]
    fn a_fraction_is_written_with_the_separator_the_language_names() {
        let dot = numbered(0, &[]);
        assert!(number(&dot, "3.5"));
        assert!(!number(&dot, "3,5"));
        let comma = numbered(1, &[]);
        assert!(number(&comma, "3,5"));
        assert!(!number(&comma, "3.5"));
        let both = numbered(2, &[]);
        assert!(number(&both, "3.5") && number(&both, "3,5"));
        // One separator per number: the second one starts something else, which
        // is what keeps a version number from being one enormous number.
        assert!(!number(&both, "1.2.3"));
        // And a fraction with no whole part is still a number.
        for text in [".5", ",25"] {
            assert!(number(&both, text), "{text}");
        }
    }

    #[test]
    fn an_exponent_is_read_only_where_it_carries_a_number() {
        let udl = numbered(0, &[]);
        for text in ["1e10", "1E-5", "2.5e+3"] {
            assert!(number(&udl, text), "{text}");
        }
        for text in ["1e", "1ee5", "1e+"] {
            assert!(!number(&udl, text), "{text}");
        }
    }

    #[test]
    fn a_number_stops_where_markup_starts_and_never_runs_into_a_word() {
        // A delimiter opening right behind a number ends it, so the number is
        // coloured rather than lost to the string that follows it.
        let styles = lex(&sample(), "1.5\"x\"");
        assert_eq!(styles[..3], [style::NUMBER; 3]);
        assert_eq!(styles[3], style::UDL_DELIMITER1);
        // An underscore is not part of a number, whatever the old loose run said.
        let udl = numbered(0, &[]);
        assert!(!number(&udl, "1_000"));
        // A signed number is one where no digit stands before the sign.
        let styles = lex(&udl, "x -1");
        assert_eq!(styles[0], style::DEFAULT);
        assert_eq!(styles[2], style::NUMBER);
        assert_eq!(styles[3], style::NUMBER);
    }

    #[test]
    fn the_number_lists_survive_a_write_and_a_read() {
        let set = UdlSet::parse(
            r#"<UserLang name="N" ext="n">
            <Settings><Global caseIgnored="no" decimalSeparator="1" /></Settings>
            <KeywordLists>
            <Keywords name="Numbers, prefix1">B O</Keywords>
            <Keywords name="Numbers, prefix2">0x</Keywords>
            <Keywords name="Numbers, extras1">A F</Keywords>
            <Keywords name="Numbers, extras2">a f</Keywords>
            <Keywords name="Numbers, suffix1">'H</Keywords>
            <Keywords name="Numbers, suffix2">EUR</Keywords>
            <Keywords name="Numbers, range">-</Keywords>
            </KeywordLists></UserLang>"#,
        );
        let text = set.render();
        assert!(text.contains(r#"decimalSeparator="1""#), "{text}");
        assert!(
            text.contains(r#"<Keywords name="Numbers, suffix1">&apos;H</Keywords>"#),
            "{text}"
        );
        assert_eq!(UdlSet::parse(&text), set);
    }

    #[test]
    fn a_line_comment_runs_to_the_end() {
        let udl = sample();
        let styles = lex(&udl, "x = 1 # ERROR");
        assert_eq!(styles[0], style::DEFAULT);
        assert!(styles[6..].iter().all(|&s| s == style::COMMENT));
    }

    #[test]
    fn a_block_comment_closes_on_the_same_line() {
        let udl = sample();
        let styles = lex(&udl, "a /* b */ c");
        assert_eq!(styles[0], style::DEFAULT);
        assert_eq!(styles[2], style::COMMENT);
        assert_eq!(styles[8], style::COMMENT);
        assert_eq!(styles[10], style::DEFAULT);
    }

    #[test]
    fn a_block_comment_carries_across_lines() {
        let udl = sample();
        let mut lexer = udl.lexer();
        let (styles, state) = lexer.lex_line("a /* b", LexState::Normal);
        assert_eq!(state, LexState::Udl(0));
        assert_eq!(styles[2], style::COMMENT);

        let (styles, state) = lexer.lex_line("still", state);
        assert_eq!(state, LexState::Udl(0));
        assert!(styles.iter().all(|&s| s == style::COMMENT));

        let (styles, state) = lexer.lex_line("end */ x", state);
        assert_eq!(state, LexState::Normal);
        assert_eq!(styles[5], style::COMMENT);
        assert_eq!(styles[7], style::DEFAULT);
    }

    #[test]
    fn a_delimiter_is_coloured_by_its_pair() {
        let udl = sample();
        let styles = lex(&udl, r#"a "b" c"#);
        assert_eq!(styles[2], style::UDL_DELIMITER1);
        assert_eq!(styles[4], style::UDL_DELIMITER1);
        let styles = lex(&udl, "a 'b' c");
        assert_eq!(styles[2], style::UDL_DELIMITER2);
    }

    #[test]
    fn a_delimiter_carries_across_lines() {
        let udl = sample();
        let mut lexer = udl.lexer();
        let (styles, state) = lexer.lex_line(r#"s = "abc"#, LexState::Normal);
        // Construct 0 is the block comment, so the first delimiter pair is 1.
        assert_eq!(state, LexState::Udl(1));
        assert_eq!(styles[4], style::UDL_DELIMITER1);

        let (styles, state) = lexer.lex_line(r#"def""#, state);
        assert_eq!(state, LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::UDL_DELIMITER1));
    }

    #[test]
    fn a_delimiter_beats_a_line_comment_at_the_same_position() {
        // `#` is the comment marker and `"` a delimiter, so a `#` inside a
        // string is part of the string.
        let udl = sample();
        let styles = lex(&udl, r#""a # b" c"#);
        assert!(styles[..7].iter().all(|&s| s == style::UDL_DELIMITER1));
        assert_eq!(styles[8], style::DEFAULT);
    }

    #[test]
    fn a_longer_opening_marker_wins() {
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Delimiters">00""" 02""" 03" 05"</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        let styles = lex(&udl, r#"a """b""" c"#);
        // The triple quote is construct 0, the single quote construct 1.
        assert_eq!(styles[2], style::UDL_DELIMITER1);
        assert_eq!(styles[4], style::UDL_DELIMITER1);
        assert_eq!(styles[7], style::UDL_DELIMITER1);
    }

    #[test]
    fn a_delimiter_with_no_close_runs_to_the_end_of_the_line() {
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Delimiters">00;</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        let mut lexer = udl.lexer();
        let (styles, state) = lexer.lex_line("a ; b", LexState::Normal);
        assert_eq!(state, LexState::Normal);
        assert!(styles[2..].iter().all(|&s| s == style::UDL_DELIMITER1));
    }

    #[test]
    fn a_backslash_escapes_the_close_marker() {
        let udl = sample();
        let styles = lex(&udl, r#""a\"b" c"#);
        assert_eq!(styles[5], style::UDL_DELIMITER1);
        assert_eq!(styles[7], style::DEFAULT);
    }

    /// The global and keyword lists of the Markdown language Notepad++ ships,
    /// verbatim: `forcePureLC="2"` is a `#` only after whitespace, `02((EOL))`
    /// closes the line comment at a line ending, and the delimiters are the
    /// seven pairs that remain.
    const MARKDOWN: &str = r#"<UserLang name="Markdown" ext="md">
        <Settings>
            <Global caseIgnored="yes" allowFoldOfComments="no" foldCompact="no" forcePureLC="2" decimalSeparator="0" />
        </Settings>
        <KeywordLists>
            <Keywords name="Comments">00# 01 02((EOL)) 03&lt;!-- 04--&gt;</Keywords>
            <Keywords name="Delimiters">00![ 00[ 01\ 02] 02] 03``` 03` 03~~~ 04\ 05``` 05((EOL `)) 05~~~ 06*** 07\ 08((EOL ***)) 09** 10\ 11((EOL **)) 12* 13\ 14((EOL *)) 15** 16\ 17((EOL **)) 18* 19\ 20((EOL *)) 21 22 23</Keywords>
        </KeywordLists></UserLang>"#;

    #[test]
    fn a_slot_holds_more_than_one_marker() {
        let udl = Udl::parse(MARKDOWN).remove(0);
        // Seven pairs are defined and the empty eighth is left out.
        let pairs: Vec<usize> = udl.delimiters.iter().map(|pair| pair.pair).collect();
        assert_eq!(pairs, vec![0, 1, 2, 3, 4, 5, 6]);
        // Two openings, one escape and two closings, in the order written.
        assert_eq!(udl.delimiters[0].opens, vec!["![".to_string(), "[".to_string()]);
        assert_eq!(udl.delimiters[0].escapes, vec!["\\".to_string()]);
        assert_eq!(udl.delimiters[0].closes, vec!["]".to_string(), "]".to_string()]);
        assert_eq!(
            udl.delimiters[1].opens,
            vec!["```".to_string(), "`".to_string(), "~~~".to_string()]
        );
        // `((EOL `))` is a group: the three line endings and a backtick.
        assert_eq!(
            udl.delimiters[1].closes,
            vec![
                "```".to_string(),
                "\r\n".to_string(),
                "\n".to_string(),
                "\r".to_string(),
                "`".to_string(),
                "~~~".to_string(),
            ]
        );
    }

    #[test]
    fn a_pair_is_coloured_by_its_own_slot() {
        let udl = Udl::parse(MARKDOWN).remove(0);
        // `*a*` is the fifth pair, so it is drawn in the fifth style.
        let styles = lex(&udl, "x *a* y");
        assert_eq!(styles[2], style::UDL_DELIMITER5);
        assert_eq!(styles[4], style::UDL_DELIMITER5);
        assert_eq!(styles[5], style::DEFAULT);
        // `**a**` is the fourth, which wins over the fifth at the same place.
        let styles = lex(&udl, "x **a** y");
        assert_eq!(styles[2], style::UDL_DELIMITER4);
        assert_eq!(styles[6], style::UDL_DELIMITER4);
    }

    #[test]
    fn a_close_that_holds_a_line_ending_ends_the_span_there() {
        let udl = Udl::parse(MARKDOWN).remove(0);
        let mut lexer = udl.lexer();
        // Emphasis that is never closed stops at the end of the line: the
        // pair's close list holds the line endings, so the next line starts
        // outside the span rather than coloured to its end.
        let (styles, state) = lexer.lex_line("a *b", LexState::Normal);
        assert_eq!(state, LexState::Normal);
        assert!(styles[2..].iter().all(|&s| s == style::UDL_DELIMITER5));
        let (styles, state) = lexer.lex_line("c d", state);
        assert_eq!(state, LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::DEFAULT));
    }

    #[test]
    fn an_escape_marker_escapes_only_inside_its_own_pair() {
        let udl = Udl::parse(MARKDOWN).remove(0);
        // `\*` does not close the emphasis, because the pair lists `\`.
        let styles = lex(&udl, r"*a\*b*");
        assert!(styles.iter().all(|&s| s == style::UDL_DELIMITER5));
        // A pair whose escape slot is empty has no escaping at all, so the
        // backslash there is an ordinary character and the quote after it
        // closes the span.
        let plain = Udl::parse(
            r#"<UserLang name="X" ext="x"><KeywordLists>
                <Keywords name="Delimiters">00" 02"</Keywords>
            </KeywordLists></UserLang>"#,
        )
        .remove(0);
        let styles = lex(&plain, r#""a\"b"#);
        assert_eq!(styles[3], style::UDL_DELIMITER1);
        assert_eq!(styles[4], style::DEFAULT);
    }

    #[test]
    fn the_markdown_line_comment_is_a_heading_only_after_whitespace() {
        let udl = Udl::parse(MARKDOWN).remove(0);
        assert_eq!(udl.line_comment_at, LineCommentAt::AfterSpace);
        let line = udl.line_comment.clone().expect("a line comment");
        assert_eq!(line.opens, vec!["#".to_string()]);
        assert!(line.continues.is_empty());
        // `02((EOL))` is the three line endings: the comment ends with the line.
        assert_eq!(line.closes, vec!["\r\n", "\n", "\r"]);
        assert_eq!(
            udl.block_comment,
            Some(("<!--".to_string(), "-->".to_string()))
        );
        // A heading, not a word with a hash in it.
        assert_eq!(lex(&udl, "# Title")[0], style::COMMENT);
        assert!(lex(&udl, "cue#tag").iter().all(|&s| s == style::DEFAULT));
        // The comment never carries onto the next line: there is no continue
        // string, so the line below starts outside it.
        let mut lexer = udl.lexer();
        let (styles, state) = lexer.lex_line("# Title", LexState::Normal);
        assert_eq!(state, LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::COMMENT));
    }

    #[test]
    fn a_continue_string_carries_the_comment_onto_the_next_line() {
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Comments">00# 01\ 02 03 04</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        let mut lexer = udl.lexer();
        // A line ending with the continue string leaves the next line inside
        // the comment, whatever that line holds.
        let (styles, state) = lexer.lex_line("# a comment \\", LexState::Normal);
        assert_eq!(state, LexState::UdlLineComment);
        assert!(styles.iter().all(|&s| s == style::COMMENT));
        let (styles, state) = lexer.lex_line("still comment", state);
        assert_eq!(state, LexState::Normal);
        assert!(styles.iter().all(|&s| s == style::COMMENT));
        // And a line without the marker ends the comment with itself.
        let (styles, state) = lexer.lex_line("code # tail", LexState::Normal);
        assert_eq!(state, LexState::Normal);
        assert_eq!(styles[0], style::DEFAULT);
        assert!(styles[5..].iter().all(|&s| s == style::COMMENT));
    }

    #[test]
    fn a_line_comment_ends_at_its_close_marker() {
        // The rare shape the close slot exists for: a comment that stops
        // before the end of the line and gives the rest of the line back.
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Comments">00%% 01 02%%&gt; 03 04</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        let styles = lex(&udl, "%% hidden %%> 42");
        assert_eq!(styles[0], style::COMMENT);
        assert_eq!(styles[12], style::COMMENT);
        assert_eq!(styles[13], style::DEFAULT);
        // `42` after the close marker is a number again, not comment text.
        assert!(styles[14..].iter().all(|&s| s == style::NUMBER));
    }

    #[test]
    fn a_prefix_group_matches_the_start_of_a_word() {
        let text = r#"<UserLang name="X" ext="x">
            <Settings><Prefix Keywords1="yes" Keywords2="no" /></Settings>
            <KeywordLists>
                <Keywords name="Keywords1">if</Keywords>
                <Keywords name="Keywords2">else</Keywords>
            </KeywordLists>
        </UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        assert_eq!(udl.keyword_prefix, [true, false, false, false, false, false, false, false]);
        // `if` is a prefix, so it colours the head of `iffy` and leaves the rest.
        let styles = lex(&udl, "iffy");
        assert_eq!(styles[0], style::UDL_KEYWORD1);
        assert_eq!(styles[2], style::DEFAULT);
        // `else` is not a prefix, so `elsewhere` is not the keyword.
        let styles = lex(&udl, "elsewhere");
        assert!(styles.iter().all(|&s| s == style::DEFAULT));
        assert_eq!(lex(&udl, "else")[0], style::UDL_KEYWORD2);
    }

    #[test]
    fn the_longest_prefix_wins_and_case_still_counts() {
        let text = r#"<UserLang name="X" ext="x">
            <Settings><Global caseIgnored="yes" /><Prefix Keywords1="yes" /></Settings>
            <KeywordLists><Keywords name="Keywords1">if iff</Keywords></KeywordLists>
        </UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        // All three characters of `iff` are the keyword, not the two of `if`.
        let styles = lex(&udl, "iffy");
        assert_eq!(styles[2], style::UDL_KEYWORD1);
        assert_eq!(styles[3], style::DEFAULT);
        // The language ignores case, so a capitalised stem is the same word.
        assert_eq!(lex(&udl, "IFFY")[2], style::UDL_KEYWORD1);
    }

    #[test]
    fn an_older_file_names_its_prefixes_words() {
        // Before 2.0 the groups were `words1`..`words4`.
        let text = r#"<UserLang name="X" ext="x" udlVersion="1.0">
            <Settings><Prefix words2="yes" /></Settings>
            <KeywordLists>
                <Keywords name="Keywords1">a</Keywords>
                <Keywords name="Keywords2">b</Keywords>
            </KeywordLists>
        </UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        assert!(udl.keyword_prefix[1]);
        assert!(!udl.keyword_prefix[0]);
        let styles = lex(&udl, "bee");
        assert_eq!(styles[0], style::UDL_KEYWORD2);
        assert_eq!(styles[1], style::DEFAULT);
    }

    #[test]
    fn a_prefix_group_round_trips_through_the_written_file() {
        let text = r#"<UserLang name="X" ext="x">
            <Settings><Prefix Keywords1="yes" /></Settings>
            <KeywordLists><Keywords name="Keywords1">if</Keywords></KeywordLists>
        </UserLang>"#;
        let set = UdlSet::parse(text);
        let written = set.render();
        assert!(written.contains(r#"<Prefix Keywords1="yes""#), "{written}");
        assert_eq!(UdlSet::parse(&written), set);
    }

    #[test]
    fn a_group_round_trips_through_the_written_file() {
        let set = UdlSet::parse(MARKDOWN);
        let text = set.render();
        assert!(text.contains("05((``` EOL ` ~~~))"), "{text}");
        assert!(text.contains("08((EOL ***))"), "{text}");
        assert!(text.contains("00((![ [)) 01\\ 02((] ]))"), "{text}");
        assert_eq!(UdlSet::parse(&text), set);
    }

    #[test]
    fn numbers_are_recognised() {
        let udl = sample();
        let styles = lex(&udl, "x = 42 + 3.5");
        assert_eq!(styles[4], style::NUMBER);
        assert_eq!(styles[5], style::NUMBER);
        assert_eq!(styles[10], style::NUMBER);
    }

    #[test]
    fn operators_are_recognised() {
        let udl = sample();
        let styles = lex(&udl, "a+b");
        assert_eq!(styles[1], style::OPERATOR);
        assert_eq!(styles[0], style::DEFAULT);
    }

    #[test]
    fn a_character_outside_every_list_is_plain() {
        let udl = sample();
        let styles = lex(&udl, "a~b");
        assert_eq!(styles[1], style::DEFAULT);
    }

    #[test]
    fn the_style_count_matches_the_character_count() {
        let udl = sample();
        for text in ["", "a", "héllo", "ERROR # x", r#""a b" c"#] {
            assert_eq!(lex(&udl, text).len(), text.chars().count(), "for {text:?}");
        }
    }

    #[test]
    fn an_empty_line_is_normal_state() {
        let udl = sample();
        let (styles, state) = udl.lexer().lex_line("", LexState::Normal);
        assert!(styles.is_empty());
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn a_language_with_nothing_defined_styles_nothing() {
        let udl = Udl::parse(r#"<UserLang name="X" ext="x" />"#).remove(0);
        let styles = lex(&udl, "fn main() { x }");
        assert!(styles.iter().all(|&s| s == style::DEFAULT));
    }

    #[test]
    fn several_languages_are_read_in_file_order() {
        let text = r#"<NotepadPlus>
            <UserLang name="A" ext="a" />
            <UserLang name="B" ext="b" />
        </NotepadPlus>"#;
        let set = UdlSet::parse(text);
        assert_eq!(set.len(), 2);
        assert_eq!(set.names(), vec!["A", "B"]);
    }

    #[test]
    fn a_language_with_no_name_is_left_out_and_reported() {
        let text = r#"<NotepadPlus>
            <UserLang name="A" ext="a" />
            <UserLang ext="b" />
            <UserLang name="   " ext="c" />
        </NotepadPlus>"#;
        let set = UdlSet::parse(text);
        // A nameless language cannot be picked from a menu or saved back, so it
        // is not one; the two are numbered as they stand in the file.
        assert_eq!(set.names(), vec!["A"]);
        assert_eq!(
            set.problems(),
            [
                "`<UserLang>` number 2 has no name",
                "`<UserLang>` number 3 has no name",
            ]
        );
        // What is written back holds the language and no sentence about the
        // rest: the file is a list of languages, not a report.
        assert!(set.render().contains(r#"<UserLang name="A""#), "{}", set.render());
        assert!(!set.render().contains("has no name"), "{}", set.render());
    }

    #[test]
    fn a_file_that_could_not_be_read_says_which_one() {
        let set = UdlSet::unreadable("userDefineLang.xml");
        assert!(set.is_empty());
        assert_eq!(set.problems(), ["userDefineLang.xml could not be read"]);
        // The name is the one the reader wrote, not the operating system's
        // complaint about it.
        assert_eq!(UdlSet::new().problems().len(), 0);
    }

    #[test]
    fn a_language_is_found_by_its_extension() {
        let set = UdlSet::parse(SAMPLE);
        assert_eq!(set.by_extension(Path::new("/tmp/a.log")), Some(0));
        assert_eq!(set.by_extension(Path::new("/tmp/a.TXT")), Some(0));
        assert_eq!(set.by_extension(Path::new("/tmp/a.rs")), None);
        assert_eq!(set.by_extension(Path::new("/tmp/a")), None);
    }

    #[test]
    fn the_first_language_claiming_an_extension_wins() {
        let text = r#"<NotepadPlus>
            <UserLang name="A" ext="x" />
            <UserLang name="B" ext="x" />
        </NotepadPlus>"#;
        let set = UdlSet::parse(text);
        assert_eq!(set.by_extension(Path::new("f.x")), Some(0));
    }

    #[test]
    fn a_language_is_found_by_its_name_ignoring_case() {
        let set = UdlSet::parse(SAMPLE);
        assert_eq!(set.by_name("logfile"), Some(0));
        assert_eq!(set.by_name("nope"), None);
    }

    #[test]
    fn adding_a_language_of_the_same_name_replaces_it() {
        let mut set = UdlSet::parse(SAMPLE);
        let mut replacement = sample();
        replacement.name = "Logfile".into();
        replacement.extensions = vec!["lg".into()];
        let index = set.add(replacement);
        assert_eq!(index, 0);
        assert_eq!(set.len(), 1);
        assert_eq!(set.get(0).map(|udl| udl.extensions.clone()), Some(vec!["lg".to_string()]));
    }

    #[test]
    fn adding_a_new_language_appends_it() {
        let mut set = UdlSet::parse(SAMPLE);
        let mut other = sample();
        other.name = "Other".into();
        assert_eq!(set.add(other), 1);
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn a_language_round_trips_through_the_written_file() {
        let set = UdlSet::parse(SAMPLE);
        let text = set.render();
        let back = UdlSet::parse(&text);
        assert_eq!(back, set);
    }

    #[test]
    fn the_written_file_is_what_notepad_plus_expects() {
        let set = UdlSet::parse(SAMPLE);
        let text = set.render();
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>\n"));
        assert!(text.contains(r#"<UserLang name="Logfile" ext="log txt" udlVersion="2.1">"#));
        assert!(text.contains(
            r#"<Global caseIgnored="yes" allowFoldOfComments="no" foldCompact="yes" forcePureLC="0" decimalSeparator="0" />"#
        ));
        // The seven number lists are written even when empty, which is what a
        // definition Notepad++ itself saved looks like.
        assert!(
            text.contains(r#"<Keywords name="Numbers, prefix1"></Keywords>"#),
            "{text}"
        );
        assert!(
            text.contains(r#"<Keywords name="Numbers, range"></Keywords>"#),
            "{text}"
        );
        assert!(text.contains(r#"<Keywords name="Comments">00# 03/* 04*/</Keywords>"#));
        // Every group says whether it is a prefix group, the way Notepad++
        // writes the element: eight attributes, `no` where nothing asked.
        assert!(
            text.contains(r#"<Prefix Keywords1="no" Keywords2="no" Keywords3="no""#),
            "{text}"
        );
        assert!(text.contains(r#"<Keywords name="Operators1">- + = &gt; &lt; [ ]</Keywords>"#));
        assert!(text.contains(r#"<Keywords name="Keywords1">ERROR WARN</Keywords>"#));
        assert!(text.contains(r#"<WordsStyle name="KEYWORDS1" fgColor="F44747" />"#));
        assert!(text.ends_with("</NotepadPlus>\n"));
    }

    #[test]
    fn an_empty_set_writes_an_empty_file() {
        let text = UdlSet::new().render();
        assert!(text.contains("<NotepadPlus>"));
        assert!(!text.contains("<UserLang"));
        assert!(UdlSet::parse(&text).is_empty());
    }

    #[test]
    fn one_language_can_be_written_out_on_its_own() {
        let mut set = UdlSet::parse(SAMPLE);
        let mut other = sample();
        other.name = "Other".into();
        set.add(other);
        let one = set.render_one(1).expect("a second language");
        // A file in the `userDefineLangs` folder is the same wrapper around one
        // `<UserLang>`: what comes back is a document another installation can
        // read, and none of the language beside it travels with it.
        assert!(one.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>"));
        assert!(one.ends_with("</NotepadPlus>\n"));
        assert_eq!(one.matches("<UserLang ").count(), 1);
        assert!(!one.contains("Logfile"), "{one}");
        assert_eq!(UdlSet::parse(&one).names(), vec!["Other"]);
        // An index the set does not hold writes nothing at all, so a caller with
        // a stale index cannot put an empty document over a real one.
        assert_eq!(set.render_one(2), None);
    }

    #[test]
    fn a_slot_name_reads_back_as_its_slot() {
        for index in 0..slot::COUNT {
            assert_eq!(style_slot(&slot_name(index)), Some(index), "for {index}");
        }
    }

    #[test]
    fn a_malformed_slot_entry_is_skipped() {
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Comments">xx// 0 00#</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        assert_eq!(
            udl.line_comment.map(|line| line.opens),
            Some(vec!["#".to_string()])
        );
    }

    #[test]
    fn a_keyword_group_outside_the_range_is_ignored() {
        let text = r#"<UserLang name="X" ext="x"><KeywordLists>
            <Keywords name="Keywords9">a</Keywords>
            <Keywords name="Keywords0">b</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        assert!(udl.keywords.iter().all(|group| group.is_empty()));
    }
    /// A language with a folding word on every side of every set.
    const FOLDS: &str = r#"<UserLang name="Blocks" ext="blk">
        <Settings>
            <Global caseIgnored="yes" allowFoldOfComments="no" foldCompact="yes" forcePureLC="0" decimalSeparator="0" />
        </Settings>
        <KeywordLists>
            <Keywords name="Comments">00# 01 02((EOL)) 03/* 04*/</Keywords>
            <Keywords name="Folders in code1, open">{ [</Keywords>
            <Keywords name="Folders in code1, middle">|</Keywords>
            <Keywords name="Folders in code1, close">} ]</Keywords>
            <Keywords name="Folders in code2, open">begin "if then"</Keywords>
            <Keywords name="Folders in code2, middle">elsif</Keywords>
            <Keywords name="Folders in code2, close">end "end if"</Keywords>
            <Keywords name="Folders in comment, open">@region</Keywords>
            <Keywords name="Folders in comment, middle">@next</Keywords>
            <Keywords name="Folders in comment, close">@end</Keywords>
        </KeywordLists>
        <Styles>
            <WordsStyle name="DELIMITERS1" fgColor="CE9178" nesting="67109120" />
            <WordsStyle name="COMMENTS" nesting="67108864" />
        </Styles>
    </UserLang>"#;

    #[test]
    fn the_nine_folding_lists_split_into_three_sets_of_three() {
        let udl = Udl::parse(FOLDS).remove(0);
        // Both spellings land in the same place: a bare word is a keyword, and a
        // quoted one is a phrase.
        assert_eq!(
            udl.folding.code1.open,
            vec![Keyword::word("{"), Keyword::word("[")]
        );
        assert_eq!(udl.folding.code1.middle, vec![Keyword::word("|")]);
        assert_eq!(
            udl.folding.code1.close,
            vec![Keyword::word("}"), Keyword::word("]")]
        );
        assert_eq!(
            udl.folding.code2.open,
            vec![
                Keyword::word("begin"),
                Keyword {
                    parts: vec!["if".into(), "then".into()],
                    across_lines: true,
                },
            ]
        );
        assert_eq!(udl.folding.code2.middle, vec![Keyword::word("elsif")]);
        assert_eq!(udl.folding.comment.open, vec![Keyword::word("@region")]);
        assert_eq!(udl.folding.comment.middle, vec![Keyword::word("@next")]);
        assert_eq!(udl.folding.comment.close, vec![Keyword::word("@end")]);
        // Neither switch was written "yes", and the file says so.
        assert!(!udl.fold_comments);
        assert!(udl.fold_compact);
    }

    #[test]
    fn an_older_definition_names_one_folder_pair() {
        // A 1.0 file has `Folder+` and `Folder-` and no middle, and the two sit
        // where the reference's mapping puts them: code 1's open and close.
        let text = r#"<UserLang name="Old" ext="old"><KeywordLists>
            <Keywords name="Folder+">{</Keywords>
            <Keywords name="Folder-">}</Keywords>
        </KeywordLists></UserLang>"#;
        let udl = Udl::parse(text).remove(0);
        assert_eq!(udl.folding.code1.open, vec![Keyword::word("{")]);
        assert_eq!(udl.folding.code1.close, vec![Keyword::word("}")]);
        assert!(udl.folding.code2.is_empty());
    }

    #[test]
    fn a_folding_definition_survives_a_read_and_a_write() {
        let udl = Udl::parse(FOLDS).remove(0);
        let text = UdlSet::parse(FOLDS).render();
        assert!(
            text.contains(r#"<Keywords name="Folders in code2, open">begin &quot;if then&quot;</Keywords>"#),
            "{text}"
        );
        assert!(text.contains(
            r#"<Global caseIgnored="yes" allowFoldOfComments="no" foldCompact="yes""#
        ));
        assert_eq!(UdlSet::parse(&text).langs()[0], udl);
    }

    #[test]
    fn a_nesting_mask_is_read_per_slot_and_written_back() {
        let udl = Udl::parse(FOLDS).remove(0);
        // 0x0400_0100 is the two comment styles plus the numbers; 0x0400_0001 is
        // the first delimiter pair plus the numbers. Notepad++'s own bits.
        assert_eq!(udl.nesting_of(slot::DELIMITER1), 0x0400_0100);
        assert_eq!(udl.nesting_of(slot::COMMENT), 0x0400_0000);
        assert_eq!(udl.nesting_of(slot::DELIMITER1 + 1), 0);
        assert!(udl.nesting_of(slot::DELIMITER1) & nesting::NUMBERS != 0);
        assert!(udl.nesting_of(slot::DELIMITER1) & nesting::COMMENT != 0);
        // A painted style answers with its own slot, and with what nests in it.
        assert_eq!(Udl::slot_of_style(style::UDL_DELIMITER1), Some(slot::DELIMITER1));
        assert_eq!(Udl::slot_of_style(style::COMMENT), Some(slot::COMMENT));
        assert_eq!(Udl::slot_of_style(style::TYPE), None);
        assert_eq!(udl.nesting_of_style(style::UDL_DELIMITER1), 0x0400_0100);
        let text = UdlSet::parse(FOLDS).render();
        assert!(
            text.contains(
                r#"<WordsStyle name="DELIMITERS1" fgColor="CE9178" nesting="67109120" />"#
            ),
            "{text}"
        );
        assert!(text.contains(r#"<WordsStyle name="COMMENTS" nesting="67108864" />"#));
    }

    /// A language whose first delimiter pair nests numbers and keywords 1.
    fn nesting_sample(mask: u32) -> Udl {
        let text = format!(
            r#"<UserLang name="Nest" ext="nst"><Settings>
                <Global caseIgnored="yes" />
            </Settings>
            <KeywordLists>
                <Keywords name="Delimiters">00( 01 02)</Keywords>
                <Keywords name="Numbers, prefix1">%</Keywords>
                <Keywords name="Keywords1">red</Keywords>
                <Keywords name="Keywords2">blue</Keywords>
            </KeywordLists>
            <Styles>
                <WordsStyle name="DELIMITERS1" nesting="{mask}" />
            </Styles></UserLang>"#
        );
        Udl::parse(&text).remove(0)
    }

    #[test]
    fn a_span_with_no_nesting_is_one_colour_to_its_close() {
        let udl = nesting_sample(0);
        let styles = lex(&udl, "x (red 12 %34 ) y");
        // Every character of the pair carries the pair's style, keywords or not.
        assert!(styles[2..11].iter().all(|&s| s == style::UDL_DELIMITER1));
    }

    #[test]
    fn a_nested_number_keeps_its_own_colour() {
        let udl = nesting_sample(nesting::NUMBERS);
        let styles = lex(&udl, "x (red 12 %34 ) y");
        assert_eq!(styles[2], style::UDL_DELIMITER1);
        assert_eq!(styles[5], style::UDL_DELIMITER1);
        // `12` and `%34` are numbers inside the pair now.
        assert_eq!(styles[7], style::NUMBER);
        assert_eq!(styles[8], style::NUMBER);
        assert_eq!(styles[9], style::UDL_DELIMITER1);
        assert_eq!(styles[10], style::NUMBER);
        assert_eq!(styles[12], style::NUMBER);
        // The closing marker keeps the pair's colour, as it does with no nesting.
        assert_eq!(styles[14], style::UDL_DELIMITER1);
    }

    #[test]
    fn a_nested_keyword_group_keeps_its_own_colour_one_group_at_a_time() {
        let udl = nesting_sample(nesting::KEYWORD1);
        let styles = lex(&udl, "x (red blue) y");
        assert_eq!(styles[3], style::UDL_KEYWORD1);
        // The second group was not ticked, so its word stays the pair's colour.
        assert_eq!(styles[8], style::UDL_DELIMITER1);
        let both = nesting_sample(nesting::KEYWORD1 | nesting::keyword(1));
        let styles = lex(&both, "x (red blue) y");
        assert_eq!(styles[3], style::UDL_KEYWORD1);
        assert_eq!(styles[8], style::UDL_KEYWORD2);
    }

    #[test]
    fn a_nested_comment_keeps_its_own_colour() {
        let text = format!(
            r#"<UserLang name="Nest" ext="nst"><KeywordLists>
                <Keywords name="Comments">00# 01 02 03/* 04*/</Keywords>
                <Keywords name="Delimiters">00( 01 02)</Keywords>
            </KeywordLists>
            <Styles>
                <WordsStyle name="DELIMITERS1" nesting="{}" />
            </Styles></UserLang>"#,
            nesting::COMMENT | nesting::COMMENT_LINE
        );
        let udl = Udl::parse(&text).remove(0);
        let styles = lex(&udl, "x (# a) y");
        assert_eq!(styles[3], style::COMMENT);
        let styles = lex(&udl, "x (/* a */) y");
        assert_eq!(styles[3], style::COMMENT);
        // With neither bit the same text is the pair's colour to its close.
        let bare = nesting_sample(0);
        let styles = lex(&bare, "x (# a) y");
        assert!(styles[2..6].iter().all(|&s| s == style::UDL_DELIMITER1));
    }

    #[test]
    fn a_nested_pair_keeps_its_own_colour() {
        let text = format!(
            r#"<UserLang name="Nest" ext="nst"><KeywordLists>
                <Keywords name="Delimiters">00( 01 02) 03[ 04 05]</Keywords>
            </KeywordLists>
            <Styles>
                <WordsStyle name="DELIMITERS1" nesting="{}" />
            </Styles></UserLang>"#,
            nesting::delimiter(1)
        );
        let udl = Udl::parse(&text).remove(0);
        let styles = lex(&udl, "x ([a]) y");
        assert_eq!(styles[2], style::UDL_DELIMITER1);
        assert_eq!(styles[3], style::UDL_DELIMITER2);
        assert_eq!(styles[5], style::UDL_DELIMITER2);
        assert_eq!(styles[6], style::UDL_DELIMITER1);
    }

    #[test]
    fn a_nested_span_that_runs_past_the_line_stops_there() {
        // A line's state byte names the outer construct, so the next line starts
        // in the pair and not in the comment that was open inside it.
        let text = format!(
            r#"<UserLang name="Nest" ext="nst"><KeywordLists>
                <Keywords name="Comments">00# 01 02 03/* 04*/</Keywords>
                <Keywords name="Delimiters">00( 01 02)</Keywords>
            </KeywordLists>
            <Styles>
                <WordsStyle name="DELIMITERS1" nesting="{}" />
            </Styles></UserLang>"#,
            nesting::COMMENT
        );
        let udl = Udl::parse(&text).remove(0);
        let mut lexer = udl.lexer();
        let (styles, state) = lexer.lex_line("x (/* a", LexState::Normal);
        assert_eq!(styles[3], style::COMMENT);
        assert_eq!(state, LexState::Udl(1));
        // The pair is what resumes, and the comment's colour is not carried.
        let (styles, _) = lexer.lex_line("b) y", state);
        assert_eq!(styles[0], style::UDL_DELIMITER1);
    }

}
