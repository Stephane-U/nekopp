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

//! `npp-tui`: Neko++ in a terminal.
//!
//! The editor -- the document, the caret, the undo history, the lexers -- is
//! `nn-core`, which knows nothing about a window or a terminal. This binary adds
//! what a terminal needs and nothing else: raw mode, a grid of cells, a
//! difference between the last frame and this one, and a loop that reads a key
//! at a time.
//!
//! The loop draws first and reads second, so a keystroke is on the screen before
//! the next one is waited for, and the read has a deadline so a window that has
//! been resized is noticed while the editor is idle rather than at the next key.

mod about;
#[cfg(test)]
mod audit;
mod app;
mod browser;
mod changelog;
mod charset;
mod complete;
mod confirm;
mod docs;
mod find;
mod keys;
mod menus;
mod palette;
mod playground;
mod plugins;
mod pluginpanel;
mod paramhint;
mod picker;
mod prefs;
mod prompt;
mod refusal;
mod results;
mod screen;
mod shortcuts;
mod split;
mod stripmenu;
mod styles;
mod symbols;
mod term;
mod udl;
mod workspace;

use std::sync::Mutex;

use app::App;
use screen::Frame;
use term::Terminal;

/// The terminal settings to put back if the program dies of a panic.
///
/// A release build is compiled with `panic = "abort"`, so a `Drop` never runs on
/// the way out of a crash; without this the shell would come back with no echo
/// and no line ending.
static SAVED: Mutex<Option<libc::termios>> = Mutex::new(None);

/// Held by the tests that let the app write a settings file, or that point
/// `XDG_CONFIG_HOME` at a folder of their own.
///
/// Both are process-wide, so two tests that did either at the same moment would
/// truncate each other's file: the failure lands in whichever test asserts on
/// what it just wrote, not in the test that caused it.
#[cfg(test)]
pub(crate) static SETTINGS_LOCK: Mutex<()> = Mutex::new(());

/// How long the loop waits for the rest of an escape sequence that a read split
/// in two.
///
/// Short enough that a key of its own is not kept back -- a lone `Esc` is
/// answered within [`SETTLE_READS`] of these, which is a few milliseconds -- and
/// long enough that a marker following its first byte is never mistaken for one.
const SETTLE_MS: i32 = 2;

/// How many of those waits a sequence gets before its first byte is read as a
/// key on its own.
const SETTLE_READS: usize = 6;

/// How long the loop waits for the next kilobyte of a paste that has already
/// started arriving.
///
/// A paste is not a keypress, so it may be waited for rather than answered
/// between two frames, and the wait is short enough that a terminal that has
/// died mid-paste leaves the loop drawing again.
const PASTE_WAIT_MS: i32 = 50;

/// How many of those waits a paste gets in a row before the loop goes back to
/// drawing and leaves the rest of the block to arrive when it arrives.
const PASTE_QUIET_READS: usize = 20;

fn main() {
    // The window's parser, not a second one: `-ro` and `-nosession` have to mean
    // here what they mean there, and a switch list typed twice drifts.
    // Through the `OsString`s: `env::args()` panics on a name that is not UTF-8,
    // which is a silent death on a terminal that has not been set to raw mode yet.
    let (words, unnamed) = nn_shared::cli::process_args();
    let args = match nn_shared::cli::parse(words) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("npp-tui: {error}");
            eprintln!("npp-tui --help lists the switches");
            std::process::exit(2);
        }
    };
    if let Some(said) = &unnamed {
        eprintln!("npp-tui: {said}");
    }
    if args.help {
        print!("{}", help());
        return;
    }
    if args.version {
        // The commit as well as the number: between two releases the number is
        // the same in every build, and the question is always which build.
        match nn_shared::version::COMMIT {
            "unknown" => println!("npp-tui {}", nn_shared::version::NUMBER),
            commit => println!("npp-tui {} ({commit})", nn_shared::version::NUMBER),
        }
        return;
    }
    if args.check_fonts {
        // The terminal draws with its own font and this program cannot see it,
        // let alone measure it: the honest answer is the one line below rather
        // than the graphics build's table, which would be about faces nothing
        // here draws with.
        println!("npp-tui draws with the terminal's font; --check-fonts is about the window");
        return;
    }

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_now();
        default_hook(info);
    }));

    match run(&args) {
        Ok(()) => {}
        Err(error) => {
            restore_now();
            eprintln!("npp-tui: {error}");
            std::process::exit(1);
        }
    }
}

/// Opens the terminal, edits until `Ctrl+Q`, and puts the terminal back.
fn run(args: &nn_shared::cli::Args) -> std::io::Result<()> {
    let mut app = App::open_args(args)?;
    let mut terminal = Terminal::open()?;
    remember(&terminal);
    let (width, height) = terminal.size();
    let mut frame = Frame::new(width, height);
    // What has arrived and not been acted on yet: a paste, or the half of one a
    // read can hold. Keys never wait here -- they are acted on as they come,
    // unless they are the beginning of a marker that the next byte completes.
    let mut pending: Vec<u8> = Vec::new();
    // Which of the two keys the byte `0x08` is, asked once: the tty's erase
    // character does not change while the editor is up.
    let erase = terminal.erase();
    app.set_erase(erase);
    loop {
        // The playground is a clock as well as a screen, so it is stepped once per
        // frame; the editor is not, and one `Instant` per iteration is the whole
        // cost of asking.
        app.advance();
        // The unsaved buffers, every interval the settings name. Asked of the app
        // rather than kept here, because the interval, the dirty flags and both
        // panes are the app's: the loop only owns the clock.
        if app.snapshot_in() == Some(std::time::Duration::ZERO) {
            app.snapshot_tick();
        }
        // What the writer thread finished since the last frame.
        app.poll_snapshot();
        frame.set_palette(app.palette());
        app.draw(frame.grid());
        terminal.write(frame.render())?;
        // Whether the read had to wait for its timeout, which is the one thing
        // that tells a lone `Esc` from the first byte of a marker.
        let mut idle = false;
        match terminal.read(app.tick_ms())? {
            None => idle = true,
            Some(bytes) if bytes.is_empty() => break,
            Some(bytes) => pending.extend_from_slice(&bytes),
        }
        // A marker split across two reads is one escape sequence, and a terminal
        // writes one in a piece: six waits of a couple of milliseconds settle
        // which it is, where waiting for the frame's own timeout would put a
        // fifth of a second between an `Esc` and the menu it closes.
        let mut waited = 0;
        while waited < SETTLE_READS
            && (matches!(keys::paste(&pending), keys::Paste::Marker)
                || keys::incomplete_sequence(&pending))
        {
            match terminal.read(SETTLE_MS)? {
                Some(bytes) if bytes.is_empty() => break,
                Some(bytes) => pending.extend_from_slice(&bytes),
                None => break,
            }
            waited += 1;
        }
        let mut at = 0;
        // How much of the paste at `at` has been searched for its closing
        // marker. Its body is a clipboard's contents -- megabytes of it -- and
        // searching it again on every read was a pass over the whole block per
        // kilobyte that arrived.
        let mut searched = 0usize;
        while at < pending.len() {
            match keys::paste_from(&pending[at..], searched) {
                keys::Paste::Whole { text, len } => {
                    app.paste(&text);
                    at += len;
                    searched = 0;
                    continue;
                }
                // A marker that is still half here is an `Esc` pressed on its
                // own when nothing followed it: a terminal writes an escape
                // sequence in one go. A body still on its way waits however
                // long it takes, because it is a paste and not a keypress.
                keys::Paste::Marker if idle => {}
                keys::Paste::Marker => break,
                // The rest of the paste is read in here rather than across a
                // frame: a megabyte arrives in a thousand reads, and a frame
                // between each of them is a thousand screens drawn inside one
                // paste.
                keys::Paste::Body => {
                    let mut quiet = 0;
                    let mut whole = false;
                    while quiet < PASTE_QUIET_READS {
                        match terminal.read(PASTE_WAIT_MS)? {
                            Some(bytes) if bytes.is_empty() => break,
                            Some(bytes) => {
                                pending.extend_from_slice(&bytes);
                                quiet = 0;
                            }
                            None => {
                                quiet += 1;
                                continue;
                            }
                        }
                        if !matches!(keys::paste_from(&pending[at..], searched), keys::Paste::Body)
                        {
                            whole = true;
                            break;
                        }
                        searched = pending.len() - at;
                    }
                    if whole {
                        continue;
                    }
                    break;
                }
                keys::Paste::No => {}
            }
            match keys::parse(&pending[at..], erase) {
                Some((key, used)) => {
                    at += used;
                    app.handle(key);
                }
                // A sequence this shell does not know is skipped whole: an
                // unknown CSI's tail is printable, and one byte at a time
                // typed `[2~` into the document when Insert was pressed. A byte
                // that starts no sequence at all is still one byte a time, so a
                // stray byte cannot wedge the loop.
                None => at += keys::unknown_sequence(&pending[at..]).unwrap_or(1),
            }
        }
        pending.drain(..at);
        // After the keys, before the next frame: the clipboard escape is not
        // part of the picture, so it is written between two frames rather than
        // inside one.
        if let Some(text) = app.take_clipboard() {
            terminal.set_clipboard(&text)?;
        }
        // A binary copy is the other payload, written after the text one: both
        // in one batch of keys means the reader pressed the second row last,
        // and the clipboard holds what was pressed last.
        if let Some(bytes) = app.take_clipboard_bytes() {
            terminal.set_clipboard_bytes(&bytes)?;
        }
        if app.take_quit() {
            break;
        }
        let size = terminal.size();
        if size != (frame.width(), frame.height()) {
            frame.resize(size.0, size.1);
        }
    }
    terminal.close();
    // The unsaved text first, then the tabs it was open in. Leaving through
    // `Ctrl+Q` is not a decision to throw work away, and an exit made within the
    // interval used to cost the last few seconds of typing -- the one thing this
    // shell kept in memory alone.
    app.save_snapshot();
    // The recent files this session touched and the tabs it has open, written
    // once, on the way out, as the window writes them: a shell that is killed
    // rather than quit loses the same thing the window would.
    app.save_session();
    // And the patterns the bar remembered, in the file the window writes: one
    // list, so a search made in either front-end is in both.
    app.save_find_history();
    Ok(())
}

/// Keeps a copy of the terminal settings where the panic hook can reach it.
fn remember(terminal: &Terminal) {
    if let Ok(mut saved) = SAVED.lock() {
        *saved = Some(terminal.saved());
    }
}

/// Puts the terminal back without needing the `Terminal` that owns it.
fn restore_now() {
    let Ok(saved) = SAVED.lock() else {
        return;
    };
    let Some(saved) = *saved else {
        return;
    };
    let escapes = b"\x1b[?2004l\x1b[0m\x1b[?25h\x1b[?1049l";
    // SAFETY: the descriptor is the process's own standard output and the bytes
    // are a fixed escape sequence.
    unsafe {
        libc::write(libc::STDOUT_FILENO, escapes.as_ptr().cast(), escapes.len());
    }
    // SAFETY: `saved` came from `tcgetattr` on standard input at startup.
    unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &saved) };
}

/// What the program takes, said in the terminal it is run from.
fn help() -> String {
    format!(
        "npp-tui {} -- Neko++ in a terminal\n\
         \n\
         Usage: npp-tui [switches] [file ...]\n\
         \n\
         Keys:\n\
         \x20 F9       the menus, and every command they offer\n\
         \x20 Alt+key  the menu or the row its marked letter names\n\
         \x20 Ctrl+F   the find bar; Enter walks the matches\n\
         \x20 Ctrl+Q   quit; twice when there are unsaved changes\n\
         \x20 Arrows, Home, End, Page Up, Page Down\n\
         \x20 Shift with an arrow extends the selection\n\
         \x20 Ctrl with Left or Right moves by the word\n\
         \n\
         The control chords are the ones in the settings file, which is the\n\
         windowed editor's list: Ctrl+S saves, Ctrl+Z undoes, Ctrl+D duplicates\n\
         the line, Ctrl+L deletes it, Ctrl+U lowercases the selection. A chord\n\
         bound to a command this shell has not got yet says so on the bar.\n\
         \n\
         switches:\n{}",
        env!("CARGO_PKG_VERSION"),
        nn_shared::cli::switches()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_names_the_program_and_its_keys() {
        let text = help();
        assert!(text.contains("npp-tui"), "{text}");
        assert!(text.contains("Ctrl+S"), "{text}");
        assert!(text.contains("Ctrl+Q"), "{text}");
        assert!(text.contains("Alt+key"), "{text}");
    }
}
