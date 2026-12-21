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

//! Loading WebAssembly plugins and running their commands.
//!
//! The interpreter lives in [`crate::wasm`]; this module is the bridge between
//! it and a document. Two things happen here. First, a plugin is given a
//! [`Bridge`] -- a scratch copy of the document, the caret, and a log -- rather
//! than the document itself, so a command that traps halfway through leaves the
//! text untouched. Second, the bridge is read back afterwards and the change
//! applied in one step, which is what makes a plugin's edit a single undo entry
//! instead of a hundred.
//!
//! Plugins are discovered in `plugins/` under the configuration directory, one
//! `.wasm` file each. A file that fails to load is recorded rather than skipped
//! silently: a plugin whose commands never run is a bug report waiting to
//! happen, and the log says which file and why.
//!
//! Loading is not a startup step. [`Plugins::enable`] and [`Plugins::disable`]
//! switch one plugin on or off, and the directory is the list of what is
//! installed while the editor's idea of what is *running* is a second, narrower
//! list that a user can edit without restarting.
//!
//! This module is in `nn-core` rather than beside the window because there is
//! no window in it: `npp` runs a command against the document being edited and
//! `npp-mcp` runs the same command against text a client handed it. One
//! implementation behind both is what stops a plugin from behaving one way in
//! the editor and another over the protocol.
//!
//! # What outlives a command
//!
//! A bridge is reset before every command, and most of it is scratch. Four
//! parts are not, because they belong to the plugin rather than to the command
//! the reader ran:
//!
//! * **Panels** -- a window the plugin put up, which the next command fills in.
//!   A closed one keeps its slot so the handles of the ones after it do not
//!   move.
//! * **Markers and indicators** -- a mark in the margin or a coloured range,
//!   which stays until the plugin that made it takes it away.
//! * **The lexer state** -- what the last line left open, which the next line
//!   continues from. The editor holds it because the interpreter refuses the
//!   globals a plugin would need to.
//! * **The ticks on its own rows** -- which of its commands are on, kept on the
//!   entry so a plugin switched off and on again comes back the way it was.
//!
//! Everything else a plugin can reach -- the other documents, the configuration
//! folder, the menu commands it may ask for -- is the [`World`]: one value
//! shared by every host, because the session is the editor's and not a
//! plugin's.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::document::Style;
use crate::lexer::{style, LexState, Lexer};
use crate::wasm::abi;
use crate::wasm::abi::Notify;
use crate::wasm::{Error, Host, Plugin, Value};

/// What a plugin is given to work on: the document, and where the user is in it.
///
/// Every offset here is a byte offset, because that is the unit the host
/// functions speak. The app holds character offsets and converts, which is why
/// this type exists rather than a handful of arguments: the conversion has to
/// happen in one place, or the first non-ASCII document teaches it to everyone
/// separately.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub text: &'a str,
    /// The caret's byte offset.
    pub caret: usize,
    /// The primary selection's byte offsets, lower first. Equal for a caret with
    /// nothing selected.
    pub selection: (usize, usize),
    pub read_only: bool,
}

/// The scratch state a plugin is given for one command.
///
/// The text is a copy. A plugin that runs off the end of it, or traps, or
/// loops until the fuel runs out, has changed nothing the editor can see --
/// the copy is dropped and the document is left as it was.
#[derive(Debug, Default, Clone)]
pub struct Bridge {
    pub text: String,
    /// Where each line of `text` starts, built the second time a plugin asks
    /// about a line and thrown away when the text changes.
    ///
    /// `line_start` walks the text from the beginning, so a plugin reading every
    /// line's text was O(lines x bytes) -- a per-line loop over a fifteen
    /// megabyte file walked fifteen megabytes fifteen million times. The index
    /// is one pass, and it waits for the second question because the first is
    /// often about line 0, which costs nothing to answer without it.
    lines: Option<Vec<usize>>,
    /// How many line questions have been asked since the text last changed.
    line_asks: usize,
    pub caret: usize,
    pub selection: (usize, usize),
    pub read_only: bool,
    /// Lines the plugin asked to be logged, in order.
    pub log: Vec<String>,
    /// The text the plugin put in the status bar's own field.
    ///
    /// One slot rather than a numbered set of fields: the two bars have one
    /// place a plugin can write to, and the last call wins. `None` means the
    /// plugin wrote nothing, and an empty string is how it gives the field back,
    /// so the shell can tell "leave it alone" from "clear it".
    pub status: Option<String>,
    /// Messages the plugin asked to have handed to other plugins.
    ///
    /// Queued rather than delivered on the spot: a plugin is in the middle of
    /// a command, and re-entering an instance would leave two commands' edits
    /// in one bridge. The caller drains this once the command has returned.
    pub outbox: Vec<(String, String)>,
    /// The message being delivered to this plugin, when it is handling one.
    pub incoming: Option<Message>,
    /// The notification being delivered to this plugin, when it is handling
    /// one. The code is the export's argument; this is what lets the host say
    /// which event a plugin is in the middle of, and what a test reads back.
    pub notification: Option<Notify>,
    /// What the previous line left the lexer in, as [`LexState`]'s byte.
    ///
    /// Held here because the interpreter refuses the globals a plugin would
    /// need to keep it: a lexer plugin is handed the state to continue from and
    /// hands back the state it ended in, one line at a time.
    pub lex_state: u8,
    /// The panels the plugin has open.
    ///
    /// Kept across commands, unlike the log: a panel is a window the plugin
    /// put up, and the next command fills it in rather than starting over. A
    /// closed panel keeps its slot so the handles of the ones after it do not
    /// move, which is why [`Plugins::panels`] filters on `open`.
    pub panels: Vec<PluginPanel>,
    /// The marks the plugin put in the margin, and the ranges it colours.
    ///
    /// Kept across commands for the same reason the panels are: a mark stays
    /// until the plugin that made it takes it away.
    pub markers: Vec<Marker>,
    pub indicators: Vec<Indicator>,
    /// Menu commands the plugin asked the editor to run.
    ///
    /// Queued, like the outbox: the shell runs them once the command has
    /// returned, because a menu command is the editor acting on a document a
    /// plugin may still be in the middle of.
    pub menu: Vec<String>,
    /// Whether the plugin replaced or inserted text.
    pub changed: bool,
    /// Whether the plugin moved the caret.
    pub caret_moved: bool,
    /// Whether the plugin moved the selection.
    pub selection_moved: bool,
}

impl Bridge {
    /// A bridge over the document in `context`.
    pub fn new(context: &Context) -> Bridge {
        let caret = floor_boundary(context.text, context.caret);
        let (start, end) = context.selection;
        Bridge {
            text: context.text.to_owned(),
            caret,
            selection: (
                floor_boundary(context.text, start),
                floor_boundary(context.text, end),
            ),
            read_only: context.read_only,
            ..Bridge::default()
        }
    }

    /// Resets the bridge for the next command, keeping what outlives one.
    ///
    /// The log, the status field, the outbox and the notification belong to the
    /// command that produced them and go; the panels, the marks and the ranges
    /// belong to the plugin and stay, because a command is not the end of a
    /// panel the plugin opened two commands ago.
    /// Where the lines of the bridge's text start, as a slice.
    ///
    /// Built on the second question and kept until the text changes: the first
    /// question is answered by the walk it has always been answered by, so a
    /// plugin that asks about one line pays what it paid before.
    fn line_offsets(&mut self) -> &[usize] {
        if self.lines.is_none() && self.line_asks >= 2 {
            let mut starts = Vec::with_capacity(64);
            starts.push(0);
            for (at, byte) in self.text.bytes().enumerate() {
                if byte == b'\n' {
                    starts.push(at + 1);
                }
            }
            self.lines = Some(starts);
        }
        self.line_asks += 1;
        match &self.lines {
            Some(starts) => starts,
            None => std::slice::from_ref(&0),
        }
    }

    /// Forgets the index, because the text it indexes has changed.
    fn text_changed(&mut self) {
        self.lines = None;
        self.line_asks = 0;
    }

    /// How many lines the bridge's text has.
    fn line_count(&mut self) -> usize {
        self.line_offsets();
        match &self.lines {
            Some(starts) => starts.len(),
            None => line_count(&self.text),
        }
    }

    /// The byte offset of the first byte of line `line`, clamped to the last.
    fn line_start(&mut self, line: usize) -> usize {
        self.line_offsets();
        match &self.lines {
            Some(starts) => starts.get(line).copied().unwrap_or(self.text.len()),
            None => line_start(&self.text, line),
        }
    }

    /// The byte length of line `line`, without its terminator.
    fn line_len(&mut self, line: usize) -> usize {
        let start = self.line_start(line);
        let rest = &self.text[start..];
        let end = rest.find('\n').unwrap_or(rest.len());
        rest[..end].trim_end_matches('\r').len()
    }

    /// Which line byte offset `pos` falls on.
    fn line_of_pos(&mut self, pos: usize) -> usize {
        self.line_offsets();
        match &self.lines {
            Some(starts) => starts.partition_point(|&start| start <= pos).saturating_sub(1),
            None => line_of_pos(&self.text, pos),
        }
    }

    pub fn fresh(&mut self, context: &Context) {
        let mut next = Bridge::new(context);
        next.panels = std::mem::take(&mut self.panels);
        next.markers = std::mem::take(&mut self.markers);
        next.indicators = std::mem::take(&mut self.indicators);
        *self = next;
    }
}

/// One message on its way between two plugins, or from the command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    /// The plugin that sent it, and empty for `-pluginMessage=`, which comes
    /// from the user rather than from a plugin.
    pub from: String,
    /// What was said.
    pub payload: String,
}

/// One panel a plugin has asked the host to show.
///
/// A title, some text, and whether it is still up. There is no way here to say
/// where it should stand, and that is deliberate: a dock's placement is the
/// reader's, and this crate has no dock in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginPanel {
    /// What the panel is called, as the plugin spelled it.
    pub title: String,
    /// What it shows. Plain text: this ABI has no markup, because a text editor
    /// that let a plugin draw arbitrary widgets would be a browser.
    pub text: String,
    /// Whether it is still up. A panel that is down keeps its slot, so closing
    /// one does not move the handles of the ones after it.
    pub open: bool,
}

/// One mark a plugin put in the margin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker {
    /// The line it is on, counted in lines.
    pub line: usize,
    /// Which mark, so a plugin that draws two kinds can tell them apart. The
    /// host decides what colour that is; this crate does not draw.
    pub kind: u8,
}

/// One range a plugin asked to have coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Indicator {
    /// The first byte, and how many bytes run on from it.
    pub start: usize,
    pub len: usize,
    /// The plugin's own number for the kind of range -- a warning, a spelling
    /// mistake -- so the host has something to pick a colour from.
    pub id: u8,
}

/// One document the session has open, as a plugin sees it.
///
/// A copy, like the document in front: a plugin reading another tab must not be
/// able to write to it, and a copy is the only way to promise that without
/// making the reader's text depend on a plugin behaving.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenDoc {
    /// The path it was read from, and empty for a document that was never
    /// saved.
    pub path: String,
    pub text: String,
}

/// What a plugin may reach besides the document in front.
///
/// One value, shared by every host: the session is a property of the editor
/// rather than of one plugin, so it is set once and read by whichever plugin is
/// running. The shell is what fills it, because only the shell knows what tabs
/// are open.
#[derive(Debug, Default)]
pub struct World {
    /// Every document, in tab order.
    pub documents: Vec<OpenDoc>,
    /// The folder a plugin may keep its own files in.
    pub config: Option<PathBuf>,
    /// The editor's own commands, by the name the menu shows them under. A
    /// plugin may ask for one of these and nothing else.
    pub menu: Vec<String>,
}

/// The most panels one plugin may have open.
///
/// A cap rather than none, for the same reason the message queue has one: a
/// plugin that opens a panel per item of a list has misunderstood the
/// interface, and the host should say no before the dock has to draw it.
pub const MAX_PANELS: usize = 8;

/// The most marks and ranges one plugin may keep at once.
pub const MAX_MARKS: usize = 256;

/// The highest indicator number and marker kind a plugin may name.
///
/// Notepad++'s own table stops at 31, and a host that had to invent a colour for
/// number 400 would be inventing one for nothing.
pub const MAX_INDICATOR: i32 = 31;

/// The most menu commands one command may queue.
///
/// A plugin that asks for one menu command means it; one that asks for a
/// hundred is looping, and the shell has one document to run them against.
pub const MAX_COMMANDS: usize = 16;

/// The host functions, implemented over a [`Bridge`].
///
/// The bridge is shared rather than owned because the plugin owns its host: the
/// instance is built with a boxed `dyn Host`, so the only way for the caller to
/// see what the plugin did is to hold the other end of a shared cell.
pub struct DocumentHost {
    bridge: Rc<RefCell<Bridge>>,
    /// The names of the plugins that are installed, so `send` can answer the
    /// question `NPPM_MSGTOPLUGIN` answers. Empty for a host built for a scan or
    /// a test, where nothing is installed and every message is refused.
    peers: Rc<Vec<String>>,
    /// The documents, the configuration folder and the menu the shell has
    /// filled in. Empty for a scan, where a plugin has nothing to reach.
    world: Rc<RefCell<World>>,
    /// One flag per command of this plugin: the tick on its own rows. Shared
    /// with the entry the manager draws from, so a plugin that ticks a row is
    /// a row the manager shows ticked.
    checked: Rc<RefCell<Vec<bool>>>,
}

impl DocumentHost {
    pub fn new(bridge: Rc<RefCell<Bridge>>) -> DocumentHost {
        DocumentHost {
            bridge,
            peers: Rc::new(Vec::new()),
            world: Rc::new(RefCell::new(World::default())),
            checked: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// A host that knows what is installed, so a plugin can be told whether the
    /// plugin it is naming exists before it relies on it.
    pub fn with_peers(bridge: Rc<RefCell<Bridge>>, peers: Rc<Vec<String>>) -> DocumentHost {
        DocumentHost {
            peers,
            ..DocumentHost::new(bridge)
        }
    }

    /// The host a running plugin is given: everything it can reach, including
    /// the parts `new` and `with_peers` leave empty.
    pub fn hosting(
        bridge: Rc<RefCell<Bridge>>,
        peers: Rc<Vec<String>>,
        world: Rc<RefCell<World>>,
        checked: Rc<RefCell<Vec<bool>>>,
    ) -> DocumentHost {
        DocumentHost {
            bridge,
            peers,
            world,
            checked,
        }
    }
}

/// Reads `len` bytes at `ptr`, or reports that they are not there.
fn slice(memory: &[u8], ptr: u32, len: u32) -> Result<&[u8], Error> {
    let start = ptr as usize;
    let end = start.checked_add(len as usize).ok_or(Error::OutOfBounds)?;
    memory.get(start..end).ok_or(Error::OutOfBounds)
}

/// The largest offset a plugin may name. A `usize` on a 32-bit build would
/// wrap; clamping here keeps the arithmetic honest on both.
fn offset(value: i32) -> usize {
    value.max(0) as usize
}

impl Host for DocumentHost {
    fn call(
        &mut self,
        name: &str,
        args: &[Value],
        memory: &mut [u8],
    ) -> Result<Option<Value>, Error> {
        let mut bridge = self.bridge.borrow_mut();
        let arg = |n: usize| -> Result<i32, Error> {
            args.get(n)
                .copied()
                .and_then(Value::as_i32)
                .ok_or_else(|| Error::Host(format!("`{name}` is missing argument {n}")))
        };
        match name {
            abi::LOG => {
                let bytes = slice(memory, arg(0)? as u32, arg(1)? as u32)?;
                let line = String::from_utf8_lossy(bytes).into_owned();
                bridge.log.push(line);
                Ok(None)
            }
            // The status bar's field, which the reader sees without opening
            // anything. The empty string is kept rather than turned into `None`
            // here: "give the field back" and "never wrote one" are different
            // promises, and only the shell knows which slot to clear.
            abi::STATUS => {
                let bytes = slice(memory, arg(0)? as u32, arg(1)? as u32)?;
                bridge.status = Some(String::from_utf8_lossy(bytes).into_owned());
                Ok(None)
            }
            // One plugin handing a string to another. The answer is
            // Notepad++'s: whether a plugin by that name is installed, so the
            // sender knows whether anyone is listening. Delivery itself happens
            // after the command, which is why a name that exists but is
            // switched off drops the message rather than the call failing here.
            abi::SEND => {
                let target = slice(memory, arg(0)? as u32, arg(1)? as u32)?;
                let target = String::from_utf8_lossy(target).into_owned();
                let payload = slice(memory, arg(2)? as u32, arg(3)? as u32)?;
                let payload = String::from_utf8_lossy(payload).into_owned();
                if !self.peers.contains(&target) {
                    return Ok(Some(Value::I32(1)));
                }
                bridge.outbox.push((target, payload));
                Ok(Some(Value::I32(0)))
            }
            abi::MSG_LEN => Ok(Some(Value::I32(
                bridge.incoming.as_ref().map_or(0, |message| {
                    message.payload.len() as i32
                }),
            ))),
            abi::MSG_READ => {
                let from = offset(arg(0)?);
                let ptr = arg(1)? as u32;
                let len = arg(2)? as u32;
                let payload = bridge
                    .incoming
                    .as_ref()
                    .map_or("", |message| message.payload.as_str());
                Ok(Some(Value::I32(
                    copy_out(memory, payload, from, ptr, len) as i32,
                )))
            }
            abi::MSG_FROM => {
                let ptr = arg(0)? as u32;
                let sender = bridge
                    .incoming
                    .as_ref()
                    .map_or("", |message| message.from.as_str());
                Ok(Some(Value::I32(
                    abi::write_bytes(memory, ptr, sender.as_bytes()) as i32,
                )))
            }
            abi::TEXT_LEN => Ok(Some(Value::I32(bridge.text.len() as i32))),
            abi::TEXT_READ => {
                let from = offset(arg(0)?);
                let ptr = arg(1)? as u32;
                let len = arg(2)? as u32;
                Ok(Some(Value::I32(
                    copy_out(memory, &bridge.text, from, ptr, len) as i32,
                )))
            }
            abi::TEXT_REPLACE => {
                if bridge.read_only {
                    return Ok(Some(Value::I32(1)));
                }
                let bytes = slice(memory, arg(0)? as u32, arg(1)? as u32)?;
                match std::str::from_utf8(bytes) {
                    Ok(text) => {
                        bridge.text = text.to_owned();
                        bridge.changed = true;
                        bridge.text_changed();
                        Ok(Some(Value::I32(0)))
                    }
                    Err(_) => Ok(Some(Value::I32(2))),
                }
            }
            abi::TEXT_INSERT => {
                if bridge.read_only {
                    return Ok(Some(Value::I32(1)));
                }
                let at = floor_boundary(&bridge.text, offset(arg(0)?));
                let bytes = slice(memory, arg(1)? as u32, arg(2)? as u32)?;
                match std::str::from_utf8(bytes) {
                    Ok(text) => {
                        bridge.text.insert_str(at, text);
                        bridge.changed = true;
                        bridge.text_changed();
                        Ok(Some(Value::I32(0)))
                    }
                    Err(_) => Ok(Some(Value::I32(2))),
                }
            }
            abi::TEXT_REPLACE_RANGE => {
                if bridge.read_only {
                    return Ok(Some(Value::I32(1)));
                }
                let from = offset(arg(0)?);
                let remove = offset(arg(1)?);
                let bytes = slice(memory, arg(2)? as u32, arg(3)? as u32)?;
                let Ok(text) = std::str::from_utf8(bytes) else {
                    return Ok(Some(Value::I32(2)));
                };
                // Both ends are snapped to character boundaries and clamped to
                // the document, so a range that names the middle of a character
                // widens to cover it rather than panicking on `String::replace
                // _range`.
                let start = floor_boundary(&bridge.text, from);
                let mut end = floor_boundary(&bridge.text, from.saturating_add(remove));
                end = end.max(start);
                bridge.text.replace_range(start..end, text);
                bridge.changed = true;
                bridge.text_changed();
                Ok(Some(Value::I32(0)))
            }
            // The answers come off an index of line starts rather than off a
            // walk of the text: `line_start` counted newlines from the beginning
            // on every question, so a plugin reading every line's text was
            // O(lines x bytes).
            abi::LINE_COUNT => {
                let count = bridge.line_count();
                Ok(Some(Value::I32(count as i32)))
            }
            abi::LINE_START => {
                let line = offset(arg(0)?);
                let at = bridge.line_start(line);
                Ok(Some(Value::I32(at as i32)))
            }
            abi::LINE_LEN => {
                let line = offset(arg(0)?);
                let len = bridge.line_len(line);
                Ok(Some(Value::I32(len as i32)))
            }
            abi::LINE_OF_POS => {
                let pos = offset(arg(0)?);
                let line = bridge.line_of_pos(pos);
                Ok(Some(Value::I32(line as i32)))
            }
            abi::SEL_START => Ok(Some(Value::I32(bridge.selection.0 as i32))),
            abi::SEL_END => Ok(Some(Value::I32(bridge.selection.1 as i32))),
            abi::SET_SEL => {
                let start = floor_boundary(&bridge.text, offset(arg(0)?));
                let end = floor_boundary(&bridge.text, offset(arg(1)?));
                bridge.selection = (start.min(end), start.max(end));
                bridge.selection_moved = true;
                Ok(None)
            }
            abi::CARET => Ok(Some(Value::I32(bridge.caret as i32))),
            abi::SET_CARET => {
                bridge.caret = floor_boundary(&bridge.text, offset(arg(0)?));
                bridge.caret_moved = true;
                Ok(None)
            }
            // A panel is a window the plugin puts up and fills in over as many
            // commands as it likes, so it lives on the bridge's kept half
            // rather than its per-command half. A full list answers -1 rather
            // than growing: the dock has a fixed number of places, and a plugin
            // that opened a panel per item would find that out the hard way.
            abi::PANEL_ADD => {
                let title = slice(memory, arg(0)? as u32, arg(1)? as u32)?;
                let title = String::from_utf8_lossy(title).into_owned();
                let slot = match bridge.panels.iter().position(|panel| !panel.open) {
                    Some(slot) => slot,
                    None if bridge.panels.len() < MAX_PANELS => {
                        bridge.panels.push(PluginPanel::default());
                        bridge.panels.len() - 1
                    }
                    None => return Ok(Some(Value::I32(-1))),
                };
                bridge.panels[slot] = PluginPanel {
                    title,
                    text: String::new(),
                    open: true,
                };
                Ok(Some(Value::I32(slot as i32)))
            }
            abi::PANEL_TEXT | abi::PANEL_TITLE => {
                let handle = offset(arg(0)?);
                let bytes = slice(memory, arg(1)? as u32, arg(2)? as u32)?;
                let text = String::from_utf8_lossy(bytes).into_owned();
                match bridge.panels.get_mut(handle) {
                    Some(panel) if panel.open => {
                        if name == abi::PANEL_TEXT {
                            panel.text = text;
                        } else {
                            panel.title = text;
                        }
                        Ok(Some(Value::I32(0)))
                    }
                    // A handle that is not there, or is a panel the plugin has
                    // already taken down, is the plugin's mistake and not the
                    // host's: it says so and carries on.
                    _ => Ok(Some(Value::I32(1))),
                }
            }
            abi::PANEL_CLOSE => {
                let handle = offset(arg(0)?);
                match bridge.panels.get_mut(handle) {
                    Some(panel) if panel.open => {
                        panel.open = false;
                        Ok(Some(Value::I32(0)))
                    }
                    _ => Ok(Some(Value::I32(1))),
                }
            }
            abi::LEX_STATE => Ok(Some(Value::I32(bridge.lex_state as i32))),
            abi::SET_LEX_STATE => {
                bridge.lex_state = arg(0)?.clamp(0, 255) as u8;
                Ok(None)
            }
            // Another document is read, never written. There is no
            // `doc_text_replace` because a plugin's edit belongs in the command
            // the reader ran, with an undo entry and a caret; a tab quietly
            // changed behind them has neither.
            abi::DOC_COUNT => Ok(Some(Value::I32(self.world.borrow().documents.len() as i32))),
            abi::DOC_PATH | abi::CONFIG_DIR => {
                let ptr = arg(if name == abi::DOC_PATH { 1 } else { 0 })? as u32;
                let len = arg(if name == abi::DOC_PATH { 2 } else { 1 })? as u32;
                let world = self.world.borrow();
                let text = if name == abi::DOC_PATH {
                    world
                        .documents
                        .get(offset(arg(0)?))
                        .map_or("", |doc| doc.path.as_str())
                } else {
                    world
                        .config
                        .as_ref()
                        .map_or("", |dir| dir.to_str().unwrap_or(""))
                };
                let bytes = &text.as_bytes()[..text.len().min(len as usize)];
                Ok(Some(Value::I32(
                    abi::write_bytes(memory, ptr, bytes) as i32
                )))
            }
            abi::DOC_TEXT_LEN => {
                let world = self.world.borrow();
                let len = world
                    .documents
                    .get(offset(arg(0)?))
                    .map_or(-1, |doc| doc.text.len() as i32);
                Ok(Some(Value::I32(len)))
            }
            abi::DOC_TEXT_READ => {
                let index = offset(arg(0)?);
                let from = offset(arg(1)?);
                let ptr = arg(2)? as u32;
                let len = arg(3)? as u32;
                let world = self.world.borrow();
                let text = world
                    .documents
                    .get(index)
                    .map_or("", |doc| doc.text.as_str());
                Ok(Some(Value::I32(
                    copy_out(memory, text, from, ptr, len) as i32
                )))
            }
            // A range or a mark is the plugin's own: nothing else takes it
            // away, and both are kept across commands, because a lint mark on
            // line 12 does not go away when the plugin runs another command.
            abi::INDICATOR_ADD => {
                let id = arg(2)?;
                if !(0..=MAX_INDICATOR).contains(&id) {
                    return Ok(Some(Value::I32(1)));
                }
                let start = floor_boundary(&bridge.text, offset(arg(0)?));
                let end = floor_boundary(&bridge.text, start.saturating_add(offset(arg(1)?)));
                if start >= end || bridge.indicators.len() >= MAX_MARKS {
                    return Ok(Some(Value::I32(1)));
                }
                // The same range twice is the same range: a plugin that lints
                // the document again should not make the shell draw the same
                // colour twice.
                if bridge
                    .indicators
                    .iter()
                    .any(|one| one.start == start && one.len == end - start && one.id as i32 == id)
                {
                    return Ok(Some(Value::I32(0)));
                }
                bridge.indicators.push(Indicator {
                    start,
                    len: end - start,
                    id: id as u8,
                });
                Ok(Some(Value::I32(0)))
            }
            abi::INDICATOR_CLEAR => {
                let id = arg(2)?;
                let start = offset(arg(0)?);
                let end = start.saturating_add(offset(arg(1)?));
                let before = bridge.indicators.len();
                // Overlap rather than an exact match: a range is cleared as the
                // plugin knows it, and the text under it has usually moved by
                // the time it asks.
                bridge.indicators.retain(|one| {
                    one.id as i32 != id || one.start >= end || one.start + one.len <= start
                });
                Ok(Some(Value::I32(
                    (before - bridge.indicators.len()) as i32
                )))
            }
            abi::MARKER_ADD => {
                let line = offset(arg(0)?);
                let kind = arg(1)?;
                if !(0..=MAX_INDICATOR).contains(&kind)
                    || line >= line_count(&bridge.text)
                    || bridge.markers.len() >= MAX_MARKS
                {
                    return Ok(Some(Value::I32(1)));
                }
                let kind = kind as u8;
                if bridge
                    .markers
                    .iter()
                    .any(|one| one.line == line && one.kind == kind)
                {
                    return Ok(Some(Value::I32(0)));
                }
                bridge.markers.push(Marker { line, kind });
                Ok(Some(Value::I32(0)))
            }
            abi::MARKER_CLEAR => {
                let line = offset(arg(0)?);
                let kind = arg(1)?;
                let before = bridge.markers.len();
                bridge
                    .markers
                    .retain(|one| !(one.line == line && one.kind as i32 == kind));
                Ok(Some(Value::I32(
                    (before - bridge.markers.len()) as i32
                )))
            }
            // A menu command is the editor's own, by the name the menu shows.
            // Answered now and run afterwards, so a plugin that asks for one
            // knows it was accepted before the document moves under it.
            abi::MENU_COMMAND => {
                let bytes = slice(memory, arg(0)? as u32, arg(1)? as u32)?;
                let command = String::from_utf8_lossy(bytes).into_owned();
                if !self.world.borrow().menu.contains(&command) {
                    return Ok(Some(Value::I32(1)));
                }
                if bridge.menu.len() >= MAX_COMMANDS {
                    return Ok(Some(Value::I32(2)));
                }
                bridge.menu.push(command);
                Ok(Some(Value::I32(0)))
            }
            abi::CHECK => {
                let command = offset(arg(0)?);
                let on = arg(1)? != 0;
                let mut checked = self.checked.borrow_mut();
                match checked.get_mut(command) {
                    Some(slot) => {
                        *slot = on;
                        Ok(Some(Value::I32(0)))
                    }
                    None => Ok(Some(Value::I32(1))),
                }
            }
            abi::CHECKED => {
                let command = offset(arg(0)?);
                let answer = match self.checked.borrow().get(command) {
                    Some(true) => 1,
                    Some(false) => 0,
                    None => -1,
                };
                Ok(Some(Value::I32(answer)))
            }
            other => Err(Error::Host(format!("unknown host function `{other}`"))),
        }
    }
}

/// Copies `len` bytes of `text`, from byte `from`, into a plugin's memory.
///
/// The document and a message are both UTF-8, and the plugin asked for a byte
/// range, so a range that starts mid-character is widened back to the character
/// boundary rather than handing over a broken sequence.
fn copy_out(memory: &mut [u8], text: &str, from: usize, ptr: u32, len: u32) -> usize {
    // An offset past the end is the plugin asking about bytes that are not
    // there, which is no bytes: clamping it here is what keeps the widening
    // below from naming a slice past the end of the string.
    let from = from.min(text.len());
    let available = text.len() - from;
    let n = available.min(len as usize);
    let start = floor_boundary(text, from);
    let bytes = text.as_bytes();
    abi::write_bytes(memory, ptr, &bytes[start..from + n])
}

/// How many lines `text` has.
///
/// The count a reader would make: the number of terminators plus one, so that a
/// document ending in a newline has a final empty line and an empty document has
/// one line rather than none. This is the editor's own answer -- `len_lines` on
/// the rope -- which is why it is computed here rather than left to the plugin
/// to derive from offsets.
fn line_count(text: &str) -> usize {
    text.bytes().filter(|&b| b == b'\n').count() + 1
}

/// The byte offset of the first byte of line `line`, clamped to the last line.
fn line_start(text: &str, line: usize) -> usize {
    let mut start = 0;
    for _ in 0..line {
        match text[start..].find('\n') {
            Some(at) => start += at + 1,
            None => return text.len(),
        }
    }
    start
}

/// Which line byte offset `pos` falls on.
fn line_of_pos(text: &str, pos: usize) -> usize {
    let pos = pos.min(text.len());
    text.as_bytes()[..pos].iter().filter(|&&b| b == b'\n').count()
}

/// The largest character boundary at or below `at`.
fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// What a command did.
///
/// Offsets are bytes, as everywhere on the plugin side of the boundary; the
/// caller converts back. A command that sets both a selection and a caret has
/// said two things that cannot both be true -- a selection's end *is* the caret
/// -- so the selection wins and the caret is ignored.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    /// The new document text, if the plugin changed it.
    pub text: Option<String>,
    /// The new caret byte offset, if the plugin moved it.
    pub caret: Option<usize>,
    /// The new selection, if the plugin changed it.
    pub selection: Option<(usize, usize)>,
    /// Whatever the plugin logged.
    pub log: Vec<String>,
    /// The text the plugin left in the status bar's field, if it wrote one.
    pub status: Option<String>,
    /// The panels the plugin has up after the command, in handle order.
    ///
    /// The open ones only: a panel the plugin took down is gone from the list
    /// the shell draws, though its slot is still held so the plugin's own
    /// handles do not move.
    pub panels: Vec<PluginPanel>,
    /// The marks it put in the margin, and the ranges it colours.
    pub markers: Vec<Marker>,
    pub indicators: Vec<Indicator>,
    /// The menu commands it asked the editor to run, in order.
    ///
    /// Run after the command returns, the way the outbox is delivered: the
    /// shell is what knows how to run one, and it must not run one while the
    /// plugin is still working on the document.
    pub menu: Vec<String>,
}

/// A running plugin: the module, and the cell its host writes into.
struct Loaded {
    plugin: Plugin,
    bridge: Rc<RefCell<Bridge>>,
}

/// One plugin found in the folder, and whether it is running.
///
/// A file in the directory is *installed*; the module is *running* only when the
/// user enabled it, which is why the name has to be remembered separately from
/// the module. Reading the name is the one thing that costs an instantiation at
/// scan time, and the module is dropped immediately afterwards: an installation
/// of twenty plugins holds twenty names and nothing else until one is enabled.
struct Entry {
    /// What the module calls itself, read once when the folder was scanned.
    name: String,
    path: PathBuf,
    /// The commands the module offered at scan time, so something useful can be
    /// said about a plugin that is switched off.
    commands: Vec<String>,
    /// The module and its bridge, when the plugin is enabled.
    loaded: Option<Loaded>,
    /// One flag per command: the tick on the plugin's own rows. Shared with the
    /// running host, so a `check` a plugin makes is a row the manager draws
    /// ticked, and kept on the entry so a plugin that is switched off and on
    /// again comes back the way it was.
    checked: Rc<RefCell<Vec<bool>>>,
}

/// One row of the manager: what the file is called and whether it is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    /// The name the module gives itself.
    pub name: String,
    /// The file it came from, without its directory.
    pub file: String,
    /// Whether the module is instantiated and its commands can be run.
    pub enabled: bool,
    /// The commands it offers, by the name the module gives each one.
    ///
    /// Read from the running module when there is one and from the scan when
    /// there is not, so a switched-off plugin still says what it would add.
    pub commands: Vec<String>,
    /// One flag per command, in the same order: whether the plugin has ticked
    /// that row. A plugin's command can be a setting that is on or off, and the
    /// tick is how the menu says which.
    pub checked: Vec<bool>,
}

/// Every plugin in the folder, the ones that are running, and every file that
/// could not be read as a module at all.
///
/// The folder is the list of what is installed and this struct is the list of
/// what is running: a plugin that is installed but switched off keeps its name,
/// its path and its command names, and nothing of the module. That is the state
/// the user asked for when they switched it off, and it is also why a rebuilt
/// file comes back as the new build when it is switched on again.
#[derive(Default)]
pub struct Plugins {
    entries: Vec<Entry>,
    failures: Vec<(PathBuf, String)>,
    /// What a plugin may reach besides the document in front. One value, shared
    /// by every host this list makes, and filled in by the shell.
    world: Rc<RefCell<World>>,
}

impl Plugins {
    /// Reads every `.wasm` file in `dir`, in file-name order.
    ///
    /// Nothing is left running: this is a scan, and the caller decides which
    /// plugins to switch on from the inventory it gets back. A missing
    /// directory is not an error -- most installations have no plugins, and an
    /// editor that complained about that on every start would be wrong.
    pub fn discover(dir: &Path) -> Plugins {
        let mut plugins = Plugins::default();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return plugins;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wasm"))
            })
            .collect();
        paths.sort();
        for path in paths {
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("plugin")
                .to_owned();
            match probe(&path, &stem) {
                Ok((name, commands)) => plugins.entries.push(Entry {
                    name,
                    path,
                    loaded: None,
                    checked: Rc::new(RefCell::new(vec![false; commands.len()])),
                    commands,
                }),
                Err(error) => plugins.failures.push((path, error)),
            }
        }
        plugins
    }

    /// Whether any plugin is installed, running or not.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// How many plugins are running.
    pub fn len(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.loaded.is_some())
            .count()
    }

    /// How many plugins are installed, running or not.
    pub fn available(&self) -> usize {
        self.entries.len()
    }

    /// Whether any plugin is running, and so should be told about an event.
    ///
    /// A shell asks this before it builds the text it would hand over: a
    /// document is copied for the context of a command or an event, and copying
    /// a hundred megabytes on every tab switch to tell nobody anything is the
    /// editor doing work for no one.
    pub fn is_running(&self) -> bool {
        self.entries.iter().any(|entry| entry.loaded.is_some())
    }

    /// The largest document a plugin can be handed, in bytes.
    ///
    /// A plugin's own memory is the ceiling: a document that does not fit in it
    /// cannot be given to the guest at all, and [`Plugins::run`] refuses one that
    /// does not fit rather than letting the plugin's first read run out of room.
    /// A shell asks before it copies the text out of a document that will be
    /// refused.
    pub fn capacity() -> usize {
        crate::wasm::exec::PAGE * crate::wasm::exec::MAX_PAGES as usize
    }

    /// The files that could not be read, with the reason.
    pub fn failures(&self) -> &[(PathBuf, String)] {
        &self.failures
    }

    /// One row per installed plugin, in folder order.
    ///
    /// The command names come from the running module when there is one, and
    /// from the scan otherwise, so a plugin rebuilt on disk and switched on
    /// again reports the commands it has now rather than the ones the old file
    /// had when the folder was read.
    pub fn inventory(&self) -> Vec<Inventory> {
        self.entries
            .iter()
            .map(|entry| Inventory {
                name: entry.name.clone(),
                file: entry
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("?")
                    .to_owned(),
                enabled: entry.loaded.is_some(),
                commands: match &entry.loaded {
                    Some(loaded) => loaded.plugin.commands().to_vec(),
                    None => entry.commands.clone(),
                },
                checked: entry.checked.borrow().clone(),
            })
            .collect()
    }

    /// The name of every running plugin, in folder order.
    ///
    /// The names rather than the plugins: the settings file records them, and
    /// the manager's rows are names with a switch, so nothing outside this
    /// module needs to hold a module to ask which plugins are on.
    pub fn names(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| entry.loaded.is_some())
            .map(|entry| entry.name.clone())
            .collect()
    }

    /// Whether a plugin with this name is installed.
    pub fn knows(&self, name: &str) -> bool {
        self.entries.iter().any(|entry| entry.name == name)
    }

    /// Switches on every installed plugin named in `names`.
    ///
    /// The names come from the settings file, so a renamed plugin or a deleted
    /// file leaves a name that matches nothing; that is ignored rather than
    /// treated as an error, and the next time the user toggles anything the
    /// list is written back from what is actually installed.
    ///
    /// Returns how many were switched on.
    pub fn enable_saved(&mut self, names: &[String]) -> usize {
        let mut started = 0;
        for index in 0..self.entries.len() {
            if !names.contains(&self.entries[index].name) {
                continue;
            }
            if self.enable(index).is_ok() {
                started += 1;
            }
        }
        started
    }

    /// Reads an installed plugin's file and runs it, at its place in the folder
    /// order.
    ///
    /// The file is read again rather than kept from the scan, because a plugin
    /// that was rebuilt while the editor was open should come back as the new
    /// build. A failure leaves the entry switched off, so the row that asked
    /// for it is still there to try again after the file is fixed.
    pub fn enable(&mut self, index: usize) -> Result<String, String> {
        // Read before the entry is borrowed: this is what `send` answers with,
        // and it is a snapshot of what the folder holds, which does not change
        // until the next scan.
        let peers: Rc<Vec<String>> = Rc::new(
            self.entries
                .iter()
                .map(|entry| entry.name.clone())
                .collect(),
        );
        let Some(entry) = self.entries.get_mut(index) else {
            return Err(format!("no plugin {index}"));
        };
        if entry.loaded.is_some() {
            return Ok(entry.name.clone());
        }
        let path = entry.path.clone();
        let name = entry.name.clone();
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("plugin")
            .to_owned();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                let message = error.to_string();
                self.failures.push((path, message.clone()));
                return Err(message);
            }
        };
        let bridge = Rc::new(RefCell::new(Bridge::default()));
        let host = DocumentHost::hosting(
            Rc::clone(&bridge),
            peers,
            Rc::clone(&self.world),
            Rc::clone(&entry.checked),
        );
        match Plugin::load(&bytes, &stem, Box::new(host)) {
            Ok(plugin) => {
                entry
                    .checked
                    .borrow_mut()
                    .resize(plugin.commands().len(), false);
                entry.loaded = Some(Loaded { plugin, bridge });
                Ok(name)
            }
            Err(error) => {
                let message = error.to_string();
                self.failures.push((path, message.clone()));
                Err(message)
            }
        }
    }

    /// Drops a plugin's module, keeping its place and its file.
    ///
    /// Returns the name that stopped, or `None` for an index that is not there
    /// -- which a click in the manager can still be holding if the file was
    /// deleted between the scan and the toggle.
    pub fn disable(&mut self, index: usize) -> Option<String> {
        let entry = self.entries.get_mut(index)?;
        entry.loaded.take()?;
        Some(entry.name.clone())
    }

    /// One line per running plugin and per file that did not load, for the log.
    pub fn describe(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let loaded = entry.loaded.as_ref()?;
                Some(format!(
                    "{}: {}",
                    entry.path.file_name().and_then(|n| n.to_str()).unwrap_or("?"),
                    loaded.plugin.describe()
                ))
            })
            .collect();
        for (path, error) in &self.failures {
            out.push(format!(
                "{}: {error}",
                path.file_name().and_then(|n| n.to_str()).unwrap_or("?")
            ));
        }
        out
    }

    /// Runs one command against a copy of `text`.
    ///
    /// The bridge is reset before the call and read back after it, so a plugin
    /// never sees state left by the previous command and the caller never sees
    /// a half-applied edit.
    pub fn run(
        &mut self,
        plugin: usize,
        command: usize,
        context: &Context,
    ) -> Result<Outcome, Error> {
        let from = self
            .entries
            .get(plugin)
            .map(|entry| entry.name.clone())
            .ok_or_else(|| Error::Host(format!("no plugin {plugin}")))?;
        // The command's own borrow of the plugin list ends with this block, so
        // what it asked to send can be delivered afterwards: a handler is
        // another plugin's instance, and reaching for it while this one is
        // borrowed would be two `&mut` on the same list.
        // A document larger than a plugin's whole memory cannot be handed over at
        // all: the plugin's first `npp::text()` runs out of room and the
        // interpreter reports "the plugin read or wrote outside its memory", which
        // blames the plugin for the editor's own cap. Say what happened instead,
        // before a single instruction runs.
        let capacity = crate::wasm::exec::PAGE * crate::wasm::exec::MAX_PAGES as usize;
        if context.text.len() > capacity {
            return Err(Error::Host(format!(
                "the document is {} bytes and a plugin has {} of memory, so it cannot be handed over",
                context.text.len(),
                capacity
            )));
        }
        let (mut outcome, outbox) = {
            let entry = self
                .entries
                .get_mut(plugin)
                .ok_or_else(|| Error::Host(format!("no plugin {plugin}")))?;
            let loaded = entry
                .loaded
                .as_mut()
                .ok_or_else(|| Error::Host(format!("plugin {plugin} is switched off")))?;
            loaded.bridge.borrow_mut().fresh(context);
            loaded.plugin.run(command)?;
            let bridge = loaded.bridge.borrow();
            let outcome = Outcome {
                text: bridge.changed.then(|| bridge.text.clone()),
                caret: bridge.caret_moved.then_some(bridge.caret),
                selection: bridge.selection_moved.then_some(bridge.selection),
                log: bridge.log.clone(),
                status: bridge.status.clone(),
                panels: bridge.panels.iter().filter(|one| one.open).cloned().collect(),
                markers: bridge.markers.clone(),
                indicators: bridge.indicators.clone(),
                menu: bridge.menu.clone(),
            };
            (outcome, bridge.outbox.clone())
        };
        let mut queue: VecDeque<Queued> = outbox
            .into_iter()
            .map(|(target, payload)| Queued {
                depth: 0,
                from: from.clone(),
                target,
                payload,
            })
            .collect();
        self.drain(&mut queue, context, &mut outcome.log, true);
        Ok(outcome)
    }

    /// Hands `payload` to every running plugin, and answers what they logged.
    ///
    /// This is `-pluginMessage=`: the string on the command line is handed to
    /// every plugin once, at startup, and each one takes the part of it that
    /// names it. There is no sender -- the user typed it -- which is what tells
    /// a handler it is reading a launch argument rather than another plugin's
    /// word.
    pub fn broadcast(&mut self, context: &Context, payload: &str) -> Vec<String> {
        let mut log = Vec::new();
        let mut queue: VecDeque<Queued> = self
            .names()
            .into_iter()
            .map(|name| Queued {
                depth: 0,
                from: String::new(),
                target: name,
                payload: payload.to_string(),
            })
            .collect();
        self.drain(&mut queue, context, &mut log, false);
        log
    }

    /// Tells every running plugin that `event` happened, and answers what they
    /// logged.
    ///
    /// One call per plugin that exports a handler, with the event's own number
    /// as the argument; a plugin that does not export one is passed over
    /// silently, because listening is opt-in and an editor that complained
    /// about sixteen plugins ignoring `NPPN_SHUTDOWN` would bury the one that
    /// did not.
    ///
    /// What a handler edits is dropped, the way a message handler's edit is: a
    /// notification is the editor saying something, and the document belongs to
    /// whatever the reader is doing. Its log lines and its own messages come
    /// back, because saying something to another plugin is the one thing a
    /// handler is for.
    pub fn notify(&mut self, context: &Context, event: Notify) -> Vec<String> {
        let mut log = Vec::new();
        let mut queue: VecDeque<Queued> = VecDeque::new();
        // A document larger than the plugin's memory cannot be handed over, and
        // the answer is the one `run` gives a command: say so, once, rather than
        // calling a plugin that would run out of room on its first read.
        let too_big = context.text.len() > Self::capacity();
        for index in 0..self.entries.len() {
            if self.entries[index].loaded.is_none() {
                continue;
            }
            if too_big {
                log.push(format!(
                    "`{}` was not told about {}: the document is {} bytes and a plugin has {} of memory",
                    self.entries[index].name,
                    event.name(),
                    context.text.len(),
                    Self::capacity()
                ));
                continue;
            }
            let name = self.entries[index].name.clone();
            let Some(loaded) = self.entries[index].loaded.as_mut() else {
                continue;
            };
            let mut bridge = loaded.bridge.borrow_mut();
            bridge.fresh(context);
            bridge.notification = Some(event);
            drop(bridge);
            match loaded.plugin.notify(event) {
                Ok(true) => {
                    let bridge = loaded.bridge.borrow();
                    log.extend(bridge.log.iter().cloned());
                    for (target, payload) in bridge.outbox.clone() {
                        queue.push_back(Queued {
                            depth: 0,
                            from: name.clone(),
                            target,
                            payload,
                        });
                    }
                }
                Ok(false) => {}
                Err(error) => {
                    log.push(format!("`{name}` failed on {}: {error}", event.name()));
                }
            }
        }
        self.drain(&mut queue, context, &mut log, true);
        log
    }

    /// Hands the list every running plugin's open panels, in folder order.
    ///
    /// Asked by a shell that has to redraw its dock after a plugin was switched
    /// on or off: a command's own panels arrive on its [`Outcome`], and this is
    /// the other way to ask.
    pub fn panels(&self) -> Vec<PluginPanel> {
        self.entries
            .iter()
            .filter_map(|entry| entry.loaded.as_ref())
            .flat_map(|loaded| {
                let bridge = loaded.bridge.borrow();
                bridge
                    .panels
                    .iter()
                    .filter(|panel| panel.open)
                    .cloned()
                    .collect::<Vec<PluginPanel>>()
            })
            .collect()
    }

    /// What is open in the session, for `doc_count` and the rest of the family.
    ///
    /// `path` is empty for a document that was never saved. The texts are
    /// copies: a plugin reading another tab must not be able to write to it,
    /// and the shell handing this over once a command is the same order of work
    /// as the copy of the document in front it already hands over.
    pub fn set_documents(&mut self, documents: Vec<(String, String)>) {
        self.world.borrow_mut().documents = documents
            .into_iter()
            .map(|(path, text)| OpenDoc { path, text })
            .collect();
    }

    /// The folder `config_dir` answers with.
    pub fn set_config_dir(&mut self, dir: Option<PathBuf>) {
        self.world.borrow_mut().config = dir;
    }

    /// The editor's own commands, by the name a plugin may ask for one.
    ///
    /// A name the list does not hold is refused by `menu_command` rather than
    /// queued and found missing later: a plugin's command should learn it spelt
    /// the command wrong while it can still say so.
    pub fn set_menu(&mut self, commands: Vec<String>) {
        self.world.borrow_mut().menu = commands;
    }

    /// A handle on a running plugin's lexer, for a document that uses it.
    ///
    /// `None` for a plugin with no lexer, or one that is switched off. The
    /// handle borrows the plugin, so it is used for a pass over a document and
    /// dropped: a lexer runs once per line, and holding one across an edit
    /// would keep the plugin's instance borrowed while the document moves.
    pub fn lexer(&mut self, index: usize) -> Option<PluginLexer<'_>> {
        let entry = self.entries.get_mut(index)?;
        let loaded = entry.loaded.as_mut()?;
        if !loaded.plugin.has_lexer() {
            return None;
        }
        loaded.bridge.borrow_mut().lex_state = LexState::Normal.to_u8();
        Some(PluginLexer {
            plugin: &mut loaded.plugin,
            bridge: Rc::clone(&loaded.bridge),
        })
    }

    /// Delivers a queue of messages, and whatever the handlers queue in turn.
    ///
    /// `report_missing` is off for a broadcast: an installation of sixteen
    /// plugins with nothing to say about a launch argument would fill the log
    /// with sixteen sentences saying so.
    fn drain(
        &mut self,
        queue: &mut VecDeque<Queued>,
        context: &Context,
        log: &mut Vec<String>,
        report_missing: bool,
    ) {
        let mut delivered = 0usize;
        while let Some(queued) = queue.pop_front() {
            if delivered >= MAX_MESSAGES {
                let line = format!("over {MAX_MESSAGES} messages: the rest were dropped");
                log.push(line);
                return;
            }
            if queued.depth >= MAX_DEPTH {
                let line = format!(
                    "`{}` was not told: the chain is {MAX_DEPTH} plugins deep",
                    queued.target
                );
                log.push(line);
                continue;
            }
            let Some(index) = self
                .entries
                .iter()
                .position(|entry| entry.name == queued.target)
            else {
                // The sender was told there is no such plugin, at `send`.
                continue;
            };
            if self.entries[index].loaded.is_none() {
                let line = format!("`{}` is switched off: message dropped", queued.target);
                log.push(line);
                continue;
            }
            match self.hand(index, &queued.from, &queued.payload, context, log) {
                Ok(Some(next)) => {
                    delivered += 1;
                    for (target, payload) in next {
                        queue.push_back(Queued {
                            depth: queued.depth + 1,
                            from: queued.target.clone(),
                            target,
                            payload,
                        });
                    }
                }
                Ok(None) => {
                    if report_missing {
                        let line = format!("`{}` has no message handler", queued.target);
                        log.push(line);
                    }
                }
                Err(error) => {
                    let line = format!("`{}` failed on a message: {error}", queued.target);
                    log.push(line);
                }
            }
        }
    }

    /// Hands one message to one running plugin, and answers what it queued.
    ///
    /// `Ok(None)` is a plugin with no `npp_message` export, which is not an
    /// error: handling messages is opt-in. What a handler edits is dropped --
    /// a message is a notification, and the document belongs to the command the
    /// reader ran -- so only its log lines and its own messages come back.
    fn hand(
        &mut self,
        index: usize,
        from: &str,
        payload: &str,
        context: &Context,
        log: &mut Vec<String>,
    ) -> Result<Option<Vec<(String, String)>>, Error> {
        let Some(loaded) = self
            .entries
            .get_mut(index)
            .and_then(|entry| entry.loaded.as_mut())
        else {
            return Ok(None);
        };
        let mut bridge = loaded.bridge.borrow_mut();
        bridge.fresh(context);
        bridge.incoming = Some(Message {
            from: from.to_string(),
            payload: payload.to_string(),
        });
        drop(bridge);
        if !loaded.plugin.message()? {
            return Ok(None);
        }
        let bridge = loaded.bridge.borrow();
        log.extend(bridge.log.iter().cloned());
        Ok(Some(bridge.outbox.clone()))
    }
}

/// A plugin's own syntax highlighting, as a [`Lexer`].
///
/// The state a lexer carries from one line to the next is the editor's rather
/// than the plugin's: the interpreter refuses the globals a plugin would need to
/// keep one, so the handle writes it in through `lex_state` before the call and
/// reads whichever state the plugin left behind through `set_lex_state`.
///
/// A line the plugin refuses -- a trap, a buffer too small, a handler that said
/// no -- is coloured as plain text and ends in no special state, so the next
/// line is read from the top rather than from a state nothing produced. Falling
/// back to the language's own lexer would be the other choice, and it is the
/// caller's: this is a `Lexer`, so a shell that wants that uses it only on the
/// lines the plugin's language claims.
pub struct PluginLexer<'a> {
    plugin: &'a mut Plugin,
    bridge: Rc<RefCell<Bridge>>,
}

impl Lexer for PluginLexer<'_> {
    fn lex_line(&mut self, text: &str, state: LexState) -> (Vec<Style>, LexState) {
        self.bridge.borrow_mut().lex_state = state.to_u8();
        let styles = self.plugin.lex(text);
        let state = LexState::from_u8(self.bridge.borrow().lex_state);
        match styles {
            Some(bytes) => (bytes.into_iter().collect(), state),
            None => (vec![style::DEFAULT; text.chars().count()], LexState::Normal),
        }
    }
}

/// One message waiting to be handed to a plugin.
struct Queued {
    /// How many plugins it has already passed through, so two plugins that
    /// answer each other cannot run forever.
    depth: usize,
    /// The plugin it came from, and empty for a launch argument.
    from: String,
    /// The plugin it is for.
    target: String,
    /// What it says.
    payload: String,
}

/// How deep a chain of messages may go before the rest are dropped.
const MAX_DEPTH: usize = 8;

/// How many messages one command may cause to be delivered.
const MAX_MESSAGES: usize = 64;

/// Reads a plugin's name and commands without keeping it running.
///
/// The name lives in the module's own data, so the only way to ask is to
/// instantiate it. The instance is dropped on the way out: installation is a
/// file, and this is a scan.
fn probe(path: &Path, stem: &str) -> Result<(String, Vec<String>), String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let bridge = Rc::new(RefCell::new(Bridge::default()));
    let host = DocumentHost::new(Rc::clone(&bridge));
    let plugin = Plugin::load(&bytes, stem, Box::new(host)).map_err(|error| error.to_string())?;
    Ok((plugin.name().to_owned(), plugin.commands().to_vec()))
}

/// Copies the plugin at `from` into `dir`, making the folder if it is not
/// there, and answers the path the file took.
///
/// The folder is the list of what is installed, so an import is a copy and
/// nothing else: whether the new file runs is the settings' business, and a
/// plugin that arrived switched off is what a first start does anyway. The
/// three refusals name what could not be done rather than returning the error,
/// because the caller has one line on a status bar to say it in.
pub fn install(from: &Path, dir: &Path) -> Result<PathBuf, String> {
    let missing = || format!("No such file: {}", from.display());
    if !from.is_file() {
        return Err(missing());
    }
    std::fs::create_dir_all(dir)
        .map_err(|err| format!("Cannot create {}: {err}", dir.display()))?;
    let name = from.file_name().ok_or_else(missing)?;
    let target = dir.join(name);
    std::fs::copy(from, &target)
        .map_err(|err| format!("Cannot copy to {}: {err}", target.display()))?;
    Ok(target)
}

/// The plugin a settings line switches on, if it is one.
///
/// The line is `plugin <name>`: the keyword, a space, and a name that may hold
/// spaces of its own. One line per plugin because a name is a phrase -- "Half
/// Width" -- and a list of them on one line would need a separator that no
/// plugin name is allowed to contain.
///
/// Both readers of the file go through here: the editor, which parses the rest
/// of its keywords in the same loop, and `npp-mcp`, which reads these lines and
/// nothing else. A rule written twice is a rule that disagrees with itself the
/// first time one side is corrected.
pub fn enabled_line(line: &str) -> Option<&str> {
    let (keyword, value) = line.trim().split_once(' ')?;
    if keyword != "plugin" {
        return None;
    }
    let name = value.trim();
    (!name.is_empty()).then_some(name)
}

/// A plugin to load, for the tests of anything that has to load one.
///
/// Two commands: `Uppercase` replaces the document with `REPLACED`, and `Log`
/// logs `REPLACED` and leaves the text alone.
///
/// Assembled here from the same constants the interpreter uses rather than kept
/// as a `.wasm` file in the tree, because a fixture nothing rebuilds is a
/// fixture that stops describing the ABI the first time the ABI moves. A
/// module rather than a `#[cfg(test)]` item because `nn-mcp` tests its plugin
/// tools against the same bytes: the editor and the server that runs its
/// plugins should not each keep their own idea of what a plugin is.
///
/// Behind the `fixture` feature, so neither binary ships it; `cfg(test)` turns
/// it on for this crate's own tests.
#[cfg(any(test, feature = "fixture"))]
pub mod fixture {
    use crate::wasm::abi;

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

fn const_i32(value: i32) -> Vec<u8> {
    let mut out = vec![0x41];
    out.extend(sleb(value));
    out
}

/// Writes `text` and its NUL into `data`, answering the offset it went to.
fn push_string(data: &mut Vec<u8>, text: &str) -> usize {
    let at = data.len();
    data.extend_from_slice(text.as_bytes());
    data.push(0);
    at
}

/// Assembles a module from the parts a fixture says out loud: its data segment,
/// its types, its imports, its functions and its exports.
///
/// `funcs` is `(type, locals, body)` -- the count of i32 locals the body
/// declares, because a handler reads a length back into one and the section is
/// not something a test should have to spell out. Function indices count the
/// imports first, which is why every fixture's export table depends on how many
/// imports it lists.
fn assemble(
    data: &[u8],
    types: &[&[u8]],
    imports: &[(&str, u32)],
    funcs: &[(u32, u8, Vec<u8>)],
    exports: &[(&str, u32)],
) -> Vec<u8> {
    let types = vec_of(&types.iter().map(|ty| ty.to_vec()).collect::<Vec<_>>());
    let mut import_section = leb(imports.len() as u32);
    for (import, ty) in imports {
        import_section.extend(leb(abi::HOST_MODULE.len() as u32));
        import_section.extend_from_slice(abi::HOST_MODULE.as_bytes());
        import_section.extend(leb(import.len() as u32));
        import_section.extend_from_slice(import.as_bytes());
        import_section.push(0x00);
        import_section.extend(leb(*ty));
    }
    let function_section =
        vec_of(&funcs.iter().map(|(ty, _, _)| leb(*ty)).collect::<Vec<_>>());
    let code_section = vec_of(
        &funcs
            .iter()
            .map(|(_, locals, body)| {
                let mut decl = if *locals == 0 {
                    vec![0u8]
                } else {
                    vec![1u8, *locals, 0x7F]
                };
                decl.extend_from_slice(body);
                let mut out = leb(decl.len() as u32);
                out.extend(decl);
                out
            })
            .collect::<Vec<_>>(),
    );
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
    data_body.extend_from_slice(data);

    let mut bytes = b"\0asm".to_vec();
    bytes.extend_from_slice(&[1, 0, 0, 0]);
    bytes.extend(section(1, types));
    bytes.extend(section(2, import_section));
    bytes.extend(section(3, function_section));
    bytes.extend(section(5, vec_of(&[vec![0x00, 1]])));
    bytes.extend(section(7, export_section));
    bytes.extend(section(10, code_section));
    bytes.extend(section(11, data_body));
    bytes
}

/// A plugin whose one command hands `payload` to the plugin named `target`.
///
/// The smallest module that can speak: it reads nothing, it writes nothing, and
/// it drops the answer `send` gives, which is what a plugin that has already
/// checked its partner exists will do.
pub fn sender_module(target: &str, payload: &str) -> Vec<u8> {
    let mut data = Vec::new();
    let name = push_string(&mut data, "Sender");
    let command = push_string(&mut data, "Run");
    let target_at = push_string(&mut data, target);
    let payload_at = push_string(&mut data, payload);

    // 0: () -> i32, 1: (i32) -> i32, 2: (i32, i32, i32, i32) -> i32,
    // 3: (i32) -> (), which is what `npp_run` is always called with
    let types: [&[u8]; 4] = [
        &[0x60, 0, 1, 0x7F],
        &[0x60, 1, 0x7F, 1, 0x7F],
        &[0x60, 4, 0x7F, 0x7F, 0x7F, 0x7F, 1, 0x7F],
        &[0x60, 1, 0x7F, 0],
    ];

    let mut name_body = const_i32(name as i32);
    name_body.push(0x0B);
    let mut count_body = const_i32(1);
    count_body.push(0x0B);
    let mut command_body = const_i32(command as i32);
    command_body.push(0x0B);
    // send(target, len, payload, len), and the answer is not interesting.
    let mut run_body = const_i32(target_at as i32);
    run_body.extend(const_i32(target.len() as i32));
    run_body.extend(const_i32(payload_at as i32));
    run_body.extend(const_i32(payload.len() as i32));
    run_body.extend_from_slice(&[0x10, 0, 0x1A]);
    run_body.push(0x0B);

    assemble(
        &data,
        &types,
        &[(abi::SEND, 2)],
        &[
            (0, 0, name_body),
            (0, 0, count_body),
            (1, 0, command_body),
            (3, 0, run_body),
        ],
        &[
            (abi::EXPORT_NAME, 1),
            (abi::EXPORT_COMMAND_COUNT, 2),
            (abi::EXPORT_COMMAND_NAME, 3),
            (abi::EXPORT_RUN, 4),
        ],
    )
}

/// A plugin that logs every message it is handed and answers `reply_to`.
///
/// It logs the sender first and then the payload, so a test can tell the two
/// reads apart. Its one command does nothing and exists because `npp_run` is the
/// one export a plugin cannot do without. An empty `reply_to` is a handler that
/// only listens: the name matches no plugin, so the answer is refused and
/// dropped.
pub fn handler_module(name: &str, reply_to: &str) -> Vec<u8> {
    let mut data = Vec::new();
    let name_at = push_string(&mut data, name);
    let command = push_string(&mut data, "Ping");
    let reply_at = push_string(&mut data, reply_to);
    let again_at = push_string(&mut data, "again");
    // A scratch area the handler copies the message into. It is the plugin's own
    // memory, which is the whole reason the payload is read rather than passed.
    let scratch = data.len() as i32;
    data.extend(std::iter::repeat_n(0u8, 64));

    // 0: () -> i32, 1: (i32) -> i32, 2: (i32, i32) -> (),
    // 3: (i32, i32) -> i32, 4: (i32, i32, i32) -> i32,
    // 5: (i32, i32, i32, i32) -> i32, 6: () -> (),
    // 7: (i32) -> (), which is what `npp_run` is always called with
    let types: [&[u8]; 8] = [
        &[0x60, 0, 1, 0x7F],
        &[0x60, 1, 0x7F, 1, 0x7F],
        &[0x60, 2, 0x7F, 0x7F, 0],
        &[0x60, 2, 0x7F, 0x7F, 1, 0x7F],
        &[0x60, 3, 0x7F, 0x7F, 0x7F, 1, 0x7F],
        &[0x60, 4, 0x7F, 0x7F, 0x7F, 0x7F, 1, 0x7F],
        &[0x60, 0, 0],
        &[0x60, 1, 0x7F, 0],
    ];

    let mut name_body = const_i32(name_at as i32);
    name_body.push(0x0B);
    let mut count_body = const_i32(1);
    count_body.push(0x0B);
    let mut command_body = const_i32(command as i32);
    command_body.push(0x0B);
    let run_body = vec![0x0B];

    // local 0 <- msg_from(scratch, 64); log(scratch, local 0)
    let mut message_body = const_i32(scratch);
    message_body.extend(const_i32(64));
    message_body.extend_from_slice(&[0x10, 1, 0x21, 0]);
    message_body.extend(const_i32(scratch));
    message_body.extend_from_slice(&[0x20, 0, 0x10, 0]);
    // msg_read(0, scratch, 64) -> drop; log(scratch, msg_len())
    message_body.extend(const_i32(0));
    message_body.extend(const_i32(scratch));
    message_body.extend(const_i32(64));
    message_body.extend_from_slice(&[0x10, 3, 0x1A]);
    message_body.extend(const_i32(scratch));
    message_body.extend_from_slice(&[0x10, 2, 0x10, 0]);
    // send(reply_to, len, "again", 5) -> drop
    message_body.extend(const_i32(reply_at as i32));
    message_body.extend(const_i32(reply_to.len() as i32));
    message_body.extend(const_i32(again_at as i32));
    message_body.extend(const_i32(5));
    message_body.extend_from_slice(&[0x10, 4, 0x1A]);
    message_body.push(0x0B);

    assemble(
        &data,
        &types,
        &[
            (abi::LOG, 2),
            (abi::MSG_FROM, 3),
            (abi::MSG_LEN, 0),
            (abi::MSG_READ, 4),
            (abi::SEND, 5),
        ],
        &[
            (0, 0, name_body),
            (0, 0, count_body),
            (1, 0, command_body),
            (7, 0, run_body),
            (6, 1, message_body),
        ],
        &[
            (abi::EXPORT_NAME, 5),
            (abi::EXPORT_COMMAND_COUNT, 6),
            (abi::EXPORT_COMMAND_NAME, 7),
            (abi::EXPORT_RUN, 8),
            (abi::EXPORT_MESSAGE, 9),
        ],
    )
}

/// A plugin with two commands. Command 0 replaces the document with
/// `REPLACED`; command 1 logs `REPLACED` and leaves the text alone.
///
/// The data segment is laid out as `Test\0Uppercase\0Log\0REPLACED\0`, so
/// the name is at 0, the first command name at 5, the second at 15, and the
/// replacement text at 19.
pub fn module() -> Vec<u8> {
    let mut data = Vec::new();
    for text in ["Test", "Uppercase", "Log", "REPLACED"] {
        data.extend_from_slice(text.as_bytes());
        data.push(0);
    }

    // 0: () -> i32, 1: (i32) -> i32, 2: (i32, i32) -> i32,
    // 3: (i32, i32) -> (), 4: (i32) -> ()
    let types = vec_of(&[
        vec![0x60, 0, 1, 0x7F],
        vec![0x60, 1, 0x7F, 1, 0x7F],
        vec![0x60, 2, 0x7F, 0x7F, 1, 0x7F],
        vec![0x60, 2, 0x7F, 0x7F, 0],
        vec![0x60, 1, 0x7F, 0],
    ]);

    // Imports: text_replace (type 2) then log (type 3).
    let mut imports = leb(2);
    for (name, ty) in [("text_replace", 2u32), ("log", 3)] {
        imports.extend(leb(abi::HOST_MODULE.len() as u32));
        imports.extend_from_slice(abi::HOST_MODULE.as_bytes());
        imports.extend(leb(name.len() as u32));
        imports.extend_from_slice(name.as_bytes());
        imports.push(0x00);
        imports.extend(leb(ty));
    }

    let mut name_body = const_i32(0);
    name_body.push(0x0B);

    let mut count_body = const_i32(2);
    count_body.push(0x0B);

    // local.get 0, i32.eqz, if (result i32) 5 else 15 end
    let mut command_body = vec![0x20, 0, 0x45, 0x04, 0x7F];
    command_body.extend(const_i32(5));
    command_body.push(0x05);
    command_body.extend(const_i32(15));
    command_body.push(0x0B);
    command_body.push(0x0B);

    // local.get 0, i32.eqz, if
    //   i32.const 19, i32.const 8, call 0, drop
    // else
    //   i32.const 19, i32.const 8, call 1
    // end
    let mut run_body = vec![0x20, 0, 0x45, 0x04, 0x40];
    run_body.extend(const_i32(19));
    run_body.extend(const_i32(8));
    run_body.extend_from_slice(&[0x10, 0, 0x1A]);
    run_body.push(0x05);
    run_body.extend(const_i32(19));
    run_body.extend(const_i32(8));
    run_body.extend_from_slice(&[0x10, 1]);
    run_body.push(0x0B);
    run_body.push(0x0B);

    let funcs = [(0u32, name_body), (0, count_body), (1, command_body), (4, run_body)];
    let function_section = vec_of(&funcs.iter().map(|(t, _)| leb(*t)).collect::<Vec<_>>());
    let code_section = vec_of(
        &funcs
            .iter()
            .map(|(_, body)| {
                let mut locals = vec![0u8];
                locals.extend_from_slice(body);
                let mut out = leb(locals.len() as u32);
                out.extend(locals);
                out
            })
            .collect::<Vec<_>>(),
    );

    let exports = [
        (abi::EXPORT_NAME, 2u32),
        (abi::EXPORT_COMMAND_COUNT, 3),
        (abi::EXPORT_COMMAND_NAME, 4),
        (abi::EXPORT_RUN, 5),
    ];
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
    bytes.extend(section(2, imports));
    bytes.extend(section(3, function_section));
    bytes.extend(section(5, vec_of(&[vec![0x00, 1]])));
    bytes.extend(section(7, export_section));
    bytes.extend(section(10, code_section));
    bytes.extend(section(11, data_body));
    bytes
}

/// A plugin with one command, `Status`, which writes `READY` into the status
/// bar's field and touches nothing else.
///
/// The data segment is laid out as `Test\0Status\0READY\0`, so the name is at
/// 0, the command name at 5 and the text at 12. Separate from [`module`] rather
/// than a third command in it, because that fixture's offsets are written into
/// its tests.
pub fn status_module() -> Vec<u8> {
    let mut data = Vec::new();
    for text in ["Test", "Status", "READY"] {
        data.extend_from_slice(text.as_bytes());
        data.push(0);
    }

    // 0: () -> i32, 1: (i32, i32) -> (), 2: (i32) -> (),
    // 3: (i32) -> i32
    let types = vec_of(&[
        vec![0x60, 0, 1, 0x7F],
        vec![0x60, 2, 0x7F, 0x7F, 0],
        vec![0x60, 1, 0x7F, 0],
        vec![0x60, 1, 0x7F, 1, 0x7F],
    ]);

    let mut imports = leb(1);
    let name = abi::STATUS;
    imports.extend(leb(abi::HOST_MODULE.len() as u32));
    imports.extend_from_slice(abi::HOST_MODULE.as_bytes());
    imports.extend(leb(name.len() as u32));
    imports.extend_from_slice(name.as_bytes());
    imports.push(0x00);
    imports.extend(leb(1));

    let mut name_body = const_i32(0);
    name_body.push(0x0B);

    let mut count_body = const_i32(1);
    count_body.push(0x0B);

    let mut command_body = const_i32(5);
    command_body.push(0x0B);

    // i32.const 12, i32.const 5, call 0
    let mut run_body = const_i32(12);
    run_body.extend(const_i32(5));
    run_body.extend_from_slice(&[0x10, 0]);
    run_body.push(0x0B);

    let funcs = [
        (0u32, name_body),
        (0, count_body),
        (3, command_body),
        (2, run_body),
    ];
    let function_section = vec_of(&funcs.iter().map(|(t, _)| leb(*t)).collect::<Vec<_>>());
    let code_section = vec_of(
        &funcs
            .iter()
            .map(|(_, body)| {
                let mut locals = vec![0u8];
                locals.extend_from_slice(body);
                let mut out = leb(locals.len() as u32);
                out.extend(locals);
                out
            })
            .collect::<Vec<_>>(),
    );

    // One import, so the four exports are functions 1 to 4: the module's own
    // functions start after it, not at it.
    let exports = [
        (abi::EXPORT_NAME, 1u32),
        (abi::EXPORT_COMMAND_COUNT, 2),
        (abi::EXPORT_COMMAND_NAME, 3),
        (abi::EXPORT_RUN, 4),
    ];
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
    bytes.extend(section(2, imports));
    bytes.extend(section(3, function_section));
    bytes.extend(section(5, vec_of(&[vec![0x00, 1]])));
    bytes.extend(section(7, export_section));
    bytes.extend(section(10, code_section));
    bytes.extend(section(11, data_body));
    bytes
}

/// The type table every fixture below indexes into.
///
/// 0: `() -> i32`, 1: `(i32) -> i32`, 2: `(i32, i32) -> i32`,
/// 3: `(i32, i32) -> ()`, 4: `(i32) -> ()`, 5: `(i32, i32, i32) -> i32`,
/// 6: `(i32, i32, i32, i32) -> i32`.
const TYPES: [&[u8]; 7] = [
    &[0x60, 0, 1, 0x7F],
    &[0x60, 1, 0x7F, 1, 0x7F],
    &[0x60, 2, 0x7F, 0x7F, 1, 0x7F],
    &[0x60, 2, 0x7F, 0x7F, 0],
    &[0x60, 1, 0x7F, 0],
    &[0x60, 3, 0x7F, 0x7F, 0x7F, 1, 0x7F],
    &[0x60, 4, 0x7F, 0x7F, 0x7F, 0x7F, 1, 0x7F],
];

/// The three bodies every module needs: its name, how many commands it has,
/// and command `i`'s name.
///
/// `names_at` is where the name is in the data segment and `commands_at` is
/// where the command names are, in order.
fn head(names_at: usize, commands_at: &[usize]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut name_body = const_i32(names_at as i32);
    name_body.push(0x0B);
    let mut count_body = const_i32(commands_at.len() as i32);
    count_body.push(0x0B);
    // A chain of `if (result i32)` comparing the argument to each index.
    fn chain(at: &[usize], depth: usize) -> Vec<u8> {
        if depth >= at.len() {
            return const_i32(0);
        }
        let mut body = vec![0x20, 0, 0x41];
        body.extend(sleb(depth as i32));
        body.push(0x46); // i32.eq
        body.extend_from_slice(&[0x04, 0x7F]); // if (result i32)
        body.extend(const_i32(at[depth] as i32));
        body.push(0x05); // else
        body.extend(chain(at, depth + 1));
        body.push(0x0B); // end
        body
    }
    let mut command_body = chain(commands_at, 0);
    command_body.push(0x0B);
    (name_body, count_body, command_body)
}

/// A plugin that logs which notification it was handed: `Ready` for
/// `NPPN_READY` and `Else` for anything else.
///
/// The two strings rather than the number, because a log line is text and this
/// fixture's point is which branch the plugin took on the code it was given.
pub fn notified_module() -> Vec<u8> {
    let mut data = Vec::new();
    let name = push_string(&mut data, "Notified");
    let command = push_string(&mut data, "Ping");
    let ready = push_string(&mut data, "Ready");
    let other = push_string(&mut data, "Else");
    let (name_body, count_body, command_body) = head(name, &[command]);

    // local.get 0, i32.const NPPN_READY, i32.eq, if
    //   log(ready, 5)
    // else
    //   log(other, 4)
    // end
    let mut notify_body = vec![0x20, 0];
    notify_body.extend(const_i32(abi::Notify::Ready.code()));
    notify_body.push(0x46);
    notify_body.extend_from_slice(&[0x04, 0x40]);
    notify_body.extend(const_i32(ready as i32));
    notify_body.extend(const_i32(5));
    notify_body.extend_from_slice(&[0x10, 0]);
    notify_body.push(0x05);
    notify_body.extend(const_i32(other as i32));
    notify_body.extend(const_i32(4));
    notify_body.extend_from_slice(&[0x10, 0]);
    notify_body.push(0x0B);
    notify_body.push(0x0B);

    assemble(
        &data,
        &TYPES,
        &[(abi::LOG, 3)],
        &[
            (0, 0, name_body),
            (0, 0, count_body),
            (1, 0, command_body),
            (4, 0, vec![0x0B]),
            (4, 0, notify_body),
        ],
        &[
            (abi::EXPORT_NAME, 1),
            (abi::EXPORT_COMMAND_COUNT, 2),
            (abi::EXPORT_COMMAND_NAME, 3),
            (abi::EXPORT_RUN, 4),
            (abi::EXPORT_NOTIFY, 5),
        ],
    )
}

/// A plugin with two commands over one panel: `Open` puts it up with `one` in
/// it, and `Fill` replaces that with `two`.
///
/// The second command is what makes the panel's-life-across-commands a thing a
/// test can see: `Fill` never calls `panel_add`, so a panel it can write to is
/// a panel that outlived the command that made it.
pub fn panel_module() -> Vec<u8> {
    let mut data = Vec::new();
    let name = push_string(&mut data, "Panels");
    let open = push_string(&mut data, "Open");
    let fill = push_string(&mut data, "Fill");
    let title = push_string(&mut data, "Things");
    let one = push_string(&mut data, "one");
    let two = push_string(&mut data, "two");
    let (name_body, count_body, command_body) = head(name, &[open, fill]);

    // if (local 0 == 0)
    //   local 1 = panel_add(title, 6); panel_text(local 1, one, 3)
    // else
    //   panel_text(0, two, 3)
    // end
    let mut run_body = vec![0x20, 0, 0x45, 0x04, 0x40];
    run_body.extend(const_i32(title as i32));
    run_body.extend(const_i32(6));
    run_body.extend_from_slice(&[0x10, 0, 0x21, 1]);
    run_body.extend_from_slice(&[0x20, 1]);
    run_body.extend(const_i32(one as i32));
    run_body.extend(const_i32(3));
    run_body.extend_from_slice(&[0x10, 1, 0x1A]);
    run_body.push(0x05);
    run_body.extend(const_i32(0));
    run_body.extend(const_i32(two as i32));
    run_body.extend(const_i32(3));
    run_body.extend_from_slice(&[0x10, 1, 0x1A]);
    run_body.push(0x0B);
    run_body.push(0x0B);

    assemble(
        &data,
        &TYPES,
        &[(abi::PANEL_ADD, 2), (abi::PANEL_TEXT, 5)],
        &[
            (0, 0, name_body),
            (0, 0, count_body),
            (1, 0, command_body),
            (4, 2, run_body),
        ],
        &[
            (abi::EXPORT_NAME, 2),
            (abi::EXPORT_COMMAND_COUNT, 3),
            (abi::EXPORT_COMMAND_NAME, 4),
            (abi::EXPORT_RUN, 5),
        ],
    )
}

/// A plugin whose one command reads the session: it logs the path of the first
/// document and the first bytes of the second.
///
/// Reading rather than counting, because a log line is text and the two
/// documents' own words in it say which one was reached.
pub fn reader_module() -> Vec<u8> {
    let mut data = Vec::new();
    let name = push_string(&mut data, "Reader");
    let command = push_string(&mut data, "Read");
    let scratch = data.len() as i32;
    data.extend(std::iter::repeat_n(0u8, 64));
    let (name_body, count_body, command_body) = head(name, &[command]);

    // local 1 = doc_path(0, scratch, 64); log(scratch, local 1)
    // local 2 = doc_text_read(1, 0, scratch, 64); log(scratch, local 2)
    let mut run_body = const_i32(0);
    run_body.extend(const_i32(scratch));
    run_body.extend(const_i32(64));
    run_body.extend_from_slice(&[0x10, 0, 0x21, 1]);
    run_body.extend(const_i32(scratch));
    run_body.extend_from_slice(&[0x20, 1, 0x10, 2]);
    run_body.extend(const_i32(1));
    run_body.extend(const_i32(0));
    run_body.extend(const_i32(scratch));
    run_body.extend(const_i32(64));
    run_body.extend_from_slice(&[0x10, 1, 0x21, 2]);
    run_body.extend(const_i32(scratch));
    run_body.extend_from_slice(&[0x20, 2, 0x10, 2]);
    run_body.push(0x0B);

    assemble(
        &data,
        &TYPES,
        &[(abi::DOC_PATH, 5), (abi::DOC_TEXT_READ, 6), (abi::LOG, 3)],
        &[
            (0, 0, name_body),
            (0, 0, count_body),
            (1, 0, command_body),
            (4, 2, run_body),
        ],
        &[
            (abi::EXPORT_NAME, 3),
            (abi::EXPORT_COMMAND_COUNT, 4),
            (abi::EXPORT_COMMAND_NAME, 5),
            (abi::EXPORT_RUN, 6),
        ],
    )
}

/// A plugin whose one command marks line 1 and colours the first two bytes.
pub fn mark_module() -> Vec<u8> {
    let mut data = Vec::new();
    let name = push_string(&mut data, "Marks");
    let command = push_string(&mut data, "Mark");
    let (name_body, count_body, command_body) = head(name, &[command]);

    // marker_add(1, 3); indicator_add(0, 2, 5)
    let mut run_body = const_i32(1);
    run_body.extend(const_i32(3));
    run_body.extend_from_slice(&[0x10, 0, 0x1A]);
    run_body.extend(const_i32(0));
    run_body.extend(const_i32(2));
    run_body.extend(const_i32(5));
    run_body.extend_from_slice(&[0x10, 1, 0x1A]);
    run_body.push(0x0B);

    assemble(
        &data,
        &TYPES,
        &[(abi::MARKER_ADD, 2), (abi::INDICATOR_ADD, 5)],
        &[
            (0, 0, name_body),
            (0, 0, count_body),
            (1, 0, command_body),
            (4, 0, run_body),
        ],
        &[
            (abi::EXPORT_NAME, 2),
            (abi::EXPORT_COMMAND_COUNT, 3),
            (abi::EXPORT_COMMAND_NAME, 4),
            (abi::EXPORT_RUN, 5),
        ],
    )
}

/// A plugin whose one command asks for `Save` and ticks its own second row.
pub fn menu_module() -> Vec<u8> {
    let mut data = Vec::new();
    let name = push_string(&mut data, "Menus");
    let toggle = push_string(&mut data, "Toggle");
    let other = push_string(&mut data, "Other");
    let save = push_string(&mut data, "Save");
    let (name_body, count_body, command_body) = head(name, &[toggle, other]);

    // menu_command(save, 4); check(1, 1)
    let mut run_body = const_i32(save as i32);
    run_body.extend(const_i32(4));
    run_body.extend_from_slice(&[0x10, 0, 0x1A]);
    run_body.extend(const_i32(1));
    run_body.extend(const_i32(1));
    run_body.extend_from_slice(&[0x10, 1, 0x1A]);
    run_body.push(0x0B);

    assemble(
        &data,
        &TYPES,
        &[(abi::MENU_COMMAND, 2), (abi::CHECK, 2)],
        &[
            (0, 0, name_body),
            (0, 0, count_body),
            (1, 0, command_body),
            (4, 0, run_body),
        ],
        &[
            (abi::EXPORT_NAME, 2),
            (abi::EXPORT_COMMAND_COUNT, 3),
            (abi::EXPORT_COMMAND_NAME, 4),
            (abi::EXPORT_RUN, 5),
        ],
    )
}

/// A plugin with a lexer: the line arrives at `scratch`, and the style it leaves
/// at `scratch + 32` is the line's first byte.
///
/// One style byte rather than a table, so a test that sees `a` come back from
/// `abc` knows both directions of the protocol worked: the text reached the
/// buffer the plugin named, and the byte it wrote reached the host.
pub fn lexer_module() -> Vec<u8> {
    let mut data = Vec::new();
    let name = push_string(&mut data, "Lexer");
    let command = push_string(&mut data, "Lex");
    let scratch = data.len() as u32;
    data.extend(std::iter::repeat_n(0u8, 64));
    let out = scratch + 32;
    let (name_body, count_body, command_body) = head(name, &[command]);

    let mut in_body = const_i32(scratch as i32);
    in_body.push(0x0B);
    let mut out_body = const_i32(out as i32);
    out_body.push(0x0B);
    // i32.const OUT, i32.load8_u(ptr), i32.store8, i32.const 1
    let mut lex_body = const_i32(out as i32);
    lex_body.extend_from_slice(&[0x20, 0x00, 0x2D, 0x00, 0x00, 0x3A, 0x00, 0x00]);
    lex_body.extend_from_slice(&[0x41, 0x01, 0x0B]);

    assemble(
        &data,
        &TYPES,
        &[],
        &[
            (0, 0, name_body),
            (0, 0, count_body),
            (1, 0, command_body),
            (4, 0, vec![0x0B]),
            (0, 0, in_body),
            (0, 0, out_body),
            (2, 0, lex_body),
        ],
        &[
            (abi::EXPORT_NAME, 0),
            (abi::EXPORT_COMMAND_COUNT, 1),
            (abi::EXPORT_COMMAND_NAME, 2),
            (abi::EXPORT_RUN, 3),
            (abi::EXPORT_LEX_IN, 4),
            (abi::EXPORT_LEX_OUT, 5),
            (abi::EXPORT_LEX, 6),
        ],
    )
}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugins() -> Plugins {
        let bridge = Rc::new(RefCell::new(Bridge::default()));
        let host = DocumentHost::new(Rc::clone(&bridge));
        let plugin = Plugin::load(&fixture::module(), "test", Box::new(host)).unwrap();
        Plugins {
            entries: vec![Entry {
                name: "Test".to_string(),
                path: PathBuf::from("test.wasm"),
                commands: vec!["Uppercase".to_string(), "Log".to_string()],
                loaded: Some(Loaded { plugin, bridge }),
                checked: Rc::new(RefCell::new(vec![false; 2])),
            }],
            failures: Vec::new(),
            world: Rc::default(),
        }
    }

    #[test]
    fn a_plugin_lists_its_commands() {
        let plugins = plugins();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins.available(), 1);
        assert_eq!(
            plugins.inventory()[0].commands,
            vec!["Uppercase".to_string(), "Log".to_string()]
        );
    }

    #[test]
    fn a_command_that_replaces_the_text_reports_it() {
        let mut plugins = plugins();
        let outcome = plugins.run(0, 0, &doc("original", 3, (3, 3))).unwrap();
        assert_eq!(outcome.text.as_deref(), Some("REPLACED"));
        assert!(outcome.log.is_empty());
    }

    #[test]
    fn a_command_that_only_logs_leaves_the_text_alone() {
        let mut plugins = plugins();
        let outcome = plugins.run(0, 1, &doc("original", 3, (3, 3))).unwrap();
        assert_eq!(outcome.text, None);
        assert_eq!(outcome.log, vec!["REPLACED"]);
    }

    /// The plugins cell around the one-command status fixture.
    fn status_plugins() -> Plugins {
        let bridge = Rc::new(RefCell::new(Bridge::default()));
        let host = DocumentHost::new(Rc::clone(&bridge));
        let plugin = Plugin::load(&fixture::status_module(), "test", Box::new(host)).unwrap();
        Plugins {
            entries: vec![Entry {
                name: "Test".to_string(),
                path: PathBuf::from("status.wasm"),
                commands: vec!["Status".to_string()],
                loaded: Some(Loaded { plugin, bridge }),
                checked: Rc::new(RefCell::new(vec![false; 1])),
            }],
            failures: Vec::new(),
            world: Rc::default(),
        }
    }

    #[test]
    fn a_command_that_writes_the_status_field_reports_it() {
        let mut plugins = status_plugins();
        let outcome = plugins.run(0, 0, &doc("original", 3, (3, 3))).unwrap();
        assert_eq!(outcome.status.as_deref(), Some("READY"));
        // And it is only the field: a status is not an edit and not a log line.
        assert_eq!(outcome.text, None);
        assert_eq!(outcome.caret, None);
        assert!(outcome.log.is_empty());
    }

    #[test]
    fn a_read_only_document_refuses_the_change() {
        let mut plugins = plugins();
        let outcome = plugins.run(0, 0, &read_only("original")).unwrap();
        assert_eq!(outcome.text, None);
    }

    #[test]
    fn the_bridge_is_reset_between_commands() {
        let mut plugins = plugins();
        plugins.run(0, 0, &doc("first", 0, (0, 0))).unwrap();
        let outcome = plugins.run(0, 1, &doc("second", 0, (0, 0))).unwrap();
        assert_eq!(outcome.text, None);
        assert_eq!(outcome.log, vec!["REPLACED"]);
    }

    #[test]
    fn a_missing_plugin_is_reported() {
        let mut plugins = plugins();
        assert!(matches!(
            plugins.run(9, 0, &doc("", 0, (0, 0))),
            Err(Error::Host(_))
        ));
    }

    /// A fresh folder, so each test's plugins are its own.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn installing_a_plugin_copies_it_into_a_folder_it_makes() {
        let from = folder("npp-install-source");
        let source = from.join("half-width.wasm");
        std::fs::write(&source, fixture::module()).expect("the module");
        let into = std::env::temp_dir().join("npp-install-plugins");
        let _ = std::fs::remove_dir_all(&into);
        let target = install(&source, &into).expect("the copy");
        assert_eq!(target, into.join("half-width.wasm"));
        assert_eq!(std::fs::read(&target).expect("the copy"), fixture::module());
        // And the folder that was not there is now the list of one plugin.
        let plugins = Plugins::discover(&into);
        assert_eq!(plugins.available(), 1);
        let _ = std::fs::remove_dir_all(&from);
        let _ = std::fs::remove_dir_all(&into);
    }

    #[test]
    fn installing_a_file_that_is_not_there_is_refused_by_name() {
        let into = std::env::temp_dir().join("npp-install-missing");
        let said = install(Path::new("/nonexistent/gone.wasm"), &into)
            .expect_err("no such file");
        assert_eq!(said, "No such file: /nonexistent/gone.wasm");
    }

    #[test]
    fn a_missing_directory_loads_nothing() {
        let plugins = Plugins::discover(Path::new("/nonexistent/plugins"));
        assert!(plugins.is_empty());
        assert_eq!(plugins.available(), 0);
        assert!(plugins.failures().is_empty());
    }

    #[test]
    fn a_broken_file_is_recorded_rather_than_skipped() {
        let dir = folder("npp-plugin-test-broken");
        std::fs::write(dir.join("broken.wasm"), b"not a module").unwrap();
        let plugins = Plugins::discover(&dir);
        assert!(plugins.is_empty());
        assert_eq!(plugins.failures().len(), 1);
        assert!(plugins.failures()[0].1.contains("WebAssembly"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_of_plugins_lists_in_name_order() {
        let dir = folder("npp-plugin-test-order");
        std::fs::write(dir.join("b.wasm"), fixture::module()).unwrap();
        std::fs::write(dir.join("a.wasm"), fixture::module()).unwrap();
        std::fs::write(dir.join("notes.txt"), b"ignored").unwrap();
        let plugins = Plugins::discover(&dir);
        assert_eq!(plugins.available(), 2);
        assert!(plugins.failures().is_empty());
        // The scan keeps the folder order and nothing of the modules.
        let files: Vec<String> = plugins
            .inventory()
            .into_iter()
            .map(|entry| entry.file)
            .collect();
        assert_eq!(files, vec!["a.wasm", "b.wasm"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovery_leaves_every_plugin_switched_off() {
        let dir = folder("npp-plugin-test-off");
        std::fs::write(dir.join("one.wasm"), fixture::module()).unwrap();
        std::fs::write(dir.join("two.wasm"), fixture::module()).unwrap();
        let plugins = Plugins::discover(&dir);
        assert_eq!(plugins.available(), 2);
        // Installed, named, with its command names, and not running: the scan
        // reads the module only far enough to fill in the row.
        assert_eq!(plugins.len(), 0);
        assert!(plugins.names().is_empty());
        let inventory = plugins.inventory();
        assert!(inventory.iter().all(|entry| !entry.enabled));
        assert!(inventory
            .iter()
            .all(|entry| entry.commands == vec!["Uppercase", "Log"]));
        assert!(inventory.iter().all(|entry| entry.name == "Test"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_a_plugin_on_makes_its_commands_runnable() {
        let dir = folder("npp-plugin-test-enable");
        std::fs::write(dir.join("a.wasm"), fixture::module()).unwrap();
        std::fs::write(dir.join("b.wasm"), fixture::module()).unwrap();
        let mut plugins = Plugins::discover(&dir);
        assert_eq!(plugins.enable(1).as_deref(), Ok("Test"));
        assert_eq!(plugins.len(), 1);
        // The plugin index is the folder index, so switching the first one on
        // does not shift the second one's commands.
        let inventory = plugins.inventory();
        assert!(inventory[1].enabled);
        assert!(!inventory[0].enabled);
        assert_eq!(inventory[1].commands, vec!["Uppercase", "Log"]);
        let outcome = plugins.run(1, 0, &doc("original", 0, (0, 0))).unwrap();
        assert_eq!(outcome.text.as_deref(), Some("REPLACED"));
        assert_eq!(plugins.enable(1).as_deref(), Ok("Test"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_document_larger_than_a_plugin_can_hold_is_refused_in_words() {
        // The cap is sixteen mebibytes, and every example plugin starts by
        // reading the whole document into its own memory: what a reader with a
        // twenty-megabyte file saw was "the plugin read or wrote outside its
        // memory", which is the editor's limit reported as the plugin's mistake.
        let dir = folder("npp-plugin-test-large");
        std::fs::write(dir.join("a.wasm"), fixture::module()).unwrap();
        let mut plugins = Plugins::discover(&dir);
        plugins.enable(0).unwrap();
        let capacity = crate::wasm::exec::PAGE * crate::wasm::exec::MAX_PAGES as usize;
        // One byte over the whole memory: not a plugin's document.
        let huge = "a".repeat(capacity + 1);
        let error = plugins.run(0, 0, &doc(&huge, 0, (0, 0))).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("cannot be handed over"),
            "the plugin was blamed for the editor's cap: {message}"
        );
        assert!(message.contains(&format!("{capacity}")), "{message}");
        // A document that fits still runs, so the test is about the cap and not
        // about plugins having stopped working.
        let outcome = plugins.run(0, 0, &doc("original", 0, (0, 0))).unwrap();
        assert_eq!(outcome.text.as_deref(), Some("REPLACED"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_command_of_a_switched_off_plugin_is_refused() {
        let dir = folder("npp-plugin-test-refused");
        std::fs::write(dir.join("a.wasm"), fixture::module()).unwrap();
        let mut plugins = Plugins::discover(&dir);
        assert!(matches!(
            plugins.run(0, 0, &doc("", 0, (0, 0))),
            Err(Error::Host(message)) if message.contains("switched off")
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabling_a_plugin_takes_its_commands_away() {
        let mut plugins = plugins();
        assert_eq!(plugins.names(), vec!["Test".to_string()]);
        assert_eq!(plugins.disable(0).as_deref(), Some("Test"));
        // Installed but not running: the row stays, and the commands it would
        // add are still named, because the file they come from is still there.
        assert_eq!(plugins.available(), 1);
        assert_eq!(plugins.len(), 0);
        let inventory = plugins.inventory();
        assert!(!inventory[0].enabled);
        assert_eq!(inventory[0].commands, vec!["Uppercase", "Log"]);
        // The manager's cursor is a click behind the state, so an index that is
        // already off has to answer rather than panic.
        assert_eq!(plugins.disable(0), None);
        assert_eq!(plugins.disable(7), None);
    }

    #[test]
    fn a_plugin_switched_off_is_read_back_from_its_file() {
        let dir = folder("npp-plugin-test-reenable");
        let path = dir.join("test.wasm");
        std::fs::write(&path, fixture::module()).unwrap();
        let mut plugins = Plugins::discover(&dir);
        assert_eq!(plugins.enable(0).as_deref(), Ok("Test"));
        assert_eq!(plugins.len(), 1);

        assert_eq!(plugins.disable(0).as_deref(), Some("Test"));
        assert_eq!(plugins.len(), 0);
        assert_eq!(plugins.enable(0).as_deref(), Ok("Test"));
        assert_eq!(plugins.len(), 1);
        assert!(plugins.inventory()[0].enabled);
        assert_eq!(plugins.inventory()[0].commands, vec!["Uppercase", "Log"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plugin_whose_file_is_gone_stays_switched_off() {
        let dir = folder("npp-plugin-test-gone");
        let path = dir.join("test.wasm");
        std::fs::write(&path, fixture::module()).unwrap();
        let mut plugins = Plugins::discover(&dir);
        assert_eq!(plugins.enable(0).as_deref(), Ok("Test"));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(plugins.disable(0).as_deref(), Some("Test"));

        // Still offered, because the file may be put back.
        assert!(plugins.enable(0).is_err());
        assert_eq!(plugins.len(), 0);
        assert!(!plugins.inventory()[0].enabled);
        assert_eq!(plugins.failures().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_on_a_plugin_that_is_already_running_is_not_an_error() {
        let mut plugins = plugins();
        assert_eq!(plugins.enable(0).as_deref(), Ok("Test"));
        assert_eq!(plugins.len(), 1);
    }

    #[test]
    fn the_saved_names_switch_on_only_what_is_installed() {
        let dir = folder("npp-plugin-test-saved");
        std::fs::write(dir.join("a.wasm"), fixture::module()).unwrap();
        std::fs::write(dir.join("b.wasm"), fixture::module()).unwrap();
        let mut plugins = Plugins::discover(&dir);
        // A name that names nothing -- a deleted or renamed plugin -- is not an
        // error: the settings file is allowed to be out of date.
        let saved = vec!["Test".to_string(), "Gone".to_string()];
        assert_eq!(plugins.enable_saved(&saved), 2);
        assert_eq!(plugins.len(), 2);
        assert!(plugins.knows("Test"));
        assert!(!plugins.knows("Gone"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_inventory_names_the_file_behind_each_plugin() {
        let dir = folder("npp-plugin-test-inventory");
        std::fs::write(dir.join("npp_test.wasm"), fixture::module()).unwrap();
        let plugins = Plugins::discover(&dir);
        assert_eq!(
            plugins.inventory(),
            vec![Inventory {
                name: "Test".to_string(),
                file: "npp_test.wasm".to_string(),
                enabled: false,
                commands: vec!["Uppercase".to_string(), "Log".to_string()],
                checked: vec![false, false],
            }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A context over `text`, with the caret and selection in bytes.
    fn doc(text: &str, caret: usize, selection: (usize, usize)) -> Context<'_> {
        Context {
            text,
            caret,
            selection,
            read_only: false,
        }
    }

    fn read_only(text: &str) -> Context<'_> {
        Context {
            text,
            caret: 0,
            selection: (0, 0),
            read_only: true,
        }
    }

    /// A list of running plugins, each with its own bridge and check state, and
    /// one world shared by all of them the way the shell shares it.
    ///
    /// Built the way `enable` builds one, so a test that reads the session
    /// through a plugin is reading the same wiring the editor uses.
    fn plugins_over(entries: &[(&str, Vec<u8>)]) -> Plugins {
        let mut plugins = Plugins::default();
        for (name, bytes) in entries {
            let bridge = Rc::new(RefCell::new(Bridge::default()));
            let checked = Rc::new(RefCell::new(Vec::new()));
            let host = DocumentHost::hosting(
                Rc::clone(&bridge),
                Rc::new(entries.iter().map(|(one, _)| one.to_string()).collect()),
                Rc::clone(&plugins.world),
                Rc::clone(&checked),
            );
            let plugin = Plugin::load(bytes, name, Box::new(host)).expect("loads");
            checked.borrow_mut().resize(plugin.commands().len(), false);
            let commands = plugin.commands().to_vec();
            plugins.entries.push(Entry {
                name: name.to_string(),
                path: PathBuf::from(format!("{name}.wasm")),
                commands,
                loaded: Some(Loaded { plugin, bridge }),
                checked,
            });
        }
        plugins
    }

    /// A host over the document in `context`, and the bridge behind it.
    fn host(context: &Context) -> (DocumentHost, Rc<RefCell<Bridge>>) {
        let cell = Rc::new(RefCell::new(Bridge::new(context)));
        (DocumentHost::new(Rc::clone(&cell)), cell)
    }

    /// Calls one host function with integer arguments and an empty memory.
    fn call(host: &mut DocumentHost, name: &str, args: &[i32]) -> i32 {
        call_with(host, name, args, "")
    }

    /// Calls one host function, with `payload` written at the start of memory.
    fn call_with(host: &mut DocumentHost, name: &str, args: &[i32], payload: &str) -> i32 {
        let args: Vec<Value> = args.iter().copied().map(Value::I32).collect();
        let mut memory = vec![0u8; payload.len().max(64)];
        memory[..payload.len()].copy_from_slice(payload.as_bytes());
        match host.call(name, &args, &mut memory) {
            Ok(value) => value.and_then(|v| v.as_i32()).unwrap_or(-7),
            Err(error) => panic!("{name}: {error}"),
        }
    }

    #[test]
    fn a_plugin_can_write_the_status_field_and_give_it_back() {
        let context = doc("hello", 0, (0, 0));
        let (mut host, bridge) = host(&context);
        assert_eq!(bridge.borrow().status, None, "the field starts untouched");
        call_with(&mut host, abi::STATUS, &[0, 5], "hello");
        assert_eq!(bridge.borrow().status.as_deref(), Some("hello"));
        // The empty call is the plugin taking its field back, and it arrives as
        // an empty string rather than nothing: the two are different promises,
        // and the shell is what decides the slot is gone.
        call_with(&mut host, abi::STATUS, &[0, 0], "");
        assert_eq!(bridge.borrow().status.as_deref(), Some(""));
        // The log is the other promise: it appends, and it does not touch the
        // field.
        call_with(&mut host, abi::LOG, &[0, 5], "hello");
        assert_eq!(bridge.borrow().log, ["hello"]);
        assert_eq!(bridge.borrow().status.as_deref(), Some(""));
    }

    /// A plugin list built by hand, so a test can run two plugins against each
    /// other without writing two files: each entry is `(name, module)`, and
    /// `peers` is what each host is told is installed.
    fn running(entries: &[(&str, Vec<u8>)], peers: &[&str]) -> Plugins {
        let peers: Rc<Vec<String>> = Rc::new(peers.iter().map(|name| name.to_string()).collect());
        let mut plugins = Plugins::default();
        for (name, bytes) in entries {
            let bridge = Rc::new(RefCell::new(Bridge::default()));
            let host = DocumentHost::with_peers(Rc::clone(&bridge), Rc::clone(&peers));
            let plugin = Plugin::load(bytes, name, Box::new(host)).expect("loads");
            let commands = plugin.commands().to_vec();
            plugins.entries.push(Entry {
                name: name.to_string(),
                path: PathBuf::from(format!("{name}.wasm")),
                loaded: Some(Loaded { plugin, bridge }),
                checked: Rc::new(RefCell::new(vec![false; commands.len()])),
                commands,
            });
        }
        plugins
    }

    #[test]
    fn send_answers_whether_a_plugin_by_that_name_is_installed() {
        let context = doc("hello", 0, (0, 0));
        let cell = Rc::new(RefCell::new(Bridge::new(&context)));
        let peers: Rc<Vec<String>> = Rc::new(vec!["Peer".to_string()]);
        let mut host = DocumentHost::with_peers(Rc::clone(&cell), peers);
        // Two strings in one memory: the target at 0, the payload at 4.
        assert_eq!(
            call_with(&mut host, abi::SEND, &[0, 4, 4, 4], "PeerPing"),
            0,
            "a name that is installed is accepted"
        );
        assert_eq!(
            cell.borrow().outbox,
            [("Peer".to_string(), "Ping".to_string())],
            "accepted is queued, not delivered: the command is still running"
        );
        // A name nobody has is refused, which is what tells a sender to stop.
        assert_eq!(
            call_with(&mut host, abi::SEND, &[0, 4, 4, 4], "NopePing"),
            1
        );
        assert_eq!(cell.borrow().outbox.len(), 1, "a refusal queues nothing");
    }

    #[test]
    fn a_plugin_that_is_not_handling_a_message_reads_nothing_rather_than_failing() {
        let context = doc("hello", 0, (0, 0));
        let (mut host, _) = host(&context);
        assert_eq!(call(&mut host, abi::MSG_LEN, &[]), 0);
        assert_eq!(call_with(&mut host, abi::MSG_READ, &[0, 0, 8], "01234567"), 0);
        assert_eq!(call_with(&mut host, abi::MSG_FROM, &[0, 8], "01234567"), 0);
    }

    #[test]
    fn a_message_reaches_the_plugin_it_names() {
        let mut plugins = running(
            &[
                ("Sender", fixture::sender_module("Peer", "hello")),
                ("Peer", fixture::handler_module("Peer", "")),
            ],
            &["Sender", "Peer"],
        );
        let outcome = plugins.run(0, 0, &doc("text", 0, (0, 0))).expect("runs");
        // The handler logs who spoke and then what was said, and both land in
        // the log the command answers with: the sender's own log is empty.
        assert_eq!(outcome.log, ["Sender", "hello"]);
        // A message is a notification, not a command: the handler's document is
        // the command's, and what it edits is dropped.
        assert_eq!(outcome.text, None);
    }

    #[test]
    fn a_message_to_a_plugin_that_is_switched_off_is_dropped_with_a_line() {
        let mut plugins = running(
            &[("Sender", fixture::sender_module("Peer", "hello"))],
            &["Sender", "Peer"],
        );
        // Installed but not running: `send` accepted the name, and the delivery
        // is what finds out there is nothing behind it.
        plugins.entries.push(Entry {
            name: "Peer".to_string(),
            path: PathBuf::from("Peer.wasm"),
            commands: vec!["Ping".to_string()],
            loaded: None,
            checked: Rc::new(RefCell::new(vec![false; 1])),
        });
        let outcome = plugins.run(0, 0, &doc("text", 0, (0, 0))).expect("runs");
        assert!(
            outcome
                .log
                .iter()
                .any(|line| line.contains("`Peer` is switched off")),
            "{:?}",
            outcome.log
        );
    }

    #[test]
    fn a_plugin_with_no_message_handler_is_reported_and_the_command_still_works() {
        let mut plugins = running(
            &[
                ("Sender", fixture::sender_module("Test", "hello")),
                ("Test", fixture::module()),
            ],
            &["Sender", "Test"],
        );
        let outcome = plugins.run(0, 0, &doc("text", 0, (0, 0))).expect("runs");
        assert!(
            outcome
                .log
                .iter()
                .any(|line| line.contains("has no message handler")),
            "{:?}",
            outcome.log
        );
    }

    #[test]
    fn a_broadcast_reaches_every_running_plugin_and_says_nothing_about_the_rest() {
        let mut plugins = running(
            &[
                ("A", fixture::handler_module("A", "")),
                ("Test", fixture::module()),
            ],
            &["A", "Test"],
        );
        let log = plugins.broadcast(&doc("text", 0, (0, 0)), "A.script=x");
        // The sender is empty, because a launch argument comes from the user and
        // not from a plugin, and that is how a handler tells the two apart.
        assert_eq!(log, ["", "A.script=x"]);
        // The plugin with no handler says nothing, and nothing is said about it:
        // a launch argument handed to twenty plugins is not twenty failures.
        assert!(!log.iter().any(|line| line.contains("handler")), "{log:?}");
    }

    #[test]
    fn two_plugins_answering_each_other_stop_at_the_depth_cap() {
        let mut plugins = running(
            &[
                ("A", fixture::handler_module("A", "B")),
                ("B", fixture::handler_module("B", "A")),
            ],
            &["A", "B"],
        );
        let log = plugins.broadcast(&doc("text", 0, (0, 0)), "start");
        assert!(
            log.iter()
                .any(|line| line.contains(&format!("the chain is {MAX_DEPTH} plugins deep"))),
            "{log:?}"
        );
        // Every hop before the cap was delivered, and the cap is what stopped it.
        // Two plugins answer at every level, and the eighth is where the chain
        // is cut: seven levels of "again" between the first word and the cap.
        let hops = log.iter().filter(|line| line.as_str() == "again").count();
        assert_eq!(hops, 2 * (MAX_DEPTH - 1), "{log:?}");
    }

    #[test]
    fn a_caret_move_is_reported() {
        let context = doc("hello", 1, (1, 1));
        let (mut host, bridge) = host(&context);
        call(&mut host, abi::SET_CARET, &[4]);
        let bridge = bridge.borrow();
        assert_eq!(bridge.caret, 4);
        assert!(bridge.caret_moved);
        assert!(!bridge.changed);
    }

    #[test]
    fn a_selection_can_be_set_and_read_back() {
        let context = doc("hello world", 0, (0, 0));
        let (mut host, bridge) = host(&context);
        // The arguments arrive the other way round, as a drag backwards would.
        call(&mut host, abi::SET_SEL, &[11, 6]);
        assert_eq!(bridge.borrow().selection, (6, 11));
        assert!(bridge.borrow().selection_moved);
        assert_eq!(call(&mut host, abi::SEL_START, &[]), 6);
        assert_eq!(call(&mut host, abi::SEL_END, &[]), 11);
    }

    #[test]
    fn a_selection_never_starts_inside_a_character() {
        let text = "e\u{301}x";
        let context = doc(text, 0, (0, 0));
        let (mut host, bridge) = host(&context);
        call(&mut host, abi::SET_SEL, &[2, 3]);
        // Offset 2 is the second byte of the accent, so the start falls back to
        // 1 rather than splitting the character.
        assert_eq!(bridge.borrow().selection, (1, 3));
    }

    #[test]
    fn a_range_is_replaced_and_the_rest_is_kept() {
        let context = doc("hello world", 0, (0, 0));
        let (mut host, bridge) = host(&context);
        let code = call_with(&mut host, abi::TEXT_REPLACE_RANGE, &[6, 5, 0, 5], "there");
        assert_eq!(code, 0);
        assert_eq!(bridge.borrow().text, "hello there");
    }

    #[test]
    fn a_range_may_be_empty_or_past_the_end() {
        let context = doc("hello", 0, (0, 0));
        let (mut host, bridge) = host(&context);
        // An empty range is an insert at that offset.
        call_with(&mut host, abi::TEXT_REPLACE_RANGE, &[5, 0, 0, 1], "!");
        assert_eq!(bridge.borrow().text, "hello!");
        // A range running past the end stops at the end instead of panicking.
        call_with(&mut host, abi::TEXT_REPLACE_RANGE, &[0, 99, 0, 1], "H");
        assert_eq!(bridge.borrow().text, "H");
    }

    #[test]
    fn a_read_only_document_refuses_a_range_replacement() {
        let context = read_only("hello");
        let (mut host, bridge) = host(&context);
        let code = call_with(&mut host, abi::TEXT_REPLACE_RANGE, &[0, 5, 0, 1], "x");
        assert_eq!(code, 1);
        assert_eq!(bridge.borrow().text, "hello");
        assert!(!bridge.borrow().changed);
    }

    #[test]
    fn line_offsets_count_bytes_not_characters() {
        // Two lines: "é" is two bytes, and the second line ends in CRLF.
        let text = "\u{e9}\nbc\r\nz";
        let context = doc(text, 0, (0, 0));
        let (mut host, _bridge) = host(&context);
        assert_eq!(call(&mut host, abi::LINE_COUNT, &[]), 3);
        assert_eq!(call(&mut host, abi::LINE_START, &[0]), 0);
        assert_eq!(call(&mut host, abi::LINE_START, &[1]), 3);
        assert_eq!(call(&mut host, abi::LINE_START, &[2]), 7);
        assert_eq!(call(&mut host, abi::LINE_LEN, &[0]), 2);
        // The carriage return is not part of the line.
        assert_eq!(call(&mut host, abi::LINE_LEN, &[1]), 2);
        assert_eq!(call(&mut host, abi::LINE_LEN, &[2]), 1);
        assert_eq!(call(&mut host, abi::LINE_OF_POS, &[0]), 0);
        assert_eq!(call(&mut host, abi::LINE_OF_POS, &[3]), 1);
        assert_eq!(call(&mut host, abi::LINE_OF_POS, &[7]), 2);
    }

    #[test]
    fn every_line_question_answers_the_same_after_the_index_is_built() {
        // The index answers from the second question on, so the same questions
        // have to give the same answers before and after it exists -- and the
        // text below has every shape that could tell them apart: a CRLF ending,
        // a last line with no terminator, and a blank line in the middle.
        let context = doc("ab\r\ncd\n\nef", 0, (0, 0));
        let (mut host, _bridge) = host(&context);
        let mut answers = Vec::new();
        for _round in 0..3 {
            let mut round = Vec::new();
            round.push(call(&mut host, abi::LINE_COUNT, &[]));
            for line in 0..4 {
                round.push(call(&mut host, abi::LINE_START, &[line]));
                round.push(call(&mut host, abi::LINE_LEN, &[line]));
            }
            for at in 0..9 {
                round.push(call(&mut host, abi::LINE_OF_POS, &[at]));
            }
            answers.push(round);
        }
        assert_eq!(answers[0], answers[1], "the index changed an answer");
        assert_eq!(answers[0], answers[2], "the index changed an answer");
        // And the answers themselves, so a change that made both rounds wrong
        // together would still be caught.
        assert_eq!(answers[0][0], 4, "four lines");
        assert_eq!(&answers[0][1..3], &[0, 2], "line 0 is `ab`, two bytes, at 0");
        assert_eq!(&answers[0][3..5], &[4, 2], "line 1 is `cd`, two bytes, at 4");
        assert_eq!(&answers[0][5..7], &[7, 0], "line 2 is empty, at 7");
        assert_eq!(&answers[0][7..9], &[8, 2], "line 3 is `ef`, at 8");
        assert_eq!(&answers[0][9..11], &[0, 0], "byte 0 and 1 are line 0");
        // Byte 3 is the `\n` that ends line 0, so it belongs to line 0; byte 7
        // is the terminator of the empty third line.
        assert_eq!(answers[0][12], 0, "byte 3 is the end of line 0");
        assert_eq!(answers[0][16], 2, "byte 7 ends the empty line");
        assert_eq!(answers[0][17], 3, "byte 8 is line 3");
    }

    #[test]
    fn a_plugin_that_writes_the_text_gets_the_index_for_what_it_wrote() {
        // The index is of the text it was built for, so a write has to throw it
        // away: a plugin that replaces the document and then asks about lines
        // must be answered about what it wrote.
        let context = doc("one\ntwo\nthree", 0, (0, 0));
        let (mut host, _bridge) = host(&context);
        assert_eq!(call(&mut host, abi::LINE_COUNT, &[]), 3);
        assert_eq!(call(&mut host, abi::LINE_START, &[2]), 8);
        // The payload sits at the start of the plugin's memory, so the two
        // arguments are its offset and its length.
        let written = call_with(&mut host, abi::TEXT_REPLACE, &[0, 7], "a\nb\nc\nd");
        assert_eq!(written, 0, "the write landed");
        assert_eq!(call(&mut host, abi::LINE_COUNT, &[]), 4, "the old count");
        assert_eq!(call(&mut host, abi::LINE_START, &[3]), 6, "the old offsets");
    }

    #[test]
    fn an_event_is_refused_a_document_a_plugin_cannot_hold() {
        // A document bigger than the plugin's whole memory cannot be handed over,
        // and `run` already says so for a command. An event says it too, rather
        // than calling a plugin whose first read would run out of room and be
        // blamed for the editor's own ceiling.
        let mut over = plugins();
        let big = "x".repeat(Plugins::capacity() + 1);
        let log = over.notify(&doc(&big, 0, (0, 0)), Notify::BufferActivated);
        let said = log.join("\n");
        assert!(
            said.contains("was not told about"),
            "an oversized document was handed over anyway: {said:?}"
        );
        // And a document that does fit is still told, with no complaint.
        let mut fits = plugins();
        let log = fits.notify(&doc("hello", 0, (0, 0)), Notify::BufferActivated);
        assert!(
            !log.join("\n").contains("was not told about"),
            "{log:?}"
        );
    }

    #[test]
    fn an_empty_document_has_one_line_and_no_offsets() {
        let context = doc("", 0, (0, 0));
        let (mut host, _bridge) = host(&context);
        assert_eq!(call(&mut host, abi::LINE_COUNT, &[]), 1);
        assert_eq!(call(&mut host, abi::LINE_START, &[0]), 0);
        assert_eq!(call(&mut host, abi::LINE_LEN, &[0]), 0);
        assert_eq!(call(&mut host, abi::LINE_OF_POS, &[0]), 0);
    }

    #[test]
    fn a_line_past_the_last_is_the_end_of_the_document() {
        let context = doc("a\nb", 0, (0, 0));
        let (mut host, _bridge) = host(&context);
        // Past the last line there is no line to answer with, so the offsets
        // pin to the end rather than wrapping back to the start.
        assert_eq!(call(&mut host, abi::LINE_START, &[9]), 3);
        assert_eq!(call(&mut host, abi::LINE_LEN, &[9]), 0);
    }

    #[test]
    fn a_line_ending_in_a_newline_has_a_final_empty_line() {
        let context = doc("a\nb\n", 0, (0, 0));
        let (mut host, _bridge) = host(&context);
        assert_eq!(call(&mut host, abi::LINE_COUNT, &[]), 3);
        assert_eq!(call(&mut host, abi::LINE_START, &[2]), 4);
        assert_eq!(call(&mut host, abi::LINE_LEN, &[2]), 0);
    }

    #[test]
    fn a_settings_line_names_the_plugin_it_switches_on() {
        assert_eq!(enabled_line("plugin JSON"), Some("JSON"));
        // A name with spaces, and whitespace that came from a hand edit.
        assert_eq!(enabled_line("plugin  Half Width  "), Some("Half Width"));
        // A keyword without a value says nothing, and a different keyword is
        // not this one however it starts.
        assert_eq!(enabled_line("plugin"), None);
        assert_eq!(enabled_line("plugin   "), None);
        assert_eq!(enabled_line("plugins JSON"), None);
        assert_eq!(enabled_line("# plugin JSON"), None);
        assert_eq!(enabled_line("theme dark"), None);
    }

    #[test]
    fn a_boundary_is_floored_to_a_character() {
        // "e" with an acute is two bytes, so offset 2 is inside it.
        let text = "e\u{301}x";
        assert_eq!(floor_boundary(text, 1), 1);
        assert_eq!(floor_boundary(text, 2), 1);
        assert_eq!(floor_boundary(text, 3), 3);
        assert_eq!(floor_boundary(text, 99), 4);
    }

    #[test]
    fn a_negative_offset_is_clamped_to_zero() {
        assert_eq!(offset(-5), 0);
        assert_eq!(offset(7), 7);
    }

    #[test]
    fn reading_past_the_end_of_memory_is_refused() {
        assert_eq!(slice(&[0u8; 4], 2, 4), Err(Error::OutOfBounds));
        assert_eq!(slice(&[0u8; 4], 0, 4), Ok(&[0u8; 4][..]));
    }

    // ---- the six plugin-ABI rows, one block each -------------------------

    /// A host that can reach a session, with `checked` sized for `commands`.
    fn hosted(
        context: &Context,
        documents: &[(&str, &str)],
        config: Option<&str>,
        commands: usize,
    ) -> (DocumentHost, Rc<RefCell<Bridge>>) {
        let bridge = Rc::new(RefCell::new(Bridge::new(context)));
        let world = Rc::new(RefCell::new(World {
            documents: documents
                .iter()
                .map(|(path, text)| OpenDoc {
                    path: path.to_string(),
                    text: text.to_string(),
                })
                .collect(),
            config: config.map(PathBuf::from),
            menu: vec!["Save".to_string(), "Close".to_string()],
        }));
        let host = DocumentHost::hosting(
            Rc::clone(&bridge),
            Rc::new(Vec::new()),
            world,
            Rc::new(RefCell::new(vec![false; commands])),
        );
        (host, bridge)
    }

    #[test]
    fn a_notification_is_handed_to_every_plugin_that_listens() {
        let mut plugins = plugins_over(&[
            ("Notified", fixture::notified_module()),
            ("Test", fixture::module()),
        ]);
        // `Test` has no handler and is passed over without a word: listening is
        // opt-in, and a list that complained about every silent plugin would
        // bury the one that answered.
        assert_eq!(
            plugins.notify(&doc("x", 0, (0, 0)), Notify::Ready),
            vec!["Ready"]
        );
        // The code is the argument, so the other branch is a different event.
        assert_eq!(
            plugins.notify(&doc("x", 0, (0, 0)), Notify::FileSaved),
            vec!["Else"]
        );
    }

    #[test]
    fn a_notification_nobody_listens_to_says_nothing() {
        let mut plugins = plugins_over(&[("Test", fixture::module())]);
        assert!(plugins.notify(&doc("x", 0, (0, 0)), Notify::Shutdown).is_empty());
    }

    #[test]
    fn a_switched_off_plugin_is_not_told_anything() {
        let mut plugins = plugins_over(&[("Notified", fixture::notified_module())]);
        plugins.disable(0);
        assert!(plugins.notify(&doc("x", 0, (0, 0)), Notify::Ready).is_empty());
    }

    #[test]
    fn a_panel_outlives_the_command_that_opened_it() {
        let mut plugins = plugins_over(&[("Panels", fixture::panel_module())]);
        let outcome = plugins.run(0, 0, &doc("text", 0, (0, 0))).unwrap();
        assert_eq!(
            outcome.panels,
            vec![PluginPanel {
                title: "Things".to_string(),
                text: "one".to_string(),
                open: true,
            }]
        );
        // The second command never opens anything: it writes to the panel the
        // first one made, which is only there because a panel is not scratch.
        let outcome = plugins.run(0, 1, &doc("text", 0, (0, 0))).unwrap();
        assert_eq!(outcome.panels.len(), 1);
        assert_eq!(outcome.panels[0].text, "two");
        assert_eq!(plugins.panels(), outcome.panels);
    }

    #[test]
    fn a_panel_is_addressed_by_the_handle_it_was_given() {
        let context = doc("", 0, (0, 0));
        let (mut host, bridge) = host(&context);
        assert_eq!(call_with(&mut host, abi::PANEL_ADD, &[0, 4], "Logs"), 0);
        assert_eq!(bridge.borrow().panels[0].title, "Logs");
        assert!(bridge.borrow().panels[0].text.is_empty());
        assert_eq!(call_with(&mut host, abi::PANEL_TEXT, &[0, 0, 3], "abc"), 0);
        assert_eq!(bridge.borrow().panels[0].text, "abc");
        assert_eq!(call_with(&mut host, abi::PANEL_TITLE, &[0, 0, 4], "Name"), 0);
        assert_eq!(bridge.borrow().panels[0].title, "Name");
        // A second panel is a second handle, and the first one still answers
        // for itself.
        assert_eq!(call_with(&mut host, abi::PANEL_ADD, &[0, 4], "More"), 1);
        assert_eq!(call_with(&mut host, abi::PANEL_TEXT, &[1, 0, 3], "xyz"), 0);
        assert_eq!(bridge.borrow().panels[0].text, "abc");
    }

    #[test]
    fn a_closed_panel_keeps_its_slot_and_answers_no_more() {
        let context = doc("", 0, (0, 0));
        let (mut host, bridge) = host(&context);
        call_with(&mut host, abi::PANEL_ADD, &[0, 4], "One!");
        call_with(&mut host, abi::PANEL_ADD, &[0, 4], "Two!");
        assert_eq!(call(&mut host, abi::PANEL_CLOSE, &[0]), 0);
        // The handle is refused rather than reused by accident, and the panel
        // after it has not moved: closing the first is not a shift.
        assert_eq!(call_with(&mut host, abi::PANEL_TEXT, &[0, 0, 3], "abc"), 1);
        assert_eq!(call(&mut host, abi::PANEL_CLOSE, &[0]), 1);
        assert!(!bridge.borrow().panels[0].open);
        assert!(bridge.borrow().panels[1].open);
        // The slot is what the next one takes, so a plugin that opens and
        // closes in a loop never runs out.
        assert_eq!(call_with(&mut host, abi::PANEL_ADD, &[0, 4], "New!"), 0);
        assert_eq!(bridge.borrow().panels.len(), 2);
        assert_eq!(bridge.borrow().panels[0].title, "New!");
    }

    #[test]
    fn a_plugin_may_not_open_more_panels_than_the_dock_has_places() {
        let context = doc("", 0, (0, 0));
        let (mut host, bridge) = host(&context);
        for slot in 0..MAX_PANELS {
            // The answer is the handle, which is the slot it took.
            assert_eq!(
                call_with(&mut host, abi::PANEL_ADD, &[0, 1], "P"),
                slot as i32
            );
        }
        assert_eq!(call_with(&mut host, abi::PANEL_ADD, &[0, 1], "P"), -1);
        assert_eq!(bridge.borrow().panels.len(), MAX_PANELS);
    }

    #[test]
    fn a_plugin_lexer_is_a_lexer_the_highlighter_can_call() {
        let mut plugins = plugins_over(&[("Lexer", fixture::lexer_module())]);
        let mut lexer = plugins.lexer(0).expect("the plugin has one");
        let (styles, state) = lexer.lex_line("abc", LexState::Normal);
        // The plugin answers the line's first byte as its only style, so `a`
        // coming back is the text having reached the buffer it named and the
        // style having come back from the other one.
        assert_eq!(styles, vec![b'a']);
        assert_eq!(state, LexState::Normal);
    }

    #[test]
    fn the_state_a_line_ends_in_is_read_back_from_the_plugin() {
        let mut plugins = plugins_over(&[("Lexer", fixture::lexer_module())]);
        let mut lexer = plugins.lexer(0).expect("the plugin has one");
        // The fixture never calls `set_lex_state`, so the answer is the state
        // the host wrote in: a lexer that stays in a block comment says so.
        let (_, state) = lexer.lex_line("abc", LexState::BlockComment);
        assert_eq!(state, LexState::BlockComment);
    }

    #[test]
    fn a_plugin_without_a_lexer_offers_no_handle() {
        let mut plugins = plugins_over(&[("Test", fixture::module())]);
        assert!(plugins.lexer(0).is_none());
        assert!(plugins.lexer(9).is_none());
    }

    #[test]
    fn the_lexer_state_travels_through_the_host_functions() {
        let context = doc("", 0, (0, 0));
        let (mut host, bridge) = host(&context);
        assert_eq!(call(&mut host, abi::LEX_STATE, &[]), 0, "a fresh line starts at Normal");
        // The setter answers nothing, which `call` reports as -7.
        assert_eq!(
            call(&mut host, abi::SET_LEX_STATE, &[LexState::BlockComment.to_u8() as i32]),
            -7
        );
        assert_eq!(call(&mut host, abi::LEX_STATE, &[]), 1);
        assert_eq!(bridge.borrow().lex_state, LexState::BlockComment.to_u8());
    }

    #[test]
    fn a_plugin_reads_the_other_documents_the_session_has_open() {
        let mut plugins = plugins_over(&[("Reader", fixture::reader_module())]);
        plugins.set_documents(vec![
            ("a.txt".to_string(), "one".to_string()),
            ("b.txt".to_string(), "two".to_string()),
        ]);
        let outcome = plugins.run(0, 0, &doc("mine", 0, (0, 0))).unwrap();
        // The first document's path, then the second document's text: two
        // different documents, and neither is the one in front.
        assert_eq!(outcome.log, vec!["a.txt", "two"]);
    }

    #[test]
    fn the_session_is_read_by_index_and_nothing_past_it_answers() {
        let context = doc("mine", 0, (0, 0));
        let (mut host, _) = hosted(&context, &[("a.txt", "hello")], Some("/tmp/plugins"), 1);
        assert_eq!(call(&mut host, abi::DOC_COUNT, &[]), 1);
        assert_eq!(call_with(&mut host, abi::DOC_PATH, &[0, 0, 64], ""), 5);
        assert_eq!(call(&mut host, abi::DOC_TEXT_LEN, &[0]), 5);
        assert_eq!(call(&mut host, abi::DOC_TEXT_LEN, &[1]), -1);
        assert_eq!(call_with(&mut host, abi::DOC_PATH, &[1, 0, 64], ""), 0);
        // A read from the middle of the other document is bytes of it, and a
        // read past its end is none.
        let (mut host, _) = hosted(&context, &[("a.txt", "hello")], None, 1);
        let mut memory = vec![0u8; 64];
        let args = [Value::I32(0), Value::I32(1), Value::I32(0), Value::I32(3)];
        let copied = host.call(abi::DOC_TEXT_READ, &args, &mut memory).unwrap();
        assert_eq!(copied.and_then(|value| value.as_i32()), Some(3));
        assert_eq!(&memory[..3], b"ell");
        let args = [Value::I32(0), Value::I32(40), Value::I32(0), Value::I32(3)];
        let copied = host.call(abi::DOC_TEXT_READ, &args, &mut memory).unwrap();
        assert_eq!(copied.and_then(|value| value.as_i32()), Some(0));
    }

    #[test]
    fn the_configuration_folder_is_a_path_a_plugin_can_join() {
        let context = doc("", 0, (0, 0));
        let (mut host, _) = hosted(&context, &[], Some("/tmp/plugins"), 1);
        assert_eq!(call_with(&mut host, abi::CONFIG_DIR, &[0, 64], ""), 12);
        // A host given no folder answers nothing rather than a guess.
        let (mut host, _) = hosted(&context, &[], None, 1);
        assert_eq!(call_with(&mut host, abi::CONFIG_DIR, &[0, 64], ""), 0);
    }

    #[test]
    fn a_plugin_leaves_its_marks_where_the_shell_can_draw_them() {
        let mut plugins = plugins_over(&[("Marks", fixture::mark_module())]);
        let outcome = plugins.run(0, 0, &doc("hello\nworld", 0, (0, 0))).unwrap();
        assert_eq!(outcome.markers, vec![Marker { line: 1, kind: 3 }]);
        assert_eq!(
            outcome.indicators,
            vec![Indicator {
                start: 0,
                len: 2,
                id: 5,
            }]
        );
    }

    #[test]
    fn a_mark_stays_across_commands_and_is_the_plugins_to_take_away() {
        let mut plugins = plugins_over(&[("Marks", fixture::mark_module())]);
        let first = plugins.run(0, 0, &doc("hello\nworld", 0, (0, 0))).unwrap();
        let second = plugins.run(0, 0, &doc("hello\nworld", 0, (0, 0))).unwrap();
        // The same mark twice is the same mark: a mark is where it is, not how
        // many times it was asked for.
        assert_eq!(first.markers, second.markers);
        assert_eq!(second.markers.len(), 1);
        assert_eq!(second.indicators.len(), 1);
    }

    #[test]
    fn a_mark_or_a_range_that_does_not_fit_is_refused() {
        let context = doc("hello\nworld", 0, (0, 0));
        let (mut host, bridge) = host(&context);
        // Past the last line, and a kind the host has no colour for.
        assert_eq!(call(&mut host, abi::MARKER_ADD, &[9, 1]), 1);
        assert_eq!(call(&mut host, abi::MARKER_ADD, &[1, 99]), 1);
        assert_eq!(call(&mut host, abi::MARKER_ADD, &[1, 1]), 0);
        assert_eq!(call(&mut host, abi::MARKER_CLEAR, &[1, 1]), 1);
        assert_eq!(bridge.borrow().markers, []);
        // An empty range is not a range, and a number past the table is not a
        // colour.
        assert_eq!(call(&mut host, abi::INDICATOR_ADD, &[2, 0, 1]), 1);
        assert_eq!(call(&mut host, abi::INDICATOR_ADD, &[0, 2, 99]), 1);
        assert_eq!(call(&mut host, abi::INDICATOR_ADD, &[0, 2, 1]), 0);
        assert_eq!(call(&mut host, abi::INDICATOR_ADD, &[4, 2, 1]), 0);
        // Clearing the first two bytes of a four-byte range takes half of it,
        // which is what "cleared as far as the plugin knows" means.
        assert_eq!(call(&mut host, abi::INDICATOR_CLEAR, &[0, 1, 1]), 1);
        assert_eq!(bridge.borrow().indicators[0].start, 4);
    }

    #[test]
    fn a_plugin_asks_for_a_menu_command_and_the_shell_runs_it() {
        let mut plugins = plugins_over(&[("Menus", fixture::menu_module())]);
        plugins.set_menu(vec!["Save".to_string()]);
        let outcome = plugins.run(0, 0, &doc("x", 0, (0, 0))).unwrap();
        // Queued, not run: the shell runs it once the command has returned, so
        // the document does not move under a plugin that is still working.
        assert_eq!(outcome.menu, vec!["Save"]);
        // And the tick the same command made is on the row it names.
        assert_eq!(plugins.inventory()[0].checked, vec![false, true]);
    }

    #[test]
    fn a_menu_command_the_editor_does_not_have_is_refused() {
        let mut plugins = plugins_over(&[("Menus", fixture::menu_module())]);
        plugins.set_menu(vec!["Close".to_string()]);
        let outcome = plugins.run(0, 0, &doc("x", 0, (0, 0))).unwrap();
        assert!(outcome.menu.is_empty());
    }

    #[test]
    fn a_row_is_ticked_by_index_and_read_back_the_same_way() {
        let context = doc("", 0, (0, 0));
        let (mut host, _) = hosted(&context, &[], None, 2);
        assert_eq!(call(&mut host, abi::CHECKED, &[0]), 0);
        assert_eq!(call(&mut host, abi::CHECK, &[1, 1]), 0);
        assert_eq!(call(&mut host, abi::CHECKED, &[1]), 1);
        assert_eq!(call(&mut host, abi::CHECK, &[1, 0]), 0);
        assert_eq!(call(&mut host, abi::CHECKED, &[1]), 0);
        // A command the plugin does not have is refused, and reads back as -1
        // rather than as "unticked".
        assert_eq!(call(&mut host, abi::CHECK, &[9, 1]), 1);
        assert_eq!(call(&mut host, abi::CHECKED, &[9]), -1);
    }
}
