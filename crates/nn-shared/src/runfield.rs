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

//! What the Run field's browse button writes into the field.
//!
//! Notepad++'s `Run...` dialog has a `...` beside *The Program to Run* that
//! opens the desktop's file chooser, and this build has no desktop chooser -- so
//! the two front-ends offer their own browser, which is the same folder listing
//! `File > Open` shows. What comes back is a path, and a path is not a command
//! line: it may hold spaces, and the line is handed to `sh -c`, so it has to
//! arrive quoted or the shell reads the folder as an argument.
//!
//! Two decisions are the whole of this module. The chosen path replaces the
//! line's *first word* and nothing else, because the line is the command line
//! and the reader has usually typed the arguments already -- `...` picks the
//! program, it does not throw away `-O2 main.c`. And the quoting is `sh`'s, not
//! a filename's: single quotes, with the one escape that language has for a
//! single quote inside a single-quoted word, which is to end the quoting, write
//! the quote escaped, and start again.

use std::path::Path;

/// Whether `program` has to be quoted for `sh` to read it as one word.
///
/// Anything the shell treats as syntax -- a space, a quote, a `$`, a backslash
/// -- and anything that would start a glob. A plain `/usr/bin/gcc` needs none and
/// is left as it was typed, which is what makes a browsed path look like
/// something a reader would have written.
pub fn needs_quotes(program: &str) -> bool {
    program
        .chars()
        .any(|ch| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '\'' | '"' | '$' | '`' | '\\' | '*' | '?' | '[' | ']' | '&' | '|' | ';'
                        | '<' | '>' | '(' | ')' | '#' | '~' | '!'
                )
        })
}

/// `program` as one word of a shell command line.
pub fn quoted(program: &str) -> String {
    if !needs_quotes(program) {
        return program.to_string();
    }
    // Single quotes are the only quoting `sh` does not interpolate, so they are
    // the ones used; the one character they cannot hold is themselves, and the
    // way out is to close the quoting around it: `a'b` is `'a'\''b'`.
    let mut out = String::from("'");
    for ch in program.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// The command line with its program replaced by `program`, and its arguments
/// kept.
///
/// The first word of `line` is the program, which is what
/// `nn_core::run::program_of` reads and what `sh` would run. A line that is
/// empty or holds only whitespace becomes the path alone: there is nothing to
/// keep.
pub fn with_program(line: &str, program: &Path) -> String {
    let chosen = quoted(&program.display().to_string());
    let rest = line.trim_start();
    let arguments = match rest.find(char::is_whitespace) {
        Some(at) => &rest[at..],
        None => "",
    };
    format!("{chosen}{arguments}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_path_is_left_as_typed() {
        assert!(!needs_quotes("/usr/bin/gcc"));
        assert!(!needs_quotes("gcc"));
        assert_eq!(quoted("/usr/bin/gcc"), "/usr/bin/gcc");
    }

    #[test]
    fn a_path_with_a_space_or_a_shell_character_is_quoted() {
        assert!(needs_quotes("/opt/my tools/gcc"));
        assert_eq!(quoted("/opt/my tools/gcc"), "'/opt/my tools/gcc'");
        // The shell's own syntax, not a filename's: a `$` would be expanded and
        // a `*` would glob, so both are quoted even without a space.
        assert_eq!(quoted("/tmp/a$b"), "'/tmp/a$b'");
        assert_eq!(quoted("/tmp/a*"), "'/tmp/a*'");
        assert_eq!(quoted("/tmp/a(b)"), "'/tmp/a(b)'");
    }

    #[test]
    fn a_quote_inside_a_path_is_closed_and_escaped() {
        // The one character single quotes cannot hold: `'a'\''b'` is how `sh`
        // spells `a'b` inside a quoted word.
        assert_eq!(quoted("/tmp/it's here"), "'/tmp/it'\\''s here'");
    }

    #[test]
    fn the_chosen_program_replaces_the_first_word_and_keeps_the_arguments() {
        assert_eq!(
            with_program("gcc -O2 main.c", Path::new("/usr/bin/cc")),
            "/usr/bin/cc -O2 main.c"
        );
        assert_eq!(
            with_program("  gcc -O2", Path::new("/opt/my cc")),
            "'/opt/my cc' -O2"
        );
        // A line that is only the program, or nothing at all.
        assert_eq!(with_program("gcc", Path::new("/usr/bin/cc")), "/usr/bin/cc");
        assert_eq!(with_program("", Path::new("/usr/bin/cc")), "/usr/bin/cc");
        assert_eq!(with_program("   ", Path::new("/usr/bin/cc")), "/usr/bin/cc");
        // The arguments keep their own spacing, which is what a reader's line
        // is: only the leading room of the old program is dropped.
        assert_eq!(
            with_program("sh  -c  'echo hi'", Path::new("/bin/bash")),
            "/bin/bash  -c  'echo hi'"
        );
    }

    #[test]
    fn the_first_word_is_the_program_even_when_it_is_a_macro() {
        // A line that is one word has that word as its program, and browsing for
        // one means to put it there; what follows it stays as an argument.
        assert_eq!(
            with_program("$(EXT_PART)", Path::new("/usr/bin/echo")),
            "/usr/bin/echo"
        );
        assert_eq!(
            with_program("$(EXT_PART) -n", Path::new("/usr/bin/echo")),
            "/usr/bin/echo -n"
        );
    }
}
