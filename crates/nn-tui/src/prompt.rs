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

//! The one-line prompt above the status bar.
//!
//! The window has one of these as well, and it is the same widget for every
//! command that wants a line typed before it runs: a label, the text after it,
//! and a caret. `Go to line:` is the one this pass brings, because it is the only
//! command the shell is missing whose answer is a single number; `Open`, `Save
//! As` and `Find in Files` turned out to be rows of the same list rather than
//! three more widgets, which is why the label is a table and the field is not.
//!
//! It is modal while it is up, as the window's is: a letter belongs to the
//! prompt rather than to the document behind it, so a mistyped chord cannot edit
//! a file the reader is not looking at. Escape leaves without doing anything and
//! Enter hands what was typed back to the shell, which is the piece that can open
//! a file and the piece with a status line to answer on. A path that cannot be
//! read, and a line number that is not a number, are the shell's to answer too;
//! keeping that out of here is what lets the field be tested without an editor.

use nn_shared::i18n::Catalog;

use crate::keys::Key;
use crate::palette::Tone;
use crate::screen::Grid;

/// What the prompt is asking for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A path to write the document to.
    SaveAs,
    /// A line number, counted from one.
    GotoLine,
    /// A pattern to search the files around the document for.
    FindInFiles,
    /// A pattern and its replacement, for a search that writes.
    ReplaceInFiles,
    /// Which macro to play: the recording, or one of the saved ones.
    MacroChoice,
    /// How many times to play it, or `all` for as many as it takes.
    MacroRepeat,
    /// Which saved macro to delete, counted the way the menu counts them.
    MacroDelete,
    /// Which saved run command to delete.
    DeleteRunCommand,
    /// The text to write at the caret's column on every selected line.
    ColumnText,
    /// How to number a column: first, step, dec/hex/oct/bin, digits.
    NumberSpec,
    /// Where to write the keymap as a `shortcuts.xml`.
    ExportShortcuts,
    /// Which `shortcuts.xml` to check.
    ValidateShortcuts,
    /// Which `stylers.xml` to take the colours from.
    ImportTheme,
    /// Which Notepad++ configuration directory to take the settings from.
    ImportNotepad,
    /// Which `.wasm` to copy into the plugin folder.
    ImportPlugin,
    /// Which `userDefineLang.xml` to take languages from.
    ImportLanguage,
    /// Where to write the language in front as a document of its own.
    ExportLanguage,
    /// Where to write the theme and the style tables as a `stylers.xml`.
    ExportTheme,
    /// Which session file to open the tabs of.
    LoadSession,
    /// Where to write the open tabs as a session file.
    SaveSessionFile,
    /// Which file to hash, when the digest is of a file rather than of text.
    HashFile,
    /// The text to hash, empty meaning the document in front.
    HashText,
    /// What to split the selected lines on.
    SplitLines,
    /// The new name for the file in front.
    Rename,
    /// The pattern the date and time are written with.
    DateTimeFormat,
    /// The pattern a results list is narrowed to.
    FindInResults,
    /// The URL a Search on Internet asks, with the query where `%s` goes.
    SearchEngine,
    /// The code point to find, in decimal or in `0x` hex.
    FindChar,
    /// A command line for the shell.
    Command,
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

impl Kind {
    /// The label drawn in front of the field, in English.
    fn label(self) -> &'static str {
        match self {
            // The window's own words, down to the lowercased `as`: a reader who
            // has used both front-ends should not have to notice they differ.
            Kind::SaveAs => "Save as:",
            Kind::GotoLine => "Go to line:",
            Kind::FindInFiles => "Find in files:",
            Kind::ReplaceInFiles => "Replace in files:",
            // Two questions, because the reference's dialog asks two: which
            // macro, then how often. `0` is the recording, and the saved ones are
            // counted from one because the Macro menu says `Macro 1`.
            Kind::MacroChoice => "Play which macro (0 = the recording):",
            // `all` rather than a checkbox: the field takes a line of text, so
            // the second answer is a word rather than a second control.
            Kind::MacroRepeat => "Play macro times (a number or `all`):",
            // The Macro menu's own numbering, said out loud, as the window says
            // it: the rows read `Macro 1`, `Macro 2`.
            Kind::MacroDelete => "Delete macro number:",
            // The window's label for the same question.
            Kind::DeleteRunCommand => "Delete run command number:",
            // The window's label for the same question, and the manual's word
            // for the menu row it comes from.
            Kind::Command => "Run:",
            // The window's label, which asks for the text rather than for text and
            // a column: the column is the caret's, so the dialog has one question.
            Kind::ColumnText => "Insert at column:",
            Kind::NumberSpec => "Insert numbers:",
            Kind::ExportShortcuts => "Export to:",
            Kind::ValidateShortcuts => "shortcuts.xml:",
            // The window's words, which say where the colours come from rather
            // than what kind of file it wants.
            Kind::ImportTheme => "Import theme from:",
            // The window's label, which asks for a directory without pretending
            // the answer is always one: either of the three files is taken too.
            Kind::ImportNotepad => "Import from:",
            // The window's label, which says a file is wanted rather than a
            // folder: there is one plugin per file.
            Kind::ImportPlugin => "Import plugin from:",
            // The window's label for the same question: the field is a file,
            // and the row says where the languages it holds land.
            Kind::ImportLanguage => "Import language from:",
            // The other half of the same exchange, in the window's words.
            Kind::ExportLanguage => "Export language to:",
            // The same exchange again, for the theme: the window's label, which
            // asks only where, because the colours are what is on screen.
            Kind::ExportTheme => "Export theme to:",
            // The window's two labels, which say session: a saved session and
            // the one the editor restores are not the same file, and the label
            // is where a reader can tell.
            Kind::LoadSession => "Load session:",
            Kind::SaveSessionFile => "Save session as:",
            // The window's label, which says file rather than text because the
            // other two digest commands already cover the text.
            Kind::HashFile => "Hash file:",
            // The window's dialog asks the same question in its own title: an
            // empty answer is the document, which the label says rather than
            // leaving a reader to guess.
            Kind::HashText => "Text to hash (empty: the document):",
            // The window's four labels, each one a question with one answer.
            Kind::SplitLines => "Split on:",
            Kind::Rename => "Rename to:",
            Kind::DateTimeFormat => "Date time format:",
            // The row's own name, a question mark on its end: it asks for a
            // pattern the same way the find bar's field does.
            Kind::FindInResults => "Find in these results:",
            Kind::SearchEngine => "Search URL:",
            Kind::FindChar => "Character code:",
            // The preferences row's own name, lowercased like the rest of these
            // labels: the field is a path, and the row is what explains it.
            Kind::BackupDirectory => "Backup directory:",
            // The row's own name, lowercased and with a colon like the rest:
            // the field takes characters, not a path.
            Kind::WordCharacters => "Word characters:",
            // The row's own name, lowercased like the rest: the field takes the
            // pairs themselves, spaced.
            Kind::AutoPairs => "Auto-insert pairs:",
            // The row's own name, lowercased like the rest.
            Kind::EdgeColumns => "Vertical edges:",
            // The row's own name again, and the manual's `ext.` spelled out: the
            // field takes one extension, and the label is the only place that
            // can say so.
            Kind::SessionExtension => "Session file extension:",
            // The row's own name once more, for the second of the two fields on
            // that page.
            Kind::WorkspaceExtension => "Workspace file extension:",
            // The window's label again, down to the lowercased words: the field
            // takes the line the row's value shows, `ext mylang word async`.
            Kind::LanguageAdditions => "Language extensions and words:",
        }
    }
}

/// The chord that opens the browser from the Run field, said on its bar.
const BROWSE_HINT: &str = "Ctrl+O browse";

/// The prompt, what it is asking for, and what has been typed.
pub struct Prompt {
    open: Option<Kind>,
    text: String,
    /// Where the next character goes, counted in characters rather than bytes:
    /// the field holds what a reader typed, and a reader counts characters.
    caret: usize,
    /// What was answered, waiting to be read by the shell.
    answer: Option<(Kind, String)>,
    /// Whether `Ctrl+O` was pressed in the Run field, asking for the browser.
    browse: bool,
    catalog: Option<Catalog>,
}

impl Prompt {
    /// A closed prompt with nothing typed.
    pub fn new() -> Self {
        Prompt {
            open: None,
            text: String::new(),
            caret: 0,
            answer: None,
            browse: false,
            catalog: None,
        }
    }

    /// Whether the prompt is up, and the text area owes it a row.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Opens the prompt on `kind`, with an empty field.
    ///
    /// The field starts empty rather than holding the last answer: `Go to line`
    /// is asked again about a different line every time, and a number left over
    /// from the last time is a number the reader has to delete first.
    pub fn open(&mut self, kind: Kind) {
        self.open_with(kind, "");
    }

    /// Opens the prompt with `text` already in the field, the caret after it.
    ///
    /// A path few people can type -- the configuration directory -- is a field
    /// worth filling in, and the window fills this one too: what it asks for is
    /// an edit of a path, not a path from memory.
    pub fn open_with(&mut self, kind: Kind, text: &str) {
        self.open = Some(kind);
        self.text.clear();
        self.text.push_str(text);
        self.caret = self.text.chars().count();
        self.answer = None;
        self.browse = false;
    }

    /// Whether the field asked for the file browser, once.
    ///
    /// The Run field's `...`: the window draws the button at the end of its bar,
    /// and a terminal has no pointer, so the same request is `Ctrl+O` in the
    /// field -- the chord `File > Open` would have had if the field were a
    /// document. Reading clears it, like [`Prompt::take_answer`], so a press
    /// that opened the box cannot open it again a frame later.
    pub fn take_browse(&mut self) -> bool {
        std::mem::take(&mut self.browse)
    }

    /// Puts `text` in the field, replacing it, with the caret after it.
    ///
    /// Used by the browse answer: the chosen program is one word of the line,
    /// and the line is rebuilt rather than edited in place, so the caret goes to
    /// the end where the arguments are typed next.
    pub fn replace(&mut self, text: &str) {
        self.text.clear();
        self.text.push_str(text);
        self.caret = self.text.chars().count();
    }


    /// The field's text, which the browse answer rebuilds around a path.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The answer to a prompt that was just answered, once.
    ///
    /// Reading clears it, so a command that opened a prompt and left it alone
    /// cannot pick up the answer to the one before it.
    pub fn take_answer(&mut self) -> Option<(Kind, String)> {
        self.answer.take()
    }

    /// Closes the prompt without running anything.
    pub fn close(&mut self) {
        self.open = None;
    }

    /// The words the prompt draws, in the language the settings name.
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

    /// Handles a key, answering whether it took it.
    ///
    /// Nothing goes back to the shell while the prompt is up: it is modal, and a
    /// key it does not want is dropped rather than handed on to whatever is
    /// behind it.
    pub fn handle(&mut self, key: Key) -> bool {
        let Some(kind) = self.open else {
            return false;
        };
        match key {
            Key::Escape => self.close(),
            Key::Enter => {
                // The row goes before the command runs, so a command that says
                // something on the bar is not read with the question still above
                // it, and the answer is left for the shell to collect.
                self.close();
                self.answer = Some((kind, self.text.clone()));
            }
            Key::Char(ch) => {
                let at = self.byte_at(self.caret);
                self.text.insert(at, ch);
                self.caret += 1;
            }
            Key::Backspace => {
                if self.caret > 0 {
                    let at = self.byte_at(self.caret - 1);
                    self.text.remove(at);
                    self.caret -= 1;
                }
            }
            Key::Delete => {
                if self.caret < self.text.chars().count() {
                    let at = self.byte_at(self.caret);
                    self.text.remove(at);
                }
            }
            Key::Left => self.caret = self.caret.saturating_sub(1),
            Key::Right => {
                self.caret = (self.caret + 1).min(self.text.chars().count());
            }
            // `Tab` completes the macro name the Run field ends on, which is
            // the only place the twelve of them can be looked up: the window has
            // a pull-down for this list, and the terminal has no pull-downs. Every
            // other prompt has nothing to complete and swallows the key.
            Key::Tab => {
                if kind == Kind::Command {
                    if let Some(done) = nn_core::run::completed(&self.text) {
                        self.caret = done.chars().count();
                        self.text = done;
                    }
                }
            }
            Key::LineStart => self.caret = 0,
            Key::LineEnd => self.caret = self.text.chars().count(),
            // The `...` of the Run dialog. Only that field has one, because it
            // is the only field whose first word is a program the reader would
            // otherwise have to know the path of.
            Key::Ctrl('o') => {
                if kind == Kind::Command {
                    self.browse = true;
                }
            }
            _ => {}
        }
        true
    }

    /// The byte offset of the `index`th character of the field.
    fn byte_at(&self, index: usize) -> usize {
        self.text
            .char_indices()
            .nth(index)
            .map_or(self.text.len(), |(at, _)| at)
    }

    /// Draws the prompt on `row`, edge to edge.
    ///
    /// The field runs to the right-hand edge: a line number is three or four
    /// cells, and the room past it is there for the paths and patterns the same
    /// field will carry later.
    pub fn draw(&self, grid: &mut Grid, row: usize, width: usize) {
        for column in 0..width {
            grid.put(row, column, ' ', Tone::StatusBar);
        }
        let label = self.open.map_or("", |kind| kind.label());
        let at = grid.text(row, 0, self.tr(label), Tone::StatusBar) + 1;
        // The Run field's `...`, said where a terminal can say it: the chord is
        // the only route to the browser, and a key nobody is told about is a key
        // nobody presses. Only that field has one.
        let mut room = width.saturating_sub(at + 1);
        if self.open == Some(Kind::Command) && width >= at + BROWSE_HINT.chars().count() + 2 {
            room -= BROWSE_HINT.chars().count();
            grid.text(
                row,
                width - BROWSE_HINT.chars().count(),
                BROWSE_HINT,
                Tone::StatusBar,
            );
        }
        let field: String = self.text.chars().take(room).collect();
        grid.text(row, at, &field, Tone::StatusBar);
        // The caret, where the next character goes, drawn the way the text area
        // and the find bar draw theirs: one shell, one block.
        let column = at + self.caret.min(room);
        if column < width {
            grid.put(row, column, ' ', Tone::Caret);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types `text` into the open prompt.
    fn type_in(prompt: &mut Prompt, text: &str) {
        for ch in text.chars() {
            prompt.handle(Key::Char(ch));
        }
    }

    #[test]
    fn an_answer_is_handed_back_once_and_keeps_the_kind() {
        let mut prompt = Prompt::new();
        prompt.open(Kind::GotoLine);
        type_in(&mut prompt, "12");
        assert!(prompt.handle(Key::Enter));
        assert!(!prompt.is_open(), "the prompt stayed up after Enter");
        assert_eq!(prompt.take_answer(), Some((Kind::GotoLine, "12".to_string())));
        // Read once: a command that opens a prompt and walks away cannot pick up
        // the answer to the one before it.
        assert_eq!(prompt.take_answer(), None);
        // And opening the next prompt drops any answer left unread.
        prompt.open(Kind::SaveAs);
        type_in(&mut prompt, "notes.txt");
        prompt.handle(Key::Enter);
        prompt.open(Kind::SaveAs);
        assert_eq!(prompt.take_answer(), None);
    }

    #[test]
    fn ctrl_o_asks_for_the_browser_in_the_run_field_and_nowhere_else() {
        let mut prompt = Prompt::new();
        prompt.open(Kind::Command);
        assert!(prompt.handle(Key::Ctrl('o')));
        assert!(prompt.take_browse());
        // Read once, like the answer: a press cannot open the box twice.
        assert!(!prompt.take_browse());
        // No other field has a `...` to press, because no other field's first
        // word is a program.
        for kind in [Kind::GotoLine, Kind::SaveAs, Kind::EdgeColumns] {
            prompt.open(kind);
            prompt.handle(Key::Ctrl('o'));
            assert!(!prompt.take_browse(), "{kind:?} opened a browser");
        }
        // And the answer replaces the field with the caret after it, where the
        // arguments are typed next.
        prompt.open(Kind::Command);
        type_in(&mut prompt, "gcc");
        prompt.replace("/usr/bin/cc -O2");
        type_in(&mut prompt, " x");
        prompt.handle(Key::Enter);
        assert_eq!(
            prompt.take_answer(),
            Some((Kind::Command, "/usr/bin/cc -O2 x".to_string()))
        );
    }

    #[test]
    fn tab_completes_a_macro_name_in_the_run_field_and_nowhere_else() {
        let mut prompt = Prompt::new();
        prompt.open(Kind::Command);
        type_in(&mut prompt, "gcc $(FULL");
        assert!(prompt.handle(Key::Tab));
        // What follows lands after the completed name, so the caret is at the end
        // of the line rather than in front of the name.
        type_in(&mut prompt, " -o x");
        prompt.handle(Key::Enter);
        assert_eq!(
            prompt.take_answer(),
            Some((Kind::Command, "gcc $(FULL_CURRENT_PATH) -o x".to_string()))
        );
        // A field with nothing to complete in it keeps what was typed: only the
        // Run line has twelve names behind it.
        prompt.open(Kind::GotoLine);
        type_in(&mut prompt, "$(FULL");
        prompt.handle(Key::Tab);
        prompt.handle(Key::Enter);
        assert_eq!(
            prompt.take_answer(),
            Some((Kind::GotoLine, "$(FULL".to_string()))
        );
    }

    #[test]
    fn a_prompt_opened_with_a_path_can_be_edited_from_its_end() {
        let mut prompt = Prompt::new();
        prompt.open_with(Kind::ExportShortcuts, "/tmp/shortcuts.xml");
        // Typing lands after the path rather than replacing it: the field is
        // there to be edited, which is the whole reason for filling it in.
        type_in(&mut prompt, "z");
        assert!(prompt.handle(Key::Backspace));
        assert!(prompt.handle(Key::Enter));
        assert_eq!(
            prompt.take_answer(),
            Some((Kind::ExportShortcuts, "/tmp/shortcuts.xml".to_string()))
        );
        // Opening the next one empty leaves it empty, so a path is not carried
        // from a command to the next.
        prompt.open(Kind::ValidateShortcuts);
        prompt.handle(Key::Enter);
        assert_eq!(
            prompt.take_answer(),
            Some((Kind::ValidateShortcuts, String::new()))
        );
    }

    #[test]
    fn escape_answers_nothing_at_all() {
        let mut prompt = Prompt::new();
        prompt.open(Kind::SaveAs);
        type_in(&mut prompt, "/tmp/x.txt");
        assert!(prompt.handle(Key::Escape));
        assert!(!prompt.is_open());
        assert_eq!(prompt.take_answer(), None);
    }

    #[test]
    fn the_field_takes_the_editing_keys_and_nothing_goes_back_to_the_shell() {
        let mut prompt = Prompt::new();
        prompt.open(Kind::SaveAs);
        // A chord is dropped rather than handed on: the prompt is modal.
        assert!(prompt.handle(Key::Ctrl('q')));
        assert!(prompt.is_open(), "a chord closed the prompt");
        type_in(&mut prompt, "123");
        assert_eq!(prompt.text, "123");
        // A character is inserted where the caret is, not always at the end.
        prompt.handle(Key::Left);
        prompt.handle(Key::Left);
        type_in(&mut prompt, "9");
        assert_eq!(prompt.text, "1923");
        prompt.handle(Key::LineStart);
        prompt.handle(Key::Delete);
        assert_eq!(prompt.text, "923");
        prompt.handle(Key::LineEnd);
        prompt.handle(Key::Backspace);
        assert_eq!(prompt.text, "92");
        // A key the field has no use for is swallowed rather than passed on.
        assert!(prompt.handle(Key::PageDown));
        assert_eq!(prompt.text, "92");
    }

    #[test]
    fn the_label_and_the_caret_hold_their_places_on_the_row() {
        let mut prompt = Prompt::new();
        prompt.open(Kind::GotoLine);
        type_in(&mut prompt, "42");
        let row = drawn(&prompt, 20);
        assert!(row.starts_with("Go to line: 42"), "{row:?}");
        assert_eq!(row.len(), 20, "{row:?}");
        // The caret is a space of its own, one past the number, and the row is
        // painted to its last cell so nothing of the frame behind shows through.
        assert_eq!(&row[12..], "42      ", "{row:?}");
        // Each kind asks its own question, in the window's words.
        for (kind, label) in [
            (Kind::SaveAs, "Save as:"),
            (Kind::GotoLine, "Go to line:"),
            (Kind::MacroChoice, "Play which macro (0 = the recording):"),
            (Kind::MacroRepeat, "Play macro times (a number or `all`):"),
            (Kind::ColumnText, "Insert at column:"),
            (Kind::NumberSpec, "Insert numbers:"),
        ] {
            prompt.open(kind);
            // As wide as the question, because a row is painted to its own width
            // and two of these ask more than twenty cells' worth.
            let width = label.chars().count() + 4;
            assert!(drawn(&prompt, width).starts_with(label), "{kind:?}");
        }
    }

    /// The prompt's row, as a string.
    fn drawn(prompt: &Prompt, width: usize) -> String {
        let mut grid = Grid::new(width, 1);
        prompt.draw(&mut grid, 0, width);
        (0..width).map(|column| grid.get(0, column).ch).collect()
    }
}
