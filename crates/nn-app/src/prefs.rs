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
//! A centred modal list, one row per setting, drawn in the overlay pass the
//! menu and the completion popup already share. It edits a *copy* of the
//! settings and hands it back on every change, so the caller decides when to
//! apply and when to write the file — the dialog never touches the disk.
//!
//! Like the function list, the rows are one text area rather than one per row.
//! The font is monospace, so padding the labels to a fixed column lines the
//! values up without a second layout.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics};
use glyphon::{TextArea, TextBounds};

use crate::i18n::Catalog;
use crate::quad::{QuadRenderer, SHADOW_SPREAD, SHADOW_STRENGTH};
use crate::settings::{FileDialog, Settings, ThemeChoice};
use crate::text::shaping_for;
use crate::theme::{Theme, ToGpu};

/// The narrowest the dialog gets, in pixels.
///
/// The actual width is measured from the widest line: a translation is longer
/// than the English it replaces often enough that a fixed one would clip it.
const WIDTH: f32 = 440.0;
/// Padding inside the frame.
const PADDING: f32 = 14.0;
/// The column the values start at, in characters.
const VALUE_COLUMN: usize = 18;
/// The fewest rows a dropdown shows before it gives up and scrolls inside them.
///
/// Only reached in a window too short to hold the list on either side of its
/// row: a list of fifty themes needs a thousand pixels, and a window that has
/// less than that above *and* below still has to show
/// something you can move through.
const PICKER_MIN_ROWS: usize = 4;
/// Padding above and below a dropdown's rows.
const PICKER_PADDING: f32 = 4.0;
/// The narrowest a dropdown gets, so a short list is not a sliver.
const PICKER_MIN_WIDTH: f32 = 150.0;
/// The keys a list takes, shown on the panel's own last line.
///
/// The dialog's hint sits under the rows, and a list with room for every entry
/// is long enough to cover it. Blanking the hint is what stops it drawing
/// through the panel, so the panel carries the keys instead of losing them.
const PICKER_FOOTER: &str = "Up/Down  Left/Right  Enter  Esc";
/// The dialog's title.
const TITLE: &str = "Preferences";
/// The hint line under the rows.
const HINT: &str = "Up/Down  Left/Right  Enter open  Esc close";

/// The Effects window's title and the line of keys under its rows.
const SFX_TITLE: &str = "Special Effects";
const SFX_HINT: &str = "Up/Down  Left/Right  Enter  Esc";

/// How long a narrowed list takes to dissolve into the one before it.
///
/// A fixed clock rather than the motion row's: those are durations for things
/// that *move*, and a dissolve is a change of content. Gentle's 260 ms leaves
/// the rows a letter took away hanging over the ones it left long enough to be
/// read twice; 90 ms is a cut with extra steps.
const FILTER_FADE: std::time::Duration = std::time::Duration::from_millis(140);
// The rows themselves moved to `nn-shared` in the hundred-and-fourteenth pass:
// which twenty-five settings the dialog offers, what each is called and which of
// them step rather than switch are the same decisions in a terminal, and a
// second list would have drifted at the first new setting. What a row holds is
// still the window's, and stays in this file.
pub use nn_shared::prefs::{Row, ROWS};

/// One row of the list a preferences row opens.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    /// A rule between one group of choices and the next.
    Divider,
    /// A choice, and the index it stands for in the row's own list.
    Choice {
        label: String,
        /// Into `nn_shared::themes::rows` for the theme row, into `languages`
        /// for the language row.
        index: usize,
    },
}

/// The list a preferences row opens.
///
/// Drawn as a panel below the row's value rather than as a second modal: it is
/// the row's content, and a modal would hide the dialog it belongs to.
struct Picker {
    /// The row it belongs to, which is what its choice means.
    row: Row,
    /// Its entries, top to bottom, divider included.
    entries: Vec<Entry>,
    /// The highlighted entry.
    selected: usize,
    /// The first entry drawn, for a list longer than its panel.
    first: usize,
    /// The entry that was in force when the list opened.
    ///
    /// The highlight puts its value in force as it moves, so the list has to
    /// remember where it started: Escape is the key that undoes a preview, and
    /// it cannot undo it to anywhere but here.
    opened_with: usize,
    /// Every entry, before the filter narrows them.
    ///
    /// Kept whole so a Backspace can widen the list again without reopening it,
    /// and because the filter is a view of the row's choices rather than a
    /// second copy of them.
    all: Vec<Entry>,
    /// What has been typed to narrow the list.
    ///
    /// Empty for the rows that take no filter: ninety localizations is a list
    /// worth searching, twenty-one palettes is a list worth reading.
    filter: String,
}

impl Picker {
    /// Whether a row's list takes what is typed into it.
    ///
    /// Ninety localizations and a hundred faces are lists worth searching;
    /// twenty-one palettes and the short lists are lists worth reading, and a
    /// letter typed at one of those must not empty it while a reader looks for
    /// a name in it. One rule, asked by the open and by the typing, because a
    /// list that shows a filter line and refuses to fill it is the fault this
    /// pairs with.
    fn searches(row: Row) -> bool {
        matches!(row, Row::Language | Row::FontFamily)
    }

    /// Moves the highlight by `delta` entries, stepping over dividers.
    ///
    /// Stops at the ends rather than wrapping: a list you can see the end of is
    /// a list where wrapping is a surprise. Returns whether the highlight moved,
    /// which is what a preview has to report: the value it stands for is put in
    /// force on every move, and a press that went nowhere has nothing to show.
    fn step(&mut self, delta: isize, capacity: usize) -> bool {
        let mut index = self.selected as isize;
        loop {
            index += delta;
            if index < 0 || index as usize >= self.entries.len() {
                return false;
            }
            if matches!(self.entries[index as usize], Entry::Choice { .. }) {
                break;
            }
        }
        let moved = index as usize != self.selected;
        self.selected = index as usize;
        self.scroll_into_view(capacity);
        moved
    }

    /// Keeps the highlight inside the visible window.
    fn scroll_into_view(&mut self, capacity: usize) {
        if capacity == 0 {
            return;
        }
        if self.selected < self.first {
            self.first = self.selected;
        }
        if self.selected >= self.first + capacity {
            self.first = self.selected + 1 - capacity;
        }
    }

    /// The widest label, in characters.
    fn widest(&self) -> usize {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Choice { label, .. } => Some(label.chars().count()),
                Entry::Divider => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// The highlighted entry, when it is a choice.
    fn chosen(&self) -> Option<usize> {
        match self.entries.get(self.selected) {
            Some(Entry::Choice { index, .. }) => Some(*index),
            _ => None,
        }
    }
}

/// Where an open list draws itself.
struct Panel {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    /// Entries shown, which is fewer than the list holds when it scrolls.
    rows: usize,
    /// Whether the panel carries the keys, because the dialog's own hint is
    /// underneath it.
    footer: bool,
}

/// The modal preferences list.
/// Where a dissolve stands after `elapsed`, as the share of the way from the
/// old list to the new one.
///
/// Ease-out cubic, the shape of the `Gentle` preset: the letters have already
/// been typed by the time this is drawn, so the start is not the part worth
/// showing, and a dissolve that ends abruptly looks like a stutter.
fn ease(elapsed: std::time::Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / FILTER_FADE.as_secs_f32()).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub struct Preferences {
    open: bool,
    selected: usize,
    /// The first row drawn.
    ///
    /// Kept rather than worked out from the highlight so that a page can move
    /// the view without dragging the highlight to the box's edge: Page Down
    /// shows the next screenful, which is a scroll and not a walk.
    first_row: usize,
    /// The rows on offer, in list order: every setting, or the ones the search
    /// left. `selected` is a position in this, not in `Row::ALL`.
    visible: Vec<Row>,
    /// What has been typed into the dialog itself, to narrow the list.
    search: String,
    /// The settings being edited. The caller reads this back after a change.
    settings: Settings,
    /// The localizations the Language row can step through, as `(file, name)`
    /// pairs. The first entry is always English, spelled `("", "English")`, so
    /// the row has a value even when nothing is installed.
    languages: Vec<(String, String)>,
    /// Every family this machine has, `Monospace` first: the list the
    /// `Font Family` row opens.
    ///
    /// Filled on the first `prepare` with the same scan the style dialog uses.
    /// A list of one means it has not been read yet.
    all_faces: Vec<String>,
    /// The language of the document in front, which the two per-language rows
    /// are about. `None` when that document has no named language.
    language: Option<String>,
    /// The list the highlighted row has open, if any.
    picker: Option<Picker>,
    /// The localization the panel's own words come from.
    ///
    /// `None` draws English. Every label this dialog owns goes through it, so a
    /// translated language translates the dialog too: a panel that answered in
    /// English under a menu bar answering in French was the mix this exists to
    /// stop.
    catalog: Option<Catalog>,
    title: Buffer,
    title_shaped: String,
    body: Buffer,
    body_shaped: String,
    /// The list as it stood before the last letter, while it fades out.
    ///
    /// A filter that takes twenty rows away does it between two frames, and a
    /// list that loses half its lines between two frames reads as a redraw
    /// rather than as a filter. This holds the frame that was, so the two can be
    /// drawn at the alphas a dissolve needs.
    body_before: Buffer,
    body_before_shaped: String,
    /// Set when the list has just been narrowed, so the next `prepare` -- the
    /// first place with a font system in hand -- takes the copy and starts the
    /// clock.
    fade_pending: bool,
    /// When the dissolve in hand started, if one is running.
    fade_since: Option<std::time::Instant>,
    /// The keystroke window: open or not, the row the highlight is on, and the
    /// text it draws.
    ///
    /// A window of its own rather than three more rows in the list, because the
    /// effect a reader wants to turn off is one of three that are all about the
    /// same thing, and a hundred-row list is not the place to look for it.
    sfx_open: bool,
    sfx_selected: usize,
    sfx_body: Buffer,
    sfx_shaped: String,
    /// The height the dialog stood at when that dissolve started.
    ///
    /// The box is as tall as its list, so filtering it narrows the box as well
    /// as emptying it, and a box that changes size between two frames moves the
    /// rows under the reader's eyes -- which is the jump the dissolve is meant
    /// to take away. The height is glided with the text instead.
    height_from: f32,
    picker_body: Buffer,
    picker_shaped: String,
    family: Family<'static>,
    /// The metrics the widget was last built with, so a density change can
    /// be told from the size already in hand.
    metrics: Metrics,
    char_width: f32,
    /// Window size, so the dialog can centre itself.
    viewport: (f32, f32),
}

impl Preferences {
    /// Builds a closed dialog.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        Self {
            open: false,
            selected: 0,
            first_row: 0,
            visible: Row::ALL.to_vec(),
            search: String::new(),
            settings: Settings::default(),
            languages: vec![(String::new(), "English".to_string())],
            all_faces: vec![nn_shared::settings::MONOSPACE.to_string()],
            language: None,
            picker: None,
            catalog: None,
            title: Buffer::new_empty(metrics),
            title_shaped: String::new(),
            body: Buffer::new_empty(metrics),
            body_shaped: String::new(),
            body_before: Buffer::new_empty(metrics),
            body_before_shaped: String::new(),
            fade_pending: false,
            fade_since: None,
            height_from: 0.0,
            sfx_open: false,
            sfx_selected: 0,
            sfx_body: Buffer::new_empty(metrics),
            sfx_shaped: String::new(),
            picker_body: Buffer::new_empty(metrics),
            picker_shaped: String::new(),
            family,
            metrics,
            char_width,
            viewport: (0.0, 0.0),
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
        self.body_before.set_metrics(metrics);
        self.picker_body.set_metrics(metrics);
        self.sfx_body.set_metrics(metrics);
    }

    /// The line height the widget was built with.
    ///
    /// Read from the metrics rather than kept beside them: a second copy is what
    /// left the rows and their highlight at the size the window opened at while
    /// the text around them grew.
    fn line_height(&self) -> f32 {
        self.metrics.line_height
    }

    /// Opens the dialog on a copy of `settings`.
    pub fn open(&mut self, settings: &Settings) {
        self.settings = settings.clone();
        self.selected = 0;
        self.first_row = 0;
        self.search.clear();
        self.refilter_rows();
        // The list this dialog shows on opening is not a narrowing of the one
        // it showed last time: there is nothing on screen to dissolve from, and
        // the rows from the last visit are not a frame of this one.
        self.fade_pending = false;
        self.fade_since = None;
        self.body_before_shaped.clear();
        self.body_shaped.clear();
        self.open = true;
        self.picker = None;
    }

    /// Closes the dialog, discarding nothing: the caller already has the edits.
    pub fn close(&mut self) {
        self.open = false;
        self.picker = None;
        self.sfx_open = false;
        // A dissolve cannot outlive the dialog it was drawn in.
        self.fade_pending = false;
        self.fade_since = None;
    }

    /// Whether the dialog is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The settings as edited so far.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Replaces the settings being edited.
    ///
    /// The Notepad++ import writes through here, so the dialog and the widgets
    /// keep reading from one place.
    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
    }

    /// Replaces the keymap in the settings being edited.
    ///
    /// The shortcut editor hands its result back through here, so the dialog
    /// stays the one place the caller reads settings from.
    pub fn set_keymap(&mut self, keymap: crate::keymap::Keymap) {
        self.settings.keymap = keymap;
    }

    /// Replaces the list the Language row steps through.
    ///
    /// English is prepended here rather than by the caller, so the row can never
    /// be left with no value to show. The labels are the English names of the
    /// languages: the dialog is otherwise English, and a list sorted by its own
    /// labels has to be labelled in a script the sorter understands.
    ///
    /// An open list keeps the entries it was opened with. Every move of its
    /// highlight puts a language in force and the window is retranslated before
    /// the next key, so rebuilding the labels here would move the entry under
    /// the user's finger and pin a new language on top of the list they are
    /// reading. The list re-reads this set when it is opened again.
    pub fn set_languages(&mut self, list: &[crate::i18n::Language]) {
        self.languages = std::iter::once((String::new(), "English".to_string()))
            .chain(list.iter().map(|l| (l.file.clone(), l.english.clone())))
            .collect();
    }

    /// The translations the Language row offers, English first.
    ///
    /// The window's Settings menu draws the same list, so it is read from here
    /// rather than built a second time: `(file, label)`, with the empty file
    /// name standing for English.
    pub fn languages(&self) -> &[(String, String)] {
        &self.languages
    }

    /// Swaps in a localization, or clears it with `None`.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
    }

    /// The translation of `english`, or `english` itself.
    fn tr<'a>(&'a self, english: &'a str) -> &'a str {
        match &self.catalog {
            Some(catalog) => catalog.tr(english),
            None => english,
        }
    }

    /// The label drawn on the left of `row`, in the current language.
    fn label(&self, row: Row) -> &str {
        self.tr(row.label())
    }

    /// The column the values start in, in characters.
    ///
    /// Measured from the longest label rather than fixed: translations are
    /// longer than their English often enough -- "Tabulación" is three
    /// characters past "Tab Width" -- that a fixed column runs the label into
    /// the value.
    fn value_column(&self) -> usize {
        Row::ALL
            .iter()
            .map(|row| self.label(*row).chars().count() + 2)
            .max()
            .unwrap_or(VALUE_COLUMN)
            .max(VALUE_COLUMN)
    }

    /// The highlighted row.
    pub fn selected(&self) -> Row {
        self.visible
            .get(self.selected)
            .copied()
            .unwrap_or(Row::ALL[0])
    }

    /// Opens the highlighted row's list. Returns whether it opened.
    ///
    /// The highlight starts on the value in force, so a list opened by mistake
    /// is closed with Escape and changes nothing.
    pub fn open_picker(&mut self) -> bool {
        if self.visible.is_empty() {
            return false;
        }
        let row = self.selected();
        let (entries, selected) = match row {
            Row::Theme => {
                // One scan, shared by the labels and by the entry in force, so
                // a file dropped in the folder while the dialog is open cannot
                // renumber the two against each other.
                let rows = nn_shared::themes::rows();
                let entries = self.theme_entries(&rows);
                let at = entries
                    .iter()
                    .position(|entry| match entry {
                        Entry::Choice { index, .. } => rows.get(*index).is_some_and(|row| {
                            row.in_force(
                                self.settings.theme,
                                self.settings.theme_path.as_deref(),
                            )
                        }),
                        Entry::Divider => false,
                    })
                    .unwrap_or(0);
                (entries, at)
            }
            Row::Language => {
                let entries = self.language_entries();
                (entries, 0)
            }
            // The faces this machine has, `Monospace` first: the index into
            // `faces` is what `set_choice` writes, so the list and the setting
            // address the same entries.
            Row::FontFamily => {
                let entries: Vec<Entry> = self
                    .all_faces
                    .iter()
                    .enumerate()
                    .map(|(index, label)| Entry::Choice {
                        label: label.clone(),
                        index,
                    })
                    .collect();
                let chosen = self
                    .settings
                    .font_family
                    .as_deref()
                    .unwrap_or(nn_shared::settings::MONOSPACE);
                let at = self
                    .all_faces
                    .iter()
                    .position(|face| face.eq_ignore_ascii_case(chosen))
                    .unwrap_or(0);
                (entries, at)
            }
            // The three New Document rows are one plain list each, in the order
            // the shared module answers for: the label comes from there, so the
            // value a list shows is the value that gets saved.
            _ if row.opens_picker() => {
                let entries: Vec<Entry> = nn_shared::prefs::choices(row)
                    .into_iter()
                    .enumerate()
                    .map(|(index, label)| Entry::Choice { label, index })
                    .collect();
                let at = nn_shared::prefs::choice_of(&self.settings, row);
                (entries, at)
            }
            _ => return false,
        };
        // The two long lists take a filter: ninety localizations and a hundred
        // faces are lists worth searching, twenty palettes is a list worth
        // reading.
        let filter = if Picker::searches(row) {
            Some(String::new())
        } else {
            None
        };
        self.picker = Some(Picker {
            row,
            entries: entries.clone(),
            selected,
            first: 0,
            opened_with: selected,
            all: entries,
            filter: filter.unwrap_or_default(),
        });
        // Scroll is clamped against the rows the window actually holds, which
        // means the list has to exist before the panel can be measured.
        let rows = self.picker_rows();
        if let Some(picker) = &mut self.picker {
            picker.scroll_into_view(rows);
        }
        self.picker_shaped.clear();
        true
    }

    /// Whether a list is open.
    pub fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    /// Closes the list and puts back the value it opened on.
    ///
    /// The highlight is a preview, so a list dismissed with Escape has to take
    /// the preview with it: three steps through the palettes and then Escape
    /// leaves the theme the list started on, not the third one. Returns whether
    /// there was a preview to undo.
    pub fn close_picker(&mut self) -> bool {
        let Some(picker) = self.picker.take() else {
            return false;
        };
        // Resolved against the whole list rather than the narrowed one: the
        // entry the list opened on keeps its position in `all` while the filter
        // renumbers what is drawn, and Escape has to put back the value the
        // list opened with, not whichever entry now stands at that number.
        let Some(Entry::Choice { index: opened, .. }) = picker.all.get(picker.opened_with) else {
            return false;
        };
        if picker.chosen() == Some(*opened) {
            return false;
        }
        self.set_choice(picker.row, *opened)
    }

    /// Moves the list's highlight by `delta`, stepping over dividers.
    ///
    /// The entry it lands on is put in force straight away, which is the whole
    /// point of a list of fifty palettes: you compare two of them by pressing
    /// Down once, not by choosing blind and looking at the result afterwards.
    /// Returns whether the value changed.
    pub fn picker_move(&mut self, delta: isize) -> bool {
        let capacity = self.picker_rows();
        let moved = match &mut self.picker {
            Some(picker) => picker.step(delta, capacity),
            None => false,
        };
        moved && self.apply_picker_choice()
    }

    /// Moves the list's highlight by a screenful, for Page Up and Page Down.
    pub fn picker_page(&mut self, pages: isize) -> bool {
        let rows = self.picker_rows().max(1) as isize;
        self.picker_move(pages * (rows - 1))
    }

    /// Highlights the first entry of the list.
    pub fn picker_home(&mut self) -> bool {
        self.picker_jump(false)
    }

    /// Highlights the last entry of the list.
    pub fn picker_end(&mut self) -> bool {
        self.picker_jump(true)
    }

    /// Highlights the first or last choice, stepping over a leading or
    /// trailing rule. Returns whether the value changed.
    fn picker_jump(&mut self, last: bool) -> bool {
        let capacity = self.picker_rows();
        let Some(picker) = &mut self.picker else {
            return false;
        };
        let index = if last {
            picker
                .entries
                .iter()
                .rposition(|entry| matches!(entry, Entry::Choice { .. }))
        } else {
            picker
                .entries
                .iter()
                .position(|entry| matches!(entry, Entry::Choice { .. }))
        };
        let Some(index) = index else {
            return false;
        };
        if index == picker.selected {
            return false;
        }
        picker.selected = index;
        picker.scroll_into_view(capacity);
        self.apply_picker_choice()
    }

    /// Narrows the open list to the entries whose label holds what was typed.
    ///
    /// Typed rather than prompted: the list is already the thing being read, and
    /// a second box to type into would be a second place to look. The highlight
    /// follows to the top of what is left, so Return still means "this one"
    /// after a letter.
    fn refilter(&mut self) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        picker.entries = if picker.filter.is_empty() {
            // Whole again, rules and all: a Backspace has to give back the list
            // that was there, not a copy of it that lost a divider.
            picker.all.clone()
        } else {
            let filter = picker.filter.to_lowercase();
            picker
                .all
                .iter()
                .filter(|entry| match entry {
                    Entry::Divider => false,
                    Entry::Choice { label, .. } => label.to_lowercase().contains(&filter),
                })
                .cloned()
                .collect()
        };
        picker.selected = 0;
        picker.first = 0;
    }

    /// Narrows the open list by `text`. Returns whether the list changed.
    pub fn picker_type(&mut self, text: &str) -> bool {
        let Some(picker) = &mut self.picker else {
            return false;
        };
        // Only a list long enough to be worth searching takes what is typed;
        // the palettes and the code pages are lists to read.
        if !Picker::searches(picker.row) {
            return false;
        }
        picker.filter.push_str(text);
        self.refilter();
        true
    }

    /// Takes the last character back out of the filter.
    pub fn picker_backspace(&mut self) -> bool {
        let Some(picker) = &mut self.picker else {
            return false;
        };
        if picker.filter.pop().is_none() {
            return false;
        }
        self.refilter();
        true
    }

    /// What has been typed into the open list, for the frame that draws it.
    pub fn picker_filter(&self) -> Option<&str> {
        self.picker
            .as_ref()
            .map(|picker| picker.filter.as_str())
            .filter(|filter| !filter.is_empty())
    }

    /// Highlights entry `index`. Returns whether it was a choice.
    pub fn picker_select(&mut self, index: usize) -> bool {
        let Some(picker) = &mut self.picker else {
            return false;
        };
        if index >= picker.entries.len() {
            return false;
        }
        picker.selected = index;
        matches!(picker.entries[index], Entry::Choice { .. })
    }

    /// Puts the highlighted entry in force and closes the list.
    pub fn picker_choose(&mut self) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        if let Some(index) = picker.chosen() {
            self.set_choice(picker.row, index);
        }
    }

    /// Puts the highlighted entry in force, leaving the list open.
    ///
    /// Returns whether the value changed.
    fn apply_picker_choice(&mut self) -> bool {
        let Some(picker) = &self.picker else {
            return false;
        };
        let (row, Some(index)) = (picker.row, picker.chosen()) else {
            return false;
        };
        self.set_choice(row, index)
    }

    /// Writes one entry of a row's list into the settings.
    ///
    /// The one place a choice becomes a value, so the preview, the choice and
    /// the revert cannot disagree about what an entry means. Returns whether the
    /// value changed.
    fn set_choice(&mut self, row: Row, index: usize) -> bool {
        let before = self.settings.clone();
        match row {
            Row::Theme => match nn_shared::themes::rows().get(index) {
                Some(row) => match row.choice() {
                    Some(choice) => {
                        self.settings.theme = choice;
                        // The file has to go: it wins over the palette, so a
                        // picked built-in would otherwise change nothing on
                        // screen.
                        self.settings.theme_path = None;
                    }
                    None => self.settings.theme_path = row.stored_path(),
                },
                None => return false,
            },
            Row::Language => match self.languages.get(index) {
                Some((file, _)) => {
                    self.settings.language = if file.is_empty() {
                        None
                    } else {
                        Some(file.clone())
                    };
                }
                None => return false,
            },
            Row::FontFamily => match self.all_faces.get(index) {
                // The alias is the absence of a choice, not a family with that
                // name: writing `Monospace` into the file would ask a second
                // machine for a face it may well not have.
                Some(name) if name == nn_shared::settings::MONOSPACE => {
                    self.settings.font_family = None;
                }
                Some(name) => self.settings.font_family = Some(name.clone()),
                None => return false,
            },
            Row::NewEol | Row::NewEncoding | Row::NewLanguage => {
                nn_shared::prefs::choose(&mut self.settings, row, index);
            }
            _ => return false,
        }
        self.settings != before
    }

    /// The entry under `(x, y)`, as an index into the list's entries.
    pub fn picker_at(&self, x: f32, y: f32) -> Option<usize> {
        let picker = self.picker.as_ref()?;
        let (left, top, width, height) = self.picker_panel()?;
        if x < left || x > left + width || y < top || y > top + height {
            return None;
        }
        let row = ((y - top - PICKER_PADDING) / self.line_height()).floor();
        if row < 0.0 {
            return None;
        }
        let index = picker.first + row as usize;
        if index >= picker.entries.len() || row as usize >= self.picker_rows() {
            return None;
        }
        Some(index)
    }

    /// The theme row's entries: the three built-ins, a rule, the catalogue, a
    /// rule, then the `stylers.xml` files of the themes folder.
    ///
    /// The index an entry carries is an index into `rows`, which is what
    /// `Action::Theme` runs and what the Settings menu was built from, so the
    /// two lists address the same entries.
    fn theme_entries(&self, rows: &[nn_shared::themes::Row]) -> Vec<Entry> {
        let mut entries = Vec::new();
        let mut ruled = false;
        let mut ruled_files = false;
        for (index, row) in rows.iter().enumerate() {
            match row.choice() {
                // The first named palette is where "follow the desktop or not"
                // stops and the list of palettes starts, so that is where the
                // rule goes -- derived rather than hard-coded, so adding a
                // built-in moves it.
                Some(choice) => {
                    if !ruled && crate::themes::palette_of(choice).is_some() {
                        entries.push(Entry::Divider);
                        ruled = true;
                    }
                }
                // The files are a different kind of thing -- the user's, not
                // the catalogue's -- so they get a rule of their own, once.
                None => {
                    if !ruled_files {
                        entries.push(Entry::Divider);
                        ruled_files = true;
                    }
                }
            }
            entries.push(Entry::Choice {
                label: self.tr(row.label()).to_string(),
                index,
            });
        }
        entries
    }

    /// The language row's entries: the language in force, a rule, then the rest
    /// alphabetically.
    ///
    /// The one in force is pinned on top because that is the row's value, and a
    /// list that omits it would look like it had lost the current language. It is
    /// not repeated below the rule, which is why its index is skipped.
    fn language_entries(&self) -> Vec<Entry> {
        let current = self.current_language();
        let mut entries = vec![Entry::Choice {
            label: self.languages[current].1.clone(),
            index: current,
        }];
        // The rule separates the pinned entry from the rest, so a list with no
        // rest is one entry and no rule under it.
        if self.languages.len() > 1 {
            entries.push(Entry::Divider);
        }
        for (index, (_, label)) in self.languages.iter().enumerate() {
            if index == current {
                continue;
            }
            entries.push(Entry::Choice {
                label: label.clone(),
                index,
            });
        }
        entries
    }

    /// The index in `languages` of the language in force.
    fn current_language(&self) -> usize {
        let file = self.settings.language.as_deref().unwrap_or("");
        self.languages
            .iter()
            .position(|(name, _)| name.as_str() == file)
            .unwrap_or(0)
    }

    /// How many list rows fit in `height` pixels.
    fn picker_rows_in(&self, height: f32) -> usize {
        ((height - PICKER_PADDING * 2.0).max(0.0) / self.line_height()).floor() as usize
    }

    /// The panel: `(left, top, width, height, rows)` in window pixels.
    ///
    /// The list is as tall as its contents until the window says otherwise. A
    /// panel capped at a dozen rows made a list of fifty themes look like a list
    /// of twelve, and the scroll that hid the rest was invisible: the only
    /// thing saying there was more was a missing entry you could not name. So
    /// the panel asks for the height it needs, is given it, and drops to a
    /// scroll only when the list is taller than the window it would stand in.
    fn picker_layout(&self) -> Option<Panel> {
        let picker = self.picker.as_ref()?;
        let entries = picker.entries.len();
        // An emptied list is still an answer: the panel keeps the line under the
        // rows so the words typed and a count of nought have somewhere to stand.
        if entries == 0 && picker.filter.is_empty() {
            return None;
        }
        let (left, top) = self.origin();
        let rows_top = top + PADDING + self.line_height() * 2.0;
        // Where the row stands in the list on offer, which is where it is drawn:
        // a list opened on a row the window has paged to belongs under that row,
        // and a search that took the row out leaves no anchor at all rather than
        // one a number of rows out of date.
        let row = self.position_of(picker.row)?;
        let drawn = row.checked_sub(self.first())?;
        let anchor = rows_top + drawn as f32 * self.line_height() + self.line_height();
        let (viewport_width, viewport_height) = self.viewport;
        let wanted = entries as f32 * self.line_height() + PICKER_PADDING * 2.0;
        // Without a window there is nothing to fit into, which is the state a
        // test builds and a headless frame renders: show the list whole.
        let below = if viewport_height > 0.0 {
            (viewport_height - anchor).max(0.0)
        } else {
            wanted
        };
        let above = if viewport_height > 0.0 {
            (anchor - self.line_height()).max(0.0)
        } else {
            0.0
        };
        let (y, mut rows) = if entries == 0 {
            // Nothing to list, and the footer line is the whole of what says so.
            (anchor, 0)
        } else if wanted <= below {
            (anchor, entries)
        } else if wanted <= above {
            (anchor - self.line_height() - wanted, entries)
        } else if below >= above {
            (
                anchor,
                self.picker_rows_in(below).clamp(PICKER_MIN_ROWS, entries),
            )
        } else {
            let rows = self.picker_rows_in(above).clamp(PICKER_MIN_ROWS, entries);
            let height = rows as f32 * self.line_height() + PICKER_PADDING * 2.0;
            ((anchor - self.line_height() - height).max(0.0), rows)
        };
        let mut height = rows as f32 * self.line_height() + PICKER_PADDING * 2.0;
        // A list that does not fit on one side of its row but does fit in the
        // window is still shown whole: the panel slides to wherever it can
        // stand, over the dialog and its title if it has to, rather than hiding
        // entries behind a scroll that says nothing about them. Only a list
        // taller than the window drops to a scroll.
        if rows < entries && viewport_height > 0.0 && wanted <= viewport_height - top.max(0.0) {
            rows = entries;
            height = rows as f32 * self.line_height() + PICKER_PADDING * 2.0;
        }
        let mut y = self.clamp_panel(y.max(0.0), height);
        // A list long enough to cover the dialog's hint carries the keys on its
        // own last line, provided the line still fits in the window. A narrowed
        // list carries that line whatever its length: it is where the letters
        // typed and the count left are shown, and a filter that matched nothing
        // would otherwise be a blank box with no word about why.
        let hint_top = rows_top + self.rows_room() as f32 * self.line_height() + self.line_height();
        let mut footer = !picker.filter.is_empty() || y + height > hint_top;
        if footer {
            if viewport_height <= 0.0 || y + height + self.line_height() <= viewport_height {
                height += self.line_height();
                // Only upwards: the extra line has to stay in the window, and a
                // panel that moves up still covers the hint it was covering.
                y = y.min((viewport_height - height).max(0.0));
            } else if rows > 1 {
                // No room for an extra line, so an entry gives its row up for
                // it: losing the keys to a window edge is how a list becomes a
                // puzzle.
                rows -= 1;
            } else {
                footer = false;
            }
        }
        let widest = picker.widest().max(if footer {
            self.picker_footer().chars().count()
        } else {
            0
        });
        let width = (widest as f32 * self.char_width + PADDING * 2.0)
            .max(PICKER_MIN_WIDTH * crate::renderer::scale_of(self.metrics))
            .min(self.width());
        // Under the value, which is where the eye already is.
        let mut x = left + PADDING + self.value_column() as f32 * self.char_width;
        if viewport_width > 0.0 && x + width > viewport_width {
            x = (viewport_width - width).max(0.0);
        }
        Some(Panel {
            left: x,
            top: y,
            width,
            height,
            rows,
            footer,
        })
    }

    /// The panel's rectangle, `(left, top, width, height)`.
    fn picker_panel(&self) -> Option<(f32, f32, f32, f32)> {
        self.picker_layout()
            .map(|panel| (panel.left, panel.top, panel.width, panel.height))
    }

    /// Keeps a panel inside the window and off the dialog's title.
    ///
    /// A panel that runs off the top edge loses entries to the edge of the
    /// screen, and one that covers the word "Preferences" reads as a broken
    /// panel rather than as a long list. So the title is the floor, unless the
    /// list is too tall to fit under it at all.
    fn clamp_panel(&self, y: f32, height: f32) -> f32 {
        let (_, viewport_height) = self.viewport;
        if viewport_height <= 0.0 {
            return y;
        }
        let top = self.origin().1;
        let title_bottom = top + PADDING + self.line_height();
        let max_y = (viewport_height - height).max(0.0);
        let min_y = if title_bottom + height <= viewport_height {
            title_bottom
        } else {
            top.max(0.0)
        };
        y.clamp(min_y.min(max_y), max_y)
    }

    /// How many entries the open list shows, given the window it is in.
    fn picker_rows(&self) -> usize {
        self.picker_layout().map(|panel| panel.rows).unwrap_or(0)
    }

    /// Names the language the two per-language rows are about.
    ///
    /// Set when the dialog is opened, from the document in front: the rows are a
    /// language's house style, and the language to change is the one being read.
    pub fn set_language(&mut self, language: Option<&str>) {
        self.language = language.map(|name| name.to_string());
    }

    /// Records the window size, so the dialog can centre itself.
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport = (width, height);
    }

    /// Moves the highlight by `delta`, clamping at both ends.
    ///
    /// Clamping rather than wrapping: a settings list has a first and a last
    /// row, and wrapping past them is disorienting when the list is short.
    pub fn move_selection(&mut self, delta: isize) {
        let last = self.visible.len().max(1) as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
        self.scroll_to_selection();
    }

    /// Keeps the highlight inside the box: one line of travel per row walked.
    fn scroll_to_selection(&mut self) {
        let room = self.rows_room();
        if self.selected < self.first_row {
            self.first_row = self.selected;
        } else if self.selected >= self.first_row + room {
            self.first_row = (self.selected + 1).saturating_sub(room);
        }
    }

    /// Turns the page: the view moves by what the box shows, and the highlight
    /// keeps its place on screen rather than on a row.
    ///
    /// The box is shorter than the list in the ordinary case -- eighty-four
    /// settings in a box that shows forty-four -- so walking to the end a row at
    /// a time is the slowest way through it. Scrolling by a boxful is what makes
    /// the keys read as a page: the rows under the eye are replaced by the next
    /// set, and the highlight lands where it stood before, on a different row.
    pub fn page_selection(&mut self, pages: isize) {
        let room = self.rows_room().max(1);
        let before = self.first();
        let offset = self.selected - before;
        // The last scroll that still fills the box: past it the view would show
        // blank lines under a list that has ended.
        let rows = self.visible.len();
        let last = rows.saturating_sub(room);
        let scroll = (before as isize + pages * room as isize).clamp(0, last as isize) as usize;
        if scroll == before {
            // The view is already at that end, so the press means the row the
            // page could not reach: the last setting or the first, which is the
            // one place the highlight goes without the view.
            self.selected = if pages > 0 { rows.saturating_sub(1) } else { 0 };
            return;
        }
        self.first_row = scroll;
        self.selected = (scroll + offset).min(rows.saturating_sub(1));
        // Against the bottom of the list the last page is a half one, and the
        // highlight takes the place the shortened page leaves it.
        if self.selected < self.first_row {
            self.first_row = self.selected;
        }
    }

    /// Highlights `index`, for a click.
    pub fn set_selected(&mut self, index: usize) {
        if index < self.visible.len() {
            self.selected = index;
            self.scroll_to_selection();
        }
    }

    /// The rows the dialog is offering, in the order it draws them. Only the
    /// tests ask: the frame reads the field itself.
    #[cfg(test)]
    pub fn rows_on_offer(&self) -> &[Row] {
        &self.visible
    }

    /// Whether the list offers `row`, with the settings as they stand.
    ///
    /// One predicate rather than a pass of `retain`s, because the list's own
    /// count -- the `n/m` on the hint line -- is the same question asked of
    /// `Row::ALL`, and two copies of a filter are two answers waiting to differ.
    fn is_offered(&self, row: Row) -> bool {
        // The children of `Animations` are the Effects window's, and only its:
        // motion is six shapes and a clock, which is not a switch in a list of a
        // hundred settings, and the list is the shorter for it whatever the
        // search box is spelling. The master itself stays, so a reader can still
        // turn motion on and off from here.
        if row.needs_animations() {
            return false;
        }
        // The children of `Visual Effects` stay in the list while the master is
        // on: the submenu appears when it is switched, rather than sitting there
        // greyed under a switch that changes nothing.
        if !self.settings.visual_effects && row.needs_visual_effects() {
            return false;
        }
        // And the window that gathers every effect of the three masters is on
        // offer while at least one of them is on: with all three off it would
        // be a window of switches that change nothing.
        let any_master = self.settings.animations || self.settings.visual_effects || self.settings.sfx;
        !(row.needs_sfx() && !any_master)
    }

    /// How many rows the list holds with nothing typed in the search box.
    fn offered(&self) -> usize {
        Row::ALL
            .iter()
            .copied()
            .filter(|row| self.is_offered(*row))
            .count()
    }

    /// Which row stands at `index` in `Row::ALL`, or its place in the list on
    /// offer when a search has taken it out.
    fn position_of(&self, row: Row) -> Option<usize> {
        self.visible.iter().position(|held| *held == row)
    }

    /// Narrows the list to the settings whose label holds what is typed.
    ///
    /// Typed at the dialog rather than into a box of its own: the list is what
    /// the reader is looking at, and a setting found by name is found by
    /// watching the list shorten under the letters.
    pub fn search_type(&mut self, text: &str) -> bool {
        if !self.open {
            return false;
        }
        self.search.push_str(text);
        self.refilter_rows();
        true
    }

    /// Takes the last character back out of the search.
    pub fn search_backspace(&mut self) -> bool {
        if self.search.pop().is_none() {
            return false;
        }
        self.refilter_rows();
        true
    }

    /// What has been typed, or `None` while the whole list is on offer.
    pub fn search(&self) -> Option<&str> {
        if self.search.is_empty() {
            None
        } else {
            Some(self.search.as_str())
        }
    }

    /// Shows every setting again. Returns whether there was a search to drop.
    pub fn clear_search(&mut self) -> bool {
        if self.search.is_empty() {
            return false;
        }
        self.search.clear();
        self.refilter_rows();
        true
    }

    /// Rebuilds the list on offer, and puts the highlight back at its top.
    ///
    /// The top rather than a remembered row: the row the reader was on may be
    /// one the letters just took away, and a highlight left on a row that is no
    /// longer there would be a dialog with no lit row at all.
    fn refilter_rows(&mut self) {
        // The words a row is about on top of the word it is called: a reader
        // looking for the Swahili translation types Swahili and not `Language`,
        // and the value in force is `English`, so a search of labels and values
        // alone answered nothing and took the row away. The two long lists are
        // the ones whose value says nothing about what they hold; a short one,
        // like the three line endings, is reached by its row's own name.
        let offers = |row: Row| {
            let mut words =
                nn_shared::prefs::value_of(&self.settings, row, self.languages(), &|english| {
                    self.tr(english).to_string()
                });
            let mut add = |word: &str| {
                words.push(' ');
                words.push_str(word);
            };
            match row {
                Row::Language => {
                    for (_, label) in self.languages() {
                        add(label);
                    }
                }
                Row::FontFamily => {
                    for face in &self.all_faces {
                        add(face);
                    }
                }
                _ => {}
            }
            words
        };
        let mut visible = nn_shared::prefs::rows_matching(
            &self.search,
            |row| self.tr(row.label()).to_string(),
            offers,
        );
        visible.retain(|row| self.is_offered(*row));
        // A letter that changes nothing is not a change of scene: only a list
        // that lost or gained a row has two states to dissolve between.
        let narrowed = visible != self.visible;
        // Read before the list changes, because the box is as tall as its rows
        // and this is the height it is standing at on screen.
        let was = self.height();
        self.visible = visible;
        self.selected = 0;
        self.first_row = 0;
        // Nothing to fade from on the frame the dialog opens -- there is no
        // list drawn yet -- and nothing to fade with when motion is off.
        if narrowed && self.settings.animations && !self.body_shaped.is_empty() {
            self.body_before_shaped = self.body_shaped.clone();
            self.height_from = was;
            self.fade_pending = true;
        }
    }

    /// Whether a dissolve between two lists is still running.
    ///
    /// The frame loop asks this to know whether to draw the next frame: an
    /// animation that stops asking draws its first frame twice and its last
    /// never.
    pub fn fading(&self) -> bool {
        self.fading_out().is_some()
    }

    /// How much of the outgoing list is left, or `None` when there is no
    /// dissolve and so nothing to draw beside the one list there is.
    fn fading_out(&self) -> Option<f32> {
        let since = self.fade_since?;
        if since.elapsed() >= FILTER_FADE {
            return None;
        }
        Some(1.0 - ease(since.elapsed()))
    }

    /// Opens the keystroke window, on its first row.
    pub fn open_sfx(&mut self) {
        if !self.open {
            return;
        }
        self.sfx_open = true;
        self.sfx_selected = 0;
    }

    /// Closes it. Returns whether it was open, so a key can tell whether it had
    /// a window to close.
    pub fn close_sfx(&mut self) -> bool {
        let was = self.sfx_open;
        self.sfx_open = false;
        was
    }

    /// Whether the keystroke window is showing.
    pub fn sfx_showing(&self) -> bool {
        self.sfx_open
    }

    /// The row the window's highlight is on.
    pub fn sfx_selected(&self) -> Row {
        let rows = Row::effects();
        rows[self.sfx_selected.min(rows.len().saturating_sub(1))]
    }

    /// Moves that highlight, clamping at both ends rather than wrapping.
    pub fn sfx_move(&mut self, delta: isize) {
        let last = Row::effects().len() as isize - 1;
        self.sfx_selected = (self.sfx_selected as isize + delta).clamp(0, last.max(0)) as usize;
    }

    /// Steps the highlighted effect by `delta`: a switch turns over, a value
    /// walks. Returns whether the settings changed.
    pub fn sfx_step(&mut self, delta: i32) -> bool {
        let row = self.sfx_selected();
        nn_shared::prefs::adjust_for(
            &mut self.settings,
            row,
            delta,
            &self.languages,
            self.language.as_deref(),
        )
    }

    /// The lines of that window: the title, the rows of the effects list, and
    /// the line of keys, with a blank line between two masters' rows.
    ///
    /// Returned rather than stored, because the list is filtered from `Row::ALL`
    /// on the spot: a second copy of it is a copy that drifts.
    fn sfx_lines(&self) -> Vec<Option<Row>> {
        let mut lines: Vec<Option<Row>> = Vec::new();
        let mut last_master: Option<Row> = None;
        for row in Row::effects() {
            let master = if row.needs_animations() {
                Some(Row::Animations)
            } else if row.needs_visual_effects() {
                Some(Row::VisualEffects)
            } else {
                Some(Row::Sfx)
            };
            if master != last_master {
                if !lines.is_empty() {
                    lines.push(None);
                }
                last_master = master;
            }
            lines.push(Some(row));
        }
        lines
    }

    /// The panel of that window: `(left, top, width, height)` in window pixels.
    ///
    /// Centred like the dialog it stands over, and as tall as its rows.
    fn sfx_panel(&self) -> Option<(f32, f32, f32, f32)> {
        if !self.sfx_open {
            return None;
        }
        let widest = Row::effects()
            .iter()
            .map(|row| self.label(*row).chars().count() + self.value(*row).chars().count() + 4)
            .chain([
                self.tr(SFX_TITLE).chars().count(),
                self.tr(SFX_HINT).chars().count(),
            ])
            .max()
            .unwrap_or(0);
        let floor = 320.0 * crate::renderer::scale_of(self.metrics);
        let width = (widest as f32 * self.char_width + PADDING * 2.0).max(floor);
        let lines = self.sfx_lines().len() as f32 + 4.0;
        let height = PADDING * 2.0 + lines * self.line_height();
        let (viewport_width, viewport_height) = self.viewport;
        let left = ((viewport_width - width) / 2.0).max(0.0);
        let top = ((viewport_height - height) / 2.0).max(0.0);
        Some((left, top, width, height))
    }

    /// Changes the highlighted row's value by `delta`.
    ///
    /// Returns whether anything changed, so the caller can skip a redraw and a
    /// disk write when a value is already at its limit.
    pub fn adjust(&mut self, delta: i32) -> bool {
        // A search that matched nothing has no row to step: without this the
        // value of the row that is no longer on screen would change under a key
        // the reader pressed to open nothing.
        if self.visible.is_empty() {
            return false;
        }
        let row = self.selected();
        let changed = nn_shared::prefs::adjust_for(
            &mut self.settings,
            row,
            delta,
            &self.languages,
            self.language.as_deref(),
        );
        // The master decides whether its children are in the list at all, so
        // the list is rebuilt and the highlight stays on the switch that just
        // moved it -- not on row zero, which is the theme.
        if changed && matches!(row, Row::Animations | Row::VisualEffects | Row::Sfx) {
            self.refilter_rows();
            if let Some(at) = self.visible.iter().position(|held| *held == row) {
                self.selected = at;
                self.scroll_to_selection();
            }
        }
        changed
    }

    /// The value drawn on the right of `row`.
    pub fn value(&self, row: Row) -> String {
        nn_shared::prefs::value_of_for(
            &self.settings,
            row,
            &self.languages,
            self.language.as_deref(),
            &|text| self.tr(text).to_string(),
        )
    }

    /// The width the dialog occupies.
    ///
    /// Measured from the widest line, which is the hint in most languages and a
    /// long row in the others, and never narrower than [`WIDTH`].
    pub fn width(&self) -> f32 {
        let column = self.value_column();
        let widest = Row::ALL
            .iter()
            .map(|row| column + self.value(*row).chars().count())
            .chain([self.title().chars().count(), self.hint().chars().count()])
            .max()
            .unwrap_or(0);
        // The floor is a scale-1 number, so it doubles with the text rather
        // than pinning a dense display to a box measured for a sparse one.
        let floor = WIDTH * crate::renderer::scale_of(self.metrics);
        (widest as f32 * self.char_width + PADDING * 2.0).max(floor)
    }

    /// The height the dialog occupies.
    ///
    /// Title, a gap, the rows, a gap, and the hint, plus the padding above and
    /// below -- and never taller than the window it stands in. The list is one
    /// line per setting and it has grown past what a 1080p screen has, so a box
    /// that ignored the window would draw its last rows past the bottom edge,
    /// where no key reaches them.
    pub fn height(&self) -> f32 {
        // Between two lists the box is on its way from one height to the other,
        // at the same clock as the text: the rows and the box around them move
        // as one thing rather than the text dissolving inside a box that jumped.
        let settled = self.settled_height();
        match self.fading_out() {
            Some(left_of_it) => {
                let travelled = 1.0 - left_of_it;
                self.height_from + (settled - self.height_from) * travelled
            }
            None => settled,
        }
    }

    /// The height the dialog takes once it is not moving.
    fn settled_height(&self) -> f32 {
        // Four lines are the frame, not rows: the title and the gap under it,
        // then the gap and the hint under the rows. A search that leaves one
        // row leaves a box one row tall, rather than eighty-three lines of
        // nothing under it.
        let lines = self.visible.len().max(1) as f32 + 4.0;
        let boxed = PADDING * 2.0 + lines * self.line_height();
        let (_, viewport) = self.viewport;
        if viewport > 0.0 {
            boxed.min(viewport)
        } else {
            // No window to fit into: the state a test builds and a headless
            // frame renders. Show the list whole.
            boxed
        }
    }

    /// How many rows fit in the box, between the title and the hint.
    ///
    /// Four lines are not rows: the title and the gap under it, then the gap
    /// and the hint under the rows. Everything else is one setting per line.
    fn rows_room(&self) -> usize {
        let lines = ((self.height() - PADDING * 2.0) / self.line_height()).floor();
        let room = (lines - 4.0).max(1.0) as usize;
        // A search that leaves three rows is a box three rows of rows high, and
        // the rest of the space goes back to the window behind it.
        room.min(self.visible.len().max(1))
    }

    /// The first row drawn, chosen so the highlighted one is always in the box.
    ///
    /// The terminal's dialog pages its list the same way and for the same
    /// reason: a window shorter than the list is the ordinary case, and a
    /// highlight walked onto a row nobody can see is a dialog that looks stuck.
    fn first(&self) -> usize {
        let room = self.rows_room();
        // The guards are what keeps a stored scroll honest: the highlight is
        // always drawn, so a view that lost it is a dialog with no cursor on
        // it, whatever number the scroll holds.
        self.first_row
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(room))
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
        let rows_top = top + PADDING + self.line_height() * 2.0;
        if y < rows_top {
            return None;
        }
        // Only the rows that were drawn answer: the blank line and the hint
        // under them are inside the box and are not settings.
        let row = ((y - rows_top) / self.line_height()) as usize;
        if row >= self.rows_room() {
            return None;
        }
        let at = self.first() + row;
        if at >= self.visible.len() {
            return None;
        }
        Some(at)
    }

    /// The line under the rows: the keys, or the search that narrowed them.
    ///
    /// Same line and the same width as the hint it replaces, because the box is
    /// sized from that line: a search that widened it would move every row while
    /// the reader was typing. What is shown is the tail of the search, which is
    /// the part just typed, and the count of rows left.
    fn hint_line(&self) -> String {
        let width = self.hint().chars().count();
        if self.search.is_empty() {
            return self.hint();
        }
        let count = format!("  {}/{}", self.visible.len(), self.offered());
        let budget = width.saturating_sub(count.chars().count());
        let letters: Vec<char> = self.search.chars().collect();
        let shown: String = letters[letters.len().saturating_sub(budget)..]
            .iter()
            .collect();
        let mut line = format!("{shown}{count}");
        let used = line.chars().count();
        if used < width {
            line.push_str(&" ".repeat(width - used));
        }
        line
    }

    /// Shapes the title and the body if they changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem) {
        if !self.open {
            return;
        }
        // Once, on the first frame the dialog is up: scanning the database is
        // cheap but not free, and a machine's fonts do not change under a dialog
        // that is open. A list of one means it has not been read yet.
        if self.all_faces.len() == 1 {
            // The alias first, then the monospaced faces, then everything else:
            // the faces a document's grid holds come before the ones it does
            // not, and a reader who wants a particular name has the whole list.
            // Read once, because a machine's fonts do not change under a dialog
            // that is open -- and a list of one means it has not been read.
            self.all_faces = crate::fonts::monospaced(font_system);
            for face in crate::fonts::installed(font_system) {
                if self.all_faces.iter().any(|known| known == &face) {
                    continue;
                }
                // Every face, kept apart from nothing: a machine's Thai or
                // Hebrew face has no Latin of its own, and the shaper draws its
                // Latin from the fallback, so a list built by asking `is this a
                // face of letters` would offer neither -- which is the reader
                // who most needs the row. What a face draws is what the font
                // says; the short list is the one that filters, and it filters
                // on being monospaced.
                self.all_faces.push(face);
            }
        }
        // The list a letter took away is shaped here, because this is the first
        // place with a font system in hand, and here is where its clock starts.
        if self.fade_pending {
            self.fade_pending = false;
            let text = std::mem::take(&mut self.body_before_shaped);
            self.body_before.set_text(
                &text,
                &Attrs::new().family(self.family),
                shaping_for(&text),
                None,
            );
            self.body_before.shape_until_scroll(font_system, false);
            self.body_before_shaped = text;
            self.fade_since = Some(std::time::Instant::now());
        } else if self
            .fade_since
            .is_some_and(|since| since.elapsed() >= FILTER_FADE)
        {
            // Over. The copy goes, so a window that is not animating holds one
            // list and draws in the ink it always did.
            self.fade_since = None;
            self.body_before_shaped.clear();
        }
        // The window can change while the list is open, so the scroll is
        // re-clamped against the rows that actually fit before anything is
        // drawn from it.
        let rows = self.picker_rows();
        if let Some(picker) = &mut self.picker {
            picker.scroll_into_view(rows);
        }

        let rows_top = self.origin().1 + PADDING + self.line_height() * 2.0;
        let title_top = self.origin().1 + PADDING;
        let covered = self
            .picker_panel()
            .map(|(_, top, _, height)| (top, top + height));
        // The title is drawn from its own buffer, so a list flipped above its
        // row covers it and the same blanking applies.
        let title_hidden = covered.is_some_and(|(panel_top, panel_bottom)| {
            panel_top < title_top + self.line_height() && panel_bottom > title_top
        });
        let title = if title_hidden {
            " ".repeat(self.title().len())
        } else {
            self.title().to_string()
        };
        if self.title_shaped != title {
            self.title.set_text(
                &title,
                &Attrs::new().family(self.family),
                shaping_for(&title),
                None,
            );
            self.title.shape_until_scroll(font_system, false);
            self.title_shaped = title;
        }

        let mut text = String::new();
        let first = self.first();
        let room = self.rows_room();
        // Where an open list covers a row's value, the value is not drawn.
        // Glyph passes here run after every rectangle, so a panel background
        // cannot hide text queued beside it -- blanking the covered cells is what
        // stops the values showing through the list.
        for (index, row) in self.visible.iter().enumerate().skip(first).take(room) {
            if index > first {
                text.push('\n');
            }
            let label = self.label(*row);
            text.push_str(label);
            let column = self.value_column();
            for _ in label.chars().count()..column {
                text.push(' ');
            }
            let value = self.value(*row);
            let hidden = covered.is_some_and(|(panel_top, panel_bottom)| {
                let row_top = rows_top + (index - first) as f32 * self.line_height();
                let row_bottom = row_top + self.line_height();
                panel_top < row_bottom && panel_bottom > row_top
            });
            if hidden {
                text.push_str(&" ".repeat(value.chars().count()));
            } else {
                text.push_str(&value);
            }
        }
        // A blank line, then the hint, so the keys are always on screen. The
        // hint is blanked like a covered value when the list reaches it: the
        // last rows sit right above the hint, so a list opened on one of them
        // hangs past the bottom of the dialog and over the keys.
        text.push_str("\n\n");
        let hint_top = rows_top + room as f32 * self.line_height() + self.line_height();
        let hint_hidden = covered.is_some_and(|(panel_top, panel_bottom)| {
            panel_top < hint_top + self.line_height() && panel_bottom > hint_top
        });
        if hint_hidden {
            text.push_str(&" ".repeat(self.hint().chars().count()));
        } else {
            text.push_str(&self.hint_line());
        }
        if text != self.body_shaped {
            self.body.set_text(
                &text,
                &Attrs::new().family(self.family),
                shaping_for(&text),
                None,
            );
            self.body.shape_until_scroll(font_system, false);
            self.body_shaped = text;
        }

        // Always: scrolling the list changes its text without changing the
        // dialog's, so the early return above cannot be allowed to skip it.
        self.prepare_picker(font_system);
        self.prepare_sfx(font_system);
    }

    /// The line under the list: the keys, and what has been typed when
    /// something has.
    ///
    /// The filter is drawn on this line rather than above the list because it
    /// is the one line that can be read whatever is scrolled behind it, and it
    /// counts the entries left: a letter that matched nothing has to say so
    /// rather than show an empty panel. The count is written as `2/94`, so the
    /// line needs no words of its own in any language.
    fn picker_footer(&self) -> String {
        let Some(picker) = &self.picker else {
            return String::new();
        };
        if picker.filter.is_empty() {
            return self.tr(PICKER_FOOTER).to_string();
        }
        let left = picker
            .entries
            .iter()
            .filter(|entry| matches!(entry, Entry::Choice { .. }))
            .count();
        let all = picker
            .all
            .iter()
            .filter(|entry| matches!(entry, Entry::Choice { .. }))
            .count();
        format!("{}  {}/{}  Enter  Esc", picker.filter, left, all)
    }

    /// Shapes the open list, one entry per line.
    ///
    /// A divider is an empty line: the line keeps the rows below it at the
    /// slots the hit test expects, and the rule itself is a quad.
    fn prepare_picker(&mut self, font_system: &mut FontSystem) {
        let Some(picker) = &self.picker else {
            return;
        };
        let capacity = self.picker_rows();
        let mut text = String::new();
        for (row, entry) in picker
            .entries
            .iter()
            .enumerate()
            .skip(picker.first)
            .take(capacity)
        {
            if row > picker.first {
                text.push('\n');
            }
            if let Entry::Choice { label, .. } = entry {
                text.push_str(label);
            }
        }
        if self.picker_layout().is_some_and(|panel| panel.footer) {
            // A list that was narrowed to nothing has no rows to sit under, and
            // the line still starts at the top of the panel.
            if !text.is_empty() {
                text.push('\n');
            }
            let footer = self.picker_footer();
            text.push_str(&footer);
        }
        if text == self.picker_shaped {
            return;
        }
        self.picker_body.set_text(
            &text,
            &Attrs::new().family(self.family),
            shaping_for(&text),
            None,
        );
        self.picker_body.shape_until_scroll(font_system, false);
        self.picker_shaped = text;
    }

    /// Shapes the effects window: its title, one line per effect and its line
    /// of keys.
    fn prepare_sfx(&mut self, font_system: &mut FontSystem) {
        if !self.sfx_open {
            return;
        }
        let lines = self.sfx_lines();
        let mut text = String::new();
        text.push_str(self.tr(SFX_TITLE));
        text.push_str("\n\n");
        // One column for the labels, so the values line up.
        let column = Row::effects()
            .iter()
            .map(|row| self.label(*row).chars().count())
            .max()
            .unwrap_or(0)
            + 2;
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            let Some(row) = line else {
                continue;
            };
            let label = self.label(*row);
            text.push_str(&label);
            for _ in label.chars().count()..column {
                text.push(' ');
            }
            text.push_str(&self.value(*row));
        }
        text.push_str("\n\n");
        text.push_str(self.tr(SFX_HINT));
        if text == self.sfx_shaped {
            return;
        }
        self.sfx_body.set_text(
            &text,
            &Attrs::new().family(self.family),
            shaping_for(&text),
            None,
        );
        self.sfx_body.shape_until_scroll(font_system, false);
        self.sfx_shaped = text;
    }

    /// Queues the frame, the title, the selected row, and the hint.
    ///
    /// `above` is the batch drawn over the dialog's own words, for the two
    /// windows this one opens over itself: the list behind a row, and the
    /// effects window.
    pub fn push_quads(
        &self,
        quads: &mut QuadRenderer,
        above: &mut QuadRenderer,
        theme: &Theme,
        shadow: bool,
    ) {
        if !self.open {
            return;
        }
        let (left, top) = self.origin();
        let width = self.width();
        let height = self.height();

        // Under the panel, so only the margin outside it is seen: the shadow of
        // a dialog is a rim of darkness, not a wash over its own rows.
        if shadow {
            quads.push_shadow([left, top, width, height], SHADOW_SPREAD, SHADOW_STRENGTH);
        }
        quads.push(left, top, width, height, theme.menu_background.to_linear());
        let border = theme.menu_border.to_linear();
        quads.push(left, top, width, 1.0, border);
        quads.push(left, top + height - 1.0, width, 1.0, border);
        quads.push(left, top, 1.0, height, border);
        quads.push(left + width - 1.0, top, 1.0, height, border);

        // The title sits above the rows, the hint below them. The band is the
        // lit row's, so a search that matched nothing draws no band: an empty
        // strip under the title reads as a row with no name on it.
        let rows_top = top + PADDING + self.line_height() * 2.0;
        if !self.visible.is_empty() {
            quads.push(
                left + 1.0,
                rows_top + (self.selected - self.first()) as f32 * self.line_height(),
                width - 2.0,
                self.line_height(),
                theme.menu_hover.to_linear(),
            );
        }

        self.push_picker_quads(above, theme);
        self.push_sfx_quads(above, theme, shadow);
    }

    /// Queues the effects window: its panel over the dialog's, and the band
    /// under the row the highlight is on.
    fn push_sfx_quads(&self, quads: &mut QuadRenderer, theme: &Theme, shadow: bool) {
        let Some((left, top, width, height)) = self.sfx_panel() else {
            return;
        };
        if shadow {
            quads.push_shadow([left, top, width, height], SHADOW_SPREAD, SHADOW_STRENGTH);
        }
        let border = theme.menu_border.to_linear();
        quads.push(left, top, width, height, theme.menu_background.to_linear());
        quads.push(left, top, width, 1.0, border);
        quads.push(left, top + height - 1.0, width, 1.0, border);
        quads.push(left, top, 1.0, height, border);
        quads.push(left + width - 1.0, top, 1.0, height, border);
        // Two lines of title and gap above the rows, as everywhere else, and
        // the band on the line holding the selected row rather than on the
        // n-th line, since the groups are separated by blank ones.
        let rows_top = top + PADDING + self.line_height() * 2.0;
        let selected = self.sfx_selected();
        let line = self
            .sfx_lines()
            .iter()
            .position(|line| *line == Some(selected))
            .unwrap_or(0);
        quads.push(
            left + 1.0,
            rows_top + line as f32 * self.line_height(),
            width - 2.0,
            self.line_height(),
            theme.menu_hover.to_linear(),
        );
    }

    /// Queues the open list: its panel, its rule, and the highlighted row.
    fn push_picker_quads(&self, quads: &mut QuadRenderer, theme: &Theme) {
        let (Some(picker), Some((left, top, width, height))) =
            (self.picker.as_ref(), self.picker_panel())
        else {
            return;
        };
        let border = theme.menu_border.to_linear();
        quads.push(left, top, width, height, theme.menu_background.to_linear());
        quads.push(left, top, width, 1.0, border);
        quads.push(left, top + height - 1.0, width, 1.0, border);
        quads.push(left, top, 1.0, height, border);
        quads.push(left + width - 1.0, top, 1.0, height, border);

        let capacity = self.picker_rows();
        for (row, entry) in picker
            .entries
            .iter()
            .enumerate()
            .skip(picker.first)
            .take(capacity)
        {
            let y = top + PICKER_PADDING + (row - picker.first) as f32 * self.line_height();
            match entry {
                Entry::Divider => {
                    // Halfway down the line the divider owns, so it reads as a
                    // rule between two rows rather than as an underline.
                    quads.push(
                        left + 1.0,
                        y + self.line_height() / 2.0,
                        width - 2.0,
                        1.0,
                        border,
                    );
                }
                Entry::Choice { .. } if row == picker.selected => {
                    quads.push(
                        left + 1.0,
                        y,
                        width - 2.0,
                        self.line_height(),
                        theme.menu_hover.to_linear(),
                    );
                }
                Entry::Choice { .. } => {}
            }
        }
        // A rule over the keys, so they read as the panel's footer rather than
        // as an entry that cannot be chosen. With no entry drawn above it there
        // is nothing to rule off, and the line would cut through the keys.
        if self.picker_layout().is_some_and(|panel| panel.footer && panel.rows > 0) {
            quads.push(
                left + 1.0,
                top + PICKER_PADDING + capacity as f32 * self.line_height(),
                width - 2.0,
                1.0,
                border,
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
        let mut areas = vec![TextArea {
            buffer: &self.title,
            left: left + PADDING,
            top: top + PADDING,
            scale: 1.0,
            bounds,
            default_color: theme.bar_label.to_cosmic(),
            custom_glyphs: &[],
        }];
        // The rows, and during a dissolve the rows they are replacing: the
        // frame that was drawn last fades out while the narrowed one fades in,
        // which is the difference between a list being filtered and a list being
        // redrawn. Both go through `default_color`, so the fade is one number per
        // area rather than a second shaped copy per row.
        let body_top = top + PADDING + self.line_height() * 2.0;
        let ink = theme.foreground.to_cosmic();
        let at = |alpha: f32| {
            cosmic_text::Color::rgba(
                ink.r(),
                ink.g(),
                ink.b(),
                (f32::from(ink.a()) * alpha).round() as u8,
            )
        };
        let outgoing = self.fading_out();
        if let Some(left_of_it) = outgoing {
            areas.push(TextArea {
                buffer: &self.body_before,
                left: left + PADDING,
                top: body_top,
                scale: 1.0,
                bounds,
                default_color: at(left_of_it),
                custom_glyphs: &[],
            });
        }
        areas.push(TextArea {
            buffer: &self.body,
            left: left + PADDING,
            top: body_top,
            scale: 1.0,
            bounds,
            default_color: at(outgoing.map_or(1.0, |left_of_it| 1.0 - left_of_it)),
            custom_glyphs: &[],
        });
        areas
    }

    /// The areas of the two windows this dialog opens over itself.
    ///
    /// Drawn in a pass of their own, after the dialog's rows: their panels are
    /// in the batch above those rows, and a window's words have to be above its
    /// own panel, which is the one order the two batches that draw a dialog
    /// cannot give it.
    pub fn above_text_areas<'a>(&'a self, theme: &Theme) -> Vec<TextArea<'a>> {
        if !self.open {
            return Vec::new();
        }
        let mut areas: Vec<TextArea<'a>> = Vec::new();
        if let Some((panel_left, panel_top, panel_width, panel_height)) = self.picker_panel() {
            areas.push(TextArea {
                buffer: &self.picker_body,
                left: panel_left + PADDING,
                top: panel_top + PICKER_PADDING,
                scale: 1.0,
                // Clipped to the panel, so a long list cannot draw over the
                // dialog that owns it.
                bounds: TextBounds {
                    left: panel_left as i32,
                    top: panel_top as i32,
                    right: (panel_left + panel_width) as i32,
                    bottom: (panel_top + panel_height) as i32,
                },
                default_color: theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            });
        }
        if let Some((panel_left, panel_top, panel_width, panel_height)) = self.sfx_panel() {
            areas.push(TextArea {
                buffer: &self.sfx_body,
                left: panel_left + PADDING,
                top: panel_top + PADDING,
                scale: 1.0,
                // Clipped to its own panel: a switch that hung outside it would
                // be a switch drawn over the panel that owns it.
                bounds: TextBounds {
                    left: panel_left as i32,
                    top: panel_top as i32,
                    right: (panel_left + panel_width) as i32,
                    bottom: (panel_top + panel_height) as i32,
                },
                default_color: theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            });
        }
        areas
    }

    /// Every label this dialog can draw, for the coverage test.
    ///
    /// Derived from the rows and from the settings enums rather than written out
    /// twice: a new row or a new value is a label the test asks every language
    /// for, without anyone remembering to add it here.
    pub fn labels() -> Vec<&'static str> {
        let mut labels: Vec<&'static str> = Row::ALL.iter().map(|row| row.label()).collect();
        labels.extend([
            "Preferences",
            "On",
            "Off",
            "Never",
            "Follow the display",
            "Edit...",
            PICKER_FOOTER,
            HINT,
            SFX_TITLE,
        ]);
        labels.extend(FileDialog::ALL.iter().map(|mode| mode.label()));
        labels.extend(
            nn_core::backup::BackupMode::ALL
                .iter()
                .map(|mode| mode.label()),
        );
        labels.extend(ThemeChoice::ALL.iter().map(|choice| choice.label()));
        // The Dark Mode row's eight tones. The row's own label comes from the row
        // list above; these are the words its value cycles through.
        labels.extend(nn_shared::tone::Tone::ALL.iter().map(|tone| tone.label()));
        labels
    }

    /// The title, drawn separately so it can use the label colour.
    pub fn title(&self) -> String {
        self.tr(TITLE).to_string()
    }

    /// The hint line under the rows.
    ///
    /// Short enough to fit in `WIDTH`: the row values and the title are far
    /// narrower, and a hint that runs past the frame is drawn clipped mid-word.
    pub fn hint(&self) -> String {
        self.tr(HINT).to_string()
    }

    /// The character width the dialog was built with.
    pub fn char_width(&self) -> f32 {
        self.char_width
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::Action;
    // The two bounds these tests read directly; the rest are the shared
    // function's business now.
    use crate::settings::{MAX_FONT_SIZE, MIN_TAB_WIDTH};

    fn dialog() -> Preferences {
        Preferences::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    /// Opens the dialog with all three masters on, which is the only list that
    /// offers every row: the children of each are hidden while it is off, so a
    /// count of `ROWS` is the count of the whole list, not of the default one.
    fn open_full(prefs: &mut Preferences) {
        prefs.open(&Settings {
            animations: true,
            visual_effects: true,
            sfx: true,
            ..Settings::default()
        });
    }

    /// The row's place in the dialog, so a test names the row it means instead
    /// of counting where it sits: a row added above another moves every index
    /// below it, and a test that counted would fail for the wrong reason.
    fn row_of(row: Row) -> usize {
        Row::ALL.iter().position(|held| *held == row).expect("a row")
    }

    #[test]
    fn a_new_dialog_is_closed() {
        assert!(!dialog().is_open());
    }

    #[test]
    fn opening_copies_the_settings() {
        let mut prefs = dialog();
        let settings = Settings {
            theme: crate::settings::ThemeChoice::Light,
            font_size: 20.0,
            ..Settings::default()
        };
        prefs.open(&settings);
        assert!(prefs.is_open());
        assert_eq!(prefs.settings(), &settings);
    }

    #[test]
    fn the_opacity_row_waits_for_the_visual_effects_switch() {
        // A child of a master switch that is off is not offered, and its value
        // stays in the file: the rule the animations rows already follow. The
        // switch itself stays in the list, or there would be no way back.
        let mut prefs = dialog();
        prefs.open(&Settings::default());
        assert!(!prefs.rows_on_offer().contains(&Row::WindowOpacity));
        assert!(prefs.rows_on_offer().contains(&Row::VisualEffects));
        // The animations master is off in the defaults too, so the count is
        // not `ROWS`: it grows by the rows under this switch when it is turned
        // on, which is the opacity, shadow, backdrop, grain, glow, scanline,
        // chrome opacity, glass and motion blur rows, and by the row that opens
        // the effects window, which no master was offering until now.
        let short = prefs.rows_on_offer().len();
        let at = prefs
            .rows_on_offer()
            .iter()
            .position(|row| *row == Row::VisualEffects)
            .expect("the switch");
        prefs.set_selected(at);
        assert!(prefs.adjust(1));
        assert!(prefs.settings().visual_effects);
        assert_eq!(prefs.rows_on_offer().len(), short + 10);
        assert!(prefs.rows_on_offer().contains(&Row::SfxOptions));
        assert!(prefs.rows_on_offer().contains(&Row::WindowOpacity));
    }

    #[test]
    fn typing_narrows_the_settings_to_the_name_it_spells() {
        // Eighty-four rows is a list to search: three letters find `Font Size`
        // without knowing that it is the third row, and the whole name finds it
        // and nothing else.
        let mut prefs = dialog();
        open_full(&mut prefs);
        assert_eq!(prefs.search(), None);
        // Eleven rows short of `ROWS`: the motion ones are the window's.
        let rows = prefs.rows_on_offer().len();
        assert_eq!(rows, ROWS - 11);

        assert!(prefs.search_type("font"));
        assert_eq!(
            prefs.rows_on_offer(),
            &[Row::FontSize, Row::FontFamily, Row::UiFontSize],
            "the three font rows, in the order the list holds them"
        );
        assert_eq!(prefs.selected(), Row::FontSize);
        assert_eq!(prefs.search(), Some("font"));

        // A name with a space in it needs the space, which is why the dialog
        // stops treating Space as Enter once a letter has been typed.
        prefs.search_type(" size");
        // Two say `font size`, and the window's is one of them: the search is
        // a substring of the label, not a word.
        assert_eq!(
            prefs.rows_on_offer(),
            &[Row::FontSize, Row::UiFontSize]
        );
        // Letters taken back put rows back: `fo` is in `From API File` too.
        for _ in 0..7 {
            assert!(prefs.search_backspace());
        }
        assert_eq!(prefs.search(), Some("fo"));
        assert!(prefs.rows_on_offer().len() > 1, "`fo` is not one row");
        assert!(prefs.clear_search());
        assert_eq!(prefs.rows_on_offer().len(), rows);
        assert!(!prefs.clear_search(), "nothing left to drop");
    }

    #[test]
    fn a_letter_dissolves_the_list_it_narrowed() {
        // The list is drawn before a letter can take rows out of it, and it is
        // that drawn frame the dissolve fades out. `prepare` is where the copy is
        // shaped and the clock started -- the first place with a font system --
        // so what is decided here is whether there are two states to show.
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.body_shaped = "Theme  Dark\nFont Size  15".to_string();

        assert!(!prefs.fading(), "nothing to fade before a letter");
        assert!(prefs.search_type("gra"));
        assert_eq!(prefs.rows_on_offer(), &[Row::Grain]);
        assert!(prefs.fade_pending, "a narrowed list has a frame to fade from");
        assert_eq!(prefs.body_before_shaped, "Theme  Dark\nFont Size  15");

        // A letter that leaves exactly the rows already on offer is not a change
        // of scene: there is no second list to dissolve into, and fading one into
        // itself would read as a flicker.
        prefs.fade_pending = false;
        prefs.body_shaped = "Grain  on".to_string();
        assert!(prefs.search_type("in"));
        assert_eq!(prefs.rows_on_offer(), &[Row::Grain]);
        assert!(!prefs.fade_pending);
        assert_eq!(
            prefs.body_before_shaped, "Theme  Dark\nFont Size  15",
            "no new copy is taken when there is nothing to dissolve"
        );
    }

    #[test]
    fn a_list_with_motion_off_is_cut_rather_than_dissolved() {
        let mut prefs = dialog();
        prefs.open(&Settings {
            animations: false,
            visual_effects: true,
            ..Settings::default()
        });
        prefs.body_shaped = "rows".to_string();
        assert!(prefs.search_type("gra"));
        assert_eq!(prefs.rows_on_offer(), &[Row::Grain]);
        assert!(!prefs.fade_pending, "no animation, no dissolve");
    }

    #[test]
    fn the_dissolve_runs_from_the_old_list_to_the_new() {
        // The share of the way from the old list to the new one: nought at the
        // start, one at the end, and past halfway at half time, because the
        // letters have already been typed and the ease is out of the old frame.
        assert_eq!(ease(std::time::Duration::ZERO), 0.0);
        let half = ease(FILTER_FADE / 2);
        assert!(half > 0.5 && half < 1.0, "{half}");
        assert_eq!(ease(FILTER_FADE), 1.0);
        assert_eq!(ease(FILTER_FADE * 2), 1.0, "a clock that overran lands");

        // A dissolve in hand is drawn as two states; one that ran out is drawn
        // as the one list, at full ink, and a closed dialog draws neither.
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.fade_since = Some(std::time::Instant::now());
        assert!(prefs.fading());
        assert!(prefs.fading_out().is_some_and(|left| left > 0.9));
        prefs.fade_since = Some(std::time::Instant::now() - FILTER_FADE);
        assert!(!prefs.fading());
        assert_eq!(prefs.fading_out(), None);
    }

    #[test]
    fn the_3d_rows_are_the_windows_and_not_the_lists() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        // The page turn and the tilt are effects, so the window lists them.
        let effects = Row::effects();
        assert!(effects.contains(&Row::PageTurn));
        assert!(effects.contains(&Row::TiltedPanels));
        // And the list of a hundred does not, not even when the search box is
        // spelling their name: they are the window's rows.
        assert!(!prefs.rows_on_offer().contains(&Row::PageTurn));
        assert!(!prefs.rows_on_offer().contains(&Row::TiltedPanels));
        assert!(prefs.search_type("page turn"));
        assert!(!prefs.rows_on_offer().contains(&Row::PageTurn));
        prefs.clear_search();
        // Still switchable there: the band walks to the row and the key turns it.
        prefs.open_sfx();
        let at = effects
            .iter()
            .position(|row| *row == Row::PageTurn)
            .expect("the row");
        prefs.sfx_move(at as isize);
        assert_eq!(prefs.sfx_selected(), Row::PageTurn);
        let before = prefs.settings().page_turn;
        assert!(prefs.sfx_step(1));
        assert_ne!(prefs.settings().page_turn, before);
    }

    #[test]
    fn the_masters_offer_the_window_and_only_while_one_of_them_is_on() {
        // The three effects are the window's rows, not the list's: the list has
        // one row for each master and one that opens the window, and none of
        // them is a switch for a ripple.
        let mut prefs = dialog();
        prefs.open(&Settings::default());
        assert!(prefs.rows_on_offer().contains(&Row::Sfx));
        assert!(!prefs.rows_on_offer().contains(&Row::SfxOptions));
        assert!(!prefs.rows_on_offer().contains(&Row::SfxRipple));
        // Any one master on is enough to offer it: the window lists all three
        // groups, so it has something to say as soon as one of them is on.
        let mut prefs = dialog();
        prefs.open(&Settings {
            animations: true,
            ..Settings::default()
        });
        assert!(prefs.rows_on_offer().contains(&Row::SfxOptions));
        let mut prefs = dialog();
        prefs.open(&Settings::default());
        let at = prefs
            .rows_on_offer()
            .iter()
            .position(|row| *row == Row::Sfx)
            .expect("the switch");
        prefs.set_selected(at);
        assert!(prefs.adjust(1));
        assert!(prefs.settings().sfx);
        assert!(prefs.rows_on_offer().contains(&Row::SfxOptions));
        assert!(prefs.open_picker() == false, "the window is not a picker");
        prefs.open_sfx();
        assert!(prefs.sfx_showing());
        // Escape's counterpart: the window closes and the dialog stays.
        assert!(prefs.close_sfx());
        assert!(!prefs.sfx_showing());
        assert!(prefs.is_open());
    }

    #[test]
    fn the_window_lists_every_effect_and_turns_the_one_it_is_on() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.open_sfx();
        // Every row a master switches on, the keystroke three included.
        let rows = Row::effects();
        assert!(rows.contains(&Row::Crt));
        assert!(rows.contains(&Row::SmoothScrolling));
        assert!(rows.contains(&Row::SfxWick));
        assert!(!rows.contains(&Row::Wrap), "a plain setting is not an effect");
        assert!(!rows.contains(&Row::Sfx), "the master is not one of its rows");
        // It opens on the first and stops at both ends rather than wrapping.
        assert_eq!(prefs.sfx_selected(), rows[0]);
        prefs.sfx_move(-1);
        assert_eq!(prefs.sfx_selected(), rows[0]);
        prefs.sfx_move(999);
        assert_eq!(prefs.sfx_selected(), rows[rows.len() - 1]);
        // A switch turns over, and only the one under the highlight.
        let crt = rows.iter().position(|row| *row == Row::Crt).expect("CRT");
        prefs.sfx_move(crt as isize - (rows.len() as isize - 1));
        assert_eq!(prefs.sfx_selected(), Row::Crt);
        let before = prefs.settings().crt;
        assert!(prefs.sfx_step(1));
        assert_ne!(prefs.settings().crt, before);
        // Closing the dialog takes the window with it.
        prefs.close_sfx();
        prefs.open_sfx();
        assert!(prefs.sfx_showing());
        prefs.close();
        assert!(!prefs.sfx_showing());
    }

    #[test]
    fn the_search_finds_a_language_by_the_name_it_offers() {
        // `swa` used to answer nothing and take the Language row away: the row
        // is called `Language` and the value in force is `English`, so neither
        // word holds the translation the reader is looking for.
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 3000.0);
        prefs.set_languages(&crate::i18n::Catalog::languages(&[
            nn_shared::i18n::source_localization(),
        ]));
        open_full(&mut prefs);
        assert!(prefs.search_type("swahili"));
        assert_eq!(prefs.rows_on_offer(), vec![Row::Language]);
        // The other way round: the face a row would let you pick is a word it
        // answers to, and so is a value that is not a list at all.
        prefs.all_faces = vec![
            nn_shared::settings::MONOSPACE.to_string(),
            "DejaVu Sans Mono".to_string(),
        ];
        assert!(prefs.clear_search());
        assert!(prefs.search_type("dejavu"));
        assert_eq!(prefs.rows_on_offer(), vec![Row::FontFamily]);
        // A short list is reached by its row's own name rather than by every
        // word in it: `gra` still means the grain switch, not the document
        // languages whose list holds GraphQL.
        assert!(prefs.clear_search());
        assert!(prefs.search_type("gra"));
        assert_eq!(prefs.rows_on_offer(), vec![Row::Grain]);
        assert!(prefs.clear_search());
        assert!(prefs.search_type("zzz"));
        assert!(prefs.rows_on_offer().is_empty());
    }

    #[test]
    fn a_search_that_matched_nothing_has_no_row_to_step() {
        // The highlight is nowhere, so the keys that act on a row must act on
        // nothing: stepping here would change the value of a row the reader
        // cannot see, behind the box that says nothing matched.
        let mut prefs = dialog();
        open_full(&mut prefs);
        let theme = prefs.settings().theme;
        prefs.search_type("zzz");
        assert!(prefs.rows_on_offer().is_empty());
        assert!(!prefs.open_picker());
        assert!(!prefs.adjust(1));
        assert_eq!(prefs.settings().theme, theme);
    }

    #[test]
    fn the_search_is_written_on_the_line_the_keys_were_on() {
        // Same line, same width: the box is sized from the hint, so a search
        // that widened it would move every row while the reader was typing.
        let mut prefs = dialog();
        open_full(&mut prefs);
        let keys = prefs.hint_line();
        assert_eq!(keys, prefs.hint());
        assert_eq!(keys.chars().count(), prefs.hint().chars().count());

        prefs.search_type("font");
        let line = prefs.hint_line();
        let all = prefs.offered();
        // Three rows spell `font`: the document's size and face, and the
        // window's size.
        assert_eq!(line.trim_end(), format!("font  3/{all}"));
        assert_eq!(line.chars().count(), prefs.hint().chars().count());

        // Nothing matched still says so, and the box keeps its line.
        prefs.search_type("zz");
        assert_eq!(prefs.hint_line().trim_end(), format!("fontzz  0/{all}"));
        assert!(prefs.rows_on_offer().is_empty());
        assert_eq!(prefs.rows_room(), 1, "an empty list still takes a line");
    }

    #[test]
    fn the_first_row_is_the_theme() {
        assert_eq!(dialog().selected(), Row::Theme);
    }

    #[test]
    fn the_dialog_widens_with_the_text_it_holds() {
        let sparse = dialog();
        // The dense dialog of a display at twice the density: same box, twice
        // the font, so the character width doubles with the row height.
        let dense = Preferences::new(Metrics::new(30.0, 40.0), Family::Monospace, 16.0);
        // Both boxes are measured in characters, so the dense one is the same
        // number of columns and twice the pixels -- which is the whole point of
        // the floor passing through `scale_of`.
        assert_eq!(dense.width(), sparse.width() * 2.0);
    }

    #[test]
    fn selection_clamps_at_both_ends() {
        // Against a snapshot of the list, taken once: the rows the dialog offers
        // change when a master switch is turned, so asking it twice in the same
        // test is asking about two lists.
        let mut prefs = dialog();
        let rows = prefs.rows_on_offer().to_vec();
        prefs.move_selection(-1);
        assert_eq!(prefs.selected(), rows[0], "the top of the list is a wall");
        prefs.move_selection(rows.len() as isize * 2);
        assert_eq!(
            prefs.selected(),
            *rows.last().expect("a last row"),
            "the end of the list is a wall"
        );
    }

    #[test]
    fn the_theme_list_offers_the_files_after_the_catalogue() {
        // The rows are handed in rather than scanned, so this test says what
        // the dialog does with a themes folder without needing one: the built-in
        // palettes, then a rule, then the files, each entry carrying the index
        // the Settings menu's `Action::Theme` runs.
        let prefs = dialog();
        let files = vec![
            nn_shared::themes::ThemeFile {
                name: "amber".to_string(),
                path: std::path::PathBuf::from("/tmp/amber.xml"),
            },
            nn_shared::themes::ThemeFile {
                name: "zephyr".to_string(),
                path: std::path::PathBuf::from("/tmp/zephyr.xml"),
            },
        ];
        let rows = nn_shared::themes::rows_of(files);
        let entries = prefs.theme_entries(&rows);
        let choices: Vec<(String, usize)> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Choice { label, index } => Some((label.clone(), *index)),
                Entry::Divider => None,
            })
            .collect();
        assert_eq!(choices.len(), rows.len());
        for (position, (label, index)) in choices.iter().enumerate() {
            assert_eq!(*index, position, "the entries and the rows are numbered alike");
            assert_eq!(*label, rows[position].label());
        }
        // Two rules: one where the catalogue starts, one where the files do.
        assert_eq!(
            entries
                .iter()
                .filter(|entry| matches!(entry, Entry::Divider))
                .count(),
            2
        );
        let first_file = entries
            .iter()
            .position(|entry| matches!(entry, Entry::Choice { label, .. } if label == "amber"))
            .expect("the first file");
        assert!(
            matches!(entries[first_file - 1], Entry::Divider),
            "the files have no rule above them"
        );
        assert_eq!(
            choices.last().map(|(label, _)| label.as_str()),
            Some("zephyr")
        );
    }

    #[test]
    fn adjusting_the_theme_steps_through_every_choice() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        assert_eq!(prefs.value(Row::Theme), "System");
        assert!(prefs.adjust(1));
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::Light);
        assert!(prefs.adjust(1));
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::Dark);
        assert!(prefs.adjust(1));
        // The catalogue follows the two built-ins, alphabetically.
        assert_eq!(
            prefs.value(Row::Theme),
            crate::settings::ThemeChoice::ALL[3].label()
        );
        // One full lap comes back to where it started, which is what makes the
        // row usable as the only way to reach a theme in a dialog with no list.
        let count = crate::settings::ThemeChoice::ALL.len();
        for _ in 0..count - 3 {
            assert!(prefs.adjust(1));
        }
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::System);
        // And back the other way, wrapping past the first choice.
        assert!(prefs.adjust(-1));
        assert_eq!(
            prefs.settings().theme,
            crate::settings::ThemeChoice::ALL[count - 1]
        );
    }

    #[test]
    fn the_file_dialog_row_steps_between_the_two_dialogs() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.set_selected(Row::ALL.iter().position(|r| *r == Row::FileDialog).unwrap());
        assert_eq!(prefs.value(Row::FileDialog), "System dialog");
        assert!(prefs.adjust(1));
        assert_eq!(prefs.settings().file_dialog, FileDialog::Builtin);
        assert_eq!(prefs.value(Row::FileDialog), "Built-in browser");
        // Wraps, so the row never gets stuck.
        assert!(prefs.adjust(1));
        assert_eq!(prefs.settings().file_dialog, FileDialog::Portal);
        // And back the other way.
        assert!(prefs.adjust(-1));
        assert_eq!(prefs.settings().file_dialog, FileDialog::Builtin);
    }

    #[test]
    fn the_backup_row_steps_through_three_modes() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.set_selected(Row::ALL.iter().position(|r| *r == Row::Backup).unwrap());
        assert_eq!(prefs.value(Row::Backup), "None");
        assert!(prefs.adjust(1));
        assert_eq!(prefs.settings().backup_mode, nn_core::backup::BackupMode::Simple);
        assert_eq!(prefs.value(Row::Backup), "Simple");
        assert!(prefs.adjust(1));
        assert_eq!(prefs.value(Row::Backup), "Verbose");
        // Wraps, so the row never gets stuck.
        assert!(prefs.adjust(1));
        assert_eq!(prefs.value(Row::Backup), "None");
        assert!(prefs.adjust(-1));
        assert_eq!(prefs.value(Row::Backup), "Verbose");
    }

    #[test]
    fn the_autosave_row_steps_by_five_seconds_and_reaches_off() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.set_selected(Row::ALL.iter().position(|r| *r == Row::Autosave).unwrap());
        assert_eq!(prefs.value(Row::Autosave), "7 s");
        assert!(prefs.adjust(1));
        assert_eq!(prefs.settings().autosave_seconds, 12);
        // Down from twelve is seven, then two, then zero, which reads as Off.
        assert!(prefs.adjust(-1));
        assert_eq!(prefs.settings().autosave_seconds, 7);
        assert!(prefs.adjust(-1));
        assert_eq!(prefs.settings().autosave_seconds, 2);
        assert!(prefs.adjust(-1));
        assert_eq!(prefs.settings().autosave_seconds, 0);
        assert_eq!(prefs.value(Row::Autosave), "Off");
        // And stops there rather than wrapping to five minutes.
        assert!(!prefs.adjust(-1));
        assert_eq!(prefs.settings().autosave_seconds, 0);
    }

    #[test]
    fn adjusting_the_font_size_steps_by_one() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.set_selected(row_of(Row::FontSize));
        assert!(prefs.adjust(1));
        assert_eq!(prefs.settings().font_size, 16.0);
        assert!(prefs.adjust(-1));
        assert_eq!(prefs.settings().font_size, 15.0);
    }

    #[test]
    fn the_font_size_clamps_and_reports_no_change() {
        let mut prefs = dialog();
        prefs.open(&Settings {
            font_size: MAX_FONT_SIZE,
            ..Settings::default()
        });
        prefs.set_selected(row_of(Row::FontSize));
        assert!(!prefs.adjust(1));
        assert_eq!(prefs.settings().font_size, MAX_FONT_SIZE);
    }

    #[test]
    fn the_tab_width_clamps() {
        let mut prefs = dialog();
        prefs.open(&Settings {
            tab_width: MIN_TAB_WIDTH,
            ..Settings::default()
        });
        prefs.set_selected(row_of(Row::TabWidth));
        assert!(!prefs.adjust(-1));
        assert_eq!(prefs.settings().tab_width, MIN_TAB_WIDTH);
    }

    #[test]
    fn a_switch_row_ignores_the_direction() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        let index = Row::ALL.iter().position(|r| *r == Row::Wrap).unwrap();
        prefs.set_selected(index);
        assert!(prefs.adjust(1));
        assert!(prefs.settings().wrap);
        assert!(prefs.adjust(-1));
        assert!(!prefs.settings().wrap);
    }

    #[test]
    fn the_volatile_find_row_toggles() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        let index = Row::ALL.iter().position(|r| *r == Row::VolatileFind).unwrap();
        prefs.set_selected(index);
        assert_eq!(prefs.value(Row::VolatileFind), "On");
        assert!(prefs.adjust(1));
        assert!(!prefs.settings().volatile_find);
        assert_eq!(prefs.value(Row::VolatileFind), "Off");
    }

    #[test]
    fn the_interface_size_row_steps_the_window_and_leaves_the_document_alone() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        let index = Row::ALL.iter().position(|r| *r == Row::UiFontSize).unwrap();
        prefs.set_selected(index);
        assert_eq!(prefs.value(Row::UiFontSize), "15");
        assert!(prefs.adjust(1));
        assert_eq!(prefs.settings().ui_font_size, 16.0);
        assert_eq!(
            prefs.settings().font_size,
            nn_shared::settings::DEFAULT_FONT_SIZE,
            "the window grew and the document did not"
        );
        // The ends hold, and they are the row's own: ten to twenty-four.
        for _ in 0..20 {
            prefs.adjust(1);
        }
        assert_eq!(
            prefs.settings().ui_font_size,
            nn_shared::settings::MAX_UI_FONT_SIZE
        );
        for _ in 0..40 {
            prefs.adjust(-1);
        }
        assert_eq!(
            prefs.settings().ui_font_size,
            nn_shared::settings::MIN_UI_FONT_SIZE
        );
    }

    #[test]
    fn the_font_family_row_lists_the_faces_and_the_alias_is_no_choice() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        // The list is read when the dialog is first prepared, so a dialog that
        // has not drawn yet offers only the alias.
        assert_eq!(
            prefs.all_faces,
            vec![nn_shared::settings::MONOSPACE.to_string()]
        );
        let index = Row::ALL.iter().position(|r| *r == Row::FontFamily).unwrap();
        prefs.set_selected(index);
        assert_eq!(prefs.value(Row::FontFamily), nn_shared::settings::MONOSPACE);
        assert!(prefs.open_picker(), "the family row opens no list");
        // Choosing the alias writes no family at all: it is the absence of a
        // choice, not a face called `Monospace`.
        prefs.picker_choose();
        assert_eq!(prefs.settings().font_family, None);
        // And a name from the list is written as it stands, the highlight
        // previewing it before the Return that keeps it.
        prefs.all_faces = vec![
            nn_shared::settings::MONOSPACE.to_string(),
            "DejaVu Sans Mono".to_string(),
        ];
        assert!(prefs.open_picker());
        assert!(prefs.picker_move(1));
        assert_eq!(
            prefs.settings().font_family.as_deref(),
            Some("DejaVu Sans Mono"),
            "the highlight is a preview of the face"
        );
        prefs.picker_choose();
        assert_eq!(prefs.value(Row::FontFamily), "DejaVu Sans Mono");
    }

    #[test]
    fn the_window_scale_row_steps_through_its_choices() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        let index = Row::ALL.iter().position(|r| *r == Row::UiScale).unwrap();
        prefs.set_selected(index);
        assert_eq!(prefs.value(Row::UiScale), "Follow the display");
        // Four choices in all: the display's own density, then three
        // multipliers for the screens that report one on a dense panel.
        assert!(prefs.adjust(1));
        assert_eq!(prefs.settings().ui_scale, 1.5);
        assert_eq!(prefs.value(Row::UiScale), "x1.5");
        assert!(prefs.adjust(1));
        assert_eq!(prefs.value(Row::UiScale), "x1.75");
        assert!(prefs.adjust(1));
        assert_eq!(prefs.value(Row::UiScale), "x2");
        // Both ends hold rather than wrapping, so holding the key cannot
        // walk the window past a size the furniture still fits in.
        assert!(!prefs.adjust(1));
        assert_eq!(prefs.settings().ui_scale, 2.0);
        prefs.adjust(-1);
        prefs.adjust(-1);
        assert!(prefs.adjust(-1));
        assert_eq!(prefs.settings().ui_scale, 0.0);
        assert_eq!(prefs.value(Row::UiScale), "Follow the display");
        assert!(!prefs.adjust(-1));
    }

    #[test]
    fn every_row_has_a_label_and_a_value() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        for row in Row::ALL {
            assert!(!row.label().is_empty(), "{row:?} has no label");
            assert!(!prefs.value(row).is_empty(), "{row:?} has no value");
        }
    }

    #[test]
    fn values_are_rendered_for_each_row() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        assert_eq!(prefs.value(Row::Theme), "System");
        assert_eq!(prefs.value(Row::FontSize), "15");
        assert_eq!(prefs.value(Row::TabWidth), "4");
        assert_eq!(prefs.value(Row::Wrap), "Off");
        assert_eq!(prefs.value(Row::Minimap), "On");
        assert_eq!(prefs.value(Row::Toolbar), "On");
        assert_eq!(prefs.value(Row::FunctionList), "Off");
    }

    #[test]
    fn the_dialog_is_centred_in_the_window() {
        let mut prefs = dialog();
        // Tall enough for every row: the dialog is one line per setting, and a
        // viewport shorter than the list pins it to the corner instead. The
        // number has to clear `Row::ROWS` lines plus the four around them,
        // which the sixty-five rows of the list have now outgrown at 1400.
        prefs.set_viewport(1000.0, 1600.0);
        let (left, top) = prefs.origin();
        assert_eq!(left, (1000.0 - WIDTH) / 2.0);
        assert_eq!(top, (1600.0 - prefs.height()) / 2.0);
    }

    #[test]
    fn a_window_smaller_than_the_dialog_pins_it_to_the_corner() {
        let mut prefs = dialog();
        prefs.set_viewport(100.0, 100.0);
        assert_eq!(prefs.origin(), (0.0, 0.0));
    }

    #[test]
    fn row_at_maps_a_click_to_a_row() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.set_viewport(1000.0, 800.0);
        let (left, top) = prefs.origin();
        let rows_top = top + PADDING + prefs.line_height() * 2.0;
        let x = left + 20.0;
        assert_eq!(prefs.row_at(x, rows_top + 5.0), Some(0));
        assert_eq!(prefs.row_at(x, rows_top + prefs.line_height() + 5.0), Some(1));
        assert_eq!(prefs.row_at(x, rows_top - 5.0), None);
        assert_eq!(prefs.row_at(left - 5.0, rows_top + 5.0), None);
    }

    #[test]
    fn a_new_density_moves_the_rows_and_their_highlight() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        // Tall enough for the whole box at either density: this test is about
        // the row pitch, and a window that capped the box would change it. The
        // height is asked of the dialog rather than written down, so a row added
        // above the cap moves this with it.
        prefs.set_viewport(1000.0, 6000.0);
        // The row pitch and the highlight over it are the metrics' line height.
        // A copy kept beside the metrics is what left both at the size the
        // window opened at while the labels grew, which is the fault this test
        // exists to keep from coming back: the preference that changes the
        // scale is edited in this very dialog.
        prefs.set_metrics(Metrics::new(30.0, 40.0));
        assert_eq!(prefs.line_height(), 40.0);
        let (left, top) = prefs.origin();
        let rows_top = top + PADDING + 40.0 * 2.0;
        assert_eq!(prefs.row_at(left + 20.0, rows_top + 45.0), Some(1));
        assert_eq!(prefs.row_at(left + 20.0, rows_top + 85.0), Some(2));
        // The box grows with them: the rows are the height's largest term.
        let rows = prefs.rows_on_offer().len() as f32;
        assert_eq!(prefs.height(), PADDING * 2.0 + (rows + 4.0) * 40.0);
    }

    #[test]
    fn row_at_past_the_last_row_is_none() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.set_viewport(1000.0, 800.0);
        let (left, top) = prefs.origin();
        let rows_top = top + PADDING + prefs.line_height() * 2.0;
        let y = rows_top + prefs.rows_on_offer().len() as f32 * prefs.line_height() + 5.0;
        assert_eq!(prefs.row_at(left + 20.0, y), None);
    }

    #[test]
    fn a_closed_dialog_has_no_rows() {
        let prefs = dialog();
        assert_eq!(prefs.row_at(10.0, 10.0), None);
    }

    #[test]
    fn every_row_has_a_label() {
        for row in Row::ALL {
            assert!(!row.label().is_empty());
        }
    }

    #[test]
    fn the_switch_rows_are_the_ones_without_numbers() {
        // The theme has fifty values, so it is not a switch.
        assert!(!Row::Theme.is_switch());
        assert!(!Row::FontSize.is_switch());
        assert!(!Row::TabWidth.is_switch());
        assert!(Row::Wrap.is_switch());
        assert!(Row::Minimap.is_switch());
        assert!(Row::Toolbar.is_switch());
        assert!(Row::FunctionList.is_switch());
        assert!(!Row::Shortcuts.is_switch());
    }

    #[test]
    fn the_eleven_action_rows_open_something_and_the_rest_step() {
        // Eleven now: the Shortcut Mapper, the toolbar customizer and the
        // keystroke window, which are dialogs of their own, and eight fields --
        // the backup directory, the word-character list, the pair list, the
        // vertical edges, the two extensions, the date-time pattern and the line
        // the language in front was given. None of them holds a value Left and
        // Right can step.
        for row in Row::ALL {
            assert_eq!(
                row.is_action(),
                matches!(
                    row,
                    Row::Shortcuts
                        | Row::BackupDirectory
                        | Row::WordChars
                        | Row::AutoPairs
                        | Row::EdgeColumns
                        | Row::ToolbarButtons
                        | Row::SessionExt
                        | Row::WorkspaceExt
                        | Row::DateFormat
                        | Row::LanguageAdditions
                        | Row::SfxOptions
                ),
                "{row:?}"
            );
        }
    }

    #[test]
    fn the_multi_instance_row_steps_and_the_order_box_flips() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        let at = Row::ALL
            .iter()
            .position(|r| *r == Row::MultiInstance)
            .expect("the row");
        prefs.set_selected(at);
        assert_eq!(prefs.value(Row::MultiInstance), "Mono-Instance");
        assert!(prefs.adjust(1));
        assert_eq!(
            prefs.settings().multi_instance,
            nn_shared::settings::MultiInstance::Always
        );
        assert!(prefs.adjust(1));
        assert_eq!(
            prefs.settings().multi_instance,
            nn_shared::settings::MultiInstance::Session
        );
        // Three values and no wrap: the last is the last.
        assert!(!prefs.adjust(1));
        // The order box is a switch, and the pattern row has nothing to step.
        let order = Row::ALL
            .iter()
            .position(|r| *r == Row::DateReverse)
            .expect("the row");
        prefs.set_selected(order);
        assert_eq!(prefs.value(Row::DateReverse), "Off");
        assert!(prefs.adjust(1));
        assert!(prefs.settings().datetime_reverse);
        assert_eq!(prefs.value(Row::DateReverse), "On");
        let pattern = Row::ALL
            .iter()
            .position(|r| *r == Row::DateFormat)
            .expect("the row");
        prefs.set_selected(pattern);
        assert_eq!(prefs.value(Row::DateFormat), "%Y-%m-%d %H:%M:%S");
        assert!(!prefs.adjust(1));
        assert!(!prefs.adjust(-1));
    }

    #[test]
    fn the_motion_rows_are_the_windows_and_never_the_lists() {
        let mut prefs = dialog();
        prefs.open(&Settings::default());
        // The master is on the list whatever it holds -- it is how motion is
        // turned on -- and none of its children are, on or off.
        assert!(!prefs.settings().animations);
        assert!(prefs.rows_on_offer().contains(&Row::Animations));
        for row in [
            Row::SmoothScrolling,
            Row::Motion,
            Row::Inertia,
            Row::Menus,
            Row::ThemeFade,
            Row::PanelSlide,
            Row::PaneFade,
            Row::Transition,
            Row::PageTurn,
            Row::TiltedPanels,
        ] {
            assert!(
                !prefs.rows_on_offer().contains(&row),
                "{row:?} is in the list"
            );
        }
        // A search finds a name only when the row is on offer.
        prefs.search_type("smooth");
        assert!(prefs.rows_on_offer().is_empty(), "a hidden row was found");
        assert!(prefs.clear_search());

        // Switching the master on leaves them out: they are the window's rows,
        // and the window lists every one of them.
        let at = prefs
            .rows_on_offer()
            .iter()
            .position(|row| *row == Row::Animations)
            .expect("the row");
        prefs.set_selected(at);
        assert!(prefs.adjust(1));
        assert!(prefs.settings().animations);
        assert_eq!(prefs.selected(), Row::Animations);
        assert!(!prefs.rows_on_offer().contains(&Row::SmoothScrolling));
        let window = Row::effects();
        for row in [
            Row::SmoothScrolling,
            Row::Motion,
            Row::PageTurn,
            Row::TiltedPanels,
        ] {
            assert!(window.contains(&row), "{row:?} is not in the window");
        }
    }

    #[test]
    fn a_child_keeps_its_value_while_the_master_is_off() {
        // The reason the children are hidden rather than cleared: turning the
        // master back on must bring back the setup, not a set of defaults.
        let mut prefs = dialog();
        prefs.open(&Settings {
            animations: true,
            smooth_scrolling: false,
            ..Settings::default()
        });
        prefs.set_selected(
            Row::ALL
                .iter()
                .position(|row| *row == Row::Animations)
                .expect("the row"),
        );
        assert!(prefs.adjust(1)); // master off
        assert!(!prefs.settings().smooth_scrolling, "the child was reset");
        assert!(prefs.adjust(1)); // master on again
        assert!(!prefs.settings().smooth_scrolling);
        assert_eq!(prefs.value(Row::SmoothScrolling), "Off");
    }

    #[test]
    fn the_shortcuts_row_has_nothing_to_step_through() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        prefs.set_selected(
            Row::ALL
                .iter()
                .position(|row| *row == Row::Shortcuts)
                .expect("the row"),
        );
        assert!(!prefs.adjust(1));
        assert!(!prefs.adjust(-1));
        assert_eq!(prefs.value(Row::Shortcuts), "Edit...");
    }

    /// Opens the list of `row`, which the caller has already opened.
    fn open_row(prefs: &mut Preferences, row: Row) {
        prefs.set_selected(Row::ALL.iter().position(|r| *r == row).expect("the row"));
        assert!(prefs.open_picker());
    }

    /// How many entries the list below has.
    ///
    /// Long enough to hang past the bottom of the dialog whatever the dialog's
    /// height is: the bundled lists are one row shorter than the dialog, and a
    /// test that leaned on their length would break every time a row was added.
    /// A list longer than the dialog is tall, so the panel has to scroll rather
    /// than stand whole. Read off the row count rather than typed: the dialog
    /// grows a row now and then, and a list that stops being longer than it is
    /// tall would stop testing what this is here for.
    const LONG_LIST: usize = ROWS + 10;

    /// Opens `row`'s panel on a list of [`LONG_LIST`] entries.
    ///
    /// The geometry below the row is what is being tested, not the entries, so
    /// the list is made rather than taken from a theme: no bundled list is
    /// longer than the dialog.
    fn long_list(prefs: &mut Preferences, row: Row, count: usize) {
        prefs.set_selected(Row::ALL.iter().position(|r| *r == row).expect("the row"));
        let entries: Vec<Entry> = (0..count)
            .map(|index| Entry::Choice {
                label: format!("entry {index}"),
                index,
            })
            .collect();
        prefs.picker = Some(Picker {
            row,
            entries: entries.clone(),
            selected: 0,
            first: 0,
            opened_with: 0,
            all: entries,
            filter: String::new(),
        });
    }

    /// The labels an open list shows, with a rule as an empty string.
    fn labels(prefs: &Preferences) -> Vec<String> {
        prefs
            .picker
            .as_ref()
            .expect("an open list")
            .entries
            .iter()
            .map(|entry| match entry {
                Entry::Choice { label, .. } => label.clone(),
                Entry::Divider => String::new(),
            })
            .collect()
    }

    /// A localization as the catalogue reports it.
    fn language(file: &str, english: &str) -> crate::i18n::Language {
        crate::i18n::Language {
            name: english.to_string(),
            english: english.to_string(),
            file: file.to_string(),
        }
    }

    #[test]
    fn the_theme_row_opens_every_palette_under_one_rule() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        let labels = labels(&prefs);
        // The three built-ins, a rule, then the catalogue: the palette list
        // starts where "follow the desktop" stops.
        assert_eq!(&labels[..4], ["System", "Light", "Dark", ""]);
        assert_eq!(labels.len(), crate::settings::ThemeChoice::ALL.len() + 1);
    }

    #[test]
    fn the_language_row_pins_what_is_in_force_above_the_rule() {
        let mut prefs = dialog();
        prefs.set_languages(&[
            language("danish.xml", "Danish"),
            language("german.xml", "German"),
            language("italian.xml", "Italian"),
        ]);
        prefs.open(&Settings {
            language: Some("german.xml".to_string()),
            ..Settings::default()
        });
        open_row(&mut prefs, Row::Language);
        // The one in force on top, a rule, then the rest -- and not the one in
        // force a second time below it.
        assert_eq!(labels(&prefs), ["German", "", "English", "Danish", "Italian"]);
    }

    #[test]
    fn the_new_document_rows_open_the_list_they_store() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        // The line endings, in the order the shared table holds them, opening on
        // the one a new document is written with.
        open_row(&mut prefs, Row::NewEol);
        assert_eq!(
            labels(&prefs),
            ["Windows (CR LF)", "Unix (LF)", "Macintosh (CR)"]
        );
        let picker = prefs.picker.as_ref().expect("an open list");
        assert_eq!(
            labels(&prefs)[picker.chosen().expect("a chosen entry")],
            "Unix (LF)"
        );
        // Picking the first writes it, and the row then reads it back.
        assert!(prefs.picker_select(0));
        prefs.picker_choose();
        assert_eq!(prefs.value(Row::NewEol), "Windows (CR LF)");
        assert_eq!(prefs.settings().new_eol, nn_core::EolMode::CrLf);
        // The encoding list is the four the file menu keeps on top, then the code
        // pages; it opens on UTF-8 and stores a code page when one is picked.
        open_row(&mut prefs, Row::NewEncoding);
        let list = labels(&prefs);
        assert_eq!(&list[..4], ["UTF-8", "UTF-8 BOM", "UTF-16 LE", "UTF-16 BE"]);
        let at = list.iter().position(|one| one == "ISO 8859-15").expect("a page");
        assert!(prefs.picker_select(at));
        prefs.picker_choose();
        assert_eq!(
            prefs.settings().new_encoding,
            nn_core::Encoding::CodePage(nn_core::codepage::CodePage::Iso8859_15)
        );
        assert_eq!(prefs.value(Row::NewEncoding), "ISO 8859-15");
        // The language list starts with "no language", which is the default, and
        // stores the name of whatever else is picked.
        open_row(&mut prefs, Row::NewLanguage);
        assert_eq!(labels(&prefs)[0], "None (Normal Text)");
        assert!(prefs.picker_select(1));
        prefs.picker_choose();
        assert!(prefs.settings().new_language.is_some());
        assert_eq!(
            prefs.value(Row::NewLanguage),
            prefs.settings().new_language.clone().expect("a name")
        );
    }

    #[test]
    fn a_list_with_no_other_language_has_no_rule() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        assert_eq!(labels(&prefs), ["English"]);
    }

    #[test]
    fn the_list_opens_on_the_value_in_force() {
        let mut prefs = dialog();
        let last = crate::settings::ThemeChoice::ALL[crate::settings::ThemeChoice::ALL.len() - 1];
        prefs.open(&Settings {
            theme: last,
            ..Settings::default()
        });
        open_row(&mut prefs, Row::Theme);
        let picker = prefs.picker.as_ref().expect("an open list");
        assert_eq!(
            picker.chosen(),
            Some(crate::settings::ThemeChoice::ALL.len() - 1)
        );
        // And scrolled to it, so the highlight is drawn somewhere in the panel.
        assert!(picker.selected >= picker.first);
        assert!(picker.selected < picker.first + prefs.picker_rows());
    }

    /// The entries the panel shows, as opposed to the entries the list holds.
    fn visible(prefs: &Preferences) -> usize {
        prefs.picker_rows()
    }

    #[test]
    fn a_list_with_room_shows_every_entry() {
        // Five installed languages, the English one on top and the rule under
        // it: seven rows, all of them drawn. A panel that stopped at a fixed
        // dozen would be indistinguishable here, which is why the theme list --
        // fifty rows, taller than the window -- has its own test.
        let mut prefs = dialog();
        // Tall enough for the panel to have the room this test is about: the
        // dialog's own rows take the top of the window, and the panel opens over
        // whatever is left.
        prefs.set_viewport(1000.0, 1000.0);
        let mut installed: Vec<crate::i18n::Language> = Vec::new();
        for (file, english) in [
            ("danish.xml", "Danish"),
            ("dutch.xml", "Dutch"),
            ("finnish.xml", "Finnish"),
            ("german.xml", "German"),
            ("greek.xml", "Greek"),
        ] {
            installed.push(language(file, english));
        }
        prefs.set_languages(&installed);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        assert_eq!(visible(&prefs), 7);
    }

    #[test]
    fn typing_narrows_the_language_list_to_the_name_it_spells() {
        // Ninety-four rows is a list to search, not a list to page: three
        // letters leave the language and Return takes it.
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 3000.0);
        prefs.set_languages(&crate::i18n::Catalog::languages(&[
            nn_shared::i18n::source_localization(),
        ]));
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        let all = visible(&prefs);
        assert!(all > 90, "{all} languages");

        assert!(prefs.picker_type("swa"));
        assert_eq!(visible(&prefs), 1, "one language holds `swa`");
        assert_eq!(prefs.picker_filter(), Some("swa"));
        // Return takes the row the filter left, which is the whole point of
        // narrowing the list rather than scrolling it.
        prefs.picker_choose();
        assert_eq!(prefs.settings().language.as_deref(), Some("swahili.xml"));

        // A letter at a time taken back widens it again.
        open_row(&mut prefs, Row::Language);
        prefs.picker_type("zzz");
        assert_eq!(visible(&prefs), 0);
        assert!(prefs.picker_backspace());
        assert_eq!(visible(&prefs), 0, "`zz` matches nothing either");
        assert!(prefs.picker_backspace());
        assert!(prefs.picker_backspace());
        assert_eq!(visible(&prefs), all, "the list came back whole");
        assert_eq!(prefs.picker_filter(), None);
    }

    #[test]
    fn the_line_under_the_list_says_what_was_typed_and_how_much_is_left() {
        // An emptied panel with no explanation reads as a broken list, so the
        // filter and the count are drawn on the line the keys already own.
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 3000.0);
        prefs.set_languages(&crate::i18n::Catalog::languages(&[
            nn_shared::i18n::source_localization(),
        ]));
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        let choices = |prefs: &Preferences| {
            prefs
                .picker
                .as_ref()
                .map(|picker| {
                    picker
                        .all
                        .iter()
                        .filter(|entry| matches!(entry, Entry::Choice { .. }))
                        .count()
                })
                .expect("a list")
        };
        let all = choices(&prefs);
        // Nothing typed: the keys, exactly as a list with no search shows them.
        assert_eq!(prefs.picker_footer(), PICKER_FOOTER);

        prefs.picker_type("swa");
        assert_eq!(prefs.picker_footer(), format!("swa  1/{all}  Enter  Esc"));
        // A filter that matches nothing says so rather than showing an empty
        // panel with the keys under it.
        prefs.picker_type("zzz");
        assert_eq!(prefs.picker_footer(), format!("swazzz  0/{all}  Enter  Esc"));
        // And the letters come back off with the words.
        let mut taken = 0;
        while prefs.picker_backspace() {
            taken += 1;
        }
        assert_eq!(taken, 6, "one Backspace per letter typed");
        assert_eq!(prefs.picker_footer(), PICKER_FOOTER);
    }

    #[test]
    fn a_filter_that_matches_nothing_keeps_the_line_that_says_so() {
        // The panel used to disappear with the last entry, which turned a
        // mistyped letter into a closed list: the line under the rows is the
        // only place the search can be read, so it has to outlive the rows.
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 3000.0);
        prefs.set_languages(&crate::i18n::Catalog::languages(&[
            nn_shared::i18n::source_localization(),
        ]));
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        prefs.picker_type("zzz");
        let panel = prefs.picker_layout().expect("a panel for no rows");
        assert_eq!(panel.rows, 0);
        assert!(panel.footer, "the line that says nothing matched");
        let (_, _, _, height) = prefs.picker_panel().expect("a rectangle");
        assert!(
            height >= prefs.line_height(),
            "a panel too short to draw the footer over"
        );
        // And the line starts at the top of the panel: a leading blank line put
        // it one row past the panel's own bottom edge, where it was clipped.
        prefs.prepare(&mut FontSystem::new());
        assert_eq!(prefs.picker_shaped, prefs.picker_footer());
    }

    #[test]
    fn typing_narrows_the_face_list_to_the_name_it_spells() {
        // A hundred faces is a list to search, not a list to page: three
        // letters leave the face, and Return takes what the filter left. The
        // list opens with a filter line empty -- a panel that showed the line
        // and refused the typing was the fault this test holds shut.
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 3000.0);
        prefs.all_faces = vec![
            nn_shared::settings::MONOSPACE.to_string(),
            "Cantarell".to_string(),
            "DejaVu Sans Mono".to_string(),
        ];
        open_full(&mut prefs);
        open_row(&mut prefs, Row::FontFamily);
        assert_eq!(visible(&prefs), 3);
        assert!(prefs.picker_type("cant"));
        assert_eq!(prefs.picker_filter(), Some("cant"));
        assert_eq!(visible(&prefs), 1, "one face holds `cant`");
        prefs.picker_choose();
        assert_eq!(prefs.settings().font_family.as_deref(), Some("Cantarell"));
        // The alias is the absence of a choice, and the filter reaches it too.
        open_row(&mut prefs, Row::FontFamily);
        assert!(prefs.picker_type("monos"));
        assert_eq!(visible(&prefs), 1);
        prefs.picker_choose();
        assert_eq!(prefs.settings().font_family, None);
    }

    #[test]
    fn the_palette_list_takes_no_filter() {
        // Twenty-one names are a list to read; typing must not silently empty
        // it while a reader is looking for one in particular.
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 3000.0);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        let all = visible(&prefs);
        assert!(!prefs.picker_type("n"));
        assert_eq!(visible(&prefs), all);
    }

    #[test]
    fn a_list_taller_than_its_row_reaches_the_top_of_the_window() {
        // Every language the build carries plus English and the rule is
        // twenty-five rows; there are not twenty-five rows of room below the
        // Language row, and hiding the last two behind a scroll with no
        // scrollbar is how a translation looks missing when it is not.
        let mut prefs = dialog();
        // A window tall enough for every row: the build carries ninety-odd
        // languages now, so the point of the test -- the list moves up rather
        // than being clipped under its row -- needs the room to show them.
        prefs.set_viewport(1000.0, 3000.0);
        prefs.set_languages(&crate::i18n::Catalog::languages(&[nn_shared::i18n::source_localization()]));
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        let entries = crate::i18n::Catalog::languages(&[nn_shared::i18n::source_localization()]).len() + 2;
        assert_eq!(visible(&prefs), entries);
        let panel = prefs.picker_layout().expect("a panel");
        assert!(panel.top >= 0.0);
        assert!(panel.top + panel.height <= 3000.0);

        // And in a window that cannot hold them, the list scrolls rather than
        // standing taller than the window: ninety rows is a list to page, not a
        // list that runs off the bottom.
        let mut short = dialog();
        short.set_viewport(1000.0, 800.0);
        short.set_languages(&crate::i18n::Catalog::languages(&[nn_shared::i18n::source_localization()]));
        short.open(&Settings::default());
        open_row(&mut short, Row::Language);
        assert!(visible(&short) < entries, "{} of {entries}", visible(&short));
        let panel = short.picker_layout().expect("a panel");
        assert!(panel.top + panel.height <= 800.0);
    }

    #[test]
    fn the_theme_list_scrolls_rather_than_running_off_the_window() {
        // Fifty themes are more than eight hundred pixels of rows, so the panel
        // shows what fits and keeps the rest a scroll away instead of a clip
        // away. The point of asking for the height the list needs is that the
        // only case that scrolls is the one that has to.
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 800.0);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        let rows = visible(&prefs);
        assert!(rows < crate::settings::ThemeChoice::ALL.len() + 1);
        assert!(rows >= 20, "a panel of {rows} rows is not a list you can read");
        let panel = prefs.picker_layout().expect("a panel");
        assert!(panel.top >= 0.0);
        assert!(panel.top + panel.height <= 800.0);
        // And the last theme comes into view rather than staying below the fold.
        prefs.picker_end();
        let picker = prefs.picker.as_ref().expect("an open list");
        assert_eq!(
            picker.chosen(),
            Some(crate::settings::ThemeChoice::ALL.len() - 1)
        );
        assert!(picker.selected >= picker.first);
        assert!(picker.selected < picker.first + rows);
    }

    #[test]
    fn the_language_list_moves_up_and_still_shows_every_entry() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 800.0);
        let mut installed: Vec<crate::i18n::Language> = Vec::new();
        for index in 0..20 {
            installed.push(language(
                &format!("lang{index}.xml"),
                &format!("Language {index:02}"),
            ));
        }
        prefs.set_languages(&installed);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        // Twenty-two entries do not fit under the second-to-last row, so the
        // panel slides up over the dialog's own rows rather than clipping the
        // list or running off the top of the window.
        assert_eq!(visible(&prefs), 22);
        let panel = prefs.picker_layout().expect("a panel");
        assert!(panel.top >= 0.0);
        assert!(panel.top + panel.height <= 800.0);
        // And it still starts below the title, so the dialog keeps its name.
        let title_bottom = prefs.origin().1 + PADDING + prefs.line_height();
        assert!(panel.top >= title_bottom);
    }

    #[test]
    fn a_window_too_short_for_the_list_scrolls_it() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 300.0);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        let rows = visible(&prefs);
        assert!(rows < crate::settings::ThemeChoice::ALL.len() + 1);
        assert!(rows >= PICKER_MIN_ROWS);
        // Stepping past the bottom scrolls rather than running off the panel.
        for _ in 0..rows {
            prefs.picker_move(1);
        }
        let picker = prefs.picker.as_ref().expect("an open list");
        assert!(picker.selected < picker.first + rows);
        assert!(picker.first > 0);
    }

    #[test]
    fn end_and_home_reach_both_ends_of_the_list() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 300.0);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        prefs.picker_end();
        let picker = prefs.picker.as_ref().expect("an open list");
        assert_eq!(
            picker.chosen(),
            Some(crate::settings::ThemeChoice::ALL.len() - 1)
        );
        prefs.picker_home();
        let picker = prefs.picker.as_ref().expect("an open list");
        // Straight to System, over the rule above the catalogue.
        assert_eq!(picker.chosen(), Some(0));
        assert_eq!(picker.first, 0);
    }

    #[test]
    fn a_panel_too_tall_for_the_window_blanks_the_title() {
        let mut prefs = dialog();
        // A panel that cannot stand under the title anywhere in the window
        // takes the dialog from the top, and the title is blanked rather than
        // drawn through it. A window this short is the only way there now: the
        // rows are paged, so the panel hangs off a row that is on screen.
        prefs.set_viewport(1000.0, 60.0);
        let mut installed: Vec<crate::i18n::Language> = Vec::new();
        for index in 0..30 {
            installed.push(language(
                &format!("lang{index}.xml"),
                &format!("Language {index:02}"),
            ));
        }
        prefs.set_languages(&installed);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        prefs.prepare(&mut FontSystem::new());
        assert_eq!(prefs.title_shaped.trim(), "");
        prefs.close_picker();
        prefs.prepare(&mut FontSystem::new());
        assert_eq!(prefs.title_shaped, prefs.title());
    }

    #[test]
    fn a_page_turns_the_view_and_the_highlight_keeps_its_place_on_the_screen() {
        // A box that shows a third of the list leaves a middle page that is a
        // full scroll rather than the half page at the end. Three rows down and
        // one press: the highlight stands where it stood, a boxful further into
        // the list, which is a page turned rather than a step taken.
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 420.0);
        open_full(&mut prefs);
        let room = prefs.rows_room();
        let rows = prefs.rows_on_offer().len();
        assert!(room * 2 < rows, "{room} rows of {rows}");
        prefs.move_selection(3);
        assert_eq!(prefs.selected(), prefs.rows_on_offer()[3]);
        prefs.page_selection(1);
        assert_eq!(prefs.first(), room);
        assert_eq!(prefs.selected(), prefs.rows_on_offer()[3 + room]);
        prefs.page_selection(-1);
        assert_eq!(prefs.first(), 0);
        assert_eq!(prefs.selected(), prefs.rows_on_offer()[3]);
    }

    #[test]
    fn a_page_at_the_end_goes_to_the_row_the_view_cannot_reach() {
        // The view is already showing the last page, so the press has nowhere to
        // scroll: it means the last setting, and the first one at the other end.
        let mut prefs = dialog();
        // A box tall enough to hold half the list: one page from the top can
        // then reach the end, which is what this test is about.
        prefs.set_viewport(1200.0, 1200.0);
        open_full(&mut prefs);
        let room = prefs.rows_room();
        let rows = prefs.rows_on_offer().len();
        assert!(room * 2 >= rows, "{room} rows of {rows}");
        prefs.page_selection(1);
        assert_eq!(prefs.first(), rows - room);
        prefs.page_selection(1);
        assert_eq!(prefs.first(), rows - room);
        assert_eq!(prefs.selected(), *prefs.rows_on_offer().last().unwrap());
        // Back up: the view turns a page and the highlight keeps the place it
        // held on the screen, which was the last line of the box.
        prefs.page_selection(-1);
        assert_eq!(prefs.first(), 0);
        assert_eq!(prefs.selected(), prefs.rows_on_offer()[room - 1]);
        // With the view already at the top the press is the first row.
        prefs.page_selection(-1);
        assert_eq!(prefs.selected(), Row::Theme);
    }

    #[test]
    fn a_window_shorter_than_the_list_pages_to_the_lit_row() {
        let mut prefs = dialog();
        // A 1080p window at scale one: the box would be 1,408 pixels tall, so it
        // is capped at the window and the rows are paged.
        prefs.set_viewport(1000.0, 1000.0);
        open_full(&mut prefs);
        assert_eq!(prefs.height(), 1000.0);
        // Forty-four rows of the sixty-five fit; the rest are reached by
        // walking,
        // and the lit row stays inside the box rather than scrolling past the
        // frame where nobody can see it.
        assert_eq!(prefs.rows_room(), 44);
        assert_eq!(prefs.first(), 0);
        let rows = prefs.rows_on_offer().len();
        let mut seen = Vec::new();
        for _ in 0..(rows + 5) {
            prefs.move_selection(1);
            seen.push(prefs.first());
        }
        let last = *seen.last().expect("a step");
        assert_eq!(last, rows - prefs.rows_room());
        // The label of the last row is in the body, and the first row's is not.
        prefs.prepare(&mut FontSystem::new());
        // Line by line rather than by substring: "Theme" is the first row's
        // label and the first word of the last row's, so a `contains` would
        // answer yes for both and the test would hold nothing.
        let lines: Vec<&str> = prefs.body_shaped.lines().collect();
        let first = prefs.first();
        let room = prefs.rows_room();
        assert!(
            lines[0].starts_with(prefs.rows_on_offer()[first].label()),
            "the window starts at another row: {}",
            lines[0]
        );
        assert!(
            lines[room - 1].starts_with(prefs.rows_on_offer()[first + room - 1].label()),
            "the window ends at another row: {}",
            lines[room - 1]
        );
        // Home puts it back, which is the same rule the walk down used.
        prefs.move_selection(-(rows as isize));
        assert_eq!(prefs.first(), 0);
        assert_eq!(prefs.selected(), Row::Theme);
    }

    #[test]
    fn a_click_lands_on_the_row_under_it_after_paging() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 1000.0);
        open_full(&mut prefs);
        let (left, top) = prefs.origin();
        let rows_top = top + PADDING + prefs.line_height() * 2.0;
        // The first click is the first row, the second is the row after it.
        assert_eq!(prefs.row_at(left + 20.0, rows_top + 5.0), Some(0));
        assert_eq!(
            prefs.row_at(left + 20.0, rows_top + prefs.line_height() + 5.0),
            Some(1)
        );
        // Walked to the end, the same two pixels are the last two rows on
        // screen, which is the whole point of the offset.
        let rows = prefs.rows_on_offer().len();
        prefs.move_selection(rows as isize);
        let bottom = top + PADDING + (2.0 + prefs.rows_room() as f32 - 1.0) * prefs.line_height();
        assert_eq!(prefs.row_at(left + 20.0, bottom + 5.0), Some(rows - 1));
        // And the blank line under the last row is not a row at all.
        assert_eq!(
            prefs.row_at(left + 20.0, rows_top + prefs.rows_room() as f32 * prefs.line_height() + 5.0),
            None
        );
    }

    #[test]
    fn a_list_belongs_under_the_row_it_belongs_to_after_paging() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 1000.0);
        let mut installed: Vec<crate::i18n::Language> = Vec::new();
        for index in 0..30 {
            installed.push(language(
                &format!("lang{index}.xml"),
                &format!("Language {index:02}"),
            ));
        }
        prefs.set_languages(&installed);
        open_full(&mut prefs);
        // The Language row is near the end of the list, so a paged window draws
        // it at the bottom of the box rather than at its number in `Row::ALL`.
        open_row(&mut prefs, Row::Language);
        prefs.prepare(&mut FontSystem::new());
        let panel = prefs.picker_layout().expect("a panel");
        let (_, top) = prefs.origin();
        let rows_top = top + PADDING + prefs.line_height() * 2.0;
        let drawn = prefs.selected - prefs.first();
        let anchor = rows_top + drawn as f32 * prefs.line_height();
        // The panel is the row's neighbour, above it or below it, and it is in
        // the window either way.
        assert!(panel.top + panel.height <= 1000.0, "{}", panel.top);
        assert!(
            panel.top <= anchor + prefs.line_height() + 1.0
                && panel.top + panel.height >= anchor - 1.0,
            "{} {}",
            panel.top,
            anchor
        );
    }

    #[test]
    fn a_short_window_leaves_the_title_readable() {
        let mut prefs = dialog();
        // The ordinary short window: the rows are paged, so the row a list
        // belongs to is one of the rows on screen and the panel stands under
        // the title rather than over it.
        prefs.set_viewport(1000.0, 300.0);
        let mut installed: Vec<crate::i18n::Language> = Vec::new();
        for index in 0..30 {
            installed.push(language(
                &format!("lang{index}.xml"),
                &format!("Language {index:02}"),
            ));
        }
        prefs.set_languages(&installed);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        prefs.prepare(&mut FontSystem::new());
        assert_eq!(prefs.title_shaped, prefs.title());
        let panel = prefs.picker_layout().expect("a panel");
        assert!(panel.top >= PADDING + prefs.line_height(), "{}", panel.top);
    }

    #[test]
    fn moving_the_highlight_steps_over_the_rule() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        prefs.picker_move(1);
        prefs.picker_move(1);
        prefs.picker_move(1);
        // Past Dark, which is the last built-in: the rule is not a stop.
        let picker = prefs.picker.as_ref().expect("an open list");
        assert_eq!(picker.chosen(), Some(3));
    }

    #[test]
    fn the_highlight_stops_at_both_ends() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        prefs.picker_move(-1);
        assert_eq!(
            prefs.picker.as_ref().expect("an open list").chosen(),
            Some(0)
        );
        // Repeated moves stop on the last entry rather than wrapping.
        for _ in 0..crate::settings::ThemeChoice::ALL.len() + 4 {
            prefs.picker_move(1);
        }
        assert_eq!(
            prefs.picker.as_ref().expect("an open list").chosen(),
            Some(crate::settings::ThemeChoice::ALL.len() - 1)
        );
        // A press that went nowhere says so, so the caller does not repaint a
        // window for a value that did not change.
        assert!(!prefs.picker_move(1));
    }

    #[test]
    fn moving_the_highlight_puts_the_theme_in_force() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        // System is in force and the list opens on it; one step down is Light,
        // and Light is on the window before the list closes.
        assert!(prefs.picker_move(1));
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::Light);
        assert!(prefs.picker_move(1));
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::Dark);
        // And back up, one palette at a time.
        assert!(prefs.picker_move(-1));
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::Light);
    }

    #[test]
    fn choosing_a_theme_applies_it_and_closes_the_list() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        prefs.picker_move(1);
        // The move already previewed Light, so choosing it changes nothing: the
        // list is the thing that closes.
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::Light);
        prefs.picker_choose();
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::Light);
        assert!(!prefs.picker_open());
        // The dialog stays up: choosing a theme is not closing the dialog.
        assert!(prefs.is_open());
    }

    #[test]
    fn choosing_what_is_already_in_force_changes_nothing() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        prefs.picker_choose();
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::System);
        assert!(!prefs.picker_open());
    }

    #[test]
    fn escape_puts_back_the_theme_the_list_opened_on() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        prefs.picker_move(1);
        prefs.picker_move(1);
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::Dark);
        // Escape is the undo of the preview: the theme the list opened on comes
        // back, not the one the highlight happened to stop on.
        assert!(prefs.close_picker());
        assert!(!prefs.picker_open());
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::System);
    }

    #[test]
    fn escape_without_moving_reports_no_preview_to_undo() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        assert!(!prefs.close_picker());
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::System);
    }

    #[test]
    fn choosing_a_language_stores_its_file() {
        let mut prefs = dialog();
        prefs.set_languages(&[language("german.xml", "German")]);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        // English is pinned first, the rule second, German under it.
        assert!(prefs.picker_select(2));
        prefs.picker_choose();
        assert_eq!(prefs.settings().language.as_deref(), Some("german.xml"));
    }

    #[test]
    fn moving_the_highlight_puts_the_language_in_force() {
        let mut prefs = dialog();
        prefs.set_languages(&[
            language("german.xml", "German"),
            language("italian.xml", "Italian"),
        ]);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Language);
        // English is pinned on top with the rule under it, so one step down is
        // German -- and German is in force while the list is still open, which
        // is the point: you read the menus before you settle on them.
        assert!(prefs.picker_move(1));
        assert_eq!(prefs.settings().language.as_deref(), Some("german.xml"));
        assert_eq!(prefs.value(Row::Language), "German");
        assert!(prefs.picker_move(1));
        assert_eq!(prefs.settings().language.as_deref(), Some("italian.xml"));
        // Escape puts back the language the list opened on.
        assert!(prefs.close_picker());
        assert_eq!(prefs.settings().language, None);
        assert_eq!(prefs.value(Row::Language), "English");
    }

    #[test]
    fn choosing_english_clears_the_language() {
        let mut prefs = dialog();
        prefs.set_languages(&[language("italian.xml", "Italian")]);
        prefs.open(&Settings {
            language: Some("italian.xml".to_string()),
            ..Settings::default()
        });
        open_row(&mut prefs, Row::Language);
        assert_eq!(labels(&prefs), ["Italian", "", "English"]);
        assert!(prefs.picker_select(2));
        prefs.picker_choose();
        assert_eq!(prefs.settings().language, None);
        assert_eq!(prefs.value(Row::Language), "English");
    }

    #[test]
    fn a_click_inside_the_panel_picks_the_entry_under_it() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 800.0);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        let (left, top, _, _) = prefs.picker_panel().expect("a panel");
        let x = left + 10.0;
        let y = top + PICKER_PADDING + 1.5 * prefs.line_height();
        assert_eq!(prefs.picker_at(x, y), Some(1));
        assert!(prefs.picker_select(1));
        prefs.picker_choose();
        assert_eq!(prefs.settings().theme, crate::settings::ThemeChoice::Light);
    }

    #[test]
    fn a_click_outside_the_rows_hits_nothing() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 800.0);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        let (left, top, width, _) = prefs.picker_panel().expect("a panel");
        assert_eq!(prefs.picker_at(left - 5.0, top + 10.0), None);
        assert_eq!(prefs.picker_at(left + width + 5.0, top + 10.0), None);
        // The padding above the first row is the panel, but not an entry.
        assert_eq!(prefs.picker_at(left + 10.0, top + 1.0), None);
        assert_eq!(prefs.picker_at(left + 10.0, top + 10.0), Some(0));
    }

    #[test]
    fn a_list_with_no_room_below_opens_above_its_row() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 300.0);
        open_full(&mut prefs);
        // The row's own bottom edge: two lines of title, the rows above it, and
        // the row itself.
        let bottom_of = |prefs: &Preferences, row: Row| {
            let above = Row::ALL.iter().position(|each| *each == row).expect("a row");
            prefs.origin().1 + PADDING + prefs.line_height() * (2.0 + above as f32 + 1.0)
        };
        // The language row is near the bottom, so nothing fits under it in a
        // window this short and the panel goes above.
        open_row(&mut prefs, Row::Language);
        let (_, top, _, height) = prefs.picker_panel().expect("a panel");
        let anchor = bottom_of(&prefs, Row::Language);
        assert!(top + height <= anchor);
        assert!(top + height <= 300.0);
        // And the theme row, with room below, stays under its row instead.
        prefs.close_picker();
        open_row(&mut prefs, Row::Theme);
        let (_, top, _, height) = prefs.picker_panel().expect("a panel");
        let anchor = bottom_of(&prefs, Row::Theme);
        assert!(top >= anchor);
        assert!(top + height <= 300.0);
    }

    #[test]
    fn closing_the_list_leaves_the_dialog_open() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        prefs.close_picker();
        assert!(!prefs.picker_open());
        assert!(prefs.is_open());
        // And a row that holds a value rather than a list opens nothing.
        prefs.set_selected(row_of(Row::Tone));
        assert!(!prefs.open_picker());
    }

    #[test]
    fn only_the_theme_the_language_the_faces_and_the_new_document_rows_open_lists() {
        for row in Row::ALL {
            assert_eq!(
                row.opens_picker(),
                matches!(
                    row,
                    Row::Theme
                        | Row::Language
                        | Row::FontFamily
                        | Row::NewEol
                        | Row::NewEncoding
                        | Row::NewLanguage
                )
            );
        }
    }

    #[test]
    fn the_hint_fits_inside_the_frame() {
        // The frame is sized for its widest line, so a hint that outgrew it
        // would be drawn clipped mid-word.
        let prefs = Preferences::new(Metrics::new(15.0, 20.0), Family::Monospace, 9.0);
        let width = prefs.hint().chars().count() as f32 * prefs.char_width();
        assert!(width + PADDING * 2.0 <= prefs.width());
    }

    #[test]
    fn a_list_over_the_hint_blanks_it() {
        let mut prefs = dialog();
        // A window that holds the whole list: the rows end well above the hint,
        // so the keys stay on screen for as long as the list is short enough.
        prefs.set_viewport(1000.0, prefs.height() + 40.0);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        prefs.prepare(&mut FontSystem::new());
        assert!(prefs.body_shaped.ends_with(&prefs.hint()));
        // Give the window room for the whole list and a list long enough to
        // hang past the bottom of the dialog covers the keys, which are blanked
        // rather than drawn through the panel. The window is the dialog's own
        // height plus its margin, so a dialog that grows a row still fits.
        prefs.set_viewport(1000.0, prefs.height() + 40.0);
        long_list(&mut prefs, Row::Theme, LONG_LIST);
        prefs.prepare(&mut FontSystem::new());
        assert!(!prefs.body_shaped.contains("Esc close"));
        assert!(prefs
            .body_shaped
            .ends_with(&" ".repeat(prefs.hint().chars().count())));
    }

    #[test]
    fn a_list_over_the_hint_carries_the_keys_on_its_own_line() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, prefs.height() + 40.0);
        open_full(&mut prefs);
        long_list(&mut prefs, Row::Theme, LONG_LIST);
        prefs.prepare(&mut FontSystem::new());
        let panel = prefs.picker_layout().expect("a panel");
        assert!(panel.footer);
        assert!(prefs.picker_shaped.ends_with(PICKER_FOOTER));
        // The footer is not an entry: a click on its line chooses nothing, and
        // the last entry is still the last entry.
        let (_, top, width, _) = prefs.picker_panel().expect("a panel");
        let y = top + PICKER_PADDING + panel.rows as f32 * prefs.line_height() + 1.5;
        assert_eq!(prefs.picker_at(prefs.origin().0 + width, y), None);
    }

    #[test]
    fn a_short_list_leaves_the_dialog_hint_on_screen() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 900.0);
        open_full(&mut prefs);
        long_list(&mut prefs, Row::Theme, 6);
        prefs.prepare(&mut FontSystem::new());
        // Six rows end well above the hint, so the panel does not repeat the
        // keys it is not covering.
        let panel = prefs.picker_layout().expect("a panel");
        assert!(!panel.footer);
        assert!(!prefs.picker_shaped.contains("Enter"));
    }

    #[test]
    fn a_covered_value_is_not_drawn() {
        let mut prefs = dialog();
        prefs.set_viewport(1000.0, 800.0);
        open_full(&mut prefs);
        open_row(&mut prefs, Row::Theme);
        prefs.prepare(&mut FontSystem::new());
        // The panel hangs below the theme row, so the rows under it have their
        // values blanked rather than drawn through the list.
        let second = |prefs: &Preferences| {
            prefs
                .body_shaped
                .lines()
                .nth(1)
                .expect("a second line")
                .to_string()
        };
        // The row directly under the theme row, whichever it is: the panel hangs
        // from the first row, so the second line is the one it can cover.
        let row = Row::ALL[1];
        let value = prefs.value(row);
        // The column is measured from the widest label, so it is asked for rather
        // than typed: a longer row elsewhere in the dialog moves it.
        let column = prefs.value_column();
        let blanked = format!(
            "{:<column$}{}",
            row.label(),
            " ".repeat(value.chars().count())
        );
        assert_eq!(second(&prefs), blanked);
        prefs.close_picker();
        prefs.prepare(&mut FontSystem::new());
        assert_eq!(second(&prefs), format!("{:<column$}{value}", row.label()));
    }

    #[test]
    fn the_keymap_can_be_replaced_through_the_dialog() {
        let mut prefs = dialog();
        open_full(&mut prefs);
        let mut keymap = crate::keymap::Keymap::default();
        keymap.set(Action::Save, crate::keymap::Chord::parse("F5").unwrap());
        prefs.set_keymap(keymap.clone());
        assert_eq!(prefs.settings().keymap, keymap);
    }
}
