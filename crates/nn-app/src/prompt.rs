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

//! The path prompt.
//!
//! Open and Save As need a filename, and a desktop file chooser is a large
//! dependency for one text field. This is a single-line bar that appears under
//! the tab strip, takes a path, and reports it back. It is deliberately modal:
//! while it is open the editor does not receive keystrokes.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use glyphon::{TextArea, TextBounds};

use crate::findbar::TextField;
use crate::i18n::Catalog;
use crate::quad::QuadRenderer;
use crate::theme::{Theme, ToGpu};

/// What the prompt is asking for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    /// Read a file into a new tab.
    Open,
    /// Write the active tab to a path.
    SaveAs,
    /// Move the caret to a line number.
    GotoLine,
    /// Split lines on a delimiter.
    SplitLines,
    /// Search a directory tree.
    FindInFiles,
    /// A pattern and its replacement, for a search that writes to every file.
    ReplaceInFiles,
    /// Search every root of every project.
    FindInProjects,
    /// Read a Notepad++ installation's configuration.
    ImportNotepad,
    /// Write the keymap as a Notepad++ `shortcuts.xml`.
    ExportShortcuts,
    /// Text to insert at the caret's column on every selected line.
    ColumnText,
    /// How to number a column: first, step, dec/hex/oct/bin, digits.
    NumberSpec,
    /// A command line to run.
    Run,
    /// Write a copy of the active tab to a path, leaving the tab where it is.
    SaveCopyAs,
    /// Rename the active tab's file on disk.
    Rename,
    /// Read a session file.
    LoadSession,
    /// Write a session file.
    SaveSession,
    /// Adopt a directory as the workspace root.
    OpenFolderAsWorkspace,
    /// A `strftime` pattern for "Date Time (customized)".
    DateTimeFormat,
    /// The pattern a results list is narrowed to.
    FindInResults,
    /// The URL template a "Search on Internet" uses.
    SearchEngine,
    /// A file to hash.
    HashFile,
    /// A `shortcuts.xml` to check.
    ValidateShortcuts,
    /// Which macro to play: the recording, or one of the saved ones.
    MacroChoice,
    /// How many times to play it, or `all` for as many as it takes.
    MacroRepeat,
    /// Which saved macro to delete, counted the way the menu counts them.
    MacroDelete,
    /// Which saved run command to delete.
    DeleteRunCommand,
    /// A code point to find.
    FindChar,
    /// A `stylers.xml` to take the colours from.
    ImportTheme,
    /// A plugin file to copy into the plugins directory.
    ImportPlugin,
    /// The languages in a `userDefineLang.xml` that came from elsewhere.
    ImportLanguage,
    /// Where to write the language in front as a document of its own.
    ExportLanguage,
    /// Where to write the theme and the style tables as a `stylers.xml`.
    ExportTheme,
    /// Where backups go instead of beside the file.
    BackupDirectory,
    /// The characters added to the default word-character list.
    WordCharacters,
    /// The brackets and quotes that close themselves as they are typed.
    AutoPairs,
    /// The character columns the vertical edges stand at.
    EdgeColumns,
    /// The extension whose files are loaded as sessions rather than shown.
    SessionExtension,
    /// The extension whose files are loaded as workspaces rather than shown.
    WorkspaceExtension,
    /// The extensions and words the user adds to the language in front.
    LanguageAdditions,
}

impl PromptKind {
    /// Every kind, in the order the enum declares them.
    ///
    /// The coverage test walks this: a kind added without a translation is a
    /// prompt that asks its question in English.
    pub const ALL: [PromptKind; 39] = [
        PromptKind::Open,
        PromptKind::SaveAs,
        PromptKind::GotoLine,
        PromptKind::SplitLines,
        PromptKind::FindInFiles,
        PromptKind::ReplaceInFiles,
        PromptKind::FindInProjects,
        PromptKind::ImportNotepad,
        PromptKind::ExportShortcuts,
        PromptKind::ColumnText,
        PromptKind::NumberSpec,
        PromptKind::Run,
        PromptKind::SaveCopyAs,
        PromptKind::Rename,
        PromptKind::LoadSession,
        PromptKind::SaveSession,
        PromptKind::OpenFolderAsWorkspace,
        PromptKind::DateTimeFormat,
    PromptKind::FindInResults,
        PromptKind::SearchEngine,
        PromptKind::HashFile,
        PromptKind::ValidateShortcuts,
        PromptKind::MacroChoice,
        PromptKind::MacroRepeat,
        PromptKind::MacroDelete,
        PromptKind::DeleteRunCommand,
        PromptKind::FindChar,
        PromptKind::ImportTheme,
        PromptKind::ImportPlugin,
        PromptKind::ImportLanguage,
        PromptKind::ExportLanguage,
        PromptKind::ExportTheme,
        PromptKind::BackupDirectory,
        PromptKind::WordCharacters,
        PromptKind::AutoPairs,
        PromptKind::EdgeColumns,
        PromptKind::SessionExtension,
        PromptKind::WorkspaceExtension,
        PromptKind::LanguageAdditions,
    ];

    /// The label shown before the field.
    fn label(self) -> &'static str {
        match self {
            PromptKind::Open => "Open:",
            PromptKind::SaveAs => "Save as:",
            PromptKind::GotoLine => "Go to line:",
            PromptKind::SplitLines => "Split on:",
            PromptKind::FindInFiles => "Find in files:",
            PromptKind::ReplaceInFiles => "Replace in files:",
            PromptKind::FindInProjects => "Find in projects:",
            PromptKind::ImportNotepad => "Import from:",
            PromptKind::ExportShortcuts => "Export to:",
            PromptKind::ColumnText => "Insert at column:",
            PromptKind::NumberSpec => "Insert numbers:",
            PromptKind::Run => "Run:",
            PromptKind::SaveCopyAs => "Save a copy as:",
            PromptKind::Rename => "Rename to:",
            PromptKind::LoadSession => "Load session:",
            PromptKind::SaveSession => "Save session as:",
            PromptKind::OpenFolderAsWorkspace => "Folder:",
            PromptKind::DateTimeFormat => "Date time format:",
            PromptKind::FindInResults => "Find in these results:",
            PromptKind::SearchEngine => "Search URL:",
            PromptKind::HashFile => "Hash file:",
            PromptKind::ValidateShortcuts => "shortcuts.xml:",
            // Two questions, because the reference's dialog asks two: which
            // macro, then how often. `0` is the recording, and the saved ones are
            // counted from one because the Macro menu says `Macro 1`.
            PromptKind::MacroChoice => "Play which macro (0 = the recording):",
            // `all` rather than a checkbox: the field takes a line of text, so
            // the second answer is a word rather than a second control.
            PromptKind::MacroRepeat => "Play macro times (a number or `all`):",
            // The Macro menu's own numbering, said out loud: the rows read
            // `Macro 1`, `Macro 2`, so the answer is one of those numbers.
            PromptKind::MacroDelete => "Delete macro number:",
            // The Run menu's saved rows are labelled with the command itself, so
            // the question is which of them rather than which name.
            PromptKind::DeleteRunCommand => "Delete run command number:",
            PromptKind::FindChar => "Character code:",
            PromptKind::ImportTheme => "Import theme from:",
            PromptKind::ImportPlugin => "Import plugin from:",
            // The row's own words, lowercased like the rest of these labels:
            // the field is a file, and the row says where it lands.
            PromptKind::ImportLanguage => "Import language from:",
            // The other half of the same exchange: the language in front is
            // what gets written, so the only question is where.
            PromptKind::ExportLanguage => "Export language to:",
            // Where the file goes, the same question the import asks in reverse:
            // the theme is whatever is on screen, so only the destination is
            // unknown.
            PromptKind::ExportTheme => "Export theme to:",
            // The preferences row's own name, lowercased like the rest of these
            // labels: the field is a path, and the row is what explains it.
            PromptKind::BackupDirectory => "Backup directory:",
            // The row's own name, lowercased and with a colon like the rest:
            // the field takes the characters themselves, not a path.
            PromptKind::WordCharacters => "Word characters:",
            // The row's own name, lowercased like the rest: the field takes the
            // pairs themselves, spaced.
            PromptKind::AutoPairs => "Auto-insert pairs:",
            // The row's own name, lowercased like the rest: the field takes
            // columns, spaced, and an empty answer is no edge at all.
            PromptKind::EdgeColumns => "Vertical edges:",
            // The row's own name again, and the manual's `ext.` spelled out: the
            // field takes one extension, and the label is the only place that
            // can say so.
            PromptKind::SessionExtension => "Session file extension:",
            // The row's own name once more, for the second of the two fields on
            // that page.
            PromptKind::WorkspaceExtension => "Workspace file extension:",
            // The row's own name, lowercased like the rest, and the suffix of
            // the file rather than its whole name: the field takes the words
            // the row's value shows, `ext mylang word async`.
            PromptKind::LanguageAdditions => "Language extensions and words:",
        }
    }
}

/// The `...` beside the Run field, drawn in the button's box.
const BROWSE_DOTS: &str = "...";

/// How many characters wide that box is: the three dots and half a character of
/// room on each side, so a click on the button is a click meant for it.
const BROWSE_COLUMNS: f32 = 4.0;

/// A modal single-line path prompt.
pub struct PromptBar {
    kind: PromptKind,
    field: TextField,
    label: Buffer,
    /// The `...` beside the Run field, shaped once.
    dots: Buffer,
    dots_shaped: bool,
    /// The text currently shaped into `label`, so a reshape is skipped when
    /// neither the kind nor the language changed.
    label_shaped: String,
    /// The localization the label is drawn from.
    catalog: Option<Catalog>,
    open: bool,
    metrics: Metrics,
    family: Family<'static>,
    char_width: f32,
}

impl PromptBar {
    /// Every label a prompt can draw, for the coverage test.
    pub fn labels() -> Vec<&'static str> {
        PromptKind::ALL.iter().map(|kind| kind.label()).collect()
    }

    /// Builds a closed prompt.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        let mut label = Buffer::new_empty(metrics);
        label.set_size(None, None);
        label.set_text("", &Attrs::new().family(family), Shaping::Basic, None);
        let mut dots = Buffer::new_empty(metrics);
        dots.set_size(None, None);
        dots.set_text("", &Attrs::new().family(family), Shaping::Basic, None);
        Self {
            kind: PromptKind::Open,
            field: TextField::new(metrics, family),
            label,
            dots,
            dots_shaped: false,
            label_shaped: String::new(),
            catalog: None,
            open: false,
            metrics,
            family,
            char_width,
        }
    }

    /// Rebuilds the bar at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        // Everything in this widget that is counted in characters -- a tab's
        // width, the column a value starts in, the box around a row -- is
        // measured with `char_width`, so the width has to grow with the text or
        // the box stays the size the window opened at and the labels run out of
        // it.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.label.set_metrics(metrics);
        self.dots.set_metrics(metrics);
    }

    /// Swaps in a localization, or clears it with `None`.
    pub fn set_catalog(&mut self, catalog: Option<Catalog>) {
        self.catalog = catalog;
    }

    /// The label this prompt asks with, in the current language.
    fn label_text(&self) -> String {
        match &self.catalog {
            Some(catalog) => catalog.tr(self.kind.label()).to_string(),
            None => self.kind.label().to_string(),
        }
    }

    /// Opens the prompt with `initial` in the field.
    pub fn open(&mut self, kind: PromptKind, initial: &str) {
        self.kind = kind;
        self.field.set_text(initial);
        self.open = true;
    }

    /// Closes the prompt.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Whether the prompt is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// What the prompt is asking for.
    pub fn kind(&self) -> PromptKind {
        self.kind
    }

    /// The path typed so far.
    pub fn text(&self) -> &str {
        self.field.text()
    }

    /// Replaces what is in the field, the caret after it.
    ///
    /// `Tab` completing a macro name is the one caller: the name is not typed a
    /// character at a time, it is put in place whole.
    pub fn set(&mut self, text: &str) {
        self.field.set_text(text);
        self.field.end();
    }

    /// The height the prompt occupies.
    pub fn height(&self, line_height: f32, padding: f32) -> f32 {
        if !self.open {
            return 0.0;
        }
        line_height + 2.0 * padding
    }

    /// Rebuilds the shaped label and field.
    pub fn prepare(&mut self, font_system: &mut FontSystem) {
        if !self.open {
            return;
        }
        let text = self.label_text();
        if text != self.label_shaped {
            self.label.set_text(
                &text,
                &Attrs::new().family(self.family),
                Shaping::Basic,
                None,
            );
            self.label.shape_until_scroll(font_system, false);
            self.label_shaped = text;
        }
        if self.has_browse() && !self.dots_shaped {
            self.dots.set_text(
                BROWSE_DOTS,
                &Attrs::new().family(self.family),
                Shaping::Basic,
                None,
            );
            self.dots.shape_until_scroll(font_system, false);
            self.dots_shaped = true;
        }
        self.field.refresh(font_system, self.family);
    }

    /// Whether the bar carries the `...` at its right end.
    ///
    /// Only the Run field does: it is the only one whose first word is a program
    /// whose path a reader would otherwise have to know by heart. Every other
    /// field asks for a number, a pattern or a folder this editor already knows.
    pub fn has_browse(&self) -> bool {
        self.open && self.kind == PromptKind::Run
    }

    /// The `...` button's rectangle, `(left, top, width, height)`, in a bar of
    /// `width` pixels starting at `top`.
    ///
    /// One place, so the drawing and the hit test cannot disagree: the button is
    /// `BROWSE_COLUMNS` characters wide and stands one padding inside the right
    /// edge, which is where the bar's own margin is.
    fn browse_rect(
        &self,
        width: f32,
        top: f32,
        line_height: f32,
        padding: f32,
    ) -> (f32, f32, f32, f32) {
        let w = BROWSE_COLUMNS * self.char_width;
        (width - w - padding, top + padding / 2.0, w, line_height)
    }

    /// Whether a point is on the `...`.
    pub fn browse_at(
        &self,
        x: f32,
        y: f32,
        width: f32,
        top: f32,
        line_height: f32,
        padding: f32,
    ) -> bool {
        if !self.has_browse() {
            return false;
        }
        let (left, top, w, h) = self.browse_rect(width, top, line_height, padding);
        x >= left && x < left + w && y >= top && y < top + h
    }


    /// The x pixel where the field begins.
    fn field_left(&self, padding: f32) -> f32 {
        padding + self.label_text().chars().count() as f32 * self.char_width + self.char_width
    }

    /// Queues the bar background, its border, and the caret.
    pub fn push_quads(
        &self,
        quads: &mut QuadRenderer,
        width: f32,
        top: f32,
        line_height: f32,
        padding: f32,
        theme: &Theme,
    ) {
        if !self.open {
            return;
        }
        let height = self.height(line_height, padding);
        quads.push(
            0.0,
            top,
            width,
            height,
            theme.bar_background.to_linear(),
        );
        quads.push(0.0, top, width, 1.0, theme.bar_border.to_linear());
        quads.push(
            0.0,
            top + height - 1.0,
            width,
            1.0,
            theme.bar_border.to_linear(),
        );

        if self.has_browse() {
            let (left, top, w, h) = self.browse_rect(width, top, line_height, padding);
            quads.push(left, top, w, h, theme.menu_hover.to_linear());
            quads.push(left, top, w, 1.0, theme.bar_border.to_linear());
            quads.push(left, top + h - 1.0, w, 1.0, theme.bar_border.to_linear());
            quads.push(left, top, 1.0, h, theme.bar_border.to_linear());
            quads.push(left + w - 1.0, top, 1.0, h, theme.bar_border.to_linear());
        }
        let caret_x = self.field_left(padding) + self.field.caret() as f32 * self.char_width;
        quads.push(
            caret_x,
            top + padding,
            2.0,
            line_height,
            theme.caret.to_linear(),
        );
    }

    /// The text areas of the label and the field.
    pub fn text_areas<'a>(
        &'a self,
        width: f32,
        top: f32,
        line_height: f32,
        padding: f32,
        theme: &Theme,
    ) -> Vec<TextArea<'a>> {
        if !self.open {
            return Vec::new();
        }
        let height = self.height(line_height, padding);
        let bounds = TextBounds {
            left: 0,
            top: top as i32,
            right: width as i32,
            bottom: (top + height) as i32,
        };
        vec![
            TextArea {
                buffer: &self.label,
                left: padding,
                top: top + padding,
                scale: 1.0,
                bounds,
                default_color: theme.bar_label.to_cosmic(),
                custom_glyphs: &[],
            },
            TextArea {
                buffer: self.field.buffer(),
                left: self.field_left(padding),
                top: top + padding,
                scale: 1.0,
                bounds,
                default_color: theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            },
            TextArea {
                buffer: &self.dots,
                left: if self.has_browse() {
                    self.browse_rect(width, top, line_height, padding).0 + self.char_width * 0.5
                } else {
                    width
                },
                top: top + padding,
                scale: 1.0,
                bounds,
                default_color: theme.menu_text.to_cosmic(),
                custom_glyphs: &[],
            },
        ]
    }

    /// Inserts a character at the caret.
    pub fn insert_char(&mut self, c: char) {
        self.field.insert(c);
    }

    /// Deletes the character before the caret.
    pub fn backspace(&mut self) {
        self.field.backspace();
    }

    /// Deletes the character after the caret.
    pub fn delete(&mut self) {
        self.field.delete();
    }

    /// Moves the caret left.
    pub fn left(&mut self) {
        self.field.left();
    }

    /// Moves the caret right.
    pub fn right(&mut self) {
        self.field.right();
    }

    /// Moves the caret to the start.
    pub fn home(&mut self) {
        self.field.home();
    }

    /// Moves the caret to the end.
    pub fn end(&mut self) {
        self.field.end();
    }

    /// The metrics the prompt was built with.
    pub fn metrics(&self) -> Metrics {
        self.metrics
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> PromptBar {
        PromptBar::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    #[test]
    fn a_closed_prompt_takes_no_space() {
        assert_eq!(prompt().height(20.0, 8.0), 0.0);
    }

    #[test]
    fn an_open_prompt_is_one_row_tall() {
        let mut p = prompt();
        p.open(PromptKind::Open, "");
        assert_eq!(p.height(20.0, 8.0), 36.0);
    }

    #[test]
    fn opening_prefills_the_field() {
        let mut p = prompt();
        p.open(PromptKind::SaveAs, "/tmp/a.txt");
        assert_eq!(p.text(), "/tmp/a.txt");
        assert_eq!(p.kind(), PromptKind::SaveAs);
    }

    #[test]
    fn typing_appends_at_the_caret() {
        let mut p = prompt();
        p.open(PromptKind::Open, "/tmp/");
        p.insert_char('x');
        assert_eq!(p.text(), "/tmp/x");
    }

    #[test]
    fn only_the_run_field_carries_the_dots_and_they_are_where_the_hit_test_says() {
        let mut p = prompt();
        p.open(PromptKind::Run, "gcc -O2");
        assert!(p.has_browse());
        // One place for the drawing and the hit test: the box is the last four
        // characters of the bar, one padding in.
        let width = 600.0;
        let (left, top, _, h) = p.browse_rect(width, 40.0, 20.0, 8.0);
        assert_eq!(left, width - 4.0 * p.char_width - 8.0);
        assert!(p.browse_at(left + 2.0, top + h / 2.0, width, 40.0, 20.0, 8.0));
        assert!(!p.browse_at(left - 4.0, top + h / 2.0, width, 40.0, 20.0, 8.0));
        assert!(!p.browse_at(left + 2.0, top + h + 4.0, width, 40.0, 20.0, 8.0));
        // A field that asks for a number or a folder has no `...`: nothing on it
        // is a program, so nothing needs browsing for.
        for kind in [
            PromptKind::Open,
            PromptKind::SaveAs,
            PromptKind::GotoLine,
            PromptKind::EdgeColumns,
        ] {
            p.open(kind, "");
            assert!(!p.has_browse(), "{kind:?} has a browse button");
            assert!(!p.browse_at(left + 2.0, top + h / 2.0, width, 40.0, 20.0, 8.0));
        }
        // And a closed bar has none whatever it was last asking.
        p.open(PromptKind::Run, "");
        p.close();
        assert!(!p.has_browse());
    }

    #[test]
    fn set_replaces_the_field_and_leaves_the_caret_after_it() {
        let mut p = prompt();
        p.open(PromptKind::Run, "gcc $(FULL");
        p.set("gcc $(FULL_CURRENT_PATH)");
        assert_eq!(p.text(), "gcc $(FULL_CURRENT_PATH)");
        // Typing lands after the completed name rather than in front of it.
        p.insert_char(' ');
        assert_eq!(p.text(), "gcc $(FULL_CURRENT_PATH) ");
    }

    #[test]
    fn backspace_removes_the_last_character() {
        let mut p = prompt();
        p.open(PromptKind::Open, "abc");
        p.backspace();
        assert_eq!(p.text(), "ab");
    }

    #[test]
    fn closing_hides_the_prompt() {
        let mut p = prompt();
        p.open(PromptKind::Open, "");
        p.close();
        assert!(!p.is_open());
        assert_eq!(p.height(20.0, 8.0), 0.0);
    }

    #[test]
    fn prepare_shapes_the_label_for_the_current_kind() {
        let mut p = prompt();
        assert_eq!(p.label_shaped, "");
        p.open(PromptKind::Open, "");
        p.prepare(&mut FontSystem::new());
        assert_eq!(p.label_shaped, "Open:");
        assert_eq!(p.kind.label(), "Open:");
    }

    #[test]
    fn prepare_reshapes_when_the_kind_changes() {
        let mut p = prompt();
        p.open(PromptKind::Open, "");
        p.prepare(&mut FontSystem::new());
        p.open(PromptKind::GotoLine, "");
        p.prepare(&mut FontSystem::new());
        assert_eq!(p.label_shaped, "Go to line:");
        assert_eq!(p.kind.label(), "Go to line:");
    }

    #[test]
    fn every_kind_has_a_label_ending_in_a_colon() {
        // The label is the only thing that says what the field wants, so a kind
        // added without one would open a blank bar.
        for kind in PromptKind::ALL {
            let label = kind.label();
            assert!(!label.is_empty(), "for {kind:?}");
            assert!(label.ends_with(':'), "for {kind:?}: {label:?}");
        }
    }
}
