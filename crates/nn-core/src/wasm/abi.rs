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

//! The calling convention between the editor and a plugin.
//!
//! A plugin is a module that exports four functions and imports a handful. The
//! exports are how the editor asks what the plugin is called and what it can
//! do; the imports are the only way the plugin can reach the document. Nothing
//! else crosses the boundary, which is what makes the sandbox a sandbox: a
//! plugin cannot open a file, spawn a process, or read the clipboard unless a
//! host function here says it can.
//!
//! # Exports
//!
//! | export | signature | meaning |
//! |---|---|---|
//! | `npp_name` | `() -> i32` | pointer to a NUL-terminated UTF-8 name |
//! | `npp_command_count` | `() -> i32` | how many commands the plugin offers |
//! | `npp_command_name` | `(i32) -> i32` | pointer to command `i`'s name |
//! | `npp_run` | `(i32) -> ()` | run command `i` |
//! | `npp_message` | `() -> ()` | optional: a message is waiting to be read |
//! | `npp_be_notified` | `(i32) -> ()` | optional: an editor event, [`Notify`]'s code |
//! | `npp_lex_in` | `() -> i32` | optional: where the host writes a line to lex |
//! | `npp_lex_out` | `() -> i32` | optional: where one style byte per character goes |
//! | `npp_lex` | `(i32, i32) -> i32` | optional: style the `len` bytes at that address |
//!
//! Strings are NUL-terminated rather than length-prefixed because the plugin
//! author writes them in their own language's static data, where a C string is
//! the thing that already exists. A length prefix would mean every plugin
//! carries a small constructor to build one.
//!
//! # Imports
//!
//! All from the module `npp`. Every one takes and returns `i32`; a pointer is
//! an offset into the plugin's own memory, and a length is a byte count.
//!
//! | import | signature | meaning |
//! |---|---|---|
//! | `log` | `(ptr, len)` | append a line to the plugin log |
//! | `text_len` | `() -> i32` | the document's length in bytes |
//! | `text_read` | `(offset, ptr, len) -> i32` | copy document bytes into plugin memory |
//! | `text_replace` | `(ptr, len) -> i32` | replace the whole document |
//! | `text_insert` | `(pos, ptr, len) -> i32` | insert at a byte offset |
//! | `text_replace_range` | `(pos, len, ptr, len) -> i32` | replace `len` bytes at `pos` |
//! | `caret` | `() -> i32` | the caret's byte offset |
//! | `set_caret` | `(pos)` | move the caret |
//! | `line_count` | `() -> i32` | how many lines the document has |
//! | `line_start` | `(line) -> i32` | the byte offset of line `line`'s first byte |
//! | `line_len` | `(line) -> i32` | line `line`'s length in bytes, without its terminator |
//! | `line_of_pos` | `(pos) -> i32` | which line byte `pos` is on |
//! | `sel_start` | `() -> i32` | the selection's lower byte offset |
//! | `sel_end` | `() -> i32` | the selection's upper byte offset |
//! | `set_sel` | `(start, end)` | select from `start` to `end` |
//! | `panel_add` | `(ptr, len) -> i32` | open a panel titled by that string; the answer is its handle |
//! | `panel_text` | `(panel, ptr, len) -> i32` | what the panel shows |
//! | `panel_title` | `(panel, ptr, len) -> i32` | retitle a panel |
//! | `panel_close` | `(panel) -> i32` | take a panel down |
//! | `lex_state` | `() -> i32` | the state the previous line left, as [`crate::lexer::LexState`]'s byte |
//! | `set_lex_state` | `(state)` | what the next line continues from |
//! | `doc_count` | `() -> i32` | how many documents the session has open |
//! | `doc_path` | `(doc, ptr, len) -> i32` | copy document `doc`'s path into plugin memory |
//! | `doc_text_len` | `(doc) -> i32` | document `doc`'s length in bytes |
//! | `doc_text_read` | `(doc, offset, ptr, len) -> i32` | copy bytes of another document |
//! | `config_dir` | `(ptr, len) -> i32` | copy the folder a plugin may keep files in |
//! | `indicator_add` | `(start, len, id) -> i32` | colour a byte range |
//! | `indicator_clear` | `(start, len, id) -> i32` | give one back |
//! | `marker_add` | `(line, kind) -> i32` | put a mark in the margin |
//! | `marker_clear` | `(line, kind) -> i32` | take one out |
//! | `menu_command` | `(ptr, len) -> i32` | ask the editor to run the command named by that string |
//! | `check` | `(command, on) -> i32` | tick or untick one of the plugin's own rows |
//! | `checked` | `(command) -> i32` | whether a row is ticked |
//!
//! `text_read` returns how many bytes it copied, which is fewer than asked for
//! at the end of the document. `text_replace`, `text_insert` and
//! `text_replace_range` return zero on success and non-zero on refusal -- a
//! read-only document, or an offset past the end -- so a plugin can tell the
//! difference between "done" and "the editor said no" without a second call.
//!
//! # Everything is a byte offset
//!
//! Lengths and offsets are bytes, not characters, because that is what a plugin
//! written in C, Rust or Zig can measure for the UTF-8 it is handed. The editor
//! works in characters internally and converts at the boundary, which is the
//! one place that knowledge belongs: a plugin that mixed the two would corrupt
//! a document on its first non-ASCII line, and every port would have to get the
//! same conversion right.
//!
//! The line functions are the exception in the way they read: a *line index*
//! counts lines, as the name says. `line_start`, `line_len` and `line_of_pos`
//! are offered because a line-oriented command -- align this column, find the
//! shortest line -- should not have to copy the whole document to find out
//! where a line begins, and the intraline offsets those functions return are
//! bytes again.
//!
//! # What a plugin can reach besides the document
//!
//! Five groups, and each answers a different question.
//!
//! **Panels.** `panel_add` opens one and answers a handle; `panel_text` says
//! what it shows, `panel_title` renames it and `panel_close` takes it down. A
//! handle is an index in the list of panels that plugin has open, so it is
//! stable for as long as the panel is, and the panels themselves outlive the
//! command that made them: a plugin opens its panel once and fills it in as it
//! finds things to say. What the host does with them is the host's business --
//! dock it, float it, or drop it -- which is why nothing here says where it
//! goes.
//!
//! **A lexer.** Three exports and two host functions, described on
//! [`EXPORT_LEX`].
//!
//! **Other documents.** `doc_count`, `doc_path`, `doc_text_len` and
//! `doc_text_read` reach every document the session has open, by index in tab
//! order, with the one in front somewhere in the list. They are read-only:
//! there is no `doc_text_replace`, because a command's edit is the document the
//! reader ran the command on, and a plugin writing to a tab behind their back
//! is a change with no undo entry in it. `config_dir` is the folder a plugin may
//! keep its own files in, which is the settings folder the editor already has
//! rather than a new one.
//!
//! **Indicators and markers.** `indicator_add` colours a byte range -- a lint
//! warning, a spelling mistake -- and `marker_add` puts a bookmark-like mark in
//! the margin of a line. Both are the plugin's to clear: nothing else takes a
//! plugin's marks away, and both survive the command that made them.
//!
//! **The menu.** `menu_command` asks the editor to run one of its own commands,
//! by the name the menu shows; `check` and `checked` are the tick on one of the
//! plugin's own rows, which is how a plugin's command can be a setting that is
//! on or off.

use super::{Error, Host, Instance, Module, Value};

/// The import module every host function lives in.
pub const HOST_MODULE: &str = "npp";

pub const LOG: &str = "log";
pub const STATUS: &str = "status";
pub const SEND: &str = "send";
pub const MSG_LEN: &str = "msg_len";
pub const MSG_READ: &str = "msg_read";
pub const MSG_FROM: &str = "msg_from";
pub const TEXT_LEN: &str = "text_len";
pub const TEXT_READ: &str = "text_read";
pub const TEXT_REPLACE: &str = "text_replace";
pub const TEXT_INSERT: &str = "text_insert";
pub const TEXT_REPLACE_RANGE: &str = "text_replace_range";
pub const CARET: &str = "caret";
pub const SET_CARET: &str = "set_caret";
pub const LINE_COUNT: &str = "line_count";
pub const LINE_START: &str = "line_start";
pub const LINE_LEN: &str = "line_len";
pub const LINE_OF_POS: &str = "line_of_pos";
pub const SEL_START: &str = "sel_start";
pub const SEL_END: &str = "sel_end";
pub const SET_SEL: &str = "set_sel";
pub const PANEL_ADD: &str = "panel_add";
pub const PANEL_TEXT: &str = "panel_text";
pub const PANEL_TITLE: &str = "panel_title";
pub const PANEL_CLOSE: &str = "panel_close";
pub const LEX_STATE: &str = "lex_state";
pub const SET_LEX_STATE: &str = "set_lex_state";
pub const DOC_COUNT: &str = "doc_count";
pub const DOC_PATH: &str = "doc_path";
pub const DOC_TEXT_LEN: &str = "doc_text_len";
pub const DOC_TEXT_READ: &str = "doc_text_read";
pub const CONFIG_DIR: &str = "config_dir";
pub const INDICATOR_ADD: &str = "indicator_add";
pub const INDICATOR_CLEAR: &str = "indicator_clear";
pub const MARKER_ADD: &str = "marker_add";
pub const MARKER_CLEAR: &str = "marker_clear";
pub const MENU_COMMAND: &str = "menu_command";
pub const CHECK: &str = "check";
pub const CHECKED: &str = "checked";

/// Every host function, in the order the documentation lists them. The app's
/// host implementation matches on these, and a test asserts the list and the
/// implementation agree.
///
/// Additions are made for a plugin that exists, not in anticipation of one: the
/// list is a promise the host has to keep, and a function nothing calls is a
/// function whose behaviour will be discovered by the first plugin that tries
/// it. The line and selection calls are here because the three ports that came
/// with this version needed them, and for no other reason.
pub const HOST_FUNCTIONS: &[&str] = &[
    LOG,
    STATUS,
    SEND,
    MSG_LEN,
    MSG_READ,
    MSG_FROM,
    TEXT_LEN,
    TEXT_READ,
    TEXT_REPLACE,
    TEXT_INSERT,
    TEXT_REPLACE_RANGE,
    CARET,
    SET_CARET,
    LINE_COUNT,
    LINE_START,
    LINE_LEN,
    LINE_OF_POS,
    SEL_START,
    SEL_END,
    SET_SEL,
    PANEL_ADD,
    PANEL_TEXT,
    PANEL_TITLE,
    PANEL_CLOSE,
    LEX_STATE,
    SET_LEX_STATE,
    DOC_COUNT,
    DOC_PATH,
    DOC_TEXT_LEN,
    DOC_TEXT_READ,
    CONFIG_DIR,
    INDICATOR_ADD,
    INDICATOR_CLEAR,
    MARKER_ADD,
    MARKER_CLEAR,
    MENU_COMMAND,
    CHECK,
    CHECKED,
];

pub const EXPORT_NAME: &str = "npp_name";
pub const EXPORT_COMMAND_COUNT: &str = "npp_command_count";
pub const EXPORT_COMMAND_NAME: &str = "npp_command_name";
pub const EXPORT_RUN: &str = "npp_run";

/// The optional entry point a message is delivered to.
///
/// Optional because most plugins have nothing to say about one, and a plugin
/// without it is not broken: the host asks, is told there is no handler, and
/// moves on. It takes no arguments -- the payload is read with
/// [`MSG_LEN`] and [`MSG_READ`], the same way a command reads the document --
/// because this ABI has no allocator the host could copy a variable-length
/// string into.
pub const EXPORT_MESSAGE: &str = "npp_message";

/// The optional entry point an editor notification is delivered to.
///
/// Optional for the same reason [`EXPORT_MESSAGE`] is, and shaped the same way
/// except that the notification is the one argument: the code is small and
/// fixed, so unlike a payload it can be passed. The numbers are
/// [`Notify`]'s, which are Notepad++'s own, so a plugin ported from there
/// compares against the constant it already has.
pub const EXPORT_NOTIFY: &str = "npp_be_notified";

/// The three exports a plugin's own lexer is made of.
///
/// A plugin that offers syntax highlighting says where its two buffers are
/// (`npp_lex_in` and `npp_lex_out`, no arguments, one address each), and then
/// styles what the host wrote into the first one: `npp_lex(ptr, len)` reads
/// `len` bytes of text and leaves one style byte per character at the address
/// `npp_lex_out` gave, answering how many it wrote. The addresses are the
/// plugin's own because this interpreter has no allocator and the host cannot
/// find room in a memory that is not its own; a plugin that wants longer lines
/// declares bigger buffers.
///
/// The state a lexer carries from one line to the next lives in the editor, not
/// in the plugin: the interpreter refuses the globals a plugin would need to
/// keep it, so it is handed back and forth through [`LEX_STATE`] and
/// [`SET_LEX_STATE`].
pub const EXPORT_LEX_IN: &str = "npp_lex_in";
pub const EXPORT_LEX_OUT: &str = "npp_lex_out";
pub const EXPORT_LEX: &str = "npp_lex";

/// The set of events a plugin can be told about.
///
/// The names and the numbers are Notepad++'s: a plugin author reading the
/// `NPPN_*` list finds the same ones here, with the same values, and a port that
/// compares `code == NPPN_FILESAVED` still means what it meant. What is not the
/// same is the delivery -- here a notification is a call to
/// [`EXPORT_NOTIFY`] with the code as its argument, where Notepad++ posts a
/// struct through `beNotified`.
///
/// Only the events this editor can actually raise are here. A name nothing
/// sends is a promise the host does not keep: a plugin that waits for
/// `NPPN_FILEDELETED` would wait forever, and it is better not to have the
/// constant than to have one that never arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Notify {
    /// The editor has finished starting and the plugins are enabled.
    Ready,
    /// The tool bar has been built and a plugin may add its button.
    ToolbarModification,
    /// A document is about to be closed.
    FileBeforeClose,
    /// A document has been opened.
    FileOpened,
    /// A document has been closed.
    FileClosed,
    /// A path is about to be read into a new document.
    FileBeforeOpen,
    /// A document is about to be written.
    FileBeforeSave,
    /// A document has been written.
    FileSaved,
    /// The editor is going away.
    Shutdown,
    /// A different document is in front.
    BufferActivated,
    /// The document in front was given another language.
    LanguageChanged,
    /// The styles of the language in front were changed.
    WordStylesUpdated,
    /// A chord was rebound in the Shortcut Mapper.
    ShortcutRemapped,
    /// A file is about to be loaded into a document that already exists.
    FileBeforeLoad,
    /// A file could not be read.
    FileLoadFailed,
    /// The document in front was set read-only, or had that taken back.
    ReadOnlyChanged,
    /// The tabs were reordered.
    DocOrderChanged,
}

impl Notify {
    /// Every event, in the order the documentation lists them.
    pub const ALL: [Notify; 17] = [
        Notify::Ready,
        Notify::ToolbarModification,
        Notify::FileBeforeClose,
        Notify::FileOpened,
        Notify::FileClosed,
        Notify::FileBeforeOpen,
        Notify::FileBeforeSave,
        Notify::FileSaved,
        Notify::Shutdown,
        Notify::BufferActivated,
        Notify::LanguageChanged,
        Notify::WordStylesUpdated,
        Notify::ShortcutRemapped,
        Notify::FileBeforeLoad,
        Notify::FileLoadFailed,
        Notify::ReadOnlyChanged,
        Notify::DocOrderChanged,
    ];

    /// Notepad++'s number for this event, which is what a plugin is handed.
    pub const fn code(self) -> i32 {
        match self {
            Notify::Ready => 1001,
            Notify::ToolbarModification => 1002,
            Notify::FileBeforeClose => 1003,
            Notify::FileOpened => 1004,
            Notify::FileClosed => 1005,
            Notify::FileBeforeOpen => 1006,
            Notify::FileBeforeSave => 1007,
            Notify::FileSaved => 1008,
            Notify::Shutdown => 1009,
            Notify::BufferActivated => 1010,
            Notify::LanguageChanged => 1011,
            Notify::WordStylesUpdated => 1012,
            Notify::ShortcutRemapped => 1013,
            Notify::FileBeforeLoad => 1014,
            Notify::FileLoadFailed => 1015,
            Notify::ReadOnlyChanged => 1016,
            Notify::DocOrderChanged => 1017,
        }
    }

    /// The name the manual and a plugin's source use, `NPPN_` and all.
    pub const fn name(self) -> &'static str {
        match self {
            Notify::Ready => "NPPN_READY",
            Notify::ToolbarModification => "NPPN_TBMODIFICATION",
            Notify::FileBeforeClose => "NPPN_FILEBEFORECLOSE",
            Notify::FileOpened => "NPPN_FILEOPENED",
            Notify::FileClosed => "NPPN_FILECLOSED",
            Notify::FileBeforeOpen => "NPPN_FILEBEFOREOPEN",
            Notify::FileBeforeSave => "NPPN_FILEBEFORESAVE",
            Notify::FileSaved => "NPPN_FILESAVED",
            Notify::Shutdown => "NPPN_SHUTDOWN",
            Notify::BufferActivated => "NPPN_BUFFERACTIVATED",
            Notify::LanguageChanged => "NPPN_LANGCHANGED",
            Notify::WordStylesUpdated => "NPPN_WORDSTYLESUPDATED",
            Notify::ShortcutRemapped => "NPPN_SHORTCUTREMAPPED",
            Notify::FileBeforeLoad => "NPPN_FILEBEFORELOAD",
            Notify::FileLoadFailed => "NPPN_FILELOADFAILED",
            Notify::ReadOnlyChanged => "NPPN_READONLYCHANGED",
            Notify::DocOrderChanged => "NPPN_DOCORDERCHANGED",
        }
    }

    /// The event `code` names, or `None` for a number this build does not raise.
    pub fn from_code(code: i32) -> Option<Notify> {
        Notify::ALL.into_iter().find(|event| event.code() == code)
    }

    /// The event `name` names, with or without the `NPPN_` prefix.
    pub fn from_name(name: &str) -> Option<Notify> {
        let wanted = match name.get(..5) {
            Some(prefix) if prefix.eq_ignore_ascii_case("NPPN_") => &name[5..],
            _ => name,
        };
        Notify::ALL.into_iter().find(|event| {
            event
                .name()
                .strip_prefix("NPPN_")
                .is_some_and(|short| short.eq_ignore_ascii_case(wanted))
        })
    }
}

/// The longest string a plugin may hand back. A name is a label in a menu; a
/// plugin that wants to return a kilobyte of text has misunderstood the
/// interface, and reading until a NUL that never comes would hang the editor.
pub const MAX_STRING: usize = 256;

/// Reads a NUL-terminated UTF-8 string out of a plugin's memory.
///
/// Returns `None` for a pointer outside the memory, a string with no NUL
/// within [`MAX_STRING`], or bytes that are not UTF-8. All three are the same
/// answer to the caller -- there is no name here -- and distinguishing them
/// would only produce error messages about a plugin that is already broken.
pub fn read_string(memory: &[u8], ptr: u32) -> Option<String> {
    let start = ptr as usize;
    let rest = memory.get(start..)?;
    let end = rest.iter().take(MAX_STRING).position(|&b| b == 0)?;
    std::str::from_utf8(&rest[..end]).ok().map(str::to_owned)
}

/// Copies `bytes` into a plugin's memory at `ptr`, returning how many fitted.
///
/// Used by the host side of `text_read`: the plugin says where it wants the
/// bytes and how many it can take, and gets back the count it actually got.
pub fn write_bytes(memory: &mut [u8], ptr: u32, bytes: &[u8]) -> usize {
    let start = ptr as usize;
    let Some(slot) = memory.get_mut(start..) else {
        return 0;
    };
    let n = slot.len().min(bytes.len());
    slot[..n].copy_from_slice(&bytes[..n]);
    n
}

/// A loaded plugin: an instance plus the name and commands read out of it.
pub struct Plugin {
    instance: Instance,
    name: String,
    commands: Vec<String>,
}

impl Plugin {
    /// Loads a plugin from its bytes.
    ///
    /// `fallback` names the plugin when it does not export `npp_name` -- the
    /// file's stem, in practice. A plugin with no name is still usable; a
    /// plugin with no `npp_run` is not, and that is the one thing this
    /// refuses.
    pub fn load(bytes: &[u8], fallback: &str, host: Box<dyn Host>) -> Result<Plugin, Error> {
        let module = Module::parse(bytes)?;
        if module.export_func(EXPORT_RUN).is_none() {
            let offered = module.func_exports();
            return Err(Error::Host(format!(
                "the plugin does not export `{EXPORT_RUN}`; it offers {}",
                if offered.is_empty() {
                    "nothing".to_string()
                } else {
                    offered.join(", ")
                }
            )));
        }
        let mut instance = Instance::new(module, host)?;
        let name = instance
            .call_export_sharing(EXPORT_NAME, &[])
            .ok()
            .and_then(|values| values.first().copied())
            .and_then(Value::as_u32)
            .and_then(|ptr| read_string(instance.memory(), ptr))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| fallback.to_owned());
        let count = instance
            .call_export_sharing(EXPORT_COMMAND_COUNT, &[])
            .ok()
            .and_then(|values| values.first().copied())
            .and_then(Value::as_i32)
            .unwrap_or(0)
            .clamp(0, 64);
        let mut commands = Vec::new();
        for index in 0..count {
            let name = instance
                .call_export_sharing(EXPORT_COMMAND_NAME, &[Value::I32(index)])
                .ok()
                .and_then(|values| values.first().copied())
                .and_then(Value::as_u32)
                .and_then(|ptr| read_string(instance.memory(), ptr));
            if let Some(name) = name {
                commands.push(name);
            }
        }
        Ok(Plugin { instance, name, commands })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn commands(&self) -> &[String] {
        &self.commands
    }

    /// Runs command `index`. The index is checked against the list read at
    /// load, so a stale menu entry cannot ask for a command that is not there.
    pub fn run(&mut self, index: usize) -> Result<(), Error> {
        if index >= self.commands.len() {
            return Err(Error::Host(format!(
                "`{}` has no command {index}",
                self.name
            )));
        }
        self.instance.call_export(EXPORT_RUN, &[Value::I32(index as i32)])?;
        Ok(())
    }

    /// Hands the plugin a message, if it exports a handler for one.
    ///
    /// Returns whether there was a handler. The message itself is not an
    /// argument: the plugin reads it with `msg_len`, `msg_read` and `msg_from`,
    /// because a plugin's memory is its own and only the plugin knows where it
    /// can spare the room.
    pub fn message(&mut self) -> Result<bool, Error> {
        match self.instance.call_export(EXPORT_MESSAGE, &[]) {
            Ok(_) => Ok(true),
            Err(Error::NoSuchExport(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Whether the module exports `name`. Asked before a call rather than by
    /// making one, because a lexer's two buffer addresses are exports that
    /// exist or do not, not calls that can fail.
    pub fn has_export(&self, name: &str) -> bool {
        self.instance.module().export_func(name).is_some()
    }

    /// Hands the plugin `event`, if it exports a handler for notifications.
    ///
    /// Returns whether there was a handler, the same answer [`Plugin::message`]
    /// gives: a plugin that wants to know when a file is saved says so by
    /// exporting [`EXPORT_NOTIFY`], and one that does not is not broken.
    pub fn notify(&mut self, event: Notify) -> Result<bool, Error> {
        match self
            .instance
            .call_export(EXPORT_NOTIFY, &[Value::I32(event.code())])
        {
            Ok(_) => Ok(true),
            Err(Error::NoSuchExport(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Whether the module offers syntax highlighting.
    ///
    /// All three exports or none: a plugin with an entry point but no buffers
    /// has nowhere for the line to go, and calling it would be reading whatever
    /// address it happened to leave on the stack.
    pub fn has_lexer(&self) -> bool {
        self.has_export(EXPORT_LEX) && self.has_export(EXPORT_LEX_IN) && self.has_export(EXPORT_LEX_OUT)
    }

    /// Styles `text` with the plugin's own lexer: one style byte per character.
    ///
    /// `None` for a plugin with no lexer, for a line the plugin's input buffer
    /// is too small to hold, and for a handler that said it could not -- all
    /// three are the same answer to the caller, which falls back to the
    /// language's own lexer rather than painting a document from a guess.
    pub fn lex(&mut self, text: &str) -> Option<Vec<u8>> {
        let input = self.address(EXPORT_LEX_IN)?;
        let output = self.address(EXPORT_LEX_OUT)?;
        // A short write would hand the plugin a `len` its own buffer cannot
        // hold, so a line that does not fit is refused here rather than read
        // past the end there.
        if write_bytes(self.instance.memory_mut(), input, text.as_bytes()) != text.len() {
            return None;
        }
        let count = self
            .instance
            .call_export(
                EXPORT_LEX,
                &[Value::I32(input as i32), Value::I32(text.len() as i32)],
            )
            .ok()?
            .first()
            .copied()?
            .as_i32()?;
        if count < 0 {
            return None;
        }
        let start = output as usize;
        let end = start.checked_add(count as usize)?;
        self.instance.memory().get(start..end).map(<[u8]>::to_vec)
    }

    /// The address an export takes no arguments and answers with, if it is one.
    fn address(&mut self, export: &str) -> Option<u32> {
        self.instance
            .call_export(export, &[])
            .ok()?
            .first()
            .copied()?
            .as_u32()
    }

    /// The instance, for the host to inspect after a command has run.
    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    pub fn instance_mut(&mut self) -> &mut Instance {
        &mut self.instance
    }

    /// One line for the plugin log: what it is called and what it offers.
    pub fn describe(&self) -> String {
        match self.commands.len() {
            0 => format!("{} (no commands)", self.name),
            1 => format!("{} (1 command: {})", self.name, self.commands[0]),
            n => format!("{} ({n} commands: {})", self.name, self.commands.join(", ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm::NullHost;

    fn leb(mut value: u32) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (value & 0x7F) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    fn sleb(mut value: i32) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (value & 0x7F) as u8;
            value >>= 7;
            let done = (value == 0 && byte & 0x40 == 0) || (value == -1 && byte & 0x40 != 0);
            if done {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }

    fn section(id: u8, body: Vec<u8>) -> Vec<u8> {
        let mut out = vec![id];
        out.extend(leb(body.len() as u32));
        out.extend(body);
        out
    }

    fn vec_of(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = leb(items.len() as u32);
        for item in items {
            out.extend_from_slice(item);
        }
        out
    }

    /// Builds a plugin module exporting the four entry points, with `name` and
    /// `commands` in its data segment. `with_run` is false for the test that
    /// checks a plugin without an entry point is refused.
    fn build(name: &str, commands: &[&str], with_run: bool) -> Vec<u8> {
        let mut data = Vec::new();
        let mut name_at = 0u32;
        let mut command_at = Vec::new();
        for (i, text) in std::iter::once(name).chain(commands.iter().copied()).enumerate() {
            let at = data.len() as u32;
            data.extend_from_slice(text.as_bytes());
            data.push(0);
            if i == 0 {
                name_at = at;
            } else {
                command_at.push(at);
            }
        }

        // type 0: () -> i32, type 1: (i32) -> i32, type 2: (i32) -> ()
        let types = vec_of(&[
            vec![0x60, 0, 1, 0x7F],
            vec![0x60, 1, 0x7F, 1, 0x7F],
            vec![0x60, 1, 0x7F, 0],
        ]);

        let mut name_body = vec![0x41];
        name_body.extend(sleb(name_at as i32));
        name_body.push(0x0B);

        let mut count_body = vec![0x41];
        count_body.extend(sleb(commands.len() as i32));
        count_body.push(0x0B);

        // A chain of `if (result i32)` comparing the argument to each index.
        fn chain(at: &[u32], depth: usize) -> Vec<u8> {
            if depth >= at.len() {
                return vec![0x41, 0];
            }
            let mut body = vec![0x20, 0, 0x41];
            body.extend(sleb(depth as i32));
            body.push(0x46); // i32.eq
            body.extend_from_slice(&[0x04, 0x7F]); // if (result i32)
            body.push(0x41);
            body.extend(sleb(at[depth] as i32));
            body.push(0x05); // else
            body.extend(chain(at, depth + 1));
            body.push(0x0B); // end
            body
        }
        let mut command_body = chain(&command_at, 0);
        command_body.push(0x0B);

        let mut funcs = vec![
            (0u32, name_body),
            (0, count_body),
            (1, command_body),
        ];
        if with_run {
            funcs.push((2, vec![0x0B]));
        }
        let function_section = vec_of(&funcs.iter().map(|(t, _)| leb(*t)).collect::<Vec<_>>());
        let code_section = vec_of(
            &funcs
                .iter()
                .map(|(_, body)| {
                    let mut locals = vec![0u8]; // no local groups
                    locals.extend_from_slice(body);
                    let mut out = leb(locals.len() as u32);
                    out.extend(locals);
                    out
                })
                .collect::<Vec<_>>(),
        );

        let mut exports = vec![
            (EXPORT_NAME, 0u32),
            (EXPORT_COMMAND_COUNT, 1),
            (EXPORT_COMMAND_NAME, 2),
        ];
        if with_run {
            exports.push((EXPORT_RUN, 3));
        }
        let export_section = vec_of(
            &exports
                .iter()
                .map(|(name, index)| {
                    let mut out = leb(name.len() as u32);
                    out.extend_from_slice(name.as_bytes());
                    out.push(0x00);
                    out.extend(leb(*index));
                    out
                })
                .collect::<Vec<_>>(),
        );

        let mut data_body = leb(1);
        data_body.extend_from_slice(&[0x00, 0x41, 0x00, 0x0B]);
        data_body.extend(leb(data.len() as u32));
        data_body.extend_from_slice(&data);

        let mut bytes = b"\0asm".to_vec();
        bytes.extend_from_slice(&[1, 0, 0, 0]);
        bytes.extend(section(1, types));
        bytes.extend(section(3, function_section));
        bytes.extend(section(5, vec_of(&[vec![0x00, 1]])));
        bytes.extend(section(7, export_section));
        bytes.extend(section(10, code_section));
        bytes.extend(section(11, data_body));
        bytes
    }

    #[test]
    fn a_plugin_reports_its_name_and_commands() {
        let bytes = build("Logfile Tools", &["Sort by time", "Strip blank lines"], true);
        let plugin = Plugin::load(&bytes, "fallback", Box::new(NullHost::default())).unwrap();
        assert_eq!(plugin.name(), "Logfile Tools");
        assert_eq!(plugin.commands(), ["Sort by time", "Strip blank lines"]);
    }

    #[test]
    fn a_plugin_without_a_name_uses_the_fallback() {
        let bytes = build("", &["Only"], true);
        let plugin = Plugin::load(&bytes, "logtool", Box::new(NullHost::default())).unwrap();
        assert_eq!(plugin.name(), "logtool");
    }

    #[test]
    fn a_plugin_without_an_entry_point_is_refused() {
        let bytes = build("Broken", &["Nothing"], false);
        match Plugin::load(&bytes, "broken", Box::new(NullHost::default())) {
            Err(Error::Host(message)) => assert!(message.contains(EXPORT_RUN)),
            Ok(plugin) => panic!("expected a refusal, got {}", plugin.describe()),
            Err(other) => panic!("expected a refusal, got {other}"),
        }
    }

    #[test]
    fn a_plugin_with_no_commands_loads() {
        let bytes = build("Quiet", &[], true);
        let plugin = Plugin::load(&bytes, "quiet", Box::new(NullHost::default())).unwrap();
        assert!(plugin.commands().is_empty());
        assert_eq!(plugin.describe(), "Quiet (no commands)");
    }

    #[test]
    fn running_a_command_that_does_not_exist_is_refused() {
        let bytes = build("Small", &["One"], true);
        let mut plugin = Plugin::load(&bytes, "small", Box::new(NullHost::default())).unwrap();
        assert!(plugin.run(0).is_ok());
        assert!(matches!(plugin.run(1), Err(Error::Host(_))));
    }

    #[test]
    fn describe_counts_the_commands() {
        let one = build("One", &["A"], true);
        let plugin = Plugin::load(&one, "one", Box::new(NullHost::default())).unwrap();
        assert_eq!(plugin.describe(), "One (1 command: A)");
        let two = build("Two", &["A", "B"], true);
        let plugin = Plugin::load(&two, "two", Box::new(NullHost::default())).unwrap();
        assert_eq!(plugin.describe(), "Two (2 commands: A, B)");
    }

    #[test]
    fn a_string_is_read_to_its_nul() {
        let memory = b"hello\0world\0";
        assert_eq!(read_string(memory, 0).as_deref(), Some("hello"));
        assert_eq!(read_string(memory, 6).as_deref(), Some("world"));
    }

    #[test]
    fn a_string_without_a_nul_is_refused() {
        let memory = vec![b'a'; MAX_STRING + 10];
        assert_eq!(read_string(&memory, 0), None);
    }

    #[test]
    fn a_string_outside_memory_is_refused() {
        assert_eq!(read_string(b"hi\0", 99), None);
    }

    #[test]
    fn a_string_that_is_not_utf8_is_refused() {
        assert_eq!(read_string(&[0xFF, 0xFE, 0], 0), None);
    }

    #[test]
    fn writing_bytes_stops_at_the_end_of_memory() {
        let mut memory = vec![0u8; 4];
        assert_eq!(write_bytes(&mut memory, 2, b"abcd"), 2);
        assert_eq!(memory, vec![0, 0, b'a', b'b']);
        assert_eq!(write_bytes(&mut memory, 9, b"x"), 0);
    }

    #[test]
    fn the_host_function_list_is_the_documented_one() {
        assert_eq!(HOST_FUNCTIONS.len(), 38);
        assert!(HOST_FUNCTIONS.contains(&LOG));
        assert!(HOST_FUNCTIONS.contains(&STATUS));
        assert!(HOST_FUNCTIONS.contains(&SEND));
        assert!(HOST_FUNCTIONS.contains(&MSG_READ));
        assert!(HOST_FUNCTIONS.contains(&SET_CARET));
        assert!(HOST_FUNCTIONS.contains(&TEXT_REPLACE_RANGE));
        assert!(HOST_FUNCTIONS.contains(&SET_SEL));
        assert!(HOST_FUNCTIONS.contains(&LINE_OF_POS));
        assert!(HOST_FUNCTIONS.contains(&PANEL_ADD));
        assert!(HOST_FUNCTIONS.contains(&SET_LEX_STATE));
        assert!(HOST_FUNCTIONS.contains(&DOC_TEXT_READ));
        assert!(HOST_FUNCTIONS.contains(&MARKER_CLEAR));
        assert!(HOST_FUNCTIONS.contains(&CHECKED));
    }

    /// The table is a promise: every name in it is distinct, so a host that
    /// matches on them cannot have two rows answering one call.
    #[test]
    fn no_host_function_is_named_twice() {
        let mut seen = std::collections::BTreeSet::new();
        for name in HOST_FUNCTIONS {
            assert!(seen.insert(*name), "`{name}` is listed twice");
        }
    }

    #[test]
    fn a_notification_has_the_number_the_name_and_the_way_back() {
        assert_eq!(Notify::Ready.code(), 1001);
        assert_eq!(Notify::FileSaved.code(), 1008);
        assert_eq!(Notify::FileSaved.name(), "NPPN_FILESAVED");
        for event in Notify::ALL {
            assert_eq!(Notify::from_code(event.code()), Some(event));
            assert_eq!(Notify::from_name(event.name()), Some(event));
        }
    }

    #[test]
    fn a_notification_is_read_with_or_without_its_prefix() {
        assert_eq!(Notify::from_name("NPPN_READY"), Some(Notify::Ready));
        assert_eq!(Notify::from_name("READY"), Some(Notify::Ready));
        assert_eq!(Notify::from_name("nppn_filesaved"), Some(Notify::FileSaved));
        assert_eq!(Notify::from_name("NPPN_NOWHERE"), None);
    }

    #[test]
    fn the_events_are_the_ones_this_editor_raises() {
        // Notepad++'s numbers, which is why the gaps are gaps: 1004 is
        // FILEOPENED and 1006 is FILEBEFOREOPEN, and neither is a typo.
        assert_eq!(Notify::ALL.len(), 17);
        assert_eq!(Notify::FileOpened.code(), 1004);
        assert_eq!(Notify::FileBeforeOpen.code(), 1006);
        assert_eq!(Notify::from_code(1000), None, "NPPN_FIRST is not an event");
        assert_eq!(Notify::from_code(9999), None);
    }

    /// The smallest module that can be told about an event: `npp_run`, which a
    /// plugin cannot do without, and `npp_be_notified`.
    fn notified() -> Vec<u8> {
        // One type, `(i32) -> ()`: `npp_run` takes the command's index and
        // `npp_be_notified` takes the event's code.
        let types = vec_of(&[vec![0x60, 1, 0x7F, 0]]);
        let function_section = vec_of(&[leb(0), leb(0)]);
        let code_section = vec_of(&[vec![2, 0, 0x0B], vec![2, 0, 0x0B]]);
        let export_section = vec_of(
            &[(EXPORT_RUN, 0u32), (EXPORT_NOTIFY, 1)]
                .iter()
                .map(|(name, index)| {
                    let mut out = leb(name.len() as u32);
                    out.extend_from_slice(name.as_bytes());
                    out.push(0x00);
                    out.extend(leb(*index));
                    out
                })
                .collect::<Vec<_>>(),
        );
        let mut bytes = b"\0asm".to_vec();
        bytes.extend_from_slice(&[1, 0, 0, 0]);
        bytes.extend(section(1, types));
        bytes.extend(section(3, function_section));
        bytes.extend(section(5, vec_of(&[vec![0x00, 1]])));
        bytes.extend(section(7, export_section));
        bytes.extend(section(10, code_section));
        bytes
    }

    #[test]
    fn a_notification_reaches_a_plugin_that_asked_for_one() {
        let mut plugin =
            Plugin::load(&notified(), "quiet", Box::new(NullHost::default())).unwrap();
        assert_eq!(plugin.notify(Notify::Ready), Ok(true));
        assert_eq!(plugin.notify(Notify::Shutdown), Ok(true));
    }

    #[test]
    fn a_plugin_without_a_handler_is_not_an_error() {
        let bytes = build("Quiet", &["One"], true);
        let mut plugin = Plugin::load(&bytes, "quiet", Box::new(NullHost::default())).unwrap();
        assert_eq!(plugin.notify(Notify::FileSaved), Ok(false));
    }

    /// A module whose lexer is three exports and no cleverness: the line arrives
    /// at 16, one style byte -- the line's first byte -- comes back at 32, and
    /// the answer is how many styles were written. Its `npp_lex` reads the
    /// buffer the host wrote, so a test that sees `a` come back knows the text
    /// made the trip.
    fn lexing() -> Vec<u8> {
        const IN: u32 = 16;
        const OUT: u32 = 32;
        // type 0: () -> i32; type 1: (i32, i32) -> i32; type 2: (i32) -> ()
        let types = vec_of(&[
            vec![0x60, 0, 1, 0x7F],
            vec![0x60, 2, 0x7F, 0x7F, 1, 0x7F],
            vec![0x60, 1, 0x7F, 0],
        ]);
        let const_body = |value: u32| {
            let mut out = vec![0x41];
            out.extend(leb(value));
            out.push(0x0B);
            out
        };
        // i32.const OUT, i32.load8_u(ptr), i32.store8, i32.const 1
        let mut lex_body = const_body(OUT);
        lex_body.pop();
        lex_body.extend_from_slice(&[0x20, 0x00, 0x2D, 0x00, 0x00, 0x3A, 0x00, 0x00]);
        lex_body.extend_from_slice(&[0x41, 0x01, 0x0B]);

        let funcs = [
            (0u32, vec![0x41, 0x00, 0x0B]),
            (2, vec![0x0B]),
            (0, const_body(IN)),
            (0, const_body(OUT)),
            (1, lex_body),
        ];
        let function_section = vec_of(&funcs.iter().map(|(ty, _)| leb(*ty)).collect::<Vec<_>>());
        let code_section = vec_of(
            &funcs
                .iter()
                .map(|(_, body)| {
                    let mut decl = vec![0u8];
                    decl.extend_from_slice(body);
                    let mut out = leb(decl.len() as u32);
                    out.extend(decl);
                    out
                })
                .collect::<Vec<_>>(),
        );
        let export_section = vec_of(
            &[
                (EXPORT_NAME, 0u32),
                (EXPORT_RUN, 1),
                (EXPORT_LEX_IN, 2),
                (EXPORT_LEX_OUT, 3),
                (EXPORT_LEX, 4),
            ]
            .iter()
            .map(|(name, index)| {
                let mut out = leb(name.len() as u32);
                out.extend_from_slice(name.as_bytes());
                out.push(0x00);
                out.extend(leb(*index));
                out
            })
            .collect::<Vec<_>>(),
        );
        let mut data = b"Lex\0".to_vec();
        data.resize(48, 0);
        let mut data_body = leb(1);
        data_body.extend_from_slice(&[0x00, 0x41, 0x00, 0x0B]);
        data_body.extend(leb(data.len() as u32));
        data_body.extend_from_slice(&data);

        let mut bytes = b"\0asm".to_vec();
        bytes.extend_from_slice(&[1, 0, 0, 0]);
        bytes.extend(section(1, types));
        bytes.extend(section(3, function_section));
        bytes.extend(section(5, vec_of(&[vec![0x00, 1]])));
        bytes.extend(section(7, export_section));
        bytes.extend(section(10, code_section));
        bytes.extend(section(11, data_body));
        bytes
    }

    #[test]
    fn a_lexer_plugin_is_handed_the_line_and_answers_one_style_per_one() {
        let mut plugin = Plugin::load(&lexing(), "lex", Box::new(NullHost::default())).unwrap();
        assert!(plugin.has_lexer());
        // The plugin's `npp_lex` writes the line's first byte as its style, so
        // `a` coming back is the text having arrived at the address it named.
        assert_eq!(plugin.lex("abc"), Some(vec![b'a']));
    }

    #[test]
    fn a_plugin_without_a_lexer_is_not_asked_to_lex() {
        let bytes = build("Plain", &["One"], true);
        let mut plugin = Plugin::load(&bytes, "plain", Box::new(NullHost::default())).unwrap();
        assert!(!plugin.has_lexer());
        assert_eq!(plugin.lex("abc"), None);
    }

    #[test]
    fn a_line_its_own_buffer_cannot_hold_is_refused() {
        // The lexer's input is at 16 and the instance has one page, so a line
        // that would run past the end of memory is refused rather than handed
        // over with a length the buffer does not have.
        let mut plugin = Plugin::load(&lexing(), "lex", Box::new(NullHost::default())).unwrap();
        let long = "x".repeat(65536);
        assert_eq!(plugin.lex(&long), None);
    }
}
