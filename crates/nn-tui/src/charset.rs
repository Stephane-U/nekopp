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

//! The character panel, as the terminal draws it.
//!
//! The window's "Insert Character" palette is a floating grid of the 256 code
//! points of Latin-1, one cell each, with a pick inserting the character at the
//! caret. It exists for the characters a keyboard cannot produce: the
//! box-drawing set, the accented letters of a language the layout is not set to,
//! the currency signs.
//!
//! A terminal cell is already a square and the grid is already a table, so this
//! panel is the same table with a frame around it and no geometry of its own: 16
//! columns by 16 rows, the title on the top rule and the readout on the bottom
//! one. The window floats it over the text and so does this shell, in the middle
//! of the screen, which is where the boxes of both shells already go.
//!
//! It is a palette rather than a dialog, which is the window's rule and worth
//! keeping: only the six keys that move it, insert from it and put it away are
//! taken, and every other key still reaches the document, so a reader can keep
//! typing with the grid up. The control characters are shown and cannot be
//! inserted -- Notepad++ inserts them, which puts a NUL or a BEL into a text
//! file -- and the readout says `control` when the cursor stands on one.

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::{draw_frame, Grid};

/// Columns in the grid.
const COLUMNS: usize = 16;
/// Rows in the grid.
const ROWS: usize = 16;

/// The caption, with one cell of air inside it on each side, as the other boxes
/// of this shell write theirs.
const TITLE: &str = " Insert Character ";

/// The blank cells between the frame and the grid.
///
/// Two, where the window has eight pixels: a cell is the smallest step a
/// terminal has, so the padding is counted in cells and a table with a cell of
/// air round it reads as a table. Two rather than one because the bottom rule
/// carries the readout, and the longest of those -- a control character's code
/// point, its decimal value and the word `control` -- is nineteen cells, which
/// the interior has to hold with the caption's own width left over.
const PADDING: usize = 2;

/// The glyph drawn in a cell whose character would otherwise be invisible.
///
/// A space is a real character and has to be selectable, but a blank cell is
/// indistinguishable from a cell that failed to draw. The middle dot is the
/// mark this shell already uses for a space, so the two agree.
const BLANK: char = '\u{b7}';

/// The glyph drawn in a cell that holds a character with no glyph.
///
/// The same square the view marks use, for the same reason: the box says "a
/// character is here and has nothing to draw".
const GLYPHLESS: char = '\u{25a1}';

/// Whether `byte` can be inserted into a document.
///
/// The control characters are shown but not insertable, which is the window's
/// rule: they are invisible in an editor and a surprise for every tool that
/// reads the file afterwards.
fn insertable(byte: u8) -> bool {
    !char::from(byte).is_control()
}

/// What a key did to the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Not one of the six keys the grid uses: it belongs to whoever asks next.
    Passed,
    /// The cursor moved.
    Moved,
    /// `Enter`: the character under the cursor is to be inserted.
    Insert,
    /// `Escape`: the grid is put away.
    Closed,
}

/// The floating character grid and where its cursor stands.
pub struct Charset {
    open: bool,
    /// The byte the cursor is on, for the readout and the highlight.
    hover: Option<u8>,
}

impl Charset {
    /// A closed grid with no character under the cursor.
    pub fn new() -> Self {
        Charset {
            open: false,
            hover: None,
        }
    }

    /// Whether the grid is on screen.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the grid with its cursor on the first cell.
    ///
    /// On the first cell rather than nowhere: a grid with no cursor draws no
    /// highlight and reads no code point, and a reader who presses `Enter` on it
    /// would be pressing `Enter` on nothing.
    pub fn open(&mut self) {
        self.open = true;
        self.hover = Some(0);
    }

    /// Puts the grid away, and its cursor with it.
    pub fn close(&mut self) {
        self.open = false;
        self.hover = None;
    }

    /// Opens the grid if it is closed and closes it if it is open.
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    /// The character an `Enter` on the cursor would insert.
    ///
    /// `None` for a control character, so the caller cannot insert one by
    /// forgetting to ask [`insertable`].
    pub fn hovered_char(&self) -> Option<char> {
        self.hover
            .filter(|byte| insertable(*byte))
            .map(char::from)
    }

    /// Steps the cursor by `(dx, dy)` cells, wrapping at the edges.
    ///
    /// Wrapping rather than clamping because the arrows are how a cell is
    /// reached without a mouse, and stopping dead at the last column would make
    /// the far side of the grid unreachable from the near side.
    pub fn move_hover(&mut self, dx: isize, dy: isize) {
        let current = self.hover.unwrap_or(0) as isize;
        let col = current % COLUMNS as isize;
        let row = current / COLUMNS as isize;
        let col = (col + dx).rem_euclid(COLUMNS as isize);
        let row = (row + dy).rem_euclid(ROWS as isize);
        self.hover = Some((row * COLUMNS as isize + col) as u8);
    }

    /// The readout on the bottom rule.
    ///
    /// The code point in hex and in decimal, because the two are used for
    /// different things: hex is what a source file or a font tool wants, decimal
    /// is what a character-map reference lists. The words are the window's, so
    /// the two shells name the same cell the same way.
    pub fn readout(&self) -> String {
        match self.hover {
            None => String::new(),
            Some(byte) => {
                let mut out = format!("U+{byte:04X} ({byte})");
                if !insertable(byte) {
                    out.push_str("  control");
                }
                out
            }
        }
    }

    /// Handles one key, answering what it did.
    ///
    /// The four arrows, `Enter` and `Escape`: everything else is the document's,
    /// which is the whole difference between a palette and a dialog.
    pub fn handle(&mut self, key: Key) -> Step {
        if !self.open {
            return Step::Passed;
        }
        match key {
            Key::Left => self.move_hover(-1, 0),
            Key::Right => self.move_hover(1, 0),
            Key::Up => self.move_hover(0, -1),
            Key::Down => self.move_hover(0, 1),
            Key::Enter => return Step::Insert,
            Key::Escape => {
                self.close();
                return Step::Closed;
            }
            _ => return Step::Passed,
        }
        Step::Moved
    }

    /// The glyph and tone of the cell holding `byte`.
    ///
    /// A whitespace character is a dot and a character with no glyph is a box,
    /// both because a table with holes in it reads as a bug rather than as a
    /// decision; the box is drawn dim as well, since it is the one thing in the
    /// grid that cannot be inserted.
    fn cell(byte: u8, lit: bool) -> (char, Tone) {
        if lit {
            let ch = Self::glyph(byte).0;
            return (ch, Tone::MenuHover);
        }
        let (ch, dim) = Self::glyph(byte);
        (ch, if dim { Tone::MenuDim } else { Tone::Menu })
    }

    /// The glyph for `byte`, and whether it is dim.
    fn glyph(byte: u8) -> (char, bool) {
        let ch = char::from(byte);
        if ch.is_control() {
            (GLYPHLESS, true)
        } else if ch.is_whitespace() {
            (BLANK, false)
        } else {
            (ch, false)
        }
    }

    /// Draws the box over whatever is on the grid.
    pub fn draw(&self, grid: &mut Grid) {
        if !self.open {
            return;
        }
        // The frame's two columns, the padding each side, and one cell per
        // character.
        let width = COLUMNS + 2 + 2 * PADDING;
        let height = ROWS + 2;
        let interior = width - 2;
        if grid.width() < width + 2 || grid.height() < height + 2 {
            return;
        }
        let left = (grid.width() - width) / 2;
        let top = (grid.height() - height) / 2;
        draw_frame(grid, left, top, width, height);
        // The caption sits on the rule rather than in a row of its own: the grid
        // is the content, and the window's caption is on its frame too.
        let caption: String = TITLE.chars().take(interior).collect();
        let centred = left + 1 + (interior - caption.chars().count()) / 2;
        grid.text(top, centred, &caption, Tone::MenuHover);
        // The readout is written over the bottom rule rather than inside the
        // box: the whole interior belongs to the grid, and a row taken from it
        // for a caption would move the table under the cursor. The rule is
        // `width - 2` cells long, which is exactly what the longest of these
        // reads out -- the code point, its decimal value and `control` -- so it
        // fits between the two corners.
        let readout = self.readout();
        if !readout.is_empty() {
            let cut = nn_shared::results::truncate(&readout, interior);
            // Right-aligned, which is the corner the window keeps it in.
            let span = cut.chars().count();
            grid.text(top + height - 1, left + width - 1 - span, &cut, Tone::Menu);
        }
        for row in 0..ROWS {
            for column in 0..COLUMNS {
                let byte = (row * COLUMNS + column) as u8;
                let lit = self.hover == Some(byte);
                let (ch, tone) = Self::cell(byte, lit);
                let at = left + 1 + PADDING + column;
                grid.put(top + 1 + row, at, ch, tone);
            }
        }
    }
}

impl Default for Charset {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The box's cells as text, one string per row.
    fn drawn(charset: &Charset, rows: usize, width: usize) -> Vec<String> {
        let mut grid = Grid::new(width, rows);
        charset.draw(&mut grid);
        (0..rows)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn the_grid_is_closed_until_it_is_opened_and_escape_puts_it_away() {
        let mut charset = Charset::new();
        assert!(!charset.is_open());
        assert!(drawn(&charset, 24, 60).iter().all(|row| row.trim().is_empty()));
        // A closed grid takes nothing, so the document gets every key back.
        assert_eq!(charset.handle(Key::Left), Step::Passed);
        charset.open();
        assert!(charset.is_open());
        assert_eq!(charset.hover, Some(0));
        assert_eq!(charset.handle(Key::Escape), Step::Closed);
        assert!(!charset.is_open());
        assert_eq!(charset.hover, None);
    }

    #[test]
    fn the_cursor_wraps_at_the_edges_and_the_readout_follows_it() {
        let mut charset = Charset::new();
        charset.open();
        // The first cell is a control character: shown, and refused.
        assert_eq!(charset.readout(), "U+0000 (0)  control");
        assert_eq!(charset.hovered_char(), None);
        // The arrows wrap, so the leftmost column has a neighbour on its right.
        charset.move_hover(-1, 0);
        assert_eq!(charset.hover, Some(15));
        charset.move_hover(1, 0);
        assert_eq!(charset.hover, Some(0));
        // `Space` sits at 0x20: the third row, first column.
        charset.move_hover(0, 2);
        assert_eq!(charset.hover, Some(32));
        assert_eq!(charset.readout(), "U+0020 (32)");
        assert_eq!(charset.hovered_char(), Some(' '));
        // And `A` at 0x41, two rows further down and one column right: the
        // readout names the code point in hex and in decimal, which is what the
        // two different readers of it want.
        charset.move_hover(0, 2);
        charset.move_hover(1, 0);
        assert_eq!(charset.readout(), "U+0041 (65)");
        assert_eq!(charset.hovered_char(), Some('A'));
    }

    #[test]
    fn a_control_character_is_shown_as_a_box_and_cannot_be_inserted() {
        let mut charset = Charset::new();
        charset.open();
        let rows = drawn(&charset, 20, 40);
        let joined = rows.join("\n");
        // The first row of the grid is the sixteen control characters of C0.
        assert!(joined.contains('\u{25a1}'), "{joined}");
        // A space is a dot rather than a blank, so the cell reads as a cell.
        assert_eq!(Charset::glyph(b' '), (BLANK, false));
        assert_eq!(Charset::glyph(0x7f), (GLYPHLESS, true));
        assert_eq!(Charset::glyph(b'A'), ('A', false));
        // The Latin-1 half is the character itself, and insertable.
        assert_eq!(charset.hovered_char(), None);
        charset.move_hover(1, 4);
        assert_eq!(charset.hovered_char(), Some('A'));
    }

    #[test]
    fn the_box_is_centred_and_carries_its_caption_and_readout() {
        let mut charset = Charset::new();
        charset.open();
        let rows = drawn(&charset, 24, 40);
        let (left, top) = ((40 - (COLUMNS + 2 + 2 * PADDING)) / 2, (24 - (ROWS + 2)) / 2);
        assert_eq!(rows[top].chars().nth(left), Some('\u{250c}'), "{:?}", rows[top]);
        assert!(rows[top].contains("Insert Character"), "{:?}", rows[top]);
        // The readout is on the bottom rule, where the window keeps it in the
        // corner above the grid.
        let bottom = top + ROWS + 1;
        assert!(rows[bottom].contains("U+0000 (0)  control"), "{:?}", rows[bottom]);
        // The cursor is lit, and the cell beside it is dim: the first row is the
        // sixteen control characters, which are shown and cannot be inserted.
        let mut grid = Grid::new(40, 24);
        charset.draw(&mut grid);
        let first = left + 1 + PADDING;
        assert_eq!(grid.get(top + 1, first).tone, Tone::MenuHover);
        assert_eq!(grid.get(top + 1, first + 1).tone, Tone::MenuDim);
        // A letter of the Latin-1 half is drawn as itself, in the box's plain ink:
        // `A` is 0x41, four rows down and one column right of the first cell.
        assert_eq!(grid.get(top + 5, first + 1).ch, 'A');
        assert_eq!(grid.get(top + 5, first + 1).tone, Tone::Menu);
    }

    #[test]
    fn the_keys_the_grid_does_not_use_belong_to_the_document() {
        let mut charset = Charset::new();
        charset.open();
        // A letter, a chord, a page turn: all the document's.
        assert_eq!(charset.handle(Key::Char('x')), Step::Passed);
        assert_eq!(charset.handle(Key::PageDown), Step::Passed);
        assert_eq!(charset.handle(Key::Enter), Step::Insert);
        // `Enter` leaves the grid up, which is what makes it a palette: the
        // box-drawing set is used a row at a time.
        assert!(charset.is_open());
        assert_eq!(charset.handle(Key::Down), Step::Moved);
    }
}
