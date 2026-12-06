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

//! The Style Configurator, in cells.
//!
//! The window's dialog is a list of sixteen colours with a swatch beside each
//! one. The list, the palette and the step between two colours are all in
//! `nn-shared`, so this file is the drawing: a box, a lit row, a sample of each
//! colour, and the keys the window's own hint line names.
//!
//! A terminal shows a colour by drawing with it, and there are two ways a colour
//! can be drawn: as glyphs, or as the cell behind them. A slot that paints text
//! gets four blocks in its colour; one that paints a background -- the page, the
//! selection, the caret, the gutter -- gets four cells of it. That is the same
//! distinction the window's swatch makes by filling a rectangle, and it is why
//! the sample column is not one shape for every row.
//!
//! Two of the sixteen are the window's alone. The terminal paints plain text
//! with the slot called `Text` rather than a default style of its own, and it does
//! not paint the caret's line at all, so `Default text` and `Current line` say so
//! instead of offering a colour that would change nothing. The rows are still
//! there, in the same order, for the reason the preferences dialog keeps its two
//! unusable rows: one list, either dialog, nothing silently missing.

use nn_core::stylers::Stylers;
use nn_shared::settings::Settings;
use nn_shared::styles::{self, Attribute, Pane, Row};
use nn_shared::theme::{record, step, step_colour, Slot, Theme};

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::Grid;

/// The title on the box, and the keys along its bottom edge.
///
/// Both are the window's own sentences, word for word: the dialog is the same
/// dialog, and a user who has read one hint line has read the other.
const TITLE: &str = "Style Configurator";

/// The characters a slot's sample is made of.
const GLYPH: &str = "████";
/// The four cells of a slot that paints a background.
const BLOCK: &str = "    ";
/// How many cells either sample covers, counted in characters rather than bytes:
/// a block is three bytes and one cell.
const SAMPLE: usize = 4;

/// What a row shows instead of a colour the terminal cannot draw.
///
/// A reason, not a value: a hex triplet beside a row whose colour changes nothing
/// would be the one dishonest thing in the box.
fn undrawn(slot: Slot) -> Option<&'static str> {
    match slot {
        Slot::Default => Some("follows Text"),
        Slot::CurrentLine => Some("not painted here"),
        _ => None,
    }
}

/// Whether `slot` paints the cells behind the text rather than the text itself.
fn paints_behind(slot: Slot) -> bool {
    matches!(
        slot,
        Slot::Background | Slot::Selection | Slot::Caret | Slot::Gutter
    )
}

/// The tone a slot's sample is drawn in.
///
/// Eight of the sixteen are syntax colours and have a tone each; the rest are the
/// page, the gutter, the caret and the selection, which the terminal draws with
/// the tones of those names. `Default text` borrows the plain tone because that is
/// what the terminal paints plain text with, and `Current line` gives the gutter's,
/// which is the nearest thing the terminal has to a line's own colour.
fn tone_of(slot: Slot) -> Tone {
    match slot {
        Slot::Default | Slot::Foreground => Tone::Text,
        Slot::Keyword => Tone::Keyword,
        Slot::Type => Tone::Type,
        Slot::String => Tone::String,
        Slot::Comment => Tone::Comment,
        Slot::Number => Tone::Number,
        Slot::Function => Tone::Function,
        Slot::Operator => Tone::Operator,
        Slot::Preprocessor => Tone::Preprocessor,
        Slot::Gutter | Slot::LineNumber => Tone::Gutter,
        Slot::Selection => Tone::Selection,
        Slot::Caret => Tone::Caret,
        Slot::Background => Tone::Text,
        Slot::CurrentLine => Tone::Gutter,
    }
}

/// What a key did to the editor's colours.
///
/// The two panes write to two different places -- a theme slot to `settings.txt`,
/// a language's category to `stylers.xml` -- and the shell has to put the right
/// one on the screen, so the dialog says which rather than a bare `bool`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changed {
    /// Nothing the screen draws.
    None,
    /// A theme colour, so the theme has to be resolved again.
    Theme,
    /// A language's category, so the set has to be handed back.
    Table,
}

/// The colours the editor draws with, and which of them is lit.
pub struct Styles {
    open: bool,
    /// The lit row of the pane in front.
    selected: usize,
    /// Which pane is in front.
    pane: usize,
    /// The panes: the theme's sixteen colours, then one per table the set names.
    panes: Vec<Pane>,
    /// The style tables being edited.
    ///
    /// A copy, held from the moment the box opens: the shell takes it on every
    /// change so the grid follows, and writes it to the file when the box closes.
    set: Stylers,
    /// Whether anything in the set has changed, which is what decides whether
    /// closing the box writes the file.
    dirty: bool,
}

impl Styles {
    pub fn new() -> Self {
        Styles {
            open: false,
            selected: 0,
            pane: 0,
            panes: vec![Pane::Theme],
            set: Stylers::new(nn_shared::styles::DEFAULT_STEM),
            dirty: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the box on the theme's colours and the set in force.
    ///
    /// `language` is the document in front's language: when the set names a
    /// table for it the box opens there, which is what the window's dialog does
    /// with the same argument.
    pub fn open(&mut self, set: Stylers, language: Option<&str>) {
        let (panes, wanted) = styles::panes(&set, language);
        self.panes = panes;
        self.pane = wanted;
        self.set = set;
        self.selected = 0;
        self.dirty = false;
        self.open = true;
    }

    /// Closes the box, answering whether the set needs writing.
    ///
    /// The answer is taken before the flag is cleared, and only once: a box
    /// opened to look at the colours has to leave the file alone, because
    /// `Stylers::save` renders the model and a `stylers.xml` from Notepad++
    /// carries rows this build has no slot for.
    pub fn close(&mut self) -> bool {
        self.open = false;
        std::mem::take(&mut self.dirty)
    }

    /// Whether the set has an edit the file does not have yet, taken as the
    /// answer so it is given once.
    ///
    /// The box closes inside [`handle`](Self::handle), so the shell reads this
    /// straight after the key that dismissed it: a second read has nothing to
    /// report, which is what stops one edit being written twice.
    pub fn took_edits(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// The pane in front.
    pub fn pane(&self) -> &Pane {
        self.panes.get(self.pane).unwrap_or(&Pane::Theme)
    }

    /// The style tables as edited so far.
    pub fn set(&self) -> &Stylers {
        &self.set
    }

    /// How many rows the pane in front has.
    fn row_count(&self) -> usize {
        styles::rows_in(self.pane())
    }

    /// The row at `index` of the pane in front.
    fn row(&self, index: usize) -> Option<Row> {
        styles::row_at(self.pane(), index)
    }

    /// The lit row.
    fn selected_row(&self) -> Option<Row> {
        self.row(self.selected)
    }

    /// The row that is lit. Only the tests ask: the shell draws the lit row from
    /// the field itself.
    #[cfg(test)]
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Which row is lit, clamped to the list. Only the tests ask.
    #[cfg(test)]
    pub fn set_selected(&mut self, index: usize) {
        self.selected = index.min(self.row_count().saturating_sub(1));
    }

    /// Handles one key, and says what it changed.
    ///
    /// Every key that arrives while the box is up stops here, whether it did
    /// anything or not: a modal that let an arrow through would move the text
    /// behind the box, and the box would then be describing a caret the reader
    /// cannot see. The answer is narrower than that -- which of the two places the
    /// edit went to, so the shell can put the right one back on the screen -- so a
    /// key that walked the list is [`Changed::None`].
    pub fn handle(&mut self, key: Key, settings: &mut Settings, theme: &Theme) -> Changed {
        if !self.open {
            return Changed::None;
        }
        let rows = self.row_count();
        match key {
            // The window's hint says Esc, and Esc is what a modal box in a
            // terminal is dismissed with; Enter is what a reader presses next, so
            // it closes too rather than being the one key that does nothing.
            Key::Escape | Key::Enter => {
                self.close();
                Changed::None
            }
            Key::Up => {
                self.selected = self.selected.saturating_sub(1);
                Changed::None
            }
            Key::Down => {
                self.selected = (self.selected + 1).min(rows.saturating_sub(1));
                Changed::None
            }
            Key::PageUp => {
                self.selected = 0;
                Changed::None
            }
            Key::PageDown => {
                self.selected = rows.saturating_sub(1);
                Changed::None
            }
            // The panes, walked forwards: a cell grid has one `Tab` and no
            // `Shift+Tab` to walk back with, which is the one place this box is
            // narrower than the window's.
            Key::Tab => {
                if self.panes.len() > 1 {
                    self.pane = (self.pane + 1) % self.panes.len();
                    self.selected = self.selected.min(self.row_count().saturating_sub(1));
                }
                Changed::None
            }
            Key::Left => self.step(settings, theme, -1),
            Key::Right => self.step(settings, theme, 1),
            Key::Char(letter) => match Attribute::from_letter(letter) {
                Some(attribute) => self.toggle(attribute, theme),
                None => Changed::None,
            },
            _ => Changed::None,
        }
    }

    /// Flips one attribute of the lit row of a language's table.
    ///
    /// Nothing happens on the theme pane: a theme colour has no bold face, and
    /// the three bits belong to a table's own rows.
    fn toggle(&mut self, attribute: Attribute, theme: &Theme) -> Changed {
        let Some(row @ Row::Category(_)) = self.selected_row() else {
            return Changed::None;
        };
        let old = styles::attributes(&self.set, self.pane(), row);
        let mut code = 0;
        for (index, kind) in [Attribute::Bold, Attribute::Italic, Attribute::Underline]
            .into_iter()
            .enumerate()
        {
            if old[index] {
                code |= kind.bit();
            }
        }
        let pane = self.pane().clone();
        let code = code ^ attribute.bit();
        if styles::write(&mut self.set, &pane, row, None, Some(code), theme) {
            self.dirty = true;
            Changed::Table
        } else {
            Changed::None
        }
    }

    /// Steps the lit slot's colour through the palette, writing the override into
    /// `settings`.
    ///
    /// The colour a step starts from is the one on screen -- `theme` is the base
    /// palette with every override applied -- so a slot changed by hand keeps its
    /// place in the palette rather than jumping to the first entry.
    ///
    /// The row the terminal cannot draw takes the key and writes nothing, which is
    /// the rule the preferences dialog follows for the rows it cannot honour: the
    /// settings file is shared with the window, so a press here must never write a
    /// colour this front-end would then ignore.
    fn step(&mut self, settings: &mut Settings, theme: &Theme, delta: i32) -> Changed {
        let Some(row) = self.selected_row() else {
            return Changed::None;
        };
        match row {
            Row::Slot(slot) => {
                if undrawn(slot).is_some() {
                    return Changed::None;
                }
                match step(slot, theme, delta) {
                    Some(color) => {
                        record(&mut settings.styles, slot, color);
                        Changed::Theme
                    }
                    None => Changed::None,
                }
            }
            Row::Category(_) => {
                let current = styles::colour(&self.set, self.pane(), row, theme);
                let Some(next) = step_colour(current, delta) else {
                    return Changed::None;
                };
                let pane = self.pane().clone();
                if styles::write(&mut self.set, &pane, row, Some(next), None, theme) {
                    self.dirty = true;
                    Changed::Table
                } else {
                    Changed::None
                }
            }
        }
    }

    /// The first row drawn, chosen so the lit one is always inside the box.
    fn first(&self, shown: usize) -> usize {
        if shown == 0 || self.selected < shown {
            0
        } else {
            self.selected + 1 - shown
        }
    }

    /// Draws the box over whatever is on the grid.
    ///
    /// One list, two panes: the theme's sixteen colours or a language's nine
    /// categories. What differs between them is where a row's colour comes from,
    /// what its value column says, and whether a sample can be drawn at all -- a
    /// theme row the terminal does not paint says so instead of offering a colour
    /// that would change nothing.
    pub fn draw(&self, grid: &mut Grid, theme: &Theme) {
        if !self.open {
            return;
        }
        let width = grid.width();
        let height = grid.height();
        let rows = self.row_count();
        let pairs: Vec<(Row, &'static str)> = (0..rows)
            .filter_map(|index| self.row(index).map(|row| (row, styles::label(row))))
            .collect();
        let labels = pairs
            .iter()
            .map(|(_, label)| label.chars().count())
            .max()
            .unwrap_or(0);
        let reasons = if matches!(self.pane(), Pane::Theme) {
            Slot::ALL
                .iter()
                .filter_map(|slot| undrawn(*slot))
                .map(|reason| reason.chars().count())
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        // One column of padding, the label, two between the label and its sample,
        // the sample, two more, then the hex value or the reason -- and one column
        // of padding and one of border at the far end. The hint line is drawn along
        // the bottom inside the same box, so it sets a floor on the width: a box
        // narrower than its own keys would say what to press over the border. A
        // table's value column is the hex plus the three attribute letters, which
        // is eight characters wider than a plain one.
        let widest_value = pairs
            .iter()
            .map(|(row, _)| styles::value(&self.set, self.pane(), *row, theme).chars().count())
            .max()
            .unwrap_or(7);
        let content = labels + SAMPLE + reasons.max(widest_value) + 8;
        let hint = styles::hint(self.pane());
        let widest = content.max(hint.chars().count() + 4);
        let box_width = widest.min(width.saturating_sub(2)).max(24.min(width));
        let box_height = (rows + 4).min(height.saturating_sub(2));
        if box_height < 5 || box_width < 12 {
            return;
        }
        let left = (width - box_width) / 2;
        let top = (height - box_height) / 2;
        let title = format!("{} -- {}", TITLE, styles::pane_name(&self.set, self.pane()));
        draw_box(grid, left, top, box_width, box_height, &title);
        let hint_at = top + box_height - 1;
        let hint_column = left + box_width.saturating_sub(2 + hint.chars().count());
        grid.text(hint_at, hint_column, hint, Tone::MenuHover);

        // The rows that fit between the top border and the hint line, and the
        // window of the list that keeps the lit row in it.
        let shown = hint_at.saturating_sub(top + 2);
        let first = self.first(shown);
        let sample_at = left + 2 + labels + 2;
        for (offset, (row, label)) in pairs.iter().enumerate().skip(first).take(shown) {
            let at = top + 2 + offset - first;
            let lit = offset == self.selected;
            let row_tone = if lit { Tone::MenuHover } else { Tone::Menu };
            for column in left + 1..left + box_width - 1 {
                grid.put(at, column, ' ', row_tone);
            }
            grid.text(at, left + 2, label, row_tone);
            let slot_of_row = match row {
                Row::Slot(slot) => Some(*slot),
                Row::Category(style) => Slot::ALL.get(*style as usize).copied(),
            };
            let undrawn_reason = match slot_of_row {
                Some(slot) if matches!(self.pane(), Pane::Theme) => undrawn(slot),
                _ => None,
            };
            match undrawn_reason {
                // No sample and no hex: the reason takes the value column.
                Some(reason) => {
                    let column = left + box_width - 2 - reason.chars().count();
                    grid.text(at, column, reason, row_tone);
                }
                None => {
                    let tone = slot_of_row.map(tone_of).unwrap_or(Tone::Text);
                    let behind = slot_of_row.is_some_and(paints_behind);
                    let sample = if behind { BLOCK } else { GLYPH };
                    grid.text(at, sample_at, sample, tone);
                    let value = styles::value(&self.set, self.pane(), *row, theme);
                    let column = left + box_width - 2 - value.chars().count();
                    grid.text(at, column, &value, row_tone);
                }
            }
        }
    }
}

impl Default for Styles {
    fn default() -> Self {
        Styles::new()
    }
}

/// A colour the way the window writes it, so the two dialogs read alike.
///
/// The box itself asks `nn_shared::styles::value`, which words a row's colour the
/// same way; this is what the tests spell their expectations with.
#[cfg(test)]
fn hex(color: nn_shared::color::Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", color.0, color.1, color.2)
}

/// The border of a box with `title` written over its top edge.
fn draw_box(grid: &mut Grid, left: usize, top: usize, width: usize, height: usize, title: &str) {
    for column in left..left + width {
        grid.put(top, column, '─', Tone::MenuBorder);
        grid.put(top + height - 1, column, '─', Tone::MenuBorder);
    }
    for row_at in top..top + height {
        grid.put(row_at, left, '│', Tone::MenuBorder);
        grid.put(row_at, left + width - 1, '│', Tone::MenuBorder);
    }
    grid.put(top, left, '┌', Tone::MenuBorder);
    grid.put(top, left + width - 1, '┐', Tone::MenuBorder);
    grid.put(top + height - 1, left, '└', Tone::MenuBorder);
    grid.put(top + height - 1, left + width - 1, '┘', Tone::MenuBorder);
    // One space of padding each side, which is what keeps a title from running
    // into the corner.
    grid.text(top, left + 1, &format!(" {title} "), Tone::MenuHover);
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::stylers::{Category, LangStyles};
    use nn_shared::color::Rgb;
    use nn_shared::theme::{effective_theme, PALETTE};

    /// The theme the shell hands the dialog: the base palette with the overrides
    /// already applied, re-resolved after every press exactly as the shell does it.
    fn shown(settings: &Settings) -> Theme {
        effective_theme(Theme::DARK, &settings.styles)
    }

    fn dialog() -> Styles {
        let mut styles = Styles::new();
        styles.open(Stylers::new("stylers"), None);
        styles
    }

    /// A set with one table for Python, whose keyword colour is `color`.
    fn python(color: Rgb) -> Stylers {
        let mut set = Stylers::new("stylers");
        let mut table = LangStyles::new("python", "Python");
        table.set(
            nn_core::style::KEYWORD,
            Some(Category::new(Some(nn_core::Rgb8::new(color.0, color.1, color.2)), None)),
        );
        set.tables.push(table);
        set
    }

    /// A dialog open on a set with one language in it.
    fn language_dialog() -> Styles {
        let mut styles = Styles::new();
        styles.open(python(Rgb::new(0x11, 0x22, 0x33)), None);
        styles
    }

    /// What the dialog puts on an 80 by 24 grid, as text.
    fn screen(styles: &Styles, theme: &Theme) -> String {
        let mut grid = Grid::new(80, 24);
        styles.draw(&mut grid, theme);
        (0..24)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_closed_dialog_takes_no_keys() {
        let mut styles = Styles::new();
        let mut settings = Settings::default();
        assert_eq!(
            styles.handle(Key::Down, &mut settings, &Theme::DARK),
            Changed::None
        );
        assert_eq!(styles.selected(), 0);
        assert!(settings.styles.is_empty());
    }

    #[test]
    fn the_arrows_walk_the_sixteen_slots() {
        let mut styles = dialog();
        let mut settings = Settings::default();
        for _ in 0..Slot::ALL.len() + 3 {
            styles.handle(Key::Down, &mut settings, &Theme::DARK);
        }
        assert_eq!(styles.selected(), Slot::ALL.len() - 1);
        for _ in 0..Slot::ALL.len() + 3 {
            styles.handle(Key::Up, &mut settings, &Theme::DARK);
        }
        assert_eq!(styles.selected(), 0);
        // Page keys go to the ends rather than by a screenful, which is what the
        // preferences dialog does and what a list of sixteen wants.
        styles.handle(Key::PageDown, &mut settings, &Theme::DARK);
        assert_eq!(styles.selected(), Slot::ALL.len() - 1);
        styles.handle(Key::PageUp, &mut settings, &Theme::DARK);
        assert_eq!(styles.selected(), 0);
    }

    #[test]
    fn stepping_a_row_writes_the_style_line_the_window_writes() {
        let mut styles = dialog();
        let mut settings = Settings::default();
        styles.set_selected(1); // Keyword
        let at = PALETTE
            .iter()
            .position(|&color| color == Slot::Keyword.get(&Theme::DARK))
            .expect("the dark keyword colour is in the palette");
        let theme = shown(&settings);
        assert_eq!(
            styles.handle(Key::Right, &mut settings, &theme),
            Changed::Theme
        );
        assert_eq!(settings.styles, vec![(Slot::Keyword, PALETTE[at + 1])]);
        // And back again, which replaces the entry rather than adding a second.
        let theme = shown(&settings);
        assert_eq!(
            styles.handle(Key::Left, &mut settings, &theme),
            Changed::Theme
        );
        assert_eq!(settings.styles, vec![(Slot::Keyword, PALETTE[at])]);
        // A theme slot is not a table row, so the file owes nothing.
        assert!(!styles.took_edits());
    }

    #[test]
    fn a_row_at_the_end_of_the_palette_writes_nothing() {
        let mut styles = dialog();
        let mut settings = Settings::default();
        styles.set_selected(1);
        for _ in 0..PALETTE.len() + 2 {
            let theme = shown(&settings);
            styles.handle(Key::Right, &mut settings, &theme);
        }
        let kept = settings.styles.clone();
        let theme = shown(&settings);
        assert_eq!(
            styles.handle(Key::Right, &mut settings, &theme),
            Changed::None
        );
        assert_eq!(settings.styles, kept);
    }

    #[test]
    fn the_two_rows_the_terminal_cannot_draw_write_nothing() {
        let mut styles = dialog();
        let mut settings = Settings::default();
        for row in [0, 14] {
            styles.set_selected(row);
            let slot = Slot::ALL[row];
            assert!(undrawn(slot).is_some(), "{} is drawable", slot.key());
            assert_eq!(
                styles.handle(Key::Right, &mut settings, &Theme::DARK),
                Changed::None
            );
            assert_eq!(
                styles.handle(Key::Left, &mut settings, &Theme::DARK),
                Changed::None
            );
            assert!(settings.styles.is_empty(), "{} was written", slot.key());
        }
    }

    #[test]
    fn every_drawable_row_says_which_colour_it_holds() {
        let styles = dialog();
        let theme = Theme::DARK;
        let text = screen(&styles, &theme);
        for slot in Slot::ALL {
            match undrawn(slot) {
                Some(reason) => {
                    assert!(text.contains(reason), "{}: {reason}", slot.key())
                }
                None => {
                    let value = hex(slot.get(&theme));
                    assert!(text.contains(&value), "{}: {value}", slot.key());
                }
            }
            assert!(text.contains(slot.label()), "{}", slot.key());
        }
    }

    #[test]
    fn escaping_closes_the_box_and_keeps_what_was_stepped() {
        let mut styles = dialog();
        let mut settings = Settings::default();
        styles.set_selected(1);
        assert_eq!(
            styles.handle(Key::Right, &mut settings, &Theme::DARK),
            Changed::Theme
        );
        let kept = settings.styles.clone();
        assert_eq!(
            styles.handle(Key::Escape, &mut settings, &Theme::DARK),
            Changed::None
        );
        assert!(!styles.is_open());
        assert_eq!(settings.styles, kept);
    }

    #[test]
    fn a_box_shorter_than_the_list_scrolls_to_the_lit_row() {
        let mut styles = dialog();
        styles.set_selected(Slot::ALL.len() - 1);
        let mut grid = Grid::new(80, 14);
        styles.draw(&mut grid, &Theme::DARK);
        let text: String = (0..14)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>() + "\n")
            .collect();
        let last = Slot::ALL[Slot::ALL.len() - 1];
        assert!(text.contains(last.label()), "{text}");
        // The hint line is still on the last row of the box, not pushed off by
        // the rows above it.
        assert!(text.contains("Esc close"), "{text}");
    }

    #[test]
    fn a_grid_too_small_for_the_box_is_left_alone() {
        let styles = dialog();
        let mut grid = Grid::new(10, 4);
        styles.draw(&mut grid, &Theme::DARK);
        for row in 0..4 {
            for column in 0..10 {
                assert_eq!(grid.get(row, column).ch, ' ', "{row},{column}");
            }
        }
    }

    #[test]
    fn tab_walks_the_theme_and_the_tables_and_wraps() {
        let mut styles = language_dialog();
        let mut settings = Settings::default();
        assert_eq!(styles.pane(), &Pane::Theme);
        styles.handle(Key::Tab, &mut settings, &Theme::DARK);
        assert_eq!(styles.pane(), &Pane::Language("python".to_string()));
        styles.handle(Key::Tab, &mut settings, &Theme::DARK);
        assert_eq!(styles.pane(), &Pane::Theme);
        // A set with nothing in it has one pane and Tab does nothing.
        let mut empty = dialog();
        empty.handle(Key::Tab, &mut settings, &Theme::DARK);
        assert_eq!(empty.pane(), &Pane::Theme);
    }

    #[test]
    fn the_box_opens_on_the_documents_language() {
        let mut styles = Styles::new();
        styles.open(python(Rgb::new(1, 2, 3)), Some("Python"));
        assert_eq!(styles.pane(), &Pane::Language("python".to_string()));
        let mut other = Styles::new();
        other.open(python(Rgb::new(1, 2, 3)), Some("Rust"));
        assert_eq!(other.pane(), &Pane::Theme);
    }

    #[test]
    fn a_language_pane_is_nine_rows_named_like_the_theme_s() {
        let mut styles = language_dialog();
        let mut settings = Settings::default();
        styles.handle(Key::Tab, &mut settings, &Theme::DARK);
        let text = screen(&styles, &Theme::DARK);
        assert!(text.contains("Style Configurator -- Python"), "{text}");
        for index in 0..nn_core::stylers::COUNT {
            assert!(text.contains(Slot::ALL[index].label()), "{index}");
        }
        // The keyword row says the colour the file names, with the three
        // attribute letters beside it.
        assert!(text.contains("#112233 b i u"), "{text}");
    }

    #[test]
    fn the_error_list_s_pane_is_its_seven_classes_under_the_nine() {
        let mut set = Stylers::new("stylers");
        set.tables
            .push(LangStyles::new("errorlist", nn_core::errorlist::LANGUAGE));
        let mut styles = Styles::new();
        styles.open(set, Some(nn_core::errorlist::LANGUAGE));
        assert_eq!(styles.row_count(), nn_core::stylers::SLOTS);
        for (index, (style, name)) in
            nn_core::errorlist::STYLES.iter().skip(1).enumerate()
        {
            let row = styles
                .row(nn_core::stylers::COUNT + index)
                .expect("an error row");
            assert_eq!(row, Row::Category(*style));
            assert_eq!(styles::label(row), *name);
        }
    }

    #[test]
    fn a_language_row_writes_the_set_and_owes_the_file_a_save() {
        let mut styles = language_dialog();
        let mut settings = Settings::default();
        styles.handle(Key::Tab, &mut settings, &Theme::DARK);
        styles.set_selected(nn_core::style::KEYWORD as usize);
        assert_eq!(
            styles.handle(Key::Right, &mut settings, &Theme::DARK),
            Changed::Table
        );
        // The theme is untouched: a table's colour is not a theme slot.
        assert!(settings.styles.is_empty());
        assert_ne!(
            styles
                .set()
                .own("python")
                .and_then(|t| t.colour(nn_core::style::KEYWORD)),
            Some(nn_core::Rgb8::new(0x11, 0x22, 0x33))
        );
        assert!(styles.took_edits());
        // And the answer is given once.
        assert!(!styles.took_edits());
    }

    #[test]
    fn the_letters_toggle_the_attributes_of_a_language_row() {
        let mut styles = language_dialog();
        let mut settings = Settings::default();
        styles.handle(Key::Tab, &mut settings, &Theme::DARK);
        styles.set_selected(nn_core::style::KEYWORD as usize);
        assert_eq!(
            styles.handle(Key::Char('b'), &mut settings, &Theme::DARK),
            Changed::Table
        );
        let row = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(
            styles::attributes(styles.set(), styles.pane(), row),
            [true, false, false]
        );
        // A theme slot has no attributes: the letter does nothing there.
        styles.handle(Key::Tab, &mut settings, &Theme::DARK);
        styles.set_selected(1);
        assert_eq!(
            styles.handle(Key::Char('b'), &mut settings, &Theme::DARK),
            Changed::None
        );
        // And a letter that is not one of the three is not an edit either.
        assert_eq!(
            styles.handle(Key::Char('z'), &mut settings, &Theme::DARK),
            Changed::None
        );
    }

    #[test]
    fn a_table_written_back_reads_as_the_rows_the_box_showed() {
        let mut styles = language_dialog();
        let mut settings = Settings::default();
        styles.handle(Key::Tab, &mut settings, &Theme::DARK);
        styles.set_selected(nn_core::style::KEYWORD as usize);
        styles.handle(Key::Char('u'), &mut settings, &Theme::DARK);
        let rendered = styles.set().render();
        let read_back = Stylers::parse(&rendered, "stylers");
        let table = read_back.own("Python").expect("the Python table");
        let keyword = table
            .category(nn_core::style::KEYWORD)
            .expect("the keyword row");
        assert_eq!(keyword.font_style(), Attribute::Underline.bit());
        assert_eq!(keyword.foreground, Some(nn_core::Rgb8::new(0x11, 0x22, 0x33)));
    }
}
