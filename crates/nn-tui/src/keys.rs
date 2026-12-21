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

//! What the terminal sends, turned into something the editor can act on.
//!
//! A raw-mode terminal sends a keystroke as bytes: a letter as itself, a control
//! chord as one byte below 0x20, and everything else -- the arrows, Home, Delete
//! -- as a sequence beginning with `ESC [`. This module is the whole of that
//! translation, as a function from bytes to a key and a length, so it can be
//! tested without a terminal.
//!
//! Only the keys this shell uses are here. A key it does not know is reported as
//! unknown and its bytes are skipped, which is how a terminal that sends a
//! sequence for a key nobody has bound costs nothing.

/// A key, with the modifiers that this shell acts on folded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A printable character, as typed.
    Char(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Escape,
    Up,
    Down,
    Left,
    Right,
    /// `Home`: the first column of the line.
    LineStart,
    /// `End`: just past the last character of the line.
    LineEnd,
    /// `Ctrl+Home`: the start of the document.
    DocStart,
    /// `Ctrl+End`: the end of the document.
    DocEnd,
    PageUp,
    PageDown,
    /// `Ctrl+PageUp` and `Ctrl+PageDown`: the previous and the next document.
    ///
    /// Sent as `ESC [ 5 ; 5 ~` and `ESC [ 6 ; 5 ~`, which is what a terminal
    /// that understands the modifier does with them. `Ctrl+Tab` would be the
    /// chord a window user reaches for and it cannot arrive at all: a terminal
    /// sends the same `0x09` for it as for `Tab`, which in an editor is the
    /// indent. The window binds these two as well, so the hands that know them
    /// need not learn anything new.
    CtrlPageUp,
    CtrlPageDown,
    /// `Ctrl+Left` and `Ctrl+Right`: by the word.
    WordLeft,
    WordRight,
    /// `Alt+Up` and `Alt+Down`: the overloads of the call the hint is showing.
    ///
    /// A terminal sends these as `ESC [ 1 ; 3 A` and `ESC [ 1 ; 3 B`, which is
    /// the same shape `Shift` uses one modifier number lower. They are the two
    /// arrows the shell answers itself rather than a binding, like the plain
    /// ones: an arrow is navigation, and `Alt` is what makes it say something
    /// else.
    AltUp,
    AltDown,
    /// `Ctrl+Alt+Up` and `Ctrl+Alt+Down`: one more caret, the window's own pair.
    ///
    /// A *letter* with `Alt` held reaches this shell as an escape and the letter
    /// and one with `Ctrl+Alt` as an escape and a control byte, but the arrows
    /// are neither: they keep the `ESC [ ... A` shape and carry their modifiers
    /// as a number, where `3` is `Alt`, `7` is `Ctrl` and `Alt`, and `8` adds
    /// `Shift`. That is what makes the caret chords bindable here at all -- the
    /// `Alt` key itself has no byte, and an arrow never needed one.
    CtrlAltUp,
    CtrlAltDown,
    /// `Ctrl+Alt+Shift+Up` and `Ctrl+Alt+Shift+Down`: one caret fewer, which is
    /// the toggle the window's `Ctrl+Click` performs on a caret already there.
    CtrlAltShiftUp,
    CtrlAltShiftDown,
    /// `Ctrl+Up` and `Ctrl+Down`: a paragraph up or down. The same arrow shape
    /// one modifier number lower, where `5` is `Ctrl` alone.
    CtrlUp,
    CtrlDown,
    /// `Ctrl+Alt+Left` and `Ctrl+Alt+Right`: by the word part, which is the
    /// finer of the two word motions and the one Scintilla calls `WORDPART`.
    CtrlAltLeft,
    CtrlAltRight,
    /// An arrow with `Shift` held: the same motion, selecting.
    ExtendUp,
    ExtendDown,
    ExtendLeft,
    ExtendRight,
    /// `Ctrl` and a letter, lowercased.
    Ctrl(char),
    /// `Alt` and a letter, which a terminal sends as `ESC` then the letter:
    /// `ESC f` is what `xterm` writes for `Alt+F`. `Alt` on its own is one of
    /// the two modifiers a terminal has no byte for, so a letter can only reach
    /// this shell in this shape -- and it is the same bytes a lone `Escape`
    /// followed by typing leaves, which is why the shell asks the keymap before
    /// it believes it. An arrow is the exception that proves it: the sequence
    /// has a field for the modifier, so [`Key::CtrlAltUp`] exists while
    /// `Alt+Up`-as-a-chord is still this shape's problem.
    Alt(char),
    /// `Ctrl` and `Alt` and a letter: `ESC` then the control byte, `ESC 0x0b`
    /// for `Ctrl+Alt+K`. The window binds twenty-six commands to chords of this
    /// shape, and this is what a terminal puts on the wire for every one of
    /// them. A space is the one other key of this shape -- `Ctrl+Alt+Space`
    /// arrives as `ESC` and NUL -- and it is carried here because the path
    /// completion chord is spelled with it.
    CtrlAlt(char),
    /// `F1` through `F12`. `F9` opens the menus, as it does in Midnight
    /// Commander, and `F10` does the same for hands trained on Notepad++.
    Function(u8),
    /// A function key with `Shift` held, which a terminal that understands the
    /// modifier sends as `ESC [ 12 ; 2 ~`. `Shift+F2` is the previous bookmark.
    ShiftFunction(u8),
    /// A function key with `Ctrl` held, `ESC [ 12 ; 5 ~`: `Ctrl+F2` puts a
    /// bookmark on the caret's line.
    CtrlFunction(u8),
}

/// What this terminal sends for the byte `0x08`.
///
/// `Ctrl+H` is `0x08` and so is `Backspace`, which is the one chord in the whole
/// keymap whose byte another key already owns. Which of the two a press is
/// depends on the character the tty has as its erase key: the terminals nearly
/// everybody has send `0x7f` for the key marked Backspace and leave `0x08` to
/// the chord, while one set to `stty erase ^H` sends `0x08` for it and has no
/// `Ctrl+H` to give. [`crate::term::Terminal::erase`] asks the tty, so the answer
/// is the terminal's rather than this file's guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Erase {
    /// `Backspace` arrives as `0x7f`, so `0x08` is `Ctrl+H`.
    #[default]
    CtrlH,
    /// `Backspace` arrives as `0x08`, which leaves `Ctrl+H` unsendable.
    Backspace,
}

/// Reads one key from the front of `bytes`, and how many bytes it took.
///
/// `None` when the bytes there are not a key this shell knows: the caller drops
/// one byte and tries again, so a sequence from a keyboard nobody designed for
/// this editor cannot wedge the loop.
///
/// `erase` decides the one byte that is two keys, `0x08` -- see [`Erase`].
pub fn parse(bytes: &[u8], erase: Erase) -> Option<(Key, usize)> {
    let first = *bytes.first()?;
    match first {
        // The escape that is a key of its own rather than the start of one.
        0x1b if bytes.len() == 1 => Some((Key::Escape, 1)),
        0x1b => match *bytes.get(1)? {
            b'[' | b'O' => sequence(bytes),
            // `ESC` and NUL, which is `Ctrl+Alt+Space`: the path completion
            // chord, and the only one of the twenty-six `Ctrl+Alt` shapes whose
            // key is not a letter.
            0x00 => Some((Key::CtrlAlt(' '), 2)),
            // `ESC` and a printable byte is `Alt` and that key: the terminals
            // that send a chord with `Meta` held write it this way.
            byte @ 0x20..=0x7e => {
                Some((Key::Alt((byte as char).to_ascii_lowercase()), 2))
            }
            // `ESC` and a control byte is `Ctrl` and `Alt` and the letter that
            // byte stands for: `ESC 0x0b` is `Ctrl+Alt+K`.
            byte @ 0x01..=0x1a => {
                let letter = (b'a' + byte - 1) as char;
                Some((Key::CtrlAlt(letter), 2))
            }
            // `ESC` and a character outside ASCII is the same press for a
            // keyboard whose letters are not the Latin ones: a French `Alt+é`
            // arrives as an escape and the two bytes of `é`. Without this a
            // menu letter drawn from a translated label would be a mark nobody
            // could press in twenty of the twenty-three languages.
            byte if byte >= 0x80 => {
                let (ch, width) = character(bytes.get(1..)?)?;
                Some((Key::Alt(ch.to_lowercase().next().unwrap_or(ch)), 1 + width))
            }
            _ => None,
        },
        b'\r' | b'\n' => Some((Key::Enter, 1)),
        b'\t' => Some((Key::Tab, 1)),
        // A keyboard sends `Ctrl+Space` as NUL, which is why the range below
        // starts at one: it is `Ctrl+@` to a terminal and the completion chord to
        // every editor that has one.
        0x00 => Some((Key::Ctrl(' '), 1)),
        0x7f => Some((Key::Backspace, 1)),
        // `Ctrl+H` and `Backspace` at once: the terminal's erase character says
        // which of the two this is, and a shell that read it as a Backspace
        // whatever the terminal said would be an editor where `Ctrl+H` -- the
        // Replace chord, and the row the Search menu prints -- silently ate a
        // character instead of opening the bar.
        0x08 => Some((
            match erase {
                Erase::CtrlH => Key::Ctrl('h'),
                Erase::Backspace => Key::Backspace,
            },
            1,
        )),
        0x01..=0x1a => {
            let letter = (b'a' + first - 1) as char;
            Some((Key::Ctrl(letter), 1))
        }
        // Everything else that is not a control byte is text, in UTF-8.
        _ => {
            let text = std::str::from_utf8(bytes.get(..4.min(bytes.len()))?).ok()?;
            let ch = text.chars().next()?;
            if ch.is_control() {
                return None;
            }
            Some((Key::Char(ch), ch.len_utf8()))
        }
    }
}

/// The character at the front of `bytes`, and how many bytes it took.
///
/// The width comes from the leading byte rather than from trying the whole
/// buffer, because the buffer can hold a half-read key behind this one and
/// `from_utf8` would then refuse the character in front of it.
fn character(bytes: &[u8]) -> Option<(char, usize)> {
    let width = match bytes.first()? {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let text = std::str::from_utf8(bytes.get(..width)?).ok()?;
    let ch = text.chars().next()?;
    Some((ch, width))
}

/// A sequence that starts with `ESC`, which here is always `ESC [` or `ESC O`:
/// the two shapes a terminal uses for a key no letter stands for. `ESC` before
/// a letter or a control byte is `Alt` and that key, and is read in [`parse`].
fn sequence(bytes: &[u8]) -> Option<(Key, usize)> {
    // `ESC O H` and friends: the keys that move the cursor in "application
    // cursor" mode, which some terminals use for Home and End.
    if bytes.get(1) == Some(&b'O') {
        let key = match bytes.get(2)? {
            b'H' => Key::LineStart,
            b'F' => Key::LineEnd,
            // `ESC O P` through `ESC O S` are the first four function keys on
            // the terminals that send this form.
            b'P' => Key::Function(1),
            b'Q' => Key::Function(2),
            b'R' => Key::Function(3),
            b'S' => Key::Function(4),
            _ => return None,
        };
        return Some((key, 3));
    }
    if bytes.get(1) != Some(&b'[') {
        return None;
    }
    // A CSI sequence is parameters (digits and semicolons) up to one final byte
    // in the range 0x40..=0x7e.
    let mut at = 2;
    while let Some(&byte) = bytes.get(at) {
        if (0x40..=0x7e).contains(&byte) {
            break;
        }
        at += 1;
    }
    let final_byte = *bytes.get(at)?;
    let params = std::str::from_utf8(bytes.get(2..at)?).ok()?;
    // The function keys first, because they have two spellings and three
    // modifiers apiece and a table row per combination would be a table of
    // thirty-six rows saying the same thing.
    if let Some(key) = function_key(final_byte, params) {
        return Some((key, at + 1));
    }
    let key = match (final_byte, params) {
        (b'A', "") => Key::Up,
        (b'B', "") => Key::Down,
        (b'C', "") => Key::Right,
        (b'D', "") => Key::Left,
        (b'A', "1;2") => Key::ExtendUp,
        (b'B', "1;2") => Key::ExtendDown,
        (b'A', "1;3") => Key::AltUp,
        (b'B', "1;3") => Key::AltDown,
        // The two caret chords, which is the one place `Alt` reaches an arrow:
        // the modifier is inside the sequence rather than a byte of its own.
        (b'A', "1;7") => Key::CtrlAltUp,
        (b'B', "1;7") => Key::CtrlAltDown,
        (b'A', "1;8") => Key::CtrlAltShiftUp,
        (b'B', "1;8") => Key::CtrlAltShiftDown,
        (b'C', "1;2") => Key::ExtendRight,
        (b'D', "1;2") => Key::ExtendLeft,
        (b'C', "1;5") => Key::WordRight,
        (b'D', "1;5") => Key::WordLeft,
        // The paragraph pair, and the word parts one modifier number above the
        // `Ctrl+Left`/`Right` that are the whole-word motion.
        (b'A', "1;5") => Key::CtrlUp,
        (b'B', "1;5") => Key::CtrlDown,
        (b'C', "1;7") => Key::CtrlAltRight,
        (b'D', "1;7") => Key::CtrlAltLeft,
        (b'H', "") => Key::LineStart,
        (b'F', "") => Key::LineEnd,
        (b'H', "1;5") => Key::DocStart,
        (b'F', "1;5") => Key::DocEnd,
        (b'~', "3") => Key::Delete,
        (b'~', "5") => Key::PageUp,
        (b'~', "6") => Key::PageDown,
        (b'~', "5;5") => Key::CtrlPageUp,
        (b'~', "6;5") => Key::CtrlPageDown,
        (b'~', "1") | (b'~', "7") => Key::LineStart,
        (b'~', "4") | (b'~', "8") => Key::LineEnd,
        _ => return None,
    };
    Some((key, at + 1))
}

/// The length of a well-formed escape sequence this shell has no key for.
///
/// `parse` answers `None` for one of those -- `ESC [ 2 ~` is Insert, `ESC [ Z` is
/// Shift+Tab, `ESC [ 3 ; 5 ~` is Ctrl+Delete, and none of them has an arm -- and
/// the input loop used to skip a single byte, so `[`, `2` and `~` were then read
/// as printable characters and typed into the document. Pressing Insert wrote
/// `[2~` into the file. The shape is all this needs to know: a CSI sequence ends
/// at its final byte, and an SS3 one has exactly one byte after the `O`.
pub fn unknown_sequence(bytes: &[u8]) -> Option<usize> {
    if bytes.first() != Some(&0x1b) {
        return None;
    }
    match bytes.get(1)? {
        b'[' => {
            for (index, byte) in bytes.iter().enumerate().skip(2) {
                if (0x40..=0x7e).contains(byte) {
                    return Some(index + 1);
                }
                // Parameters and intermediates only; anything else is not a
                // sequence, and the caller falls back to one byte at a time.
                if !(0x20..=0x3f).contains(byte) {
                    return None;
                }
            }
            None
        }
        b'O' => bytes.get(2).map(|_| 3),
        _ => None,
    }
}

/// Whether `bytes` ends in the beginning of an escape sequence.
///
/// A terminal writes a sequence in one piece, but a pipe or a pty does not have
/// to deliver it in one: a read that stops after `ESC [ 1 ;` leaves the rest of
/// Shift+Up to the next one, and reading the tail as characters typed `[1;` into
/// the document. The reader waits a couple of milliseconds when this answers
/// `true`, which is the same settle a bracketed paste gets.
///
/// A lone `Esc` answers `true` as well, because it may be the first byte of a
/// sequence: that is what makes a wait necessary rather than optional.
pub fn incomplete_sequence(bytes: &[u8]) -> bool {
    // The last escape is the one that may still be arriving: everything before
    // it has already been settled, either as keys or as a sequence.
    let Some(start) = bytes.iter().rposition(|byte| *byte == 0x1b) else {
        return false;
    };
    let tail = &bytes[start..];
    match tail {
        [0x1b] => true,
        // `ESC [` and `ESC O` introduce the two sequence families a terminal
        // sends; `ESC OP` and the rest of the SS3 set are three bytes.
        [0x1b, b'['] => true,
        [0x1b, b'O'] => true,
        [0x1b, b'[', rest @ ..] => {
            // Parameters and intermediates are 0x20 to 0x3f, and the final byte
            // that ends the sequence is 0x40 to 0x7e. Any final byte means the
            // sequence has arrived, whether or not this shell has a key for it.
            for byte in rest {
                if (0x40..=0x7e).contains(byte) {
                    return false;
                }
                if !(0x20..=0x3f).contains(byte) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

/// A function key from its xterm parameters: which one, and which modifier.
///
/// Two spellings reach a terminal. `ESC [ 12 ~` is F2, counting 11 for F1 and
/// skipping 16; `ESC [ 1 ; 2 P` is F1 with Shift, the first four function keys
/// having a letter of their own. A modifier is a second parameter: 2 for Shift,
/// 5 for Ctrl. The two that a terminal cannot send at all are worth naming --
/// `Ctrl+Shift` and `Alt` -- so that their absence here reads as a fact rather
/// than as an oversight.
fn function_key(final_byte: u8, params: &str) -> Option<Key> {
    let (base, modifier) = match params.split_once(';') {
        Some((base, modifier)) => (base, modifier.parse::<u8>().ok()?),
        None => (params, 1),
    };
    let number = match final_byte {
        b'~' => match base {
            "11" => 1,
            "12" => 2,
            "13" => 3,
            "14" => 4,
            "15" => 5,
            "17" => 6,
            "18" => 7,
            "19" => 8,
            "20" => 9,
            "21" => 10,
            "23" => 11,
            "24" => 12,
            _ => return None,
        },
        b'P' | b'Q' | b'R' | b'S' if base == "1" => match final_byte {
            b'P' => 1,
            b'Q' => 2,
            b'R' => 3,
            _ => 4,
        },
        _ => return None,
    };
    Some(match modifier {
        1 => Key::Function(number),
        2 => Key::ShiftFunction(number),
        5 => Key::CtrlFunction(number),
        _ => return None,
    })
}

/// The two markers a terminal wraps a pasted block in, once it has been asked
/// to -- `\x1b[?2004h`, which [`Terminal::open`](crate::term::Terminal::open)
/// writes at startup.
///
/// They are the whole reason a paste is different from typing: between them
/// the bytes are a clipboard's contents and not keys, so a pasted newline
/// stays a newline instead of becoming an `Enter` the editor answers with an
/// indent, and a pasted `ESC` cannot run a command.
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// What a read holds, as far as pasting goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Paste {
    /// Not a paste at all: the bytes are keys.
    No,
    /// The opening marker is only part of what has arrived.
    ///
    /// A terminal writes an escape sequence in one piece, so this is what a
    /// lone `Esc` looks like until the caller decides nothing followed it.
    Marker,
    /// A paste whose body has not all arrived: the closing marker is not in
    /// the bytes yet.
    Body,
    /// A whole paste: its text, and the bytes it took.
    Whole { text: String, len: usize },
}

/// Reads the bracketed paste at the front of `bytes`.
///
/// A read holds at most a kilobyte -- the buffer in
/// [`Terminal::read`](crate::term::Terminal::read) is that size -- so a block
/// of any length arrives in several pieces, and the pieces fall where they
/// fall; `Marker` and `Body` are the two ways there can be more to come.
///
/// Text that is not UTF-8 keeps what can be read, with the byte that cannot be
/// decoded turned into the replacement character: a document has no byte to
/// hold it, and refusing the paste would throw away the rest of the block.
pub fn paste(bytes: &[u8]) -> Paste {
    paste_from(bytes, 0)
}

/// Reads the bracketed paste at the front of `bytes`, looking for the closing
/// marker from `from` on.
///
/// The body of a paste is not searched twice. A terminal hands a paste over a
/// kilobyte at a time and a large one arrives in thousands of reads, so a scan
/// that started at the beginning every time was the whole reason a ten megabyte
/// paste took tens of seconds: it read the block once per kilobyte it arrived
/// in. `from` is how many bytes of the block have been searched already, counted
/// from the opening marker, backed off far enough that a marker split between
/// two reads is still found.
pub fn paste_from(bytes: &[u8], from: usize) -> Paste {
    if bytes.is_empty() {
        return Paste::No;
    }
    let Some(rest) = bytes.strip_prefix(PASTE_START) else {
        return if PASTE_START.starts_with(bytes) {
            Paste::Marker
        } else {
            Paste::No
        };
    };
    // `from` counts from the opening marker, as the bytes did; the search runs
    // over what is after it. One byte less than the closing marker is given back
    // so a marker split between two reads is still found.
    let start = from
        .saturating_sub(PASTE_START.len())
        .saturating_sub(PASTE_END.len() - 1)
        .min(rest.len());
    let Some(at) = rest
        .get(start..)
        .and_then(|tail| tail.windows(PASTE_END.len()).position(|window| window == PASTE_END))
        .map(|at| at + start)
    else {
        return Paste::Body;
    };
    let body = rest.get(..at).unwrap_or_default();
    Paste::Whole {
        text: String::from_utf8_lossy(body).into_owned(),
        len: PASTE_START.len() + at + PASTE_END.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(bytes: &[u8]) -> (Key, usize) {
        parse(bytes, Erase::CtrlH).expect("a key")
    }

    /// A sequence cut by a read boundary is waited for, not typed.
    ///
    /// The reader used to settle only for a bracketed paste, so a `ESC [ 1 ;`
    /// that ended a read had its tail read as characters: a burst of Shift+Up
    /// put `[1;` in the document and then read `2A` as two more keys.
    #[test]
    fn a_sequence_that_has_not_finished_arriving_says_so() {
        use super::incomplete_sequence;
        assert!(incomplete_sequence(b"\x1b"), "a lone Esc may start one");
        assert!(incomplete_sequence(b"\x1b["), "the family byte, then nothing");
        assert!(incomplete_sequence(b"\x1b[1;"), "the boundary case");
        assert!(incomplete_sequence(b"abc\x1b[1;"), "after keys already read");
        assert!(incomplete_sequence(b"\x1bO"), "an SS3 sequence is three bytes");
        // A complete sequence is complete, whether or not the shell wants it.
        assert!(!incomplete_sequence(b"\x1b[A"));
        assert!(!incomplete_sequence(b"\x1b[2~"));
        assert!(!incomplete_sequence(b"\x1b[1;2A"));
        assert!(!incomplete_sequence(b"\x1bOP"));
        assert!(!incomplete_sequence(b"\x1b[?25l"));
        // And bytes that start no sequence at all are not waited for.
        assert!(!incomplete_sequence(b""));
        assert!(!incomplete_sequence(b"x"));
        assert!(!incomplete_sequence(b"abc"));
    }

    /// An escape sequence this shell has no key for is skipped whole.
    ///
    /// Skipping one byte left the tail to be read as characters: Insert wrote
    /// `[2~` into the document, Shift+Tab wrote `[Z`, and Ctrl+Delete wrote
    /// `[3;5~`.
    #[test]
    fn an_unknown_sequence_reports_all_of_itself() {
        use super::unknown_sequence;
        assert_eq!(unknown_sequence(b"\x1b[2~"), Some(4), "Insert");
        assert_eq!(unknown_sequence(b"\x1b[Z"), Some(3), "Shift+Tab");
        assert_eq!(unknown_sequence(b"\x1b[3;5~"), Some(6), "Ctrl+Delete");
        assert_eq!(unknown_sequence(b"\x1b[25~"), Some(5), "F13");
        assert_eq!(unknown_sequence(b"\x1bOP"), Some(3), "SS3 F1");
        // A sequence still arriving is not an answer, and a stray byte starts
        // no sequence at all: the caller keeps its one-byte fallback for both.
        assert_eq!(unknown_sequence(b"\x1b[1;"), None);
        assert_eq!(unknown_sequence(b"\x1b"), None);
        assert_eq!(unknown_sequence(b"x"), None);
        assert_eq!(unknown_sequence(b""), None);
    }

    #[test]
    fn text_and_the_control_bytes_are_read_as_themselves() {
        assert_eq!(one(b"a"), (Key::Char('a'), 1));
        // Any UTF-8 character, at the number of bytes it takes.
        assert_eq!(one("é".as_bytes()), (Key::Char('é'), 2));
        assert_eq!(one("中".as_bytes()), (Key::Char('中'), 3));
        assert_eq!(one(b"\r"), (Key::Enter, 1));
        assert_eq!(one(b"\t"), (Key::Tab, 1));
        assert_eq!(one(b"\x7f"), (Key::Backspace, 1));
        // Ctrl+S is 0x13, which is where the control bytes come from.
        assert_eq!(one(b"\x13"), (Key::Ctrl('s'), 1));
        assert_eq!(one(b"\x11"), (Key::Ctrl('q'), 1));
    }

    #[test]
    fn one_byte_is_both_ctrl_h_and_backspace_and_the_terminal_says_which() {
        // The usual terminal: Backspace is `0x7f`, and `0x08` is the chord.
        assert_eq!(parse(b"\x08", Erase::CtrlH), Some((Key::Ctrl('h'), 1)));
        assert_eq!(parse(b"\x7f", Erase::CtrlH), Some((Key::Backspace, 1)));
        // A terminal whose Backspace is `^H` sends the same byte for it, and
        // there the byte is a Backspace: the chord is one it cannot send.
        assert_eq!(parse(b"\x08", Erase::Backspace), Some((Key::Backspace, 1)));
        assert_eq!(parse(b"\x7f", Erase::Backspace), Some((Key::Backspace, 1)));
        // `Ctrl+Alt+H` is an escape and then the byte, which is unambiguous.
        assert_eq!(
            parse(b"\x1b\x08", Erase::Backspace),
            Some((Key::CtrlAlt('h'), 2))
        );
    }

    #[test]
    fn the_arrows_and_the_editing_keys_read_as_themselves() {
        assert_eq!(one(b"\x1b[A"), (Key::Up, 3));
        assert_eq!(one(b"\x1b[B"), (Key::Down, 3));
        assert_eq!(one(b"\x1b[C"), (Key::Right, 3));
        assert_eq!(one(b"\x1b[D"), (Key::Left, 3));
        assert_eq!(one(b"\x1b[3~"), (Key::Delete, 4));
        assert_eq!(one(b"\x1b[5~"), (Key::PageUp, 4));
        assert_eq!(one(b"\x1b[6~"), (Key::PageDown, 4));
        assert_eq!(one(b"\x1b[H"), (Key::LineStart, 3));
        assert_eq!(one(b"\x1b[F"), (Key::LineEnd, 3));
        assert_eq!(one(b"\x1bOH"), (Key::LineStart, 3));
    }

    #[test]
    fn a_function_key_carries_the_modifier_that_was_held() {
        assert_eq!(one(b"\x1b[12~"), (Key::Function(2), 5));
        // Shift+F2 and Ctrl+F2 are the two bookmark chords the window binds,
        // and a terminal that understands the modifier sends them like this.
        assert_eq!(one(b"\x1b[12;2~"), (Key::ShiftFunction(2), 7));
        assert_eq!(one(b"\x1b[12;5~"), (Key::CtrlFunction(2), 7));
        // The first four have a letter of their own, and the modifier comes
        // before it rather than after.
        assert_eq!(one(b"\x1b[1;2P"), (Key::ShiftFunction(1), 6));
        // Shift+F10 is the context-menu key, which is what opens the strip's own
        // menu: `F9` is the bar, and a menu of every command is a different
        // question from a menu of one tab's commands.
        assert_eq!(one(b"\x1b[21;2~"), (Key::ShiftFunction(10), 7));
        assert_eq!(one(b"\x1b[1;5Q"), (Key::CtrlFunction(2), 6));
        // A modifier this shell does not act on is a key it does not know,
        // rather than a key it guesses at.
        assert!(parse(b"\x1b[12;3~", Erase::CtrlH).is_none());
    }

    #[test]
    fn a_held_modifier_is_folded_into_the_key() {
        // Shift and the arrows select; Ctrl and the arrows go by the word.
        assert_eq!(one(b"\x1b[1;2A"), (Key::ExtendUp, 6));
        assert_eq!(one(b"\x1b[1;2B"), (Key::ExtendDown, 6));
        assert_eq!(one(b"\x1b[1;2C"), (Key::ExtendRight, 6));
        assert_eq!(one(b"\x1b[1;2D"), (Key::ExtendLeft, 6));
        assert_eq!(one(b"\x1b[1;5C"), (Key::WordRight, 6));
        assert_eq!(one(b"\x1b[1;5D"), (Key::WordLeft, 6));
        // The two motions Scintilla puts on the same arrows: a paragraph on
        // `Ctrl` alone and a word part on `Ctrl+Alt`.
        assert_eq!(one(b"\x1b[1;5A"), (Key::CtrlUp, 6));
        assert_eq!(one(b"\x1b[1;5B"), (Key::CtrlDown, 6));
        assert_eq!(one(b"\x1b[1;7C"), (Key::CtrlAltRight, 6));
        assert_eq!(one(b"\x1b[1;7D"), (Key::CtrlAltLeft, 6));
        assert_eq!(one(b"\x1b[1;5H"), (Key::DocStart, 6));
        assert_eq!(one(b"\x1b[1;5F"), (Key::DocEnd, 6));
        // The two the window uses to move between documents.
        assert_eq!(one(b"\x1b[5;5~"), (Key::CtrlPageUp, 6));
        assert_eq!(one(b"\x1b[6;5~"), (Key::CtrlPageDown, 6));
    }

    #[test]
    fn the_caret_pair_carries_ctrl_and_alt_inside_the_sequence() {
        // The window's two caret chords, and the two that take one back: the
        // modifier is `7` for `Ctrl` and `Alt` and `8` with `Shift` on top.
        assert_eq!(one(b"\x1b[1;7A"), (Key::CtrlAltUp, 6));
        assert_eq!(one(b"\x1b[1;7B"), (Key::CtrlAltDown, 6));
        assert_eq!(one(b"\x1b[1;8A"), (Key::CtrlAltShiftUp, 6));
        assert_eq!(one(b"\x1b[1;8B"), (Key::CtrlAltShiftDown, 6));
        // The neighbours stay what they were: an arrow with `Shift` selects and
        // one with `Alt` walks the hint's overloads, so neither is a caret.
        assert_eq!(one(b"\x1b[1;2A"), (Key::ExtendUp, 6));
        assert_eq!(one(b"\x1b[1;3A"), (Key::AltUp, 6));
    }

    #[test]
    fn a_sequence_nobody_bound_is_refused_rather_than_guessed_at() {
        assert_eq!(parse(b"\x1b[Z", Erase::CtrlH), None);
        assert_eq!(parse(b"\x1b[99~", Erase::CtrlH), None);
        assert_eq!(parse(b"\x1bOZ", Erase::CtrlH), None);
        // An escape on its own is the Escape key, which is what closes a dialog.
        assert_eq!(one(b"\x1b"), (Key::Escape, 1));
        // A truncated sequence is not a key either: the caller skips its first
        // byte rather than waiting for bytes that are not coming.
        assert_eq!(parse(b"\x1b[", Erase::CtrlH), None);
    }

    #[test]
    fn alt_arrives_as_an_escape_and_the_key_it_was_held_with() {
        // The terminals that send a chord with `Meta` held write it as `ESC`
        // and the key. `Alt+F` is `ESC f`, and the letter is folded the same
        // way a control byte is, so `ESC F` is the same chord.
        assert_eq!(one(b"\x1bf"), (Key::Alt('f'), 2));
        assert_eq!(one(b"\x1bF"), (Key::Alt('f'), 2));
        // `Ctrl+Alt+K` is `ESC` then the byte `Ctrl+K` is, which is what makes
        // the twenty-six chords of that shape reachable here at all.
        assert_eq!(one(b"\x1b\x0b"), (Key::CtrlAlt('k'), 2));
        assert_eq!(one(b"\x1b\x01"), (Key::CtrlAlt('a'), 2));
        // A space is the one key of that shape that is not a letter: the path
        // completion chord is `ESC` and NUL.
        assert_eq!(one(b"\x1b\x00"), (Key::CtrlAlt(' '), 2));
        // The three shapes that are not an Alt chord are still what they were.
        assert_eq!(one(b"\x1b"), (Key::Escape, 1));
        assert_eq!(one(b"\x1b[A"), (Key::Up, 3));
        assert_eq!(one(b"\x1b[12;2~"), (Key::ShiftFunction(2), 7));
    }

    #[test]
    fn alt_arrives_with_a_letter_a_terminal_writes_in_two_bytes() {
        // A menu letter is read off the translated label, so it is not always a
        // Latin one: `Alt+é` is `ESC` and the two bytes of `é`, and a Greek or a
        // Cyrillic letter is the same shape in two bytes rather than one.
        assert_eq!(one("\x1bé".as_bytes()), (Key::Alt('é'), 3));
        assert_eq!(one("\x1bΩ".as_bytes()), (Key::Alt('ω'), 3));
        // A letter three bytes wide -- a kana, an ideograph -- is one press too.
        assert_eq!(one("\x1b日".as_bytes()), (Key::Alt('日'), 4));
        // A capital is the same press, as the ASCII shape folds it too.
        assert_eq!(one("\x1bÉ".as_bytes()), (Key::Alt('é'), 3));
        // Half a character is not a key, and the escape does not swallow it:
        // nothing is read here, the caller drops the escape, and the bytes that
        // follow are the text they are -- which is what happened before.
        assert_eq!(parse(b"\x1b\xc3", Erase::CtrlH), None);
    }

    #[test]
    fn a_pasted_block_is_the_text_between_two_markers() {
        let block = b"\x1b[200~two\nlines\x1b[201~";
        let whole = Paste::Whole {
            text: "two\nlines".to_string(),
            len: block.len(),
        };
        assert_eq!(paste(block), whole);
        // The length is the block's, so the caller can go on with what follows
        // it in the same read.
        match paste(&[&block[..], b"x"].concat()) {
            Paste::Whole { len, .. } => assert_eq!(len, block.len()),
            other => panic!("{other:?}"),
        }
        // An empty paste is still a paste: nothing to insert, and the bytes to
        // skip are the markers.
        assert_eq!(
            paste(b"\x1b[200~\x1b[201~"),
            Paste::Whole {
                text: String::new(),
                len: 12
            }
        );
    }

    #[test]
    fn a_paste_is_searched_from_where_the_last_read_stopped() {
        // A ten megabyte block arrives a kilobyte at a time, and scanning it from
        // the beginning on every read is what made a large paste take tens of
        // seconds. The search resumes, and the closing marker still turns up when
        // it lands across the join -- which is the case the offset got wrong the
        // first time: the opening marker counted in the offset but not out of it.
        let mut block = PASTE_START.to_vec();
        block.extend(std::iter::repeat_n(b'x', 5000));
        let mut first = block.clone();
        first.extend_from_slice(&PASTE_END[..3]);
        assert_eq!(paste(&first), Paste::Body);
        assert_eq!(paste_from(&first, first.len()), Paste::Body);
        first.extend_from_slice(&PASTE_END[3..]);
        match paste_from(&first, first.len() - 3) {
            Paste::Whole { text, len } => {
                assert_eq!(text.len(), 5000);
                assert_eq!(len, first.len());
                assert_eq!(text, "x".repeat(5000));
            }
            other => panic!("a paste resumed past its own end: {other:?}"),
        }
        // A resume point at the very end gives the last five bytes back on
        // purpose: a marker whose first byte was the last one read is exactly
        // the case this back-off exists for, so the caller checks before it moves
        // the offset on rather than after.
        assert_eq!(paste_from(&first, first.len()), Paste::Body);
        assert!(matches!(paste(&first), Paste::Whole { .. }));
    }

    #[test]
    fn a_paste_is_told_apart_from_keys_and_from_a_half_arrived_one() {
        // The marker split across two reads, one byte at a time.
        for end in 1..PASTE_START.len() {
            assert_eq!(paste(&PASTE_START[..end]), Paste::Marker, "{end}");
        }
        // A body the terminal has not finished writing.
        assert_eq!(paste(b"\x1b[200~half"), Paste::Body);
        // Bytes that are not a paste at all.
        assert_eq!(paste(b"a"), Paste::No);
        assert_eq!(paste(b"\x1b[A"), Paste::No);
        assert_eq!(paste(b"\x1b[20"), Paste::Marker);
        assert_eq!(paste(b""), Paste::No);
        // A byte UTF-8 has no room for is dropped, and the rest of the block
        // is kept rather than refused with it.
        assert_eq!(
            paste(b"\x1b[200~a\xffb\x1b[201~"),
            Paste::Whole {
                text: "a\u{fffd}b".to_string(),
                len: 15
            }
        );
    }
}
