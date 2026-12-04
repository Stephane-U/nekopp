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

//! The error list: compiler output coloured by which tool wrote the line.
//!
//! `ErrorList` is not a language in the sense the rest of
//! [`crate::lang::LANGS`] are. It has no comment markers, no quotes and no
//! keywords; a file opened as one is not code but a run of messages. What
//! carries colour is which tool said the line -- a GCC diagnostic, a Python
//! traceback frame, a line of `diff` output -- and the test is a pattern over
//! the whole line rather than a walk over its tokens. A
//! [`LangSpec`](crate::lang::LangSpec) has nowhere to put that, which is why
//! this module exists and why [`ConfigLexer`](crate::lexer::ConfigLexer) hands
//! the language here.
//!
//! The patterns are Lexilla's `LexErrorList`, in its order, because that is
//! what Notepad++ shows and an order that drifted would read a Perl message as
//! a GCC one. Two of that lexer's features are deliberately not here: the
//! `value.separate` property, which paints the text after a Find in Files match
//! differently from the match's location, and the ANSI escape sequences, which
//! are the `Escape Sequence (ANSI)` language's own row.
//!
//! Only seven of the classes below own a style. Notepad++'s table names eight
//! for this lexer -- `DEFAULT` and those seven -- and a class it does not name
//! is drawn in the default colour, which is what happens here: the recognition
//! still has to be complete, because it is what keeps one tool's message out of
//! another tool's colour.

use crate::document::Style;
use crate::lexer::{style, LexState, Lexer};

/// The language name this module reads, as [`crate::lang::LANGS`] spells it.
pub const LANGUAGE: &str = "ErrorList";

/// What one line of a list says.
///
/// The classes are Lexilla's, including the ones this editor has no colour for:
/// a caller that asks what a line is gets the true answer, and
/// [`Kind::style`] is the one place that decides which of them are painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Nothing recognised, which is also every line of prose.
    Default,
    /// A command line. The output pane echoes what it ran with a `>`.
    Command,
    /// A `diff` line that differs: `! ...`.
    DiffChanged,
    /// A `diff` line only the new file has: `+ ...`.
    DiffAddition,
    /// A `diff` line only the old file has: `- ...` or `< ...`.
    DiffDeletion,
    /// A `diff` header: `--- ` or `+++ `.
    DiffMessage,
    /// A Python traceback frame: `File "app.py", line 7, in <module>`.
    Python,
    /// A GCC diagnostic: `src/a.c:12:5: error: ...`.
    Gcc,
    /// GCC's `<file>: In file included from ...` line.
    GccIncludedFrom,
    /// The excerpt and pointer GCC prints under a diagnostic.
    GccExcerpt,
    /// A Microsoft diagnostic: `a.c(12): error C2065: ...`.
    Ms,
    /// A ctags row: `main\tmain.c\t/^int main()$/;"\tf`.
    Ctag,
    /// A shell's own diagnostic: `build.sh: line 12: cc: not found`.
    Bash,
    /// A Borland message: `Error E2451 ...`.
    Borland,
    /// A Perl message: `syntax error at foo.pl line 3`.
    Perl,
    /// A .NET traceback frame: ` at X.Y() in z.cs:line 12`.
    Net,
    /// A Lua message, which is GCC's shape with the program in front.
    Lua,
    /// A PHP message: `Warning: ... in /a.php on line 7`.
    Php,
    /// An Essential Lahey Fortran message: `Line 12, file a.f90: ...`.
    Elf,
    /// An Intel Fortran message: `Error at (12) : ...`.
    Ifc,
    /// A newer Intel Fortran message: `fortcom: error #7002: ...`.
    Ifort,
    /// An Absoft Fortran message: `cf90-1994 ...`.
    Absf,
    /// An HTML Tidy message: `line 42 column 1 - Warning: ...`.
    Tidy,
    /// A Java stack frame: `\tat java.base/...Thread.run(Thread.java:829)`.
    JavaStack,
}

impl Kind {
    /// The style this line paints.
    ///
    /// A class Notepad++ gives no colour falls back to the default style rather
    /// than to the nearest one that has a colour: an ABSF message drawn as a
    /// GCC error would be a wrong statement about which compiler spoke.
    pub fn style(self) -> Style {
        match self {
            Kind::Python => style::ERROR_PYTHON,
            Kind::Gcc => style::ERROR_GCC,
            Kind::Ms => style::ERROR_MS,
            Kind::Ctag => style::ERROR_CTAG,
            Kind::DiffChanged => style::ERROR_DIFF_CHANGED,
            Kind::DiffAddition => style::ERROR_DIFF_ADDITION,
            Kind::DiffDeletion => style::ERROR_DIFF_DELETION,
            _ => style::DEFAULT,
        }
    }
}

/// The styles an error list paints, with the name Notepad++'s table gives each.
///
/// The names are what a style file calls these rows and what the style
/// configurator shows, so they are part of this module's contract rather than a
/// label a dialog may rewrite.
pub const STYLES: [(Style, &str); 8] = [
    (style::DEFAULT, "DEFAULT"),
    (style::ERROR_PYTHON, "PYTHON Error"),
    (style::ERROR_GCC, "GCC Error"),
    (style::ERROR_MS, "MS Error"),
    (style::ERROR_CTAG, "CTAG Error"),
    (style::ERROR_DIFF_CHANGED, "DIFF Changed"),
    (style::ERROR_DIFF_ADDITION, "DIFF Addition"),
    (style::ERROR_DIFF_DELETION, "DIFF Deletion"),
];

/// The name of an error-list style, or `None` for a slot this lexer does not
/// paint.
pub fn name(style: Style) -> Option<&'static str> {
    STYLES
        .iter()
        .find(|(slot, _)| *slot == style)
        .map(|(_, name)| *name)
}

/// The style a name stands for, matched without regard to case or surrounding
/// space, or `None` for a name that is not this lexer's.
pub fn slot(name: &str) -> Option<Style> {
    let name = name.trim();
    STYLES
        .iter()
        .find(|(_, known)| known.eq_ignore_ascii_case(name))
        .map(|(slot, _)| *slot)
}

/// The error list's lexer.
///
/// Stateless, because every line of a list is read on its own: a compiler's
/// message does not open anything the next line finishes.
#[derive(Debug, Default, Clone, Copy)]
pub struct ErrorListLexer;

impl Lexer for ErrorListLexer {
    fn lex_line(&mut self, text: &str, _state: LexState) -> (Vec<Style>, LexState) {
        let style = recognise(text).style();
        (vec![style; text.chars().count()], LexState::Normal)
    }
}

/// What the line says.
///
/// The first five characters decide the `diff` lines and the command echo, and
/// then a run of fixed phrases is tested in Lexilla's order: `cf90-`, `fortcom:`
/// and the traceback's `File "` before the two starts-with checks that would
/// otherwise swallow them, the Python and GCC-shaped messages before the state
/// machine that has to look for a colon outside a file name.
pub fn recognise(line: &str) -> Kind {
    let bytes = line.as_bytes();
    if bytes.is_empty() {
        return Kind::Default;
    }
    match bytes[0] {
        b'>' => return Kind::Command,
        b'<' => return Kind::DiffDeletion,
        b'!' => return Kind::DiffChanged,
        b'+' if line.starts_with("+++ ") => return Kind::DiffMessage,
        b'+' => return Kind::DiffAddition,
        b'-' if line.starts_with("--- ") => return Kind::DiffMessage,
        b'-' => return Kind::DiffDeletion,
        _ => {}
    }

    if line.starts_with("cf90-") {
        return Kind::Absf;
    }
    if line.starts_with("fortcom:") {
        return Kind::Ifort;
    }
    if line.contains("File \"") && line.contains(", line ") {
        return Kind::Python;
    }
    if line.contains(" in ") && line.contains(" on line ") {
        return Kind::Php;
    }
    if (line.starts_with("Error ") || line.starts_with("Warning "))
        && ordered(line, " at (", ") : ")
    {
        return Kind::Ifc;
    }
    if line.starts_with("Error ") || line.starts_with("Warning ") {
        return Kind::Borland;
    }
    if line.contains("at line ") && line.contains("file ") {
        return Kind::Lua;
    }
    if ordered(line, " at ", " line ") {
        return Kind::Perl;
    }
    if line.starts_with(" at ") && line.contains(":line ") {
        return Kind::Net;
    }
    if line.starts_with("Line ") && line.contains(", file ") {
        return Kind::Elf;
    }
    if line.starts_with("line ") && line.contains(" column ") {
        return Kind::Tidy;
    }
    if line.starts_with("\tat ") && line.contains('(') && line.contains(".java:") {
        return Kind::JavaStack;
    }
    if line.starts_with("In file included from ") || line.starts_with(" from ") {
        return Kind::GccIncludedFrom;
    }
    if line.starts_with("NMAKE : fatal error") {
        return Kind::Ms;
    }
    if line.contains("warning LNK") || line.contains("error LNK") {
        return Kind::Ms;
    }
    if is_bash_diagnostic(line) {
        return Kind::Bash;
    }
    if is_gcc_excerpt(line) {
        return Kind::GccExcerpt;
    }
    by_shape(line)
}

/// The one test that has to look past a file name to find the colon or the
/// bracket a location starts with.
///
/// Every other class is a fixed phrase, tested above in the reference's order.
/// These are the same message written by different tools -- `a.c:12:5:`,
/// `a.c(12):`, and the fourth column of a ctags row -- and the walk is
/// Lexilla's because its shortcuts are what keeps prose's colon, a phone
/// number's bracket and a diff's diamond out of a tool's colour.
fn by_shape(line: &str) -> Kind {
    let bytes = line.as_bytes();
    // A tab-indented line is a Java stack frame or a ctags row, never the
    // `file(line)` shape a Microsoft message opens with.
    let initial_tab = bytes[0] == b'\t';
    // A colon followed by a space is Lua 5.1's `<program>: <file>:<line>:`.
    let mut initial_colon = false;
    // Diamonds only start at the beginning of the line, before any space.
    let mut can_be_ctags = !initial_tab;
    let mut state = Shape::Initial;
    let at = |index: usize| bytes.get(index).copied().unwrap_or(b' ');

    for (i, &ch) in bytes.iter().enumerate() {
        let next = at(i + 1);
        match state {
            Shape::Initial => {
                if ch == b':' {
                    // A drive letter and a Windows path both put a marker after
                    // the colon; a space is Lua's and a file name's is neither.
                    if next != b'\\' && next != b'/' && next != b' ' {
                        state = Shape::GccStart;
                    } else if next == b' ' {
                        initial_colon = true;
                    }
                } else if ch == b'(' && (b'1'..=b'9').contains(&next) && !initial_tab {
                    // `(12)` may be a line number; `(0)` is how a phone number
                    // starts, which is why the first digit cannot be a zero.
                    state = Shape::MsStart;
                } else if ch == b'\t' && can_be_ctags {
                    state = Shape::CtagsStart;
                } else if ch == b' ' {
                    can_be_ctags = false;
                }
            }
            Shape::GccStart => {
                state = if ch == b'-' || ch.is_ascii_digit() {
                    Shape::GccDigit
                } else {
                    Shape::Unrecognized
                };
            }
            Shape::GccDigit => {
                if ch == b':' {
                    state = Shape::GccColumn;
                } else if !ch.is_ascii_digit() {
                    state = Shape::Unrecognized;
                }
            }
            Shape::GccColumn => {
                if !ch.is_ascii_digit() {
                    state = Shape::Gcc;
                    break;
                }
            }
            Shape::MsStart => {
                state = if ch.is_ascii_digit() {
                    Shape::MsDigit
                } else {
                    Shape::Unrecognized
                };
            }
            Shape::MsDigit => {
                if ch == b',' {
                    state = Shape::MsDigitComma;
                } else if ch == b')' {
                    state = Shape::MsBracket;
                } else if ch != b' ' && !ch.is_ascii_digit() {
                    state = Shape::Unrecognized;
                }
            }
            Shape::MsBracket => {
                // The bracket is followed by `: error`, by ` warning` with no
                // colon, or by nothing this lexer reads.
                if ch == b' ' && next == b':' {
                    state = Shape::MsVc;
                } else if (ch == b':' && next == b' ') || ch == b' ' {
                    let step = if ch == b' ' { 1 } else { 2 };
                    let word = letter_prefix(bytes.get(i + step..).unwrap_or(&[]));
                    state = if is_severity(word) {
                        Shape::MsVc
                    } else {
                        Shape::Unrecognized
                    };
                } else {
                    state = Shape::Unrecognized;
                }
            }
            Shape::MsDigitComma => {
                // `file(12,5)` is a Microsoft message and `file(12,5)` alone is
                // the .NET spelling of the same thing.
                if ch == b')' {
                    state = Shape::MsDotNet;
                    break;
                } else if ch != b' ' && !ch.is_ascii_digit() {
                    state = Shape::Unrecognized;
                }
            }
            Shape::CtagsStart => {
                if ch == b'\t' {
                    state = Shape::CtagsFile;
                }
            }
            Shape::CtagsFile => {
                // The third column is the search pattern or the line number,
                // and a pattern first meets its `/^` at the start of the column.
                let starts = i > 0 && bytes[i - 1] == b'\t';
                if starts && ((ch == b'/' && next == b'^') || ch.is_ascii_digit()) {
                    state = Shape::Ctags;
                    break;
                } else if ch == b'/' && next == b'^' {
                    state = Shape::CtagsStartString;
                }
            }
            Shape::CtagsStartString => {
                if ch == b'$' && next == b'/' {
                    state = Shape::CtagsStringDollar;
                    break;
                }
            }
            Shape::Gcc
            | Shape::MsVc
            | Shape::MsDotNet
            | Shape::Ctags
            | Shape::CtagsStringDollar
            | Shape::Unrecognized => break,
        }
    }

    match state {
        // Lua is GCC's shape with the program in front of it, and the state
        // machine cannot tell them apart without the colon it started after.
        Shape::Gcc if initial_colon => Kind::Lua,
        Shape::Gcc => Kind::Gcc,
        Shape::MsVc | Shape::MsDotNet => Kind::Ms,
        Shape::Ctags | Shape::CtagsStringDollar => Kind::Ctag,
        _ if initial_colon && line.contains(": warning C") => Kind::Ms,
        _ => Kind::Default,
    }
}

/// The shape the walk is in, named as Lexilla names it so that a change here can
/// be read against the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Before anything has been recognised.
    Initial,
    /// A colon outside a file name, so the line may be a GCC diagnostic.
    GccStart,
    /// The line number after that colon.
    GccDigit,
    /// The column, which GCC prints and which a diagnostic may leave out.
    GccColumn,
    /// A GCC diagnostic, concluded.
    Gcc,
    /// An opening bracket after a file name, so the line may be Microsoft's.
    MsStart,
    /// The line number inside the bracket.
    MsDigit,
    /// The closing bracket.
    MsBracket,
    /// The severity after that bracket.
    MsVc,
    /// `file(12,5)`, which is .NET's spelling.
    MsDotNet,
    /// The digit list of `file(12,5)`.
    MsDigitComma,
    /// A tab after an identifier, so the line may be a ctags row.
    CtagsStart,
    /// The file name of a ctags row.
    CtagsFile,
    /// The `/^` that opens a ctags search pattern.
    CtagsStartString,
    /// The `$/` that closes one.
    CtagsStringDollar,
    /// A ctags row, concluded.
    Ctags,
    /// Anything that cannot be one of the above.
    Unrecognized,
}

/// Whether `b` occurs after `a` in `text`.
fn ordered(text: &str, a: &str, b: &str) -> bool {
    let Some(at) = text.find(a) else {
        return false;
    };
    text[at + a.len()..].contains(b)
}

/// The leading run of ASCII letters of `bytes`.
fn letter_prefix(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .position(|byte| !byte.is_ascii_alphabetic())
        .unwrap_or(bytes.len());
    &bytes[..end]
}

/// Whether `word` is one of the severities a Microsoft diagnostic starts with.
fn is_severity(word: &[u8]) -> bool {
    const SEVERITIES: [&[u8]; 6] = [
        b"error",
        b"warning",
        b"fatal",
        b"catastrophic",
        b"note",
        b"remark",
    ];
    SEVERITIES
        .iter()
        .any(|known| word.eq_ignore_ascii_case(known))
}

/// Whether the line is a shell's `<script>: line <n>: <message>`.
fn is_bash_diagnostic(line: &str) -> bool {
    const MARK: &str = ": line ";
    let Some(at) = line.find(MARK) else {
        return false;
    };
    let rest = &line.as_bytes()[at + MARK.len()..];
    let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    if digits == 0 {
        return false;
    }
    rest.get(digits) == Some(&b':')
}

/// Whether the line is one of the two rows GCC prints under a diagnostic: the
/// numbered source line, and the pointer to the column.
///
/// The pointer row is spaces and a `|`, so the test is that every character is
/// allowed and that one of them starts a ` | `/` |+` pair.
fn is_gcc_excerpt(line: &str) -> bool {
    let bytes = line.as_bytes();
    for (i, &ch) in bytes.iter().enumerate() {
        let pipe = bytes.get(i + 1) == Some(&b'|');
        let mark = matches!(bytes.get(i + 2), Some(b' ') | Some(b'+'));
        if ch == b' ' && pipe && mark {
            return true;
        }
        if !(ch == b' ' || ch == b'+' || ch.is_ascii_digit()) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(line: &str) -> Kind {
        recognise(line)
    }

    #[test]
    fn an_empty_line_and_prose_are_plain() {
        assert_eq!(kind(""), Kind::Default);
        assert_eq!(kind("Hello, world."), Kind::Default);
        assert_eq!(kind("     "), Kind::GccExcerpt);
    }

    #[test]
    fn a_gcc_diagnostic_is_gcc() {
        assert_eq!(
            kind("src/main.rs:12:5: error[E0308]: mismatched types"),
            Kind::Gcc
        );
        // The column is optional, and the line number alone is enough.
        assert_eq!(kind("src/a.c:12: error: expected `;`"), Kind::Gcc);
        // A colon followed by a space is a message's, not a location's, so a
        // line GCC prints before the diagnostic stays plain.
        assert_eq!(kind("src/main.rs: In function 'main':"), Kind::Default);
        // A drive letter's colon is skipped and the next one starts the
        // message, which is the ambiguity Lexilla has too.
        assert_eq!(kind("C:\\src\\a.c:12: error: no"), Kind::Gcc);
    }

    #[test]
    fn a_microsoft_diagnostic_is_ms() {
        assert_eq!(
            kind("main.cpp(12): error C2065: 'x': undeclared identifier"),
            Kind::Ms
        );
        assert_eq!(kind("main.cpp(12): warning C4996: deprecated"), Kind::Ms);
        assert_eq!(kind("main.cpp(12,5): error C2065: 'x'"), Kind::Ms);
        // `.NET`'s spelling: the comma comes before the closing bracket only.
        assert_eq!(kind("main.cpp(12,5,6): error C2065"), Kind::Default);
        // A phone number is not a line number, and neither is a prose bracket.
        assert_eq!(kind("call me (0650) tomorrow"), Kind::Default);
        assert_eq!(kind("x(12) is not a diagnostic"), Kind::Default);
        // The linker and nmake speak without a line number.
        assert_eq!(kind("foo.obj : error LNK2019: unresolved symbol"), Kind::Ms);
        assert_eq!(kind("NMAKE : fatal error U1077: 'cl'"), Kind::Ms);
    }

    #[test]
    fn a_python_traceback_frame_is_python() {
        assert_eq!(
            kind("  File \"app.py\", line 7, in <module>"),
            Kind::Python
        );
        // The header and the exception line carry no location, so they stay
        // plain -- as they do in Notepad++.
        assert_eq!(kind("Traceback (most recent call last):"), Kind::Default);
        assert_eq!(kind("ValueError: bad value"), Kind::Default);
    }

    #[test]
    fn a_line_of_diff_is_the_side_it_belongs_to() {
        assert_eq!(kind("--- a/src/main.rs"), Kind::DiffMessage);
        assert_eq!(kind("+++ b/src/main.rs"), Kind::DiffMessage);
        assert_eq!(kind("-let a = 1;"), Kind::DiffDeletion);
        assert_eq!(kind("+let a = 1;"), Kind::DiffAddition);
        assert_eq!(kind("< the old line"), Kind::DiffDeletion);
        assert_eq!(kind("! a changed line"), Kind::DiffChanged);
        assert_eq!(kind("> cc -o app app.c"), Kind::Command);
        // A hunk header and an "Only in" row are the diff's own text.
        assert_eq!(kind("@@ -1,3 +1,4 @@"), Kind::Default);
        assert_eq!(kind("Only in src: extra.rs"), Kind::Default);
    }

    #[test]
    fn a_ctags_row_is_ctag() {
        assert_eq!(
            kind("main\tmain.c\t/^int main(int argc, char **argv)$/;\"\tf"),
            Kind::Ctag
        );
        assert_eq!(kind("main\tmain.c\t12;\"\tf"), Kind::Ctag);
        // A ctags row whose third column is neither a pattern nor a number is
        // not one this lexer can place.
        assert_eq!(kind("main\tmain.c\tsomething\""), Kind::Default);
        // Two spaces before the file name put a space before the tab, and a
        // diamond cannot start after one.
        assert_eq!(kind("main  x\tmain.c\t/^int main()$/"), Kind::Default);
    }

    #[test]
    fn the_other_tools_are_told_apart() {
        assert_eq!(
            kind("./build.sh: line 12: cc: command not found"),
            Kind::Bash
        );
        assert_eq!(kind("syntax error at foo.pl line 3, near \"x\""), Kind::Perl);
        assert_eq!(
            kind("Warning: fopen(): failed in /var/www/x.php on line 7"),
            Kind::Php
        );
        assert_eq!(kind(" at Foo.Bar() in z.cs:line 12"), Kind::Net);
        assert_eq!(kind("lua: bad.lua:3: unexpected symbol"), Kind::Lua);
        assert_eq!(kind("line 42 column 1 - Warning: missing </p>"), Kind::Tidy);
        assert_eq!(kind("Line 12, file main.f90: undefined"), Kind::Elf);
        assert_eq!(kind("Error at (12) : x is not known"), Kind::Ifc);
        assert_eq!(kind("Error E2451 x.cpp 12: Undefined symbol"), Kind::Borland);
        assert_eq!(kind("Warning W8004 x.cpp 12: unused"), Kind::Borland);
        assert_eq!(kind("fortcom: error #7002: bad"), Kind::Ifort);
        assert_eq!(kind("cf90-1994 f90fe: ERROR: bad"), Kind::Absf);
        assert_eq!(
            kind("\tat java.base/java.lang.Thread.run(Thread.java:829)"),
            Kind::JavaStack
        );
        assert_eq!(
            kind("In file included from src/a.h:3,"),
            Kind::GccIncludedFrom
        );
    }

    #[test]
    fn the_two_rows_under_a_gcc_diagnostic_are_an_excerpt() {
        assert_eq!(kind("   73 | GTimeVal last_popdown;"), Kind::GccExcerpt);
        assert_eq!(kind("      | ^~~~~~~~~~~~"), Kind::GccExcerpt);
        assert_eq!(kind("   73 |+    x = 1;"), Kind::GccExcerpt);
        // A line that starts with a word is not one of them.
        assert_eq!(kind("x = 1;"), Kind::Default);
    }

    #[test]
    fn only_the_seven_tools_with_a_name_get_a_style() {
        assert_eq!(kind("a.c:1:2: error: x").style(), style::ERROR_GCC);
        assert_eq!(
            kind("  File \"a.py\", line 1, in <module>").style(),
            style::ERROR_PYTHON
        );
        assert_eq!(kind("a.c(1): error C1: x").style(), style::ERROR_MS);
        assert_eq!(
            kind("m\tf.c\t/^int m()$/;\"\tf").style(),
            style::ERROR_CTAG
        );
        assert_eq!(kind("! x").style(), style::ERROR_DIFF_CHANGED);
        assert_eq!(kind("+x").style(), style::ERROR_DIFF_ADDITION);
        assert_eq!(kind("-x").style(), style::ERROR_DIFF_DELETION);
        // Everything Notepad++ gives no row to stays in the default colour.
        assert_eq!(kind("syntax error at foo.pl line 3").style(), style::DEFAULT);
        assert_eq!(kind("> ls").style(), style::DEFAULT);
        assert_eq!(kind("--- a/x").style(), style::DEFAULT);
    }

    #[test]
    fn the_style_names_are_notepads_and_they_round_trip() {
        assert_eq!(name(style::ERROR_PYTHON), Some("PYTHON Error"));
        assert_eq!(slot("PYTHON Error"), Some(style::ERROR_PYTHON));
        assert_eq!(slot("  diff changed "), Some(style::ERROR_DIFF_CHANGED));
        assert_eq!(slot("No Such Style"), None);
        for (slot_of_row, name_of_row) in STYLES {
            assert_eq!(name(slot_of_row), Some(name_of_row));
            assert_eq!(slot(name_of_row), Some(slot_of_row));
            assert!((slot_of_row as usize) < style::COUNT);
        }
        let mut slots: Vec<Style> = STYLES.iter().map(|(slot, _)| *slot).collect();
        let counted = slots.len();
        slots.sort_unstable();
        slots.dedup();
        assert_eq!(slots.len(), counted);
        assert_eq!(name(style::COMMENT), None);
    }

    #[test]
    fn the_language_name_is_the_one_the_menu_lists() {
        assert!(crate::lang::by_name(LANGUAGE).is_some());
    }

    #[test]
    fn a_line_is_one_style_and_leaves_no_state_behind() {
        let (styles, state) = ErrorListLexer.lex_line("a.c:1:2: error: x", LexState::Normal);
        assert_eq!(styles.len(), "a.c:1:2: error: x".chars().count());
        assert!(styles.iter().all(|one| *one == style::ERROR_GCC));
        assert_eq!(state, LexState::Normal);
        // A multibyte line is still one style per character.
        let text = "réçu: 1: error: x";
        let (styles, _) = ErrorListLexer.lex_line(text, LexState::Normal);
        assert_eq!(styles.len(), text.chars().count());
        // Nothing the previous line did can change this one.
        let (again, _) = ErrorListLexer.lex_line(text, LexState::BlockComment);
        assert_eq!(styles, again);
    }

    #[test]
    fn the_config_lexer_hands_the_error_list_here() {
        let spec = &crate::lang::LANGS[crate::lang::by_name(LANGUAGE).unwrap()];
        let mut lexer = crate::lexer::ConfigLexer::new(spec);
        let line = "+let a = 1;";
        let (styles, state) = lexer.lex_line(line, LexState::Normal);
        assert!(styles.iter().all(|one| *one == style::ERROR_DIFF_ADDITION));
        assert_eq!(state, LexState::Normal);
    }
}
