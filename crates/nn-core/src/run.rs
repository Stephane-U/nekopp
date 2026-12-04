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

//! The Run command.
//!
//! Notepad++'s Run dialog takes a command line, substitutes a handful of
//! `$(NAME)` macros for facts about the current document, and hands the result to
//! the shell. This is the same idea with the same macro names, because a user
//! switching over should be able to paste their existing command and have it work.
//!
//! The expansion is a pure function of the template and a context, which is the
//! whole reason it lives in this crate: a command line that silently expands to
//! the wrong path is a command that runs on the wrong file, and that is worth a
//! test rather than a click.

use std::path::{Path, PathBuf};

/// The facts a command line can refer to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunContext {
    /// The active document's path, when it has one.
    pub path: Option<PathBuf>,
    /// The caret's line, one-based.
    pub line: usize,
    /// The caret's column, one-based.
    pub column: usize,
    /// The word under the caret.
    pub word: String,
    /// The whole line the caret is on, without its line ending.
    pub line_text: String,
    /// The selected text, empty when there is no selection.
    pub selection: String,
    /// The directory the editor's own binary lives in.
    pub directory: PathBuf,
    /// The editor's own binary, as the system named it.
    ///
    /// Not derived from `directory`: `NPP_FULL_FILE_PATH` is the program, and a
    /// command that rewrites it wants the path the kernel gave, symlink and
    /// all.
    pub program: PathBuf,
}

impl RunContext {
    /// The full path of the current file, or the empty string.
    fn full_path(&self) -> String {
        self.path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default()
    }

    /// The directory holding the current file.
    fn current_directory(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.parent())
            .map(|path| path.display().to_string())
            .unwrap_or_default()
    }

    /// The file name with its extension.
    fn file_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The file name without its extension.
    fn name_part(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The extension, with its dot, which is how the manual's own variables
    /// menu describes it: `.rs` for `main.rs`, and nothing at all for a file
    /// that has none.
    fn ext_part(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.extension())
            .map(|ext| format!(".{}", ext.to_string_lossy()))
            .unwrap_or_default()
    }
}

/// Every macro this understands, with the one line the manual gives it.
///
/// The order is the manual's variables menu, which is the order a reader
/// scrolling that list meets them in. [`MACROS`] is the names alone, for the
/// code that only needs to ask "is this one of them".
pub const VARS: [(&str, &str); 12] = [
    ("FULL_CURRENT_PATH", "the full path of the active file"),
    ("CURRENT_DIRECTORY", "the directory the active file is in"),
    ("FILE_NAME", "the active file's name"),
    ("NAME_PART", "its name without the extension"),
    ("EXT_PART", "its extension, with the dot"),
    ("CURRENT_WORD", "the word at the caret, or the selected text"),
    ("CURRENT_LINE", "the line number the caret is on"),
    ("CURRENT_LINESTR", "the text of that line"),
    ("CURRENT_COLUMN", "the column the caret is at"),
    ("SELECTION", "the selected text"),
    ("NPP_DIRECTORY", "the directory this editor was started from"),
    ("NPP_FULL_FILE_PATH", "this editor's own binary"),
];

/// Every macro this understands, in the order the help text lists them.
pub const MACROS: [&str; 12] = [
    "FULL_CURRENT_PATH",
    "CURRENT_DIRECTORY",
    "FILE_NAME",
    "NAME_PART",
    "EXT_PART",
    "CURRENT_WORD",
    "CURRENT_LINE",
    "CURRENT_LINESTR",
    "CURRENT_COLUMN",
    "SELECTION",
    "NPP_DIRECTORY",
    "NPP_FULL_FILE_PATH",
];

/// Substitutes every `$(NAME)` macro in `template`.
///
/// An unknown macro is left exactly as written. That is deliberate: a command
/// line is something a user typed, and turning `$(CURRNET_LINE)` into an empty
/// string would run the command against nothing and report success. Leaving it
/// visible means the shell complains about it, which is a better failure.
///
/// `$(SYS.NAME)` reads an environment variable, matching Notepad++.
pub fn expand(template: &str, context: &RunContext) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("$(") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find(')') else {
            // An unclosed `$(` is literal text, not a macro.
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        match value(name, context) {
            Some(value) => out.push_str(&value),
            None => {
                out.push_str("$(");
                out.push_str(name);
                out.push(')');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The `$(NAME)` macros in `template` this does not know, in the order they are
/// written and once each.
///
/// [`expand`] leaves such a macro exactly as it was written, and the shell then
/// complains about a `$(CURRNET_LINE)` it was handed -- which is true of the
/// shell and not of what the user asked for. This is how a front-end knows to
/// say which name it was before the message scrolls away, and it is what makes
/// the list of twelve reachable from the field rather than from a manual.
pub fn unknown(template: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("$(") {
        let after = &rest[start + 2..];
        let Some(end) = after.find(')') else {
            break;
        };
        let name = &after[..end];
        if !known(name) && !names.iter().any(|seen| seen == name) {
            names.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    names
}

/// Whether `name` is a macro [`expand`] answers.
fn known(name: &str) -> bool {
    if MACROS.contains(&name) {
        return true;
    }
    // `$(SYS.NAME)` is an environment variable, and one that is not set expands
    // to nothing at all -- the same as an unknown macro, from the shell's side.
    match name.strip_prefix("SYS.") {
        Some(variable) => std::env::var(variable).is_ok(),
        None => false,
    }
}

/// `text` with the macro name it ends inside completed, if it ends inside one.
///
/// The field the command is typed into is the only place the twelve names can be
/// looked up, so `Tab` there asks this. The answer is the first name in
/// [`MACROS`] that starts with what has been typed, which is the manual's own
/// order, and nothing at all when no name does: a completion that guessed would
/// be a command line that runs something else.
///
/// `None` also covers the three cases that are not a name being typed: no `$(`,
/// a `)` already closed, and a `$(` whose name has a character no macro has --
/// `$(SYS.` among them, because an environment variable is not on that list.
pub fn completed(text: &str) -> Option<String> {
    let open = text.rfind("$(")?;
    let after = &text[open + 2..];
    if after.contains(')') || !after.chars().all(|ch| ch.is_ascii_uppercase() || ch == '_') {
        return None;
    }
    let name = MACROS.iter().find(|name| name.starts_with(after))?;
    Some(format!("{}$({name})", &text[..open]))
}

/// The replacement for one macro name, or `None` when it is not one.
fn value(name: &str, context: &RunContext) -> Option<String> {
    let value = match name {
        "FULL_CURRENT_PATH" => context.full_path(),
        "CURRENT_DIRECTORY" => context.current_directory(),
        "FILE_NAME" => context.file_name(),
        "NAME_PART" => context.name_part(),
        "EXT_PART" => context.ext_part(),
        "CURRENT_WORD" => context.word.clone(),
        "CURRENT_LINE" => context.line.to_string(),
        "CURRENT_LINESTR" => context.line_text.clone(),
        "CURRENT_COLUMN" => context.column.to_string(),
        "SELECTION" => context.selection.clone(),
        "NPP_DIRECTORY" => context.directory.display().to_string(),
        "NPP_FULL_FILE_PATH" => context.program.display().to_string(),
        _ => {
            let variable = name.strip_prefix("SYS.")?;
            std::env::var(variable).ok()?
        }
    };
    Some(value)
}

/// One saved command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunCommand {
    /// The command line, with macros unexpanded.
    pub command: String,
    /// Whether to write the document before running.
    ///
    /// On by default: a command that compiles the current file is useless if the
    /// file on disk is the version from before the last edit.
    pub save_first: bool,
}

impl RunCommand {
    /// Builds a command that saves first.
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            save_first: true,
        }
    }

    /// The label shown in the Run menu.
    ///
    /// The command itself, truncated: a saved command is recognised by what it
    /// does, and a name would be a second thing to invent and keep in sync.
    pub fn label(&self) -> String {
        const LIMIT: usize = 48;
        let mut label: String = self.command.chars().take(LIMIT).collect();
        if self.command.chars().count() > LIMIT {
            label.push_str("...");
        }
        label
    }
}

/// The saved commands, in menu order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunList {
    commands: Vec<RunCommand>,
}

impl RunList {
    /// The saved commands.
    pub fn commands(&self) -> &[RunCommand] {
        &self.commands
    }

    /// How many commands are saved.
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Whether the list is empty.
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Adds a command, replacing an identical one so the menu cannot grow
    /// duplicates of the same line.
    pub fn add(&mut self, command: RunCommand) {
        if command.command.trim().is_empty() {
            return;
        }
        self.commands.retain(|c| c.command != command.command);
        self.commands.push(command);
    }

    /// Removes the command at `index`, and says whether one went.
    ///
    /// The rows after it move down, which is what the menu shows: deleting the
    /// second of three leaves the third as the second, not a hole where a row
    /// used to be.
    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.commands.len() {
            return false;
        }
        self.commands.remove(index);
        true
    }

    /// The command at `index`.
    pub fn get(&self, index: usize) -> Option<&RunCommand> {
        self.commands.get(index)
    }

    /// The rows the Run menu draws, one per saved command.
    ///
    /// The label is the command line, shortened by [`RunCommand::label`], which
    /// is what the window's menu shows: a menu row that read `Run Saved 2` would
    /// name nothing a user could pick between.
    pub fn labels(&self) -> Vec<String> {
        self.commands
            .iter()
            .map(|command| command.label())
            .collect()
    }

    /// Where `command` sits in the list, for the row it is drawn as.
    ///
    /// The comparison is on the command line alone, because that is what makes
    /// two rows the same row: `add` replaces an identical line rather than
    /// appending a second one.
    pub fn index_of(&self, command: &RunCommand) -> Option<usize> {
        self.commands
            .iter()
            .position(|saved| saved.command == command.command)
    }

    /// Adds every command in `commands` this list does not already hold, and
    /// says how many were new.
    ///
    /// The count is what a `shortcuts.xml` import reports: a reader who ran the
    /// import twice wants to be told the second time brought nothing, rather
    /// than reading a summary that claims the same five commands again.
    pub fn merge(&mut self, commands: &[RunCommand]) -> usize {
        let mut added = 0;
        for command in commands {
            if self.index_of(command).is_some() {
                continue;
            }
            if command.command.trim().is_empty() {
                continue;
            }
            self.add(command.clone());
            added += 1;
        }
        added
    }

    /// Reads the `run` lines of a settings file.
    ///
    /// The format is `run <command>`, with a leading `!` on the command meaning
    /// "do not save first". A command containing spaces needs no quoting because
    /// the rest of the line is the command.
    pub fn parse_line(&mut self, value: &str) {
        let value = value.trim();
        if value.is_empty() {
            return;
        }
        let (save_first, command) = match value.strip_prefix('!') {
            Some(rest) => (false, rest.trim()),
            None => (true, value),
        };
        self.add(RunCommand {
            command: command.to_string(),
            save_first,
        });
    }

    /// Renders the `run` lines for a settings file.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for command in &self.commands {
            out.push_str("run ");
            if !command.save_first {
                out.push('!');
            }
            out.push_str(&command.command);
            out.push('\n');
        }
        out
    }
}

/// What a finished command left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The status the shell exited with, or `None` when a signal took it.
    pub code: Option<i32>,
    /// Standard output followed by standard error, exactly as they were
    /// written.
    pub text: String,
}

/// Runs `command` through the shell and waits for it.
///
/// The same shell rule as [`spawn`]: `sh -c` does the splitting, because a
/// command line is a shell command and a second parser would be a worse shell.
///
/// Blocking, and that is why it is here rather than in a front-end: the caller
/// that wants a screen that still types runs it on a thread, and the caller
/// that is a test runs it where it stands. The two shells differ in nothing
/// else.
///
/// Standard error is appended to standard output, and a line break is put
/// between them when the first did not end with one: a console that interleaves
/// them by accident reads as a program that printed a word twice.
pub fn capture(command: &str, directory: Option<&Path>) -> std::io::Result<Output> {
    let mut process = std::process::Command::new("sh");
    process.arg("-c").arg(command);
    if let Some(directory) = directory {
        process.current_dir(directory);
    }
    let finished = process.output()?;
    let mut text = String::from_utf8_lossy(&finished.stdout).into_owned();
    let errors = String::from_utf8_lossy(&finished.stderr);
    if !errors.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&errors);
    }
    Ok(Output {
        code: finished.status.code(),
        text,
    })
}

/// The web address `command` is, when the whole line is one.
///
/// A command line that is a URL is what a user types here and what a shell
/// cannot answer: `https://example.com` handed to `sh` is a program that does
/// not exist, and the message it prints is about the shell rather than about the
/// mistake. Only the four schemes a desktop knows how to open are read, and only
/// when the whole line is the address -- `curl https://example.com` is a
/// command, and the shell is right about it.
pub fn url_of(command: &str) -> Option<&str> {
    let command = command.trim();
    if command.is_empty() || command.split_whitespace().count() != 1 {
        return None;
    }
    let lower = command.to_ascii_lowercase();
    let scheme = ["https://", "http://", "ftp://", "file://"]
        .into_iter()
        .find(|scheme| lower.starts_with(scheme))?;
    // `https://` on its own is a scheme with nothing behind it, which is not an
    // address anybody meant to open.
    let rest = command.get(scheme.len()..)?;
    (!rest.trim().is_empty()).then_some(command)
}

/// Hands `url` to the desktop, which is the program that knows what to do with
/// it.
///
/// `xdg-open` rather than a browser's name: which browser a reader has installed
/// is their business, and the desktop's own answer is the only one that does not
/// guess. The child is not waited for, for the same reason the shell's is not.
pub fn open_url(url: &str) -> std::io::Result<std::process::Child> {
    std::process::Command::new("xdg-open").arg(url).spawn()
}

/// Splits a command line into the program and its arguments.
/// Splits a command line into the program and its arguments.
///
/// Not used to run anything — the shell does that — but the Run dialog shows the
/// program it is about to start, and a user who has mistyped the path should see
/// it before the shell does.
pub fn program_of(command: &str) -> Option<&str> {
    command.split_whitespace().next()
}

/// Whether `command` names a file that exists, when it names a path at all.
///
/// A bare name like `gcc` is looked up by the shell and is not this function's
/// business; a path with a separator in it is, and a missing one is worth saying
/// so before the shell prints its own version of the same thing.
pub fn missing_program(command: &str) -> Option<String> {
    let program = program_of(command)?;
    if !program.contains('/') {
        return None;
    }
    let path = Path::new(program);
    (!path.exists()).then(|| program.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> RunContext {
        RunContext {
            path: Some(PathBuf::from("/home/user/src/main.rs")),
            line: 42,
            column: 7,
            word: "expand".to_string(),
            line_text: "pub fn expand(template: &str)".to_string(),
            selection: "let x = 1;".to_string(),
            directory: PathBuf::from("/opt/npp"),
            program: PathBuf::from("/opt/npp/npp"),
        }
    }

    #[test]
    fn a_line_that_is_only_an_address_is_one_and_a_command_holding_one_is_not() {
        assert_eq!(url_of("https://example.com"), Some("https://example.com"));
        assert_eq!(
            url_of("  http://example.com/a?b=c  "),
            Some("http://example.com/a?b=c")
        );
        // A scheme is case-insensitive, the address is not.
        assert_eq!(url_of("HTTPS://example.com"), Some("HTTPS://example.com"));
        assert_eq!(url_of("file:///tmp/notes.txt"), Some("file:///tmp/notes.txt"));
        // A command line that carries an address is a command line.
        assert_eq!(url_of("curl https://example.com"), None);
        assert_eq!(url_of("xdg-open https://example.com"), None);
        // And a scheme with nothing behind it is not an address.
        assert_eq!(url_of("https://"), None);
        assert_eq!(url_of("https://   "), None);
        // Nothing else is read as one: a bare host is a name the DNS knows, and
        // opening it is a guess.
        assert_eq!(url_of("example.com"), None);
        assert_eq!(url_of("ssh://host"), None);
        assert_eq!(url_of(""), None);
    }

    #[test]
    fn every_macro_expands() {
        let text = expand(
            "$(FULL_CURRENT_PATH)|$(CURRENT_DIRECTORY)|$(FILE_NAME)|$(NAME_PART)|$(EXT_PART)|\
             $(CURRENT_WORD)|$(CURRENT_LINE)|$(CURRENT_LINESTR)|$(CURRENT_COLUMN)|\
             $(SELECTION)|$(NPP_DIRECTORY)|$(NPP_FULL_FILE_PATH)",
            &context(),
        );
        assert_eq!(
            text,
            concat!(
                "/home/user/src/main.rs|/home/user/src|main.rs|main|.rs|expand|42|",
                "pub fn expand(template: &str)|7|let x = 1;|/opt/npp|/opt/npp/npp",
            )
        );
    }

    #[test]
    fn the_two_macros_the_reference_lists_last_expand() {
        // `$(CURRENT_LINESTR)` is the line as written, spaces and all -- a
        // command that reads it is asking for what the file says, not for a
        // tidied copy -- and `$(NPP_FULL_FILE_PATH)` is the editor's own binary,
        // which is what a command that reopens the editor with a flag needs.
        assert_eq!(
            expand("printf %s '$(CURRENT_LINESTR)'", &context()),
            "printf %s 'pub fn expand(template: &str)'"
        );
        assert_eq!(
            expand("$(NPP_FULL_FILE_PATH) --wait", &context()),
            "/opt/npp/npp --wait"
        );
        // Both are empty on a document with no line and a bare context, rather
        // than a stray `/`: an empty program is a command the shell refuses,
        // which is a better failure than one it runs somewhere else.
        assert_eq!(expand("$(CURRENT_LINESTR)", &RunContext::default()), "");
        assert_eq!(expand("$(NPP_FULL_FILE_PATH)", &RunContext::default()), "");
    }

    #[test]
    fn a_captured_command_keeps_its_output_and_its_status() {
        // The console both front-ends need: what the program printed, and what
        // the shell exited with. `sh` is the shell on every system this builds
        // for, and the command is one no shell gets wrong.
        let out = capture("echo out; echo err >&2; exit 3", None).expect("a shell");
        assert_eq!(out.code, Some(3));
        // Standard error comes after standard output, with the line break that
        // separates them, because the two streams are collected one after the
        // other rather than interleaved.
        assert_eq!(out.text, "out\nerr\n");
        // A command that prints nothing prints nothing: the console shows an
        // empty buffer and the status is the whole answer.
        let quiet = capture("true", None).expect("a shell");
        assert_eq!(quiet.code, Some(0));
        assert_eq!(quiet.text, "");
        // And a command that is not there is the shell's error, not a crash.
        let missing = capture("no-such-program-npp", None).expect("a shell");
        assert_ne!(missing.code, Some(0));
        assert!(missing.text.contains("no-such-program-npp"), "{missing:?}");
    }

    #[test]
    fn a_captured_command_runs_in_the_directory_it_was_given() {
        let folder = std::env::temp_dir();
        let out = capture("pwd", Some(&folder)).expect("a shell");
        let printed = out.text.trim_end();
        // `/tmp` and `/private/tmp` are the same place on the systems that have
        // both; what matters is that the answer is the directory and not the
        // one this test was started from.
        assert!(
            std::path::Path::new(printed) == folder
                || folder.ends_with(std::path::Path::new(printed)),
            "{printed:?} is not {folder:?}"
        );
    }

    #[test]
    fn a_template_without_macros_is_unchanged() {
        assert_eq!(expand("cargo build", &context()), "cargo build");
    }

    #[test]
    fn an_unknown_macro_is_left_alone() {
        assert_eq!(
            expand("echo $(CURRNET_LINE)", &context()),
            "echo $(CURRNET_LINE)"
        );
    }

    #[test]
    fn an_unclosed_macro_is_literal_text() {
        assert_eq!(expand("echo $(FILE_NAME", &context()), "echo $(FILE_NAME");
    }

    #[test]
    fn a_document_without_a_path_expands_to_empty() {
        let context = RunContext::default();
        assert_eq!(expand("$(FULL_CURRENT_PATH)", &context), "");
        assert_eq!(expand("$(FILE_NAME)", &context), "");
        assert_eq!(expand("$(EXT_PART)", &context), "");
    }

    #[test]
    fn a_file_without_an_extension_has_no_ext_part() {
        let context = RunContext {
            path: Some(PathBuf::from("/tmp/Makefile")),
            ..RunContext::default()
        };
        assert_eq!(expand("$(NAME_PART)", &context), "Makefile");
        assert_eq!(expand("$(EXT_PART)", &context), "");
    }

    #[test]
    fn a_dotted_name_splits_at_the_last_dot() {
        let context = RunContext {
            path: Some(PathBuf::from("/tmp/archive.tar.gz")),
            ..RunContext::default()
        };
        assert_eq!(expand("$(NAME_PART)", &context), "archive.tar");
        // With the dot, which is what the manual's variables menu promises and
        // what a command like `$(NAME_PART)$(EXT_PART)` needs.
        assert_eq!(expand("$(EXT_PART)", &context), ".gz");
    }

    #[test]
    fn the_two_tables_name_the_same_macros_in_the_same_order() {
        let names: Vec<&str> = VARS.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, MACROS.to_vec());
        // And every one of them has something said about it.
        for (name, description) in VARS {
            assert!(!description.is_empty(), "{name} has no description");
        }
    }

    #[test]
    fn a_typo_is_named_once_and_the_right_names_are_not() {
        assert_eq!(unknown("echo $(CURRNET_LINE)"), vec!["CURRNET_LINE"]);
        // The well-formed ones say nothing.
        assert!(unknown("echo $(FILE_NAME) $(CURRENT_LINE)").is_empty());
        // A set environment variable is answered, so it is not a typo.
        assert!(unknown("echo $(SYS.HOME)").is_empty());
        // An unset environment variable is not answered, so it is named -- the
        // shell would otherwise be handed the `$(SYS....)` literally.
        assert_eq!(
            unknown("echo $(SYS.NPP_RS_SURELY_NOT_SET)"),
            vec!["SYS.NPP_RS_SURELY_NOT_SET"]
        );
        // Once each, in the order written, and nothing at all for a `$(` that
        // never closes.
        assert_eq!(
            unknown("$(X) $(Y) $(X)"),
            vec!["X".to_string(), "Y".to_string()]
        );
        assert!(unknown("echo $(FILE_NAME").is_empty());
        assert!(unknown("cargo build").is_empty());
    }

    #[test]
    fn tab_completes_the_name_the_field_ends_on() {
        assert_eq!(
            completed("gcc $(FULL").as_deref(),
            Some("gcc $(FULL_CURRENT_PATH)")
        );
        // Nothing typed yet is the first of the twelve rather than nothing at
        // all: the field has to answer a Tab before the reader knows a name.
        assert_eq!(completed("echo $(").as_deref(), Some("echo $(FULL_CURRENT_PATH)"));
        // A name that is already closed is not being typed, and one that no
        // macro starts is left alone rather than guessed at.
        assert_eq!(completed("$(FILE_NAME)"), None);
        assert_eq!(completed("$(FILE_NAMES"), None);
        assert_eq!(completed("echo $(CURRNET"), None);
        // An environment variable is not one of the twelve, and a field with no
        // `$(` in it has nothing to complete.
        assert_eq!(completed("echo $(SYS.HO"), None);
        assert_eq!(completed("cargo build"), None);
    }

    #[test]
    fn adjacent_macros_both_expand() {
        // The extension carries its own dot, so the two sit next to each other
        // with nothing in between -- which is the shape a command that rebuilds
        // a file name from its parts needs.
        assert_eq!(expand("$(NAME_PART)$(EXT_PART)", &context()), "main.rs");
    }

    #[test]
    fn a_macro_at_the_very_end_expands() {
        assert_eq!(expand("echo $(CURRENT_LINE)", &context()), "echo 42");
    }

    #[test]
    fn an_environment_variable_is_read() {
        // `PATH` is set in every environment this runs in.
        let text = expand("$(SYS.PATH)", &RunContext::default());
        assert!(!text.is_empty());
        assert!(!text.contains("$("));
    }

    #[test]
    fn an_unset_environment_variable_is_left_alone() {
        let text = expand("$(SYS.NPP_RS_SURELY_NOT_SET)", &RunContext::default());
        assert_eq!(text, "$(SYS.NPP_RS_SURELY_NOT_SET)");
    }

    #[test]
    fn the_macro_list_matches_what_expands() {
        let context = context();
        for name in MACROS {
            let text = expand(&format!("$({name})"), &context);
            assert!(!text.contains("$("), "{name} did not expand");
        }
    }

    #[test]
    fn a_saved_command_saves_first_by_default() {
        assert!(RunCommand::new("cargo build").save_first);
    }

    #[test]
    fn a_long_command_is_truncated_in_the_menu() {
        let command = RunCommand::new("x".repeat(80));
        assert_eq!(command.label().chars().count(), 51);
        assert!(command.label().ends_with("..."));
    }

    #[test]
    fn a_short_command_is_its_own_label() {
        assert_eq!(RunCommand::new("make").label(), "make");
    }

    #[test]
    fn adding_the_same_command_twice_keeps_one() {
        let mut list = RunList::default();
        list.add(RunCommand::new("make"));
        list.add(RunCommand::new("make"));
        assert_eq!(list.commands().len(), 1);
    }

    #[test]
    fn an_empty_command_is_not_added() {
        let mut list = RunList::default();
        list.add(RunCommand::new("   "));
        assert!(list.is_empty());
    }

    #[test]
    fn removing_takes_the_right_one_and_says_so() {
        let mut list = RunList::default();
        list.add(RunCommand::new("one"));
        list.add(RunCommand::new("two"));
        list.add(RunCommand::new("three"));
        assert!(list.remove(1));
        assert_eq!(
            list.commands()
                .iter()
                .map(|command| command.command.as_str())
                .collect::<Vec<&str>>(),
            ["one", "three"],
            "the third is the second now"
        );
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn removing_past_the_end_does_nothing_and_says_no() {
        let mut list = RunList::default();
        list.add(RunCommand::new("one"));
        assert!(!list.remove(9));
        assert_eq!(list.commands().len(), 1);
    }

    #[test]
    fn the_run_lines_round_trip() {
        let mut list = RunList::default();
        list.add(RunCommand::new("cargo build --release"));
        list.add(RunCommand {
            command: "make -j8".to_string(),
            save_first: false,
        });
        let text = list.render();
        assert_eq!(text, "run cargo build --release\nrun !make -j8\n");

        let mut back = RunList::default();
        for line in text.lines() {
            back.parse_line(line.strip_prefix("run ").unwrap());
        }
        assert_eq!(back, list);
    }

    #[test]
    fn a_command_with_spaces_keeps_them() {
        let mut list = RunList::default();
        list.parse_line("gcc -o $(NAME_PART) $(FULL_CURRENT_PATH)");
        assert_eq!(
            list.commands()[0].command,
            "gcc -o $(NAME_PART) $(FULL_CURRENT_PATH)"
        );
    }

    #[test]
    fn merging_brings_in_what_is_new_and_counts_it() {
        let mut list = RunList::default();
        list.add(RunCommand::new("make"));
        let read = [
            RunCommand::new("make"),
            RunCommand::new("cargo test"),
            RunCommand::new("   "),
        ];
        // The one already saved is not a second row, the blank one is not a row
        // at all, so the answer is one.
        assert_eq!(list.merge(&read), 1);
        assert_eq!(list.len(), 2);
        assert_eq!(list.commands()[1].command, "cargo test");
        // A second merge of the same file brings nothing, which is what the
        // import's summary reports.
        assert_eq!(list.merge(&read), 0);
    }

    #[test]
    fn a_command_is_found_by_its_line() {
        let mut list = RunList::default();
        list.add(RunCommand::new("make"));
        list.add(RunCommand {
            command: "make install".to_string(),
            save_first: false,
        });
        assert_eq!(list.index_of(&RunCommand::new("make")), Some(0));
        // `save_first` is not part of the identity: the row is the line, and
        // adding it again replaces rather than appending.
        assert_eq!(list.index_of(&RunCommand::new("make install")), Some(1));
        assert_eq!(list.index_of(&RunCommand::new("nothing")), None);
    }

    #[test]
    fn the_program_is_the_first_word() {
        assert_eq!(program_of("cargo build --release"), Some("cargo"));
        assert_eq!(program_of("   "), None);
    }

    #[test]
    fn a_missing_absolute_program_is_reported() {
        assert_eq!(
            missing_program("/nonexistent/tool --flag"),
            Some("/nonexistent/tool".to_string())
        );
    }

    #[test]
    fn a_bare_name_is_left_to_the_shell() {
        assert_eq!(missing_program("cargo build"), None);
    }

    #[test]
    fn an_existing_program_is_not_reported() {
        assert_eq!(missing_program("/bin/sh -c true"), None);
    }
}
