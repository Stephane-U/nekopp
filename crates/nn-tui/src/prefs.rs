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

//! The preferences dialog.
//!
//! The same twenty-five rows, in the same order, offering the same values as
//! the window's -- because the rows, the values and the steps between them are
//! all in `nn-shared`, and this file is only what is left when the drawing is a
//! grid of cells instead of a shader: a box, a lit row, and four keys.
//!
//! Two of the twenty-five are the window's alone and are shown as such rather
//! than hidden. A terminal has no font to size and no window to scale, but a
//! user who opens both dialogs should find the same list in the same order, and
//! a row that quietly disappeared from one of them would be a worse answer than
//! a row that says it does not apply.

use nn_shared::i18n::{Catalog, Language};
use nn_shared::prefs::{self, Row, ROWS};
use nn_shared::settings::Settings;

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::Grid;

/// The title on the box, and the keys along its bottom edge.
///
/// Both are the window's own sentences, so the catalogue carries them and a
/// translation covers this dialog as it covers that one.
const TITLE: &str = "Preferences";
const HINT: &str = "Up/Down  Left/Right  Enter open  Esc close";

/// How many entries of a list are shown at once, before it starts scrolling.
const PICKER_ROWS: usize = 12;

/// The rows a terminal cannot honour, and what it says instead of a value.
///
/// The font size is pixels and the window scale is a multiplier on a font; a
/// terminal is told its cell size by the terminal. The row is still drawn, with
/// its reason on the right, so the list is the same length in both dialogs.
fn unhonoured(row: Row) -> Option<&'static str> {
    match row {
        Row::FontSize => Some("the terminal's font"),
        // A cell is a character, and which face draws it is the terminal
        // emulator's business: the same reason there is no size to set.
        Row::FontFamily => Some("the terminal's font"),
        Row::UiFontSize => Some("the terminal's font"),
        // The terminal's own shaper decides, and most of them do not ligate.
        Row::Ligatures => Some("the terminal's font"),
        Row::UiScale => Some("follows the display"),
        // The caret here is the terminal's own cursor: its shape, its width and
        // whether it blinks are the cursor of the terminal emulator, which this
        // program cannot reach. The current line is drawn as a band, with no
        // frame to make thicker.
        Row::CaretStyle | Row::CaretBlink => Some("the terminal's cursor"),
        Row::FrameWidth => Some("no frame in a terminal"),
        // The terminal's scroll ends with the last line: the rows below it are
        // the shell's own, and a pane that scrolled past its text would be
        // showing the bar under the document.
        Row::ScrollBeyond => Some("the terminal stops at the last line"),
        // The bar is there -- Midnight Commander's drops -- but the buttons at
        // its right end are a mouse gesture, and there is no mouse on a bar.
        Row::MenuButtons => Some("no buttons in a terminal"),
        // A terminal has no toolbar at all: the row that shows it and the
        // dialog that trims it both have nothing to act on.
        Row::Toolbar | Row::ToolbarButtons => Some("no toolbar in a terminal"),
        // A cell holds one glyph. An edge drawn over the text would eat the
        // character it stands on, and the shade of a background mode has no
        // depth to shade with: the page is one colour per cell in a terminal.
        Row::EdgeColumns | Row::EdgeBackground => Some("no vertical edge in a cell grid"),
        _ => None,
    }
}

/// A list the dialog opened over itself.
///
/// The two rows that offer fifty values and twenty-four -- the theme and the
/// language -- step on Left and Right and open this on Enter, which is what the
/// window does with them too: a list you can read beats fifty presses of an
/// arrow.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Picker {
    /// How many rows the screen last had room for.
    ///
    /// The list is drawn smaller on a short terminal rather than not at all, and
    /// the scroll window follows what is on screen: a list that kept its twelve
    /// rows of arithmetic while the screen showed six would light a row that is
    /// not drawn, and a list that was not drawn at all still took every key.
    window: usize,
    /// The row it belongs to, which is what it is titled and what it writes to.
    row: Row,
    /// What it offers, top to bottom, as it was before anything was typed. An
    /// entry's position here is the value it stands for, which is why the
    /// search narrows `shown` rather than this.
    items: Vec<String>,
    /// Which of `items` the search left, in the order they are drawn.
    shown: Vec<usize>,
    /// Which of `shown` is lit.
    selected: usize,
    /// What has been typed to narrow the list.
    filter: String,
}

impl Picker {
    /// The list `row` offers, with the entry in force lit.
    fn open(row: Row, settings: &Settings, languages: &[(String, String)]) -> Picker {
        let items: Vec<String> = match row {
            // The built-in palettes and then the `stylers.xml` files of the
            // themes folder, from the list the Settings menu is built from, so
            // an entry's index means the same thing in both.
            Row::Theme => nn_shared::themes::labels(),
            // The three New Document rows offer one plain list each, in the
            // order the shared module answers for, so the label a list shows is
            // the value that gets saved.
            Row::NewEol | Row::NewEncoding | Row::NewLanguage => nn_shared::prefs::choices(row),
            _ => languages.iter().map(|(_, name)| name.clone()).collect(),
        };
        let selected = match row {
            Row::Theme => nn_shared::themes::rows()
                .iter()
                .position(|row| {
                    row.in_force(settings.theme, settings.theme_path.as_deref())
                })
                .unwrap_or(0),
            Row::NewEol | Row::NewEncoding | Row::NewLanguage => {
                nn_shared::prefs::choice_of(settings, row)
            }
            _ => languages
                .iter()
                .position(|(file, _)| {
                    file.as_str() == settings.language.as_deref().unwrap_or("")
                })
                .unwrap_or(0),
        };
        Picker {
            row,
            shown: (0..items.len()).collect(),
            items,
            selected,
            filter: String::new(),
            window: PICKER_ROWS,
        }
    }

    /// Narrows `shown` to the entries whose label holds what has been typed.
    ///
    /// The lit entry goes back to the top: the one the list opened on may be a
    /// name the letters have just taken away.
    fn refilter(&mut self) {
        let needle = self.filter.to_lowercase();
        self.shown = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| needle.is_empty() || item.to_lowercase().contains(&needle))
            .map(|(index, _)| index)
            .collect();
        self.selected = 0;
    }

    /// The entry of `items` the list has lit, which is the value Enter writes.
    fn chosen(&self) -> Option<usize> {
        self.shown.get(self.selected).copied()
    }

    /// The first entry drawn, chosen so the lit one is always in the window.
    fn first(&self) -> usize {
        let window = self.window.max(1);
        if self.selected < window {
            0
        } else {
            self.selected + 1 - window
        }
    }

    /// How many entries the list is showing.
    fn len(&self) -> usize {
        self.shown.len()
    }

    /// Writes the lit entry into `settings`.
    fn choose(&self, settings: &mut Settings, languages: &[(String, String)]) {
        let Some(index) = self.chosen() else {
            return;
        };
        match self.row {
            Row::Theme => {
                if let Some(row) = nn_shared::themes::rows().get(index) {
                    match row.choice() {
                        Some(choice) => {
                            settings.theme = choice;
                            // A file wins over the palette when the settings are
                            // applied, so a picked built-in clears it; otherwise
                            // the picker would report one theme and the screen
                            // would draw another.
                            settings.theme_path = None;
                        }
                        None => settings.theme_path = row.stored_path(),
                    }
                }
            }
            Row::NewEol | Row::NewEncoding | Row::NewLanguage => {
                nn_shared::prefs::choose(settings, self.row, index);
            }
            _ => {
                if let Some((file, _)) = languages.get(index) {
                    settings.language = if file.is_empty() {
                        None
                    } else {
                        Some(file.clone())
                    };
                }
            }
        }
    }
}

/// The dialog: whether it is up, which row is lit, and the words it reads them
/// through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefs {
    open: bool,
    /// Which row of the list on offer is lit: a position in `visible`, not in
    /// `Row::ALL`.
    selected: usize,
    /// The rows on offer: every setting, or the ones the search left.
    visible: Vec<Row>,
    /// What has been typed into the dialog itself, to narrow the list.
    search: String,
    /// The catalogue the labels and values are read through, or `None` for
    /// English.
    catalog: Option<Catalog>,
    /// The languages the Language row steps through, English first.
    languages: Vec<(String, String)>,
    /// The list a row opened, while it is up.
    picker: Option<Picker>,
    /// The language of the document in front, which the two per-language rows
    /// are about. `None` when that document has no named language.
    language: Option<String>,
    /// The action row Enter was pressed on, waiting to be read by the shell.
    ///
    /// An action row opens something the dialog does not own -- the Shortcut
    /// Mapper, the backup directory's field -- so the dialog says which row was
    /// pressed and the shell does the opening, exactly as it does for a command.
    action: Option<Row>,
}

impl Prefs {
    /// A closed dialog on its first row.
    pub fn new() -> Self {
        Prefs {
            open: false,
            selected: 0,
            visible: Row::ALL.to_vec(),
            search: String::new(),
            catalog: None,
            languages: vec![(String::new(), "English".to_string())],
            picker: None,
            language: None,
            action: None,
        }
    }

    /// Swaps in a catalogue, or clears it back to English with `None`.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
    }

    /// Sets the languages the Language row offers, English first.
    ///
    /// The window's shape, built from the same list: `("", "English")` for the
    /// untranslated one, then the English name of each installed file, so a
    /// reader looking for Spanish finds it under `S` whatever it calls itself.
    pub fn set_languages(&mut self, list: &[Language]) {
        self.languages = std::iter::once((String::new(), "English".to_string()))
            .chain(list.iter().map(|one| (one.file.clone(), one.english.clone())))
            .collect();
    }

    /// The translation of `english`, or `english` itself.
    fn tr<'a>(&'a self, english: &'a str) -> &'a str {
        match &self.catalog {
            Some(catalog) => catalog.tr(english),
            None => english,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The action row Enter was pressed on, once.
    ///
    /// Read by the shell on the same keystroke, so a row pressed twice opens
    /// twice rather than once and a stale one never opens at all.
    pub fn take_action(&mut self) -> Option<Row> {
        self.action.take()
    }

    /// Names the language the two per-language rows are about.
    ///
    /// Set when the dialog is opened, from the document in front: the rows are a
    /// language's house style, and the language to change is the one being read.
    pub fn set_language(&mut self, language: Option<&str>) {
        self.language = language.map(|name| name.to_string());
    }

    pub fn open(&mut self) {
        self.open = true;
        self.selected = 0;
        self.visible = Row::ALL.to_vec();
        self.search.clear();
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// The position that is lit. Only the tests ask: the shell draws the lit row
    /// from the field itself.
    #[cfg(test)]
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// What has been typed into the dialog, or `None` when every row is on
    /// offer.
    #[cfg(test)]
    pub fn search(&self) -> Option<&str> {
        if self.search.is_empty() {
            None
        } else {
            Some(self.search.as_str())
        }
    }

    /// The rows the dialog is offering, in the order it draws them.
    #[cfg(test)]
    pub fn rows_on_offer(&self) -> &[Row] {
        &self.visible
    }

    /// Narrows the list to the settings whose label holds what is typed.
    fn search_type(&mut self, text: &str) {
        self.search.push_str(text);
        self.refilter_rows();
    }

    /// Takes the last character back out of the search.
    fn search_backspace(&mut self) {
        if self.search.pop().is_some() {
            self.refilter_rows();
        }
    }

    /// Shows every setting again. Returns whether there was a search to drop.
    fn clear_search(&mut self) -> bool {
        if self.search.is_empty() {
            return false;
        }
        self.search.clear();
        self.refilter_rows();
        true
    }

    /// Rebuilds the list on offer and puts the highlight back at its top.
    fn refilter_rows(&mut self) {
        let catalog = &self.catalog;
        // The words a row's list is made of as well as its label: a reader
        // hunting for the Swahili translation types Swahili, and the row that
        // offers it is called `Language`.
        let offers = |row: Row| {
            let mut words = String::new();
            if row == Row::Language {
                for (_, label) in &self.languages {
                    words.push_str(label);
                    words.push(' ');
                }
            }
            words
        };
        let visible = nn_shared::prefs::rows_matching(
            &self.search,
            |row| match catalog {
                Some(catalog) => catalog.tr(row.label()).to_string(),
                None => row.label().to_string(),
            },
            offers,
        );
        self.visible = visible;
        self.selected = 0;
    }

    /// Which row is lit, clamped to the list on offer. Only the tests ask.
    #[cfg(test)]
    pub fn set_selected(&mut self, index: usize) {
        self.selected = index.min(self.visible.len().saturating_sub(1));
    }

    /// Handles one key. `true` when the dialog took it.
    ///
    /// Everything it took, it took: an arrow that ran off the end of the list
    /// still counts as the dialog's key rather than the document's, which is the
    /// rule a modal has to follow or the text underneath starts moving.
    pub fn handle(&mut self, key: Key, settings: &mut Settings) -> bool {
        if !self.open {
            return false;
        }
        // A list that is up owns the keys: the dialog behind it is not what the
        // user is looking at, and an arrow that moved both would move the row
        // under a list they are choosing from.
        if self.picker.is_some() {
            self.handle_picker(key, settings);
            return true;
        }
        // The search comes first, because a letter is a letter whatever the list
        // is showing: Escape is the way out of a search first and out of the
        // dialog second, and a space with nothing typed is dropped rather than
        // shown as a search for everything.
        match key {
            Key::Escape => {
                if !self.clear_search() {
                    self.close();
                }
                return true;
            }
            Key::Char(' ') if self.search.is_empty() => return true,
            Key::Char(letter) => {
                self.search_type(&letter.to_string());
                return true;
            }
            Key::Backspace => {
                self.search_backspace();
                return true;
            }
            _ => {}
        }
        // A search that matched nothing has no row to step or open, and a key
        // that acted on one would change a value behind an empty box.
        let Some(row) = self.visible.get(self.selected).copied() else {
            return true;
        };
        match key {
            Key::Up => self.selected = self.selected.saturating_sub(1),
            Key::Down => {
                self.selected = (self.selected + 1).min(self.visible.len().saturating_sub(1))
            }
            Key::PageUp => self.selected = 0,
            Key::PageDown => self.selected = self.visible.len().saturating_sub(1),
            // A row the terminal cannot honour takes the key and does nothing
            // with it. Stepping it would write a font size this program cannot
            // use into the file the window reads, so a key pressed here would
            // resize text somewhere else.
            Key::Left if unhonoured(row).is_none() => {
                prefs::adjust_for(settings, row, -1, &self.languages, self.language.as_deref());
            }
            // Enter opens the list for the two rows that have one, because
            // stepping through fifty themes is not a way to find one.
            // An action row opens something the dialog does not own, so the
            // shell is told which row and does the opening itself.
            Key::Enter if row.is_action() && unhonoured(row).is_none() => {
                self.action = Some(row);
            }
            Key::Enter if row.opens_picker() && unhonoured(row).is_none() => {
                self.picker = Some(Picker::open(row, settings, &self.languages));
            }
            Key::Right | Key::Enter if unhonoured(row).is_none() => {
                prefs::adjust_for(settings, row, 1, &self.languages, self.language.as_deref());
            }
            _ => return true,
        }
        true
    }

    /// Handles a key while a list is up.
    ///
    /// Escape closes the list and leaves the setting as it was, which is what
    /// makes it safe to open one to look: nothing is written until Enter.
    fn handle_picker(&mut self, key: Key, settings: &mut Settings) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        match key {
            Key::Escape => self.picker = None,
            Key::Up => picker.selected = picker.selected.saturating_sub(1),
            Key::Down => picker.selected = (picker.selected + 1).min(picker.len().saturating_sub(1)),
            Key::PageUp => picker.selected = 0,
            Key::PageDown => picker.selected = picker.len().saturating_sub(1),
            // Typing narrows the list, the same way the window's list does: a
            // theme found by name beats fifty presses of an arrow.
            Key::Char(letter) => {
                picker.filter.push(letter);
                picker.refilter();
            }
            Key::Backspace => {
                if picker.filter.pop().is_some() {
                    picker.refilter();
                }
            }
            Key::Enter => {
                let chosen = picker.clone();
                chosen.choose(settings, &self.languages);
                self.picker = None;
            }
            _ => {}
        }
    }

    /// Draws the box over whatever is on the grid.
    /// Draws the dialog and, over it, the list a row opened.
    ///
    /// `&mut self` for the list's window: how many rows it has is decided by the
    /// screen it is drawn on, and the same number has to walk the selection, so
    /// the drawing writes it down.
    pub fn draw(&mut self, grid: &mut Grid, settings: &Settings) {
        if !self.open {
            return;
        }
        let width = grid.width();
        let height = grid.height();
        let labels = Row::ALL
            .iter()
            .map(|row| self.tr(row.label()).chars().count())
            .max()
            .unwrap_or(0);
        let widest = Row::ALL
            .iter()
            .map(|row| self.value(settings, *row).chars().count())
            .max()
            .unwrap_or(0);
        // One column of padding each side, one of border, and two between the
        // label and its value -- the same proportions the dropdowns use.
        let inner = labels + widest + 4;
        let box_width = (inner + 2).min(width.saturating_sub(2)).max(24.min(width));
        let box_height = (ROWS + 4).min(height.saturating_sub(2));
        if box_height < 5 || box_width < 12 {
            return;
        }
        let left = (width - box_width) / 2;
        let top = (height - box_height) / 2;

        draw_box(grid, left, top, box_width, box_height, self.tr(TITLE));
        let hint_at = top + box_height - 1;
        if self.search.is_empty() {
            let hint = self.tr(HINT);
            let hint_column = left + box_width.saturating_sub(2 + hint.chars().count());
            grid.text(hint_at, hint_column, hint, Tone::MenuHover);
        } else {
            // The search takes the keys' line, left aligned and cut from its
            // tail: the letters just typed are the ones worth showing, and the
            // box was sized before they arrived.
            let line = format!("{}  {}/{}", self.search, self.visible.len(), ROWS);
            let budget = box_width.saturating_sub(4);
            let letters: Vec<char> = line.chars().collect();
            let shown: String = letters[letters.len().saturating_sub(budget)..].iter().collect();
            grid.text(hint_at, left + 2, &shown, Tone::MenuHover);
        }

        // A terminal shorter than the list would hide the rows below the cut,
        // and the two at the bottom -- Language and Shortcuts -- are the ones a
        // user needs to reach. So the list scrolls with the lit row instead of
        // stopping where the box does.
        let room = hint_at.saturating_sub(top + 2);
        let first = if self.selected < room {
            0
        } else {
            self.selected + 1 - room
        };
        for (index, row) in self.visible.iter().enumerate().skip(first) {
            let at = top + 2 + index - first;
            if at >= hint_at {
                break;
            }
            let lit = index == self.selected;
            let tone = if lit { Tone::MenuHover } else { Tone::Menu };
            for column in left + 1..left + box_width - 1 {
                grid.put(at, column, ' ', tone);
            }
            grid.text(at, left + 2, self.tr(row.label()), tone);
            let value = self.value(settings, *row);
            let value_column = left + box_width - 2 - value.chars().count();
            grid.text(at, value_column, &value, tone);
        }

        // And the list over everything, because it is what the user is looking
        // at: the rows behind it are context, not a second place to press keys.
        if self.picker.is_some() {
            // The rows the screen can hold are written into the list before it is
            // drawn, because it is also what walks the selection: a short
            // terminal gets a shorter list, not an invisible one. The old code
            // drew nothing at all when the box did not fit and still gave the
            // list every key, so an Enter changed a setting from the far side of
            // the screen.
            let window = Self::picker_window(grid.height());
            if let Some(picker) = &mut self.picker {
                picker.window = window;
            }
            if let Some(picker) = self.picker.clone() {
                self.draw_picker(grid, &picker);
            }
        }
    }

    /// How many rows of a list a screen `height` rows tall can show.
    ///
    /// Two rows for the box's border and two of margin, at least one row of list,
    /// and never more than [`PICKER_ROWS`].
    fn picker_window(height: usize) -> usize {
        height.saturating_sub(4).clamp(1, PICKER_ROWS)
    }

    /// Draws the list a row opened, centred over the dialog.
    fn draw_picker(&self, grid: &mut Grid, picker: &Picker) {
        let width = grid.width();
        let height = grid.height();
        let inner = picker
            .items
            .iter()
            .map(|item| item.chars().count())
            .max()
            .unwrap_or(0);
        // One column of padding each side and one of border: the same shape as
        // the dialog's own box, so a list reads as part of it.
        let box_width = (inner + 4).min(width.saturating_sub(4)).max(10.min(width));
        let shown = picker.len().min(picker.window.max(1));
        let box_height = shown + 2;
        if box_height > height.saturating_sub(2) || box_width < 8 {
            // The list is shorter than the screen by construction now, so this is
            // the narrow case: a box narrower than eight cells is a title on its
            // own, and the dialog behind it is unreadable anyway.
            return;
        }
        let left = (width - box_width) / 2;
        let top = (height - box_height) / 2;
        // What was typed goes over the box's top edge, beside the row's own
        // name: the list can narrow to nothing, and the title has to say why.
        let title = if picker.filter.is_empty() {
            self.tr(picker.row.label()).to_string()
        } else {
            format!("{}  {}", self.tr(picker.row.label()), picker.filter)
        };
        draw_box(grid, left, top, box_width, box_height, &title);
        let first = picker.first();
        for (offset, index) in picker.shown.iter().enumerate().skip(first).take(shown) {
            let at = top + 1 + offset - first;
            let lit = offset == picker.selected;
            let tone = if lit { Tone::MenuHover } else { Tone::Menu };
            for column in left + 1..left + box_width - 1 {
                grid.put(at, column, ' ', tone);
            }
            grid.text(at, left + 2, &picker.items[*index], tone);
        }
    }

    /// What a row reads on the right: the shared answer, or why there is none.
    ///
    /// The words come through the catalogue -- `On`, `Never`, `Edit...` -- and
    /// the numbers keep their units, because [`prefs::value_of`] is asked for the
    /// word and not for the finished line.
    fn value(&self, settings: &Settings, row: Row) -> String {
        match unhonoured(row) {
            Some(reason) => self.tr(reason).to_string(),
            None => prefs::value_of_for(
                settings,
                row,
                &self.languages,
                self.language.as_deref(),
                &|text| self.tr(text).to_string(),
            ),
        }
    }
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
    use nn_shared::settings::{AutoIndent, IndentUsing};
    use nn_shared::theme::ThemeChoice;

    /// The index of `row` in the dialog. Derived rather than typed, because a
    /// row added above it would make a fixed number point at something else.
    fn row_of(row: Row) -> usize {
        Row::ALL
            .iter()
            .position(|each| *each == row)
            .expect("a row of the dialog")
    }

    /// The index of the Language row, which is the row that steps through the
    /// installed translations.
    fn language_row() -> usize {
        row_of(Row::Language)
    }

    fn dialog() -> Prefs {
        let mut prefs = Prefs::new();
        prefs.open();
        prefs
    }

    /// What the dialog puts on an 80 by 24 grid, as text.
    fn screen(prefs: &mut Prefs, settings: &Settings) -> String {
        // Tall enough for every row: the dialog is twenty-nine rows now, and a
        // screen that cut the last three would make the test about clipping
        // rather than about translation.
        let mut grid = Grid::new(80, 34);
        prefs.draw(&mut grid, settings);
        (0..34)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A catalogue written in this editor's own schema: one file, no ids.
    fn french() -> Catalog {
        let xml = concat!(
            "<NotepadPlus><Native-Langue name=\"Francais\" english=\"French\" ",
            "filename=\"french.xml\"><Menu><Main>",
            "<Item id=\"Theme\" name=\"Theme\"/>",
            "<Item id=\"Tab Width\" name=\"Tabulacion\"/>",
            "<Item id=\"On\" name=\"Oui\"/>",
            "<Item id=\"Off\" name=\"Non\"/>",
            "<Item id=\"Preferences\" name=\"Preferences (fr)\"/>",
            "</Main></Menu></Native-Langue></NotepadPlus>",
        );
        Catalog::parse(None, xml).expect("a catalog")
    }

    #[test]
    fn a_closed_dialog_takes_no_keys() {
        let mut prefs = Prefs::new();
        let mut settings = Settings::default();
        assert!(!prefs.handle(Key::Down, &mut settings));
        assert_eq!(prefs.selected(), 0);
    }

    #[test]
    fn the_arrows_move_through_every_row_and_stop_at_the_ends() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        prefs.handle(Key::Up, &mut settings);
        assert_eq!(prefs.selected(), 0);
        for _ in 0..ROWS + 5 {
            prefs.handle(Key::Down, &mut settings);
        }
        assert_eq!(prefs.selected(), ROWS - 1);
        prefs.handle(Key::PageUp, &mut settings);
        assert_eq!(prefs.selected(), 0);
    }

    #[test]
    fn right_and_left_step_the_lit_row_and_nothing_else() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        prefs.set_selected(row_of(Row::TabWidth));
        let before = settings.tab_width;
        prefs.handle(Key::Right, &mut settings);
        assert_eq!(settings.tab_width, before + 1);
        prefs.handle(Key::Left, &mut settings);
        assert_eq!(settings.tab_width, before);
        // A row it cannot honour leaves the setting alone.
        prefs.set_selected(row_of(Row::FontSize));
        prefs.handle(Key::Right, &mut settings);
        assert_eq!(settings.font_size, Settings::default().font_size);
    }

    #[test]
    fn the_indent_using_row_steps_between_its_two_words() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        prefs.set_selected(row_of(Row::IndentUsing));
        assert_eq!(prefs.value(&settings, Row::IndentUsing), "Space characters");
        prefs.handle(Key::Right, &mut settings);
        assert_eq!(settings.indent_using, IndentUsing::Tab);
        assert_eq!(prefs.value(&settings, Row::IndentUsing), "Tab character");
        // Two values, so it stops at the ends rather than wrapping.
        prefs.handle(Key::Right, &mut settings);
        assert_eq!(settings.indent_using, IndentUsing::Tab);
        prefs.handle(Key::Left, &mut settings);
        assert_eq!(settings.indent_using, IndentUsing::Space);
    }

    #[test]
    fn the_auto_indent_row_steps_through_the_three_modes() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        prefs.set_selected(row_of(Row::AutoIndent));
        assert_eq!(prefs.value(&settings, Row::AutoIndent), "Advanced");
        prefs.handle(Key::Left, &mut settings);
        assert_eq!(settings.auto_indent, AutoIndent::Basic);
        prefs.handle(Key::Left, &mut settings);
        assert_eq!(settings.auto_indent, AutoIndent::None);
        prefs.handle(Key::Left, &mut settings);
        assert_eq!(settings.auto_indent, AutoIndent::None);
        prefs.handle(Key::Right, &mut settings);
        assert_eq!(settings.auto_indent, AutoIndent::Basic);
    }

    #[test]
    fn the_three_indentation_rows_are_drawn_with_the_values_they_hold() {
        let mut prefs = dialog();
        let settings = Settings::default();
        prefs.set_selected(row_of(Row::AutoIndent));
        let text = screen(&mut prefs, &settings);
        assert!(text.contains("Indent Using"), "{text}");
        assert!(text.contains("Space characters"), "{text}");
        assert!(text.contains("Backspace Unindents"), "{text}");
        assert!(text.contains("Auto-Indent"), "{text}");
        assert!(text.contains("Advanced"), "{text}");
    }

    #[test]
    fn backspace_unindents_is_a_switch() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        prefs.set_selected(row_of(Row::BackspaceUnindents));
        assert_eq!(prefs.value(&settings, Row::BackspaceUnindents), "Off");
        prefs.handle(Key::Enter, &mut settings);
        assert!(settings.backspace_unindents);
        assert_eq!(prefs.value(&settings, Row::BackspaceUnindents), "On");
        assert!(prefs.picker.is_none(), "a switch opened a list");
    }

    #[test]
    fn escape_closes_the_dialog() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        assert!(prefs.handle(Key::Escape, &mut settings));
        assert!(!prefs.is_open());
    }

    #[test]
    fn the_box_is_centred_and_says_which_row_is_lit() {
        let mut prefs = dialog();
        let settings = Settings::default();
        let mut grid = Grid::new(80, 24);
        prefs.draw(&mut grid, &settings);
        let text: String = (0..24)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Preferences"), "{text}");
        assert!(text.contains("Tab Width"), "{text}");
        assert!(text.contains("the terminal's font"), "{text}");
        // Centred: the box does not touch either edge.
        let first = text.lines().position(|line| line.contains('┌')).unwrap();
        assert!(first > 0, "{first}");
    }

    #[test]
    fn every_row_is_drawn_with_its_value() {
        let prefs = dialog();
        let settings = Settings::default();
        for row in Row::ALL {
            assert!(!prefs.value(&settings, row).is_empty(), "{row:?}");
        }
    }

    #[test]
    fn a_list_on_a_short_screen_is_smaller_rather_than_invisible() {
        // The list was drawn only when its box fitted, and kept every key either
        // way: on a twelve-row terminal Enter changed the theme from a box nobody
        // could see. It is drawn short now, and the scroll window follows what is
        // on screen.
        let mut prefs = dialog();
        let mut settings = Settings::default();
        let row = Row::ALL
            .iter()
            .position(|row| *row == Row::Theme)
            .expect("the Theme row");
        prefs.set_selected(row);
        assert!(prefs.handle(Key::Enter, &mut settings), "the row opened nothing");
        assert!(prefs.picker.is_some(), "no list is up");
        let mut grid = Grid::new(80, 12);
        prefs.draw(&mut grid, &settings);
        let text: String = (0..12)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Theme"), "the list was not drawn:\n{text}");
        let picker = prefs.picker.as_ref().expect("the list");
        assert_eq!(picker.window, 8, "twelve rows less a border and a margin");
        // The lit row is inside what is drawn, wherever the selection is.
        let mut prefs = dialog();
        prefs.set_selected(row);
        prefs.handle(Key::Enter, &mut settings);
        for _ in 0..10 {
            prefs.handle(Key::Down, &mut settings);
        }
        prefs.draw(&mut grid, &settings);
        let picker = prefs.picker.as_ref().expect("the list");
        assert!(
            picker.selected >= picker.first() && picker.selected < picker.first() + picker.window,
            "the lit row fell outside the window: {} of {}..{}",
            picker.selected,
            picker.first(),
            picker.first() + picker.window
        );
    }

    #[test]
    fn a_short_terminal_scrolls_the_list_to_the_lit_row() {
        let mut prefs = dialog();
        let settings = Settings::default();
        // Twenty-four lines is the smallest screen anyone runs a terminal in,
        // and the box cannot hold twenty-nine rows in it.
        let drawn = |prefs: &mut Prefs| {
            let mut grid = Grid::new(80, 24);
            prefs.draw(&mut grid, &settings);
            (0..24)
                .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        };
        // The bottom of the list is off screen until it is reached, and then it
        // is on it: Shortcuts is the last row and the one a user goes looking
        // for.
        let text = drawn(&mut prefs);
        assert!(!text.contains("Shortcuts"), "{text}");
        prefs.set_selected(row_of(Row::Shortcuts));
        let text = drawn(&mut prefs);
        assert!(text.contains("Shortcuts"), "{text}");
        // The lit row is the last line of the box, so nothing below it is cut.
        let last = text
            .lines()
            .rev()
            .find(|line| line.contains('│') && !line.trim().is_empty())
            .expect("a box");
        assert!(last.contains("Shortcuts"), "{last}");
    }

    #[test]
    fn a_catalogue_translates_the_labels_and_the_words() {
        let mut prefs = dialog();
        prefs.set_catalog(Some(french()));
        let settings = Settings::default();
        let text = screen(&mut prefs, &settings);
        // The box's title, the row's own label, and the word a switch offers.
        assert!(text.contains("Preferences (fr)"), "{text}");
        assert!(text.contains("Tabulacion"), "{text}");
        assert!(text.contains("Oui"), "{text}");
        // What the catalogue does not cover stays English rather than blank.
        // A row near the top, because the box shows as many rows as the screen
        // holds and the ones below the fold are not drawn at all.
        assert!(text.contains("Indent Using"), "{text}");
    }

    #[test]
    fn enter_on_a_list_row_opens_the_list() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        // The first row is the theme, which has as many values as the themes
        // folder holds plus the built-in palettes, and a list.
        prefs.handle(Key::Enter, &mut settings);
        let picker = prefs.picker.as_ref().expect("a list");
        assert_eq!(picker.row, Row::Theme);
        assert_eq!(picker.items, nn_shared::themes::labels());
        // It opens on the value in force rather than at the top.
        assert_eq!(picker.selected, 0);
        // And the dialog is still up behind it.
        assert!(prefs.is_open());
    }

    #[test]
    fn choosing_from_the_list_sets_the_value_and_closes_it() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        prefs.handle(Key::Enter, &mut settings);
        prefs.handle(Key::Down, &mut settings);
        prefs.handle(Key::Enter, &mut settings);
        assert!(prefs.picker.is_none(), "the list stayed up");
        assert_eq!(settings.theme, ThemeChoice::ALL[1]);
        assert!(prefs.is_open(), "choosing a theme closed the dialog too");
    }

    #[test]
    fn escape_leaves_the_list_without_changing_anything() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        let before = settings.theme;
        prefs.handle(Key::Enter, &mut settings);
        prefs.handle(Key::Down, &mut settings);
        prefs.handle(Key::Escape, &mut settings);
        assert!(prefs.picker.is_none());
        assert_eq!(settings.theme, before, "an escape wrote a value");
        // The dialog is still up: one escape closes the list, not both.
        assert!(prefs.is_open());
    }

    #[test]
    fn the_search_finds_a_language_by_the_name_it_offers() {
        // The same fault the window had: the row is called `Language` and the
        // value in force is `English`, so `swa` answered nothing until the
        // translations the row offers were words the search looked in.
        let mut prefs = dialog();
        prefs.set_languages(&[Language {
            name: "Kiswahili".to_string(),
            english: "Swahili".to_string(),
            file: "swahili.xml".to_string(),
        }]);
        prefs.search_type("swa");
        assert_eq!(prefs.rows_on_offer(), [Row::Language]);
        prefs.search_backspace();
        prefs.search_backspace();
        prefs.search_backspace();
        prefs.search_type("zzz");
        assert!(prefs.rows_on_offer().is_empty());
    }

    #[test]
    fn the_language_list_offers_english_first_and_chooses_none() {
        let mut prefs = dialog();
        prefs.set_languages(&[Language {
            name: "Francais".to_string(),
            english: "French".to_string(),
            file: "french.xml".to_string(),
        }]);
        let mut settings = Settings {
            language: Some("french.xml".to_string()),
            ..Settings::default()
        };
        prefs.set_selected(language_row());
        prefs.handle(Key::Enter, &mut settings);
        let picker = prefs.picker.as_ref().expect("a list");
        assert_eq!(picker.items, ["English", "French"]);
        // It opened on the language in force, which is the second entry.
        assert_eq!(picker.selected, 1);
        prefs.handle(Key::PageUp, &mut settings);
        prefs.handle(Key::Enter, &mut settings);
        assert_eq!(settings.language, None, "English is the empty file name");
    }

    #[test]
    fn the_list_is_drawn_over_the_dialog_with_its_entries() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        prefs.handle(Key::Enter, &mut settings);
        let text = screen(&mut prefs, &settings);
        // The list's title is the row's label, and its entries are the themes.
        assert!(text.contains("Theme"), "{text}");
        assert!(text.contains("System"), "{text}");
        assert!(text.contains("Dark"), "{text}");
    }

    #[test]
    fn enter_still_steps_a_row_that_has_no_list() {
        let mut prefs = dialog();
        let mut settings = Settings::default();
        prefs.set_selected(row_of(Row::Wrap)); // a switch
        let before = settings.wrap;
        prefs.handle(Key::Enter, &mut settings);
        assert_ne!(settings.wrap, before);
        assert!(prefs.picker.is_none(), "a switch opened a list");
    }

    #[test]
    fn typing_narrows_the_settings_in_the_terminal_too() {
        // The window's dialog answers to typing; a reader who has learned that
        // in the window finds the same list here, on the line the keys were on.
        let mut prefs = dialog();
        let mut settings = Settings::default();
        for letter in "font".chars() {
            prefs.handle(Key::Char(letter), &mut settings);
        }
        assert_eq!(prefs.search(), Some("font"));
        // Three rows spell `font`: the document's size and face, and the
        // window's size. The terminal cannot honour the two that are about a
        // face, and the list still says so rather than hiding them.
        assert_eq!(
            prefs.rows_on_offer(),
            &[Row::FontSize, Row::FontFamily, Row::UiFontSize]
        );
        let drawn = screen(&mut prefs, &settings);
        assert!(drawn.contains("Font Size"), "{drawn}");
        assert!(drawn.contains(&format!("font  3/{ROWS}")), "{drawn}");
        assert!(!drawn.contains("Tab Width"), "the rows left out are not drawn");

        // Escape takes the letters first and closes the dialog second.
        prefs.handle(Key::Escape, &mut settings);
        assert!(prefs.is_open());
        assert_eq!(prefs.search(), None);
        assert_eq!(prefs.rows_on_offer().len(), ROWS);
        prefs.handle(Key::Escape, &mut settings);
        assert!(!prefs.is_open());
    }

    #[test]
    fn a_search_that_matched_nothing_in_the_terminal_steps_nothing() {
        // Same rule as the window's: a box that says nothing matched is not a
        // box whose hidden first row takes the arrow keys.
        let mut prefs = dialog();
        let mut settings = Settings::default();
        for letter in "zzz".chars() {
            prefs.handle(Key::Char(letter), &mut settings);
        }
        assert!(prefs.rows_on_offer().is_empty());
        let theme = settings.theme;
        prefs.handle(Key::Right, &mut settings);
        prefs.handle(Key::Enter, &mut settings);
        assert_eq!(settings.theme, theme);
        assert!(prefs.picker.is_none());
    }

    #[test]
    fn a_list_in_the_terminal_narrows_as_it_is_typed_into() {
        // The language list is the one long enough to need it, and Enter still
        // writes the entry that is lit rather than the one its position in the
        // narrowed list happens to stand at.
        let mut prefs = dialog();
        prefs.set_languages(&[
            Language {
                name: "Francais".to_string(),
                english: "French".to_string(),
                file: "french.xml".to_string(),
            },
            Language {
                name: "Kiswahili".to_string(),
                english: "Swahili".to_string(),
                file: "swahili.xml".to_string(),
            },
        ]);
        let mut settings = Settings::default();
        prefs.set_selected(language_row());
        prefs.handle(Key::Enter, &mut settings);
        assert!(prefs.picker.is_some(), "the list opened");
        for letter in "swa".chars() {
            prefs.handle(Key::Char(letter), &mut settings);
        }
        let picker = prefs.picker.as_ref().expect("a list");
        assert_eq!(picker.filter, "swa");
        assert_eq!(picker.len(), 1);
        let drawn = screen(&mut prefs, &settings);
        assert!(drawn.contains("Swahili"), "{drawn}");
        assert!(!drawn.contains("French"), "{drawn}");
        prefs.handle(Key::Enter, &mut settings);
        assert_eq!(settings.language.as_deref(), Some("swahili.xml"));
        assert!(prefs.picker.is_none());
    }

    #[test]
    fn the_language_row_steps_through_what_is_installed() {
        let mut prefs = dialog();
        prefs.set_languages(&[
            Language {
                name: "Francais".to_string(),
                english: "French".to_string(),
                file: "french.xml".to_string(),
            },
            Language {
                name: "Espanol".to_string(),
                english: "Spanish".to_string(),
                file: "spanish.xml".to_string(),
            },
        ]);
        let mut settings = Settings::default();
        assert_eq!(prefs.value(&settings, Row::Language), "English");
        prefs.set_selected(language_row());
        prefs.handle(Key::Right, &mut settings);
        assert_eq!(settings.language.as_deref(), Some("french.xml"));
        assert_eq!(prefs.value(&settings, Row::Language), "French");
        // And it stops at the end of the list rather than wrapping to English.
        prefs.handle(Key::Right, &mut settings);
        prefs.handle(Key::Right, &mut settings);
        assert_eq!(settings.language.as_deref(), Some("spanish.xml"));
    }
}
