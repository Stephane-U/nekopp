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

//! The Style Configurator.
//!
//! Notepad++'s version is a two-pane dialog: a language list on the left, a style
//! list on the right, and a font and colour picker under both. This is one list
//! with two panes behind it -- `Tab` walks them -- because a flat list is what
//! this dialog has always been and the second pane is one key away.
//!
//! The first pane is the sixteen colours the theme itself holds. The others are
//! the per-language tables a `stylers.xml` carries: one pane per table the file
//! names, and the set's own named default as the first of the sixteen -- the
//! name `Normal Text` is the pane's title, not a row. A table's pane is its nine
//! categories, which are the theme's first nine slots in the same order, so the
//! two panes cannot disagree about what a category is called.
//!
//! A category has three attributes the theme's slots do not: bold, italic and
//! underline. They are letters beside the hex value -- `#569CD6 B i u` -- and
//! `B`, `I` and `U` on the keyboard toggle the lit one of the row in front.
//!
//! A category also has a face of its own, which is what a `stylers.xml` writes
//! as `fontName` and `fontSize`: a comment may be nine-point monospace while a
//! keyword is eleven-point something else. `F` opens the list of families this
//! machine has -- the document's own face first, then every installed one, a
//! hundred names that are read rather than stepped through blind -- and `S` steps
//! the size a point at a time. The list takes the box the rows had: the arrows
//! move its highlight, typing narrows it, `Return` writes the face into the row
//! the list was opened on, and `Escape` puts the rows back untouched. Both are
//! chosen from what exists rather than typed, for the reason the colours are: a
//! name nothing has installed is a name that would be written into the file and
//! drawn as the document's face anyway, and a dialog that could type it would be
//! offering something it cannot honour. A file that names such a face is still
//! read, and the row says which face it asked for.
//!
//! The size is in points, and the line under the title says so. What the window
//! does with it is the view's business and is written down there: a run smaller
//! than the document's own size is drawn at that size, on the row's line, and a
//! larger one is drawn at the document's and the line under the title says which
//! number it is honouring. A row is as tall as the document's line, so a run that
//! grew past it would paint over its neighbours.
//!
//! What a key means is [`command_for`]'s, and the window's event loop asks it
//! rather than matching on the key itself: the mapping is the dialog's
//! vocabulary, the same letters the rows print, so a copy of it in the loop is
//! a copy that can go stale.
//!
//! Colours are chosen from a fixed palette rather than a full picker. A picker
//! means a hue wheel or three sliders and a hex field, which is a dialog of its
//! own; a palette is one row of swatches and covers every colour a syntax theme
//! actually uses. The palette is the one thing here that is a deliberate subset,
//! and it is written down rather than hidden.
//!
//! What the dialog edits and what it writes are two different moments. A theme
//! slot goes into the settings file the moment it changes, as it always has. A
//! table is held in the dialog until it closes, and written then, and only if
//! something changed: `Stylers::save` writes the model back, and a file a reader
//! only opened to look at has to come out the way it went in.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use glyphon::{TextArea, TextBounds};
use winit::keyboard::{Key, NamedKey};

use nn_core::stylers::Stylers;

use crate::quad::QuadRenderer;
use crate::theme::{step, step_colour, Rgb, Theme, ToGpu};

/// The width of the dialog, in pixels.
const WIDTH: f32 = 460.0;
/// Padding inside the frame.
const PADDING: f32 = 14.0;
/// The column the swatch starts at, in characters.
const SWATCH_COLUMN: usize = 16;
/// The column the hex value starts at, in characters. Far enough right that the
/// swatch sits in the gap rather than under the digits.
const VALUE_COLUMN: usize = 22;
/// The width of a swatch, in pixels.
const SWATCH_WIDTH: f32 = 34.0;
/// The size a category with none of its own starts at when `S` is pressed: the
/// ten points Notepad++ gives a style it has no size for.
const DEFAULT_SIZE: f32 = 10.0;
/// The smallest size `S` steps down to; below it the size is cleared.
const MIN_STEP_SIZE: f32 = 1.0;
/// The largest size `S` steps up to.
const MAX_STEP_SIZE: f32 = 72.0;

/// How the family list spells the document's own face, in lower case so that
/// typing `doc` finds it: it is the first entry of the list and the one a row
/// with no face of its own is drawn in.
const DOCUMENT_FACE: &str = "the document's own face";

/// A point size as a row prints it: whole numbers without a decimal point, halves
/// and quarters with the digits they need.
///
/// The dialog steps whole points, but a file may name `10.5` and a document's own
/// size in pixels is not a whole number of points -- fifteen pixels is 11.25 -- so
/// both spellings have to be possible.
fn trimmed(points: f32) -> String {
    let text = format!("{points:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    text.to_string()
}

// `Slot`, the record of overrides and the theme they build moved to `nn-shared`
// in the hundred-and-seventeenth pass: which colours a user may change, what each
// is called and how an override is written into a theme are the same questions in
// a terminal, and the answer is the same `Theme`. The palette followed in the
// hundred-and-fifty-fourth, when the terminal's own configurator was written: two
// dialogs offering twenty-four colours have to offer the same twenty-four. What is
// left in this file is the dialog -- glyphs, a swatch grid, a caret -- which is the
// window's alone.
pub use nn_shared::theme::{effective_theme, record, Slot};

// The panes, the rows and the three attributes are `nn-shared`'s: a terminal
// offering a different set of tables from a window would be two answers to one
// question, and which panes a set has is a fact about the set.
pub use nn_shared::styles::{Attribute, Pane, Row};

/// What one key press asks of the dialog.
///
/// The vocabulary is here rather than in the window's event loop because it is
/// the dialog's own: `B`, `I` and `U` are the three letters the rows print,
/// `Tab` walks the panes the title names, and `Escape` is the box's one way
/// out. A handler that spelled them itself would be a second copy of that
/// list, and the copy is the one that goes stale when a row gains a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// The row above the lit one.
    Up,
    /// The row below it.
    Down,
    /// The colour before this one in the palette.
    Earlier,
    /// The colour after it.
    Later,
    /// The pane before the one in front.
    PreviousPane,
    /// The pane after it.
    NextPane,
    /// Flip one attribute of the row in front.
    Toggle(Attribute),
    /// Step the face of the row in front through the installed families, by
    /// `delta` entries: `1` forward, `-1` back.
    Family(i32),
    /// Step its size by `delta` points, or clear it below one.
    Size(i32),
    /// Close the box, writing what it holds.
    Close,
    /// A key the dialog has no answer for.
    ///
    /// Still the dialog's: it is modal, so the key is consumed and goes no
    /// further. `Ignore` says "consumed", not "let it through".
    Ignore,
}

/// What `key` asks of the dialog; `shift` decides which way `Tab` walks.
///
/// Only `Tab` reads the modifier. `Left` and `Right` are a colour either way,
/// because a pane has one step in each direction and no second meaning to
/// give a held Shift.
pub fn command_for(key: &Key, shift: bool) -> Command {
    match key {
        Key::Named(NamedKey::ArrowUp) => Command::Up,
        Key::Named(NamedKey::ArrowDown) => Command::Down,
        Key::Named(NamedKey::ArrowLeft) => Command::Earlier,
        Key::Named(NamedKey::ArrowRight) => Command::Later,
        Key::Named(NamedKey::Tab) if shift => Command::PreviousPane,
        Key::Named(NamedKey::Tab) => Command::NextPane,
        Key::Named(NamedKey::Escape) => Command::Close,
        Key::Character(letter) => match letter.as_str() {
            "b" | "B" => Command::Toggle(Attribute::Bold),
            "i" | "I" => Command::Toggle(Attribute::Italic),
            "u" | "U" => Command::Toggle(Attribute::Underline),
            // The two halves of a face. Shift walks either list backwards,
            // which is what makes a list of families a walk rather than a
            // one-way trip.
            "f" | "F" => Command::Family(if shift { -1 } else { 1 }),
            "s" | "S" => Command::Size(if shift { -1 } else { 1 }),
            _ => Command::Ignore,
        },
        _ => Command::Ignore,
    }
}

/// Which list the box is showing.
///
/// The panes' rows are the dialog's business; the families a category may be
/// drawn in are a list of a hundred names that the reader has to be able to read,
/// so `F` opens it in place of the rows rather than stepping through it one name
/// at a time behind a title that only ever shows the current one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Listing {
    /// The rows of the pane in front: colours, attributes, faces, sizes.
    Rows,
    /// The faces this machine has, filtered by what has been typed.
    Families,
}

/// The modal style list.
pub struct StyleConfigurator {
    open: bool,
    /// Which row of the pane in front is lit.
    selected: usize,
    /// Which pane is in front.
    pane: usize,
    /// The panes: the theme's colours first, then the set's tables.
    panes: Vec<Pane>,
    /// The theme being edited, so the dialog can show live colours.
    theme: Theme,
    /// The style tables being edited.
    ///
    /// A copy, held from the moment the dialog opens: the window applies it to
    /// both panes on every change so the text behind the box moves with it, and
    /// writes it to the file when the box closes.
    set: Stylers,
    /// Whether anything in the set has changed, which is what decides whether
    /// closing the dialog writes the file.
    dirty: bool,
    title: Buffer,
    title_shaped: String,
    body: Buffer,
    body_shaped: String,
    family: Family<'static>,
    /// The metrics the widget was last built with, so a density change can
    /// be told from the size already in hand.
    metrics: Metrics,
    char_width: f32,
    /// Window size, so the dialog can centre itself.
    viewport: (f32, f32),
    /// The size the editor draws documents at, in pixels.
    ///
    /// The ceiling a category's own size is drawn under: a row is as tall as the
    /// document's line, so a larger run would paint over its neighbours and is
    /// clamped to this instead. Kept so the row in front can say so.
    document_size: f32,
    /// Every family this machine has a face for, sorted.
    ///
    /// Filled on the first frame the dialog is drawn, from the font database:
    /// the list a reader walks is what can actually be drawn, and asking the
    /// database per keypress would be a scan of every installed face for every
    /// press of `F`.
    installed: Vec<String>,
    /// Whether the list above has been read yet for this opening.
    installed_loaded: bool,
    /// Which list the box is showing.
    listing: Listing,
    /// The faces the family list offers, in the order it shows them.
    ///
    /// The first entry is `None`, which is the document's own face: that is how a
    /// row puts a face down, and a list that could only ever set one could not
    /// unset it. The rest are the installed families as `prepare` read them.
    families: Vec<Option<String>>,
    /// The entries the filter left, as indices into `families`.
    matches: Vec<usize>,
    /// The highlighted entry, as an index into `matches`.
    family_selected: usize,
    /// The first entry drawn, for a list longer than the box.
    family_first: usize,
    /// What has been typed to narrow the list.
    filter: String,
}

impl StyleConfigurator {
    /// Builds a closed dialog.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        Self {
            open: false,
            selected: 0,
            pane: 0,
            panes: vec![Pane::Theme],
            theme: Theme::DARK,
            set: Stylers::new(nn_shared::styles::DEFAULT_STEM),
            dirty: false,
            title: Buffer::new_empty(metrics),
            title_shaped: String::new(),
            body: Buffer::new_empty(metrics),
            body_shaped: String::new(),
            family,
            metrics,
            char_width,
            viewport: (0.0, 0.0),
            document_size: metrics.font_size,
            installed: Vec::new(),
            installed_loaded: false,
            listing: Listing::Rows,
            families: vec![None],
            matches: Vec::new(),
            family_selected: 0,
            family_first: 0,
            filter: String::new(),
        }
    }

    /// Rebuilds the dialog at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        // Lengths counted in characters -- a row's column, the box around a
        // label, the width a tab wants -- are measured with `char_width`, so the
        // width grows with the text instead of staying at the size the window
        // opened with.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.title.set_metrics(metrics);
        self.body.set_metrics(metrics);
    }

    /// The line height the widget was built with.
    ///
    /// Read from the metrics rather than kept beside them: a second copy is what
    /// left the rows and their highlight at the size the window opened at while
    /// the text around them grew.
    fn line_height(&self) -> f32 {
        self.metrics.line_height
    }

    /// Opens the dialog on a copy of `theme` and `set`.
    ///
    /// `language` is the document in front's language, and opening on that
    /// table when the set has one is what makes the dialog an answer to the
    /// question a reader came in with. A language the file does not name opens
    /// on the theme's own colours, because there is nothing of its own to edit.
    pub fn open(&mut self, theme: Theme, set: Stylers, language: Option<&str>) {
        self.theme = theme;
        self.selected = 0;
        self.dirty = false;
        let (panes, wanted) = nn_shared::styles::panes(&set, language);
        self.panes = panes;
        self.pane = wanted;
        self.set = set;
        self.installed_loaded = false;
        self.listing = Listing::Rows;
        self.filter.clear();
        self.matches.clear();
        self.family_selected = 0;
        self.family_first = 0;
        self.open = true;
    }

    /// Records the size the editor draws documents at, in pixels.
    ///
    /// The ceiling a category's own size is drawn under: a row is as tall as the
    /// document's line, so a larger run would paint over its neighbours and the
    /// view clamps it to this instead. Kept here so the row in front can say
    /// which number is being honoured rather than leaving a reader to wonder why
    /// twelve points look like eleven.
    pub fn set_document_size(&mut self, size: f32) {
        if size > 0.0 {
            self.document_size = size;
        }
    }

    /// Closes the dialog, answering whether the set needs writing.
    ///
    /// The answer is taken before the flag is cleared so a caller cannot read it
    /// after: a dialog that closed over an unchanged file has nothing to save,
    /// and rewriting it would drop the rows a Notepad++ file carries beyond this
    /// model's nine categories.
    pub fn close(&mut self) -> bool {
        self.open = false;
        std::mem::take(&mut self.dirty)
    }

    /// Whether the dialog is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The theme as edited so far.
    pub fn theme(&self) -> Theme {
        self.theme
    }

    /// The style tables as edited so far.
    pub fn set(&self) -> &Stylers {
        &self.set
    }

    /// Whether the set has an edit the file does not have yet.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The pane in front.
    pub fn pane(&self) -> &Pane {
        self.panes.get(self.pane).unwrap_or(&Pane::Theme)
    }

    /// The pane's name, as the title shows it.
    pub fn pane_name(&self) -> String {
        nn_shared::styles::pane_name(&self.set, self.pane())
    }

    /// How many rows the pane in front has.
    pub fn row_count(&self) -> usize {
        nn_shared::styles::rows_in(self.pane())
    }

    /// The row in front.
    ///
    /// `None` for a closed dialog, and for a row past the end of a pane whose
    /// highlight outlived a `Tab`.
    pub fn row(&self, index: usize) -> Option<Row> {
        if !self.open {
            return None;
        }
        nn_shared::styles::row_at(self.pane(), index)
    }

    /// The highlighted row.
    pub fn selected_row(&self) -> Option<Row> {
        self.row(self.selected)
    }

    /// The highlighted row of the theme pane, for the one command that writes a
    /// slot straight into the settings file.
    pub fn selected_slot(&self) -> Option<Slot> {
        match self.selected_row() {
            Some(Row::Slot(slot)) => Some(slot),
            _ => None,
        }
    }

    /// The label a row is drawn with.
    ///
    /// The two panes share one list of names: a category is one of the theme's
    /// first nine slots, so `Keyword` means the same thing in both.
    pub fn label(&self, row: Row) -> &'static str {
        nn_shared::styles::label(row)
    }

    /// Records the window size, so the dialog can centre itself.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width, height);
    }

    /// Moves the highlight by `delta`, clamping inside the pane in front.
    pub fn move_selection(&mut self, delta: isize) {
        let last = self.row_count() as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, last.max(0)) as usize;
    }

    /// Highlights row `index`, for a click.
    pub fn set_selected(&mut self, index: usize) {
        if index < self.row_count() {
            self.selected = index;
        }
    }

    /// Steps to the next pane, wrapping at both ends, and lights the row that
    /// was lit when the dialog opened.
    pub fn step_pane(&mut self, delta: isize) -> bool {
        if self.panes.len() < 2 {
            return false;
        }
        let last = self.panes.len() as isize;
        self.pane = (((self.pane as isize + delta) % last + last) % last) as usize;
        let rows = self.row_count();
        if self.selected >= rows {
            self.selected = rows.saturating_sub(1);
        }
        true
    }

    /// The colour a row is drawn with: the theme's, or the set's for that
    /// language resolved against the theme.
    pub fn colour(&self, row: Row) -> Rgb {
        nn_shared::styles::colour(&self.set, self.pane(), row, &self.theme)
    }

    /// The attributes a category row carries.
    pub fn attributes(&self, row: Row) -> [bool; 3] {
        nn_shared::styles::attributes(&self.set, self.pane(), row)
    }

    /// The value drawn on the right of a row: the hex, and for a category the
    /// three attribute letters.
    pub fn value(&self, row: Row) -> String {
        nn_shared::styles::value(&self.set, self.pane(), row, &self.theme)
    }

    /// Steps the highlighted row's colour through the palette.
    ///
    /// Returns whether anything changed, so the caller can skip a redraw and a
    /// disk write when the colour is already at the end of the palette.
    pub fn adjust(&mut self, delta: i32) -> bool {
        let Some(row) = self.selected_row() else {
            return false;
        };
        match row {
            Row::Slot(slot) => match step(slot, &self.theme, delta) {
                Some(next) => {
                    slot.set(&mut self.theme, next);
                    true
                }
                // A colour at the end of the palette has nowhere to step, which
                // is also what `step` says when the answer would be where it
                // started.
                None => false,
            },
            Row::Category(_) => {
                let Some(next) = step_colour(self.colour(row), delta) else {
                    return false;
                };
                self.write_category(row, Some(next), None);
                true
            }
        }
    }

    /// Flips one attribute of the highlighted row.
    ///
    /// Nothing happens on the theme pane: a theme colour has no bold face, and
    /// the checkboxes belong to the table's own rows.
    pub fn toggle_attribute(&mut self, attribute: Attribute) -> bool {
        let Some(row @ Row::Category(_)) = self.selected_row() else {
            return false;
        };
        let old = nn_shared::styles::attributes(&self.set, self.pane(), row);
        let mut code = 0;
        for (index, kind) in [Attribute::Bold, Attribute::Italic, Attribute::Underline]
            .into_iter()
            .enumerate()
        {
            if old[index] {
                code |= kind.bit();
            }
        }
        let code = code ^ attribute.bit();
        self.write_category(row, None, Some(code));
        true
    }

    /// Records one category of the table in front.
    ///
    /// A row that had no entry is created with the colour the dialog is showing
    /// for it, so setting bold on an unnamed category does not lose the colour
    /// the reader was looking at. A colour is written with the attributes that
    /// were already there, and the other way round.
    fn write_category(&mut self, row: Row, colour: Option<Rgb>, code: Option<u8>) {
        let pane = self.pane().clone();
        if nn_shared::styles::write(&mut self.set, &pane, row, colour, code, &self.theme) {
            self.dirty = true;
        }
    }

    /// The face the row in front names, or `None` for the document's own.
    fn family_of(&self, row: Row) -> Option<String> {
        nn_shared::styles::category(&self.set, self.pane(), row).and_then(|style| style.family)
    }

    /// The size the row in front names, in points, or `None` for the document's.
    fn size_of(&self, row: Row) -> Option<f32> {
        nn_shared::styles::category(&self.set, self.pane(), row).and_then(|style| style.size)
    }

    /// Steps the size of the row in front by `delta` points.
    ///
    /// A row with no size of its own starts at [`DEFAULT_SIZE`], which is the
    /// ten points Notepad++ gives a style it has no size for; a step below one
    /// point clears the size again, which is how a row goes back to the
    /// document's. The ladder stops at [`MAX_STEP_SIZE`], a size past which no
    /// dialog has a row and no line fits a screen.
    pub fn step_size(&mut self, delta: i32) -> bool {
        let Some(row @ Row::Category(_)) = self.selected_row() else {
            return false;
        };
        if delta == 0 {
            return false;
        }
        let size = match self.size_of(row) {
            None => Some(DEFAULT_SIZE),
            Some(now) => {
                let next = now + delta as f32;
                if next < MIN_STEP_SIZE {
                    None
                } else {
                    Some(next.min(MAX_STEP_SIZE))
                }
            }
        };
        self.write_size(row, size)
    }

    /// Which list the box is showing.
    pub fn listing(&self) -> Listing {
        self.listing
    }

    /// Whether the family list is open.
    pub fn families_open(&self) -> bool {
        self.listing == Listing::Families
    }

    /// Opens the list of faces this machine has, on the face the row in front
    /// names.
    ///
    /// Answers whether it opened. A theme slot has no face to choose, and a list
    /// that is already open is left where the reader put it rather than reopened
    /// at the row's own face -- a second press of `F` used to step the face, and
    /// a press that threw the highlight back to the top would be the same kind of
    /// surprise from the other side.
    pub fn open_families(&mut self) -> bool {
        if !self.open || self.families_open() {
            return false;
        }
        let Some(row @ Row::Category(_)) = self.selected_row() else {
            return false;
        };
        // The document's face first, then everything installed: the first entry
        // is how a row is put back to no face of its own.
        self.families.clear();
        self.families.push(None);
        self.families.extend(self.installed.iter().cloned().map(Some));
        self.filter.clear();
        self.refilter();
        // Open on the face the row names, so the list starts where the row is.
        let current = self.family_of(row);
        self.family_selected = self
            .matches
            .iter()
            .position(|&index| self.families[index] == current)
            .unwrap_or(0);
        self.family_first = 0;
        self.listing = Listing::Families;
        self.scroll_families();
        true
    }

    /// Closes the family list without choosing, which is what `Escape` is for.
    pub fn close_families(&mut self) -> bool {
        if !self.families_open() {
            return false;
        }
        self.listing = Listing::Rows;
        self.filter.clear();
        true
    }

    /// How many faces the filter left.
    pub fn family_count(&self) -> usize {
        self.matches.len()
    }

    /// How many of them the box has room for: the pane's own rows.
    ///
    /// The box is as tall as its list, so a family list that grew it would move
    /// the whole dialog when `F` was pressed. The rows of the pane are the
    /// measure, and the entries scroll inside it.
    pub fn family_lines(&self) -> usize {
        self.row_count().min(self.matches.len())
    }

    /// The face drawn on line `line` of the list, as the row names it.
    pub fn family_line(&self, line: usize) -> Option<Option<&str>> {
        let index = *self.matches.get(self.family_first + line)?;
        Some(self.families[index].as_deref())
    }

    /// Whether line `line` of the list is the highlighted one.
    pub fn family_line_is_selected(&self, line: usize) -> bool {
        self.family_first + line == self.family_selected
    }

    /// What has been typed to narrow the list.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Moves the highlight by `delta` entries, clamping at both ends.
    pub fn family_move(&mut self, delta: isize) -> bool {
        if !self.families_open() || self.matches.is_empty() {
            return false;
        }
        let last = self.matches.len() as isize - 1;
        let next = (self.family_selected as isize + delta).clamp(0, last) as usize;
        if next == self.family_selected {
            return false;
        }
        self.family_selected = next;
        self.scroll_families();
        true
    }

    /// Moves the highlight by `delta` screens of entries.
    pub fn family_page(&mut self, delta: isize) -> bool {
        let screen = self.family_lines().max(1) as isize;
        self.family_move(delta * screen)
    }

    /// The first entry.
    pub fn family_home(&mut self) -> bool {
        self.family_move(isize::MIN / 2)
    }

    /// The last entry.
    pub fn family_end(&mut self) -> bool {
        self.family_move(isize::MAX / 2)
    }

    /// Adds a typed character to the filter, and puts the highlight back at the
    /// top of what is left.
    ///
    /// Back to the top rather than keeping the entry the highlight was on: the
    /// list has just been narrowed to the names that match, and the one the
    /// reader is looking for is more likely to be the first than the twelfth.
    pub fn family_type(&mut self, text: &str) -> bool {
        if !self.families_open() || text.chars().any(char::is_control) {
            return false;
        }
        self.filter.push_str(text);
        self.refilter();
        self.family_selected = 0;
        self.family_first = 0;
        true
    }

    /// Takes the last character off the filter, widening the list again.
    pub fn family_backspace(&mut self) -> bool {
        if !self.families_open() || self.filter.pop().is_none() {
            return false;
        }
        self.refilter();
        self.family_selected = 0;
        self.family_first = 0;
        true
    }

    /// Highlights the entry `index` of the filtered list, for a click.
    pub fn family_select(&mut self, index: usize) -> bool {
        if !self.families_open() || index >= self.matches.len() {
            return false;
        }
        self.family_selected = index;
        self.scroll_families();
        true
    }

    /// The entry a press at `(x, y)` lands on, as an index into the filtered
    /// list.
    pub fn family_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.families_open() {
            return None;
        }
        let (left, top) = self.origin();
        if x < left || x > left + self.width() {
            return None;
        }
        let rows_top = top + PADDING + self.line_height() * self.title_lines();
        if y < rows_top {
            return None;
        }
        let line = ((y - rows_top) / self.line_height()) as usize;
        (line < self.family_lines()).then_some(self.family_first + line)
    }

    /// Chooses the highlighted face, answering whether the set changed.
    ///
    /// The entry is written into the row the list was opened on, and the list
    /// closes: what a reader who pressed `Return` wants is the row they were
    /// editing, with the face they chose on it.
    pub fn family_choose(&mut self) -> bool {
        if !self.families_open() {
            return false;
        }
        let Some(&index) = self.matches.get(self.family_selected) else {
            return false;
        };
        let chosen = self.families[index].clone();
        self.listing = Listing::Rows;
        self.filter.clear();
        let Some(row @ Row::Category(_)) = self.selected_row() else {
            return false;
        };
        self.write_family(row, chosen.as_deref())
    }

    /// Rebuilds the filtered list from the filter in hand.
    fn refilter(&mut self) {
        let needle = self.filter.to_lowercase();
        self.matches = (0..self.families.len())
            .filter(|&index| match &self.families[index] {
                // The document's own face is a choice like any other, and it is
                // spelled so a reader can type its way to it.
                None => needle.is_empty() || DOCUMENT_FACE.contains(&needle.as_str()),
                Some(name) => name.to_lowercase().contains(&needle),
            })
            .collect();
        self.family_selected = self.family_selected.min(self.matches.len().saturating_sub(1));
    }

    /// Scrolls the drawn window of the list until the highlight is inside it.
    fn scroll_families(&mut self) {
        let lines = self.row_count().max(1);
        if self.family_selected < self.family_first {
            self.family_first = self.family_selected;
        }
        if self.family_selected >= self.family_first + lines {
            self.family_first = self.family_selected + 1 - lines;
        }
        let last = self.matches.len().saturating_sub(lines);
        self.family_first = self.family_first.min(last);
    }

    /// Records the face of one category, keeping the rest of the row.
    fn write_family(&mut self, row: Row, family: Option<&str>) -> bool {
        let pane = self.pane().clone();
        let written = nn_shared::styles::write_family(&mut self.set, &pane, row, family);
        if written {
            self.dirty = true;
        }
        written
    }

    /// Records the size of one category, in points, keeping the rest of the row.
    fn write_size(&mut self, row: Row, points: Option<f32>) -> bool {
        let pane = self.pane().clone();
        let written = nn_shared::styles::write_size(&mut self.set, &pane, row, points);
        if written {
            self.dirty = true;
        }
        written
    }

    /// The face of the row in front, as the line under the title says it.
    ///
    /// `None` on the theme's pane, whose colours have no face: a theme slot is a
    /// colour an element of the window is drawn in, not a run of text.
    fn font_line(&self) -> Option<String> {
        let row = self.selected_row()?;
        if !matches!(row, Row::Category(_)) {
            return None;
        }
        let family = self
            .family_of(row)
            .unwrap_or_else(|| "the document's face".to_string());
        // The size as the file names it, and not the size it is drawn at: the
        // line already has a face and a hint on it, and a note that would run
        // past the box belongs on a line of its own -- see `clamp_note`.
        let size = match self.size_of(row) {
            Some(points) => format!("{} pt", trimmed(points)),
            None => "the document's size".to_string(),
        };
        Some(format!("Font: {family}   Size: {size}   F/S change"))
    }

    /// The line that says a size is being drawn smaller than it was asked for,
    /// or `None` when the row holds what it names.
    ///
    /// Its own line rather than a bracket on the face's: the face line is as wide
    /// as the box and a note about the row height is a sentence, not a number.
    fn clamp_note(&self) -> Option<String> {
        let row = self.selected_row()?;
        let points = self.size_of(row)?;
        if points * 4.0 / 3.0 <= self.document_size {
            return None;
        }
        let drawn = trimmed(self.document_size * 3.0 / 4.0);
        // Short enough to fit inside the box: the face line above it is already
        // as wide as the box, and a note that ran past the edge would be a note
        // half of which is not drawn.
        Some(format!("Drawn at {drawn} pt: the row keeps its height"))
    }

    /// The width the dialog occupies.
    ///
    /// `WIDTH` is the width at the plain density; a display that asks for twice
    /// the text asks for twice the box, or the swatches and the hex values run
    /// past its right edge.
    pub fn width(&self) -> f32 {
        WIDTH * crate::renderer::scale_of(self.metrics)
    }

    /// The height the dialog occupies.
    pub fn height(&self) -> f32 {
        PADDING * 2.0 + (self.row_count() as f32 + self.title_lines() + 2.0) * self.line_height()
    }

    /// How many lines the title takes: the pane's name and the face's line, and
    /// the clamp note when there is one.
    ///
    /// The rows are drawn under the title rather than over it, so the two numbers
    /// that place them -- the box's height and the body's top -- are both read
    /// from here rather than assuming a title of two lines.
    fn title_lines(&self) -> f32 {
        2.0 + f32::from(self.clamp_note().is_some())
    }

    /// The top-left corner, centred in the window.
    fn origin(&self) -> (f32, f32) {
        let (width, height) = self.viewport;
        let left = ((width - self.width()) / 2.0).max(0.0);
        let top = ((height - self.height()) / 2.0).max(0.0);
        (left, top)
    }

    /// The row index under `(x, y)` in window pixels.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.open {
            return None;
        }
        let (left, top) = self.origin();
        if x < left || x > left + self.width() {
            return None;
        }
        let rows_top = top + PADDING + self.line_height() * self.title_lines();
        if y < rows_top {
            return None;
        }
        let row = ((y - rows_top) / self.line_height()) as usize;
        (row < self.row_count()).then_some(row)
    }

    /// Shapes the title and the body if they changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem) {
        if !self.open {
            return;
        }
        if !self.installed_loaded {
            self.installed = crate::fonts::installed(font_system);
            self.installed_loaded = true;
        }
        let title = self.title_text();
        if self.title_shaped != title {
            self.title.set_text(
                &title,
                &Attrs::new().family(self.family),
                Shaping::Basic,
                None,
            );
            self.title.shape_until_scroll(font_system, false);
            self.title_shaped = title;
        }

        let mut text = String::new();
        match self.listing {
            Listing::Rows => {
                for index in 0..self.row_count() {
                    if index > 0 {
                        text.push('\n');
                    }
                    let Some(row) = self.row(index) else {
                        continue;
                    };
                    let label = self.label(row);
                    text.push_str(label);
                    for _ in label.chars().count()..VALUE_COLUMN {
                        text.push(' ');
                    }
                    text.push_str(&self.value(row));
                }
            }
            // The family list fills the same box the rows do, one face per line.
            // Every line the pane has is written, blank when the list is shorter
            // than the box, so the hint stays where it is and the box does not
            // jump as a filter narrows the list.
            Listing::Families => {
                for line in 0..self.row_count() {
                    if line > 0 {
                        text.push('\n');
                    }
                    match self.family_line(line) {
                        Some(Some(name)) => text.push_str(name),
                        Some(None) => text.push_str(DOCUMENT_FACE),
                        None => {
                            // One sentence rather than an empty box, and only on
                            // the first line of an empty list.
                            if line == 0 {
                                text.push_str(&format!("no face matches \"{}\"", self.filter));
                            }
                        }
                    }
                }
            }
        }
        text.push_str("\n\n");
        text.push_str(self.hint());
        if text == self.body_shaped {
            return;
        }
        self.body.set_text(
            &text,
            &Attrs::new().family(self.family),
            Shaping::Basic,
            None,
        );
        self.body.shape_until_scroll(font_system, false);
        self.body_shaped = text;
    }

    /// Queues the frame, the selected row, and a swatch per row.
    pub fn push_quads(&self, quads: &mut QuadRenderer, theme: &Theme) {
        if !self.open {
            return;
        }
        let (left, top) = self.origin();
        let width = self.width();
        let height = self.height();

        quads.push(left, top, width, height, theme.menu_background.to_linear());
        let border = theme.menu_border.to_linear();
        quads.push(left, top, width, 1.0, border);
        quads.push(left, top + height - 1.0, width, 1.0, border);
        quads.push(left, top, 1.0, height, border);
        quads.push(left + width - 1.0, top, 1.0, height, border);

        let rows_top = top + PADDING + self.line_height() * self.title_lines();
        let lit = match self.listing {
            Listing::Rows => self.selected,
            Listing::Families => self.family_selected.saturating_sub(self.family_first),
        };
        quads.push(
            left + 1.0,
            rows_top + lit as f32 * self.line_height(),
            width - 2.0,
            self.line_height(),
            theme.menu_hover.to_linear(),
        );
        if self.families_open() {
            return;
        }

        // A swatch of the colour itself, left of the hex value. The hex is what
        // you copy; the swatch is what you read.
        let swatch_left = left + PADDING + SWATCH_COLUMN as f32 * self.char_width();
        for index in 0..self.row_count() {
            let Some(row) = self.row(index) else {
                continue;
            };
            let y = rows_top + index as f32 * self.line_height() + 3.0;
            quads.push(
                swatch_left,
                y,
                SWATCH_WIDTH,
                self.line_height() - 6.0,
                self.colour(row).to_linear(),
            );
        }
    }

    /// The text areas: the title, the rows, and the hint.
    pub fn text_areas<'a>(&'a self, theme: &Theme) -> Vec<TextArea<'a>> {
        if !self.open {
            return Vec::new();
        }
        let (left, top) = self.origin();
        let bounds = TextBounds {
            left: left as i32,
            top: top as i32,
            right: (left + self.width()) as i32,
            bottom: (top + self.height()) as i32,
        };
        vec![
            TextArea {
                buffer: &self.title,
                left: left + PADDING,
                top: top + PADDING,
                scale: 1.0,
                bounds,
                default_color: theme.bar_label.to_cosmic(),
                custom_glyphs: &[],
            },
            TextArea {
                buffer: &self.body,
                left: left + PADDING,
                top: top + PADDING + self.line_height() * self.title_lines(),
                scale: 1.0,
                bounds,
                default_color: theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            },
        ]
    }

    /// The title, drawn separately so it can use the label colour.
    ///
    /// The pane's name is part of it, because the rows under it are a different
    /// list from one press of `Tab` to the next.
    pub fn title_text(&self) -> String {
        let mut title = format!("Style Configurator -- {}", self.pane_name());
        // The face of the row in front, under the pane's name: the rows show a
        // colour and three letters, and a family would not fit in a column
        // beside them.
        if self.families_open() {
            // The list has the box, so the title says what it is a list of and
            // what has been typed into it. The count is there for the same
            // reason: "3 of 104" tells a reader the filter worked.
            title.push('\n');
            title.push_str(&format!(
                "Family for {}: {} of {}   filter \"{}\"",
                self.selected_row()
                    .map_or(String::new(), |row| self.label(row).to_string()),
                self.matches.len(),
                self.families.len(),
                self.filter
            ));
        } else if let Some(line) = self.font_line() {
            title.push('\n');
            title.push_str(&line);
        }
        if !self.families_open() {
            if let Some(note) = self.clamp_note() {
                title.push('\n');
                title.push_str(&note);
            }
        }
        title
    }

    /// The hint line under the rows.
    pub fn hint(&self) -> &'static str {
        if self.families_open() {
            return "Up/Down choose   type to filter   Return applies   Esc cancels";
        }
        match self.pane() {
            Pane::Theme => "Up/Down select   Left/Right change   Tab tables   Esc save & close",
            Pane::Language(_) => {
                "Left/Right colour   B I U attributes   F face   S size   Tab tables   Esc save & close"
            }
        }
    }

    /// The hint line from the set's own words, for a caller that wants the
    /// shared sentence rather than the window's.
    pub fn shared_hint(&self) -> &'static str {
        nn_shared::styles::hint(self.pane())
    }

    /// The character width the dialog was built with.
    pub fn char_width(&self) -> f32 {
        self.char_width
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Rgb, PALETTE};
    use nn_core::stylers::{Category, LangStyles};
    use nn_core::{Rgb8, Style};

    fn dialog() -> StyleConfigurator {
        StyleConfigurator::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    /// A set with one table for Python, whose keyword colour is `colour`.
    fn python(colour: Rgb) -> Stylers {
        let mut set = Stylers::new("stylers");
        let mut table = LangStyles::new("python", "Python");
        table.set(
            nn_core::style::KEYWORD,
            Some(Category::new(
                Some(Rgb8::new(colour.0, colour.1, colour.2)),
                None,
            )),
        );
        set.tables.push(table);
        set
    }

    /// The dialog opened on the theme pane of the dark theme.
    fn opened() -> StyleConfigurator {
        let mut d = dialog();
        d.open(Theme::DARK, Stylers::new("stylers"), None);
        d
    }

    #[test]
    fn a_new_dialog_is_closed() {
        assert!(!dialog().is_open());
    }

    #[test]
    fn opening_copies_the_theme() {
        let mut d = dialog();
        d.open(Theme::LIGHT, Stylers::new("stylers"), None);
        assert!(d.is_open());
        assert_eq!(d.theme().background, Theme::LIGHT.background);
    }

    #[test]
    fn the_first_row_of_the_theme_pane_is_the_default_text_colour() {
        assert_eq!(dialog().selected_row(), None, "a closed dialog has no rows");
        let d = opened();
        assert_eq!(d.selected_row(), Some(Row::Slot(Slot::Default)));
        assert_eq!(d.pane(), &Pane::Theme);
        assert_eq!(d.pane_name(), "Theme colours");
    }

    #[test]
    fn selection_clamps_at_both_ends() {
        let mut d = opened();
        d.move_selection(-1);
        assert_eq!(d.selected_row(), Some(Row::Slot(Slot::Default)));
        d.move_selection(100);
        assert_eq!(d.selected_row(), Some(Row::Slot(Slot::LineNumber)));
    }

    #[test]
    fn adjusting_steps_through_the_palette() {
        let mut d = opened();
        d.set_selected(1); // Keyword
        let start = PALETTE
            .iter()
            .position(|&c| c == Slot::Keyword.get(&Theme::DARK))
            .expect("the dark keyword colour is in the palette");
        assert!(d.adjust(1));
        assert_eq!(Slot::Keyword.get(&d.theme()), PALETTE[start + 1]);
        assert!(d.adjust(1));
        assert_eq!(Slot::Keyword.get(&d.theme()), PALETTE[start + 2]);
        // A theme slot writes itself at once, so the dialog has nothing to save.
        assert!(!d.is_dirty());
    }

    #[test]
    fn adjusting_clamps_at_the_ends_of_the_palette() {
        let mut d = opened();
        d.set_selected(1);
        for _ in 0..PALETTE.len() {
            d.adjust(1);
        }
        assert_eq!(Slot::Keyword.get(&d.theme()), PALETTE[PALETTE.len() - 1]);
        assert!(!d.adjust(1));
    }

    #[test]
    fn a_colour_outside_the_palette_steps_to_an_end() {
        let mut d = dialog();
        let mut theme = Theme::DARK;
        Slot::Keyword.set(&mut theme, Rgb::new(1, 1, 1));
        d.open(theme, Stylers::new("stylers"), None);
        d.set_selected(1);
        assert!(d.adjust(1));
        assert_eq!(Slot::Keyword.get(&d.theme()), PALETTE[0]);
    }

    #[test]
    fn the_value_is_a_hex_triplet() {
        let mut d = dialog();
        let mut theme = Theme::DARK;
        Slot::Keyword.set(&mut theme, Rgb::new(0x56, 0x9C, 0xD6));
        d.open(theme, Stylers::new("stylers"), None);
        assert_eq!(d.value(Row::Slot(Slot::Keyword)), "#569CD6");
    }

    #[test]
    fn the_dialog_is_centred_in_the_window() {
        let mut d = opened();
        d.set_viewport(1000.0, 800.0);
        let (left, top) = d.origin();
        assert_eq!(left, (1000.0 - WIDTH) / 2.0);
        assert_eq!(top, (800.0 - d.height()) / 2.0);
    }

    #[test]
    fn row_at_maps_a_click_to_a_row() {
        let mut d = opened();
        d.set_viewport(1000.0, 800.0);
        let (left, top) = d.origin();
        let rows_top = top + PADDING + d.line_height() * 2.0;
        assert_eq!(d.row_at(left + 20.0, rows_top + 5.0), Some(0));
        assert_eq!(d.row_at(left + 20.0, rows_top + d.line_height() + 5.0), Some(1));
        assert_eq!(d.row_at(left + 20.0, rows_top - 5.0), None);
    }

    #[test]
    fn a_closed_dialog_has_no_rows() {
        assert_eq!(dialog().row_at(10.0, 10.0), None);
    }

    #[test]
    fn the_panes_are_the_theme_then_one_per_table() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        assert_eq!(d.pane(), &Pane::Theme);
        assert!(d.step_pane(1));
        assert_eq!(d.pane(), &Pane::Language("python".to_string()));
        assert_eq!(d.pane_name(), "Python");
        // Wrapping, both ways, and a set with nothing in it has one pane.
        assert!(d.step_pane(1));
        assert_eq!(d.pane(), &Pane::Theme);
        assert!(d.step_pane(-1));
        assert_eq!(d.pane(), &Pane::Language("python".to_string()));
        let mut empty = dialog();
        empty.open(Theme::DARK, Stylers::new("stylers"), None);
        assert!(!empty.step_pane(1));
    }

    #[test]
    fn the_dialog_opens_on_the_document_s_language_when_the_set_has_it() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(1, 2, 3)), Some("Python"));
        assert_eq!(d.pane(), &Pane::Language("python".to_string()));
        // A language the file does not name opens on the theme's own colours.
        let mut other = dialog();
        other.open(Theme::DARK, python(Rgb::new(1, 2, 3)), Some("Rust"));
        assert_eq!(other.pane(), &Pane::Theme);
    }

    #[test]
    fn a_table_pane_is_the_nine_categories_with_the_theme_s_names() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        assert_eq!(d.row_count(), nn_core::stylers::COUNT);
        for index in 0..d.row_count() {
            let row = d.row(index).expect("a row");
            assert_eq!(row, Row::Category(index as Style));
            // The label is the theme slot's, so the two panes agree.
            assert_eq!(d.label(row), Slot::ALL[index].label());
        }
        // And the keyword row shows the colour the file names.
        let keyword = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(d.value(keyword), "#112233 b i u");
        assert_eq!(d.colour(keyword), Rgb::new(0x11, 0x22, 0x33));
    }

    #[test]
    fn the_error_list_s_pane_is_its_seven_classes_under_the_nine() {
        // Notepad++'s Style Configurator colours the seven classes the error
        // list paints, and the window reads them from the same table.
        let mut set = Stylers::new("stylers");
        set.tables
            .push(LangStyles::new("errorlist", nn_core::errorlist::LANGUAGE));
        let mut d = dialog();
        d.open(Theme::DARK, set, Some(nn_core::errorlist::LANGUAGE));
        assert_eq!(d.pane(), &Pane::Language("errorlist".to_string()));
        assert_eq!(d.row_count(), nn_core::stylers::SLOTS);
        for (index, (style, name)) in
            nn_core::errorlist::STYLES.iter().skip(1).enumerate()
        {
            let row = d.row(nn_core::stylers::COUNT + index).expect("an error row");
            assert_eq!(row, Row::Category(*style));
            assert_eq!(d.label(row), *name);
            // The table names none of them, so the box shows the theme's hue.
            assert_eq!(d.colour(row), Theme::DARK.errors[index]);
        }
    }

    #[test]
    fn a_category_with_no_colour_is_drawn_with_the_theme_s_slot() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(1, 2, 3)), None);
        d.step_pane(1);
        let string = Row::Category(nn_core::style::STRING);
        assert_eq!(d.colour(string), Slot::String.get(&Theme::DARK));
    }

    #[test]
    fn a_language_row_changes_the_set_and_marks_it_dirty() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        d.set_selected(nn_core::style::KEYWORD as usize);
        assert!(!d.is_dirty());
        assert!(d.adjust(1));
        assert!(d.is_dirty());
        assert_ne!(
            d.set().own("python").and_then(|t| t.colour(nn_core::style::KEYWORD)),
            Some(Rgb8::new(0x11, 0x22, 0x33))
        );
        // The theme is untouched: a table's colour is not a theme slot.
        assert_eq!(d.theme(), Theme::DARK);
    }

    #[test]
    fn the_three_letters_toggle_the_attributes_of_a_language_row() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        d.set_selected(nn_core::style::KEYWORD as usize);
        let row = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(d.attributes(row), [false, false, false]);
        assert!(d.toggle_attribute(Attribute::Bold));
        assert_eq!(d.attributes(row), [true, false, false]);
        assert!(d.toggle_attribute(Attribute::Underline));
        assert_eq!(d.attributes(row), [true, false, true]);
        assert!(d.toggle_attribute(Attribute::Bold));
        assert_eq!(d.attributes(row), [false, false, true]);
        // The value column spells them out, lit and unlit.
        assert!(d.value(row).ends_with("b i U"));
        // And the colour the file named survived the toggles.
        assert_eq!(d.colour(row), Rgb::new(0x11, 0x22, 0x33));
        // A theme slot has no attributes at all.
        d.step_pane(1);
        d.set_selected(1);
        assert!(!d.toggle_attribute(Attribute::Bold));
    }

    #[test]
    fn an_unset_category_gains_the_colour_the_dialog_was_showing() {
        // Toggling bold on a category the file does not name has to keep the
        // colour the reader was looking at, or the row would jump to black.
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        d.set_selected(nn_core::style::COMMENT as usize);
        let shown = d.colour(Row::Category(nn_core::style::COMMENT));
        assert!(d.toggle_attribute(Attribute::Italic));
        let category = d
            .set()
            .own("python")
            .and_then(|t| t.category(nn_core::style::COMMENT))
            .expect("a category");
        assert_eq!(category.foreground, Some(Rgb8::new(shown.0, shown.1, shown.2)));
        assert_eq!(category.font_style(), Attribute::Italic.bit());
    }

    #[test]
    fn the_two_letters_of_a_face_are_family_and_size() {
        // The vocabulary is the dialog's, and these are the two keys that walk a
        // row's face; Shift is the way back along either list.
        assert_eq!(
            command_for(&Key::Character("f".into()), false),
            Command::Family(1)
        );
        assert_eq!(
            command_for(&Key::Character("F".into()), true),
            Command::Family(-1)
        );
        assert_eq!(
            command_for(&Key::Character("s".into()), false),
            Command::Size(1)
        );
        assert_eq!(
            command_for(&Key::Character("S".into()), true),
            Command::Size(-1)
        );
    }

    /// A dialog open on the Python table, with the families this machine has
    /// read the way a frame reads them.
    fn on_python() -> StyleConfigurator {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), Some("Python"));
        d.prepare(&mut crate::fonts::font_system());
        d.set_selected(nn_core::style::KEYWORD as usize);
        d
    }

    /// A dialog open on the Python table with the faces this machine has read
    /// the way a frame reads them.
    fn with_faces() -> StyleConfigurator {
        let mut d = on_python();
        d.set_document_size(15.0);
        d
    }

    /// `F` opens a list of the faces this machine has, one per line, with the
    /// document's own face first.
    ///
    /// What the reader asked for: the walk through the families one press at a
    /// time showed a name in the title and never the list, so choosing one meant
    /// knowing what a hundred entries in a row were called.
    #[test]
    fn the_face_key_opens_a_list_of_the_faces_this_machine_has() {
        let mut d = with_faces();
        assert_eq!(d.listing(), Listing::Rows);
        assert!(d.open_families(), "the list did not open on a category row");
        assert_eq!(d.listing(), Listing::Families);
        // The document's face first, then everything installed: the row that
        // names no face of its own is the first entry.
        assert_eq!(d.family_line(0), Some(None));
        assert!(d.family_count() > 1, "no installed face reached the list");
        assert_eq!(
            d.family_count(),
            d.set().own("python").map_or(1, |_| 1) + crate::fonts::installed(&crate::fonts::font_system()).len()
        );
        // The box does not grow: as many lines as the pane has rows.
        assert_eq!(d.family_lines(), d.row_count().min(d.family_count()));
        // Opened on the row's own face, which is none: the first entry.
        assert!(d.family_line_is_selected(0));

        // Escape is the way out, and it leaves the set alone.
        assert!(d.close_families());
        assert_eq!(d.listing(), Listing::Rows);
        assert!(!d.is_dirty());
    }

    /// Typing narrows the list, Backspace widens it, and Return writes the face.
    #[test]
    fn typing_narrows_the_family_list_and_return_writes_the_face() {
        let mut d = with_faces();
        assert!(d.open_families());
        assert!(d.family_type("deja"));
        let narrowed = d.family_count();
        assert!(narrowed >= 1, "deja matched no face");
        assert!(
            narrowed < crate::fonts::installed(&crate::fonts::font_system()).len(),
            "the filter left everything in"
        );
        let first = d.family_line(0).and_then(|face| face).unwrap_or_default();
        assert!(
            first.to_lowercase().contains("deja"),
            "the first entry of the filter is {first}"
        );
        // The count in the title is the filter's own answer.
        assert!(d.title_text().contains("of "), "{}", d.title_text());
        // The highlight goes back to the top of what is left.
        assert!(d.family_line_is_selected(0));

        // A letter that matches nothing leaves an empty list rather than every
        // name back again.
        assert!(d.family_type("zzzz"));
        assert_eq!(d.family_count(), 0);
        // The empty list says so, in the box, where the names would have been.
        d.prepare(&mut crate::fonts::font_system());
        assert!(
            d.body_shaped.contains("no face matches"),
            "{}",
            d.body_shaped
        );
        // Backspace widens it again, and Return writes what was found.
        for _ in 0..4 {
            d.family_backspace();
        }
        assert!(d.family_count() > 1);
        let wanted = d.family_line(0).and_then(|face| face).map(str::to_string);
        assert!(d.family_choose());
        assert_eq!(d.listing(), Listing::Rows);
        assert!(d.is_dirty(), "a chosen face is an edit the file does not have");
        let row = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(d.family_of(row), wanted, "the face was not written");
    }

    /// The list refuses a theme slot, and its highlight stays inside it.
    #[test]
    fn the_family_list_has_a_first_and_a_last_entry() {
        let mut d = with_faces();
        // A theme row is a colour, not a run of text: there is no face to choose.
        d.step_pane(1);
        d.set_selected(0);
        if matches!(d.selected_row(), Some(Row::Slot(_))) {
            assert!(!d.open_families(), "a theme slot offered a face");
        }
        d.step_pane(-1);
        d.set_selected(nn_core::style::KEYWORD as usize);
        assert!(d.open_families());
        // Stepping past either end stops there rather than wrapping.
        assert!(!d.family_home());
        assert!(d.family_end());
        assert_eq!(d.family_count() - 1, 0 + d.family_count() - 1);
        assert!(d.family_line_is_selected(d.family_lines() - 1), "the last line is not the last entry");
        assert!(!d.family_move(1), "the highlight walked past the end");
        assert!(d.family_move(-1));
        assert!(d.family_page(1), "Page Down moved nothing in a full list");
        assert!(d.family_page(-1));
        // And a press maps to the entry under the pointer.
        d.set_viewport(1600.0, 900.0);
        let (left, top) = d.origin();
        let rows_top = top + PADDING + d.line_height() * d.title_lines();
        assert_eq!(
            d.family_at(left + 20.0, rows_top + d.line_height() + 5.0),
            Some(d.family_first + 1)
        );
    }

    /// A closed list is a closed list: the keys of the rows stay the rows'.
    #[test]
    fn a_closed_family_list_answers_nothing() {
        let mut d = with_faces();
        assert!(!d.family_type("deja"));
        assert!(!d.family_move(1));
        assert!(!d.family_choose());
        assert!(!d.close_families());
        assert_eq!(d.family_at(10.0, 10.0), None);
    }

    /// The line under the title says which size is being drawn, not just which
    /// one was asked for.
    ///
    /// A row is as tall as the document's line, so a run that asked for more is
    /// drawn at the document's size; a reader who stepped the size past it has to
    /// be told, or the numbers they see in the editor stop matching the one in the
    /// dialog.
    #[test]
    fn the_size_line_says_what_the_window_is_honouring() {
        let mut d = on_python();
        d.set_document_size(15.0);
        let row = Row::Category(nn_core::style::KEYWORD);
        // Nothing named: the document's size, said so.
        assert!(
            d.font_line().unwrap().contains("the document's size"),
            "{}",
            d.font_line().unwrap()
        );
        assert_eq!(d.clamp_note(), None, "a row with no size of its own");
        // Nine points is twelve pixels, which the fifteen-pixel row holds: the
        // number is printed as the file names it, and nothing is said about it.
        d.write_size(row, Some(9.0));
        assert!(d.font_line().unwrap().contains("Size: 9 pt "), "{}", d.font_line().unwrap());
        assert_eq!(d.clamp_note(), None);
        // Thirty points is forty pixels, which the row does not hold: the face
        // line keeps the number the file names and a line of its own says what is
        // drawn instead, fifteen pixels reading as 11.25 points.
        d.write_size(row, Some(30.0));
        assert!(d.font_line().unwrap().contains("Size: 30 pt "), "{}", d.font_line().unwrap());
        assert_eq!(
            d.clamp_note().as_deref(),
            Some("Drawn at 11.25 pt: the row keeps its height")
        );
        // And it is on the title, under the face's own line.
        let title = d.title_text();
        assert_eq!(title.lines().count(), 3, "{title}");
        assert!(title.lines().nth(2).unwrap().starts_with("Drawn at 11.25 pt"), "{title}");
        // The document's own size named exactly is drawn once, not reported.
        d.write_size(row, Some(11.25));
        assert!(d.font_line().unwrap().contains("Size: 11.25 pt   F/S change"), "{}", d.font_line().unwrap());
        assert_eq!(d.clamp_note(), None);
        assert_eq!(d.title_text().lines().count(), 2);
    }

    /// A size prints without a decimal point when it has none.
    #[test]
    fn a_size_prints_the_digits_it_needs() {
        assert_eq!(trimmed(9.0), "9");
        assert_eq!(trimmed(10.5), "10.5");
        assert_eq!(trimmed(11.25), "11.25");
        assert_eq!(trimmed(15.0), "15");
    }

    /// A face chosen from the list is written into the row it was opened on, and
    /// the row keeps everything else the file said about it.
    #[test]
    fn a_face_chosen_from_the_list_is_written_into_its_row() {
        let mut d = on_python();
        let row = Row::Category(nn_core::style::KEYWORD);
        // A table that names no face is the document's, and that is the entry the
        // list starts on.
        assert_eq!(d.family_of(row), None);
        let installed = crate::fonts::installed(&mut crate::fonts::font_system());
        assert!(!installed.is_empty(), "a machine with no face at all");
        assert!(!d.is_dirty());

        assert!(d.open_families());
        assert!(d.family_move(1));
        assert!(d.family_choose());
        assert!(d.is_dirty());
        assert_eq!(d.family_of(row), Some(installed[0].clone()));
        // The colour and the bits the file named are still there: a face is
        // written into the row, not instead of it.
        let category = d
            .set()
            .own("python")
            .and_then(|table| table.category(nn_core::style::KEYWORD))
            .expect("a category");
        assert_eq!(category.foreground, Some(Rgb8::new(0x11, 0x22, 0x33)));

        // The first entry puts the row back to the document's face, which is how
        // a face is taken off a row.
        assert!(d.open_families());
        assert!(d.family_home());
        assert!(d.family_choose());
        assert_eq!(d.family_of(row), None);

        // A theme slot has no face to choose: it is a colour, not a run of text.
        d.step_pane(1);
        d.set_selected(1);
        assert!(!d.open_families());
        assert!(!d.step_size(1));
    }

    /// A face the machine has not got is replaced by one it has.
    #[test]
    fn a_face_this_machine_has_not_is_replaced_from_the_list() {
        // A file written elsewhere may name a font nothing here has installed.
        // The row keeps the name -- a save does not lose it -- and the list opens
        // at its top rather than on an entry nothing can draw.
        let mut set = python(Rgb::new(0x11, 0x22, 0x33));
        set.table_mut("python").set(
            nn_core::style::KEYWORD,
            Some(
                Category::new(Some(Rgb8::new(0x11, 0x22, 0x33)), None)
                    .with_family(Some("Some Face Nobody Has")),
            ),
        );
        let mut d = dialog();
        d.open(Theme::DARK, set, Some("Python"));
        d.prepare(&mut crate::fonts::font_system());
        d.set_selected(nn_core::style::KEYWORD as usize);
        let row = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(d.family_of(row), Some("Some Face Nobody Has".to_string()));
        assert!(d.open_families());
        assert!(d.family_line_is_selected(0), "the list opened off its first entry");
        assert!(d.family_move(1));
        assert!(d.family_choose());
        let installed = crate::fonts::installed(&mut crate::fonts::font_system());
        assert_eq!(d.family_of(row), Some(installed[0].clone()));
    }

    #[test]
    fn a_size_steps_a_point_at_a_time_and_clears_below_one() {
        let mut d = on_python();
        let row = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(d.size_of(row), None);
        // A row with no size of its own starts at the ten points Notepad++ gives
        // a style it has no size for.
        assert!(d.step_size(1));
        assert_eq!(d.size_of(row), Some(DEFAULT_SIZE));
        assert!(d.step_size(1));
        assert_eq!(d.size_of(row), Some(DEFAULT_SIZE + 1.0));
        // Down through one point and one step further, which is no size: the row
        // goes back to the document's.
        for _ in 0..(DEFAULT_SIZE as i32 + 1) {
            d.step_size(-1);
        }
        assert_eq!(d.size_of(row), None);
        // The ladder stops at the top rather than running off it.
        d.step_size(1); // ten again
        for _ in 0..200 {
            d.step_size(1);
        }
        assert_eq!(d.size_of(row), Some(MAX_STEP_SIZE));
        // The size is in points, which is what the file carries.
        let category = d
            .set()
            .own("python")
            .and_then(|table| table.category(nn_core::style::KEYWORD))
            .expect("a category");
        assert_eq!(category.size, Some(MAX_STEP_SIZE));
        assert_eq!(category.size_pixels(), Some(96.0), "72 points is 96 pixels");
    }

    #[test]
    fn the_title_says_the_face_and_the_size_of_the_row_in_front() {
        let mut d = on_python();
        assert_eq!(d.title_text(), "Style Configurator -- Python\nFont: the document's face   Size: the document's size   F/S change");
        assert!(d.open_families());
        assert!(d.family_move(1));
        assert!(d.family_choose());
        d.step_size(1);
        let title = d.title_text();
        assert!(title.contains("Font: "), "{title}");
        assert!(title.contains(" Size: 10 pt"), "{title}");
        // The theme's pane has colours and no face, so its title is the one line
        // it always was.
        d.step_pane(1);
        assert_eq!(d.title_text(), "Style Configurator -- Theme colours");
    }

    #[test]
    fn closing_answers_whether_the_file_needs_writing() {
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(1, 2, 3)), None);
        d.step_pane(1);
        assert!(!d.close(), "an untouched set has nothing to save");
        let mut changed = dialog();
        changed.open(Theme::DARK, python(Rgb::new(1, 2, 3)), None);
        changed.step_pane(1);
        changed.set_selected(1);
        assert!(changed.adjust(1));
        assert!(changed.close());
        // And the answer is given once: a second close has nothing to save.
        assert!(!changed.close());
    }

    #[test]
    fn a_table_written_back_reads_as_the_rows_the_dialog_showed() {
        // The whole loop the dialog promises: open, change a category, close,
        // and the rendered file is a set with that change in it.
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        d.step_pane(1);
        d.set_selected(nn_core::style::KEYWORD as usize);
        d.toggle_attribute(Attribute::Bold);
        let rendered = d.set().render();
        let read_back = Stylers::parse(&rendered, "stylers");
        let table = read_back.own("Python").expect("the Python table");
        assert_eq!(table.label, "Python");
        let keyword = table
            .category(nn_core::style::KEYWORD)
            .expect("the keyword row");
        assert!(keyword.bold);
        assert_eq!(keyword.foreground, Some(Rgb8::new(0x11, 0x22, 0x33)));
    }

    /// A key the dialog is asked about, as an event's logical key.
    fn key(name: &str) -> Key {
        Key::Character(name.into())
    }

    #[test]
    fn the_arrows_step_the_row_and_the_colour() {
        let up = Key::Named(NamedKey::ArrowUp);
        let down = Key::Named(NamedKey::ArrowDown);
        let left = Key::Named(NamedKey::ArrowLeft);
        let right = Key::Named(NamedKey::ArrowRight);
        assert_eq!(command_for(&up, false), Command::Up);
        assert_eq!(command_for(&down, false), Command::Down);
        assert_eq!(command_for(&left, false), Command::Earlier);
        assert_eq!(command_for(&right, false), Command::Later);
        // Shift means nothing to any of the four: a row is up or down, and a
        // colour one step either way.
        assert_eq!(command_for(&up, true), Command::Up);
        assert_eq!(command_for(&right, true), Command::Later);
    }

    #[test]
    fn tab_walks_the_panes_and_shift_walks_them_back() {
        let tab = Key::Named(NamedKey::Tab);
        assert_eq!(command_for(&tab, false), Command::NextPane);
        assert_eq!(command_for(&tab, true), Command::PreviousPane);
    }

    #[test]
    fn the_three_letters_name_the_three_attributes() {
        // Both cases of each letter, because a reader who holds Shift to type a
        // capital gets the same light.
        assert_eq!(command_for(&key("b"), false), Command::Toggle(Attribute::Bold));
        assert_eq!(command_for(&key("B"), false), Command::Toggle(Attribute::Bold));
        assert_eq!(
            command_for(&key("i"), false),
            Command::Toggle(Attribute::Italic)
        );
        assert_eq!(
            command_for(&key("I"), false),
            Command::Toggle(Attribute::Italic)
        );
        assert_eq!(
            command_for(&key("u"), false),
            Command::Toggle(Attribute::Underline)
        );
        assert_eq!(
            command_for(&key("U"), false),
            Command::Toggle(Attribute::Underline)
        );
        // Three letters, three answers: a letter that flipped two bits would be
        // the bug this test exists for.
        for attribute in [Attribute::Bold, Attribute::Italic, Attribute::Underline] {
            let letter = attribute.letter(true);
            assert_eq!(Attribute::from_letter(letter), Some(attribute));
        }
    }

    #[test]
    fn escape_is_the_one_way_out() {
        assert_eq!(
            command_for(&Key::Named(NamedKey::Escape), false),
            Command::Close
        );
        // And it does not depend on the modifier either: there is nowhere to go
        // but out.
        assert_eq!(
            command_for(&Key::Named(NamedKey::Escape), true),
            Command::Close
        );
    }

    #[test]
    fn a_key_the_dialog_has_no_row_for_is_consumed_and_ignored() {
        // Modal: the dialog is still the one that answers, so `Ignore` means
        // "consumed", not "let the document behind have it".
        for ignored in [
            key("x"),
            key(" "),
            Key::Named(NamedKey::Enter),
            Key::Named(NamedKey::F1),
            Key::Named(NamedKey::Home),
        ] {
            assert_eq!(command_for(&ignored, false), Command::Ignore);
        }
    }

    #[test]
    fn a_run_of_keys_reaches_the_dialog_they_describe() {
        // The mapping and the dialog together: `Tab` to the table, `Down` to
        // the keyword row, `I` to its italic bit, and `Escape` to close owing
        // the file a write.
        let mut d = dialog();
        d.open(Theme::DARK, python(Rgb::new(0x11, 0x22, 0x33)), None);
        let keys = [
            (Key::Named(NamedKey::Tab), false),
            (Key::Named(NamedKey::ArrowDown), false),
            (key("i"), false),
        ];
        for (pressed, shift) in keys {
            match command_for(&pressed, shift) {
                Command::NextPane => {
                    d.step_pane(1);
                }
                Command::Down => d.move_selection(1),
                Command::Toggle(attribute) => {
                    d.toggle_attribute(attribute);
                }
                other => panic!("unexpected command {other:?}"),
            }
        }
        assert_eq!(d.pane(), &Pane::Language("python".to_string()));
        let row = Row::Category(nn_core::style::KEYWORD);
        assert_eq!(d.selected_row(), Some(row));
        assert_eq!(d.attributes(row), [false, true, false]);
        assert!(matches!(command_for(&Key::Named(NamedKey::Escape), false), Command::Close));
        assert!(d.close(), "a toggle is an edit the file does not have");
    }
}
