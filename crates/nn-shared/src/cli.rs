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

//! The command line.
//!
//! Notepad++ takes a file and a handful of switches; a Linux editor is also
//! expected to work as `$EDITOR`, which means `--wait` and reading a document
//! from standard input. Both live here rather than in `main.rs` because
//! `main.rs` has no test module -- the policy is that anything with a decision
//! in it belongs in a library module where a test can reach it.
//!
//! It lives in `nn_shared` rather than beside the window because the terminal
//! front-end reads the same switches: one parser is what keeps `-ro` meaning
//! the same thing in both programs.
//!
//! The parser is hand-written. A derive-based one would pull a dependency in
//! for eleven flags, and the interesting part is not the parsing but the
//! *rules*: which switch wins when two are given, what `-` means, and what
//! happens to a file whose name starts with a dash.

use std::path::PathBuf;

use crate::ghost;

/// What the command line asked for.
///
/// `files` is ordered: the first file is the one that gets focus, the rest open
/// as tabs behind it. That is the order the shell expanded them in, which is
/// the order the user typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// The documents to open, in the order they were named.
    pub files: Vec<PathBuf>,
    /// Block until every named document is closed.
    pub wait: bool,
    /// Start a second process even when one is already running.
    pub new_instance: bool,
    /// Read the document from standard input instead of a file.
    pub stdin: bool,
    /// The line to put the caret on, one-based.
    pub line: Option<usize>,
    /// The column to put the caret on, one-based.
    pub column: Option<usize>,
    /// Print the usage text and exit.
    pub help: bool,
    /// Print the version and exit.
    pub version: bool,
    /// Skip the hardware adapter and use the software rasterizer.
    pub software: bool,
    /// Print which scripts this machine can draw and exit.
    ///
    /// The answer to "why is my Hindi a row of boxes" without a screenshot: one
    /// line per script, and the package that would fix a missing one.
    pub check_fonts: bool,
    /// One API call to send to the running editor and print the answer of.
    ///
    /// A call is not a launch: a process that carries one hands it to the window
    /// that is already running, prints what comes back, and exits without
    /// touching the GPU. That is why it is here rather than in a second program:
    /// the caller wants the *running* editor, and finding it is this binary's
    /// job.
    pub call: Option<String>,
    /// Whether to serve the REST face for this run.
    ///
    /// A listener is not a thing to start behind the user's back, so it is off
    /// unless this switch or the `rest` setting asks for it. `--rest=PORT` names
    /// the port; a bare `--rest` takes the one in the settings file.
    pub rest: bool,
    /// The port `--rest` named, if it named one.
    pub rest_port: Option<u16>,
    /// The language to highlight the documents this launch opens with.
    ///
    /// A name rather than an index, because the settings and the language table
    /// are both named things: an index would be a number that means something
    /// else after a language file is dropped in the folder.
    pub language: Option<String>,
    /// Open the documents read-only.
    ///
    /// Not the same as a file with no write permission: the buffer is protected
    /// in the editor, so a save is refused with a message rather than by the
    /// kernel. `Edit > Read-Only` turns it off again.
    pub read_only: bool,
    /// Neither read the session at startup nor write it at exit.
    ///
    /// For a second window, a script, or a test: a run that opened somebody
    /// else's tabs and then replaced their session file with its own is the
    /// kind of surprise this switch exists to prevent.
    pub no_session: bool,
    /// A folder named on the command line becomes the workspace panel.
    ///
    /// Without it a folder argument is refused, because an editor cannot open a
    /// directory as a document and guessing which of the two was meant would be
    /// guessing at the user's intent.
    pub open_folders_as_workspace: bool,
    /// The user-defined language to highlight the documents with.
    ///
    /// Notepad++'s `-udl="My UDL Name"`, and it wins over `--language`: the
    /// manual says the two are mutually exclusive and that the user-defined one
    /// takes priority, which is also the only order a document can take, because
    /// it has one highlighter and the switch naming a rule set of the user's own
    /// is the more specific of the two.
    pub udl: Option<String>,
    /// Open every document this run opens read-only, not only the named ones.
    ///
    /// `-ro` marks the files the command line named; this one marks the ones the
    /// session brought back as well. What it does not do is lock the mark: the
    /// manual's wording is that toggling the read-only off and saving stays
    /// allowed, which is `Edit > Read-Only` doing its usual job.
    pub full_read_only: bool,
    /// Print the document in front and leave, as a notepad replacement is asked
    /// to.
    ///
    /// Notepad++'s `-quickPrint`, which `-notepadStyleCmdline` reaches from the
    /// `/p` a file manager passes.
    pub quick_print: bool,
    /// Read no plugin for this run.
    ///
    /// The folder is not scanned at all: a module whose `init` ran behind the
    /// switch's back would be the switch doing nothing.
    pub no_plugin: bool,
    /// Whether the documents this run names are opened monitored.
    ///
    /// Notepad++'s `-monitor`, "open file with file monitoring enabled": the
    /// tabs the command line names are watched, and what the watcher sees is
    /// reloaded as it happens, which is what `View > Monitoring (tail -f)`
    /// switches on by hand.
    pub monitor: bool,
    /// Whether every document this run opens is monitored.
    ///
    /// Notepad++'s `-monitoringMode`, which since its 8.9.8 covers the
    /// documents a session brings back as well as the ones the command line
    /// named. That difference is the whole reason the reference has two
    /// switches for one watcher.
    pub monitor_all: bool,
    /// The text this launch types into a document of its own.
    ///
    /// Notepad++'s ghost typing, and an Easter egg rather than a feature to work
    /// in: `-qt="Text"` types the text, `-qf="ContentFilePath"` types a file's
    /// content and `-qn="Name"` types one of the quotes this build carries. The
    /// document is not opened -- it is written, a frame at a time, in a buffer
    /// with no name, which is what the manual describes.
    pub ghost: Option<ghost::Request>,
    /// How fast the ghost typing arrives, from `-qSpeed1|2|3`.
    ///
    /// Ignored by `-qn`, which is the manual's own caveat: a quote is a fixed
    /// thing and its speed is part of it.
    pub ghost_speed: ghost::Speed,
    /// A string handed to every plugin once, at startup.
    ///
    /// Notepad++'s `-pluginMessage="..."`. The whole string goes to every
    /// plugin, and each one takes the part of it that names it -- the manual's
    /// protocol is `Namespace_Arg=Value` pairs separated by semicolons, and the
    /// parsing is the plugin's business because only the plugin knows what its
    /// own arguments mean. One string rather than a map here for the same
    /// reason: this side never reads it.
    pub plugin_message: Option<String>,
}

impl Args {
    /// Whether this launch opens a window of its own, whatever is running.
    ///
    /// `-n` says so; so do the switches that describe the *document* rather than
    /// the invocation -- a language, a read-only buffer and a workspace folder.
    /// The single-instance bus carries paths and a caret, so handing one of these
    /// to the window that is already up would drop the switch silently, and a
    /// switch that does nothing is worse than a second window. A position is not
    /// one of them: the bus carries a caret.
    ///
    /// The four this pass added are here for the same reason. A user-defined
    /// language and a read-only buffer are document state; a print is a run that
    /// ends, and the window that is up has already read its plugins, which is the
    /// one thing `-noPlugin` is about.
    pub fn opens_its_own_window(&self) -> bool {
        self.new_instance
            || self.read_only
            || self.no_session
            || self.language.is_some()
            || self.open_folders_as_workspace
            || self.udl.is_some()
            || self.full_read_only
            || self.quick_print
            || self.no_plugin
            || self.monitor
            || self.monitor_all
            || self.plugin_message.is_some()
            // A ghost-type run is a document being written in front of the
            // reader, so it is a window of its own rather than a path handed to
            // the one that is up.
            || self.ghost.is_some()
    }

    /// The caret position as zero-based `(line, column)`, when one was asked
    /// for.
    ///
    /// The command line is one-based because that is what a compiler error and
    /// a `grep -n` result say, and the editor is zero-based because that is
    /// what an index is. Converting in one place means the two callers that
    /// need it -- the first launch and a handed-off request -- cannot disagree.
    ///
    /// A line without a column starts at column 1, which is where a line
    /// starts; a column without a line starts at line 1, for the same reason.
    pub fn caret(&self) -> Option<(usize, usize)> {
        // `-p` fills both fields as it is read, so there is nothing extra to do
        // here: one place converts, whatever named the numbers.
        if self.line.is_none() && self.column.is_none() {
            return None;
        }
        Some((
            self.line.unwrap_or(1).saturating_sub(1),
            self.column.unwrap_or(1).saturating_sub(1),
        ))
    }
}

/// Why a command line was rejected.
///
/// A `String` rather than an enum: the message is shown to the user verbatim
/// and there is nothing a caller wants to branch on beyond "it failed".
pub type Error = String;

/// The switches this editor understands, as `(short, long, help)`.
///
/// One table, used by both the parser and the usage text, so a switch cannot be
/// documented and unimplemented or the other way round. A short letter of `\0`
/// means there is none: `--rest` is a listener rather than a file operation, and
/// the three letters left unclaimed are worth more to a switch typed constantly.
const SWITCHES: &[(char, &str, &str)] = &[
    ('n', "new-instance", "start a new process even if one is running"),
    ('w', "wait", "block until the document is closed"),
    ('l', "line", "put the caret on this line (one-based)"),
    ('c', "column", "put the caret on this column (one-based)"),
    ('s', "software", "draw with the software rasterizer, not the GPU"),
    ('L', "language", "highlight the documents opened with this language"),
    ('p', "position", "put the caret on LINE,COLUMN (one-based)"),
    ('C', "call", "send a JSON call to the running editor and print the answer"),
    ('\0', "rest", "serve the REST face on 127.0.0.1 (--rest=PORT names the port)"),
    ('\0', "udl", "highlight with this user-defined language"),
    ('\0', "full-read-only", "open every document this run opens read-only"),
    ('\0', "quick-print", "print the document in front and exit"),
    ('\0', "check-fonts", "print which scripts this machine can draw and exit"),
    ('\0', "no-plugin", "read no plugin for this run"),
    (
        '\0',
        "plugin-message",
        "hand this string to every plugin at startup",
    ),
    ('h', "help", "print this text"),
    ('V', "version", "print the version"),
];

/// One thing a single-dash word can switch on.
///
/// An enum rather than the field to set, because a table is a list of rows and
/// a row cannot be an assignment: this way the parser's match is exhaustive, so
/// a word added here without a place to put it does not compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Word {
    /// `-ro`.
    ReadOnly,
    /// `-nosession`.
    NoSession,
    /// `-openFoldersAsWorkspace`.
    Workspace,
    /// `-udl=NAME`, the one word that takes a value.
    Udl,
    /// `-fullReadOnly`.
    FullReadOnly,
    /// `-quickPrint`.
    QuickPrint,
    /// `-noPlugin`.
    NoPlugin,
    /// `-monitor`.
    Monitor,
    /// `-monitoringMode`.
    MonitorAll,
    /// `-pluginMessage=STRING`, the second word that takes a value.
    PluginMessage,
    /// `-notepadStyleCmdline`.
    NotepadStyle,
    /// `-qn=NAME`, the ghost typing quote.
    Quote,
    /// `-qt=TEXT`, the ghost typing text.
    GhostText,
    /// `-qf=PATH`, the ghost typing file.
    GhostFile,
    /// `-qSpeed1`.
    Slowest,
    /// `-qSpeed2`.
    Middle,
    /// `-qSpeed3`.
    Quickest,
}

/// The single-dash spellings Notepad++ uses for switches that are not one
/// letter, as `(dash spelling, word, help)`.
///
/// They are here rather than in [`SWITCHES`] because that table is about one
/// letter per switch. A word after one dash is a switch and not a cluster of
/// letters -- `-ro` is not `-r -o` -- which is a rule of its own, and the two
/// tables are read by the same parser and printed by the same usage text.
///
/// The order is the order they are printed in, and it is the manual's: the words
/// that describe a document first, then the ones about the run.
const DASHED: &[(&str, Word, &str)] = &[
    ("ro", Word::ReadOnly, "open the documents read-only"),
    (
        "fullReadOnly",
        Word::FullReadOnly,
        "open every document this run opens read-only",
    ),
    ("udl", Word::Udl, "the Notepad++ spelling of --udl (-udl=NAME)"),
    ("nosession", Word::NoSession, "neither read the session nor write it"),
    (
        "openFoldersAsWorkspace",
        Word::Workspace,
        "show a folder named on the command line as the workspace",
    ),
    ("noPlugin", Word::NoPlugin, "read no plugin for this run"),
    (
        "monitor",
        Word::Monitor,
        "open the files named here monitored (tail -f)",
    ),
    (
        "monitoringMode",
        Word::MonitorAll,
        "monitor every document this run opens, sessions included",
    ),
    (
        "pluginMessage",
        Word::PluginMessage,
        "the Notepad++ spelling of --plugin-message (-pluginMessage=STRING)",
    ),
    ("quickPrint", Word::QuickPrint, "print the document in front and exit"),
    (
        "notepadStyleCmdline",
        Word::NotepadStyle,
        "read /p, the shell's print word, as -quickPrint",
    ),
    (
        "qn",
        Word::Quote,
        "type one of this build's quotes (-qn=NAME, or -qn=random)",
    ),
    (
        "qt",
        Word::GhostText,
        "ghost type this text (-qt=\"Text\")",
    ),
    (
        "qf",
        Word::GhostFile,
        "ghost type the content of this file (-qf=\"ContentFilePath\")",
    ),
    ("qSpeed1", Word::Slowest, "ghost type slowly"),
    ("qSpeed2", Word::Middle, "ghost type fast (the default)"),
    ("qSpeed3", Word::Quickest, "ghost type at the fastest speed"),
];

/// The usage text, built from [`SWITCHES`].
///
/// The program name is `npp`, not the product name: this text is printed by a
/// shell, and what a shell needs is the word it has to type. The product name
/// appears in `--version` and in the window title, which are read by people.
pub fn usage() -> String {
    let mut text = String::from(
        "usage: npp [switches] [file ...]\n\n\
         A file named - reads the document from standard input.\n\n\
         --call sends a JSON call to the editor that is already running and\n\
         prints its answer: `npp --call '{\"method\":\"document.list\"}'`.\n\
         Nothing opens.\n\n\
         --rest serves the same calls over HTTP on 127.0.0.1, for a client that\n\
         would rather fetch a URL: `--rest=8085`, then `GET /status`. The port\n\
         goes straight after the switch, so a file called 8085 still opens.\n\n\
         switches:\n",
    );
    text.push_str(&switches());
    text.push_str(
        "\nNeko++ is free software: you can redistribute it and/or modify it under\n\
         the terms of the GNU General Public License, version 3. There is\n\
         ABSOLUTELY NO WARRANTY. Copyright (C) 2026 Stéphane Urdy. The terms are\n\
         in LICENSE, or at <https://www.gnu.org/licenses/gpl-3.0.html>.\n",
    );
    text
}

/// The switch table, as both programs print it.
///
/// The two front-ends differ in one word of the header -- one is `npp`, the
/// other `npp-tui` -- so the table itself is rendered here rather than typed
/// twice, which is what keeps the list from drifting away from the parser.
pub fn switches() -> String {
    let mut text = String::new();
    for (short, long, help) in SWITCHES {
        if *short == '\0' {
            text.push_str(&format!("      --{long:<14}  {help}\n"));
        } else {
            text.push_str(&format!("  -{short}, --{long:<14}  {help}\n"));
        }
    }
    text.push_str("\nsingle-dash spellings:\n");
    for (word, _, help) in DASHED {
        text.push_str(&format!("      -{word:<14}  {help}\n"));
    }
    text
}

/// Parses a command line, without the program name.
///
/// `--` ends the switches: everything after it is a file, which is how a file
/// called `-w` gets opened. A lone `-` is standard input, not a switch, because
/// that is what every other Unix tool means by it.
/// The process's own arguments, with a name that is not text reported rather
/// than fatal.
///
/// `std::env::args()` panics on an argument that is not UTF-8, and `panic =
/// "abort"` makes that a silent death: `npp $'\xff.txt'`, or a Latin-1 name
/// double-clicked in a file manager, did nothing at all and said nothing. The
/// arguments are read as `OsString`s here and written as text, and the names that
/// cannot be are answered as a sentence. A path that is not UTF-8 cannot be opened
/// by this editor yet -- the parser below holds words, not paths -- so what this
/// buys is the sentence and the handoff to a running instance, not the open.
pub fn process_args() -> (Vec<String>, Option<String>) {
    words_from(std::env::args_os().skip(1))
}

/// The same reading, of any list of arguments, for the test to hand a name that
/// is not text to.
pub fn words_from<I>(args: I) -> (Vec<String>, Option<String>)
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    let mut words = Vec::new();
    let mut lost = Vec::new();
    for arg in args {
        match arg.to_str() {
            Some(text) => words.push(text.to_string()),
            None => lost.push(arg),
        }
    }
    let trouble = (!lost.is_empty()).then(|| {
        let names: Vec<String> = lost
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        format!(
            "a file name that is not UTF-8 cannot be opened yet, and was left out: {}",
            names.join(", ")
        )
    });
    (words, trouble)
}

pub fn parse<I, S>(args: I) -> Result<Args, Error>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut out = Args::default();
    let mut rest = args.into_iter().map(Into::into).peekable();
    let mut switches_done = false;
    // Set by `-notepadStyleCmdline`, read where a word is decided to be a file:
    // it is the switch that says `/p` is the shell's print request and not a
    // path, which is the whole reason it exists.
    let mut notepad_style = false;
    while let Some(arg) = rest.next() {
        if switches_done {
            out.files.push(PathBuf::from(arg));
            continue;
        }
        if arg == "--" {
            switches_done = true;
            continue;
        }
        if notepad_style && matches!(arg.as_str(), "/p" | "/P") {
            out.quick_print = true;
            continue;
        }
        if arg == "-" {
            out.stdin = true;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (long, None),
            };
            match name {
                "new-instance" => out.new_instance = true,
                "wait" => out.wait = true,
                "help" => out.help = true,
                "version" => out.version = true,
                "software" => out.software = true,
                "check-fonts" => out.check_fonts = true,
                "call" => out.call = Some(text(name, inline, &mut rest)?),
                "rest" => {
                    out.rest = true;
                    // The port is inline only. A bare `--rest` must not eat the
                    // next argument: `npp --rest 8085` is a listener and a file
                    // called 8085, and only the user knows which was meant.
                    if let Some(value) = inline {
                        out.rest_port = Some(port(&value)?);
                    }
                }
                "line" => out.line = Some(number(name, inline, &mut rest)?),
                "column" => out.column = Some(number(name, inline, &mut rest)?),
                "language" => out.language = Some(text(name, inline, &mut rest)?),
                "position" => {
                    let (line, column) = position(name, inline, &mut rest)?;
                    out.line = Some(line);
                    out.column = Some(column);
                }
                // The long spellings of the Notepad++ words. Both are
                // accepted because a dash-word is quick to type and a long name
                // is quick to read in a script.
                "read-only" => out.read_only = true,
                "no-session" => out.no_session = true,
                "open-folders-as-workspace" => out.open_folders_as_workspace = true,
                "udl" => out.udl = Some(text(name, inline, &mut rest)?),
                "full-read-only" => out.full_read_only = true,
                "quick-print" => out.quick_print = true,
                "no-plugin" => out.no_plugin = true,
                "monitor" => out.monitor = true,
                "monitoring-mode" => out.monitor_all = true,
                "plugin-message" => {
                    out.plugin_message = Some(text(name, inline, &mut rest)?)
                }
                other => return Err(format!("unknown switch --{other}")),
            }
            continue;
        }
        if let Some(short) = arg.strip_prefix('-') {
            // A word after one dash is a switch of its own, not a cluster of
            // letters: `-ro` is read-only, and `-r -o` is nothing. The spelling
            // is the one Notepad++ uses, so a command line copied from a
            // Notepad++ recipe still means what it said.
            let (word, tail) = match short.split_once('=') {
                Some((word, value)) => (word, Some(value)),
                None => (short, None),
            };
            if let Some((canonical, switch, _)) = DASHED
                .iter()
                .find(|(known, _, _)| known.eq_ignore_ascii_case(word))
            {
                // The words that take a value take it with an `=` or as the
                // next argument, because a shell that quotes a string with
                // spaces in it hands over a word of its own either way.
                if *switch == Word::Udl {
                    out.udl = Some(match tail {
                        Some(value) => value.to_string(),
                        None => rest
                            .next()
                            .ok_or_else(|| format!("-{canonical} needs a language name"))?,
                    });
                    continue;
                }
                if *switch == Word::PluginMessage {
                    out.plugin_message = Some(match tail {
                        Some(value) => value.to_string(),
                        None => rest
                            .next()
                            .ok_or_else(|| format!("-{canonical} needs a value"))?,
                    });
                    continue;
                }
                // The three ghost typing words, each naming one text. Two of them
                // on one line is refused rather than resolved: a launch can type
                // one thing, and keeping the last would be a silence.
                if matches!(*switch, Word::Quote | Word::GhostText | Word::GhostFile) {
                    let value = match tail {
                        Some(value) => value.to_string(),
                        None => rest
                            .next()
                            .ok_or_else(|| format!("-{canonical} needs a value"))?,
                    };
                    if out.ghost.is_some() {
                        return Err(
                            "-qn, -qt and -qf name one text between them, not three".to_string()
                        );
                    }
                    out.ghost = Some(match switch {
                        Word::Quote => ghost::Request::Quote(value),
                        Word::GhostText => ghost::Request::Text(value),
                        _ => ghost::Request::File(PathBuf::from(value)),
                    });
                    continue;
                }
                if tail.is_some() {
                    return Err(format!("-{canonical} takes no value"));
                }
                match switch {
                    Word::ReadOnly => out.read_only = true,
                    Word::NoSession => out.no_session = true,
                    Word::Workspace => out.open_folders_as_workspace = true,
                    Word::FullReadOnly => out.full_read_only = true,
                    Word::QuickPrint => out.quick_print = true,
                    Word::NoPlugin => out.no_plugin = true,
                    Word::Monitor => out.monitor = true,
                    Word::MonitorAll => out.monitor_all = true,
                    Word::NotepadStyle => notepad_style = true,
                    Word::Slowest => out.ghost_speed = ghost::Speed::Slow,
                    Word::Middle => out.ghost_speed = ghost::Speed::Fast,
                    Word::Quickest => out.ghost_speed = ghost::Speed::Fastest,
                    // Read above, where the value was taken.
                    Word::Udl
                    | Word::PluginMessage
                    | Word::Quote
                    | Word::GhostText
                    | Word::GhostFile => {}
                }
                continue;
            }
            // A cluster of short switches: `-nw` is `-n -w`. A switch that
            // takes a value ends the cluster and takes the rest of the word, so
            // `-l20` and `-l 20` both work.
            let mut chars = short.chars();
            while let Some(c) = chars.next() {
                match c {
                    'n' => out.new_instance = true,
                    'w' => out.wait = true,
                    'h' => out.help = true,
                    'V' => out.version = true,
                    's' => out.software = true,
                    'C' => {
                        let tail: String = chars.by_ref().collect();
                        out.call = Some(if tail.is_empty() {
                            rest.next().ok_or_else(|| "-C needs a JSON call".to_string())?
                        } else {
                            tail
                        });
                        break;
                    }
                    'l' | 'c' => {
                        let tail: String = chars.by_ref().collect();
                        let value = if tail.is_empty() {
                            rest.next()
                                .ok_or_else(|| format!("-{c} needs a number"))?
                        } else {
                            tail
                        };
                        let parsed = parse_number(&value).ok_or_else(|| {
                            // A language name here is the mistake Notepad++
                            // users make, because `-l` means language there.
                            // The error names the switch that does what was
                            // meant rather than only saying no.
                            format!("-{c} needs a number, not {value:?} (a language is -L)")
                        })?;
                        if c == 'l' {
                            out.line = Some(parsed);
                        } else {
                            out.column = Some(parsed);
                        }
                        break;
                    }
                    'L' => {
                        let tail: String = chars.by_ref().collect();
                        out.language = Some(if tail.is_empty() {
                            rest.next()
                                .ok_or_else(|| "-L needs a language name".to_string())?
                        } else {
                            tail
                        });
                        break;
                    }
                    'p' => {
                        let tail: String = chars.by_ref().collect();
                        let value = if tail.is_empty() {
                            rest.next()
                                .ok_or_else(|| "-p needs LINE,COLUMN".to_string())?
                        } else {
                            tail
                        };
                        let (line, column) = pair("-p", &value)?;
                        out.line = Some(line);
                        out.column = Some(column);
                        break;
                    }
                    other => return Err(format!("unknown switch -{other}")),
                }
            }
            continue;
        }
        out.files.push(PathBuf::from(arg));
    }
    Ok(out)
}

/// The value of a long switch that takes a number, from `--name=value` or the
/// next argument.
fn number<I>(name: &str, inline: Option<String>, rest: &mut I) -> Result<usize, Error>
where
    I: Iterator<Item = String>,
{
    let value = match inline {
        Some(value) => value,
        None => rest
            .next()
            .ok_or_else(|| format!("--{name} needs a number"))?,
    };
    parse_number(&value).ok_or_else(|| format!("--{name} needs a number, not {value:?}"))
}

/// The value of `--position`, from `--position=LINE,COLUMN` or the next
/// argument.
fn position<I>(name: &str, inline: Option<String>, rest: &mut I) -> Result<(usize, usize), Error>
where
    I: Iterator<Item = String>,
{
    let value = match inline {
        Some(value) => value,
        None => rest
            .next()
            .ok_or_else(|| format!("--{name} needs LINE,COLUMN"))?,
    };
    pair(&format!("--{name}"), &value)
}

/// A `LINE,COLUMN` pair, one-based, refusing zero and anything that is not two
/// numbers.
///
/// One reader for the short and the long spelling, so `-p 3,7` and
/// `--position=3,7` cannot disagree about what a malformed pair is.
fn pair(name: &str, value: &str) -> Result<(usize, usize), Error> {
    let bad = || format!("{name} needs LINE,COLUMN, not {value:?}");
    let (line, column) = value.split_once(',').ok_or_else(bad)?;
    let line = parse_number(line.trim()).ok_or_else(bad)?;
    let column = parse_number(column.trim()).ok_or_else(bad)?;
    Ok((line, column))
}

/// The value of a long switch that takes text, from `--name=value` or the next
/// argument.
fn text<I>(name: &str, inline: Option<String>, rest: &mut I) -> Result<String, Error>
where
    I: Iterator<Item = String>,
{
    match inline {
        Some(value) => Ok(value),
        None => rest.next().ok_or_else(|| format!("--{name} needs a value")),
    }
}

/// A port number, rejecting zero and anything outside the range.
fn port(text: &str) -> Result<u16, Error> {
    match text.parse::<u32>() {
        Ok(value) if (1..=65535).contains(&value) => Ok(value as u16),
        _ => Err(format!(
            "--rest needs a port between 1 and 65535, not {text:?}"
        )),
    }
}

/// A one-based position, rejecting zero and anything that is not a number.
///
/// Zero is rejected rather than clamped: a caller that passes `--line 0` has
/// made a mistake, and silently opening at line 1 hides it.
fn parse_number(text: &str) -> Option<usize> {
    text.parse::<usize>().ok().filter(|n| *n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_not_text_is_a_sentence_rather_than_a_death() {
        // `env::args()` panics on an argument that is not UTF-8, and a panic in
        // `main` before a window exists is a silent death: a Latin-1 name
        // double-clicked in a file manager did nothing and said nothing.
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let args = vec![
                std::ffi::OsString::from("--new-instance"),
                std::ffi::OsString::from("notes.txt"),
                std::ffi::OsString::from_vec(b"caf\xe9.txt".to_vec()),
            ];
            let (words, trouble) = super::words_from(args);
            // The words that are text are still the words they were.
            assert_eq!(words, vec!["--new-instance", "notes.txt"]);
            let said = trouble.expect("the name that is not text was passed over");
            assert!(said.contains("cannot be opened yet"), "{said}");
            assert!(said.contains("caf"), "{said}");
            // Everything text is no trouble at all.
            let (words, trouble) = super::words_from(vec![
                std::ffi::OsString::from("a.txt"),
                std::ffi::OsString::from("-n"),
            ]);
            assert_eq!(words, vec!["a.txt", "-n"]);
            assert_eq!(trouble, None);
        }
    }

    fn args(list: &[&str]) -> Args {
        parse(list.iter().copied()).expect("a valid command line")
    }

    #[test]
    fn no_arguments_asks_for_an_empty_document() {
        let a = args(&[]);
        assert!(a.files.is_empty());
        assert!(!a.stdin);
        assert!(!a.wait);
    }

    #[test]
    fn a_bare_word_is_a_file() {
        assert_eq!(args(&["notes.txt"]).files, vec![PathBuf::from("notes.txt")]);
    }

    #[test]
    fn files_keep_the_order_they_were_named_in() {
        let a = args(&["b.txt", "a.txt"]);
        assert_eq!(a.files, vec![PathBuf::from("b.txt"), PathBuf::from("a.txt")]);
    }

    #[test]
    fn a_call_is_read_in_any_of_its_three_spellings() {
        let json = r#"{"method":"app.status"}"#;
        assert_eq!(args(&["--call", json]).call.as_deref(), Some(json));
        assert_eq!(args(&[&format!("--call={json}")]).call.as_deref(), Some(json));
        assert_eq!(args(&["-C", json]).call.as_deref(), Some(json));
    }

    #[test]
    fn a_call_may_sit_between_file_names() {
        let a = args(&["notes.txt", "-C", "{}", "more.txt"]);
        assert_eq!(a.call.as_deref(), Some("{}"));
        assert_eq!(
            a.files,
            vec![PathBuf::from("notes.txt"), PathBuf::from("more.txt")]
        );
    }

    #[test]
    fn a_call_with_nothing_after_it_says_what_is_missing() {
        let error = parse(["-C"]).unwrap_err();
        assert!(error.contains("JSON call"), "{error}");
    }

    #[test]
    fn a_lone_dash_is_standard_input() {
        let a = args(&["-"]);
        assert!(a.stdin);
        assert!(a.files.is_empty());
    }

    #[test]
    fn a_dash_after_the_terminator_is_a_file() {
        let a = args(&["--", "-"]);
        assert!(!a.stdin);
        assert_eq!(a.files, vec![PathBuf::from("-")]);
    }

    #[test]
    fn a_file_named_like_a_switch_needs_the_terminator() {
        let a = args(&["--", "-w"]);
        assert!(!a.wait);
        assert_eq!(a.files, vec![PathBuf::from("-w")]);
    }

    #[test]
    fn the_long_switches_are_recognised() {
        let a = args(&["--wait", "--new-instance", "x.txt"]);
        assert!(a.wait);
        assert!(a.new_instance);
        assert_eq!(a.files, vec![PathBuf::from("x.txt")]);
    }

    #[test]
    fn short_switches_cluster() {
        let a = args(&["-nw"]);
        assert!(a.new_instance);
        assert!(a.wait);
    }

    #[test]
    fn a_short_switch_takes_the_rest_of_the_word_as_its_value() {
        assert_eq!(args(&["-l20"]).line, Some(20));
    }

    #[test]
    fn a_short_switch_takes_the_next_word_as_its_value() {
        assert_eq!(args(&["-l", "20"]).line, Some(20));
    }

    #[test]
    fn a_long_switch_takes_an_inline_value() {
        assert_eq!(args(&["--line=7"]).line, Some(7));
    }

    #[test]
    fn a_long_switch_takes_the_next_word_as_its_value() {
        assert_eq!(args(&["--column", "3"]).column, Some(3));
    }

    #[test]
    fn a_position_must_be_a_positive_number() {
        assert!(parse(["--line", "0"]).is_err());
        assert!(parse(["--line", "x"]).is_err());
        assert!(parse(["--line"]).is_err());
    }

    #[test]
    fn an_unknown_switch_is_an_error() {
        assert!(parse(["--frobnicate"]).is_err());
        assert!(parse(["-q"]).is_err());
    }

    #[test]
    fn help_and_version_are_switches() {
        assert!(args(&["--help"]).help);
        assert!(args(&["-V"]).version);
    }

    #[test]
    fn software_is_a_switch_in_both_spellings() {
        assert!(args(&["--software"]).software);
        assert!(args(&["-s"]).software);
        // Off by default: the hardware path is the one that should be taken
        // without being asked for.
        assert!(!args(&[]).software);
    }

    #[test]
    fn check_fonts_is_a_switch_that_opens_no_window() {
        let a = args(&["--check-fonts"]);
        assert!(a.check_fonts);
        assert!(a.files.is_empty(), "--check-fonts is not a file");
        assert!(!a.check_fonts || !args(&[]).check_fonts);
    }

    #[test]
    fn software_clusters_with_other_switches() {
        let a = args(&["-sn"]);
        assert!(a.software);
        assert!(a.new_instance);
    }

    #[test]
    fn the_usage_text_documents_every_switch() {
        let text = usage();
        for (short, long, _) in SWITCHES {
            if *short != '\0' {
                assert!(text.contains(&format!("-{short}")), "missing -{short}");
            }
            assert!(text.contains(&format!("--{long}")), "missing --{long}");
        }
    }

    #[test]
    fn rest_is_a_listener_and_its_port_is_inline() {
        let a = args(&["--rest"]);
        assert!(a.rest);
        assert_eq!(a.rest_port, None);
        let a = args(&["--rest=9000"]);
        assert!(a.rest);
        assert_eq!(a.rest_port, Some(9000));
    }

    #[test]
    fn a_bare_rest_does_not_swallow_the_next_argument() {
        // `npp --rest 8085` is a listener and a file called 8085: only the user
        // knows which one was meant, so neither is guessed at.
        let a = args(&["--rest", "8085"]);
        assert_eq!(a.rest_port, None);
        assert_eq!(a.files, vec![PathBuf::from("8085")]);
    }

    #[test]
    fn a_port_that_is_not_a_port_is_refused() {
        for value in ["--rest=0", "--rest=70000", "--rest=http"] {
            assert!(parse([value.to_string()]).is_err(), "{value}");
        }
    }

    #[test]
    fn a_caret_position_is_converted_to_zero_based() {
        assert_eq!(args(&["--line", "3", "--column", "7"]).caret(), Some((2, 6)));
    }

    #[test]
    fn a_line_without_a_column_starts_at_the_first_column() {
        assert_eq!(args(&["--line", "3"]).caret(), Some((2, 0)));
    }

    #[test]
    fn a_column_without_a_line_starts_at_the_first_line() {
        assert_eq!(args(&["--column", "5"]).caret(), Some((0, 4)));
    }

    #[test]
    fn no_position_asks_for_no_caret_move() {
        assert_eq!(args(&["x.txt"]).caret(), None);
    }

    #[test]
    fn a_language_is_read_in_both_spellings() {
        assert_eq!(args(&["-L", "Python"]).language.as_deref(), Some("Python"));
        assert_eq!(
            args(&["--language=Rust"]).language.as_deref(),
            Some("Rust")
        );
        assert_eq!(args(&["-LPython"]).language.as_deref(), Some("Python"));
        assert_eq!(args(&[]).language, None);
    }

    #[test]
    fn a_language_where_a_line_was_meant_names_the_switch_that_works() {
        // Notepad++ spells the language `-l`, so this is the mistake a recipe
        // copied from it makes. The error says what would have worked.
        let error = parse(["-l", "python"]).unwrap_err();
        assert!(error.contains("-L"), "{error}");
        assert!(!args(&["-l", "20"]).read_only);
        assert_eq!(args(&["-l", "20"]).line, Some(20));
    }

    #[test]
    fn read_only_is_read_in_both_spellings() {
        assert!(args(&["-ro"]).read_only);
        assert!(args(&["--read-only"]).read_only);
        // A word after one dash is a switch, not a cluster of letters: before
        // this rule `-ro` was refused as an unknown `-r`.
        assert!(!args(&[]).read_only);
    }

    #[test]
    fn no_session_is_read_in_both_spellings() {
        assert!(args(&["-nosession"]).no_session);
        assert!(args(&["--no-session"]).no_session);
        assert!(!args(&[]).no_session);
    }

    #[test]
    fn a_folder_as_workspace_is_read_in_both_spellings() {
        assert!(args(&["-openFoldersAsWorkspace"]).open_folders_as_workspace);
        assert!(args(&["--open-folders-as-workspace"]).open_folders_as_workspace);
        assert!(!args(&[]).open_folders_as_workspace);
    }

    #[test]
    fn a_dash_word_takes_no_value() {
        let error = parse(["-ro=1"]).unwrap_err();
        assert!(error.contains("takes no value"), "{error}");
    }

    #[test]
    fn a_position_is_a_line_and_a_column() {
        let a = args(&["-p", "3,7"]);
        assert_eq!(a.line, Some(3));
        assert_eq!(a.column, Some(7));
        assert_eq!(a.caret(), Some((2, 6)));
        let a = args(&["--position=3,7"]);
        assert_eq!(a.caret(), Some((2, 6)));
        // Spaces around the comma are the shell's doing, not a mistake.
        assert_eq!(args(&["-p", "3, 7"]).caret(), Some((2, 6)));
    }

    #[test]
    fn a_position_that_is_not_one_is_refused() {
        for value in ["3", "3,", ",7", "0,7", "3,0", "3,x"] {
            assert!(parse(["-p".to_string(), value.to_string()]).is_err(), "{value}");
            assert!(
                parse([format!("--position={value}")]).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn a_line_after_a_position_wins_for_the_line_alone() {
        let a = args(&["-p", "3,7", "--line", "9"]);
        assert_eq!(a.caret(), Some((8, 6)));
    }

    #[test]
    fn a_plugin_message_is_read_in_both_spellings() {
        // The manual's own example: several plugins' arguments in one string,
        // with the semicolons and the `=` the protocol names. This side never
        // parses it -- only the plugin knows what its own arguments mean.
        let one = "NppExecScriptPath=/tmp/init.py;mimeToolsSettings=disable";
        let long = format!("--plugin-message={one}");
        assert_eq!(args(&[&long]).plugin_message.as_deref(), Some(one));
        assert_eq!(args(&["-pluginMessage", one]).plugin_message.as_deref(), Some(one));
        let pad = format!("-pluginMessage={one}");
        assert_eq!(args(&[&pad]).plugin_message.as_deref(), Some(one));
        assert_eq!(args(&[]).plugin_message, None);
        // A word that takes a value says so when it has not been given one.
        assert!(parse(["--plugin-message"]).is_err());
        assert!(parse(["-pluginMessage"]).is_err());
    }

    #[test]
    fn a_launch_that_carries_a_plugin_message_opens_its_own_window() {
        // The window that is already up read its plugins at start-up, so handing
        // it the string over the bus would drop it silently.
        let a = args(&["-pluginMessage=A.x=1"]);
        assert!(a.opens_its_own_window());
    }

    #[test]
    fn ghost_typing_is_read_from_the_three_words_and_the_speeds() {
        // `-qn`, `-qt` and `-qf` name one text between them, in the manual's own
        // spellings.
        assert_eq!(
            args(&["-qn=caret"]).ghost,
            Some(ghost::Request::Quote("caret".to_string()))
        );
        assert_eq!(
            args(&["-qt", "Hello there"]).ghost,
            Some(ghost::Request::Text("Hello there".to_string()))
        );
        assert_eq!(
            args(&["-qf=/tmp/poem.txt"]).ghost,
            Some(ghost::Request::File(PathBuf::from("/tmp/poem.txt")))
        );
        assert_eq!(args(&["x.txt"]).ghost, None);
        // The speed is a switch of its own and defaults to the middle one: the
        // manual's speed switches are optional, and a launch that named none
        // still types.
        assert_eq!(args(&[]).ghost_speed, ghost::Speed::Fast);
        assert_eq!(args(&["-qSpeed1"]).ghost_speed, ghost::Speed::Slow);
        assert_eq!(args(&["-qSpeed2"]).ghost_speed, ghost::Speed::Fast);
        assert_eq!(args(&["-qSpeed3"]).ghost_speed, ghost::Speed::Fastest);
        // `-lLang` is the language the manual pairs with these, and it stays the
        // switch it always was: the two are separate fields because a ghost-type
        // run can ask for a highlighter and a plain launch can name one.
        let both = args(&["-qt=hi", "-LRust"]);
        assert_eq!(both.language.as_deref(), Some("Rust"));
        assert!(both.ghost.is_some());
        // Two texts on one line is refused rather than the last one winning.
        let error = parse(["-qn=caret", "-qt=hi"]).unwrap_err();
        assert!(error.contains("-qn"), "{error}");
        // A word with no value says which one wanted one.
        let error = parse(["-qt"]).unwrap_err();
        assert!(error.contains("-qt"), "{error}");
        // A ghost-type run is a window of its own: the window that is up has
        // already typed whatever it was typing.
        assert!(args(&["-qt=hi"]).opens_its_own_window());
    }

    #[test]
    fn the_usage_text_documents_every_dash_word() {
        let text = usage();
        for (word, _, _) in DASHED {
            assert!(text.contains(&format!("-{word}")), "missing -{word}");
        }
    }

    #[test]
    fn a_user_defined_language_is_read_in_both_spellings() {
        assert_eq!(args(&["-udl=Logfile"]).udl.as_deref(), Some("Logfile"));
        // A name with spaces is the shell's business: quoted, it arrives as one
        // word, and the parser does not care how it got here.
        assert_eq!(
            args(&["-udl", "My UDL"]).udl.as_deref(),
            Some("My UDL")
        );
        assert_eq!(
            args(&["--udl=Logfile"]).udl.as_deref(),
            Some("Logfile")
        );
        assert_eq!(args(&[]).udl, None);
        // The two language switches are separate fields rather than one, because
        // they name different registries: only the front-end knows which of the
        // two it has, and a parser that picked one would be guessing.
        let both = args(&["-L", "Python", "-udl=Logfile"]);
        assert_eq!(both.language.as_deref(), Some("Python"));
        assert_eq!(both.udl.as_deref(), Some("Logfile"));
        let error = parse(["-udl"]).unwrap_err();
        assert!(error.contains("language name"), "{error}");
    }

    #[test]
    fn full_read_only_is_a_switch_of_its_own() {
        // `-ro` marks the files the command line named, `-fullReadOnly` every
        // document the run opens -- the session's tabs among them.
        let a = args(&["-fullReadOnly", "x.txt"]);
        assert!(a.full_read_only);
        assert!(!a.read_only);
        assert!(args(&["--full-read-only"]).full_read_only);
        assert!(!args(&[]).full_read_only);
    }

    #[test]
    fn a_notepad_replacement_prints_through_the_shells_word() {
        // `/p` is a path until the switch says otherwise, which is exactly why
        // Notepad++ has the switch: Windows passes it when a file is printed
        // from the Explorer menu, and a path beginning with a slash is a real
        // path on this side.
        let plain = args(&["/p", "x.txt"]);
        assert!(!plain.quick_print);
        assert_eq!(
            plain.files,
            vec![PathBuf::from("/p"), PathBuf::from("x.txt")]
        );
        for word in ["/p", "/P"] {
            let printing = args(&["-notepadStyleCmdline", word, "x.txt"]);
            assert!(printing.quick_print, "{word}");
            assert_eq!(printing.files, vec![PathBuf::from("x.txt")], "{word}");
        }
        // The option the shell word is converted into is one of ours as well, so
        // a script can ask to print and leave without the Windows spelling.
        assert!(args(&["-quickPrint", "x.txt"]).quick_print);
        assert!(args(&["--quick-print", "x.txt"]).quick_print);
        // And the switch on its own changes nothing: it only says how to read a
        // word that may never come.
        let alone = args(&["-notepadStyleCmdline", "x.txt"]);
        assert!(!alone.quick_print);
        assert_eq!(alone.files, vec![PathBuf::from("x.txt")]);
    }

    #[test]
    fn no_plugin_is_read_in_both_spellings() {
        assert!(args(&["-noPlugin", "x.txt"]).no_plugin);
        assert!(args(&["--no-plugin", "x.txt"]).no_plugin);
        assert!(!args(&[]).no_plugin);
    }

    #[test]
    fn monitoring_is_read_in_both_spellings_and_covers_two_sets() {
        // The reference has two switches for one watcher, and the difference is
        // which documents it covers: the ones the line named, or every one the
        // run opens. They are separate fields here for the same reason.
        assert!(args(&["-monitor", "x.txt"]).monitor);
        assert!(args(&["--monitor", "x.txt"]).monitor);
        assert!(!args(&["-monitor", "x.txt"]).monitor_all);
        assert!(args(&["-monitoringMode", "x.txt"]).monitor_all);
        assert!(args(&["--monitoring-mode", "x.txt"]).monitor_all);
        assert!(!args(&["-monitoringMode", "x.txt"]).monitor);
        assert!(!args(&["x.txt"]).monitor);
        // Neither takes a value: `-monitor=1` is a command line with a mistake
        // in it, and saying so beats reading it as a file called `=1`.
        assert!(parse(["-monitor=1"]).is_err());
        assert!(parse(["-monitoringMode=2"]).is_err());
    }

    #[test]
    fn a_switch_about_the_document_beats_the_running_window() {
        // Handing a file to the window that is already up carries a path and a
        // caret and nothing else, so a launch that named a language or a
        // read-only buffer has to open its own window or lose the switch.
        assert!(!args(&["x.txt"]).opens_its_own_window());
        assert!(args(&["-n"]).opens_its_own_window());
        for list in [
            vec!["-ro", "x.txt"],
            vec!["-nosession", "x.txt"],
            vec!["-L", "Python", "x.txt"],
            vec!["-openFoldersAsWorkspace", "src"],
            vec!["-udl=Logfile", "x.txt"],
            vec!["-fullReadOnly", "x.txt"],
            vec!["-quickPrint", "x.txt"],
            vec!["-noPlugin", "x.txt"],
            vec!["-monitor", "x.txt"],
            vec!["-monitoringMode", "x.txt"],
        ] {
            assert!(args(&list).opens_its_own_window(), "{list:?}");
        }
        // A position does not: the bus carries one.
        assert!(!args(&["-p", "3,7", "x.txt"]).opens_its_own_window());
    }

    #[test]
    fn a_switch_after_a_file_is_still_a_switch() {
        // Notepad++ accepts `file.txt -w`, and so does every editor that lets
        // the shell put the file first.
        let a = args(&["file.txt", "-w"]);
        assert!(a.wait);
        assert_eq!(a.files, vec![PathBuf::from("file.txt")]);
    }
}
