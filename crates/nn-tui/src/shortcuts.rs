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

//! The Shortcut Mapper, as the terminal draws it.
//!
//! The rows, the cursor and the rule that binds a chord are
//! `nn_shared::shortcuts`', so the two front-ends offer the same table in the
//! same order; what this module adds is the box of cells and the translation
//! from a terminal key to a chord.
//!
//! A terminal can only deliver some chords, so only those are bindable here: a
//! control letter, `Ctrl+Space`, the paging pair, the function keys, and the two
//! shapes `Alt` takes -- `Alt` and a letter, which arrives as `ESC` then the
//! letter, and `Ctrl+Alt` and a letter, which arrives as `ESC` then the control
//! byte. A plain character is refused rather than bound to nothing -- this shell
//! gives every printable key to the document, so a command bound to `j` would
//! never run, and a mapper that accepted it would be lying. `Ctrl+Shift` and a
//! letter is refused for the same reason from the other end: the terminal puts
//! the same byte on the wire for it as for `Ctrl` alone, so the shell could not
//! tell which one a user had pressed.
//!
//! Edits are written by the caller as they are made: leaving the box with a chord
//! half-captured cannot lose a binding that has already been pressed.

use nn_shared::keymap::{Chord, KeyName};
use nn_shared::shortcuts::{List, CAPTURE_HINT, HINT};

use crate::keys::{Erase, Key};
use crate::palette::Tone;
use crate::screen::{draw_frame, Grid};

/// The name over the top edge, which is the menu row's own words.
const TITLE: &str = " Shortcut Mapper ";

/// The chord `key` stands for, if the keymap can hold one for it.
///
/// This is the whole of what a terminal can bind, and the lookup that runs a
/// command reads it too, so what the mapper captures is exactly what the shell
/// will fire: the two cannot drift.
pub fn chord_of(key: Key) -> Option<Chord> {
    let chord = match key {
        // A space is the one key whose chord is not spelled as a character: the
        // keymap says `Space`, and folding the two spellings together here is
        // what lets `Ctrl+Space` reach word completion.
        Key::Ctrl(' ') => Chord {
            ctrl: true,
            shift: false,
            alt: false,
            key: KeyName::Space,
        },
        Key::Ctrl(ch) => Chord::from_char(ch, true, false, false),
        // The two shapes `Alt` takes on the wire, and the reason twenty-six of
        // the window's commands are reachable in a terminal at all: the window
        // binds `Ctrl+Alt+K` and a terminal writes it as `ESC` then `Ctrl+K`,
        // and `Alt` alone as `ESC` then the letter.
        Key::Alt(ch) => Chord::from_char(ch, false, false, true),
        // `Ctrl+Alt+Space` is the one chord of that shape whose key is not a
        // letter: the keymap says `Space` and the key arrives as NUL behind an
        // escape, so the two spellings are folded together here as well.
        Key::CtrlAlt(' ') => Chord {
            ctrl: true,
            shift: false,
            alt: true,
            key: KeyName::Space,
        },
        Key::CtrlAlt(ch) => Chord::from_char(ch, true, false, true),
        // The two chords that carry a modifier a letter cannot: a terminal sends
        // `Ctrl+PageDown` as a sequence, so the pair is named here and looked up
        // like any other binding.
        Key::CtrlPageUp | Key::CtrlPageDown => Chord {
            ctrl: true,
            shift: false,
            alt: false,
            key: if key == Key::CtrlPageUp {
                KeyName::PageUp
            } else {
                KeyName::PageDown
            },
        },
        // The four arrow chords, whose modifiers a terminal keeps inside the
        // sequence: the window's caret pair and the two that take one back.
        Key::CtrlAltUp | Key::CtrlAltDown | Key::CtrlAltShiftUp | Key::CtrlAltShiftDown => {
            Chord {
                ctrl: true,
                shift: matches!(key, Key::CtrlAltShiftUp | Key::CtrlAltShiftDown),
                alt: true,
                key: if matches!(key, Key::CtrlAltUp | Key::CtrlAltShiftUp) {
                    KeyName::Up
                } else {
                    KeyName::Down
                },
            }
        }
        // The paragraph pair and the word parts: the same arrow field with a
        // different modifier number, so `Ctrl+Up` is `1;5A` and a word part is
        // `1;7C`/`1;7D`.
        Key::CtrlUp | Key::CtrlDown => Chord {
            ctrl: true,
            shift: false,
            alt: false,
            key: if key == Key::CtrlUp {
                KeyName::Up
            } else {
                KeyName::Down
            },
        },
        Key::CtrlAltLeft | Key::CtrlAltRight => Chord {
            ctrl: true,
            shift: false,
            alt: true,
            key: if key == Key::CtrlAltLeft {
                KeyName::Left
            } else {
                KeyName::Right
            },
        },
        Key::Function(number) => Chord {
            ctrl: false,
            shift: false,
            alt: false,
            key: KeyName::Function(number),
        },
        // The two function-key chords a terminal can send with the modifier held:
        // `Shift+F2` is the previous bookmark and `Ctrl+F2` puts one on the
        // caret's line, both of them the window's own bindings.
        Key::ShiftFunction(number) => Chord {
            ctrl: false,
            shift: true,
            alt: false,
            key: KeyName::Function(number),
        },
        Key::CtrlFunction(number) => Chord {
            ctrl: true,
            shift: false,
            alt: false,
            key: KeyName::Function(number),
        },
        _ => return None,
    };
    Some(chord)
}

/// Whether a terminal can put `chord` on the wire, which is the same question
/// as whether this shell can ever fire it.
///
/// The shapes are exactly the ones [`chord_of`] can build out of a key that
/// [`parse`](crate::keys::parse) can return, and nothing else. A terminal has a
/// byte for `Ctrl` and a letter and no byte at all for the difference between
/// `Ctrl+S` and `Ctrl+Shift+S`; it sends the same `0x13` for both. A row that
/// printed `Ctrl+Shift+S` would therefore be advertising a chord that runs
/// Save, not Save As, which is why the menu asks this before it prints one. The
/// window hears the key itself and has no such question to answer.
pub fn deliverable(chord: &Chord, erase: Erase) -> bool {
    let (ctrl, shift, alt) = (chord.ctrl, chord.shift, chord.alt);
    match chord.key {
        // A letter is the only key a terminal carries a modifier with: `Ctrl`
        // as a control byte, `Alt` as an escape before it, `Ctrl+Alt` as both
        // at once. Anything held on top of those arrives as one of the three.
        KeyName::Char(ch) if ch.is_ascii_alphabetic() => {
            // `Ctrl+H` is the one letter whose control byte is also a key of its
            // own: on a terminal whose Backspace is `^H` the press is a
            // Backspace, and printing the chord beside Replace would promise
            // something that key cannot do.
            if erase == Erase::Backspace
                && ctrl
                && !alt
                && ch.eq_ignore_ascii_case(&'h')
            {
                return false;
            }
            matches!(
                (ctrl, shift, alt),
                (true, false, false) | (false, false, true) | (true, false, true)
            )
        }
        // `Ctrl+Space` is NUL and `Ctrl+Alt+Space` an escape and NUL, which is
        // how word completion and path completion reach here.
        KeyName::Space => matches!((ctrl, shift, alt), (true, false, false) | (true, false, true)),
        // The paging pair, whose modifier a terminal spells in the sequence
        // rather than in a byte.
        KeyName::PageUp | KeyName::PageDown => ctrl && !shift && !alt,
        // The arrows that carry a modifier in the sequence: `Ctrl` alone is the
        // paragraph pair, `Ctrl+Alt` the caret pair and the word parts, and the
        // pair that removes a caret is the last of those plus `Shift`.
        KeyName::Up | KeyName::Down => matches!(
            (ctrl, shift, alt),
            (true, false, false) | (true, false, true) | (true, true, true)
        ),
        KeyName::Left | KeyName::Right => ctrl && alt && !shift,
        // A function key carries no modifier, or one of the two a sequence can
        // say: `;2` for Shift and `;5` for Ctrl.
        KeyName::Function(_) => {
            matches!((ctrl, shift, alt), (false, false, false) | (false, true, false) | (true, false, false))
        }
        // An arrow, a digit, the comma Preferences sits on: these arrive as
        // themselves with no modifier attached, so no chord of that shape has
        // bytes a user could press.
        _ => false,
    }
}

/// The mapper's state and the box it draws.
pub struct Shortcuts {
    list: List,
    /// Whether a chord was bound or taken away since the box opened, so the shell
    /// can say what it wrote when the box closes.
    edited: bool,
}

impl Shortcuts {
    /// A closed mapper with the default keymap in hand.
    pub fn new() -> Self {
        Shortcuts {
            list: List::new(),
            edited: false,
        }
    }

    /// Opens the map with the saved macros and run commands after the fixed
    /// rows, so a chord can be given to one of them.
    pub fn open_with(
        &mut self,
        keymap: &nn_shared::keymap::Keymap,
        saved: &[nn_shared::action::Action],
        plugins: &[(String, Vec<String>)],
    ) {
        self.list.open_with(keymap, saved, plugins);
        self.edited = false;
    }

    /// Whether the box is on screen.
    pub fn is_open(&self) -> bool {
        self.list.is_open()
    }

    /// The keymap as edited so far.
    pub fn keymap(&self) -> &nn_shared::keymap::Keymap {
        self.list.keymap()
    }

    /// Whether the box is waiting for a chord.
    pub fn is_capturing(&self) -> bool {
        self.list.is_capturing()
    }

    /// Takes the "something was written" flag, so it is said once.
    pub fn take_edited(&mut self) -> bool {
        std::mem::take(&mut self.edited)
    }

    /// Handles a key, answering whether the keymap changed.
    ///
    /// Every key is taken while the box is up. While a chord is being waited for
    /// the key is the chord -- `Esc` is the exception, because the box itself is
    /// left with the same key and a capture has to be escapable -- and a key that
    /// is not a chord this shell can deliver leaves the wait where it was.
    pub fn handle(&mut self, key: Key) -> bool {
        if !self.list.is_open() {
            return false;
        }
        if self.list.is_capturing() {
            if key == Key::Escape {
                self.list.cancel_capture();
            } else if let Some(chord) = chord_of(key) {
                if self.list.capture(chord) {
                    self.edited = true;
                    return true;
                }
            }
            return false;
        }
        match key {
            Key::Down => self.list.move_selection(1),
            Key::Up => self.list.move_selection(-1),
            Key::Enter | Key::Right => self.list.begin_capture(),
            Key::Delete | Key::Backspace => {
                if self.list.unbind_selected() {
                    self.edited = true;
                    return true;
                }
            }
            Key::Escape => self.list.close(),
            _ => {}
        }
        false
    }

    /// Draws the box over whatever is on the grid.
    pub fn draw(&self, grid: &mut Grid) {
        if !self.list.is_open() {
            return;
        }
        let lines = self.list.lines();
        let hint = if self.is_capturing() {
            CAPTURE_HINT
        } else {
            HINT
        };
        let widest = lines
            .iter()
            .map(|line| line.chars().count())
            .chain(std::iter::once(hint.chars().count()))
            .max()
            .unwrap_or(0);
        // One column of padding each side, and the frame's own two.
        let width = (widest + 4).min(grid.width().saturating_sub(2));
        // The rows, the title over them, the hint under them and the two edges.
        let height = (lines.len() + 3).min(grid.height().saturating_sub(2));
        if width < 12 || height < 5 {
            return;
        }
        let left = (grid.width() - width) / 2;
        let top = (grid.height() - height) / 2;
        draw_frame(grid, left, top, width, height);
        grid.text(top, left + 1, TITLE, Tone::MenuHover);
        let hint_row = top + height - 1;
        grid.text(hint_row, left + 2, hint, Tone::Menu);
        let cursor = self.list.selected_index().saturating_sub(self.list.scroll());
        for (offset, line) in lines.iter().enumerate() {
            let row = top + 1 + offset;
            if row >= hint_row {
                break;
            }
            // The cursor row is lit whether or not it is the top one, and the
            // heading is never lit: it names the columns rather than being one.
            let lit = offset > 0 && offset - 1 == cursor;
            let tone = if lit { Tone::MenuHover } else { Tone::Menu };
            for column in left + 1..left + width - 1 {
                grid.put(row, column, ' ', tone);
            }
            let cut = nn_shared::results::truncate(line, width.saturating_sub(4));
            grid.text(row, left + 2, &cut, tone);
        }
    }
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_shared::action::Action;
    use nn_shared::keymap::Keymap;

    /// The box's cells as text, one string per row.
    fn drawn(shortcuts: &Shortcuts, rows: usize, width: usize) -> Vec<String> {
        let mut grid = Grid::new(width, rows);
        shortcuts.draw(&mut grid);
        (0..rows)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    /// The cell the first character of `needle` is drawn in.
    fn cell_of(shortcuts: &Shortcuts, needle: &str) -> (usize, usize) {
        let mut grid = Grid::new(100, 30);
        shortcuts.draw(&mut grid);
        for row in 0..30 {
            let text: String = (0..100).map(|column| grid.get(row, column).ch).collect();
            if let Some(at) = text.find(needle) {
                let column = text.get(..at).unwrap_or_default().chars().count();
                return (row, column);
            }
        }
        panic!("{needle} is not drawn");
    }

    #[test]
    fn the_box_is_closed_until_it_is_opened_and_escape_puts_it_away() {
        let mut shortcuts = Shortcuts::new();
        assert!(!shortcuts.is_open());
        assert!(drawn(&shortcuts, 30, 100).iter().all(|row| row.trim().is_empty()));
        shortcuts.open_with(&Keymap::default(), &[], &[]);
        assert!(shortcuts.is_open());
        let rows = drawn(&shortcuts, 30, 100).join("\n");
        assert!(rows.contains(" Shortcut Mapper "), "{rows}");
        // The two columns, the first command, and what the keys do.
        assert!(rows.contains("Command"), "{rows}");
        assert!(rows.contains("Shortcut"), "{rows}");
        let first = Action::BINDABLE[0].label();
        assert!(rows.contains(&first), "{rows}");
        assert!(rows.contains(HINT), "{rows}");
        // Escape closes without touching the keymap, so nothing is written.
        assert!(!shortcuts.handle(Key::Escape));
        assert!(!shortcuts.is_open());
        assert!(!shortcuts.take_edited());
        // A closed box takes nothing, so the document gets its keys back.
        assert!(!shortcuts.handle(Key::Down));
    }

    #[test]
    fn the_cursor_row_is_lit_and_moves_with_the_arrow_keys() {
        let mut shortcuts = Shortcuts::new();
        shortcuts.open_with(&Keymap::default(), &[], &[]);
        let second = Action::BINDABLE[1].label();
        let first = Action::BINDABLE[0].label();
        let (row, column) = cell_of(&shortcuts, &first);
        let mut grid = Grid::new(100, 30);
        shortcuts.draw(&mut grid);
        assert_eq!(grid.get(row, column).tone, Tone::MenuHover);
        shortcuts.handle(Key::Down);
        let mut grid = Grid::new(100, 30);
        shortcuts.draw(&mut grid);
        let (row, column) = cell_of(&shortcuts, &second);
        assert_eq!(grid.get(row, column).tone, Tone::MenuHover);
        // The heading is never lit: it names the columns rather than being one.
        let (row, column) = cell_of(&shortcuts, "Command");
        assert_eq!(grid.get(row, column).tone, Tone::Menu);
        // And back up again, clamping at the first row.
        shortcuts.handle(Key::Up);
        shortcuts.handle(Key::Up);
        let (row, column) = cell_of(&shortcuts, &first);
        let mut grid = Grid::new(100, 30);
        shortcuts.draw(&mut grid);
        assert_eq!(grid.get(row, column).tone, Tone::MenuHover);
    }

    #[test]
    fn enter_waits_for_a_chord_and_binding_it_says_the_map_changed() {
        let mut shortcuts = Shortcuts::new();
        shortcuts.open_with(&Keymap::default(), &[], &[]);
        assert!(!shortcuts.take_edited());
        // Enter starts the wait, and the hint under the rows says so.
        assert!(!shortcuts.handle(Key::Enter));
        assert!(shortcuts.is_capturing());
        let rows = drawn(&shortcuts, 30, 100).join("\n");
        assert!(rows.contains(CAPTURE_HINT), "{rows}");
        // The chord itself is the next key, and it lands on the first row.
        assert!(shortcuts.handle(Key::Ctrl('d')));
        assert!(!shortcuts.is_capturing());
        let chord = chord_of(Key::Ctrl('d')).expect("a control letter");
        assert_eq!(
            shortcuts.keymap().lookup(&chord),
            Some(Action::BINDABLE[0])
        );
        assert!(shortcuts.take_edited());
        // Said once: the flag is taken rather than read.
        assert!(!shortcuts.take_edited());
    }

    #[test]
    fn escape_cancels_the_wait_and_a_key_that_is_not_a_chord_keeps_it() {
        let mut shortcuts = Shortcuts::new();
        shortcuts.open_with(&Keymap::default(), &[], &[]);
        let before = shortcuts.keymap().clone();
        shortcuts.handle(Key::Enter);
        // A printable key is text to this shell, so it cannot be bound: the wait
        // stays where it was rather than ending on a chord that would never fire.
        assert!(!shortcuts.handle(Key::Char('j')));
        assert!(shortcuts.is_capturing());
        assert_eq!(shortcuts.keymap(), &before);
        // Escape is the one key that leaves the wait, and it binds nothing.
        assert!(!shortcuts.handle(Key::Escape));
        assert!(!shortcuts.is_capturing());
        assert_eq!(shortcuts.keymap(), &before);
        assert!(!shortcuts.take_edited());
        // The box is still up: the same key closes it on the next press.
        assert!(shortcuts.is_open());
        shortcuts.handle(Key::Escape);
        assert!(!shortcuts.is_open());
    }

    #[test]
    fn the_two_alt_shapes_are_chords_this_shell_can_bind() {
        // `Alt` and a letter, and `Ctrl+Alt` and a letter: the two shapes a
        // terminal writes with an escape. Without them the window's
        // `Ctrl+Alt+K` for the playground could not be pressed here at all.
        assert_eq!(
            chord_of(Key::Alt('f')),
            Some(Chord::from_char('f', false, false, true))
        );
        assert_eq!(
            chord_of(Key::CtrlAlt('k')),
            Some(Chord::from_char('k', true, false, true))
        );
        // The space of that shape keeps the keymap's own spelling, so the path
        // completion chord is the one the window binds rather than a second one.
        assert_eq!(
            chord_of(Key::CtrlAlt(' ')),
            Chord::parse("Ctrl+Alt+Space")
        );
        // A chord a terminal cannot send is still refused rather than guessed
        // at, which is what keeps the mapper's table honest.
        assert_eq!(chord_of(Key::Char('j')), None);
        assert_eq!(chord_of(Key::Escape), None);
    }

    #[test]
    fn the_caret_arrows_are_chords_the_keymap_can_hold() {
        // The window's pair, and the two that take a caret back: the two chords
        // the terminal now hears, so the caret rows are no longer menu-only.
        assert_eq!(chord_of(Key::CtrlAltUp), Chord::parse("Ctrl+Alt+Up"));
        assert_eq!(chord_of(Key::CtrlAltDown), Chord::parse("Ctrl+Alt+Down"));
        assert_eq!(
            chord_of(Key::CtrlAltShiftUp),
            Chord::parse("Ctrl+Alt+Shift+Up")
        );
        assert_eq!(
            chord_of(Key::CtrlAltShiftDown),
            Chord::parse("Ctrl+Alt+Shift+Down")
        );
        // The lookup they feed binds the pair, which is the whole point of the
        // shape being a chord rather than a second table.
        let keymap = Keymap::default();
        assert_eq!(
            keymap.lookup(&chord_of(Key::CtrlAltUp).expect("a chord")),
            Some(Action::AddCaretAbove)
        );
        assert_eq!(
            keymap.lookup(&chord_of(Key::CtrlAltShiftDown).expect("a chord")),
            Some(Action::RemoveCaretBelow)
        );
    }

    #[test]
    fn only_the_chords_a_terminal_can_send_are_deliverable() {
        let chord = |text: &str| Chord::parse(text).expect("a chord");
        let erase = Erase::CtrlH;
        // The three shapes a letter carries a modifier in.
        assert!(deliverable(&chord("Ctrl+S"), erase));
        assert!(deliverable(&chord("Alt+F"), erase));
        assert!(deliverable(&chord("Ctrl+Alt+K"), erase));
        // A terminal puts the same byte on the wire for `Ctrl+Shift+S` as for
        // `Ctrl+S`, so the shifted spelling is not a chord it can send.
        assert!(!deliverable(&chord("Ctrl+Shift+S"), erase));
        assert!(!deliverable(&chord("Ctrl+Alt+Shift+V"), erase));
        // The two space chords, and the paging pair, which travel in a sequence.
        assert!(deliverable(&chord("Ctrl+Space"), erase));
        assert!(deliverable(&chord("Ctrl+Alt+Space"), erase));
        assert!(!deliverable(&chord("Ctrl+Shift+Space"), erase));
        assert!(deliverable(&chord("Ctrl+PageDown"), erase));
        // A function key carries no modifier, or `Shift` or `Ctrl`.
        assert!(deliverable(&chord("F3"), erase));
        assert!(deliverable(&chord("Shift+F2"), erase));
        assert!(deliverable(&chord("Ctrl+F2"), erase));
        assert!(!deliverable(&chord("Alt+F2"), erase));
        // An arrow carries a modifier in the sequence, and only the two the
        // caret pair uses: `Ctrl+Alt` for the caret and `Ctrl+Alt+Shift` for
        // taking one back. `Ctrl+Shift+Up` would be the window's Move Line Up,
        // spelled with a modifier number this shell does not read.
        assert!(deliverable(&chord("Ctrl+Alt+Up"), erase));
        assert!(deliverable(&chord("Ctrl+Alt+Shift+Up"), erase));
        assert!(deliverable(&chord("Ctrl+Alt+Shift+Down"), erase));
        // And the four motions Scintilla puts on the same two families of arrow.
        assert!(deliverable(&chord("Ctrl+Up"), erase));
        assert!(deliverable(&chord("Ctrl+Down"), erase));
        assert!(deliverable(&chord("Ctrl+Alt+Left"), erase));
        assert!(deliverable(&chord("Ctrl+Alt+Right"), erase));
        // A bare arrow, or one with `Ctrl+Shift`, is a sequence this shell does
        // not read: the first has no modifier to carry and the second no
        // command to name.
        assert!(!deliverable(&chord("Left"), erase));
        assert!(!deliverable(&chord("Ctrl+Shift+Left"), erase));
        assert!(!deliverable(&chord("Ctrl+Shift+Up"), erase));
        assert!(!deliverable(&chord("Alt+Up"), erase));
        // Everything else arrives as itself: a comma, a bracket.
        assert!(!deliverable(&chord("Ctrl+,"), erase));
        assert!(!deliverable(&chord("Ctrl+["), erase));
        // `Ctrl+H` arrives on a terminal whose Backspace is `0x7f`, and does not
        // on one whose Backspace is `^H` -- where `Ctrl+Alt+H` still does,
        // because that one is an escape and then the byte.
        assert!(deliverable(&chord("Ctrl+H"), erase));
        assert!(!deliverable(&chord("Ctrl+H"), Erase::Backspace));
        assert!(deliverable(&chord("Ctrl+Alt+H"), Erase::Backspace));
    }

    #[test]
    fn delete_unbinds_the_row_and_says_whether_anything_changed() {
        let mut shortcuts = Shortcuts::new();
        shortcuts.open_with(&Keymap::default(), &[], &[]);
        assert!(shortcuts.handle(Key::Delete));
        assert!(shortcuts.take_edited());
        let first = Action::BINDABLE[0];
        assert_eq!(shortcuts.keymap().display(first), "");
        // The row shows a dash in the chord column, so the box says the command
        // has no key rather than looking like it was never drawn.
        let rows = drawn(&shortcuts, 30, 100);
        let line = rows
            .iter()
            .find(|row| row.contains(&first.label()))
            .unwrap_or_else(|| panic!("no row: {rows:?}"));
        assert!(line.contains('-'), "{line}");
        // A second delete changes nothing, so nothing is written again.
        assert!(!shortcuts.handle(Key::Delete));
        assert!(!shortcuts.take_edited());
    }
}
