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

//! The colours, as the eight syntax styles and the eight kinds of furniture.
//!
//! A cell carries one [`Tone`] rather than a foreground and a background
//! separately: the grid compares cells to decide what to write, and two numbers
//! per cell would be two chances to write a frame that differs only in a colour
//! nobody can see.
//!
//! The escapes are built once per theme, in [`Palette`], and a tone's escape is
//! then a slice of that: the renderer writes a run of cells in one tone, so the
//! hot path must not be formatting a colour per cell, and a palette is eighteen
//! strings that change when the user picks Tokyo Night and never otherwise.
//!
//! The vocabulary is deliberately small. A theme with a colour of its own for
//! every token class is a later problem; what matters to a first shell is that a
//! keyword differs from a string and that the furniture differs from the text.

use nn_core::lexer::style;
use nn_core::stylers::Stylers;
use nn_shared::changelog;
use nn_shared::color::Rgb;
use nn_shared::theme::Theme;

/// What a cell is drawn as: one foreground, one background, fixed for the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// The document's plain text.
    Text,
    Keyword,
    Type,
    String,
    Comment,
    Number,
    Function,
    Operator,
    Preprocessor,

    /// The seven an error list paints, in [`nn_core::errorlist::STYLES`] order
    /// above `DEFAULT`.
    ///
    /// A compiler's output is not a keyword language: the class that carries
    /// colour is which tool spoke. Seven tones rather than the one `Text` this
    /// used to answer, because a cell grid draws a colour per cell and telling
    /// one tool's message from another's is what the classes are for. The seven
    /// inks are the theme's own, since a style file has no slot for them.
    ErrorPython,
    ErrorGcc,
    ErrorMs,
    ErrorCtag,
    ErrorDiffChanged,
    ErrorDiffAddition,
    ErrorDiffDeletion,

    /// A line number in the gutter.
    Gutter,
    /// The line number of the caret's line.
    GutterActive,
    /// Selected text.
    Selection,
    /// The character under the caret.
    Caret,
    /// The bar at the bottom.
    StatusBar,
    /// A message on the bar: saved, unsaved, refused.
    Alert,

    /// The strip of menu titles along the top, and the rows of a dropdown.
    ///
    /// The same two colours for both, taken from the windowed theme's own menu
    /// colours, because a menu is a menu in either front-end.
    Menu,
    /// A dropdown row under the pointer, or the title of the open menu.
    MenuHover,
    /// The box drawn round a dropdown.
    MenuBorder,
    /// The dot in the gutter that says a line carries a bookmark.
    ///
    /// Last in the list, because the tones are a palette written once and an
    /// index added in the middle would repaint every tone after it.
    Bookmark,
    /// A menu row that cannot be picked.
    ///
    /// After `Bookmark` for the same reason it sits there: a tone added in the
    /// middle would repaint every tone after it.
    MenuDim,
    /// A whitespace mark, an end-of-line mark, or an indent guide.
    ///
    /// The window draws all three as quads in the blank cells of a line, in one
    /// dim colour from the theme, so that they read as furniture rather than as
    /// text. A cell holds one character, so here they are characters -- a dot, a
    /// bar, a chevron and a rule -- and this is the colour they are drawn in.
    /// The window keeps a second colour for the guides alone; a terminal's guide
    /// is one cell wide and the two greys in every theme are within a step of
    /// each other, so one tone says both and the palette grows by one instead
    /// of two.
    Mark,
    /// The letter that presses a menu title or a row.
    ///
    /// A menu row is reached by walking to it and by pressing one letter, and
    /// the letter has to be visible without being loud: it takes the theme's
    /// link colour, which is the one colour every palette keeps for text that
    /// is more than text, and sits on the menu's own paper so that colouring it
    /// leaves no rectangle behind.
    MenuHot,
    /// The same letter on a lit row or the open title, whose paper is the
    /// hover colour.
    ///
    /// Two tones rather than one because a cell names both of its colours: a
    /// letter drawn over the unlit paper on a lit row would stand in the wrong
    /// colour behind the glyph.
    MenuHotHover,

    /// The tones of the document's own text -- the nine, and the error list's
    /// seven -- on the theme's smart-highlight tint.
    ///
    /// One per ink rather than one for all because a cell names both of its
    /// colours and nothing else: an occurrence of the word under the caret has to
    /// keep the colour its syntax gave it, or a comment would be repainted as
    /// prose for as long as the caret stood on one of its words. [`Tone::lit`] is
    /// the way in -- no caller writes these variants out.
    LitText,
    LitKeyword,
    LitType,
    LitString,
    LitComment,
    LitNumber,
    LitFunction,
    LitOperator,
    LitPreprocessor,

    /// The seven an error list paints, on the theme's smart-highlight colour.
    LitErrorPython,
    LitErrorGcc,
    LitErrorMs,
    LitErrorCtag,
    LitErrorDiffChanged,
    LitErrorDiffAddition,
    LitErrorDiffDeletion,

    /// The same inks, on the theme's current-line colour.
    ///
    /// The band behind the line the caret stands on is the window's own
    /// `Highlight Background`, and it keeps the text's colour there for the same
    /// reason the smart tint does. [`Tone::banded`] is the way in.
    BandText,
    BandKeyword,
    BandType,
    BandString,
    BandComment,
    BandNumber,
    BandFunction,
    BandOperator,
    BandPreprocessor,

    /// The seven an error list paints, on the current-line colour.
    BandErrorPython,
    BandErrorGcc,
    BandErrorMs,
    BandErrorCtag,
    BandErrorDiffChanged,
    BandErrorDiffAddition,
    BandErrorDiffDeletion,

    /// The four colours of the change-history margin.
    ///
    /// Last again, for the reason the bookmark and the menu's dim colour are:
    /// a tone added in the middle would repaint every tone after it. The colours
    /// are `nn_shared::changelog`'s, so the bar a cell draws is the bar the
    /// window draws in the same state.
    ChangeModified,
    ChangeSaved,
    ChangeRevertedModified,
    ChangeRevertedOriginal,

    /// The mark a plugin put on a line, in the gutter's first margin cell.
    ///
    /// Last again, for the reason the bookmark and the change-history columns
    /// are: a tone added in the middle would repaint every tone after it. The
    /// ink is the theme's link colour, which is the one colour every palette
    /// keeps for something that is more than text, and the paper is the gutter's
    /// own, because the mark stands beside the line number.
    PluginMark,
}

impl Tone {
    /// Where this tone's escape lives in a [`Palette`].
    fn at(self) -> usize {
        self as usize
    }

    /// This tone, on the smart-highlight tint.
    ///
    /// Every tone a document's own text is drawn in has a tinted twin; the
    /// furniture has none, because smart highlighting is about the text. A tone
    /// with no twin comes back unchanged, which is what lets the renderer apply
    /// this to every cell of an occurrence without asking what the cell is.
    pub fn lit(self) -> Tone {
        match self {
            Tone::Text => Tone::LitText,
            Tone::Keyword => Tone::LitKeyword,
            Tone::Type => Tone::LitType,
            Tone::String => Tone::LitString,
            Tone::Comment => Tone::LitComment,
            Tone::Number => Tone::LitNumber,
            Tone::Function => Tone::LitFunction,
            Tone::Operator => Tone::LitOperator,
            Tone::Preprocessor => Tone::LitPreprocessor,
            Tone::ErrorPython => Tone::LitErrorPython,
            Tone::ErrorGcc => Tone::LitErrorGcc,
            Tone::ErrorMs => Tone::LitErrorMs,
            Tone::ErrorCtag => Tone::LitErrorCtag,
            Tone::ErrorDiffChanged => Tone::LitErrorDiffChanged,
            Tone::ErrorDiffAddition => Tone::LitErrorDiffAddition,
            Tone::ErrorDiffDeletion => Tone::LitErrorDiffDeletion,
            other => other,
        }
    }

    /// This tone, on the current-line band.
    ///
    /// The same nine twins as [`Tone::lit`], on the other colour the document is
    /// ever drawn over: the band behind the caret's line, which is the window's
    /// `Highlight Background`.
    pub fn banded(self) -> Tone {
        match self {
            Tone::Text => Tone::BandText,
            Tone::Keyword => Tone::BandKeyword,
            Tone::Type => Tone::BandType,
            Tone::String => Tone::BandString,
            Tone::Comment => Tone::BandComment,
            Tone::Number => Tone::BandNumber,
            Tone::Function => Tone::BandFunction,
            Tone::Operator => Tone::BandOperator,
            Tone::Preprocessor => Tone::BandPreprocessor,
            Tone::ErrorPython => Tone::BandErrorPython,
            Tone::ErrorGcc => Tone::BandErrorGcc,
            Tone::ErrorMs => Tone::BandErrorMs,
            Tone::ErrorCtag => Tone::BandErrorCtag,
            Tone::ErrorDiffChanged => Tone::BandErrorDiffChanged,
            Tone::ErrorDiffAddition => Tone::BandErrorDiffAddition,
            Tone::ErrorDiffDeletion => Tone::BandErrorDiffDeletion,
            other => other,
        }
    }

    /// Every tone, in the order the escapes are built.
    #[cfg(test)]
    const ALL: [Tone; 67] = [
        Tone::Text,
        Tone::Keyword,
        Tone::Type,
        Tone::String,
        Tone::Comment,
        Tone::Number,
        Tone::Function,
        Tone::Operator,
        Tone::Preprocessor,
        Tone::ErrorPython,
        Tone::ErrorGcc,
        Tone::ErrorMs,
        Tone::ErrorCtag,
        Tone::ErrorDiffChanged,
        Tone::ErrorDiffAddition,
        Tone::ErrorDiffDeletion,
        Tone::Gutter,
        Tone::GutterActive,
        Tone::Selection,
        Tone::Caret,
        Tone::StatusBar,
        Tone::Alert,
        Tone::Menu,
        Tone::MenuHover,
        Tone::MenuBorder,
        Tone::Bookmark,
        Tone::MenuDim,
        Tone::Mark,
        Tone::MenuHot,
        Tone::MenuHotHover,
        Tone::LitText,
        Tone::LitKeyword,
        Tone::LitType,
        Tone::LitString,
        Tone::LitComment,
        Tone::LitNumber,
        Tone::LitFunction,
        Tone::LitOperator,
        Tone::LitPreprocessor,
        Tone::LitErrorPython,
        Tone::LitErrorGcc,
        Tone::LitErrorMs,
        Tone::LitErrorCtag,
        Tone::LitErrorDiffChanged,
        Tone::LitErrorDiffAddition,
        Tone::LitErrorDiffDeletion,
        Tone::BandText,
        Tone::BandKeyword,
        Tone::BandType,
        Tone::BandString,
        Tone::BandComment,
        Tone::BandNumber,
        Tone::BandFunction,
        Tone::BandOperator,
        Tone::BandPreprocessor,
        Tone::BandErrorPython,
        Tone::BandErrorGcc,
        Tone::BandErrorMs,
        Tone::BandErrorCtag,
        Tone::BandErrorDiffChanged,
        Tone::BandErrorDiffAddition,
        Tone::BandErrorDiffDeletion,
        Tone::ChangeModified,
        Tone::ChangeSaved,
        Tone::ChangeRevertedModified,
        Tone::ChangeRevertedOriginal,
        Tone::PluginMark,
    ];
}

/// Every tone's escape for one theme, built in one go.
///
/// Built rather than formatted per cell because the renderer writes a tone's
/// escape once per run: eighteen strings per theme change, and none per frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    escapes: Vec<String>,
    /// Each tone's background, in the same order as the escapes.
    ///
    /// A cell with a colour of its own is written with that colour as the ink,
    /// and the background has to be the one the cell's tone would have painted:
    /// a coloured glyph in the strip sits on the menu's paper, not on the
    /// document's, and painting it on the wrong one leaves a rectangle of the
    /// wrong colour behind the letters.
    backgrounds: Vec<Rgb>,
    /// The document's own background.
    paper: Rgb,
}

impl Palette {
    /// The escapes a theme's colours make.
    ///
    /// No language table is in force: every one of the nine is the theme's own
    /// slot. [`Palette::of_language`] is the one that reads a set, and a caller
    /// drawing a document should use it.
    pub fn of(theme: &Theme) -> Self {
        Palette::of_language(theme, &Stylers::new("stylers"), "")
    }

    /// The escapes a theme's colours make, with `set`'s table for `language`
    /// over the nine syntax colours.
    ///
    /// The chain is `Stylers::resolve`'s: the language's own table, then the
    /// set's named default, then the theme's slot. A set that names nothing --
    /// which is what a fresh install reads -- builds exactly the escapes
    /// [`Palette::of`] does, so no cell changes colour because a file is absent.
    ///
    /// Attributes are not honoured here: a cell carries one foreground and one
    /// background, and bold or italic would need one tone per combination. That
    /// is named in the reference rather than left to be discovered.
    pub fn of_language(theme: &Theme, set: &Stylers, language: &str) -> Self {
        let syntax = |index: u8| -> (Rgb, Rgb) {
            let style = nn_core::Style::from(index);
            // The seven an error list paints have no slot in the theme's nine,
            // so their fallback is the theme's own hue for the class.
            let fallback = theme
                .error_color(style)
                .or_else(|| theme.syntax.get(usize::from(index)).copied())
                .unwrap_or(theme.foreground);
            let colour = set.resolve(
                language,
                style,
                nn_core::Rgb8::new(fallback.0, fallback.1, fallback.2),
                nn_core::Rgb8::new(
                    theme.background.0,
                    theme.background.1,
                    theme.background.2,
                ),
            );
            (Rgb::new(colour.r, colour.g, colour.b), theme.background)
        };
        // The nine tones the document's own text is drawn in, named once because
        // they come back at the end of the list as the smart-highlight twins.
        let ink = [
            (theme.foreground, theme.background),
            syntax(style::KEYWORD),
            syntax(style::TYPE),
            syntax(style::STRING),
            syntax(style::COMMENT),
            syntax(style::NUMBER),
            syntax(style::FUNCTION),
            syntax(style::OPERATOR),
            syntax(style::PREPROCESSOR),
        ];
        let mut pairs: Vec<(Rgb, Rgb)> = ink.to_vec();
        // The seven an error list paints: the language's own rows where its
        // table names them, the theme's inks otherwise, on the page.
        pairs.extend((0..7).map(|index| syntax(style::ERROR_PYTHON + index as u8)));
        pairs.extend([
            (theme.gutter_foreground, theme.gutter_background),
            (theme.gutter_active, theme.gutter_background),
            (theme.foreground, theme.selection),
            // The caret is drawn as the background showing through it, which is
            // the one place the two colours swap.
            (theme.background, theme.caret),
            (theme.bar_label, theme.bar_background),
            // No theme colour means "this is bad news"; the orange a Notepad++
            // tab draws its rule in is the one warm colour every palette has.
            (theme.tab_active_rule, theme.bar_background),
            (theme.menu_text, theme.menu_background),
            (theme.menu_text, theme.menu_hover),
            (theme.menu_border, theme.menu_background),
            // The window's own bookmark colour, on the gutter's background: the
            // dot sits in the margin beside the number, which is gutter.
            (theme.bookmark, theme.gutter_background),
            // The window greys a row it cannot run; so does the terminal, with
            // the window's own dim colour.
            (theme.menu_text_disabled, theme.menu_background),
            // The window's own dim colour for a mark in a blank cell, which is
            // the colour its `push_marks` paints every dot with.
            (theme.whitespace, theme.background),
            // The letter that presses a menu row: the theme's link colour on
            // the menu's paper, and the same ink on the lit row's paper.
            (theme.link, theme.menu_background),
            (theme.link, theme.menu_hover),
        ]);
        // The same nine inks, on the window's own smart-highlight tint: the
        // window draws the occurrence as a rectangle behind the word and lets
        // the word keep its colour, and a terminal cell can only be told both
        // colours at once.
        pairs.extend(
            ink.iter()
                .map(|(foreground, _)| (*foreground, theme.smart_highlight)),
        );
        // The error list's seven take the same tint, for the reason they take a
        // band: a compiler's output is text, and the word under the caret is as
        // likely to be a repeated one there as anywhere else.
        pairs.extend((0..7).map(|index| {
            let ink = syntax(style::ERROR_PYTHON + index as u8).0;
            (ink, theme.smart_highlight)
        }));
        // And once more on the current-line band, which is the window's other
        // background behind a whole line of text.
        pairs.extend(
            ink.iter()
                .map(|(foreground, _)| (*foreground, theme.current_line)),
        );
        // The error list's seven have a band twin too: the caret can stand on a
        // compiler's line, and a cell cannot carry a tint and an ink at once.
        pairs.extend((0..7).map(|index| {
            let ink = syntax(style::ERROR_PYTHON + index as u8).0;
            (ink, theme.current_line)
        }));
        // The change-history margin: four inks from the shared vocabulary, on the
        // gutter's own background, because the bar stands in the margin beside the
        // line number.
        pairs.extend([
            (changelog::MODIFIED, theme.gutter_background),
            (changelog::SAVED, theme.gutter_background),
            (changelog::REVERTED_MODIFIED, theme.gutter_background),
            (changelog::REVERTED_ORIGINAL, theme.gutter_background),
            // The mark a plugin put on a line: the theme's link colour on the
            // gutter's paper, beside the number it belongs to.
            (theme.link, theme.gutter_background),
        ]);
        Palette {
            backgrounds: pairs.iter().map(|(_, background)| *background).collect(),
            escapes: pairs
                .into_iter()
                .map(|(foreground, background)| {
                    format!(
                        "\x1b[38;2;{};{};{};48;2;{};{};{}m",
                        foreground.0, foreground.1, foreground.2,
                        background.0, background.1, background.2
                    )
                })
                .collect(),
            paper: theme.background,
        }
    }

    /// The colour behind everything, which a cell with a colour of its own is
    /// drawn over.
    ///
    /// Read by the screen's tests, which pin that a coloured glyph in the text
    /// keeps the page behind it: nothing else needs the document's paper on its
    /// own, because [`Palette::background`] answers the same question per tone.
    #[cfg(test)]
    pub fn paper(&self) -> Rgb {
        self.paper
    }

    /// The background `tone` is drawn on, which is what a cell with a colour of
    /// its own is painted over.
    pub fn background(&self, tone: Tone) -> Rgb {
        self.backgrounds.get(tone.at()).copied().unwrap_or(self.paper)
    }

    /// The escape that paints `tone`, foreground and background both.
    ///
    /// Every tone sets both, because a run of text written after a coloured run
    /// inherits whatever the previous escape left behind: half a pair is how a
    /// terminal ends up with black on black.
    pub fn sgr(&self, tone: Tone) -> &str {
        self.escapes.get(tone.at()).map_or("", |one| one.as_str())
    }

    /// How many tones it paints, which is what the tests count.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.escapes.len()
    }
}

/// The tone a lexer's style is drawn in.
///
/// A user-defined language's slots are mapped rather than carried: the window
/// holds a colour per slot, and a cell grid has one tone per kind of word. The
/// eight delimiter pairs share the string tone, because that is what a delimiter
/// pair stands for, and the two comment slots and the number slot keep their own.
///
/// The eight keyword groups would be eight colours in the window and there are
/// four tones to spend, so the first four groups get one each -- the group a
/// language calls `Keywords1` looks like a keyword, and the three after it look
/// like the type, function and preprocessor they are most often used for -- and
/// groups five to eight fall back on the keyword tone. A definition that colours
/// two of the last four groups differently is one the window can draw and this
/// cannot; the words are still told apart from the text around them, which is what
/// a reader in a terminal is looking for.
///
/// The error list's seven are carried rather than mapped, because the same seven
/// colours exist in both front-ends: the class is which tool wrote the line, and
/// a cell grid has the tones to spend on telling them apart.
pub fn tone(style: u8) -> Tone {
    match style {
        style::KEYWORD => Tone::Keyword,
        style::TYPE => Tone::Type,
        style::STRING => Tone::String,
        style::COMMENT => Tone::Comment,
        style::NUMBER => Tone::Number,
        style::FUNCTION => Tone::Function,
        style::OPERATOR => Tone::Operator,
        style::PREPROCESSOR => Tone::Preprocessor,
        style::ERROR_PYTHON => Tone::ErrorPython,
        style::ERROR_GCC => Tone::ErrorGcc,
        style::ERROR_MS => Tone::ErrorMs,
        style::ERROR_CTAG => Tone::ErrorCtag,
        style::ERROR_DIFF_CHANGED => Tone::ErrorDiffChanged,
        style::ERROR_DIFF_ADDITION => Tone::ErrorDiffAddition,
        style::ERROR_DIFF_DELETION => Tone::ErrorDiffDeletion,
        other if (style::UDL_KEYWORD1..style::UDL_KEYWORD1 + 4).contains(&other) => {
            match other - style::UDL_KEYWORD1 {
                0 => Tone::Keyword,
                1 => Tone::Type,
                2 => Tone::Function,
                _ => Tone::Preprocessor,
            }
        }
        other if (style::UDL_KEYWORD1 + 4..style::UDL_KEYWORD1 + 8).contains(&other) => {
            Tone::Keyword
        }
        other if (style::UDL_DELIMITER1..style::UDL_DELIMITER1 + 8).contains(&other) => Tone::String,
        _ => Tone::Text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ink a tone's escape names, read back out of the sequence: what the
    /// renderer writes is the only thing a cell is told, so the test reads what
    /// is written rather than the pair it was built from.
    fn ink(palette: &Palette, tone: Tone) -> Rgb {
        let sgr = palette.sgr(tone);
        assert!(sgr.ends_with('m'), "{tone:?} does not end in `m`");
        let rest = sgr
            .strip_prefix("\x1b[38;2;")
            .unwrap_or_else(|| panic!("{tone:?} sets no foreground"));
        let (foreground, _) = rest
            .split_once(";48;2;")
            .unwrap_or_else(|| panic!("{tone:?} sets no background"));
        let channels: Vec<u8> = foreground
            .split(';')
            .map(|channel| channel.parse().expect("a channel"))
            .collect();
        assert_eq!(channels.len(), 3, "{tone:?}");
        Rgb::new(channels[0], channels[1], channels[2])
    }

    /// A set with one table for `language` that names one slot.
    fn set_with(language: &str, label: &str, slot: u8, colour: nn_core::Rgb8) -> Stylers {
        let mut set = Stylers::new("stylers");
        let mut table = nn_core::stylers::LangStyles::new(language, label);
        table.set(
            slot,
            Some(nn_core::stylers::Category::new(Some(colour), None)),
        );
        set.tables.push(table);
        set
    }

    #[test]
    fn a_language_table_reaches_the_grid_only_for_its_own_language() {
        // A colour this page can show: `MIN_CONTRAST` refuses one that is the
        // background's own brightness, and that rule has its own test.
        let set = set_with("python", "Python", style::KEYWORD, nn_core::Rgb8::new(0xAA, 0xBB, 0xCC));
        let python = Palette::of_language(&Theme::DARK, &set, "Python");
        let muted = python.background(Tone::Keyword);
        assert_eq!(muted, Theme::DARK.background);
        // The escape carries the colour the table names, and the theme's
        // background with it.
        assert!(
            python.sgr(Tone::Keyword).contains("38;2;170;187;204"),
            "{}",
            python.sgr(Tone::Keyword)
        );
        // A document in another language is the theme's keyword colour.
        let other = Palette::of_language(&Theme::DARK, &set, "C++");
        let keyword = Theme::DARK.syntax[usize::from(style::KEYWORD)];
        assert!(other
            .sgr(Tone::Keyword)
            .contains(&format!("38;2;{};{};{}", keyword.0, keyword.1, keyword.2)));
    }

    #[test]
    fn an_empty_set_builds_exactly_the_plain_escapes() {
        let set = Stylers::new("stylers");
        assert_eq!(
            Palette::of_language(&Theme::DARK, &set, "Rust").sgr(Tone::Text),
            Palette::of(&Theme::DARK).sgr(Tone::Text)
        );
        assert_eq!(
            Palette::of_language(&Theme::DARK, &set, "Rust").sgr(Tone::String),
            Palette::of(&Theme::DARK).sgr(Tone::String)
        );
    }

    #[test]
    fn every_syntax_style_has_a_tone_that_is_not_the_plain_one() {
        let styles = [
            style::KEYWORD,
            style::TYPE,
            style::STRING,
            style::COMMENT,
            style::NUMBER,
            style::FUNCTION,
            style::OPERATOR,
            style::PREPROCESSOR,
        ];
        let mut seen: Vec<Tone> = Vec::new();
        for one in styles {
            let drawn = tone(one);
            assert_ne!(drawn, Tone::Text, "style {one} is drawn as text");
            assert!(!seen.contains(&drawn), "style {one} repeats a tone");
            seen.push(drawn);
        }
        assert_eq!(tone(style::DEFAULT), Tone::Text);
        // A user-defined language's slots, which a cell grid maps to the tone of
        // the kind of word they hold. The first four keyword groups are four
        // tones, which is as many as there are to spend; the last four fold back
        // on the first, so a definition using them still reads as keywords.
        assert_eq!(tone(style::UDL_KEYWORD1), Tone::Keyword);
        assert_eq!(tone(style::UDL_KEYWORD1 + 1), Tone::Type);
        assert_eq!(tone(style::UDL_KEYWORD1 + 2), Tone::Function);
        assert_eq!(tone(style::UDL_KEYWORD1 + 3), Tone::Preprocessor);
        for group in 4..8 {
            assert_eq!(
                tone(style::UDL_KEYWORD1 + group),
                Tone::Keyword,
                "group {group}"
            );
        }
        // A pair of delimiters is one tone, because that is what a pair is: the
        // window colours each of the eight and a cell grid has the one string.
        for group in 0..8 {
            assert_eq!(
                tone(style::UDL_DELIMITER1 + group),
                Tone::String,
                "delimiter {group}"
            );
        }
        // One past the last style any lexer emits is plain text, and so is a
        // slot nothing uses: the map has no hole that draws in a colour.
        assert_eq!(tone(style::COUNT as u8), Tone::Text);
    }

    #[test]
    fn every_tone_gets_an_escape_that_sets_both_colours() {
        let palette = Palette::of(&Theme::DARK);
        assert_eq!(palette.len(), Tone::ALL.len());
        for one in Tone::ALL {
            let sgr = palette.sgr(one);
            assert!(sgr.starts_with("\x1b["), "{one:?} is not an escape");
            assert!(sgr.ends_with('m'), "{one:?} does not end in `m`");
            assert!(sgr.contains("38;2;"), "{one:?} sets no foreground");
            assert!(sgr.contains("48;2;"), "{one:?} sets no background");
        }
    }

    #[test]
    fn a_lit_tone_keeps_its_ink_and_takes_the_tint() {
        let theme = &Theme::DARK;
        let palette = Palette::of(theme);
        // Every tone a document's text is drawn in has a twin, and the twin
        // paints the smart-highlight tint behind the same ink: the window's own
        // rectangle leaves the word its colour, and so does this.
        for one in [
            Tone::Text,
            Tone::Keyword,
            Tone::Type,
            Tone::String,
            Tone::Comment,
            Tone::Number,
            Tone::Function,
            Tone::Operator,
            Tone::Preprocessor,
        ] {
            let lit = one.lit();
            assert_ne!(lit, one, "the tile of {one:?} is not a twin");
            assert_eq!(palette.background(lit), theme.smart_highlight);
            let ink = palette.sgr(one).split_once(";48;2;").expect("a background").0;
            let twin = palette.sgr(lit).split_once(";48;2;").expect("a background").0;
            assert_eq!(ink, twin, "the twin of {one:?} changed its ink");
        }
        // The furniture has no twin: lighting a menu row would say nothing about
        // the document.
        assert_eq!(Tone::Menu.lit(), Tone::Menu);
        assert_eq!(Tone::Caret.lit(), Tone::Caret);
        // The band is the same nine inks on the current-line colour, which is the
        // window's `Highlight Background`.
        for one in [
            Tone::Text,
            Tone::Keyword,
            Tone::Type,
            Tone::String,
            Tone::Comment,
            Tone::Number,
            Tone::Function,
            Tone::Operator,
            Tone::Preprocessor,
        ] {
            let band = one.banded();
            assert_ne!(band, one, "the band of {one:?} is not a twin");
            assert_eq!(palette.background(band), theme.current_line);
            let ink = palette
                .sgr(one)
                .split_once(";48;2;")
                .expect("a background")
                .0
                .to_string();
            let twin = palette
                .sgr(band)
                .split_once(";48;2;")
                .expect("a background")
                .0;
            assert_eq!(ink, twin, "the band of {one:?} changed its ink");
        }
        assert_eq!(Tone::Menu.banded(), Tone::Menu);
    }

    #[test]
    fn the_palette_is_the_themes_colours_not_a_copy_of_one() {
        let dark = Palette::of(&Theme::DARK);
        let light = Palette::of(&Theme::LIGHT);
        assert_ne!(dark.sgr(Tone::Text), light.sgr(Tone::Text));
        // A light theme puts dark ink on a light page, so the plain text escape
        // and the dark one cannot be the same string.
        assert_ne!(dark.sgr(Tone::Caret), light.sgr(Tone::Caret));
        // The same theme twice is the same escapes: the renderer compares them
        // to decide whether the screen it wrote is still current.
        assert_eq!(Palette::of(&Theme::LIGHT), light);
    }

    #[test]
    fn an_error_list_is_drawn_in_the_themes_seven() {
        // A `.err` file is a run of messages, and the class that carries colour
        // is which tool spoke -- so the seven are seven tones rather than the one
        // plain tone this map used to answer for all of them.
        let theme = &Theme::DARK;
        let palette = Palette::of(theme);
        let rows = nn_core::errorlist::STYLES.iter().skip(1).enumerate();
        for (index, (slot, name)) in rows.clone() {
            let drawn = tone(*slot);
            assert_ne!(drawn, Tone::Text, "{name}");
            assert_eq!(ink(&palette, drawn), theme.errors[index], "{name}");
            assert_eq!(palette.background(drawn), theme.background, "{name}");
            // A log is text, so its seven have the twins the nine do: the ink
            // stays and the background becomes the tint, then the band.
            assert_eq!(
                palette.background(drawn.lit()),
                theme.smart_highlight,
                "{name}"
            );
            assert_eq!(ink(&palette, drawn.lit()), theme.errors[index], "{name}");
            assert_eq!(
                palette.background(drawn.banded()),
                theme.current_line,
                "{name}"
            );
            assert_eq!(ink(&palette, drawn.banded()), theme.errors[index], "{name}");
        }
        // No two classes share a colour: telling two tools apart is the point.
        let mut seen: Vec<Rgb> = Vec::new();
        for (index, (_, name)) in rows {
            assert!(
                !seen.contains(&theme.errors[index]),
                "{name} repeats a colour"
            );
            seen.push(theme.errors[index]);
        }
        // A table that names one of the seven repaints it, and the six it does
        // not name stay the theme's inks.
        let set = set_with(
            "errorlist",
            "ErrorList",
            style::ERROR_GCC,
            nn_core::Rgb8::new(0xAA, 0xBB, 0xCC),
        );
        let styled = Palette::of_language(theme, &set, "ErrorList");
        assert_eq!(ink(&styled, Tone::ErrorGcc), Rgb::new(0xAA, 0xBB, 0xCC));
        assert_eq!(ink(&styled, Tone::ErrorMs), theme.errors[2]);
        // And a table that names none of them leaves all seven alone.
        let plain = set_with("errorlist", "ErrorList", style::KEYWORD, nn_core::Rgb8::new(1, 2, 3));
        let plain = Palette::of_language(theme, &plain, "ErrorList");
        assert_eq!(ink(&plain, Tone::ErrorGcc), theme.errors[1]);
    }
}
