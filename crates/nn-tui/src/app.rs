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

//! One document, drawn in cells, with a caret and a status bar.
//!
//! Everything an editor does with text -- the caret, the motions, the undo
//! history, the auto-indent, the lexers -- belongs to `nn-core`, and this module
//! does not reimplement any of it. What it owns is the shape of the picture: how
//! many columns the gutter takes, which lines are on screen, where the caret
//! lands once a tab has been expanded, and what the bar at the bottom says.
//!
//! [`App::draw`] is a pure function of that state onto a [`Grid`], so the whole
//! of the layout can be tested without a terminal: the tests here open
//! documents, press keys and read cells back.

use std::ops::Range;
use std::path::{Path, PathBuf};

use nn_core::hash::Hash;
use nn_core::paths::absolute;
use nn_core::plugin::Context;
use nn_core::wasm::abi::Notify;
use nn_core::{
    parse_query, path_prefix, split_replacement, Document, Editor, Encoding,
    EolMode, FindInFiles, Repeat, Typed, Highlighter, Macro, Motion,
    Find as FindStep, Step as Recorded, Tree, UdlSet, Which, MAX_CANDIDATES,
};
use nn_shared::action::{Action, WindowSort};
use nn_shared::completion::{
    api_items, ends_word_at, function_items_with_api, path_items, pooled_items, prefix_at,
    vocabulary_items_of, word_items_of,
    CompletionMode,
};
use nn_shared::group::fresh_group;
use nn_shared::language::Language;
use nn_shared::host::{KeepTabs, ReadScope, TabAt, TabMove};
use nn_shared::marks::{self, Lines};
use nn_shared::nppconfig;
use nn_shared::runlog;
use nn_shared::i18n::Catalog;
use nn_shared::keymap::{Chord, KeyName, Keymap};
use nn_shared::results::{files_noun, hits_noun};
use nn_shared::saveas::with_extension;
use nn_shared::session::{Session, SessionTab, TabView};
use nn_shared::settings::{CurrentLine, FileStatus, LargeFeature, Settings};
use nn_shared::tabcolour::TabColour;
use unicode_width::UnicodeWidthChar;

use crate::about::About as AboutBox;
use crate::browser::{Browser, Step as BrowseStep};
use crate::charset::{Charset, Step as CharsetStep};
use crate::complete::{Completion, Step as CompleteStep};
use crate::confirm::{Confirm, Step as ConfirmStep};
use crate::docs::Docs;
use crate::find::Find;
use crate::keys::{Erase, Key};
use crate::menus::Menus;
use crate::stripmenu::StripMenu;
use crate::paramhint::ParamHint;
use crate::palette::{self, Palette, Tone};
use crate::picker::{Picker, Step as PickerStep};
use crate::playground::Playground;
use crate::plugins::Plugins;
use crate::pluginpanel::PluginPanels;
use crate::prefs::Prefs;
use crate::prompt::{Kind as PromptKind, Prompt};
use crate::changelog::{ChangeHistory, Margin, Status, Step as HistoryStep};
use crate::results::{Results, Step};
use crate::screen::Grid;
use crate::split::{self, Rect, Split};
use crate::shortcuts::{chord_of, Shortcuts};
use crate::styles::{Changed, Styles};
use crate::udl::Udl;
use crate::symbols::Symbols;
use crate::workspace::Workspace;

/// How long the loop waits for a key before drawing again, at rest.
pub const TICK_MS: i32 = 200;

/// How long the loop sleeps while a command is out: five wake-ups a second, for
/// as long as one is running, is nothing beside a compiler's own work.
pub const RUNNING_TICK_MS: i32 = 50;

/// How long the loop sleeps while ghost typing is still arriving.
///
/// The fastest speed is a hundred characters a frame at sixty frames a second, so
/// sixteen milliseconds is what the switch means; `Fast` spends most of a frame
/// owed a fraction of a character and types two or three.
pub const GHOST_TICK_MS: i32 = 16;

/// Lines a tab colours when it is built, before any frame has asked for one.
///
/// Deeper than the tallest terminal anybody reads on, and cheap enough that a
/// document of any size pays for it once: 300 lines is well under a millisecond,
/// where the whole of a 19.6 MB file was 906 ms of a still frame.
const FIRST_PAGE_LINES: usize = 300;

/// The furniture around the text, worked out once per frame.
///
/// The text area itself is a [`Viewport`], of which a split window has two. What
/// is left here is what they share: the tree down the left edge, the list above
/// the status bar, and the row the prompt or the find bar takes. The bar is the
/// last row, and the find bar -- when it is up -- takes the one above it, so the
/// row the text stops on is one number: the highest of the three.
#[derive(Debug, Clone, Copy)]
struct Layout {
    /// Columns the workspace panel takes at the left edge, nought when it is
    /// down. Every pane's gutter is counted after it.
    dock: usize,
    /// The list above the status bar -- the search results, or the function
    /// list, whichever is up, and never both: the row it starts on, and how many
    /// rows it has, its header included.
    list: Option<(usize, usize)>,
    /// The first row of the strip above the status line, while anything is up:
    /// the prompt, or the find bar with its replacement row.
    bar_row: Option<usize>,
    /// The row the bar is drawn on.
    status_row: usize,
}

/// What drawing one line gave the frame: how many rows it took, and the cell
/// the caret was drawn on, when the caret is on that line at all.
#[derive(Debug, Clone, Copy)]
struct Drawn {
    rows: usize,
    caret: Option<(usize, usize)>,
}

impl Layout {
    /// The first row below the text: the find bar, the list, or the bar.
    ///
    /// Whichever of them starts highest, because the three stack upwards from the
    /// status row and the text stops at the first of them.
    fn bottom(self) -> usize {
        let bar = self.bar_row.unwrap_or(self.status_row);
        match self.list {
            Some((top, _)) => top.min(bar),
            None => bar,
        }
    }

}

/// The text area of one pane: where it is on the screen, and what of the document
/// it is looking at.
///
/// A window that is not split has one of these filling everything between the
/// strip and the bar. The split view gives it two, side by side or stacked, each
/// with its own scroll and its own caret -- which is why the text area is a value
/// passed down rather than a handful of fields on the shell: nothing in the
/// drawing code may reach for "the" scroll, because there is one per pane.
#[derive(Debug, Clone, Copy)]
struct Viewport {
    /// The first row of text.
    top: usize,
    /// The first row below it.
    bottom: usize,
    /// The column the line numbers start at, which is the dock's right edge.
    gutter: usize,
    /// The column the text starts at: the gutter's right edge.
    left: usize,
    /// Columns left for the text.
    cols: usize,
    /// The first line on screen.
    scroll_line: usize,
    /// The first display column of the text area on screen.
    scroll_col: usize,
    /// With wrapping on, the segments of [`Viewport::scroll_line`] above the
    /// screen.
    scroll_seg: usize,
}

/// Whether `ch` is drawn as a box under the two Show Symbol rows that ask for
/// one.
///
/// The window's rule, kept as it is written there: "show non-printing" boxes any
/// control character, tab and the two line breaks aside, and "show control
/// characters" boxes the three separators a document can hold. The C1 line break
/// is both, which is why the second test does not exclude it from the first: a
/// character that answers both rows is a character the reader asked about twice.
fn boxed_mark(ch: char, non_printing: bool, control_chars: bool) -> bool {
    if ch == '\t' || ch == '\n' || ch == '\r' {
        return false;
    }
    if control_chars && matches!(ch, '\u{2028}' | '\u{2029}' | '\u{85}') {
        return true;
    }
    non_printing && ch.is_control()
}

/// The tone a change-history bar is drawn in.
///
/// The colours are `nn_shared::changelog`'s; this is only where a cell grid keeps
/// them, which is the palette's list of tones.
fn status_tone(status: Status) -> Tone {
    match status {
        Status::Modified => Tone::ChangeModified,
        Status::Saved => Tone::ChangeSaved,
        Status::RevertedToModified => Tone::ChangeRevertedModified,
        Status::RevertedToOriginal => Tone::ChangeRevertedOriginal,
        Status::Untouched => Tone::Gutter,
    }
}

/// The columns a line number takes: the digits of the longest, then the two
/// margin cells a bookmark and a fold are drawn in, the plugin's mark when the
/// document carries one, and the change-history cell last when that column is
/// switched on.
///
/// The order is the window's, and Notepad++'s: the number, the plugin's mark
/// against it, the bookmarks, the folds, then the change history against the
/// text. The plugin's cell is the one that comes and goes: a document with no
/// plugin marks in it gives the column back rather than leaving a blank one, so
/// an installation with no plugins draws exactly the gutter it always drew.
fn gutter_width(doc: &Document, history: bool, plugin: bool) -> usize {
    doc.len_lines().to_string().len() + 2 + usize::from(history) + usize::from(plugin)
}

impl Viewport {
    /// The viewport `tab` fills inside `rect`, with its scroll read out of the
    /// tab.
    ///
    /// A pane's gutter is its own: the digits a line number takes come from the
    /// line count of the document the pane shows, so two panes on different
    /// documents start their text at different columns. That is why the gutter
    /// belongs to the viewport rather than to the frame.
    fn of(tab: &Tab, rect: Rect, history: bool) -> Viewport {
        let gutter = gutter_width(&tab.editor.doc, history, tab.plugin_marks.has_markers());
        Viewport {
            top: rect.top,
            bottom: rect.top + rect.rows,
            gutter: rect.left,
            left: rect.left + gutter,
            cols: rect.cols.saturating_sub(gutter),
            scroll_line: tab.scroll_line,
            scroll_col: tab.scroll_col,
            scroll_seg: tab.scroll_seg,
        }
    }

    /// The rows the text has.
    fn rows(self) -> usize {
        self.bottom.saturating_sub(self.top)
    }

    /// The column after the last one the text may use.
    fn edge(self) -> usize {
        self.left + self.cols
    }
}

/// Where a cell of a line landed, once the wrapping and the scrolling had their
/// say about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellAt {
    /// Drawn at this row and column.
    Put(usize, usize),
    /// Off the top of the screen, or scrolled off to the left.
    Hidden,
    /// Past the bottom of the screen, or past its right-hand edge: so is
    /// everything after it on this line.
    Past,
}

/// A message for the bar, and whether it is bad news.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Message {
    text: String,
    alert: bool,
}

/// One open document and everything that belongs to it.
///
/// The window keeps the same thing per tab: an editor, its highlighter and where
/// the view was scrolled to. The shell keeps the list and the index of the one in
/// front, and every command that reads a document reads it through `tab`, so a
/// second document is a row in `tabs` rather than a second shell.
pub struct Tab {
    /// The document and its caret, from the core.
    pub editor: Editor,
    highlighter: Highlighter,
    /// The language highlighting this document.
    ///
    /// Kept beside the lexer rather than inside it, because two questions the
    /// shell has to answer are about the *choice* and not about the rules: which
    /// tab to re-lex when a user-defined language is edited, and what the
    /// Language menu should show as current. A `Box<dyn Lexer>` cannot be asked
    /// either.
    language: Language,
    /// The first line on screen.
    scroll_line: usize,
    /// The first display column of the text area on screen.
    ///
    /// Always zero while wrapping is on: a wrapped line has no second half off
    /// to the right, so there is nothing to scroll towards.
    scroll_col: usize,
    /// With wrapping on, the segments of [`Tab::scroll_line`] above the screen.
    ///
    /// A line taller than the window is the one case the line number cannot
    /// describe the top of the screen on its own, and the caret can sit deeper
    /// in such a line than the window is tall.
    scroll_seg: usize,
    /// The lines whose styles and fold levels are written: `from..to`.
    ///
    /// A file is no longer coloured whole when its tab is built -- that pass is
    /// what a 19.6 MB document froze for, 906 ms of a still frame -- so the
    /// shell keeps the range it has written and fills in the pages the reader
    /// reaches. An empty range is a document with nothing written yet.
    styled_from: usize,
    styled_to: usize,
    /// What a plugin put on this document: a mark on a line, a range coloured.
    ///
    /// Kept on the tab rather than in the shell, because a mark belongs to the
    /// text it was put on: closing the document takes its marks with it, and
    /// that is the whole of `Outcome::{markers, indicators}`' lifetime here.
    plugin_marks: nn_shared::pluginmarks::Marks,
    /// What a plugin-coloured document still has to be coloured.
    ///
    /// A plugin's lexer borrows the host, which a tab does not have, so a tab
    /// wearing one writes down the range and the frame -- which holds both --
    /// colours it. Nothing is pending for a compiled lexer.
    plugin_pending: PluginPending,
    /// The first line the last frame did not have room for.
    ///
    /// The next frame uses it to decide how far to follow a caret that has left
    /// the screen, which is a question the line number alone cannot answer once
    /// one line can take several rows. A frame that ran out of lines rather than
    /// of rows had room for a screenful more, so it says so: the document ends
    /// before the bottom of the pane, and nothing there has left the screen.
    visible_until: usize,
    /// Whether the file is read again whenever it changes on disk.
    ///
    /// The window's field, and its reason: a statement about one file -- a log
    /// being watched -- rather than a policy for every document that is open.
    monitoring: bool,
    /// Whether the tab is pinned, which is the promise that no bulk close takes
    /// it.
    ///
    /// Pinned tabs are kept at the front of the strip, in the order they were
    /// pinned, which is where the window keeps them too.
    pinned: bool,
    /// The colour the tab is painted with.
    ///
    /// The strip paints the name in it and leaves the cells around it alone, and
    /// the menu that sets it names the colour it landed on -- which is what keeps
    /// `Tab Colour: Yellow` in the bar from disagreeing with the strip above it.
    colour: TabColour,
    /// The document group this tab belongs to.
    ///
    /// One tab is one group. `Clone to Other View` puts a second tab of the same
    /// group in the other pane, and the group is what makes the two one document:
    /// [`App::sync_clones`] copies the text from whichever member changed to the
    /// others, before a frame is drawn. The number comes from
    /// `nn_shared::group`, which is where the window's comes from too, so the two
    /// shells cannot number their groups differently.
    group: u64,
    /// Where a half-finished `Begin/End Select` started, as a character offset.
    ///
    /// On the tab rather than on the shell, which is where the window keeps it,
    /// because a terminal has no click to clear a stale mark: the mark is an
    /// intent about one document, and a reader who marked a place, switched to
    /// another file and ran the command again meant to start over, not to select
    /// from a place they cannot see.
    select_anchor: Option<usize>,
    /// The corner a column block grows from, as a line and a column.
    ///
    /// On the tab for the reason [`Tab::select_anchor`] is: a rectangle is an
    /// intent about one document, and a terminal has no click to clear it.
    block_anchor: Option<(usize, usize)>,
    /// The document revision this tab was last seen at.
    ///
    /// Compared with `doc.revision()` at the top of a frame: a difference means
    /// this tab is the one that changed, so it is the one the rest of its group
    /// is copied from. A stamp rather than a diff, because the sync does not care
    /// what changed, only that something did.
    mirror_rev: u64,
    /// The column within a wrapped row that a run of vertical moves aims at.
    ///
    /// The core remembers a character column for the moves it makes, which is the
    /// right unit while a line is a row. With wrapping on the column that has to
    /// survive is the position inside the row -- `desired_col` in the core's
    /// sense would be a different place on every row -- so a tab keeps its own,
    /// and keeps it only across a run of vertical moves.
    desired_row: Option<usize>,
    /// An identity no other tab of this run has, for the order the documents
    /// were last in front.
    ///
    /// A number of its own rather than the strip position, because positions
    /// move: a tab is closed, the strip is sorted, a pinned tab goes to the
    /// front. The Document List would then be an order of documents the reader
    /// never chose. `nn_shared::mru` hands it out, so the window's stamps and
    /// the terminal's come from one counter and mean one thing.
    stamp: u64,
    /// How deep the undo stack was when this tab's file was last written.
    ///
    /// The save point the change-history margin reads: the steps below it are the
    /// ones the file holds, and the ones above it are changes made since. Zero
    /// for a document nobody has saved, which is the file's own text.
    saved_depth: usize,
    /// The folder this document's language asks for: brackets, or a
    /// user-defined language's own words, chosen by
    /// `nn_shared::fold::Folder::for_language` when the language is set.
    folder: nn_shared::fold::Folder,
}

/// What a plugin-coloured tab still owes the frame.
///
/// The window's type and its reason: a lexer a document owns is one the tab can
/// keep, and a plugin's is a borrow on the host, so the frame -- which has the
/// host -- does the colouring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PluginPending {
    #[default]
    Nothing,
    /// The page at `(from, to)`, in lines.
    Page(usize, usize),
    Whole,
}

impl Tab {
    /// Colours what a plugin-coloured tab owes, now that the host is here.
    fn colour_plugin(&mut self, plugins: &mut crate::plugins::Plugins) {
        let Language::Plugin(index) = self.language else {
            return;
        };
        match std::mem::take(&mut self.plugin_pending) {
            PluginPending::Nothing => {}
            PluginPending::Page(from, to) => {
                let count = to.saturating_sub(from);
                plugins.highlight_lines(index, &mut self.editor.doc, from, count);
                self.styled_from = self.styled_from.min(from);
                self.styled_to = self.styled_to.max(to);
            }
            PluginPending::Whole => {
                let lines = self.editor.doc.len_lines();
                plugins.highlight_all(index, &mut self.editor.doc);
                self.styled_from = 0;
                self.styled_to = lines;
            }
        }
    }

    /// A tab on `doc`, highlighted unless the file is too large to be worth it.
    fn new(doc: Document, langs: &UdlSet) -> Self {
        let editor = Editor::new(doc);
        let language = Language::for_document(langs, &editor.doc);
        let highlighter = Highlighter::new(language.lexer(langs));
        let mirror_rev = editor.doc.revision();
        let mut tab = Tab {
            editor,
            highlighter,
            language,
            styled_from: 0,
            styled_to: 0,
            plugin_pending: PluginPending::Nothing,
            plugin_marks: nn_shared::pluginmarks::Marks::default(),
            scroll_line: 0,
            scroll_col: 0,
            scroll_seg: 0,
            visible_until: 0,
            monitoring: false,
            pinned: false,
            colour: TabColour::None,
            select_anchor: None,
            block_anchor: None,
            group: fresh_group(),
            mirror_rev,
            desired_row: None,
            stamp: nn_shared::mru::stamp(),
            saved_depth: 0,
            folder: nn_shared::fold::Folder::for_language(langs, language),
        };
        // The page, not the file. A frame colours the lines it is about to show,
        // which is the same work for a screenful of a 19.6 MB document as for a
        // screenful of a small one, and none of it for the other 200,000 lines
        // nobody is looking at.
        tab.style_lines(0, FIRST_PAGE_LINES);
        tab
    }

    /// Colours and folds `from..to`, and remembers that it did.
    ///
    /// The two passes a tab used to run over the whole file, bounded by the page
    /// that asked for them. Folding reads the styles the highlighter writes, so it
    /// runs second -- the window's order, and its reason.
    fn style_lines(&mut self, from: usize, to: usize) {
        let lines = self.editor.doc.len_lines();
        let to = to.min(lines);
        if from >= to {
            return;
        }
        // A plugin's lexer is the host's to lend: the tab records the range and
        // the frame colours it, and the range is not marked styled here because
        // it has not been.
        if let Language::Plugin(_) = self.language {
            self.plugin_pending = match self.plugin_pending {
                PluginPending::Whole => PluginPending::Whole,
                _ => PluginPending::Page(from, to),
            };
            return;
        }
        self.highlighter
            .highlight_lines(&mut self.editor.doc, from, to - from);
        self.folder.apply_lines(&mut self.editor.doc, from, to - from);
        self.styled_from = from;
        self.styled_to = to;
    }

    /// Colours and folds the whole document, for a command that asks about all of
    /// it.
    ///
    /// A document over the large-file threshold keeps the old rule and is left
    /// alone, because a Fold All there is a second of waiting for levels nobody
    /// can see. Anything smaller gets the pass: folding the half that had been
    /// visited would be a command that quietly did half of what it says.
    fn style_all(&mut self) {
        if self.editor.is_large() {
            return;
        }
        if let Language::Plugin(_) = self.language {
            self.plugin_pending = PluginPending::Whole;
            return;
        }
        self.highlighter.highlight_all(&mut self.editor.doc);
        self.folder.apply(&mut self.editor.doc);
        self.styled_from = 0;
        self.styled_to = self.editor.doc.len_lines();
    }

    /// Highlights this document with `language`, unless it is already that one.
    ///
    /// The early return is what makes a no-op click free, and it is the window's
    /// rule: a language that is already in force costs nothing to set, and a
    /// re-lex of a large document is not free.
    fn set_language(&mut self, langs: &UdlSet, language: Language) {
        if self.language == language {
            return;
        }
        self.language = language;
        self.highlighter = Highlighter::new(language.lexer(langs));
        // A plugin's language is coloured by the host, so the page it had is no
        // longer anybody's: the frame asks the plugin for the whole document.
        if let Language::Plugin(_) = language {
            self.styled_from = 0;
            self.styled_to = 0;
            self.plugin_pending = PluginPending::Whole;
        }
        // A language brings its folding words with it, so the folder is chosen
        // again: a definition that names `If`/`End If` folds by them, and one
        // that names nothing keeps the brackets it had.
        self.folder = nn_shared::fold::Folder::for_language(langs, language);
        // Every line's state is written by a new lexer, so the range the old one
        // filled is worth nothing: a large document keeps the page it had, and
        // anything else is coloured whole, which is what a language change has
        // always meant.
        if self.editor.is_large() {
            self.style_lines(self.styled_from, self.styled_to);
        } else {
            self.style_all();
        }
    }

    /// Lexes the whole document again, folding included.
    ///
    /// For a document whose text was replaced under the styles rather than
    /// edited through the editor: a reload from the disk, and the buffers a
    /// snapshot brings back. A large file is left as it is, which is what
    /// [`Tab::new`] does with one and for the same reason -- the pass is O(file)
    /// and the pause is not worth it.
    fn relex(&mut self) {
        if self.editor.is_large() {
            return;
        }
        self.style_all();
    }
}

/// What one poll did to one tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Polled {
    /// The file is unchanged, or the tab has no file.
    Nothing,
    /// The file changed and its text is the new one.
    Reloaded,
    /// The file changed under unsaved edits, which were kept.
    Conflict,
    /// The file changed and the reader has not said which text they meant.
    Asked,
}

/// Puts `tab` on its last line, for a reader who asked a reload to follow the
/// end of the file.
///
/// The caret moves, because a terminal has no view position of its own: every
/// frame scrolls just enough to keep the caret on screen, so a view scrolled
/// anywhere else would be undone before it was drawn. Moving the caret is what
/// a pager does with a tail, and it is the only thing that stays put from one
/// frame to the next.
fn scroll_to_end(tab: &mut Tab) {
    let end = tab.editor.doc.len_chars();
    tab.editor.set_caret(end);
    // What the last frame found room for is a fact about the old caret, and the
    // reveal reads it as "the new line is one past the bottom" -- moving the
    // view a line at a time, so a tail twenty lines longer than the window
    // would take twenty frames to catch up. Forgetting it makes the reveal
    // treat the move as the jump it is and put the last line at the bottom.
    tab.visible_until = 0;
    tab.scroll_seg = 0;
    tab.scroll_col = 0;
}

/// Re-reads `tab`'s file if it changed on disk, and says what it found.
///
/// The styling is done again from the top rather than resumed: a reload is not an
/// edit, so there is no earlier line to start from, and a large file opens
/// unhighlighted for the same reason it did the first time. The caret is set to
/// where it already was, which is how it is clamped when the file is now shorter.
fn poll_tab(tab: &mut Tab, update_silently: bool) -> Polled {
    let change = tab.editor.doc.disk_change();
    match nn_shared::disk::action(change, update_silently, tab.monitoring) {
        nn_shared::disk::DiskAction::Nothing => return Polled::Nothing,
        // The buffer keeps its text and the file is flagged as changed under it.
        nn_shared::disk::DiskAction::Flag => {
            tab.editor.doc.note_disk_conflict();
            return Polled::Conflict;
        }
        // The question, and nothing else: the stamp is left where it is, because
        // the answer decides whether it moves.
        nn_shared::disk::DiskAction::Ask => return Polled::Asked,
        nn_shared::disk::DiskAction::Adopt => {}
    }
    if tab.editor.doc.reload().is_err() {
        return Polled::Nothing;
    }
    tab.relex();
    // A plugin's mark is a line and a range, and both were about the text the
    // file no longer holds.
    tab.plugin_marks.clear();
    let caret = tab.editor.caret();
    tab.editor.set_caret(caret);
    Polled::Reloaded
}

/// The documents one pane holds, and which of them is in front.
///
/// The window keeps two of these and so does this: a pane is what a split
/// divides, what `Move to Other View` moves a tab between, and what the strip
/// names. Only the one behind the keyboard lives here -- `App`'s own `tabs` and
/// `active` are the pane in front -- which is the window's arrangement and its
/// reason: every command was written against `self.tabs` before a second pane
/// existed, so a change of focus swaps the fields rather than teaching all of
/// them to ask which pane they mean.
struct Pane {
    tabs: Vec<Tab>,
    active: usize,
}

impl Pane {
    /// A pane holding `tab`.
    fn new(tab: Tab) -> Self {
        Pane {
            tabs: vec![tab],
            active: 0,
        }
    }

    /// The tab in front.
    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    /// The tab in front, for a command that changes it.
    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Whether this pane holds the blank page a split opens it with, untouched.
    ///
    /// The window's rule, and the same test: a buffer with no name, no changes
    /// and no characters is not a document, it is the space a second pane was
    /// made with, so unsplitting drops it rather than leaving a stray
    /// `[No Name]` in the strip.
    fn is_placeholder(&self) -> bool {
        self.tabs.len() == 1
            && self.tabs[0].editor.doc.path().is_none()
            && !self.tabs[0].editor.doc.is_dirty()
            && self.tabs[0].editor.doc.len_chars() == 0
    }
}

/// The shell around the open documents, as the terminal sees it.
/// A command in the shell, and the channel its answer comes back on.
///
/// One at a time: two commands writing into one console would interleave their
/// output, and the exit status would belong to whichever answered second.
pub struct App {
    /// The open documents, in the order the window would show their tabs.
    tabs: Vec<Tab>,
    /// Which of them is in front.
    active: usize,
    /// The other pane, when the window is split.
    ///
    /// Made when a split is asked for and dropped when it is undone, as in the
    /// window: a pane that existed from the start would be a document nobody
    /// opened.
    other: Option<Pane>,
    /// How the window is divided.
    split: Split,
    /// Whether the pane in front is the right-hand (or lower) one.
    ///
    /// Geometry only, like the window's field of the same name: the tabs in front
    /// are always `self.tabs`, and this says which of the two rectangles they are
    /// drawn in.
    focused_second: bool,
    /// The columns the text area had in the last frame.
    ///
    /// Kept because a vertical move is a move between rows while wrapping is on,
    /// and the rows depend on the column count -- which a keystroke needs before
    /// there is a frame to ask.
    view_cols: usize,
    /// The rows of text the last frame had, which is what a page is.
    view_rows: usize,
    /// The bar and its dropdowns, with the shared tree behind them.
    menus: Menus,
    /// The tab's own menu, hanging under the strip.
    strip_menu: StripMenu,
    /// Whether the screen is the document and nothing else.
    ///
    /// The window's distraction-free mode without the part a terminal cannot
    /// have: there is no toolbar to hide and no menu bar to keep off the screen,
    /// so what goes is the strip and the status row, and the text takes the row
    /// the status was on. The way back is the key that got here, because a mode
    /// that hides its own menu has to be leavable without it.
    distraction_free: bool,
    /// The `autoCompletion` folder, read once at start.
    ///
    /// One file per language, keyed by the language's own key -- `python.xml`
    /// answers for Python -- and read from the configuration directory, the
    /// place Notepad++ keeps them. The window has had this folder since it had
    /// a completion box; the terminal now reads the same one, so a file dropped
    /// in offers its names in both.
    apis: nn_core::api::ApiSet,
    /// The `functionList` folder, read once at start.
    ///
    /// The language's own definition file is what the panel lists when the
    /// folder has one for it; the compiled scan answers otherwise. Read here
    /// rather than per frame because it is a folder of files, and shared with
    /// the window by `nn_shared::symbols::scan_with`, which is the rule both
    /// shells ask.
    function_lists: nn_core::functionlist::FunctionLists,
    /// The words this machine has been taught, read at start and written when
    /// a save or the Forget row changes it.
    ///
    /// Shared with the window by `nn_shared::vocabulary`: one store, one file,
    /// so a word learned in the terminal is offered in the window and the other
    /// way round.
    vocabulary: nn_shared::vocabulary::Vocabulary,
    /// The last ten things this program copied, newest first.
    ///
    /// The terminal's clipboard cannot be read back, so the list is what the shell
    /// itself handed out; `nn_shared::clipboard` holds the rule both shells keep.
    history: nn_shared::clipboard::History,
    /// The list of those entries, when a reader asked to see them.
    picker: Picker,
    /// The folder's contents, when a reader asked to open a file or choose a
    /// workspace without typing a path blind.
    browser: Browser,
    /// Text the terminal should put on the clipboard, waiting to be written.
    ///
    /// The clipboard is the terminal's, not the shell's, so the escape has to go
    /// out through the one writer the loop owns. The app keeps it here and the
    /// loop takes it: a keystroke handler that wrote to stdout directly would be
    /// a second writer of the frame's own stream.
    clipboard: Option<String>,
    /// Bytes the terminal should put on the clipboard, waiting to be written.
    ///
    /// Kept apart from `clipboard` because a binary copy is the file's own
    /// bytes rather than text: the escape carries one payload, and a reader
    /// who pressed both rows means the second one.
    clipboard_bytes: Option<Vec<u8>>,
    /// Whether `Shift` and an arrow select a rectangle rather than a run.
    ///
    /// The window's column mode, and a mode of the shell rather than of a tab,
    /// which is where the window keeps it too: it decides what the arrow keys
    /// mean, and it survives a switch of document for the same reason.
    column_mode: bool,
    /// The catalogue the labels are drawn through, kept so the bar can be
    /// rebuilt for a new recent list without reading the language off the disk
    /// again.
    catalog: Option<Catalog>,
    /// The recent files and the open tabs, which is the file both front-ends
    /// share.
    ///
    /// Read at startup and written at exit, which is when the window writes it
    /// too. The copy read at startup is where the tabs come from, and where the
    /// pins and the colours come from on the way out: a tab the window left
    /// pinned or painted goes back to it as it was.
    session: Session,
    /// Whether this run leaves the session file alone.
    ///
    /// `-nosession` means neither reading it nor writing it: the file is one
    /// path shared with the window, and a run that did not read it must not be
    /// the run that replaces it.
    no_session: bool,
    /// Whether `-noPlugin` turned the folder off for this run.
    ///
    /// Only the reload row reads it: a scan that ran now would enable every
    /// plugin the settings name, which is the switch undone by one key.
    no_plugins: bool,
    /// The digest the open prompt is for, when the row that opened it was Hash
    /// from File. The prompt holds a path and nothing else, so the algorithm
    /// waits here, as it does in the window.
    pending_hash: Option<Hash>,
    /// The preferences dialog, and the settings it edits.
    ///
    /// Loading them at startup rather than when the dialog opens is what makes a
    /// terminal started twice behave the same way: what the dialog wrote last
    /// time is already in force when the first frame is drawn.
    prefs: Prefs,
    /// The Style Configurator, which edits the same settings file from the other
    /// end: the window's dialog and this one write the same `style` lines.
    styles: Styles,
    /// The Shortcut Mapper, which edits the same keymap the preferences dialog
    /// shows: both write the `shortcut` lines of the settings file.
    shortcuts: Shortcuts,
    /// The Define Your Language box: the list of languages, its two fields and
    /// the four chords where the window has four buttons.
    udl: Udl,
    /// Whether the playground may paint a colour in every cell here.
    ///
    /// Asked of the terminal once, at startup: the answer is a property of the
    /// session, and a mode that changed tier halfway through would be two modes.
    /// A field rather than a call on the way in, so the tests can pick a tier
    /// without a terminal of each kind.
    playground_colour: bool,
    /// The playground, while it is up.
    ///
    /// `None` is the editor: the mode replaces the whole screen rather than
    /// sharing it, which is what the window does with it too.
    playground: Option<Playground>,
    /// The clock the mode is stepped by, and the screen it was last drawn on.
    last_frame: std::time::Instant,
    /// When the files were last stat'ed, for the once-a-second poll.
    last_poll: std::time::Instant,
    screen: [u32; 2],
    /// How many times the mode has been opened, which is part of its seed.
    visits: u64,
    /// The user-defined languages this installation has.
    ///
    /// Read once per launch from `userDefineLang.xml` beside the settings, and
    /// replaced wholesale when a Notepad++ configuration is imported. Empty in a
    /// test built through `with_document`, so a language file on the machine that
    /// runs the suite cannot change what a test sees.
    langs: UdlSet,
    /// The plugins, and the manager over them.
    ///
    /// The runtime is `nn_core`'s, put there so the window and the MCP server
    /// would run one implementation of a command; the terminal is the third
    /// caller, and what it owns is the folder, the box and the settings line.
    plugins: Plugins,
    /// The panels plugins opened, as rows above the status bar.
    ///
    /// A cell grid has no dock, so the one placement a plugin's panel can have
    /// here is the band the lists share: a title row and its lines, per slot.
    plugin_panels: PluginPanels,
    /// The find bar and its pattern, which outlives the bar so `F3` works after
    /// it closes.
    find: Find,
    /// Every other occurrence of the word under the caret, as character
    /// ranges, which is what the frame tints.
    ///
    /// Rebuilt at the top of a frame rather than on every caret move, and only
    /// when the tab, the revision, the word or the two matching rules changed:
    /// the scan is one pass over the document, and a frame is the one place that
    /// knows a highlight is about to be drawn.
    smart: Vec<Range<usize>>,
    /// The `(tab, key)` [`App::smart`] was built for.
    smart_key: (usize, nn_shared::smart::Key),
    /// The same two, for the pane beside this one.
    ///
    /// A split has two documents and two carets, so the word one of them stands
    /// in says nothing about the other. Each pane therefore keeps its own answer,
    /// and the pane behind -- which no keystroke moves -- pays for one scan when
    /// its tab changes and two comparisons a frame after that.
    other_smart: Vec<Range<usize>>,
    /// The `(tab, key)` [`App::other_smart`] was built for.
    other_smart_key: (usize, nn_shared::smart::Key),
    /// The results of the last Find in Files, and where its cursor stands.
    ///
    /// Outlives the list itself, which is what lets `Search Results Window`
    /// bring back the search that was made rather than an empty panel.
    results: Results,
    /// The document change history, as a docked list of the undo stack.
    ///
    /// Called `changes` rather than `history` because the clipboard's history
    /// owns that name here. It outlives the list itself: the rows are rebuilt
    /// from the active document's stack on every edit, and the panel keeps where
    /// the cursor stands, so a second press of `Change History` comes back to
    /// the same list.
    changes: ChangeHistory,
    /// The tab the change history's rows were built from.
    ///
    /// The rows carry counts of the undo steps of one document, so a panel left
    /// standing while the reader switches tabs would pick a count out of another
    /// document's stack. Comparing this against `active` is one integer per
    /// keystroke and nothing per frame.
    changes_tab: usize,
    /// What the document in front declares, and where its cursor stands.
    ///
    /// A list of its own rather than a second use of `results`: the two answer
    /// the same keys but hold different things, and the frame gives the slot
    /// above the status bar to whichever is open.
    symbols: Symbols,
    /// The list of open documents, which is the window's tab menu.
    ///
    /// Its own picker rather than a second use of `symbols`: the rows are the
    /// strip's names and choosing one switches tabs, where a symbol is a place in
    /// the document in front.
    docs: Docs,
    /// The order the documents were last in front, which is the order the list
    /// above shows them in.
    ///
    /// Told once a frame, from the tab the frame is being drawn for, rather than
    /// by every command that can switch tabs: there are twenty of those and one
    /// place a frame starts, and a rule with twenty places to keep in step is a
    /// rule that is already out of step somewhere.
    mru: nn_shared::mru::Mru,
    /// The recorded keystrokes, and whether one is being recorded.
    ///
    /// `nn_core`'s, and the same type the window holds: a recording is a list of
    /// editor calls, so a macro made here replays there and the other way round.
    recorder: Macro,
    /// The macro the "play which" prompt named, while the count prompt is open.
    ///
    /// `None` is "not chosen yet", which is why it cannot be a `Which` behind an
    /// `Option`: `Which::Recording` is a choice, and a field that could not tell
    /// the two apart would play the recording for a prompt nobody answered.
    pending_macro: Option<Which>,
    /// The folder tree down the left edge.
    ///
    /// A dock of its own rather than a third list in the slot above the status
    /// bar: a tree wants height, and it wants the left edge, which is where the
    /// window puts it.
    workspace: Workspace,
    /// The three project slots, read from the file the window writes.
    ///
    /// Read once at startup and written when a slot gains its first root, so a
    /// project arranged in the window is one this shell shows, and one arranged
    /// here is what the window opens next time.
    projects: nn_core::project::Projects,
    /// The project slot the tree is showing, when it is showing one.
    ///
    /// `None` when the dock holds the folder-as-workspace tree or is down. Both
    /// panels are the same widget, so the shell has to remember which one it put
    /// there: a second press on the slot that is up has to put it away, and a
    /// press on another has to replace it.
    project_slot: Option<usize>,
    /// The character grid: the window's "Insert Character" palette, a table of
    /// the 256 code points of Latin-1 with a cursor in it.
    ///
    /// A palette rather than a modal box, as in the window: only the six keys it
    /// uses are taken, so a reader can keep typing with it up.
    charset: Charset,
    /// The About box, the fourth modal: the version, the licence and the notice.
    ///
    /// Named `about` on the shell and `About as AboutBox` on the import because
    /// the command is called `about` too, and a method and a type of the same name
    /// in one scope is a shadow nothing gains from.
    about: AboutBox,
    /// The question box: "Save changes?" and any other sentence a command has
    /// to ask before it acts. The last thing drawn and the first thing asked a
    /// key of, because a question covers the document it is about.
    confirm: Confirm,
    /// Whether the document in front should be closed once it has been saved.
    ///
    /// A "Save" answer on an untitled buffer ends in the Save As prompt, and the
    /// write happens from that prompt's answer a keystroke or more later, so the
    /// intent has to be remembered across it. Cleared on every other path, so a
    /// cancelled Save As does not close the next file that is saved.
    close_after_save: bool,
    /// The replace in files waiting on its confirmation.
    ///
    /// The count is answered on one keystroke and the write happens on the next,
    /// so the search and the replacement have to be carried across it -- and so
    /// do the writes, which is where the walk leaves the new text of a file a tab
    /// holds: that text belongs in the tab, not on the disk behind it.
    pending_replace: Option<(FindInFiles, String, nn_shared::buffers::Writes)>,
    /// Whether the question box on screen is Save All's.
    pending_save_all: bool,
    /// The files that changed on disk and have not been answered about yet.
    ///
    /// One question at a time, in the order the poll met them: a second box would
    /// be a second thing to answer, and the paths name tabs that a keystroke
    /// could have moved. Kept by path rather than by index for that reason.
    pending_reloads: std::collections::VecDeque<std::path::PathBuf>,
    /// The file the question on screen is about.
    reload_pending: Option<std::path::PathBuf>,
    /// The questions `Close All` still has to ask, once it has one to ask.
    ///
    /// The queue, the answers given so far and the two lists they build live in
    /// `nn_shared::closeall`, so the window asks the same questions in the same
    /// order; this is the shell's copy of where the sequence has got to.
    close_all_pending: Option<nn_shared::closeall::Pending>,
    /// The ghost typing this launch asked for, until the last character
    /// arrives.
    ///
    /// The text is not put in the document in one step: a frame at a time is the
    /// whole of what `-qt` asks for, and the typist is `nn_shared::ghost`'s so
    /// the window types at the same rate.
    ghost: Option<nn_shared::ghost::Typist>,
    /// Whether the About box's Easter egg is allowed.
    ///
    /// The manual's `noEasterEggs.xml`, read once when the shell is built rather
    /// than on the press: a configuration directory does not appear and vanish
    /// while the editor is up, and one answer per run is one `stat`.
    eggs: bool,
    /// The program's own update: the release feed, the download and the swap.
    ///
    /// The same flow the window runs, from `nn-shared`: what a check means and
    /// what a download has to hash to cannot be two answers in one editor.
    updates: nn_shared::update::Flow,
    /// Whether the question on screen is the updater's.
    ///
    /// The updater borrows the question box and the About sheet rather than
    /// growing a fifth modal, so a keystroke has to be told which question it is
    /// answering.
    pending_update: bool,
    /// Whether the updater's box should stay up while the job reports.
    update_box: bool,
    /// Files being read on a worker thread, each with its first page on screen.
    ///
    /// A 50 MB file takes 400 ms to read, and reading it on the thread that
    /// draws is 400 ms of a still frame. The tab holds the first page while the
    /// thread reads the rest, and the swap happens here.
    loading: Vec<nn_core::opening::Opening>,
    /// The command the shell is running, and what it printed when it ended.
    ///
    /// A thread does the waiting: a compiler behind `sh -c` takes minutes, and a
    /// frame that waited would be a frame nobody can type in. The channel is
    /// `nn-shared`'s, so the window collects the same output the same way.
    running: runlog::Running,
    /// The one-line prompt, when a command needs a line typed before it runs.
    prompt: Prompt,
    /// The completion list, which shares its rows and its cursor with the
    /// window's through `nn-shared`.
    complete: Completion,
    /// The parameter hint, which shares the signature and the lit argument with
    /// the window through `nn-shared`.
    hint: ParamHint,
    /// The signatures the hint came from, kept between keystrokes: asking the
    /// document again would be a copy of it, and the answer only changes when a
    /// declaration line does.
    declarations: nn_shared::hint::Declarations,
    settings: Settings,
    /// The chords, read out of the settings.
    ///
    /// A field rather than a lookup into `settings` because a keystroke asks for
    /// an action on every press and a linear scan of a hundred bindings per
    /// press is work the reader would feel as latency.
    keymap: Keymap,
    /// Which of the two keys the byte `0x08` is, which is the one thing the
    /// keymap cannot answer on its own: see [`crate::keys::Erase`].
    ///
    /// A terminal whose Backspace is `^H` has no `Ctrl+H` to send, so the chord
    /// column of the menus has to know before it prints Replace's.
    erase: Erase,
    /// The escapes the screen is painted with, built from the theme the settings
    /// name.
    palette: Palette,
    /// The language the escapes were built for.
    ///
    /// Kept so that a frame drawn for a document in another language rebuilds
    /// them once rather than never: the palette is what the screen reads per
    /// cell, and rebuilding it per frame would format eighteen colour strings
    /// sixty times a second.
    palette_language: String,
    /// The per-language style tables, read from the `stylers.xml` the settings
    /// name.
    ///
    /// Read in [`App::apply_theme`] -- the funnel every appearance setting goes
    /// through -- and again when a language changes, so a file saved by the
    /// Style Configurator reaches the grid without a restart.
    stylers: nn_core::stylers::Stylers,
    /// The theme those escapes were built from.
    ///
    /// Kept beside the palette rather than resolved again when the Style
    /// Configurator asks: the dialog shows the sixteen colours and steps one of
    /// them, and both are questions about this value, not about the settings it
    /// was built from. It is resolved in one place, in `apply_theme`, so a keystroke
    /// in the dialog and a frame of the screen can never disagree.
    theme: nn_shared::theme::Theme,
    /// Whether a space and a tab are drawn as marks instead of blanks.
    ///
    /// One of the window's Show Symbol rows. Kept here in memory rather than in
    /// the settings file, which is where the window keeps them too: they say how
    /// a document is being looked at, not what it holds, so a shell started
    /// again starts with them off.
    show_whitespace: bool,
    /// Whether each line ends with a mark.
    show_eol: bool,
    /// Whether a rule stands at each level of indentation.
    show_indent_guides: bool,
    /// Whether a character with no glyph of its own is drawn as a box.
    ///
    /// The cell is blank either way -- see `boxed_mark` -- so this says whether
    /// the blank is explained or left silent.
    show_non_printing: bool,
    /// Whether the three separators a document can hold are drawn as a box.
    show_control_chars: bool,
    /// Whether a continuation row says so in the margin.
    show_wrap_symbol: bool,
    message: Option<Message>,
    /// The status bar's plugin field: the one slot a plugin owns.
    ///
    /// Kept apart from `message`, which every command clears. A plugin that
    /// says "3 of 12 replaced" means it to stand until the next plugin command
    /// or until it takes the field back with an empty call, and a field wiped by
    /// the next keystroke would be a message rather than a field.
    plugin_field: Option<String>,
    /// Set once `Ctrl+Q` has been pressed with unsaved changes, so the second
    /// press means what the first one warned about.
    quit_armed: bool,
    /// When the unsaved buffers were last written to the snapshot directory.
    ///
    /// The window's field, and its meaning: a buffer is copied out every
    /// [`Settings::autosave_seconds`], and a quit takes one whatever the
    /// interval says. Unsaved text is the work a crash actually costs, and
    /// until this existed the terminal kept that work in memory alone.
    last_snapshot: std::time::Instant,
    /// The dirty buffers as the last tick left them: path and revision each.
    /// The window keeps the same key for the same reason.
    snapshot_key: Vec<(Option<PathBuf>, u64)>,
    /// Writes the periodic snapshots on a thread of its own, as the window does.
    ///
    /// The tick used to copy and fsync every dirty buffer on the thread reading
    /// the keyboard. The quit path still writes synchronously: a quit has to
    /// know the work is safe before it happens.
    snapshot_writer: nn_shared::snapshot::SnapshotWriter,
    /// The autosave interval as it was when the timer was last read.
    ///
    /// Kept so the one moment worth acting on can be told from every later
    /// one: turning autosave off has to take the snapshot with it, and a
    /// setting that is already zero is not the setting being turned off.
    autosave_was: u32,
    quit: bool,
}

impl App {
    /// The write Save All was answered about.
    ///
    /// Inherent rather than a `Host` method: the trait is the commands both
    /// front-ends answer, and this is the second half of one of them.
    ///
    fn save_all_now(&mut self) {
        let mut saved = 0usize;
        let mut failed = 0usize;
        // A group is only clean once its file is written, so the groups are
        // collected from the tabs that saved rather than from every tab on screen:
        // a failed write has to keep its pencil.
        let mut written: Vec<u64> = Vec::new();
        // The previous bytes of every file that is about to be replaced, taken
        // before the first write for the reason bare `Save` takes them: the one
        // save that skipped a backup is the one that mattered. Reading the paths
        // first is what makes this one pass over both panes; the writes below hold
        // every tab at once and can ask the shell nothing.
        let paths: Vec<PathBuf> = self
            .all_tabs()
            .filter_map(|tab| tab.editor.doc.path().map(Path::to_path_buf))
            .collect();
        let mut trouble: Option<String> = None;
        for path in &paths {
            if let Some(reason) = self.keep_previous(path) {
                trouble = Some(reason);
            }
        }
        for tab in self.all_tabs_mut() {
            if tab.editor.doc.path().is_none() {
                continue;
            }
            match tab.editor.doc.save() {
                Ok(()) => {
                    saved += 1;
                    written.push(tab.group);
                }
                Err(_) => failed += 1,
            }
        }
        for group in written {
            self.clear_group_dirty(group);
        }
        // A copy that could not be made is said, and the save it was protecting
        // stands: refusing the write would lose more than the missing copy does.
        if let Some(reason) = trouble {
            self.say(&reason, true);
            return;
        }
        let text = nn_shared::host::saved_files(saved, failed);
        self.say(&text, failed > 0);
    }

    /// Opens the editor for a command line: the session's tabs, the unsaved
    /// buffers the last run left behind, the files the command line named, and
    /// every switch it carried on top.
    ///
    /// The one entry point the shell uses, so a switch cannot be parsed and
    /// then dropped between `main` and the buffer it was meant to change.
    pub fn open_args(launch: &nn_shared::cli::Args) -> std::io::Result<Self> {
        let session = if launch.no_session {
            Session::default()
        } else {
            Session::load()
        };
        // A folder is a workspace, not a document: it is left to the switch that
        // says so rather than failed as an unreadable file.
        let files: Vec<&Path> = launch
            .files
            .iter()
            .filter(|path| !path.is_dir())
            .map(|path| path.as_path())
            .collect();
        let mut app = Self::open_from(files.first().copied(), session, !launch.no_plugin)?;
        app.no_session = launch.no_session;
        for path in files.iter().skip(1) {
            app.show_file(&absolute(path));
        }
        app.apply_launch(launch);
        app.restore_launch_snapshot(!files.is_empty())?;
        Ok(app)
    }

    /// The switches that describe the documents rather than the two containers
    /// they are open in.
    ///
    /// One function for both front-ends' wording: a folder, a pipe, a language,
    /// a read-only buffer and a caret. The position comes last, because it is
    /// about the tab in front and the other four can add one. The one switch the
    /// terminal cannot carry, `-quickPrint`, says so here rather than being
    /// dropped, because a launch line that was silently ignored is a line the
    /// user will type again.
    fn apply_launch(&mut self, launch: &nn_shared::cli::Args) {
        for path in &launch.files {
            if !path.is_dir() {
                continue;
            }
            if launch.open_folders_as_workspace {
                self.adopt_workspace(&path.display().to_string());
            } else {
                let message = format!(
                    "{} is a folder: -openFoldersAsWorkspace shows it as the workspace",
                    path.display()
                );
                self.say(&message, true);
            }
        }
        if launch.stdin {
            let mut text = String::new();
            if std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).is_ok() {
                let tab = Tab::new(Document::from_text(&text), &self.langs);
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
            }
        }
        // Ghost typing writes into a document of its own rather than into a file
        // the line named, so the tab is made here -- before the loop below, which
        // is where `-L` and `-udl` reach a document this run opened.
        let ghost_tab = self.start_ghost_tab(launch);
        let named: Vec<PathBuf> = launch.files.iter().map(|path| absolute(path)).collect();
        let language = launch
            .language
            .as_deref()
            .and_then(nn_core::lang_by_name);
        // A name that matches no installed language is said out loud rather than
        // falling back in silence: a switch that quietly did nothing is the fault
        // this shell refuses everywhere else.
        let udl = match launch.udl.as_deref() {
            Some(name) => match self.langs.by_name(name) {
                Some(index) => Some(index),
                None => {
                    self.say(&format!("No user-defined language called {name}"), true);
                    None
                }
            },
            None => None,
        };
        for index in 0..self.tabs.len() {
            let opened = match self.tabs[index].editor.doc.path() {
                Some(path) => named.iter().any(|one| one == path),
                None => launch.stdin || Some(index) == ghost_tab,
            };
            if !opened {
                continue;
            }
            if launch.read_only {
                self.tabs[index].editor.doc.set_read_only(true);
            }
            // `-monitor` marks the same set as `-ro`: the files this line named.
            if launch.monitor {
                self.tabs[index].monitoring = true;
            }
            if let Some(language) = language {
                let langs = self.langs.clone();
                self.tabs[index].set_language(&langs, Language::Spec(language));
            }
            // `-udl` second, so it wins over `-L` by being applied last rather
            // than by either switch being skipped: a document has one
            // highlighter, and the switch naming a rule set of the user's own is
            // the more specific of the two.
            if let Some(index) = udl {
                let langs = self.langs.clone();
                self.tabs[index].set_language(&langs, Language::Udl(index));
            }
        }
        // `-fullReadOnly` is the whole run rather than the named files, so it is
        // outside the loop above: the tabs the session brought back are
        // documents this launch opened too. The manual's wording is that the
        // read-only can still be toggled off and the document saved, which is
        // `Edit > Read-Only` doing its usual job, so nothing here locks it.
        if launch.full_read_only {
            for tab in &mut self.tabs {
                tab.editor.doc.set_read_only(true);
            }
        }
        // `-monitoringMode` is the whole run, the session's tabs included.
        if launch.monitor_all {
            for tab in &mut self.tabs {
                tab.monitoring = true;
            }
        }
        if let Some((line, column)) = launch.caret() {
            let active = self.active;
            self.tabs[active].editor.goto_position(line, column);
        }
        // One refusal rather than a silent drop: a page is a rectangle of paper
        // with margins, and a cell grid has none.
        if launch.quick_print {
            self.say("-quickPrint: printing is the window's", true);
        }
        // `-pluginMessage=`: the one thing a plugin hears without a command being
        // run. Last, because a plugin's arguments usually name a document and
        // this is the first moment every document this launch opens is open.
        if let Some(message) = &launch.plugin_message {
            self.deliver_plugin_message(message);
        }
        self.rebuild_menus();
    }

    /// Writes the style tables the dialog edited back to their file.
    ///
    /// The path is the one the settings' stem names, and the write is
    /// `Stylers::save`, which renders the model. The dialog answers
    /// `take_dirty` only when something changed, which is what keeps a
    /// `stylers.xml` carrying rows this build has no slot for out of a rewrite
    /// nobody asked for.
    fn save_style_tables(&mut self) {
        let Some(path) = nn_shared::styles::path(&self.settings.style_set) else {
            self.say("no configuration directory for the styles", true);
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match self.styles.set().save(&path) {
            Ok(()) => {
                self.stylers = self.styles.set().clone();
                self.palette_language.clear();
                self.sync_palette();
            }
            Err(said) => self.say(&said, true),
        }
    }

    /// Highlights the document in front with `language`.
    ///
    /// The set is cloned for the borrow, which is what the window does too: the
    /// tab and the languages live in the same struct, and a language set is a few
    /// hundred words on a keystroke a person pressed.
    fn set_language(&mut self, language: Language) {
        let langs = self.langs.clone();
        self.tab_mut().set_language(&langs, language);
        self.notify_plugins(Notify::LanguageChanged);
    }

    /// Puts back the unsaved buffers of the last run, unless the autosave
    /// interval is off or there is nothing to put back.
    fn restore_launch_snapshot(&mut self, named: bool) -> std::io::Result<()> {
        // The unsaved buffers of the last run come back after the session and
        // before anything is drawn, which is the window's order and its reason:
        // a buffer the session has already reopened is replaced rather than
        // opened twice.
        //
        // Read here rather than in `open_with`, for the reason the session is:
        // it is the one thing a launch takes from the machine it starts on, and
        // no test may inherit the buffers of whoever runs the suite.
        if self.settings.autosave_seconds == 0 {
            // Off means off. A snapshot left by the last run is stale, and
            // restoring it would be the feature running while it is switched
            // off, so it goes -- the window clears it on the same setting.
            nn_shared::snapshot::Snapshot::clear();
            return Ok(());
        }
        if let Some(dir) = nn_shared::snapshot::Snapshot::dir() {
            let snapshot = nn_shared::snapshot::Snapshot::load();
            if self.restore_snapshot(&snapshot, &dir, named) > 0 {
                // Read once. Leaving the manifest would restore the same
                // buffers again on the next launch, on top of whatever the user
                // has done since.
                nn_shared::snapshot::Snapshot::clear();
            }
        }
        Ok(())
    }

    /// The same, with the session already in hand.
    ///
    /// The seam is for the tests, which must not read the session of whoever
    /// runs the suite: since a named file reopens the session beside it, every
    /// test that opens one would otherwise inherit the developer's tabs.
    ///
    /// It is also where `plugins` is answered: the launch passes whether the
    /// folder is to be read rather than clearing the list after the fact, for the
    /// reason `wrapping` takes the same flag -- by the time a list could be
    /// cleared, the modules have already run.
    fn open_from(
        path: Option<&Path>,
        session: Session,
        plugins: bool,
    ) -> std::io::Result<Self> {
        let mut app = App::wrapping(Document::new(), plugins);
        app.session = session;
        // Before the tabs, because the language a tab opens in is decided when
        // it is made: a file the imported set claims would otherwise be
        // highlighted by the built-in table for the whole session.
        app.langs = load_langs();
        // The extensions and words the user added to a built-in language, read
        // before the first document for the reason the languages above are: the
        // language a tab opens in is decided when it is made.
        nn_shared::userlang::load();
        app.report_language_problems();
        // The two folders a language describes: one file per language, in the
        // configuration directory, read once for the launch.
        app.apis = nn_core::api::ApiSet::load(None, nn_core::api::ApiSet::user_dir().as_deref());
        app.function_lists = nn_core::functionlist::FunctionLists::load(
            None,
            nn_core::functionlist::FunctionLists::user_dir().as_deref(),
        );
        app.load_find_history();
        app.launch_tabs(path)?;
        if let Some(path) = path {
            // The file the command line named is a recent one, as it is in the
            // window: it is the last file this shell was asked to open. A name
            // that is not on the disk is skipped by `record_recent`, because a
            // buffer for a file that has never been written is not somewhere the
            // user has been.
            app.record_recent(&absolute(path));
        }
        app.rebuild_menus();
        Ok(app)
    }

    /// The tabs a launch opens: the session's, then the file on the command line
    /// if the session has not got it.
    ///
    /// The session comes back whatever the command line said. Naming a file used
    /// to mean that file and nothing else -- the session's tabs were reopened
    /// only when the command line was empty -- so closing a shell full of
    /// documents and reopening it from a file manager left one tab standing,
    /// which is not what the shell before it had shown. The window had the same
    /// rule and the same fault; both now read `Session::launch_paths`.
    ///
    /// A session entry whose file has gone is skipped, as it always was, and one
    /// the session names twice is opened once: two tabs on one file are two
    /// buffers writing over each other. The named file is not skipped -- a name
    /// that cannot be read is the launch's answer, because it is what the user
    /// asked for.
    fn launch_tabs(&mut self, named: Option<&Path>) -> std::io::Result<()> {
        let named = named.map(absolute);
        let mut tabs: Vec<Tab> = Vec::new();
        for path in self.session.launch_paths(named.as_deref()) {
            if tabs
                .iter()
                .any(|tab| tab.editor.doc.path() == Some(path.as_path()))
            {
                continue;
            }
            let is_named = named.as_deref() == Some(path.as_path());
            // `open` rather than `from_file` for the named file: a name that is
            // not there yet is a blank page for it, and its first save creates
            // the file. A session entry is the other way round -- a file that is
            // gone is not a tab to reopen.
            //
            // Through the opener, so a big file hands back its first page and
            // keeps reading: the shell draws before the read is over, as it does
            // for a file the browser answered with.
            let mut waiting = None;
            let doc = if is_named {
                let (doc, opening) = nn_core::opening::open_or_blank(&path)?;
                waiting = opening;
                doc
            } else {
                match Document::from_file(&path) {
                    Ok(doc) => doc,
                    // The file was moved or deleted. With the switch on the tab
                    // comes back as an empty read-only placeholder, which keeps
                    // the row in the session and refuses a save over a file that
                    // is merely not mounted today; with it off the entry is
                    // dropped, as it always was. A file that is there and
                    // unreadable is dropped either way, because a placeholder
                    // would be a save away from replacing it.
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound
                            && self.settings.remember_inaccessible =>
                    {
                        let mut doc = Document::open(&path)?;
                        doc.set_read_only(true);
                        doc
                    }
                    Err(_) => continue,
                }
            };
            let mut tab = Tab::new(doc, &self.langs);
            // Where the caret was, in the units the core counts in: a zero-based
            // line, and a column of characters. Looked up by path rather than by
            // position, because an entry that was skipped would shift every later
            // one by a row.
            if let Some(saved) = self.session.tabs.iter().find(|saved| saved.path == path) {
                tab.editor.goto_position(saved.line, saved.column);
                tab.pinned = saved.pinned;
                tab.colour = saved.colour;
                // The language the tab was highlighted with, when its name is
                // still one this build knows. A language that has gone leaves
                // the extension's answer in place, which is what the file would
                // have opened as on its own.
                if let Some(language) = saved.language.as_deref() {
                    if let Some(language) = Language::by_name(&self.langs, language) {
                        tab.set_language(&self.langs, language);
                    }
                }
                // The folds, the bookmarks and what was on screen. Best-effort
                // by design: the file may have changed since, and a fold on a
                // line that can no longer hold one is dropped by `apply`.
                saved.view.apply(&mut tab.editor.doc);
                tab.scroll_line = saved.view.top;
                tab.scroll_col = saved.view.left;
            }
            tabs.push(tab);
            // The page is on screen and the rest is on a thread: the line that
            // says so goes up as the tab does, so a big file named on the launch
            // line is never a shell that looks idle.
            if let Some(opening) = waiting {
                let said = loading_line(&opening);
                self.loading.push(opening);
                self.say(&said, false);
            }
        }
        // A blank page when there is nothing else to show, and one more of them
        // when the row says so -- Notepad++'s `Always open a new document in
        // addition at startup`. It joins the session's tabs rather than
        // replacing them.
        let mut extra_blank = false;
        if tabs.is_empty() {
            tabs.push(self.blank_tab());
        } else if self.settings.new_document_at_startup {
            tabs.push(self.blank_tab());
            extra_blank = true;
        }
        // The file the command line named is the one in front, because it is what
        // the user asked to see; the blank page when one was asked for and
        // nothing was named; the session's own active index otherwise.
        self.active = match &named {
            Some(path) => tabs
                .iter()
                .position(|tab| tab.editor.doc.path() == Some(path.as_path()))
                .unwrap_or(tabs.len() - 1),
            None if extra_blank => tabs.len() - 1,
            None => self.session.active.min(tabs.len() - 1),
        };
        self.tabs = tabs;
        Ok(())
    }

    /// Writes the session, for the loop that is leaving.
    ///
    /// Not called on every open: the file belongs to both front-ends, so it is
    /// written once, when this shell is done, out of the copy it read at startup
    /// with the tabs it has now.
    pub fn save_session(&self) {
        // Both directions of the switch are decided in one place, so a caller
        // cannot honour the read and forget the write.
        if self.no_session {
            return;
        }
        self.session_now().save();
    }

    /// Reads the find bar's history, the one file it shares with the window.
    ///
    /// Read at startup rather than when the bar opens, so a pattern searched for
    /// in the window is in the terminal's `Ctrl+P` without the bar having been
    /// opened twice.
    fn load_find_history(&mut self) {
        let Some(path) = nn_core::paths::config_file("find_history.txt") else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let history = nn_shared::history::History::parse(&text);
        self.find.set_history(history.find, history.replace);
    }

    /// Writes the find bar's history, for the loop that is leaving.
    ///
    /// Both fields are read after `remember`, which the bar does itself as it
    /// closes: quitting with a half-typed pattern is neither a search nor
    /// anything to keep.
    pub fn save_find_history(&self) {
        let Some(path) = nn_core::paths::config_file("find_history.txt") else {
            return;
        };
        let history = nn_shared::history::History {
            find: self.find.history().to_vec(),
            replace: self.find.replacement_history().to_vec(),
        };
        let dir_ok = path.parent().is_none_or(|dir| {
            std::fs::create_dir_all(dir).is_ok()
        });
        if dir_ok {
            let _ = std::fs::write(&path, history.render());
        }
    }

    /// How long until the next snapshot of the unsaved buffers.
    ///
    /// The window's timer, asked the same way and answered by the same rule in
    /// `nn_shared::snapshot`: `None` when the feature is off or there is nothing
    /// unsaved, which is the loop's answer not to wake for it, and a zero wait
    /// when the interval has already elapsed.
    pub fn snapshot_in(&self) -> Option<std::time::Duration> {
        nn_shared::snapshot::autosave_wait(
            self.settings.autosave_seconds,
            self.any_dirty(),
            self.last_snapshot.elapsed(),
        )
    }

    /// Whether any buffer in either pane has unsaved changes.
    ///
    /// Both panes, because a split hides half the open files from every command
    /// that says "all documents", and one edited buffer behind the other one is
    /// still work a crash would cost.
    fn any_dirty(&self) -> bool {
        let here = self.tabs.iter().any(|tab| tab.editor.doc.is_dirty());
        let there = self
            .other
            .as_ref()
            .is_some_and(|pane| pane.tabs.iter().any(|tab| tab.editor.doc.is_dirty()));
        here || there
    }

    /// Writes every modified buffer into the snapshot directory.
    ///
    /// The window's function, and its reasons: only the modified ones, because a
    /// clean buffer is already on disk; the text before the manifest, so a crash
    /// between the two leaves a manifest naming a file that is not there, which
    /// the restore skips, rather than one naming files that were never written.
    ///
    /// Called by the loop, not by [`App::handle`]: a keystroke handler that wrote
    /// to the disk would put a document's whole text through the allocator on the
    /// press that ends a line.
    /// Hands the periodic snapshot to the writer thread.
    ///
    /// The frame thread pays one rope refcount per dirty buffer and a channel
    /// send; the copy, the write and the fsync happen on the writer. A tick that
    /// finds it still busy is dropped rather than queued: a snapshot that lands
    /// behind a seven-second-old one is one nobody would restore.
    pub fn snapshot_tick(&mut self) {
        self.last_snapshot = std::time::Instant::now();
        let now_key: Vec<(Option<PathBuf>, u64)> = self
            .tabs
            .iter()
            .chain(
                self.other
                    .as_ref()
                    .map(|pane| pane.tabs.iter())
                    .into_iter()
                    .flatten(),
            )
            .filter(|tab| tab.editor.doc.is_dirty())
            .map(|tab| {
                (
                    tab.editor.doc.path().map(Path::to_path_buf),
                    tab.editor.doc.revision(),
                )
            })
            .collect();
        if now_key.is_empty() {
            nn_shared::snapshot::Snapshot::clear();
            self.snapshot_key.clear();
            return;
        }
        if now_key == self.snapshot_key {
            return;
        }
        let mut buffers = Vec::new();
        let mut entries = Vec::new();
        for tab in self.tabs.iter().chain(
            self.other
                .as_ref()
                .map(|pane| pane.tabs.iter())
                .into_iter()
                .flatten(),
        ) {
            if !tab.editor.doc.is_dirty() {
                continue;
            }
            let index = entries.len();
            let caret = tab.editor.caret();
            let line = tab.editor.doc.char_to_line(caret);
            let column = caret - tab.editor.doc.line_to_char(line);
            entries.push(nn_shared::snapshot::SnapshotEntry {
                path: tab.editor.doc.path().map(Path::to_path_buf),
                line,
                column,
                file: nn_shared::snapshot::Snapshot::file_name(index),
            });
            buffers.push((
                nn_shared::snapshot::Snapshot::file_name(index),
                tab.editor.doc.text_snapshot(),
            ));
        }
        self.snapshot_writer.submit(buffers, entries, now_key);
    }

    /// Takes the answer the writer thread left, if one is waiting.
    pub fn poll_snapshot(&mut self) {
        let Some((key, result)) = self.snapshot_writer.poll() else {
            return;
        };
        match result {
            Ok(()) => self.snapshot_key = key,
            Err(error) => {
                self.say(
                    &format!("the unsaved buffers could not be written aside: {error}"),
                    true,
                );
            }
        }
    }

    pub fn save_snapshot(&mut self) {
        self.last_snapshot = std::time::Instant::now();
        // Nothing has moved since the last tick: the dirty buffers are the ones
        // it already wrote, at the revisions it wrote. Rewriting them would copy
        // every dirty document and write it again for no new bytes -- the
        // window's rule, and the reason it exists.
        let now_key: Vec<(Option<PathBuf>, u64)> = self
            .tabs
            .iter()
            .chain(
                self.other
                    .as_ref()
                    .map(|pane| pane.tabs.iter())
                    .into_iter()
                    .flatten(),
            )
            .filter(|tab| tab.editor.doc.is_dirty())
            .map(|tab| {
                (
                    tab.editor.doc.path().map(Path::to_path_buf),
                    tab.editor.doc.revision(),
                )
            })
            .collect();
        if !now_key.is_empty() && now_key == self.snapshot_key {
            return;
        }
        let mut lost = false;
        let second = self
            .other
            .as_ref()
            .map(|pane| pane.tabs.iter())
            .into_iter()
            .flatten();
        let mut entries = Vec::new();
        for tab in self.tabs.iter().chain(second) {
            if !tab.editor.doc.is_dirty() {
                continue;
            }
            let index = entries.len();
            if nn_shared::snapshot::Snapshot::write_document(index, &tab.editor.doc).is_err() {
                // A buffer that could not be written makes the whole set
                // incomplete, and an incomplete set is said rather than left to
                // look like a manifest of everything.
                lost = true;
                continue;
            }
            let caret = tab.editor.caret();
            let line = tab.editor.doc.char_to_line(caret);
            let column = caret - tab.editor.doc.line_to_char(line);
            entries.push(nn_shared::snapshot::SnapshotEntry {
                path: tab.editor.doc.path().map(Path::to_path_buf),
                line,
                column,
                file: nn_shared::snapshot::Snapshot::file_name(index),
            });
        }
        if lost {
            // The manifest from before stays: it names work that is still worth
            // recovering, and replacing it with a set that is missing a buffer
            // would be losing a copy to record a loss.
            self.say("the unsaved buffers could not be written aside", true);
            return;
        }
        if entries.is_empty() {
            // Nothing unsaved, so any snapshot on disk is stale. Clearing it here
            // is what stops a clean exit from restoring buffers already saved.
            nn_shared::snapshot::Snapshot::clear();
            self.snapshot_key.clear();
            return;
        }
        if let Err(error) = (nn_shared::snapshot::Snapshot { entries }).save() {
            // The window refuses a close over this; the terminal warns on the row
            // instead, because its quit already asks about unsaved work.
            self.say(
                &format!("the unsaved buffers could not be written aside: {error}"),
                true,
            );
        } else {
            self.snapshot_key = now_key;
        }
    }

    /// Reopens the buffers a previous run left unsaved, and answers how many.
    ///
    /// The window's restore, in the same order and with the same rules. A buffer
    /// whose file the session has already reopened is replaced in place rather
    /// than opened twice, because the session and the snapshot describe the same
    /// tab and two copies of one file is how an edit gets lost. A buffer whose
    /// file has since been deleted comes back untitled: the path is lost, which
    /// is a nuisance, and the text is not, which is the promise.
    ///
    /// The directory is a parameter rather than read from the settings here, so
    /// a test can hand over a temporary one: the suite must never read, write or
    /// clear the snapshot of whoever runs it.
    fn restore_snapshot(
        &mut self,
        snapshot: &nn_shared::snapshot::Snapshot,
        dir: &Path,
        named: bool,
    ) -> usize {
        if snapshot.is_empty() {
            return 0;
        }
        // A fresh start opens one empty buffer. It is not something the user
        // asked for, so it goes once there is something real to show instead.
        let placeholder = self.tabs.len() == 1
            && self.tabs[0].editor.doc.path().is_none()
            && !self.tabs[0].editor.doc.is_dirty()
            && self.tabs[0].editor.doc.len_chars() == 0;
        let mut restored = 0;
        for entry in &snapshot.entries {
            let Ok(text) = nn_shared::snapshot::Snapshot::read_buffer_in(dir, &entry.file) else {
                continue;
            };
            let existing = entry.path.as_ref().and_then(|path| {
                self.tabs
                    .iter()
                    .position(|tab| tab.editor.doc.path() == Some(path.as_path()))
            });
            if let Some(index) = existing {
                // A file the launch named is still on its way in, and its tab
                // holds a read-only page of it. The recovered text is the whole
                // buffer, so it replaces the page, and the read-only -- which
                // only ever described a page -- goes with it. `finish_load` then
                // leaves the tab alone, because it has been written to.
                let arriving = entry
                    .path
                    .as_ref()
                    .is_some_and(|path| self.loading.iter().any(|opening| opening.path() == path));
                let tab = &mut self.tabs[index];
                if arriving {
                    tab.editor.doc.set_read_only(false);
                }
                tab.editor.doc.set_text(&text);
                // The snapshot holds buffers that were dirty when it was taken,
                // but the file may have been saved since -- by this program in
                // another window, or by anything else. A buffer whose text
                // already matches its file comes back clean, or the marker would
                // be permanent and the snapshot would never empty.
                tab.editor.doc.mark_clean_if_unchanged();
                tab.relex();
                tab.editor.goto_position(entry.line, entry.column);
                restored += 1;
                continue;
            }
            let mut doc = entry
                .path
                .as_ref()
                .and_then(|path| Document::from_file(path).ok())
                .unwrap_or_else(Document::new);
            doc.set_text(&text);
            doc.mark_clean_if_unchanged();
            let mut tab = Tab::new(doc, &self.langs);
            tab.editor.goto_position(entry.line, entry.column);
            self.tabs.push(tab);
            restored += 1;
        }
        if restored == 0 {
            return 0;
        }
        if placeholder {
            self.tabs.remove(0);
        }
        // A file named on the command line is the one the user asked to see, so
        // the recovered buffers queue behind it instead of taking the front.
        if !named {
            self.active = self.tabs.len() - 1;
        }
        let message = format!("Restored {restored} unsaved buffer(s) from the last session");
        self.say(&message, false);
        restored
    }

    /// Tells the app what its terminal sends for the key marked Backspace.
    ///
    /// Called by the shell as soon as the tty is open, because the menus print
    /// `Ctrl+H` beside Replace only where that key exists: on a terminal whose
    /// Backspace is `^H` the byte is a Backspace and the row would be a promise
    /// the chord cannot keep.
    pub fn set_erase(&mut self, erase: Erase) {
        if self.erase == erase {
            return;
        }
        self.erase = erase;
        self.rebuild_menus();
    }

    /// Wraps a document that is already in memory.
    ///
    /// The tests' way in: a launch goes through `open_from`, which is the one
    /// caller that has a `-noPlugin` to answer.
    #[cfg(test)]
    pub fn with_document(doc: Document) -> Self {
        Self::wrapping(doc, true)
    }

    /// Wraps `doc`, reading the plugin folder or leaving it alone.
    ///
    /// The folder is a parameter rather than a field set afterwards because a
    /// plugin is loaded when it is discovered and switched on: reading it and
    /// then dropping it would have run the `init` of every plugin the settings
    /// name, which is the half of `-noPlugin` that has effects.
    fn wrapping(doc: Document, plugins: bool) -> Self {
        // Read once, so the interval on disk is both the setting in force and
        // the one the timer starts from: read twice, a settings file written
        // between the two calls would make the first reading look like a
        // change the user had just made.
        let settings = Settings::load();
        let autosave = settings.autosave_seconds;
        // The style tables come from the stem the same file names, so they are
        // read here rather than from a second read of the file.
        let stylers = nn_shared::styles::load_settings(&settings);
        // Empty here rather than read here: `open_from` loads the languages once
        // for a launch, and a test built through `with_document` must not pick up
        // the definitions of whoever runs the suite. A document with no path
        // claims nothing either way.
        let langs = UdlSet::new();
        let mut app = App {
            tabs: vec![Tab::new(doc, &langs)],
            active: 0,
            other: None,
            split: Split::None,
            focused_second: false,
            view_cols: 0,
            view_rows: 0,
            menus: {
                let mut menus = Menus::new(
                    &Keymap::default(),
                    &[],
                    false,
                    &[],
                    &[],
                    &[],
                    &[],
                    &[],
                    Erase::CtrlH,
                );
                menus.set_permanent(!settings.hide_menu_bar);
                menus
            },
            strip_menu: StripMenu::default(),
            distraction_free: false,
            // Empty here rather than read here, for the same reason the
            // languages are: a launch reads both folders once in `open_from`,
            // and a test built through `with_document` must not pick up the
            // definitions of whoever runs the suite.
            apis: nn_core::api::ApiSet::new(),
            function_lists: nn_core::functionlist::FunctionLists::new(),
            vocabulary: nn_shared::vocabulary::Vocabulary::load(),
            history: nn_shared::clipboard::History::new(),
            picker: Picker::new(),
            browser: Browser::new(),
            clipboard: None,
            clipboard_bytes: None,
            column_mode: false,
            catalog: None,
            session: Session::default(),
            no_session: false,
            pending_hash: None,
            prefs: Prefs::new(),
            styles: Styles::new(),
            udl: Udl::new(),
            langs,
            plugins: Plugins::new(None, &[]),
            plugin_panels: PluginPanels::new(),
            no_plugins: false,
            playground_colour: crate::term::per_cell_colour(),
            playground: None,
            last_frame: std::time::Instant::now(),
            last_poll: std::time::Instant::now(),
            screen: [80, 24],
            visits: 0,
            find: Find::new(),
            smart: Vec::new(),
            smart_key: (usize::MAX, nn_shared::smart::Key::default()),
            other_smart: Vec::new(),
            other_smart_key: (usize::MAX, nn_shared::smart::Key::default()),
            results: Results::new(),
            changes: ChangeHistory::new(),
            changes_tab: usize::MAX,
            symbols: Symbols::new(),
            docs: Docs::new(),
            mru: nn_shared::mru::Mru::new(),
            recorder: Macro::new(),
            pending_macro: None,
            workspace: Workspace::new(),
            projects: nn_core::project::load(),
            project_slot: None,
            charset: Charset::new(),
            updates: nn_shared::update::Flow::new(
                nn_shared::update::current_version(),
                nn_shared::update::Target::detect(),
                // The terminal's loop already wakes every `TICK_MS` for the
                // clock, so the thread that finishes has nothing to interrupt:
                // `advance` reads the channel on the next frame.
                || {},
            ),
            pending_update: false,
            update_box: false,
            loading: Vec::new(),
            running: runlog::Running::new(),
            about: AboutBox::new(),
            confirm: Confirm::new(),
            close_after_save: false,
            pending_replace: None,
            pending_save_all: false,
            pending_reloads: std::collections::VecDeque::new(),
            reload_pending: None,
            close_all_pending: None,
            ghost: None,
            eggs: nn_shared::ghost::eggs_enabled(
                nn_core::paths::config_app_dir().as_deref(),
            ),
            shortcuts: Shortcuts::new(),
            prompt: Prompt::new(),
            complete: Completion::new(),
            hint: ParamHint::new(),
            declarations: nn_shared::hint::Declarations::default(),
            settings,
            keymap: Keymap::default(),
            // The usual terminal until the shell says otherwise, which it does
            // once the tty is open -- before anything is drawn.
            erase: Erase::CtrlH,
            palette: Palette::of(&nn_shared::theme::Theme::DARK),
            palette_language: String::new(),
            stylers,
            theme: nn_shared::theme::Theme::DARK,
            show_whitespace: false,
            show_eol: false,
            show_indent_guides: false,
            show_non_printing: false,
            show_control_chars: false,
            show_wrap_symbol: false,
            message: None,
            plugin_field: None,
            quit_armed: false,
            last_snapshot: std::time::Instant::now(),
            snapshot_key: Vec::new(),
            snapshot_writer: nn_shared::snapshot::SnapshotWriter::new(),
            autosave_was: autosave,
            quit: false,
        };
        // Before the first frame, so a terminal started twice reads the same way,
        // in the same language and the same colours.
        app.apply_settings();
        // Plugins switch on last, because the list of what to run is in the file
        // that was just applied. Nothing has run before this point, which is what
        // "disabled until enabled" means in this front-end too.
        app.no_plugins = !plugins;
        if plugins {
            let dir = nn_core::paths::config_file("plugins");
            app.plugins = Plugins::new(dir, &app.settings.enabled_plugins);
            app.sync_plugin_menu();
            nn_shared::pluginlang::set_names(&app.plugins.names());
            // What those plugins put on screen at load time, if anything: the
            // host is the only thing that knows, and a panel opened before this
            // frame is one the band has to have room for.
            app.sync_plugin_panels();
            // `NPPN_READY` is the one event a plugin is guaranteed: it is told
            // once the list of what to run has been read and nothing has run yet.
            app.notify_plugins(Notify::Ready);
        }
        app
    }

    /// Hands `message` to every running plugin, once.
    ///
    /// The bar says the last thing said, because that is the most recent answer
    /// and there is one row to say it in. An empty line is what a handler logs
    /// when it logs the sender of a launch argument, which is nobody, so empty
    /// lines are skipped rather than clearing the bar.
    fn deliver_plugin_message(&mut self, message: &str) {
        let text = self.tab().editor.doc.text();
        let context = {
            let editor = &self.tab().editor;
            Context {
                text: &text,
                caret: editor.doc.char_to_byte(editor.caret()),
                selection: (
                    editor.doc.char_to_byte(editor.selection_start()),
                    editor.doc.char_to_byte(editor.selection_end()),
                ),
                read_only: editor.doc.is_read_only(),
            }
        };
        let lines = self.plugins.broadcast(&context, message);
        if let Some(line) = lines.iter().rev().find(|line| !line.is_empty()) {
            let line = line.clone();
            self.say(&line, false);
        }
    }

    /// Tells every running plugin that `event` has happened.
    ///
    /// The same words as `deliver_plugin_message`: the bar says the last thing a
    /// handler logged, and an empty line is skipped rather than clearing it. The
    /// context is the document in front, or an empty one when there is no tab --
    /// `Ready` and `Shutdown` arrive either side of any document, and a handler
    /// that asks about one gets the answer `Context` already gives an untitled
    /// buffer.
    fn notify_plugins(&mut self, event: Notify) {
        // Nothing running means nothing to tell, and a document bigger than a
        // plugin's memory cannot be handed over at all: neither is worth copying
        // the document for.
        if !self.plugins.is_running() {
            return;
        }
        if self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.editor.doc.len_chars() > Plugins::capacity())
        {
            return;
        }
        let (text, caret, selection, read_only) = match self.tabs.get(self.active) {
            Some(tab) => (
                tab.editor.doc.text(),
                tab.editor.doc.char_to_byte(tab.editor.caret()),
                (
                    tab.editor.doc.char_to_byte(tab.editor.selection_start()),
                    tab.editor.doc.char_to_byte(tab.editor.selection_end()),
                ),
                tab.editor.doc.is_read_only(),
            ),
            None => (String::new(), 0, (0, 0), false),
        };
        let context = Context {
            text: &text,
            caret,
            selection,
            read_only,
        };
        let lines = self.plugins.notify(&context, event);
        if let Some(line) = lines.iter().rev().find(|line| !line.is_empty()) {
            let line = line.clone();
            self.say(&line, false);
        }
    }

    /// The tab in front, which is what a command acts on.
    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    /// The tab in front, for the parts of it a command writes.
    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// The editor of the tab in front, for an edit.
    ///
    /// Apart from `tab_mut`, because most of the shell only ever wants the
    /// document, and `self.editor().insert(..)` says what the line does without
    /// spelling out which tab it does it to.
    fn editor(&mut self) -> &mut Editor {
        &mut self.tabs[self.active].editor
    }

    /// The escapes the screen is painted with.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// The settings, for a test that wants to set one before the first frame.
    #[cfg(test)]
    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// Points the shell at another plugin folder, for a test that must not read
    /// the one on the machine it runs on.
    #[cfg(test)]
    pub fn set_plugins(&mut self, plugins: Plugins) {
        self.plugins = plugins;
        self.sync_plugin_menu();
        nn_shared::pluginlang::set_names(&self.plugins.names());
        self.sync_plugin_panels();
    }

    /// Picks the playground's tier, for a test that has no terminal to ask.
    #[cfg(test)]
    pub fn set_playground_colour(&mut self, colour: bool) {
        self.playground_colour = colour;
    }

    /// Puts the default settings in force, for a test that must not read the
    /// settings file of whoever runs the suite.
    #[cfg(test)]
    pub fn use_default_settings(&mut self) {
        self.settings = Settings::default();
        self.apply_settings();
    }

    /// Runs a command, for the audit that checks every one of them answers.
    #[cfg(test)]
    pub fn probe(&mut self, action: Action) {
        self.run(action);
    }

    /// Puts the preferences the editor itself reads into the editor in front.
    ///
    /// Called from the key handler rather than from `apply_settings` alone: the
    /// dialog writes the settings and then calls it, but a tab opened afterwards
    /// is a new editor with the defaults, and one line here is a great deal
    /// simpler than remembering every place a tab is built. Three settings so
    /// far -- how it indents, what it calls a word (which the completion list
    /// reads too), and where it stops highlighting.
    fn sync_editor(&mut self) {
        // The two values a language can override are asked for by name; the two
        // that are about the keystroke come straight from the settings.
        let name = self.tab().language.name(&self.langs);
        let (width, using) = self.settings.indentation(Some(&name));
        let indent = nn_core::Indent {
            width: usize::from(width),
            space: using == nn_shared::settings::IndentUsing::Space,
            backspace_unindents: self.settings.backspace_unindents,
            auto: self.settings.auto_indent,
        };
        let words = self.settings.words();
        let large = self.settings.large_file_limit();
        // Read before the editor borrows `self` mutably, like the ones above.
        let pairs = self.settings.auto_pairs();
        let editor = self.editor();
        editor.set_indentation(indent);
        editor.set_words(words.clone());
        editor.set_auto_pairs(pairs);
        editor.set_large_limit(large);
        self.complete.set_words(words);
    }

    /// Puts the settings that change how the program looks into force.
    ///
    /// Everything else a setting can change -- a backup, an autosave, a run
    /// command -- happens where it is used; these three are the ones the screen
    /// is drawn with, so they are built once here rather than looked up per cell.
    fn apply_settings(&mut self) {
        self.apply_theme();
        // Where the search is drawn, not what it searches: the pattern, the marks
        // and the matches are untouched by the preference, which is what the
        // window's own `set_floating` says too.
        self.find.set_floating(self.settings.find_floating);
        // The bar comes back the way it was left, which is what the window does
        // with the same four values.
        self.find.set_remembered(
            self.settings.find_case,
            self.settings.find_word,
            self.settings.find_mode,
            self.settings.find_wrap,
        );
        // And what the whole-word chip means by a word, which the Delimiter page
        // decides: the window hands the same list to its own bar.
        self.find.set_words(self.settings.words());
        self.apply_language();
        // The dock follows links only when the row says so, and the row is read
        // here rather than on the next scan so that an open tree changes with
        // the dialog.
        if self.workspace.is_open() {
            self.workspace
                .tree_mut()
                .set_follow_symlinks(self.settings.follow_symlinks);
        }
        self.keymap = self.settings.keymap.clone();
        self.apply_virtual_space();
        self.bind_focus_other();
        // The imported theme last, because a file wins over the theme choice and
        // the colours stepped by hand: it is the whole palette, and the window
        // resolves the two in the same order.
        self.apply_saved_theme();
        // Turning autosave off has to take the snapshot with it. Leaving it
        // behind would restore buffers on the next launch that the user had
        // already decided not to keep. Only the change matters: a setting that
        // was already zero is not a user turning it off, and clearing on every
        // launch would be this shell deleting a file it did not write.
        if self.autosave_was != 0 && self.settings.autosave_seconds == 0 {
            nn_shared::snapshot::Snapshot::clear();
        }
        self.autosave_was = self.settings.autosave_seconds;
        // The File menu's list is built from the settings, so a row about it
        // means the tree is rebuilt when the dialog closes: the count decides
        // how many rows, the submenu decides where they stand.
        self.rebuild_menus();
    }

    /// Puts the theme an imported `stylers.xml` holds onto the screen.
    ///
    /// Read from the file every time rather than cached beside the palette, so an
    /// edit to it takes effect on the next start without a second import. A path
    /// that no longer resolves leaves the theme choice alone: a user who deleted
    /// the file does not need to be told about it on every launch.
    fn apply_saved_theme(&mut self) {
        let Some(path) = self.settings.theme_path.clone() else {
            return;
        };
        let Some(theme) = nn_shared::theme::saved_theme(&path) else {
            return;
        };
        self.palette = Palette::of(&theme);
        self.theme = theme;
    }

    /// Binds `Focus on Another View` to `F6`, unless something else already runs
    /// on it.
    ///
    /// The one chord this front-end adds, and the reason it exists is that the
    /// window's way of moving the focus is a click: `Focus on Another View` is in
    /// the menu, and the window has no key for it because it does not need one. A
    /// terminal has no pointer, so the command gets a key here -- Turbo Vision's
    /// shells have put `F6` on exactly this since DOS -- and the binding goes
    /// through the keymap like every other, so the preferences dialog shows it and
    /// a user who wants another key gets another key.
    fn bind_focus_other(&mut self) {
        if !self.keymap.display(Action::FocusOtherView).is_empty() {
            return;
        }
        let chord = Chord {
            ctrl: false,
            shift: false,
            alt: false,
            key: KeyName::Function(6),
        };
        if self.keymap.lookup(&chord).is_some() {
            return;
        }
        self.keymap.set(Action::FocusOtherView, chord);
    }

    /// Resolves the theme the settings name into the escapes the screen uses.
    ///
    /// `None` for the desktop's light or dark preference, because a terminal has
    /// no such setting to ask: it is told its colours by the terminal, which
    /// reports none back. `System` therefore means dark here, which is what the
    /// terminals that draw a light page are in the minority about.
    fn apply_theme(&mut self) {
        // The Dark Mode row's two halves, in the order they layer: the palette
        // the theme names, the tone's tint over its chrome, then the sixteen
        // colours the Style Configurator has edited by hand.
        let theme = nn_shared::theme::settings_theme(&self.settings, None);
        self.theme = theme;
        // The set is read again here rather than only at startup: this is the
        // function every appearance setting goes through, so a `stylers.xml`
        // saved by the Style Configurator or dropped into the folder is picked
        // up on the next settings change instead of at the next launch.
        self.stylers = nn_shared::styles::load_settings(&self.settings);
        self.palette_language.clear();
        self.sync_palette();
    }

    /// Rebuilds the escapes when the document in front draws in another language.
    ///
    /// The grid shows one document at a time, so the palette is one document's:
    /// a frame whose language differs from the one the escapes were built for
    /// rebuilds them once and then draws. `set_language` and a tab switch both
    /// end in a frame, which is why neither has to remember this.
    fn sync_palette(&mut self) {
        let language = self.tab().language.name(&self.langs);
        if language == self.palette_language {
            return;
        }
        self.palette = Palette::of_language(&self.theme, &self.stylers, &language);
        self.palette_language = language;
    }

    /// Loads the localization the settings name, and the list the dialog offers.
    ///
    /// A file that will not parse leaves the bar and the dialog in English and
    /// says so: refusing to start over a translation would cost the user their
    /// editor for a cosmetic fault. The window answers the same way for the same
    /// reason.
    fn apply_language(&mut self) {
        let dirs = nn_core::paths::localization_dirs();
        let installed = Catalog::languages_cached(&dirs);
        let catalog = match self.settings.language.as_deref() {
            Some(file) => match Catalog::load(&dirs, file) {
                Ok(catalog) => Some(catalog),
                Err(error) => {
                    self.say(&format!("language: {error}"), true);
                    None
                }
            },
            None => None,
        };
        self.prefs.set_languages(&installed);
        self.prefs.set_catalog(catalog.clone());
        self.find.set_catalog(catalog.clone());
        self.prompt.set_catalog(catalog.clone());
        self.menus.set_catalog(catalog.clone());
        // Kept as well, because the bar is rebuilt whenever a recent file is
        // added and the catalogue has to go back into the new tree.
        self.catalog = catalog;
    }

    /// Rebuilds the bar with the recent files it now has.
    ///
    /// The recent list is part of the shared tree rather than a list the File
    /// menu reads when it opens, so a new entry means a new tree. That is a few
    /// hundred rows of text built once per open command -- not on a keystroke --
    /// and nothing else in the shell reads the tree between one open and the
    /// next.
    fn rebuild_menus(&mut self) {
        // The count is a setting and the list is longer than it: the row says
        // how many of the remembered files the menu lists, so the slice is what
        // decides, and the indices `Action::OpenRecent` carries still count from
        // the top of both.
        let recent: Vec<String> = self
            .session
            .recent
            .iter()
            .take(self.settings.recent_count)
            .map(|path| match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => path.display().to_string(),
            })
            .collect();
        let macros = self.settings.macros.labels();
        let runs = self.settings.runs.labels();
        let languages = self.langs.names().iter().map(|n| n.to_string()).collect::<Vec<_>>();
        // The plugins that bring a lexer are the languages this build did not
        // compile in, so the row is built from the host's own answer rather than
        // from a list the shell keeps beside it.
        let language_plugins = self.plugins.lexer_plugins();
        let mut menus = Menus::new(
            &self.keymap,
            &recent,
            self.settings.recent_submenu,
            &macros,
            &runs,
            &languages,
            self.langs.problems(),
            &language_plugins,
            self.erase,
        );
        menus.set_catalog(self.catalog.clone());
        menus.set_plugins(&self.plugins.inventory());
        menus.set_permanent(!self.settings.hide_menu_bar);
        self.menus = menus;
    }

    /// Opens the playground, or gives the editor back.
    ///
    /// The seed is the window's recipe: the clock, turned, and the number of times
    /// the mode has been opened in this session, so two visits in one minute are
    /// not the same page.
    fn toggle_playground(&mut self) {
        if self.playground.is_some() {
            self.playground = None;
            return;
        }
        let clock = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_secs())
            .unwrap_or(0);
        let seed = clock.rotate_left(17) ^ self.visits;
        self.visits = self.visits.wrapping_add(1);
        self.playground = Some(Playground::new(
            seed,
            self.screen,
            &self.theme,
            self.playground_colour,
        ));
        self.last_frame = std::time::Instant::now();
    }

    /// How long the loop waits for a key before looking at the window again.
    ///
    /// Two hundred milliseconds is the resting rate: a shell that redraws five
    /// times a second with nothing happening is a shell that has decided nobody is
    /// reading. A page of walking text is the one thing that has to move, so the
    /// mode asks for its own tick -- faster in colour than in characters -- and the
    /// editor's rate is untouched by it being there.
    pub fn tick_ms(&self) -> i32 {
        // A command that finished has an answer waiting on a channel, and a
        // channel is not an event: while one is out the loop wakes quickly
        // enough that its output lands without a keypress behind it.
        if self.running.busy() {
            return RUNNING_TICK_MS;
        }
        // A script that is still arriving needs the loop awake between keys, the
        // way a command's output does: an answer on a clock is not an event.
        if self.ghost.is_some() {
            return GHOST_TICK_MS;
        }
        match &self.playground {
            Some(play) => play.tick_ms(),
            None => TICK_MS,
        }
    }

    /// Steps the clock: one frame's worth of the playground, and nothing at all
    /// when the mode is not up.
    ///
    /// `dt` is capped because a machine that was suspended for an hour should not
    /// land the kitten an hour into the future on the frame it wakes up, and
    /// because a clock that goes backwards must not step it at all.
    pub fn advance(&mut self) {
        // The automatic check: once a day, and only by a copy that can install
        // what it finds. It runs on a thread, so the frame that starts it is not
        // the frame that waits for the network.
        if self.updates.may_check() {
            self.updates.start_check();
        }
        self.pump_updates();
        self.pump_runs();
        self.pump_loads();
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        if let Some(play) = &mut self.playground {
            play.step(dt.clamp(0.0, 0.25), self.screen);
        }
        // Ghost typing is the other clock this loop keeps: the same frame, the
        // same capped step, and nothing at all when no launch asked for it.
        if self.ghost.is_some() {
            self.type_ghost(dt.clamp(0.0, 0.25));
        }
        // Once a second rather than once a frame, which is the window's cadence
        // and its cost: one `stat` per open file per second is microseconds, and
        // the loop is woken five times a second for the clock anyway.
        if now.duration_since(self.last_poll) >= std::time::Duration::from_secs(1) {
            self.last_poll = now;
            self.poll_disk();
        }
    }

    /// Reads again any file that changed on disk, and says what it did.
    ///
    /// Polling rather than a watch, for the window's reason: a watch is a
    /// descriptor per file and a thread to service them, where a `stat` per open
    /// file per second cannot fail in a way that loses data.
    ///
    /// A dirty buffer is left alone -- the person's unsaved work wins, and the
    /// file is flagged instead -- unless the tab is monitored, where the newest
    /// bytes are the whole point of watching.
    fn poll_disk(&mut self) {
        let mode = self.settings.file_status;
        if mode == FileStatus::Off {
            return;
        }
        let follow = self.settings.scroll_after_reload;
        let silently = self.settings.update_silently;
        let active = self.active;
        let mut reloaded = 0usize;
        let mut conflicts = 0usize;
        let mut asked: Vec<std::path::PathBuf> = Vec::new();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if mode == FileStatus::Current && index != active {
                continue;
            }
            match poll_tab(tab, silently) {
                Polled::Nothing => {}
                Polled::Reloaded => {
                    reloaded += 1;
                    if follow {
                        scroll_to_end(tab);
                    }
                }
                Polled::Conflict => conflicts += 1,
                Polled::Asked => {
                    if let Some(path) = tab.editor.doc.path() {
                        asked.push(path.to_path_buf());
                    }
                }
            }
        }
        if let Some(pane) = &mut self.other {
            // `This document` means the one in front, and the other pane's tabs
            // are behind it however few of them there are.
            if mode == FileStatus::All {
                for tab in &mut pane.tabs {
                    match poll_tab(tab, silently) {
                        Polled::Nothing => {}
                        Polled::Reloaded => {
                            reloaded += 1;
                            if follow {
                                scroll_to_end(tab);
                            }
                        }
                        Polled::Conflict => conflicts += 1,
                        Polled::Asked => {
                            if let Some(path) = tab.editor.doc.path() {
                                asked.push(path.to_path_buf());
                            }
                        }
                    }
                }
            }
        }
        for path in asked {
            // The poll runs once a second and a question stays up until it is
            // answered, so the same file arrives here again and again: asking
            // twice about one file is a box the reader has to answer twice.
            if self.reload_pending.as_deref() != Some(path.as_path())
                && !self.pending_reloads.contains(&path)
            {
                self.pending_reloads.push_back(path);
            }
        }
        if reloaded > 0 {
            let text = nn_shared::host::disk_reloaded(reloaded);
            self.say(&text, false);
        }
        if conflicts > 0 {
            let text = nn_shared::host::disk_conflicts(conflicts);
            self.say(&text, true);
        }
        self.ask_next_reload();
    }

    /// Asks about the next file that changed on disk, if the box is free.
    ///
    /// One question at a time and in the order the poll met them, because the
    /// box is one box: two questions would be two answers to give to the same
    /// keystroke. A path whose tab has gone is skipped rather than asked about.
    fn ask_next_reload(&mut self) {
        if self.confirm.is_open() {
            return;
        }
        while let Some(path) = self.pending_reloads.pop_front() {
            if self.tab_at_path(&path).is_none() {
                continue;
            }
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            let question = self.tr_with(nn_shared::disk::RELOAD_QUESTION, &name);
            let answers: Vec<String> = nn_shared::disk::RELOAD_ANSWERS
                .iter()
                .map(|answer| self.tr(answer))
                .collect();
            let answers: Vec<&str> = answers.iter().map(String::as_str).collect();
            self.reload_pending = Some(path);
            // Escape has to mean `Keep`: the last answer is `Reload`, and the key
            // a reader presses to dismiss a box must not throw a buffer away.
            self.confirm.ask_cancelling(&question, &answers, 0);
            return;
        }
    }

    /// Reads `path` again into whichever tab holds it, and says so.
    ///
    /// Returns whether it could: a file that has been deleted between the
    /// question and the answer is not read, and the buffer keeps what it has.
    fn adopt_disk_change(&mut self, path: &std::path::Path) -> bool {
        let follow = self.settings.scroll_after_reload;
        let Some(tab) = self.tab_at_path(path) else {
            return false;
        };
        if tab.editor.doc.reload().is_err() {
            return false;
        }
        // A reload is the file's own text again: every step the stack holds
        // describes a document that no longer exists, and the save point goes
        // back to the top. This is the manual's note that a reload settles the
        // margin back to no colour.
        tab.editor.clear_history();
        tab.saved_depth = 0;
        tab.relex();
        // A plugin's mark is a line and a range, and both were about the text
        // the file no longer holds.
        tab.plugin_marks.clear();
        // The caret may now be past the end of a shorter file.
        let caret = tab.editor.caret();
        tab.editor.set_caret(caret);
        if follow {
            scroll_to_end(tab);
        }
        true
    }

    /// Keeps the buffer and flags the file as changed under it.
    fn keep_disk_change(&mut self, path: &std::path::Path) {
        if let Some(tab) = self.tab_at_path(path) {
            tab.editor.doc.note_disk_conflict();
        }
    }

    /// The tab holding `path`, in either pane.
    fn tab_at_path(&mut self, path: &std::path::Path) -> Option<&mut Tab> {
        let (tabs, other) = (&mut self.tabs, self.other.as_mut());
        let here = tabs
            .iter_mut()
            .find(|tab| tab.editor.doc.path() == Some(path));
        here.or_else(|| {
            other.and_then(|pane| {
                pane.tabs
                    .iter_mut()
                    .find(|tab| tab.editor.doc.path() == Some(path))
            })
        })
    }

    /// Turns tail -f on or off for the document in front.
    ///
    /// The reload itself is the poll's; the flag only decides what happens to a
    /// file that changed under unsaved edits. That is the whole difference between
    /// a file being edited and a file being watched.
    fn toggle_monitoring(&mut self) {
        let tab = &mut self.tabs[self.active];
        tab.monitoring = !tab.monitoring;
        let on = tab.monitoring;
        let name = strip_name(&tab.editor.doc);
        let text = nn_shared::host::monitoring_toggled(&name, on);
        self.say(&text, false);
    }

    /// Puts the Plugins menu back in step with what is installed.
    fn sync_plugin_menu(&mut self) {
        let rows = self.plugins.inventory();
        self.menus.set_plugins(&rows);
    }

    /// Reads the plugin folder again, keeping the plugins the settings name.
    ///
    /// A plugin dropped into the folder by hand does not need a restart, which is
    /// the window's rule and the reason the row is on the menu rather than in the
    /// manager: the manager lists what the folder held when it was read.
    fn reload_plugins(&mut self) {
        // `-noPlugin` is about the whole run, not about the start of it: a row
        // that read the folder now would enable every plugin the settings name,
        // which is the switch being undone by one key.
        if self.no_plugins {
            self.say("Plugins are off for this run (-noPlugin)", true);
            return;
        }
        self.plugins.reload(&self.settings.enabled_plugins);
        self.sync_plugin_menu();
        // A plugin that is no longer loaded has no panels and no language, and
        // one that is may have opened both while it was loading.
        nn_shared::pluginlang::set_names(&self.plugins.names());
        self.sync_plugin_panels();
        let (available, running) = self.plugins.counts();
        let failures = self.plugins.failures();
        let message = if failures == 0 {
            format!("{running} of {available} plugin(s) enabled")
        } else {
            format!("{running} of {available} plugin(s) enabled, {failures} failed")
        };
        self.say(&message, false);
    }

    /// Runs one command of one plugin over the document in front.
    ///
    /// The crossing is where the units change: the editor counts characters and a
    /// plugin counts bytes, so the text, the caret and the selection are converted
    /// here, once per command, rather than in every plugin that opens a document.
    /// A command that writes comes back as a whole document and replaces the
    /// buffer in one edit, so undo sees one step rather than a hundred; one that
    /// traps leaves the document alone and says why on the bar.
    fn run_plugin(&mut self, plugin: usize, command: usize) {
        let text = self.tab().editor.doc.text();
        // What a plugin may read besides the document in front: every tab, in
        // strip order. Taken once per command rather than kept in step, because
        // the list is a copy of every open document and a frame is not the
        // moment to take one.
        let documents =
            nn_shared::pluginworld::documents(self.tabs.iter().map(|tab| &tab.editor.doc));
        self.plugins.set_documents(documents);
        let context = {
            let editor = &self.tab().editor;
            Context {
                text: &text,
                caret: editor.doc.char_to_byte(editor.caret()),
                selection: (
                    editor.doc.char_to_byte(editor.selection_start()),
                    editor.doc.char_to_byte(editor.selection_end()),
                ),
                read_only: editor.doc.is_read_only(),
            }
        };
        let outcome = match self.plugins.run(plugin, command, &context) {
            Ok(outcome) => outcome,
            Err(error) => {
                self.say(&error, true);
                return;
            }
        };
        if let Some(new) = outcome.text {
            if new != text {
                // Replaced whole, in one edit: the plugin works on a copy and
                // hands back a document, so this is one undo step rather than one
                // per changed line.
                self.edit(|ed| {
                    let len = ed.doc.len_chars();
                    ed.replace_ranges(&[(0..len, new.clone())]);
                    true
                });
            }
        }
        // A selection *is* a caret with an anchor, so a command that sets one has
        // said where the user now is and a second answer would contradict it.
        if let Some((start, end)) = outcome.selection {
            let (start, end) = {
                let doc = &self.tab().editor.doc;
                (doc.byte_to_char(start), doc.byte_to_char(end))
            };
            self.editor().select_range(start..end);
        } else if let Some(caret) = outcome.caret {
            let caret = self.tab().editor.doc.byte_to_char(caret);
            self.editor().set_caret(caret);
        }
        self.editor().ensure_caret_visible();
        // The plugin's field before the log lines, which are behind them in the
        // order the reader reads: the field is a state, and the log is a trace
        // of what the command did.
        if let Some(status) = &outcome.status {
            self.set_plugin_field(status);
        }
        // What the plugin marked, as the whole of what it has marked: the host
        // has already applied its own clears and its cap, so this replaces the
        // list rather than adding to it -- and an empty list is a plugin that
        // took its marks back, which is why it is not skipped.
        self.tab_mut()
            .plugin_marks
            .set(&outcome.markers, &outcome.indicators);
        match outcome.log.len() {
            0 => {}
            1 => self.say(&outcome.log[0], false),
            _ => self.say(&outcome.log.join("; "), false),
        }
        // A command is where a plugin opens the panel it wants shown, so the
        // band is rebuilt from the host's own list before the next frame, and
        // the Plugins menu with it: the same command may have ticked one of its
        // own rows.
        self.sync_plugin_panels();
        self.sync_plugin_menu();
        // And the editor's own commands it asked for, after the document stopped
        // moving: the host queued the names rather than running them, and running
        // one here is the dispatch a menu row or a chord goes through.
        for name in &outcome.menu {
            match Action::from_menu(name) {
                Some(action) => self.run(action),
                None => self.say(&format!("no command called `{name}`"), true),
            }
        }
    }

    /// Takes the panels the host says are open as the band's own.
    ///
    /// Asked at the same three moments the window asks: after a command, after
    /// the manager flips a switch, and once the plugins are enabled at startup.
    fn sync_plugin_panels(&mut self) {
        self.plugin_panels.set(&self.plugins.panels());
    }

    /// Puts what a plugin said in the bar, in front of the line and column.
    ///
    /// An empty string is the plugin taking its field back, which is why it is
    /// a message of its own rather than a log line: a log line goes when the
    /// next one arrives, and a field is a state the plugin keeps.
    fn set_plugin_field(&mut self, status: &str) {
        self.plugin_field = if status.is_empty() {
            None
        } else {
            Some(status.to_string())
        };
    }

    /// Records `path` as a recent file, and puts the bar's File menu back in step.
    ///
    /// Only files that are on the disk are worth remembering: a buffer for a name
    /// that has never been written is not somewhere the user has been, which is
    /// the window's rule and the reason `Save As` records the name it just made.
    fn record_recent(&mut self, path: &Path) {
        if !path.exists() {
            return;
        }
        self.session.push_recent(path);
        self.rebuild_menus();
    }

    /// The session as it stands: every tab with a file, and the index that was
    /// in front.
    ///
    /// A buffer that has never been saved has no file to reopen, so it is not
    /// written; the window skips the same ones for the same reason. A pin and a
    /// colour are the tab's own now that the strip's menu can set them, so they
    /// are written from the tab rather than from the copy read at startup.
    fn session_now(&self) -> Session {
        let mut session = self.session.clone();
        session.tabs.clear();
        let mut active = 0;
        let mut kept = 0;
        for (index, tab) in self.tabs.iter().enumerate() {
            let Some(path) = tab.editor.doc.path() else {
                continue;
            };
            if index <= self.active {
                active = kept;
            }
            kept += 1;
            session.tabs.push(SessionTab {
                path: path.to_path_buf(),
                line: tab.editor.caret_line(),
                column: tab.editor.caret_column(),
                pinned: tab.pinned,
                colour: tab.colour,
                language: Some(tab.language.name(&self.langs)),
                wrap: None,
                view: TabView::capture(&tab.editor.doc, tab.scroll_line, tab.scroll_col),
            });
        }
        session.active = active.min(session.tabs.len().saturating_sub(1));
        session
    }

    /// Opens the tabs a session file names, and says how many it got.
    ///
    /// The file is the one the window writes and the one this shell restores
    /// from, read by `Session::parse`, so a session saved in either front-end
    /// opens in the other. A tab that cannot be read is left out rather than
    /// stopping the rest -- the same choice the window makes, and the count is
    /// how the reader learns one is missing.
    fn load_session_from(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                let said = format!("Cannot read {path}: {error}");
                self.say(&said, true);
                return;
            }
        };
        let session = Session::parse(&text);
        let before = self.tabs.len();
        for tab in &session.tabs {
            // A session that names another session would open it and not the
            // tabs it lists, which is recursion rather than a session. Notepad++
            // drops those entries for the same reason.
            if nn_shared::filekind::is_session_file(&self.settings.session_ext, &tab.path) {
                continue;
            }
            let path = tab.path.clone();
            self.show_file(&path);
        }
        let opened = self.tabs.len().saturating_sub(before);
        let said = format!(
            "Loaded {opened} of {} tab(s) from {path}",
            session.tabs.len()
        );
        self.say(&said, false);
    }

    /// Reads `path` as a workspace: its projects become the three slots, and
    /// the first panel shows what it names.
    ///
    /// Notepad++ gives one slot the file's path and reads that slot from it.
    /// This build has no per-slot file, so the file loads as the whole list, as
    /// the window does. A file that names no project is refused rather than
    /// emptying what the reader had.
    fn load_workspace(&mut self, path: &Path) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                self.say(&format!("cannot read {}: {error}", path.display()), true);
                return;
            }
        };
        let projects = nn_core::project::Projects::parse(&text);
        if projects.projects.is_empty() {
            self.say(&format!("{} names no project", path.display()), true);
            return;
        }
        let count = projects.projects.len();
        self.projects = projects;
        nn_core::project::save(&self.projects);
        self.open_project_panel(0);
        self.say(
            &format!("Loaded {count} project(s) from {}", path.display()),
            false,
        );
    }

    /// Writes the open tabs to the file the prompt named.
    ///
    /// Distinct from the session written on leaving: that one is restored on the
    /// next start, and this one is a snapshot the reader keeps, so the live
    /// session is left alone. `session_now` composes the bytes in both cases.
    fn save_session_to(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let session = self.session_now();
        match std::fs::write(path, session.render()) {
            Ok(()) => {
                let said = format!("Saved {} tab(s) to {path}", session.tabs.len());
                self.say(&said, false);
            }
            Err(error) => {
                let said = format!("Cannot write {path}: {error}");
                self.say(&said, true);
            }
        }
    }

    /// Digests the document, puts the digest on the clipboard and says it.
    fn hash_document(&mut self, hash: Hash) {
        let digest = hash.digest(self.editor().doc.text().as_bytes());
        let said = format!("{}: {digest}", hash.name());
        self.copy(digest);
        self.say(&said, false);
    }

    /// Digests the selection, or the whole document when nothing is selected.
    fn hash_selection(&mut self, hash: Hash) {
        let editor = &self.tabs[self.active].editor;
        let text = if editor.selection_len() > 0 {
            editor.selected_text()
        } else {
            editor.doc.text()
        };
        let digest = hash.digest(text.as_bytes());
        let said = format!("{}: {digest}", hash.name());
        self.copy(digest);
        self.say(&said, false);
    }

    /// Renames the file in front, and keeps the tab pointing at the new name.
    ///
    /// A bare name is taken as a name beside the old file rather than as a path
    /// from the working directory, which is what a reader typing `notes.txt`
    /// means. An existing target is refused before the rename, because a
    /// rename over a file loses it on a file system that allows it.
    fn rename_to(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        let Some(old) = self.tab().editor.doc.path().map(Path::to_path_buf) else {
            self.say("This tab has no file", false);
            return;
        };
        let given = Path::new(name);
        let target = if given.components().count() == 1 {
            old.with_file_name(given)
        } else {
            given.to_path_buf()
        };
        if target == old {
            return;
        }
        if target.exists() {
            let said = format!("{} already exists", target.display());
            self.say(&said, true);
            return;
        }
        match std::fs::rename(&old, &target) {
            Ok(()) => {
                self.tab_mut().editor.doc.set_path(&target);
                self.record_recent(&target);
                let said = format!("Renamed to {}", target.display());
                self.say(&said, false);
            }
            Err(error) => {
                let said = format!("Cannot rename: {error}");
                self.say(&said, true);
            }
        }
    }

    /// Steps back or forward through the edits, and says so at the ends.
    ///
    /// The window's words for the same two ends: this row walks the change
    /// history, so the oldest and the newest change are where it stops rather
    /// than somewhere it silently does nothing.
    fn step_change(&mut self, forward: bool) {
        let moved = if forward {
            self.editor().undo()
        } else {
            self.editor().redo()
        };
        if !moved {
            let said = if forward {
                "Already at the oldest change"
            } else {
                "Already at the newest change"
            };
            self.say(said, false);
            return;
        }
        self.refresh_all();
    }

    /// Inserts the date and time, written with `pattern`.
    fn insert_stamp(&mut self, pattern: &str) {
        let stamp = nn_core::datetime::format_local(nn_core::now_secs(), pattern);
        let line = self.editor().caret_line();
        self.record(Recorded::Insert(stamp.clone()));
        self.editor().insert(&stamp);
        self.refresh_from(line);
        let said = format!("inserted {stamp}");
        self.say(&said, false);
    }

    /// Puts a blank line above or below the caret's line, and leaves the caret
    /// where it was.
    fn insert_blank_line(&mut self, above: bool) {
        let editor = &self.tabs[self.active].editor;
        let line = editor.caret_line();
        let at = if above {
            editor.doc.line_to_char(line)
        } else {
            editor.doc.line_to_char(line) + editor.doc.line_len(line)
        };
        // The document refuses the write itself when it is read-only, so the
        // flag is asked before the edit and the answer is whether the write was
        // allowed at all.
        let read_only = self.editor().doc.is_read_only();
        self.edit(|ed| {
            ed.select_range(at..at);
            ed.insert("\n");
            !read_only
        });
    }

    /// Selects the next occurrence of a code point after the caret.
    ///
    /// The character is named by its number rather than typed, which is how a
    /// stray non-breaking space or zero-width joiner is found without a regex.
    fn find_char_in_range(&mut self, code: u32) {
        let Some(target) = char::from_u32(code) else {
            let said = format!("{code} is not a character");
            self.say(&said, true);
            return;
        };
        let editor = &self.tabs[self.active].editor;
        let from = editor.selection_end();
        let found = editor
            .doc
            .text()
            .chars()
            .enumerate()
            .skip(from)
            .find(|(_, ch)| *ch == target)
            .map(|(index, _)| index);
        match found {
            Some(index) => {
                self.tab_mut().editor.select_range(index..index + 1);
                let said = format!("Found {target:?} at {index}");
                self.say(&said, false);
            }
            None => {
                let said = format!("No {target:?} after the caret");
                self.say(&said, false);
            }
        }
    }

    /// Replaces every selection with a block character, one per character.
    ///
    /// The mask is the same block the window uses, and the length is the
    /// selection's length in characters, so a redacted password keeps its width
    /// and anything pasted from the log cannot be read back.
    fn redact_selection(&mut self) {
        let editor = &self.tabs[self.active].editor;
        if editor.selection_len() == 0 {
            self.say("Select what to redact first", false);
            return;
        }
        let ranges: Vec<std::ops::Range<usize>> = editor
            .selections
            .iter()
            .map(|selection| {
                selection.anchor.min(selection.caret)..selection.anchor.max(selection.caret)
            })
            .filter(|range| !range.is_empty())
            .collect();
        // The characters of the range rather than its length: the mask is one
        // block per character, and a byte count is not a column count. A
        // selection is counted in characters here, so the slice is the way to
        // reach it -- a byte offset would land somewhere else past the first
        // accented letter.
        let doc = &self.tabs[self.active].editor.doc;
        let edits: Vec<(std::ops::Range<usize>, String)> = ranges
            .into_iter()
            .map(|range| {
                let blocks = nn_core::redact::mask(&doc.slice(range.clone()));
                (range, blocks)
            })
            .collect();
        self.edit(|ed| {
            ed.replace_ranges(&edits);
            !edits.is_empty()
        });
    }

    /// Opens the selection as a path: a file in a tab, a folder as workspace.
    fn open_selected(&mut self, folder: bool) {
        let text = self.tab().editor.selected_text();
        let text = text.trim().to_string();
        if text.is_empty() {
            self.say("Select a path first", false);
            return;
        }
        let path = PathBuf::from(&text);
        if folder {
            if path.is_dir() {
                self.adopt_workspace(&text);
            } else {
                let said = format!("Not a folder: {}", path.display());
                self.say(&said, true);
            }
            return;
        }
        self.open_path(&text);
    }

    /// Digests a file on disk, read in one go.
    ///
    /// Read as bytes rather than as text: a line-ending conversion on the way in
    /// would change the answer, and the answer is the point of the command.
    fn hash_file(&mut self, hash: Hash, path: &Path) {
        match std::fs::read(path) {
            Ok(bytes) => {
                let digest = hash.digest(&bytes);
                let said = format!("{} of {}: {digest}", hash.name(), path.display());
                self.copy(digest);
                self.say(&said, false);
            }
            Err(error) => {
                let said = format!("Could not read {}: {error}", path.display());
                self.say(&said, true);
            }
        }
    }

    /// The text the terminal should copy, if a command asked for one.
    ///
    /// Taken rather than borrowed because it is written once and never again: a
    /// clipboard that stayed in the field would be written on every frame.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// The bytes waiting for the terminal's clipboard, if any.
    ///
    /// Taken for the same reason as the text: the loop writes the escape, and
    /// a payload left in the field would be written on every frame.
    pub fn take_clipboard_bytes(&mut self) -> Option<Vec<u8>> {
        self.clipboard_bytes.take()
    }

    /// Inserts a block the terminal pasted, as one edit.
    ///
    /// The block is text and not keystrokes: a newline in it is a newline, so
    /// nothing is auto-indented, and the whole block is one step to undo. The
    /// document keeps `\n` between lines, so `\r\n` and a lone `\r` become it,
    /// the way a file read from disk is normalised.
    pub fn paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        // The bar owns the keyboard while it is up, so a paste belongs in its
        // field: a pattern is the thing most often copied from somewhere else,
        // and a newline in the block must not land in the document behind the
        // bar. What the field could not hold is said, as the window says it.
        if self.find.is_open() {
            let pasted = self
                .find
                .insert_paste(text, &mut self.tabs[self.active].editor);
            if pasted.inserted {
                self.remember_find_options();
            }
            if pasted.dropped > 0 {
                let said = nn_shared::findpaste::left_out(pasted.dropped);
                self.say(&said, true);
            }
            return;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let line = self.editor().caret_line();
        self.record(Recorded::Insert(text.clone()));
        self.editor().insert(&text);
        self.refresh_from(line);
    }

    /// Whether the loop should stop.
    pub fn take_quit(&mut self) -> bool {
        std::mem::take(&mut self.quit)
    }

    /// What the bottom bar would be saying. Only the tests ask.
    #[cfg(test)]
    pub fn message(&self) -> Option<&str> {
        self.message.as_ref().map(|one| one.text.as_str())
    }

    /// Handles one key.
    ///
    /// A message is cleared first, so anything the bar said lasts until the next
    /// keystroke and no longer. The line the caret was on is remembered before
    /// the edit, because re-lexing starts there rather than at the top of the
    /// file.
    pub fn handle(&mut self, key: Key) {
        // The playground owns the whole screen while it is up, so it owns every
        // key: `Esc` gives the editor back and anything else is somebody being
        // there, which is all the evidence of a user a terminal can offer.
        if let Some(play) = &mut self.playground {
            if play.handle(key) {
                self.playground = None;
            }
            return;
        }
        // The file browser is the window's modal dialog in cells, so it is modal
        // here too: a letter is a filter rather than an edit, and a key it has no
        // use for must not reach the document behind the box either. It is
        // asked before the prompt because the Run field's `...` opens it: while
        // the box is up, both are open, and the box is the one in front.
        if self.browser.is_open() {
            match self.browser.handle(key) {
                BrowseStep::Open(paths) => {
                    self.open_files(&paths);
                    return;
                }
                BrowseStep::Folder(dir) => {
                    self.adopt_workspace(&dir.display().to_string());
                    return;
                }
                // The Run field's `...`: the chosen file becomes the program the
                // line starts with, and the field stays open so the arguments
                // can be typed after it.
                BrowseStep::Program(path) => {
                    let line = self.prompt.text().to_string();
                    let filled = nn_shared::runfield::with_program(&line, &path);
                    self.prompt.replace(&filled);
                    return;
                }
                BrowseStep::Closed => {
                    self.say("file browser closed", false);
                    return;
                }
                BrowseStep::Passed | BrowseStep::No | BrowseStep::Moved => return,
            }
        }
        // The prompt is modal, as the window's is: a letter belongs to the field
        // rather than to the document behind it, and a key the field has no use
        // for is dropped rather than handed on. It is checked before the
        // preferences dialog because a row there can open it -- the backup
        // directory -- and the field is drawn over the dialog that asked for it.
        if self.prompt.is_open() {
            self.prompt.handle(key);
            // Enter closes the row and leaves the answer behind, so the command
            // runs on the keystroke that answered it rather than on the next one.
            // The field's `...`, which a terminal spells `Ctrl+O`: the browser
            // opens on the document's folder with the Run line still behind it.
            if self.prompt.take_browse() {
                let dir = self.run_directory();
                self.browser.open_program(&dir);
            }
            if let Some((kind, text)) = self.prompt.take_answer() {
                self.run_prompt(kind, text);
            } else if !self.prompt.is_open() {
                // Escape, which is an answer too: a Save As opened on the way to a
                // close is that whole close, so the intent goes with the dialog
                // rather than waiting to close whatever saves next.
                self.close_after_save = false;
            }
            return;
        }
        // The preferences dialog is modal in both front-ends: while it is up,
        // every key is either one it understands or is dropped.
        if self.prefs.is_open() {
            self.prefs.handle(key, &mut self.settings);
            // An action row opens something the dialog does not own. The
            // directory is asked for in the prompt, seeded with what the row
            // holds, because editing a path is cheaper than typing one.
            if let Some(row) = self.prefs.take_action() {
                match row {
                    nn_shared::prefs::Row::BackupDirectory => {
                        let start = self.settings.backup_dir.clone();
                        self.prompt
                            .open_with(PromptKind::BackupDirectory, &start);
                    }
                    nn_shared::prefs::Row::WordChars => {
                        let start = self.settings.word_chars.clone();
                        self.prompt
                            .open_with(PromptKind::WordCharacters, &start);
                    }
                    // Seeded with what the editor is doing rather than with the
                    // file line, so a line this build cannot read still opens
                    // as a list the reader can edit.
                    nn_shared::prefs::Row::AutoPairs => {
                        let start = self.settings.auto_pairs().describe();
                        self.prompt.open_with(PromptKind::AutoPairs, &start);
                    }
                    nn_shared::prefs::Row::EdgeColumns => {
                        let start = self.settings.edge_columns.clone();
                        self.prompt.open_with(PromptKind::EdgeColumns, &start);
                    }
                    // Seeded with the extension in force, like the three fields
                    // above: the row is an edit, not a retype.
                    nn_shared::prefs::Row::SessionExt => {
                        let start = self.settings.session_ext.clone();
                        self.prompt
                            .open_with(PromptKind::SessionExtension, &start);
                    }
                    nn_shared::prefs::Row::WorkspaceExt => {
                        let start = self.settings.workspace_ext.clone();
                        self.prompt
                            .open_with(PromptKind::WorkspaceExtension, &start);
                    }
                    // Seeded with the line the language in front already has,
                    // so the row is an edit of that line rather than a retype.
                    nn_shared::prefs::Row::LanguageAdditions => {
                        let name = self.tab().language.name(&self.langs);
                        let start = nn_shared::userlang::line(&name);
                        self.prompt
                            .open_with(PromptKind::LanguageAdditions, &start);
                    }
                    // The pattern the customized stamp inserts, seeded with the
                    // one in force: the row is an edit, not a retype.
                    nn_shared::prefs::Row::DateFormat => {
                        let start = self.settings.datetime_format.clone();
                        self.prompt.open_with(PromptKind::DateTimeFormat, &start);
                    }
                    _ => {}
                }
            }
            if !self.prefs.is_open() {
                // Closing writes: the dialog is the only thing that changes
                // settings, so leaving is the moment they are worth keeping. The
                // language is re-read here rather than live, because a list that
                // retranslates itself under the user's finger moves the entry
                // they are stepping towards.
                self.settings.save();
                self.apply_settings();
                self.say("preferences saved", false);
            }
            return;
        }
        // The Style Configurator is the other modal box, and it is modal for the
        // same reason: it writes the settings file, and a key that reached the
        // document behind it would be an edit made to a document the reader cannot
        // see. A colour it stepped has to reach the screen on the same press, which
        // is why the theme is resolved again rather than when the box closes.
        // The editor types with the preferences as they stand, not as they were
        // when its tab opened: one struct copy per keystroke is nothing beside
        // the edit it enables, and a tab opened before a change would otherwise
        // keep typing the old way until it was reopened.
        self.sync_editor();
        if self.styles.is_open() {
            match self.styles.handle(key, &mut self.settings, &self.theme) {
                // A theme slot is a `style` line, so the theme is resolved again
                // and the grid follows on the same press.
                Changed::Theme => self.apply_theme(),
                // A language's category is a row of the set: the shell takes the
                // dialog's copy and rebuilds the escapes, and the file is written
                // when the box closes.
                Changed::Table => {
                    self.stylers = self.styles.set().clone();
                    self.palette_language.clear();
                    self.sync_palette();
                }
                Changed::None => {}
            }
            if !self.styles.is_open() {
                self.settings.save();
                if self.styles.took_edits() {
                    self.save_style_tables();
                    self.notify_plugins(Notify::WordStylesUpdated);
                }
                self.apply_settings();
                self.say("styles saved", false);
            }
            return;
        }
        // The Define Your Language box, the sixth modal. Its own keys are the
        // dialog's answer, and the file is written once, when the box goes.
        if self.udl.is_open() {
            if let Some(said) = self.udl.handle(key) {
                self.say(&said, false);
            }
            if !self.udl.is_open() {
                let changed = self.udl.close();
                if let Some(set) = changed {
                    self.save_udls(&set);
                }
            }
            return;
        }
        // The Shortcut Mapper, the fifth modal box. What it binds is written down
        // as it is bound rather than when the box closes: the chord a reader has
        // just pressed is in force the moment the box is gone, and a terminal that
        // was closed in between would otherwise lose it.
        if self.shortcuts.is_open() {
            if self.shortcuts.handle(key) {
                self.settings.keymap = self.shortcuts.keymap().clone();
                self.settings.save();
                self.notify_plugins(Notify::ShortcutRemapped);
                // The lookup is the settings' copy, so the chord fires on the next
                // press rather than on the next start.
                self.apply_settings();
            }
            if !self.shortcuts.is_open() && self.shortcuts.take_edited() {
                self.say("shortcuts saved", false);
            }
            return;
        }
        // The question box owns the keyboard before anything else: it is the
        // answer to the command the reader just ran, and a letter aimed at it must
        // not land in the document it is asking about -- `S` for Save would type
        // an `S` into the buffer.
        if self.confirm.is_open() {
            match self.confirm.handle(key) {
                ConfirmStep::Answered(index) => self.answer_confirm(index),
                ConfirmStep::Moved | ConfirmStep::Passed => {}
            }
            return;
        }
        // The About box, the fourth modal: it owns the keyboard while it is up, so
        // a letter typed at it does not land in the document behind it.
        if self.about.is_open() {
            self.about.handle(key);
            // The updater draws in this box, so closing it closes that too.
            self.update_box = false;
            self.pending_update = false;
            return;
        }
        // The plugin manager, the third modal box: a switch it flipped is written
        // down here, and the menu is rebuilt from what is now running, because a
        // plugin's commands appear on the bar the moment it is on.
        if self.plugins.is_open() {
            let changed = self.plugins.handle(key, &mut self.settings);
            if changed {
                self.settings.save();
                self.sync_plugin_menu();
                // Switched off, a plugin takes its panels and its language with
                // it; switched on, it may have opened one before the next frame.
                nn_shared::pluginlang::set_names(&self.plugins.names());
                self.sync_plugin_panels();
            }
            // Said whether or not the list moved: a module that refused to load is
            // the one thing a reader must be told, and it is exactly the case
            // where nothing in the settings changed.
            if let Some(notice) = self.plugins.take_notice() {
                self.say(&notice, !changed);
            }
            return;
        }
        // While a dropdown is up it owns the keyboard: a keystroke means "move
        // the cursor" rather than "type a letter", which is the same rule the
        // window follows with its modal menus.
        if self.menus.is_open() {
            if let Some(action) = self.menus.handle(key) {
                self.run(action);
            }
            return;
        }
        // The tab's own menu takes the keyboard while it is up, for the reason
        // the bar does.
        if self.strip_menu.is_open() {
            if let Some(action) = self.strip_menu.handle(key) {
                self.run(action);
            }
            return;
        }
        // `Shift+F10` opens the tab's menu -- the key a keyboard without a menu
        // button presses for a context menu, which is what a right-click on a tab
        // is in the window. A terminal cannot send the click at all, so this is
        // the whole of the route.
        if key == Key::ShiftFunction(10) {
            self.open_strip_menu();
            return;
        }
        // F9 opens the menus, as in Midnight Commander; F10 is for hands trained
        // on Notepad++. A menu opened by a keystroke is a menu whose keyboard
        // focus has already moved, so nothing else happens on that press.
        if matches!(key, Key::Function(9) | Key::Function(10)) {
            self.message = None;
            self.complete.close();
            self.menus.toggle();
            return;
        }
        // The clipboard history is a palette for the same reason the character
        // grid is: it takes the keys that move it, take a row and put it away, and
        // a reader who opened it and then kept typing is typing into the document.
        // The pick is a paste, so it goes through the same path a pasted block does
        // -- text rather than keystrokes, one step to undo.
        if self.picker.is_open() {
            let rows = self.history.len();
            match self.picker.handle(key, rows) {
                PickerStep::Passed => {}
                PickerStep::Moved => return,
                PickerStep::Chosen(index) => {
                    self.picker.close();
                    if let Some(text) = self.history.get(index).map(str::to_string) {
                        self.paste(&text);
                    }
                    return;
                }
                PickerStep::Closed => {
                    self.say("clipboard history closed", false);
                    return;
                }
            }
        }
        // The character grid is a palette and not a dialog, which is the window's
        // rule for the same panel: it takes the four arrows, `Enter` and `Escape`,
        // and every other key reaches the document, so a reader can keep typing
        // with the table up. `Enter` leaves it open, because picking one character
        // out of a table is rarely the whole errand -- the box-drawing set is used
        // a row at a time.
        if self.charset.is_open() {
            match self.charset.handle(key) {
                CharsetStep::Passed => {}
                CharsetStep::Moved => return,
                CharsetStep::Insert => {
                    self.insert_hovered_char();
                    return;
                }
                CharsetStep::Closed => {
                    self.say("character grid closed", false);
                    return;
                }
            }
        }
        self.message = None;
        // The remembered row survives a run of vertical moves and nothing else.
        if !matches!(
            key,
            Key::Up | Key::Down | Key::ExtendUp | Key::ExtendDown | Key::PageUp | Key::PageDown
        ) {
            self.tab_mut().desired_row = None;
        }
        if self.move_by_rows(key) {
            return;
        }
        // The find bar owns the keys it understands while it is up and hands the
        // rest back, so `Ctrl+S` saves and `Ctrl+Q` quits with a pattern half
        // typed: a bar that swallowed every chord would be a mode, and this one
        // is a row.
        // Two fields, not two helpers: the bar borrows the editor while it is
        // asked, so both have to come straight out of `self`.
        if self.find.is_open()
            && self.find.handle(key, &mut self.tabs[self.active].editor)
        {
            // The bar replaces through the editor rather than through the shell,
            // so this is the only place that hears the document changed.
            if self.find.take_replaced() {
                self.refresh_all();
            }
            // A mark the bar could not light is said here: the bar is one row and
            // has no room to explain itself, and the status bar is where the
            // shell already says what it could not do.
            if let Some(notice) = self.find.take_notice() {
                self.say(&notice, false);
            }
            self.remember_find_options();
            return;
        }
        // The completion list takes the five keys that walk or take a row and
        // hands the rest back, which is the window's rule: a list that swallowed
        // every chord would be a mode, and this one is a box over the text. A
        // letter it would refilter on is typed first, so the box narrows on the
        // keystroke rather than a keystroke late.
        if self.complete.is_open() {
            match self.complete.handle(key) {
                CompleteStep::Moved | CompleteStep::Closed => return,
                CompleteStep::Accepted => {
                    self.accept_completion();
                    return;
                }
                CompleteStep::Typed(ch) => {
                    let line = self.editor().caret_line();
                    self.editor().insert(&ch.to_string());
                    self.refresh_from(line);
                    let mode = self.complete.mode();
                    self.open_completion(mode);
                    return;
                }
                CompleteStep::Passed => {}
            }
        }
        // The document list answers the same keys the other two do, and it goes
        // first: its rows are the tabs, so a key that walks it must not be read
        // as one that walks a document's symbols.
        if self.docs.is_open() {
            let step = self.docs.handle(key);
            // A column or an order the reader changed is written down on the
            // press that changed it: the panel keeps its arrangement across a
            // restart, which is what the manual's own panel does.
            if let Some((columns, sort)) = self.docs.take_edit() {
                self.settings.doc_list_columns = columns;
                self.settings.doc_list_sort = sort;
                self.settings.save();
            }
            match step {
                Step::No => {}
                Step::Folded | Step::Moved | Step::Closed => return,
                Step::Chosen(index) => {
                    // The panel stays up and keeps the keys: it is a panel, not
                    // the picker it used to be, and a reader walking a folder's
                    // worth of documents presses the arrows several times before
                    // they want the keyboard back. `Escape` is that.
                    self.focus_document(index);
                    return;
                }
            }
        }
        // The change history is the same kind of list as the results one, and
        // takes the same keys, for the same reason: a chord has to keep working
        // with a panel up. It is asked first, because it is the panel the reader
        // just opened.
        if self.changes.is_open() {
            // The rows belong to the document they were built from, so a panel
            // left up while the reader switched tabs is rebuilt before it is
            // asked anything.
            if self.changes_tab != self.active {
                self.refresh_change_history();
            }
            match self.changes.handle(key) {
                HistoryStep::No => {}
                HistoryStep::Moved => return,
                HistoryStep::Closed => return,
                HistoryStep::Chosen(keep) => {
                    self.revert_to_step(keep);
                    self.refresh_change_history();
                    return;
                }
            }
        }
        // The results list takes the keys that walk a list and hands the rest
        // back, for the reason the find bar does: a chord has to keep working
        // with the panel up.
        if self.results.is_open() {
            match self.results.handle(key) {
                Step::No => {}
                // A file's row was folded or unfolded: the list stays up, and
                // the frame that follows is the whole answer.
                Step::Folded | Step::Moved => return,
                Step::Closed => return,
                Step::Chosen(index) => {
                    self.open_hit(index);
                    self.results.close();
                    return;
                }
            }
        }
        // The function list answers the same keys the results list does, and
        // hands back the ones it has no use for, for the same reason. `Enter`
        // goes to the symbol and takes the list away: in a terminal a list of
        // this kind is a picker, and the reader is done with it.
        if self.symbols.is_open() {
            match self.symbols.handle(key) {
                Step::No => {}
                Step::Folded | Step::Moved | Step::Closed => return,
                Step::Chosen(index) => {
                    self.goto_symbol(index);
                    return;
                }
            }
        }
        // A plugin's panel is text and nothing else, so the only key it takes
        // is a page: `Page Up`/`Page Down` walk the lines the band cannot show.
        // Asked after the lists, because a list with a cursor is the one the
        // reader is working in; a band with no cursor can wait.
        if self.plugin_panels.is_open() && self.plugin_panels.handle(key) {
            return;
        }
        // The workspace tree walks itself while it is up, and it goes last: a
        // list over the bottom of the screen is a picker with the keyboard, and
        // the tree is a dock that can wait. `Enter` opens the row under the
        // cursor -- a folder where it stands, a file in a tab of its own.
        //
        // Letters go to the dock's filter line before its own keys, so that
        // typing in a tree narrowed by a click in the window narrows it here
        // too. `Escape` is the filter's while there is text to take back, and
        // the dock's once the line is empty.
        if self.workspace.filter_key(key) {
            return;
        }
        if self.workspace.is_open() {
            match self.workspace.handle(key) {
                Step::No => {}
                Step::Folded | Step::Moved | Step::Closed => return,
                Step::Chosen(index) => {
                    self.choose_workspace_row(index);
                    return;
                }
            }
        }
        // Ctrl+Q leaves, and it has to: the window binds `exit` to Ctrl+Shift+Q,
        // which a terminal cannot send -- Ctrl and Shift and a letter is not one
        // of the bytes a keyboard puts on the wire. A shell that could only be
        // left with a chord the terminal cannot produce would have no way out,
        // so the key every terminal editor uses for this is the shell's own,
        // beside F9 for the bar.
        if key == Key::Ctrl('q') {
            self.ask_to_quit();
            return;
        }
        // A chord the settings bind is a command, and the command table is the
        // shared one: `Ctrl+D` duplicates a line here because it is
        // `Action::DuplicateLine` there, and a user who rebinds it in the
        // preferences gets the new key in both front-ends.
        if let Some(action) = self.chord_action(key) {
            self.run(action);
            return;
        }
        // The hint's overloads, after the keymap so a binding still wins. `Alt`
        // rather than a bare arrow: an arrow is the caret's, and a hint must not
        // take a key away from the text. `Alt+1` through `Alt+9` name a
        // declaration outright, one-based at the keyboard because that is how a
        // person counts a list.
        if self.hint.is_open() {
            match key {
                Key::AltUp => {
                    self.hint.overload(-1);
                    return;
                }
                Key::AltDown => {
                    self.hint.overload(1);
                    return;
                }
                Key::Alt(ch) if ('1'..='9').contains(&ch) => {
                    self.hint.choose(ch as usize - '1' as usize);
                    return;
                }
                _ => {}
            }
        }
        let line = self.editor().caret_line();
        match key {
            Key::Char(ch) => {
                // The same three answers the window's typing gets: a bracket or a
                // quote is written as a pair, a closer that is already there is
                // stepped over, and everything else is written as it comes. One
                // rule in `Editor::typed`, so the two front-ends cannot drift.
                let typed = self.editor().typed(ch);
                let text = match typed {
                    Typed::Skip => None,
                    Typed::Pair(close) => Some(format!("{ch}{close}")),
                    Typed::Plain => Some(ch.to_string()),
                };
                match (typed, text) {
                    (Typed::Skip, _) => {
                        self.record(Recorded::Move(Motion::CharRight, false));
                        self.editor().move_caret(Motion::CharRight, false);
                    }
                    (Typed::Pair(_), Some(pair)) => {
                        // Two recorded steps, as the window records them: the pair,
                        // then the move back between its halves.
                        self.record(Recorded::Insert(pair.clone()));
                        self.record(Recorded::Move(Motion::CharLeft, false));
                        self.editor().insert(&pair);
                        self.editor().move_caret(Motion::CharLeft, false);
                    }
                    (_, Some(text)) => {
                        self.record(Recorded::Insert(text.clone()));
                        self.editor().insert(&text);
                    }
                    (_, None) => {}
                }
                // A `>` in markup writes the partner of the tag it closed, which
                // is one more insertion and one more move: a macro that replays it
                // has to replay both halves.
                if ch == '>' {
                    if let Some(tag) = self.closing_tag_now() {
                        self.record(Recorded::Insert(tag.clone()));
                        let before = self.editor().caret();
                        self.editor().insert(&tag);
                        // Back inside the pair, one character at a time so that
                        // the recorded steps are the moves a replayed macro makes.
                        for _ in 0..tag.chars().count() {
                            self.record(Recorded::Move(Motion::CharLeft, false));
                            self.editor().move_caret(Motion::CharLeft, false);
                        }
                        debug_assert_eq!(self.editor().caret(), before);
                    }
                }
                self.refresh_from(line);
                // The list opens by itself when the Auto-Completion page says so,
                // on the same letter the window opens it on: the rule is shared,
                // and only the drawing differs.
                self.auto_complete();
            }
            Key::Enter => {
                // The indent is part of what was typed, because that is what
                // the editor inserted: replaying the newline alone would replay
                // a different edit than the one that happened.
                let text = format!("\n{}", self.editor().auto_indent());
                self.record(Recorded::Insert(text.clone()));
                self.editor().insert(&text);
                self.refresh_from(line);
            }
            Key::Tab => {
                let text = self.editor().indent_text();
                self.record(Recorded::Insert(text.clone()));
                self.editor().insert(&text);
                self.refresh_from(line);
            }
            Key::Backspace => {
                self.record(Recorded::Backspace);
                self.editor().backspace();
                self.refresh_from(line);
            }
            Key::Delete => {
                self.record(Recorded::Delete);
                self.editor().delete_forward();
                self.refresh_from(line);
            }
            Key::Up => self.moved(Motion::LineUp, false),
            Key::Down => self.moved(Motion::LineDown, false),
            Key::Left => self.moved(Motion::CharLeft, false),
            Key::Right => self.moved(Motion::CharRight, false),
            // The two arrows that say something other than "move the caret" are
            // caught above, while the hint is open; with it closed they are the
            // motion a plain arrow is, since there is nothing else to mean.
            Key::AltUp => self.moved(Motion::LineUp, false),
            Key::AltDown => self.moved(Motion::LineDown, false),
            Key::ExtendUp => self.extended(Motion::LineUp),
            Key::ExtendDown => self.extended(Motion::LineDown),
            Key::ExtendLeft => self.extended(Motion::CharLeft),
            Key::ExtendRight => self.extended(Motion::CharRight),
            Key::WordLeft => self.moved(Motion::WordLeft, false),
            Key::WordRight => self.moved(Motion::WordRight, false),
            Key::LineStart => self.moved(Motion::LineStart, false),
            Key::LineEnd => self.moved(Motion::LineEnd, false),
            Key::DocStart => self.moved(Motion::DocStart, false),
            Key::DocEnd => self.moved(Motion::DocEnd, false),
            Key::PageUp => self.moved(Motion::PageUp, false),
            Key::PageDown => self.moved(Motion::PageDown, false),
            Key::Escape => {
                self.quit_armed = false;
                self.editor().clear_extra_carets();
            }
            // Every other control chord and function key is either bound in the
            // keymap, which was asked above, or bound to nothing. A chord bound
            // to nothing does nothing: typing the control character it stands
            // for would be the one answer nobody wants.
            Key::Ctrl(_) => {}
            // `Alt` and `Ctrl+Alt` reach a terminal as an escape followed by a
            // byte, which is the same thing a lone `Escape` and typing leave
            // behind. The keymap was asked above, so what arrives here is a
            // chord nothing is bound to. A letter the menu bar claims opens that
            // menu, or runs the row it is drawn on; one nothing claims is read
            // as the two keys it could have been, which is what the shell did
            // before it could tell them apart, and it keeps `Escape` closing a
            // box for a user who types straight after it.
            Key::Alt(ch) => {
                if self.menus.claims(ch) {
                    if let Some(action) = self.menus.press(ch) {
                        self.run(action);
                    }
                } else {
                    self.handle(Key::Escape);
                    self.handle(Key::Char(ch));
                }
            }
            Key::CtrlAlt(ch) => {
                self.handle(Key::Escape);
                self.handle(Key::Ctrl(ch));
            }
            // The arrows that carry a modifier in the sequence are chords like
            // the paging pair: the keymap was asked above and answered, so a
            // press that reaches here is one the user has rebound to nothing.
            Key::CtrlPageUp
            | Key::CtrlPageDown
            | Key::CtrlUp
            | Key::CtrlDown
            | Key::CtrlAltUp
            | Key::CtrlAltDown
            | Key::CtrlAltLeft
            | Key::CtrlAltRight
            | Key::CtrlAltShiftUp
            | Key::CtrlAltShiftDown => {}
            Key::Function(_) | Key::ShiftFunction(_) | Key::CtrlFunction(_) => {}
        }
        // Typing the opening parenthesis of a call is the moment the signature
        // becomes useful, and it is the only moment the hint appears unasked; an
        // open one follows the caret so it cannot outlive the call.
        if key == Key::Char('(') || self.hint.is_open() {
            self.follow_hint();
        }
    }

    /// The action a keystroke is bound to, if it is bound to one.
    ///
    /// Only the chords and the function keys are asked about. A plain character
    /// is text, and the arrows, Home, End and the paging keys are navigation
    /// this shell answers itself -- a binding on one of those would take typing
    /// away from a user who had bound it by accident.
    fn chord_action(&self, key: Key) -> Option<Action> {
        // The table of what a terminal can bind is the Shortcut Mapper's, so the
        // chords it captures are exactly the chords that fire: a copy here would
        // let the box bind a key the shell never asks about.
        let chord = chord_of(key)?;
        if let Some(action) = self.keymap.lookup(&chord) {
            return Some(action);
        }
        // A plugin's rows are not `Action`s until the inventory says which one
        // they are: the binding names the plugin and the command, and the pair is
        // resolved here so a reload cannot point it at another row.
        let row = self.keymap.plugin_at(&chord)?;
        self.plugin_action(&row.module, &row.command)
    }

    /// The `Action::Plugin` a plugin's own two names stand for today.
    fn plugin_action(&self, module: &str, command: &str) -> Option<Action> {
        let inventory = self.plugins.inventory();
        let index = inventory
            .iter()
            .position(|plugin| plugin.name == module && plugin.enabled)?;
        let command = inventory[index]
            .commands
            .iter()
            .position(|label| label == command)?;
        Some(Action::Plugin(index, command))
    }

    /// Runs a command chosen from a menu.
    ///
    /// The tree is the window's, so it offers all two hundred and forty-two
    /// commands and this shell has six of them. The rest say what they are
    /// rather than doing nothing: a menu that silently ignores a press teaches a
    /// user that the program is broken, and the list of what is missing is the
    /// shell's own work list.
    fn run(&mut self, action: Action) {
        self.message = None;
        // A menu command is part of what a recording keeps, so a macro can reach a
        // row that is not also a keystroke. The six macro rows are refused by the
        // shared rule, and the step carries the name rather than the row so a
        // macro saved today plays in a build whose menu has moved.
        if let Some(step) = nn_shared::host::recorded(action) {
            self.recorder.record(step);
        }
        // A command can change the document under the box, move to another tab
        // or open a dialog that owns the keyboard, so the list goes first; the
        // three completion commands open a fresh one on the line after.
        self.complete.close();
        // The commands are `nn_shared::host`'s to route: one match both front-ends
        // run, so a save here and a save in the window cannot come to mean two
        // things, and what that table leaves to a shell arrives at `own` below.
        nn_shared::host::run(action, self);
        self.follow_the_hint(action);
    }

    /// Leaves the hint box where the command left the caret.
    ///
    /// An open hint follows whatever the command did to the caret; a closed one
    /// stays closed, so it never appears on its own while you are typing. The
    /// three rows that work the hint keep the highlight they were given: they are
    /// the one place the lit argument is allowed to disagree with the caret, and
    /// recomputing would put it straight back.
    fn follow_the_hint(&mut self, action: Action) {
        let stepped = matches!(
            action,
            Action::ParamHint | Action::ParamHintPrev | Action::ParamHintNext
        );
        if !stepped && self.hint.is_open() {
            self.follow_hint();
        }
    }

    /// Shows the signature of the call the caret is inside, or hides the hint.
    ///
    /// A large file is refused before the document is copied: the hint is a
    /// convenience, and reading a hundred megabytes per keystroke is not.
    fn follow_hint(&mut self) {
        if self.editor().is_large() {
            self.hint.close();
            return;
        }
        // Off the document and out of the cache: this runs on every keystroke
        // while the hint is open, and the copy was the whole file's size.
        let App {
            tabs,
            active,
            declarations,
            ..
        } = self;
        let editor = &tabs[*active].editor;
        match nn_shared::hint::hint_in(&editor.doc, editor.caret(), declarations) {
            Some(hint) => self.hint.show(hint),
            None => self.hint.close(),
        }
    }

    /// Turns wrapping on or off, and says which it now is.
    ///
    /// The setting is written as well as applied, because the terminal has no
    /// other way to remember it: closing the program is the only thing that
    /// happens between one run and the next. The scroll is put back to the start
    /// of the caret's line, which is where a reader who has just changed the
    /// shape of every row expects to find themself.
    fn toggle_wrap(&mut self) {
        self.settings.wrap = !self.settings.wrap;
        self.settings.save();
        self.tab_mut().scroll_col = 0;
        self.tab_mut().scroll_seg = 0;
        self.tab_mut().visible_until = 0;
        self.tab_mut().scroll_line = self.editor().caret_line();
        self.say(
            if self.settings.wrap {
                "long lines wrap"
            } else {
                "long lines are cut at the edge"
            },
            false,
        );
    }

    /// Splits the window in `split`, making the second pane the first time.
    ///
    /// The frame divides what it has, so a terminal too small for two panes of a
    /// readable width is told so here rather than shown half a document: the last
    /// frame's own numbers are what decides, and a shell that has not drawn one
    /// yet lets the split through.
    fn split_window(&mut self, split: Split) {
        let room = match split {
            Split::Vertical => self.view_cols > 2 * split::MIN_PANE_COLS,
            _ => self.view_rows >= 3,
        };
        if self.view_cols > 0 && !room {
            self.say("the terminal is too small to split", true);
            return;
        }
        self.ensure_split();
        self.split = split;
        let what = match split {
            Split::Vertical => "split vertically",
            Split::Horizontal => "split horizontally",
            Split::None => "single view",
        };
        self.say(what, false);
    }

    /// Creates the second pane if there is not one already.
    ///
    /// A blank page, which is what the window opens a second view on: the pane is
    /// a place to put a document, and one that arrived holding a copy of something
    /// would be a document nobody asked to open.
    fn ensure_split(&mut self) {
        if self.other.is_some() {
            return;
        }
        let tab = self.blank_tab();
        self.other = Some(Pane::new(tab));
        if self.split == Split::None {
            self.split = Split::Vertical;
        }
    }

    /// Goes back to one pane, keeping both panes' documents as tabs.
    ///
    /// The blank page a split opened the second pane with is dropped rather than
    /// carried back as a `[No Name]`, which is the window's rule.
    fn unsplit(&mut self) {
        let Some(mut other) = self.other.take() else {
            self.say("the window is not split", true);
            return;
        };
        if other.is_placeholder() {
            other.tabs.clear();
        }
        self.tabs.append(&mut other.tabs);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        self.split = Split::None;
        self.focused_second = false;
        self.say("single view", false);
    }

    /// Turns the split a quarter: side by side becomes one above the other.
    fn rotate_split(&mut self) {
        if !self.split.is_split() || self.other.is_none() {
            self.say("the window is not split", true);
            return;
        }
        self.split = self.split.flipped();
    }

    /// Makes the other pane the one the keyboard is talking to.
    fn focus_other(&mut self) {
        if self.other.is_none() {
            self.say("the window is not split", true);
            return;
        }
        self.swap_panes();
    }

    /// Exchanges the two panes, which is how the focus moves between them.
    ///
    /// The fields are swapped rather than every command learning to ask which
    /// pane it means, and the geometry flips with them: what the user sees is the
    /// same two documents in the same two places with the other one active. The
    /// window's trick, and its reason -- the rest of this file was written when
    /// there was one pane.
    fn swap_panes(&mut self) {
        let Some(mut other) = self.other.take() else {
            return;
        };
        std::mem::swap(&mut self.tabs, &mut other.tabs);
        std::mem::swap(&mut self.active, &mut other.active);
        self.other = Some(other);
        self.focused_second = !self.focused_second;
        // Each pane is now the other one, so both answers name the wrong text.
        // Dropped rather than swapped: the next frame asks again, and a key that
        // outlived its ranges would skip the pass that puts them back.
        self.smart_key = (usize::MAX, nn_shared::smart::Key::default());
        self.other_smart_key = (usize::MAX, nn_shared::smart::Key::default());
    }

    /// Moves the document in front into the other pane, splitting if needed.
    ///
    /// The focus follows it, as in the window: the point of moving a tab is to go
    /// on working on it over there. A pane left with nothing goes away, which is
    /// also the window's answer -- a view holding no document is not a view.
    fn move_to_other(&mut self) {
        self.ensure_split();
        let Some(other) = &mut self.other else {
            return;
        };
        if other.is_placeholder() {
            other.tabs.clear();
        }
        let moved = self.tabs.remove(self.active);
        other.tabs.push(moved);
        other.active = other.tabs.len() - 1;
        let emptied = self.tabs.is_empty();
        if !emptied && self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        self.swap_panes();
        if emptied {
            self.other = None;
            self.split = Split::None;
            self.focused_second = false;
        }
        self.say("moved to the other view", false);
    }

    /// Puts a second view on the document in front in the other pane, at its
    /// caret.
    ///
    /// The window's command, and its shape: a split is made if there is none, the
    /// blank page a new split opens with is dropped rather than cloned beside, and
    /// the two tabs are given one group so the sync keeps them equal.
    ///
    /// The focus stays here, unlike `move_to_other`. A moved tab goes over there
    /// to be worked on; a clone is made to watch two places in one file, and a
    /// focus that jumped would leave the reader typing in the copy of the line
    /// they were reading.
    fn clone_to_other(&mut self) {
        self.ensure_split();
        let (doc, caret, group, revision) = {
            let source = self.tab();
            (
                source.editor.doc.clone(),
                source.editor.caret(),
                source.group,
                source.editor.doc.revision(),
            )
        };
        // Both stamps are set before the next frame reads them. The two texts are
        // equal by construction, so a comparison that said otherwise would buy a
        // copy of the whole file for nothing.
        self.tab_mut().mirror_rev = revision;
        let Some(other) = &mut self.other else {
            return;
        };
        if other.is_placeholder() {
            other.tabs.clear();
        }
        // Built the way every other tab is, so the highlighter, the colour and the
        // pin start where a tab's do; the group is the one thing a clone does not
        // get fresh.
        let mut tab = Tab::new(doc, &self.langs);
        tab.group = group;
        tab.mirror_rev = revision;
        tab.editor.set_caret(caret);
        let title = strip_name(&tab.editor.doc);
        other.tabs.push(tab);
        other.active = other.tabs.len() - 1;
        self.say(&format!("cloned {title} to the other view"), false);
    }

    /// Copies the text from whichever tab of a group changed to the others.
    ///
    /// The window's sync, and its design: a group of one -- every tab, almost
    /// always -- costs one pass over the strip and a comparison of two numbers, so
    /// nothing is paid while a document is in one view. A copy rather than a
    /// shared pointer, because a tab owns its `Document`; `adopt` brings the text,
    /// the styles and the fold levels across in one memcpy, which is what makes a
    /// keystroke in one view cheap enough to mirror before every frame.
    fn sync_clones(&mut self) {
        // (second pane?, index, group, changed), read once so that the loop below
        // needs no borrow of a tab while it is holding one.
        let mut members: Vec<(bool, usize, u64, bool)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let changed = tab.editor.doc.revision() != tab.mirror_rev;
                (false, index, tab.group, changed)
            })
            .collect();
        if let Some(other) = &self.other {
            members.extend(other.tabs.iter().enumerate().map(|(index, tab)| {
                let changed = tab.editor.doc.revision() != tab.mirror_rev;
                (true, index, tab.group, changed)
            }));
        }
        let mut shared: Vec<u64> = Vec::new();
        for (_, _, group, _) in &members {
            let count = members.iter().filter(|member| member.2 == *group).count();
            if count > 1 && !shared.contains(group) {
                shared.push(*group);
            }
        }
        for group in shared {
            let in_group: Vec<(bool, usize, bool)> = members
                .iter()
                .filter(|member| member.2 == group)
                .map(|member| (member.0, member.1, member.3))
                .collect();
            // At most one member moves between two frames: a keystroke edits one
            // document. If two ever did, the first wins and the other's text is
            // overwritten -- the same answer as typing into one buffer from two
            // windows at once.
            let Some(&(source_second, source_index, _)) =
                in_group.iter().find(|member| member.2)
            else {
                continue;
            };
            // A `Rope` clone shares its chunks, so this is a pointer and a count
            // rather than a copy of the text.
            let Some(source) = self.tab_at(source_second, source_index) else {
                continue;
            };
            let source_doc = source.editor.doc.clone();
            for &(second, index, _) in &in_group {
                if second == source_second && index == source_index {
                    continue;
                }
                let Some(twin) = self.tab_at_mut(second, index) else {
                    continue;
                };
                twin.editor.adopt(&source_doc);
                // The caret is where the reader left it; the rows around it are
                // new, so the next frame works out what is on screen from the
                // caret rather than from the last frame's answer.
                twin.visible_until = 0;
            }
            // Every member is stamped, the source among them: a stamp that lagged
            // would make it look changed again next frame and copy itself over its
            // twin for ever.
            for &(second, index, _) in &in_group {
                if let Some(tab) = self.tab_at_mut(second, index) {
                    tab.mirror_rev = tab.editor.doc.revision();
                }
            }
        }
    }

    /// The tab at `(second pane?, index)`, for reading.
    fn tab_at(&self, second: bool, index: usize) -> Option<&Tab> {
        if second {
            self.other.as_ref()?.tabs.get(index)
        } else {
            self.tabs.get(index)
        }
    }

    /// The same, for writing.
    fn tab_at_mut(&mut self, second: bool, index: usize) -> Option<&mut Tab> {
        if second {
            self.other.as_mut()?.tabs.get_mut(index)
        } else {
            self.tabs.get_mut(index)
        }
    }

    /// Every open document, in both panes, read only.
    ///
    /// The twin of [`App::all_tabs_mut`], for the steps that look at a document
    /// rather than write it -- the copies Save All keeps before it overwrites
    /// anything, which have to be taken over the whole set and before the writes
    /// begin.
    fn all_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.tabs
            .iter()
            .chain(self.other.iter().flat_map(|pane| pane.tabs.iter()))
    }

    /// Every open document, in both panes.
    ///
    /// The two panes are two fields rather than one list, and a command like Save
    /// All means every document the shell is holding: a clone in the other view is
    /// a document a reader expects to be written, not a picture of one.
    fn all_tabs_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.tabs
            .iter_mut()
            .chain(self.other.iter_mut().flat_map(|pane| pane.tabs.iter_mut()))
    }

    /// Clears the unsaved mark on every tab of `group`.
    ///
    /// Called after a write: the twin holds the text that was just saved, so none
    /// of the group differs from the file any more. A save that cleared one pencil
    /// and left the other would say the file differs from itself.
    fn clear_group_dirty(&mut self, group: u64) {
        // The save point moves with the pencil: the steps the stack holds now are
        // the ones the file holds, which is what turns a bar from orange to green
        // and what a later undo reads as a revert.
        for tab in &mut self.tabs {
            if tab.group == group {
                tab.editor.doc.set_dirty(false);
                tab.saved_depth = tab.editor.history().len();
            }
        }
        if let Some(other) = &mut self.other {
            for tab in &mut other.tabs {
                if tab.group == group {
                    tab.editor.doc.set_dirty(false);
                    tab.saved_depth = tab.editor.history().len();
                }
            }
        }
    }

    /// Puts the caret on the bracket that balances the one it is beside.
    ///
    /// The core decides which bracket that is, and the same rule as the window's:
    /// the character before the caret is tried first, then the one at it, so both
    /// "just typed a brace" and "just moved past one" answer.
    fn goto_brace(&mut self) {
        let Some((open, close)) = self.tab().editor.matching_brace() else {
            let text = nn_shared::host::no_brace().to_string();
            self.say(&text, true);
            return;
        };
        let caret = self.tab().editor.caret();
        let target = if caret == open { close } else { open };
        self.tab_mut().editor.set_caret(target);
    }

    /// Selects the text between the bracket the caret is beside and its partner.
    ///
    /// Inside the brackets, not including them: the command is about the text
    /// between, and a selection that carried the delimiters would have to be
    /// trimmed by hand before it could be used.
    fn select_between_braces(&mut self) {
        let Some((open, close)) = self.tab().editor.matching_brace() else {
            let text = nn_shared::host::no_brace().to_string();
            self.say(&text, true);
            return;
        };
        let range = (open + 1).min(close)..close;
        self.tab_mut().editor.select_range(range);
    }

    /// Marks where a selection starts, or completes one from the mark to the caret.
    ///
    /// The window's command, with the mark kept on the tab instead of on the
    /// shell: see [`Tab::select_anchor`].
    fn begin_end_select(&mut self) {
        let caret = self.tab().editor.caret();
        match self.tab_mut().select_anchor.take() {
            None => {
                self.tab_mut().select_anchor = Some(caret);
                let text = nn_shared::host::select_from_here().to_string();
                self.say(&text, false);
            }
            Some(anchor) => {
                let range = anchor.min(caret)..anchor.max(caret);
                self.tab_mut().editor.select_range(range);
            }
        }
    }

    /// Keeps the bytes a save is about to replace, and answers the trouble when
    /// the copy could not be made.
    ///
    /// The window runs every write through this one step, and the terminal did
    /// not: `Save` took the copy, `Save All` and the writes a Close All answers
    /// with went straight over the previous bytes, so a reader with backups on
    /// got them from one command out of three. The settings, the directory and
    /// the count are `nn_shared::backup`'s, which is what keeps the two
    /// front-ends from disagreeing about what a backup is.
    fn keep_previous(&self, path: &Path) -> Option<String> {
        let own = nn_core::paths::config_file("backup").unwrap_or_default();
        let stamp = nn_core::backup_stamp();
        match nn_shared::backup::before_save(&self.settings, path, &own, &stamp) {
            nn_shared::backup::Kept::Trouble(reason) => Some(reason),
            nn_shared::backup::Kept::Nothing | nn_shared::backup::Kept::Copy(_) => None,
        }
    }

    /// Writes the document back, and says what happened.
    fn save(&mut self) {
        if self.editor().doc.path().is_none() {
            self.say("no file name: start with a path to save", true);
            return;
        }
        let group = self.tab().group;
        // A language is a document here, so the file that defines them is one
        // too: saving it is what makes the words reach the tabs, where the
        // window's dialog re-reads the file when it closes.
        let languages = self
            .editor()
            .doc
            .path()
            .is_some_and(|path| nn_core::paths::config_file("userDefineLang.xml").as_deref() == Some(path));
        // The previous bytes are kept before they are replaced, the window's
        // rule and the manual's: the one save that skipped this would be the one
        // that mattered.
        if let Some(path) = self.editor().doc.path().map(std::path::Path::to_path_buf) {
            if let Some(reason) = self.keep_previous(&path) {
                self.say(&reason, true);
            }
        }
        self.notify_plugins(Notify::FileBeforeSave);
        match self.editor().doc.save() {
            Ok(()) => {
                self.notify_plugins(Notify::FileSaved);
                self.clear_group_dirty(group);
                if languages {
                    self.reload_langs();
                }
                // Saving is when a document's words are worth keeping: the
                // buffer that is about to change is the file the reader meant,
                // and learning on every keystroke would fill the store with
                // half-typed words.
                self.learn_words();
                self.say("saved", false);
            }
            Err(error) => self.say(&format!("save failed: {error}"), true),
        }
    }

    /// Counts the words of the document in front into the learned store.
    ///
    /// Written after the save rather than before: a save that failed is a file
    /// that is not on disk, and learning from a buffer the reader is about to
    /// throw away would put words in the store that nothing can be completed
    /// from.
    fn learn_words(&mut self) {
        if !self.settings.vocabulary {
            return;
        }
        // Above the large-file ceiling a save does not re-read the document,
        // for the reason it does not re-lex it there either: a hundred megabytes
        // is eighteen million tokens counted for a store that holds fifty
        // thousand, and the completion the store feeds already offers the words
        // of the document that is open.
        if self.editor().is_large() {
            return;
        }
        let now = nn_core::now_secs().max(0) as u64;
        // Taken out and put back: the store is the thing being written, and the
        // document is read through `self`. The words come off the rope, so the
        // save does not copy the document first.
        let mut vocabulary = std::mem::take(&mut self.vocabulary);
        vocabulary.learn_document(&self.editor().doc, now);
        vocabulary.save();
        self.vocabulary = vocabulary;
    }

    /// Empties the learned store, and says so.
    ///
    /// The file goes too, so the next start does not read back what this
    /// command just forgot: the store is written whole, and an empty one is an
    /// empty file.
    fn forget_words(&mut self) {
        let held = self.vocabulary.len();
        self.vocabulary.forget();
        self.vocabulary.save();
        let said = match held {
            0 => "no learned words to forget".to_string(),
            1 => "forgot 1 learned word".to_string(),
            count => format!("forgot {count} learned words"),
        };
        self.say(&said, false);
    }

    /// Stores the backup directory a prompt was given.
    ///
    /// A path that cannot be used is refused with the reason and the setting is
    /// left alone: a directory that silently became the process's own working
    /// directory would put backups somewhere nobody would look for them.
    fn set_backup_directory(&mut self, typed: &str) {
        match nn_shared::prefs::set_backup_dir(&mut self.settings, typed) {
            Ok(true) => {
                self.settings.save();
                let text = if self.settings.backup_dir.is_empty() {
                    "backup directory: beside the file".to_string()
                } else {
                    format!("backup directory: {}", self.settings.backup_dir)
                };
                self.say(&text, false);
            }
            Ok(false) => {}
            Err(reason) => self.say(reason, true),
        }
    }

    /// Stores what the Vertical Edges row was answered with.
    ///
    /// Kept and saved like the window's: the terminal cannot draw the edge, but
    /// the field is the same field and a number typed here is one the window
    /// will draw down the same column.
    fn set_edge_columns(&mut self, typed: &str) {
        if !nn_shared::prefs::set_edge_columns(&mut self.settings, typed) {
            return;
        }
        self.settings.save();
        let columns = self.settings.edges();
        let text = if columns.is_empty() {
            "vertical edges: none".to_string()
        } else {
            let listed: Vec<String> = columns.iter().map(usize::to_string).collect();
            format!("vertical edges: {}", listed.join(" "))
        };
        self.say(&text, false);
    }

    /// Stores what the Session File Extension row was answered with.
    ///
    /// The rule and the refusal are the shared ones, so both front-ends write
    /// the same line and refuse the same answer.
    fn set_session_ext(&mut self, typed: &str) {
        match nn_shared::prefs::set_session_ext(&mut self.settings, typed) {
            Ok(true) => {
                self.settings.save();
                let text = if self.settings.session_ext.is_empty() {
                    "session file extension: none".to_string()
                } else {
                    format!("session file extension: {}", self.settings.session_ext)
                };
                self.say(&text, false);
            }
            Ok(false) => {}
            Err(reason) => self.say(reason, true),
        }
    }

    /// Stores what the Workspace File Extension row was answered with.
    fn set_workspace_ext(&mut self, typed: &str) {
        match nn_shared::prefs::set_workspace_ext(&mut self.settings, typed) {
            Ok(true) => {
                self.settings.save();
                let text = if self.settings.workspace_ext.is_empty() {
                    "workspace file extension: none".to_string()
                } else {
                    format!("workspace file extension: {}", self.settings.workspace_ext)
                };
                self.say(&text, false);
            }
            Ok(false) => {}
            Err(reason) => self.say(reason, true),
        }
    }

    /// Adds what the Language Extensions and Words row was answered with.
    ///
    /// The file and the rule are `nn_shared::userlang`'s, so the window writes
    /// the same line into the same file. This shell's half is the refresh: a
    /// word that was not drawn before is drawn now, and only a new lexer draws
    /// it, so every tab wearing that language is put back on it through another
    /// one -- `set_language` does nothing when the choice has not changed.
    fn set_language_additions(&mut self, typed: &str) {
        let name = self.tab().language.name(&self.langs);
        match nn_shared::userlang::add(&name, typed) {
            Ok(line) => {
                let langs = self.langs.clone();
                for tab in self.all_tabs_mut() {
                    if tab.language.name(&langs) != name {
                        continue;
                    }
                    if let Language::Spec(index) = tab.language {
                        tab.set_language(&langs, Language::BuiltIn);
                        tab.set_language(&langs, Language::Spec(index));
                    }
                }
                self.say(&format!("{name}: {line}"), false);
            }
            Err(reason) => self.say(&reason, true),
        }
    }

    /// Stores what the Auto-Insert Pairs row was answered with.
    fn set_auto_pairs(&mut self, typed: &str) {
        match nn_shared::prefs::set_auto_pairs(&mut self.settings, typed) {
            Ok(true) => {
                self.settings.save();
                let text = if self.settings.auto_pairs().is_empty() {
                    "auto-insert pairs: none".to_string()
                } else {
                    format!("auto-insert pairs: {}", self.settings.auto_pairs().describe())
                };
                self.say(&text, false);
                self.sync_editor();
            }
            Ok(false) => {}
            Err(reason) => self.say(reason, true),
        }
    }

    /// Stores what the Word Characters row was answered with.
    /// Stores what the Custom Date Time Format row was answered with.
    ///
    /// The rule is `nn-shared`'s, so the window writes the same line and an
    /// empty field puts the same default back.
    fn set_datetime_format(&mut self, typed: &str) {
        if nn_shared::prefs::set_datetime_format(&mut self.settings, typed) {
            self.settings.save();
            let pattern = self.settings.datetime_pattern().to_string();
            let said = format!("date time format: {pattern}");
            self.say(&said, false);
            self.apply_settings();
        }
    }

    fn set_word_chars(&mut self, typed: &str) {
        match nn_shared::prefs::set_word_chars(&mut self.settings, typed) {
            Ok(true) => {
                self.settings.save();
                let text = if self.settings.word_chars.is_empty() {
                    "word characters: the default list".to_string()
                } else {
                    format!("word characters: {}", self.settings.word_chars)
                };
                self.say(&text, false);
                // Both halves: the editor in front reads the list directly, and
                // the find bar is handed it by `apply_settings`.
                self.apply_settings();
                self.sync_editor();
            }
            Ok(false) => {}
            Err(reason) => self.say(reason, true),
        }
    }

    /// Runs the command a prompt was asking for.
    ///
    /// The prompt is a field and nothing else: what a path means, what a line
    /// number means, and what the bar says afterwards all belong here, because
    /// this is the piece that can open a file and the piece with a status line to
    /// answer on.
    /// Writes the bar's four options into the settings, and to disk, when they
    /// changed.
    ///
    /// Every key the bar takes calls this, so it compares first: four values
    /// cost nothing, and a settings file written per keystroke would be a disk
    /// write per letter typed.
    fn remember_find_options(&mut self) {
        let (case, word, mode, wrap) = self.find.remembered();
        if self.settings.find_case == case
            && self.settings.find_word == word
            && self.settings.find_mode == mode
            && self.settings.find_wrap == wrap
        {
            return;
        }
        self.settings.find_case = case;
        self.settings.find_word = word;
        self.settings.find_mode = mode;
        self.settings.find_wrap = wrap;
        self.settings.save();
    }

    fn run_prompt(&mut self, kind: PromptKind, text: String) {
        match kind {
            // Counted from one, as the status bar counts, and clamped by the
            // editor: a line past the end of the file is its last line, which is
            // what the window does with the same number.
            PromptKind::GotoLine => {
                if let Ok(line) = text.trim().parse::<usize>() {
                    self.editor().goto_line(line.saturating_sub(1));
                }
            }
            // The two answers that name a file are the only place the last
            // used directory is recorded: the row is about dialogs that were
            // answered, not about every way a path can reach the editor.
            PromptKind::SaveAs => {
                self.session.remember_directory(Path::new(text.trim()));
                self.save_as(text.trim());
            }
            PromptKind::FindInFiles => self.find_in_files(text.trim()),
            PromptKind::ReplaceInFiles => self.count_for_replace(text.trim()),
            PromptKind::MacroChoice => self.choose_macro(text.trim()),
            PromptKind::MacroRepeat => {
                let Some(which) = self.pending_macro.take() else {
                    // The first question was answered with something that named
                    // no macro, so there is nothing to count.
                    return;
                };
                self.run_macro_multiple(which, text.trim());
            }
            // Not trimmed to a label: the command line goes to the shell as it
            // was typed, because a quoted space is the user's and the shell's
            // business, not the prompt's.
            PromptKind::Command => self.start_run(&text),
            PromptKind::BackupDirectory => self.set_backup_directory(&text),
            PromptKind::WordCharacters => self.set_word_chars(&text),
            PromptKind::AutoPairs => self.set_auto_pairs(&text),
            PromptKind::EdgeColumns => self.set_edge_columns(&text),
            PromptKind::SessionExtension => self.set_session_ext(&text),
            PromptKind::WorkspaceExtension => self.set_workspace_ext(&text),
            PromptKind::LanguageAdditions => self.set_language_additions(&text),
            PromptKind::ExportShortcuts => self.export_shortcuts(text.trim()),
            PromptKind::ImportTheme => self.import_theme(text.trim()),
            PromptKind::ImportNotepad => self.import_notepad(text.trim()),
            PromptKind::MacroDelete => self.delete_macro(text.trim()),
            PromptKind::DeleteRunCommand => self.delete_run_command(text.trim()),
            PromptKind::ImportPlugin => self.import_plugin(text.trim()),
            PromptKind::ImportLanguage => self.import_language(text.trim()),
            PromptKind::ExportLanguage => self.export_language(text.trim()),
            PromptKind::ExportTheme => self.export_theme(text.trim()),
            PromptKind::ValidateShortcuts => self.check_shortcuts(text.trim()),
            PromptKind::LoadSession => self.load_session_from(text.trim()),
            PromptKind::SaveSessionFile => self.save_session_to(text.trim()),
            // The delimiter is not trimmed: a space is a delimiter as much as a
            // comma is, and the window reads the answer the same way.
            PromptKind::SplitLines => {
                if !text.is_empty() {
                    self.edit(|ed| {
                        ed.transform_lines_keeping_caret(|block| {
                            nn_core::lines::split(block, &text)
                        })
                    });
                }
            }
            PromptKind::Rename => self.rename_to(text.trim()),
            // Decimal or `0x` hex, because a code point is written both ways and
            // refusing one of them would be a puzzle rather than a rule.
            PromptKind::FindChar => {
                let typed = text.trim();
                let code = match typed.strip_prefix("0x").or(typed.strip_prefix("0X")) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => typed.parse::<u32>().ok(),
                };
                match code {
                    Some(code) => self.find_char_in_range(code),
                    None => {
                        let said = format!("{typed:?} is not a character code");
                        self.say(&said, true);
                    }
                }
            }
            // The row edits the pattern; the menu command inserts it. Nothing
            // is written into the document on the way out of a dialog.
            PromptKind::DateTimeFormat => self.set_datetime_format(&text),
            // The list is narrowed to the rows whose line matches this one too,
            // and the bar says how many are left: a filter that empties a list
            // must say so rather than looking like a search that failed.
            PromptKind::FindInResults => {
                let typed = text.trim();
                if typed.is_empty() {
                    return;
                }
                let left = match self.find.matcher_for(typed) {
                    Some(search) => self.results.narrow(&search),
                    None => {
                        let said = format!("{typed:?} is not a pattern");
                        self.say(&said, true);
                        return;
                    }
                };
                if left == 0 {
                    self.say("no result matches that too", true);
                } else {
                    let said = nn_shared::results::left_noun(left);
                    self.say(&said, false);
                }
            }
            PromptKind::SearchEngine => {
                if !text.trim().is_empty() {
                    self.settings.search_engine = text.trim().to_string();
                    self.settings.save();
                }
            }
            PromptKind::HashFile => {
                if let Some(hash) = self.pending_hash.take() {
                    if !text.trim().is_empty() {
                        self.hash_file(hash, Path::new(text.trim()));
                    }
                }
            }
            // Not trimmed: the whitespace a text starts with is part of what is
            // being digested, and an empty field is the document in front.
            PromptKind::HashText => {
                if let Some(hash) = self.pending_hash.take() {
                    if text.is_empty() {
                        self.hash_document(hash);
                    } else {
                        let digest = hash.digest(text.as_bytes());
                        let said = format!("{}: {digest}", hash.name());
                        self.copy(digest);
                        self.say(&said, false);
                    }
                }
            }
            // The one prompt whose answer is not trimmed: leading spaces are
            // often the whole reason for asking, since the row exists to line
            // a column of text up.
            PromptKind::ColumnText => {
                if !text.is_empty() {
                    let column = nn_core::Column::text(&text);
                    self.edit(|ed| ed.insert_column(&column) > 0);
                }
            }
            // A line that does not parse says why on the bar and writes
            // nothing: half a column of numbers is worse than none.
            PromptKind::NumberSpec => match nn_core::Numbering::parse(&text) {
                Ok(numbering) => {
                    let column = nn_core::Column::numbers(&numbering);
                    self.edit(|ed| ed.insert_column(&column) > 0)
                }
                Err(why) => self.say(&why, true),
            },
        }
    }

    /// Writes the keymap where the prompt said, and says what went.
    ///
    /// The bytes are `nn_shared::nppshortcuts`', so the file the terminal writes
    /// is the file the window writes; what a shell adds is the sentence, which is
    /// the export's own summary. It counts the commands Notepad++ has no number
    /// for rather than letting them disappear quietly: a binding that is silently
    /// left out is one the reader would find missing later, in another program.
    fn export_shortcuts(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let keymap = self.settings.keymap.clone();
        let runs = self.settings.runs.clone();
        let where_to = std::path::Path::new(path);
        match nn_shared::nppshortcuts::write_shortcuts(&keymap, &runs, where_to) {
            Ok(export) => {
                let said = export.summary();
                self.say(&said, false);
            }
            Err(error) => {
                let said = format!("Cannot write {path}: {error}");
                self.say(&said, true);
            }
        }
    }

    /// Takes the colours from a `stylers.xml` and keeps its path.
    ///
    /// The path rather than the colours, so editing the file and starting again
    /// picks the edit up; a file that has gone missing since leaves the built-in
    /// theme alone, which is what the window does. Both refusals are
    /// `nn-shared`'s, so the two shells say the same thing about the same file.
    fn import_theme(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let path = std::path::Path::new(path);
        let theme = match nn_shared::theme::read_stylers(path) {
            Ok(theme) => theme,
            Err(said) => {
                self.say(&said, true);
                return;
            }
        };
        self.settings.theme_path = Some(path.display().to_string());
        self.settings.save();
        // The same file is the per-language set as well as the chrome's theme:
        // Notepad++ keeps one `stylers.xml` for both, so importing it installs
        // the tables the Style Configurator edits and not only the flattened
        // nine colours the grid is drawn with.
        match nn_shared::styles::install(path, &self.settings.style_set) {
            Ok(set) => self.stylers = set,
            Err(said) => self.say(&said, true),
        }
        // Straight onto the screen rather than at the next settings change: the
        // file is the whole answer, and a box that closed on an unchanged page
        // would look like a refusal.
        self.theme = theme;
        self.palette_language.clear();
        self.sync_palette();
        let said = nn_shared::theme::imported(path);
        self.say(&said, false);
    }

    /// Takes what a Notepad++ installation had, and says what the terminal
    /// kept.
    ///
    /// The reader is the window's -- `nn_shared::nppconfig` -- so the two
    /// shells cannot disagree about what a `config.xml` says. What they differ
    /// on is what they can do with the answer, and that is passed in rather
    /// than assumed: a terminal's font belongs to the terminal, and a
    /// user-defined language needs a lexer registry no cell grid has, so the
    /// import writes the colours, the tab width and the keymap and leaves those
    /// two for the window. The sentence names the difference instead of
    /// claiming an import the reader would not see.
    /// Re-reads the user-defined language file and re-highlights what it names.
    ///
    /// The set is replaced rather than merged, because here the file is the whole
    /// truth: a language that was taken out of it is one the tabs no longer have.
    /// Each tab holding a user-defined language is given it again, through
    /// another language first -- `set_language` does nothing when the choice has
    /// not changed, and what has changed is the words behind it.
    fn reload_langs(&mut self) {
        self.langs = load_langs();
        self.report_language_problems();
        self.rebuild_menus();
        let langs = self.langs.clone();
        for tab in &mut self.tabs {
            if let Language::Udl(index) = tab.language {
                tab.set_language(&langs, Language::BuiltIn);
                tab.set_language(&langs, Language::Udl(index));
            }
        }
    }

    /// Opens the Define Your Language box on the languages an installation has.
    ///
    /// The window's dialog and this box are the same feature: the list, the two
    /// fields, the five operations and the refusals are `nn_shared::udlform`'s,
    /// and only the drawing and the keys differ. Reading the set here rather
    /// than keeping one in hand is what makes the box show what the files hold,
    /// including a language dropped into the folder since this run started.
    fn open_udl(&mut self) {
        let set = load_langs();
        self.udl.open(&set);
    }

    /// Writes the languages the box edited, and puts them on the screen.
    ///
    /// `save_edited` rather than `save`: a language the folder defines goes back
    /// into its own document, where the next launch reads it, and the single
    /// document would otherwise hold a copy the folder shadows.
    fn save_udls(&mut self, set: &nn_core::udl::UdlSet) {
        let Some(dir) = nn_core::paths::config_app_dir() else {
            self.say("no configuration directory for the languages", true);
            return;
        };
        let said = match nn_shared::udlfiles::save_edited(&dir, set) {
            Ok(()) => nn_shared::udlform::written(&dir.join(nn_shared::udlfiles::FILE)),
            Err(problems) => problems.join("; "),
        };
        self.reload_langs();
        self.palette_language.clear();
        self.sync_palette();
        self.say(&said, false);
    }

    fn import_notepad(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let import = nppconfig::Import::read(std::path::Path::new(path));
        let before = self.settings.runs.len();
        let mut settings = self.settings.clone();
        if import.apply(&mut settings, nppconfig::Honoured::TERMINAL) > 0 {
            self.settings = settings;
            self.settings.save();
            self.apply_settings();
        }
        // A Run command the file brought in is a menu row, and the menus were
        // built when there were fewer of them.
        if self.settings.runs.len() != before {
            self.rebuild_menus();
        }
        if !import.langs.is_empty() {
            self.take_languages(&import.langs);
        }
        let said = import.summary(nppconfig::Honoured::TERMINAL);
        self.say(&said, false);
    }

    /// Merges languages a file just brought in, and shows them.
    ///
    /// Merged rather than replaced: a language defined here and absent from the
    /// imported directory has to survive, and one of the same name is replaced,
    /// which is what makes re-importing an edited language update it.
    fn take_languages(&mut self, read: &nn_core::udl::UdlSet) {
        for udl in read.langs() {
            self.langs.add(udl.clone());
        }
        save_langs(&self.langs);
        self.rebuild_menus();
        // A tab showing a language that was just redefined has to be given it
        // again, or it keeps the old colours until it is reopened. The window
        // asks each tab's language; here it is the tab's own field, which is
        // why the tab keeps one.
        let langs = self.langs.clone();
        for tab in &mut self.tabs {
            if let Language::Udl(index) = tab.language {
                tab.set_language(&langs, Language::BuiltIn);
                tab.set_language(&langs, Language::Udl(index));
            }
        }
    }

    /// Reads the languages in `path` into the folder the editor loads from.
    ///
    /// The file stays where it is and the languages are copied, because the
    /// folder is read at every launch and a path outside it would be read once.
    fn import_language(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let Some(dir) = nn_core::paths::config_app_dir() else {
            self.say("No configuration directory", true);
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        match nn_shared::udlfiles::import_one(&dir, std::path::Path::new(path)) {
            Ok(read) => {
                let said = format!("Imported {}", read.names().join(", "));
                self.take_languages(&read);
                self.say(&said, false);
            }
            Err(reason) => self.say(&reason, true),
        }
    }

    /// Writes the language in front out as a `userDefineLang.xml` of its own.
    ///
    /// The question is where, not which: the tab in front is the language a
    /// reader has picked, and asking again would let the two disagree.
    fn export_language(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let index = match self.tabs.get(self.active).map(|tab| tab.language) {
            Some(Language::Udl(index)) => index,
            _ => {
                self.say("The language in front is not a user-defined one", true);
                return;
            }
        };
        let Some(name) = self.langs.get(index).map(|udl| udl.name.clone()) else {
            return;
        };
        match nn_shared::udlfiles::export_one(
            &self.langs,
            &name,
            std::path::Path::new(path),
        ) {
            Ok(()) => {
                let said = format!("Exported {name} to {path}");
                self.say(&said, false);
            }
            Err(reason) => self.say(&reason, true),
        }
    }

    /// Writes the theme and its style tables out as a `stylers.xml`.
    ///
    /// The set is the one the Style Configurator edits and the theme is the one
    /// on screen, both taken as they stand: what leaves is the look the reader
    /// has, not a re-read of a file that may be older than the box they just
    /// closed.
    fn export_theme(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let said = match nn_shared::styles::export(
            &self.stylers,
            &self.theme,
            std::path::Path::new(path),
        ) {
            Ok(()) => nn_shared::theme::exported(std::path::Path::new(path)),
            Err(said) => said,
        };
        self.say(&said, false);
    }

    /// Copies a `.wasm` into the plugin folder and says what arrived.
    ///
    /// The copy is `nn_core::plugin`'s and the sentence `nn_shared::host`'s, so
    /// this row does exactly what the window's does. What follows the copy is the
    /// terminal's own: the folder is the list of what is installed, so one reload
    /// puts the new file's commands on the Plugins menu, and the plugins that were
    /// running stay running because the reload is handed the settings' names.
    fn import_plugin(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let Some(dir) = nn_core::paths::config_file("plugins") else {
            return;
        };
        let name = match nn_core::plugin::install(std::path::Path::new(path), &dir) {
            Ok(target) => target
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Err(said) => {
                self.say(&said, true);
                return;
            }
        };
        self.plugins.reload(&self.settings.enabled_plugins);
        self.sync_plugin_menu();
        nn_shared::pluginlang::set_names(&self.plugins.names());
        self.sync_plugin_panels();
        let commands: usize = self
            .plugins
            .inventory()
            .iter()
            .map(|entry| entry.commands.len())
            .sum();
        let said = nn_shared::host::imported_plugin(&name, commands);
        self.say(&said, false);
    }

    /// Checks a `shortcuts.xml` and says what it holds.
    ///
    /// The same reader the import uses, so a file that checks here is a file the
    /// import will accept, and the count of entries this build does not have is
    /// the one thing worth saying before it is imported.
    fn check_shortcuts(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let path = std::path::Path::new(path);
        let (said, failed) = match nn_shared::nppshortcuts::check(path) {
            Ok(checked) => (checked.summary(path), false),
            Err(said) => (said, true),
        };
        self.say(&said, failed);
    }

    /// Starts a blank document with no name, in a tab of its own.
    ///
    /// The window pushes a tab here, and now so does the shell: the buffer in
    /// front keeps its unsaved changes, which is what tab 135 was for. Nothing is
    /// said about it because the bar already is -- the path becomes `[No Name]`
    /// and the count beside it goes up by one.
    fn new_document(&mut self) {
        let tab = self.blank_tab();
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    /// The tab a blank document opens in, in the configured language.
    ///
    /// The language is named in the settings rather than indexed, because a
    /// language file dropped in the folder moves every index after it.
    ///
    /// Every empty document comes through here -- the blank page at startup, New,
    /// and the tab that takes the place of the last one closed -- so the three
    /// settings hold for all of them and not only for the one New makes.
    fn blank_tab(&self) -> Tab {
        let mut tab = Tab::new(nn_shared::prefs::new_document(&self.settings), &self.langs);
        if let Some(index) = self
            .settings
            .new_language
            .as_deref()
            .and_then(nn_core::lang_by_name)
        {
            tab.set_language(&self.langs, Language::Spec(index));
        }
        tab
    }

    /// The document a ghost-type launch writes into, if it asked for one.
    ///
    /// The text is resolved here rather than on the first frame, so a name that
    /// matches no quote -- or a file that cannot be read -- is said on the bar
    /// before anything is typed, and no empty tab is left behind for it. The
    /// typist starts at nothing and is stepped by [`App::advance`].
    fn start_ghost_tab(&mut self, launch: &nn_shared::cli::Args) -> Option<usize> {
        let request = launch.ghost.as_ref()?;
        let script = match nn_shared::ghost::script(request, launch.ghost_speed, self.seed()) {
            Ok(script) => script,
            Err(said) => {
                self.say(&said, true);
                return None;
            }
        };
        let tab = self.blank_tab();
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.ghost = Some(nn_shared::ghost::Typist::new(script));
        Some(self.active)
    }

    /// Types a quote in a tab of its own, which is the About box's Easter egg.
    fn type_quote(&mut self, request: &nn_shared::ghost::Request) {
        match nn_shared::ghost::script(request, nn_shared::ghost::Speed::Fast, self.seed()) {
            Ok(script) => {
                let tab = self.blank_tab();
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
                self.ghost = Some(nn_shared::ghost::Typist::new(script));
            }
            Err(said) => self.say(&said, true),
        }
    }

    /// The quote a selection names, when the Easter eggs are allowed.
    ///
    /// One word or phrase and nothing else: a selection that wraps a line is a
    /// paragraph being read, not a name being typed, and the About box is what a
    /// reader who meant that wants.
    fn selected_quote(&mut self) -> Option<nn_shared::ghost::Request> {
        if !self.eggs {
            return None;
        }
        let name = self.editor().selected_text();
        let name = name.trim();
        if name.is_empty() || name.contains('\n') {
            return None;
        }
        nn_shared::ghost::named(name)?;
        Some(nn_shared::ghost::Request::Quote(name.to_string()))
    }

    /// A number that changes between presses, for the quote `random` lands on.
    fn seed(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.subsec_nanos() as u64 ^ since.as_secs())
            .unwrap_or(0)
            ^ (self.tabs.len() as u64) << 8
    }

    /// Appends the next stretch of the ghost typing, if one is running.
    ///
    /// The text goes in through the editor rather than through [`App::paste`]:
    /// a paste records a macro step and lands in the find bar when one is up, and
    /// a launch that types for the reader is neither.
    fn type_ghost(&mut self, dt: f32) {
        let Some(mut typist) = self.ghost.take() else {
            return;
        };
        let chunk = typist.advance(dt).to_string();
        let done = typist.done();
        if !chunk.is_empty() {
            let line = self.editor().caret_line();
            self.editor().insert(&chunk);
            self.refresh_from(line);
        }
        if !done {
            self.ghost = Some(typist);
        }
    }

    /// Moves to the next or the previous document, wrapping around.
    ///
    /// The window says nothing here either, and it can afford to: the strip is
    /// on screen and the new tab is the one drawn in front. The terminal's answer
    /// is the bar's, which names the file that is now in front and the count it
    /// sits in, so a message would only repeat it. With one document there is
    /// nowhere to go and saying so is better than a chord that looks broken.
    fn cycle_document(&mut self, forward: bool) {
        let count = self.tabs.len();
        if count <= 1 {
            self.say("only one document is open", true);
            return;
        }
        self.active = if forward {
            (self.active + 1) % count
        } else {
            (self.active + count - 1) % count
        };
        self.notify_plugins(Notify::BufferActivated);
    }

    /// Closes the document in front, keeping at least one open.
    ///
    /// The window's `close_tab`, one document at a time. A document with unsaved
    /// changes is asked about first, in the same words and with the same three
    /// answers the window asks in: the buffer is the only place that text exists,
    /// and a Close that dropped it silently would be the one command here that
    /// destroys work. Closing the last tab leaves a blank page rather than an
    /// empty strip: an editor with no document has nowhere to type.
    fn close_document(&mut self) {
        if self.tab().pinned {
            self.say(nn_shared::host::tab_pinned(), true);
            return;
        }
        if self.editor().doc.is_dirty() {
            let question = match self.editor().doc.path() {
                Some(path) => {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    self.tr_with(nn_shared::host::SAVE_CHANGES, &name)
                }
                None => self.tr(nn_shared::host::SAVE_NEW_FILE),
            };
            let answers: Vec<String> = nn_shared::host::CLOSE_ANSWERS
                .iter()
                .map(|answer| self.tr(answer))
                .collect();
            let answers: Vec<&str> = answers.iter().map(String::as_str).collect();
            self.confirm.ask(&question, &answers);
            return;
        }
        self.close_document_now();
    }

    /// The rest of a close: the tab goes, and the bar says what went.
    ///
    /// Split out of [`App::close_document`] because the answer to the question
    /// arrives on a later keystroke, and a close that had to be asked about has to
    /// finish the same way an unasked one does.
    fn close_document_now(&mut self) {
        if self.tabs.len() == 1 && self.settings.tab_exit_on_last {
            // The bar goes with its last document, the way the window does: the
            // loop writes the snapshot and the session on its way out, so this
            // is not a decision to throw work away. Nothing is dirty here, or
            // the question box would have asked first.
            self.quit = true;
            return;
        }
        if self.tabs.len() == 1 {
            let tab = self.blank_tab();
            self.load_tab(tab);
            self.say("closed the last document", false);
            return;
        }
        let closed = self
            .editor()
            .doc
            .path()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "[No Name]".to_string());
        // The closed document's stamp goes with it, so the order does not grow
        // into a history of documents nothing can show. `order` drops it anyway;
        // this is what keeps the list from holding a thousand numbers in a
        // session that opened a thousand files.
        let stamp = self.tabs[self.active].stamp;
        self.notify_plugins(Notify::FileBeforeClose);
        self.mru.forget(stamp);
        self.tabs.remove(self.active);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        self.notify_plugins(Notify::FileClosed);
        self.say(&format!("closed {closed}"), false);
    }

    /// Answers the question box: 0 saves, 1 discards, anything else stays.
    fn answer_confirm(&mut self, index: usize) {
        self.confirm.close();
        if let Some(path) = self.reload_pending.take() {
            // Keep first, Reload second, for the reason the answers are in that
            // order at all: reloading is the answer that loses text.
            if index == 0 {
                self.keep_disk_change(&path);
                let text = nn_shared::host::disk_conflicts(1);
                self.say(&text, true);
            } else if self.adopt_disk_change(&path) {
                let text = nn_shared::host::disk_reloaded(1);
                self.say(&text, false);
            } else {
                self.say("the file could not be read again", true);
            }
            self.ask_next_reload();
            return;
        }
        if self.pending_update {
            self.pending_update = false;
            if index == 0 {
                self.updates.start_install();
                self.show_update_box();
            } else {
                self.update_box = false;
                if let Some(line) = self.updates.status() {
                    self.say(&line, false);
                }
            }
            return;
        }
        if self.pending_save_all {
            self.pending_save_all = false;
            match nn_shared::host::save_all_answer(index) {
                nn_shared::host::SaveAllAnswer::Save => self.save_all_now(),
                nn_shared::host::SaveAllAnswer::NotNow => {
                    self.say(nn_shared::host::save_all_declined(), false);
                }
                nn_shared::host::SaveAllAnswer::Always => {
                    self.settings.save_all_confirm = false;
                    self.save_all_now();
                    self.say(nn_shared::host::save_all_stopped_asking(), false);
                }
            }
            return;
        }
        if self.close_all_pending.is_some() {
            let mut pending = self.close_all_pending.take().expect("checked above");
            let named = pending
                .asking()
                .map(|tab| self.tabs[tab].editor.doc.path().is_some())
                .unwrap_or(false);
            match pending.answer(index, named) {
                nn_shared::closeall::Outcome::Ask(_) => {
                    self.close_all_pending = Some(pending);
                    self.ask_close_all();
                }
                nn_shared::closeall::Outcome::Close { save, discard } => {
                    self.finish_close_all(&save, &discard);
                }
                nn_shared::closeall::Outcome::NeedsName => {
                    self.say(nn_shared::closeall::needs_name(), true);
                }
                nn_shared::closeall::Outcome::Stop => {
                    self.say(nn_shared::closeall::cancelled(), false);
                }
            }
            return;
        }
        if self.pending_replace.is_some() {
            if index == 0 {
                self.replace_now();
            } else {
                self.pending_replace = None;
                self.say("replace in files: cancelled", false);
            }
            return;
        }
        match index {
            0 => self.save_then_close(),
            1 => self.close_document_now(),
            _ => {}
        }
    }

    /// Saves the document in front, then closes it.
    ///
    /// An untitled buffer has nowhere to be written yet, so the answer is the Save
    /// As prompt with the close remembered: the write happens from that prompt's
    /// answer, which knows nothing about the question that opened it.
    fn save_then_close(&mut self) {
        if self.editor().doc.path().is_none() {
            self.close_after_save = true;
            // Where the answer is typed from is the Default Directory row's
            // business even here: an untitled buffer being saved for the first
            // time is the case the row was written for.
            let start = self.start_directory();
            self.prompt.open_with(PromptKind::SaveAs, &start);
            return;
        }
        self.save();
        if self.editor().doc.is_dirty() {
            // The write failed, and `save` has already said so on the bar. The
            // document stays: closing it now would be the loss the question was
            // asked to prevent.
            return;
        }
        self.close_document_now();
    }

    /// The translation of `english`, or the English itself with no language.
    ///
    /// The widgets translate their own labels; this is for the sentences the shell
    /// writes, like the one a close has to ask.
    fn tr(&self, english: &str) -> String {
        self.catalog
            .as_ref()
            .map(|catalog| catalog.tr(english).to_string())
            .unwrap_or_else(|| english.to_string())
    }

    /// The translation of `english` with its `%s` filled in by `argument`.
    fn tr_with(&self, english: &str, argument: &str) -> String {
        self.catalog
            .as_ref()
            .map(|catalog| catalog.tr_with(english, argument))
            .unwrap_or_else(|| english.replacen("%s", argument, 1))
    }

    /// Closes every document, asking about each one that holds an edit first.
    ///
    /// The questions and the four answers are `nn_shared::closeall`'s, so the
    /// window asks the same ones in the same order. Nothing is written until the
    /// last question has an answer, which is why `Cancel` leaves every file as it
    /// was: the answers already given are a list the close still holds.
    fn close_all(&mut self) {
        // A dirty tab is asked about one at a time, in strip order, with the
        // manual's four answers: the sequence is `nn_shared::closeall`'s, so the
        // window asks the same questions in the same order. A pinned tab is not
        // asked about at all, because the close leaves it where it is.
        let dirty: Vec<usize> = (0..self.tabs.len())
            .filter(|&index| {
                !self.tabs[index].pinned && self.tabs[index].editor.doc.is_dirty()
            })
            .collect();
        match nn_shared::closeall::Pending::new(dirty) {
            Some(pending) => {
                self.close_all_pending = Some(pending);
                self.ask_close_all();
            }
            None => self.close_all_now(),
        }
    }

    /// Asks the question the sequence is standing on, if the box is free.
    fn ask_close_all(&mut self) {
        if self.confirm.is_open() {
            return;
        }
        let Some(tab) = self
            .close_all_pending
            .as_ref()
            .and_then(nn_shared::closeall::Pending::asking)
        else {
            return;
        };
        let name = self.tabs[tab].editor.doc.path().and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        });
        let question = match name.as_deref() {
            Some(name) => self.tr_with(nn_shared::closeall::question_key(Some(name)), name),
            None => self.tr(nn_shared::closeall::question_key(None)),
        };
        let answers: Vec<String> = nn_shared::closeall::ANSWERS
            .iter()
            .map(|answer| self.tr(answer))
            .collect();
        let answers: Vec<&str> = answers.iter().map(String::as_str).collect();
        // Escape is `Cancel`, which is the third answer: a key pressed to put a
        // box away must not be the one that drops a document's edits.
        self.confirm
            .ask_cancelling(&question, &answers, nn_shared::closeall::ANSWERS.len() - 2);
    }

    /// Writes the documents the reader said `Yes` about, then closes the set.
    ///
    /// A failed write stops the close: the tab stays, and the bar already says
    /// which file could not be written.
    fn finish_close_all(&mut self, save: &[usize], discard: &[usize]) {
        for &index in save {
            if let Some(path) = self.tabs[index]
                .editor
                .doc
                .path()
                .map(std::path::Path::to_path_buf)
            {
                if let Some(reason) = self.keep_previous(&path) {
                    self.say(&reason, true);
                }
            }
            let tab = &mut self.tabs[index];
            if tab.editor.doc.path().is_some() && tab.editor.doc.save().is_err() {
                let name = tab
                    .editor
                    .doc
                    .path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                self.say(&format!("{} could not be written", name), true);
                return;
            }
        }
        let _ = discard;
        self.close_all_now();
    }

    /// The close itself, once no question is left.
    ///
    /// A pinned tab survives, which is the promise [`Action::PinTab`] makes and
    /// the window's own rule: the pinned ones are already the prefix of the
    /// strip, so keeping the prefix keeps them in the order they were pinned.
    /// With nothing pinned this leaves one blank page, because an editor with no
    /// document has nowhere to type.
    fn close_all_now(&mut self) {
        let kept = self.tabs.iter().take_while(|tab| tab.pinned).count();
        let closed = self.tabs.len() - kept;
        let stamps: Vec<u64> = self.tabs[kept..].iter().map(|tab| tab.stamp).collect();
        for stamp in stamps {
            self.mru.forget(stamp);
        }
        self.tabs.truncate(kept);
        self.active = 0;
        // A pane always holds a document, so an empty strip gets a blank page --
        // pushed rather than loaded, because `load_tab` writes into the slot the
        // document in front holds and there is none left.
        if self.tabs.is_empty() {
            let tab = self.blank_tab();
            self.tabs.push(tab);
        }
        self.say(&format!("closed {closed} documents"), false);
    }

    /// Closes every tab `keep` does not name, refusing while one of them has
    /// unsaved changes.
    ///
    /// The window's two promises, and its reasons: a pinned tab is never doomed,
    /// whatever the row says, because that is what pinning is for; and a bulk
    /// close that would drop an edit refuses whole and names the count, because
    /// there is no save prompt here to catch it one tab at a time.
    fn close_tabs(&mut self, keep: KeepTabs) {
        let active = self.active;
        let doomed: Vec<usize> = (0..self.tabs.len())
            .filter(|&index| {
                let stays = match keep {
                    KeepTabs::ActiveOnly => index == active,
                    KeepTabs::FromActive => index >= active,
                    KeepTabs::UpToActive => index <= active,
                    KeepTabs::Pinned => self.tabs[index].pinned,
                    KeepTabs::Dirty => self.tabs[index].editor.doc.is_dirty(),
                };
                !stays && !self.tabs[index].pinned
            })
            .collect();
        if doomed.is_empty() {
            self.say("nothing to close", false);
            return;
        }
        let dirty = doomed
            .iter()
            .filter(|&&index| self.tabs[index].editor.doc.is_dirty())
            .count();
        if dirty > 0 {
            let text = nn_shared::host::unsaved_tabs(dirty);
            self.say(&text, true);
            return;
        }
        // Every doomed tab hears `NPPN_FILEBEFORECLOSE` before any of them goes,
        // which is what a plugin that writes one note per document needs: the
        // handler is handed the document in front, so the note is about that one
        // and the count is the shell's to say.
        for _ in 0..doomed.len() {
            self.notify_plugins(Notify::FileBeforeClose);
        }
        // Back to front, so the indices of the tabs still to remove stay valid.
        for &index in doomed.iter().rev() {
            self.mru.forget(self.tabs[index].stamp);
            self.tabs.remove(index);
        }
        for _ in 0..doomed.len() {
            self.notify_plugins(Notify::FileClosed);
        }
        self.active -= doomed.iter().filter(|&&index| index < active).count();
        // A pane always holds a document; the window opens a blank page for the
        // same reason.
        if self.tabs.is_empty() {
            let tab = self.blank_tab();
            self.tabs.push(tab);
            self.active = 0;
        }
        let closed = doomed.len();
        let noun = if closed == 1 { "document" } else { "documents" };
        self.say(&format!("closed {closed} {noun}"), false);
    }

    /// Reads the document's file again, dropping what was typed since.
    ///
    /// The window's Reload does the same, and the command's whole meaning is
    /// "throw away what I have and read the file". The one liberty taken here is
    /// saying so: the window's tab loses its `[+]` mark where a reader can see it,
    /// and the terminal's bar is the only place the fact can land.
    fn reload(&mut self) {
        let Some(path) = self.editor().doc.path().map(|path| path.to_path_buf()) else {
            self.say("nothing to reload: this buffer has no file", true);
            return;
        };
        // `from_file` rather than `open`: a file that has been deleted since it
        // was opened is an error to report, not a blank page to hand back.
        self.notify_plugins(Notify::FileBeforeLoad);
        match Document::from_file(&path) {
            Ok(doc) => {
                let dropped = self.editor().doc.is_dirty();
                let read_only = self.editor().doc.is_read_only();
                let monitoring = self.tabs[self.active].monitoring;
                self.load(doc);
                if read_only {
                    self.editor().doc.set_read_only(true);
                }
                // Both flags are statements about the file, not about its text,
                // so re-reading the text does not end them.
                self.tabs[self.active].monitoring = monitoring;
                let at = path.display();
                if dropped {
                    self.say(
                        &format!("reloaded {at} (unsaved changes were dropped)"),
                        true,
                    );
                } else {
                    self.say(&format!("reloaded {at}"), false);
                }
            }
            Err(error) => {
                self.notify_plugins(Notify::FileLoadFailed);
                self.say(&format!("cannot reload: {error}"), true)
            }
        }
    }

    /// The directory the next Open or Save As field starts in, with the slash
    /// that separates it from the name about to be typed.
    ///
    /// The Default Directory row decides: the document's own directory by
    /// default, the last directory a dialog was answered in otherwise. Empty
    /// when neither answers, which leaves the field blank rather than starting
    /// it with a guess.
    fn start_directory(&self) -> String {
        let document = self.tab().editor.doc.path();
        self.session
            .start_directory(&self.settings, document)
            .map(|dir| format!("{}/", dir.display()))
            .unwrap_or_default()
    }

    /// Opens `typed` in a tab of its own, or moves to the tab that has it.
    ///
    /// Made absolute, because a relative name means a different file the next
    /// time the shell is started from somewhere else -- the window learned that
    /// and `nn_core::paths::absolute` is what it learned it into. Nothing is
    /// refused on account of the buffer in front: that is the window's rule too,
    /// and it is what the tabs are for.
    ///
    /// A file that is already open is switched to rather than opened twice, of
    /// course: two tabs on one file would be two buffers writing over each other,
    /// with the last save winning and nothing said about it.
    ///
    /// A name that is not there opens a blank page for it rather than an error,
    /// which is `Document::open`'s rule and the window's: `npp notes.txt` in a
    /// directory without `notes.txt` gives a buffer whose first save creates the
    /// file.
    fn open_path(&mut self, typed: &str) {
        if typed.is_empty() {
            self.say("open: type a path", true);
            return;
        }
        let path = absolute(Path::new(typed));
        let already = self.has_tab(&path);
        if !self.show_file(&path) {
            return;
        }
        let message = if already {
            format!("already open: {}", path.display())
        } else {
            format!("opened {}", path.display())
        };
        self.say(&message, false);
    }

    /// Opens every path the browser answered with, in the order it named them.
    ///
    /// The window's `open_files`, less the window: the last document opened is
    /// the one left in front, which is the order the marks were made in. The
    /// directory is remembered once, from the first path, because that is the
    /// folder the reader walked to.
    fn open_files(&mut self, paths: &[PathBuf]) {
        if let Some(first) = paths.first() {
            self.session.remember_directory(first);
        }
        for path in paths {
            self.open_path(&path.display().to_string());
        }
    }

    /// Whether a tab already has `path`.
    fn has_tab(&self, path: &Path) -> bool {
        self.tabs
            .iter()
            .any(|tab| tab.editor.doc.path() == Some(path))
    }

    /// Puts the tab holding `path` in front, opening it when no tab has it.
    ///
    /// The half of `Open` that a hit in the results list needs too: it moves to
    /// the document and says nothing when it works, because what the bar says
    /// afterwards belongs to the command that asked. A file that cannot be read
    /// is reported here rather than by the caller, so the two commands cannot
    /// word the same failure differently.
    fn show_file(&mut self, path: &Path) -> bool {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.editor.doc.path() == Some(path))
        {
            self.active = index;
            self.notify_plugins(Notify::BufferActivated);
            return true;
        }
        // A name that is not there opens a blank page that will create it on the
        // first save, as the window does; anything that can be read comes in
        // through the opener, which reads a big file on a thread and hands back
        // its first page to show meanwhile.
        // A file named with the Session File Extension holds tabs and not text:
        // the session is read and the files it lists are opened in its place.
        // The rule is the shared one, so this shell and the window cannot
        // disagree about which files those are.
        if path.exists()
            && nn_shared::filekind::is_session_file(&self.settings.session_ext, path)
        {
            self.load_session_from(&path.display().to_string());
            return true;
        }
        // The workspace row is the same idea against the panel: the file holds
        // projects rather than text, so it fills the three slots and opens the
        // first panel instead of becoming a tab.
        if path.exists()
            && nn_shared::filekind::is_workspace_file(&self.settings.workspace_ext, path)
        {
            self.load_workspace(path);
            return true;
        }
        self.notify_plugins(Notify::FileBeforeOpen);
        if path.exists() {
            return match nn_core::opening::open(path) {
                Ok(mut opening) => {
                    let doc = opening.take_preview();
                    let complete = opening.complete;
                    self.tabs.push(Tab::new(doc, &self.langs));
                    self.active = self.tabs.len() - 1;
                    self.record_recent(path);
                    self.notify_plugins(Notify::FileOpened);
                    if !complete {
                        let said = loading_line(&opening);
                        self.loading.push(opening);
                        self.say(&said, false);
                    }
                    true
                }
                Err(error) => {
                    self.say(&format!("cannot open {}: {error}", path.display()), true);
                    false
                }
            };
        }
        match Document::open(path) {
            Ok(doc) => {
                self.tabs.push(Tab::new(doc, &self.langs));
                self.active = self.tabs.len() - 1;
                self.record_recent(path);
                self.notify_plugins(Notify::FileOpened);
                true
            }
            Err(error) => {
                self.say(&format!("cannot open {}: {error}", path.display()), true);
                false
            }
        }
    }

    /// The text the two selection searches look for: the selection itself, or
    /// the word under the caret when nothing is selected.
    ///
    /// The fallback is the window's: a reader who put the caret on a word and
    /// pressed the key meant that word, and making them select it first would be
    /// a step the window does not ask for either.
    fn find_needle(&self) -> String {
        let editor = &self.tabs[self.active].editor;
        if editor.selection_len() > 0 {
            editor.selected_text()
        } else {
            editor
                .highlight_word()
                .map(|range| editor.doc.slice(range))
                .unwrap_or_default()
        }
    }

    /// Selects the next occurrence of the selection and grows to cover both.
    ///
    /// The anchor stays where it was, so what ends up selected is everything
    /// between the first hit and this one -- the window's promise for the row,
    /// down to the sentence said when there is nothing to search for.
    fn select_and_find(&mut self, forward: bool) {
        let needle = self.find_needle();
        if needle.is_empty() {
            self.say("Select something to search for", false);
            return;
        }
        let editor = &self.tabs[self.active].editor;
        let from = if forward {
            editor.selection_end()
        } else {
            editor.selection_start()
        };
        let Some(found) = nn_core::next_match(editor, &needle, from, forward) else {
            let said = format!("No further match for {needle:?}");
            self.say(&said, false);
            return;
        };
        let anchor = editor.selection_start();
        let end = found.end.max(anchor);
        self.tab_mut().editor.select_range(anchor..end);
    }

    /// Steps to a match without opening the bar, and selects only that match.
    ///
    /// Notepad++ calls this volatile because the highlight goes when the caret
    /// moves. Here the matches are read from the selection on every press, which
    /// is the same promise with no state to clear: the selection is whatever the
    /// last step left, and the next press reads it again.
    fn volatile_find(&mut self, forward: bool) {
        let needle = self.find_needle();
        if needle.is_empty() {
            self.say("Select something to search for", false);
            return;
        }
        let editor = &self.tabs[self.active].editor;
        let from = if forward {
            editor.selection_end()
        } else {
            editor.selection_start()
        };
        match nn_core::next_match(editor, &needle, from, forward) {
            Some(found) => self.tab_mut().editor.select_range(found),
            None => {
                let said = format!("No further match for {needle:?}");
                self.say(&said, false);
            }
        }
    }

    /// The folder a Find in Files search runs over by default.
    ///
    /// The one holding the file in front, because "find in files" means "find in
    /// the files around this one", and the working directory for a buffer that
    /// has never been saved -- the window's rule, word for word.
    fn default_search_dir(&self) -> PathBuf {
        self.tab()
            .editor
            .doc
            .path()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    /// The open documents a folder search reads instead of the disk.
    ///
    /// The manual's rule is that a search matches the tabs and not the disk, and
    /// the tabs that differ from the disk are the ones with unsaved changes: a
    /// clean tab is showing the file, and counting it as a buffer would send a
    /// replacement into the tab instead of writing the file the reader never
    /// changed. An untitled buffer is left out for the other reason -- a search
    /// over a directory has no way to name it, and Find All in Current Document
    /// is the command for a buffer like that.
    fn open_buffers(&self) -> nn_shared::buffers::Buffers {
        let mut buffers = nn_shared::buffers::Buffers::new();
        for tab in &self.tabs {
            if tab.editor.doc.is_dirty() {
                if let Some(path) = tab.editor.doc.path() {
                    buffers.insert(path, &tab.editor.doc.text());
                }
            }
        }
        buffers
    }

    /// Searches the files around the document, and lists what it found.
    ///
    /// One field and one optional suffix: `pattern in directory` is the whole of
    /// the prompt's syntax, because it is `nn_core::split_query`'s and therefore
    /// the window's. The walk is synchronous here as it is there: the hit cap
    /// means the common case is over in a few milliseconds, and the alternative
    /// is a thread, a channel and a way to cancel, for the case where it is not.
    fn find_in_files(&mut self, typed: &str) {
        let query = parse_query(typed, self.default_search_dir());
        let pattern = query.pattern;
        let directory = query.directory;
        if pattern.is_empty() {
            self.say("find in files: type a pattern", true);
            return;
        }
        // The filters are the prompt's last clause: `*.rs !vendor`. Semicolons
        // work too, which is how a settings file would have written them.
        let search = FindInFiles::new(&pattern, &directory)
            .with_filters(&query.filters.join(";"))
            .with_hidden(self.settings.search_hidden)
            .with_depth(usize::from(self.settings.search_depth))
            .with_words(self.settings.words())
            // The tabs first, the disk for everything else: a line still being
            // typed in a tab is a line this search can find. The window's rule,
            // and the same one-tab-set reader.
            .with_reader(self.open_buffers().reader());
        match search.run() {
            Ok(hits) => {
                let message = format!(
                    "searched {}: {}",
                    directory.display(),
                    hits_noun(hits.len())
                );
                self.list_hits(hits);
                self.say(&message, false);
            }
            // The window says the same thing, on the desk it prints to.
            Err(error) => self.say(&format!("bad pattern: {error}"), true),
        }
    }

    /// Lists every match in the document in front.
    ///
    /// Notepad++'s "Find All in Current Document", which the window offers as a
    /// button under the find bar and the terminal offers as a menu row: the bar
    /// has nine marks and a terminal row is worth more spent on the document.
    /// The list is the same one Find in Files fills, so a hit is opened the same
    /// way -- including a hit in a buffer that has no file, which switches tabs
    /// instead of reading the disk.
    fn find_all_in_document(&mut self) {
        let pattern = self.find.pattern().to_string();
        if pattern.is_empty() {
            self.say("find all: type a pattern first", true);
            return;
        }
        let tab = self.active;
        let hits = self.find.hits_in(&self.tabs[tab].editor.doc, tab);
        let said = format!("{pattern:?}: {}", hits_noun(hits.len()));
        self.list_hits(hits);
        self.say(&said, false);
    }

    /// Lists every match in every open document, unsaved buffers among them.
    ///
    /// A folder search reads the disk, which is why it never sees a buffer that
    /// was never written; this command is about the tabs, so it reads them. The
    /// files it counts are the tabs that held something, so "2 of 5" is a count
    /// of open documents rather than of anything on disk.
    fn find_all_in_opened_documents(&mut self) {
        let pattern = self.find.pattern().to_string();
        if pattern.is_empty() {
            self.say("find all: type a pattern first", true);
            return;
        }
        let mut hits = Vec::new();
        let mut files = 0usize;
        for tab in 0..self.tabs.len() {
            let found = self.find.hits_in(&self.tabs[tab].editor.doc, tab);
            if !found.is_empty() {
                files += 1;
            }
            hits.extend(found);
        }
        let said = format!(
            "{pattern:?}: {}, {files} of {}",
            hits_noun(hits.len()),
            files_noun(self.tabs.len())
        );
        self.list_hits(hits);
        self.say(&said, false);
    }

    /// Puts `hits` in the results list and brings it to the front.
    ///
    /// The other two lists are closed because only one of them can have the
    /// rows: a terminal has one bottom edge.
    fn list_hits(&mut self, hits: Vec<nn_core::Hit>) {
        self.results.set_hits(hits);
        self.symbols.close();
        self.docs.close();
    }

    /// Reads `needle => pin in ~/src filters *.rs`, counts, and asks.
    ///
    /// The count is what makes the question worth asking: "replace 412
    /// occurrences in 37 files?" is a decision, and "replace in files?" is not.
    /// Nothing is written until the box is answered.
    fn count_for_replace(&mut self, typed: &str) {
        let Some((left, replacement)) = split_replacement(typed) else {
            self.say(
                "replace in files: type the replacement after `=>`, as in `old => new`",
                true,
            );
            return;
        };
        let query = parse_query(left, self.default_search_dir());
        if query.pattern.is_empty() {
            self.say("replace in files: type a pattern", true);
            return;
        }
        let writes = nn_shared::buffers::Writes::new();
        let search = FindInFiles::new(&query.pattern, &query.directory)
            .with_filters(&query.filters.join(";"))
            .with_hidden(self.settings.search_hidden)
            .with_depth(usize::from(self.settings.search_depth))
            .with_words(self.settings.words())
            // Both halves of the tab rule: the count reads the unsaved text, and
            // the answer goes back into the tab rather than onto the disk.
            .with_reader(self.open_buffers().reader())
            .with_writer(writes.writer());
        let counted = match search.count_all() {
            Ok(counted) => counted,
            Err(error) => {
                self.say(&format!("bad pattern: {error}"), true);
                return;
            }
        };
        if counted.occurrences == 0 {
            self.say(
                &format!("nothing to replace in {}", query.directory.display()),
                true,
            );
            return;
        }
        let question = format!(
            "Replace {} in {}?",
            hits_noun(counted.occurrences),
            files_noun(counted.changed.len())
        );
        self.pending_replace = Some((search, replacement.to_string(), writes));
        self.confirm.ask(&question, &["Replace", "Cancel"]);
    }

    /// Counts nothing and writes nothing: the second answer to the question.
    fn replace_now(&mut self) {
        let Some((search, replacement, writes)) = self.pending_replace.take() else {
            return;
        };
        let directory = search.directory.clone();
        let report = match search.replace_all(&replacement) {
            Ok(report) => report,
            Err(error) => {
                self.say(&format!("bad pattern: {error}"), true);
                return;
            }
        };
        // The tabs are given their new text before the reload, and the order is
        // the point: a tab whose unsaved text was matched has no new file on
        // disk to reload, and a reload would throw that text away.
        let applied = self.apply_buffer_writes(&writes.take());
        // A tab showing one of those files is showing text that is no longer on
        // disk, so it is reloaded rather than left to be overwritten later.
        let reloaded = self.reload_paths(&report.changed);
        let mut message = format!(
            "replaced {} in {} in {}",
            hits_noun(report.occurrences),
            files_noun(report.changed.len()),
            directory.display()
        );
        if applied > 0 {
            message.push_str(&format!(", {applied} unsaved"));
        }
        if report.skipped.len() > 0 {
            message.push_str(&format!(", {} not written", files_noun(report.skipped.len())));
        }
        if reloaded > 0 {
            message.push_str(&format!(", {reloaded} reloaded"));
        }
        self.say(&message, false);
    }

    /// Puts the text a replace produced back into the tabs it came from.
    ///
    /// A replaced buffer is marked dirty by `set_text`, which is what it is: the
    /// text in the tab is no longer the file's, and the reader saves it when they
    /// mean to. The tab is re-coloured here rather than on the next frame because
    /// a replace has changed every line's start.
    fn apply_buffer_writes(&mut self, written: &[(PathBuf, String)]) -> usize {
        let mut applied = 0;
        for (path, text) in written {
            for tab in &mut self.tabs {
                let same = tab
                    .editor
                    .doc
                    .path()
                    .is_some_and(|open| nn_shared::buffers::same_file(open, path));
                if !same {
                    continue;
                }
                tab.editor.doc.set_text(text);
                tab.style_all();
                applied += 1;
            }
        }
        applied
    }

    /// Reloads every open tab whose file is in `paths`, and answers how many.
    ///
    /// A tab with unsaved changes is left alone: the buffer is the only copy of
    /// what the user typed, and a tree-wide replace is not permission to throw it
    /// away. Its file has changed under it, so it is marked as such instead.
    fn reload_paths(&mut self, paths: &[std::path::PathBuf]) -> usize {
        let mut reloaded = 0;
        for index in 0..self.tabs.len() {
            let Some(path) = self.tabs[index].editor.doc.path().map(|p| p.to_path_buf()) else {
                continue;
            };
            if !paths.iter().any(|changed| changed == &path) {
                continue;
            }
            if self.tabs[index].editor.doc.is_dirty() {
                continue;
            }
            if let Ok(doc) = nn_core::Document::from_file(&path) {
                self.tabs[index].editor = nn_core::Editor::new(doc);
                reloaded += 1;
            }
        }
        reloaded
    }

    /// The closing tag a `>` just called for, when the document is markup and the
    /// switch is on.
    ///
    /// `None` for every other language, which is why the check is here and not in
    /// the rule: a `Vec<T>` in Rust is not a tag, and the rule cannot know that
    /// from the text in front of it.
    fn closing_tag_now(&self) -> Option<String> {
        if !self.settings.auto_close_tags {
            return None;
        }
        let name = self.tab().language.name(&self.langs);
        if !nn_core::tags::closes_tags(Some(&name)) {
            return None;
        }
        nn_core::tags::closing_tag_at(&self.tab().editor.doc, self.tab().editor.caret())
    }

    /// Brings the results list back, or says there is nothing to show.
    ///
    /// The list leaves the screen when a hit is chosen, because in a terminal it
    /// is a picker; this is how it comes back, with the search that was made
    /// rather than a new one.
    fn search_results_window(&mut self) {
        if !self.results.reopen() {
            self.say("no search results yet", true);
            return;
        }
        // The three lists share the rows above the status bar, so bringing this
        // one back puts the other two away.
        self.symbols.close();
        self.docs.close();
        let message = format!("{} results in the list", self.results.hits().len());
        self.say(&message, false);
    }

    /// Steps to the next or the previous hit, wrapping, and opens it.
    ///
    /// Stepping does not open the list: reading the matches in the document is
    /// one thing, and a row of results over it would be in the way of it.
    fn step_hit(&mut self, forward: bool) {
        match self.results.advance(forward) {
            Some(index) => self.open_hit(index),
            None => self.say("no search results yet", true),
        }
    }

    /// Opens the file a hit points at, and puts the caret where the match is.
    ///
    /// The caret goes to the column as well as the line, which is what makes a
    /// hit a place to stand rather than a line to search again.
    fn open_hit(&mut self, index: usize) {
        let Some(hit) = self.results.hit(index).cloned() else {
            return;
        };
        match hit.tab {
            // A hit from a buffer names its tab and may have no path at all, so
            // the switch is what "open" means; this shell makes no such hits yet,
            // but `Hit` says a search may, and a second tab on one file would be
            // the bug `open_path` exists to prevent.
            Some(tab) if tab < self.tabs.len() => self.active = tab,
            _ => {
                if !self.show_file(&hit.path) {
                    return;
                }
            }
        }
        self.editor().goto_position(hit.line, hit.column);
        let name = match hit.path.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => hit.path.display().to_string(),
        };
        let message = format!(
            "{name}:{} ({}/{})",
            hit.line + 1,
            self.results.position(),
            self.results.hits().len()
        );
        self.say(&message, false);
    }

    /// Copies the row of the results list the cursor is standing on.
    ///
    /// The rows are a tree, so what a file's own row copies is the name and what
    /// a line copies is the row the flat list used to show; both are
    /// `nn_shared::results`' answers, so the window's `Copy` on the same row
    /// leaves the same text behind.
    fn copy_result(&mut self) {
        match self.results.copy_current() {
            Some(text) => {
                self.copy(text);
                self.say("result row copied", false);
            }
            None => self.say("no search results yet", true),
        }
    }

    /// Copies the whole results list, grouped by file.
    fn copy_all_results(&mut self) {
        let text = self.results.copy_all();
        if text.is_empty() {
            self.say("no search results yet", true);
            return;
        }
        let count = self.results.hits().len();
        self.copy(text);
        let said = format!("{count} results copied");
        self.say(&said, false);
    }

    /// Asks for a pattern and keeps only the rows whose line matches it too.
    fn find_in_results(&mut self) {
        if self.results.hits().is_empty() {
            self.say("no search results yet", true);
            return;
        }
        let start = self.find.query().to_string();
        self.prompt.open_with(PromptKind::FindInResults, &start);
    }

    /// Puts the caret on the row's match, with the replace field in reach.
    ///
    /// The row is a pointer to a line and a column, and [`nn_shared::results::target`]
    /// is what turns that back into the match it came from: replacing the first
    /// match of the line would be replacing the wrong one as soon as a line
    /// holds two.
    fn replace_result(&mut self) {
        let Some(index) = self.results.node().and_then(|node| match node {
            nn_shared::results::Node::Hit { hit } => Some(*hit),
            nn_shared::results::Node::File { .. } => None,
        }) else {
            self.say("stand on a matched line first", true);
            return;
        };
        let Some(hit) = self.results.hit(index).cloned() else {
            return;
        };
        self.open_hit(index);
        let Some(search) = self.find.matcher() else {
            self.say("the pattern does not match there any more", true);
            return;
        };
        let target = nn_shared::results::target(&self.tab().editor.doc, &hit, &search);
        match target {
            Some(range) => {
                self.tab_mut().editor.select_range(range);
                self.refresh_from(hit.line);
                let editor = &self.tabs[self.active].editor;
                self.find.open_replace(editor);
                self.say("replace: the match is selected", false);
            }
            None => self.say("the pattern does not match there any more", true),
        }
    }

    /// Opens the change history, or puts it away.
    ///
    /// The rows are built on the press rather than kept up to date all the time:
    /// a document with a thousand steps would otherwise rebuild a thousand rows
    /// on every keystroke for a panel nobody is looking at.
    fn toggle_change_history(&mut self) {
        if self.changes.is_open() {
            self.changes.close();
            return;
        }
        self.show_change_history();
    }

    /// Builds the rows from the active document and shows the list.
    fn show_change_history(&mut self) {
        let rows = nn_shared::changelog::rows(self.tab().editor.history());
        self.changes.show(rows);
        self.changes_tab = self.active;
    }

    /// Rebuilds the rows, if the list is up.
    ///
    /// Called after every edit for the same reason the frame is redrawn: a list
    /// that stopped at the state it opened in would show a history the document
    /// no longer has, and the row a reader picks would revert to a count that is
    /// no longer there.
    fn refresh_change_history(&mut self) {
        if !self.changes.is_open() {
            return;
        }
        let rows = nn_shared::changelog::rows(self.tab().editor.history());
        self.changes.set_rows(rows);
        self.changes_tab = self.active;
    }

    /// Reverts the active document to the state it was in after `keep` steps.
    fn revert_to_step(&mut self, keep: usize) {
        let reverted = self.tab_mut().editor.revert_to(keep);
        if reverted == 0 {
            return;
        }
        self.refresh_all();
        let said = format!("Reverted {reverted} change(s)");
        self.say(&said, false);
    }


    /// Records `step`, if a recording is running.
    ///
    /// One line at each place the shell calls the editor, which is the same
    /// place the window records: a step is an editor call and not a keypress, so
    /// a macro means what it did whoever pressed it.
    fn record(&mut self, step: Recorded) {
        self.recorder.record(step);
    }

    /// Hands every tab its answer for virtual space.
    ///
    /// Two facts decide it: the preference, and whether the tab is drawing a
    /// rectangle right now -- which is the middle value's whole meaning and the
    /// reason this is a walk over the tabs rather than one line in
    /// `apply_settings`. Called wherever a motion or a mode changes the corner,
    /// so the flag the editor reads is the one the keystroke after it expects.
    fn apply_virtual_space(&mut self) {
        let mode = self.settings.virtual_space;
        for tab in &mut self.tabs {
            tab.editor
                .set_virtual_space(mode.allows(tab.block_anchor.is_some()));
        }
    }

    /// Steps the find bar forward or back, recording the step on the way.
    ///
    /// Recorded here rather than in the bar, because the bar is a widget and the
    /// recorder belongs to the program; and only when there is a pattern,
    /// because a find with nothing to look for is a step that would do nothing
    /// the day it plays too. A bar with no pattern at all (`F3` before anything
    /// was ever searched for) records nothing and steps nowhere.
    fn search_step(&mut self, forward: bool) {
        let pattern = self.find.pattern().to_string();
        if !pattern.is_empty() {
            let (options, wrap) = self.find.step_options();
            self.record(Recorded::Find(FindStep {
                pattern,
                options,
                wrap,
                backwards: !forward,
            }));
        }
        self.find.step(&mut self.tabs[self.active].editor, forward);
    }

    /// Moves the caret, recording the motion on the way.
    fn moved(&mut self, motion: Motion, extend: bool) {
        // A motion that does not extend is a new intent, so a half-finished
        // rectangle is dropped rather than completed from a corner the reader
        // has left behind. The window's rule, and the reason it has one.
        if !extend {
            self.tab_mut().block_anchor = None;
        }
        self.apply_virtual_space();
        self.record(Recorded::Move(motion, extend));
        self.editor().move_caret(motion, extend);
    }

    /// Extends the selection by `motion`, as a rectangle when column mode is
    /// on.
    ///
    /// The window's `extend_block`: the block needs two corners, so the first
    /// extending motion puts one down where the caret stood and every one after
    /// it rebuilds the rectangle from them. A selection per line rather than
    /// one run is what makes a keystroke land on every line of the block, which
    /// is what column editing is.
    fn extended(&mut self, motion: Motion) {
        if !self.column_mode {
            self.moved(motion, true);
            return;
        }
        let anchor = match self.tab().block_anchor {
            Some(anchor) => anchor,
            None => {
                let anchor = self.editor().caret_point();
                self.tab_mut().block_anchor = Some(anchor);
                anchor
            }
        };
        // The middle value of the preference allows the caret past the end only
        // while a rectangle is being drawn, and this is the moment one starts, so
        // the flag is set before the motion that will read it.
        self.apply_virtual_space();
        self.record(Recorded::Move(motion, false));
        self.editor().move_caret(motion, false);
        let caret = self.editor().caret_point();
        self.editor().select_block(anchor, caret);
    }

    /// Starts a recording, or stops the one running.
    ///
    /// The window's toggle, one for one: the Macro menu's `Start Recording`
    /// stops a recording that is already running, and `Stop Recording` says
    /// there is nothing to stop when there is not.
    fn toggle_recording(&mut self) {
        if self.recorder.is_recording() {
            self.stop_recording();
            return;
        }
        self.recorder.start();
        self.say("recording a macro", false);
    }

    /// Stops the recorder, saying how much it caught.
    fn stop_recording(&mut self) {
        if !self.recorder.is_recording() {
            self.say("not recording", true);
            return;
        }
        self.recorder.stop();
        let message = format!("macro recorded, {} steps", self.recorder.len());
        self.say(&message, false);
    }

    /// Replays the recorded macro against the document in front.
    ///
    /// The steps go through the same `Editor` calls the keyboard does, so a
    /// macro cannot do anything a person could not, and the highlighter is
    /// re-run from the first of the two lines the caret stood on -- a playback
    /// can move it either way.
    fn play_macro(&mut self) {
        if self.recorder.is_empty() {
            self.say("no macro recorded", true);
            return;
        }
        let steps = self.recorder.len();
        let recorded = self.recorder.clone();
        let index = self.active;
        let before = self.tabs[index].editor.caret_line();
        self.play_recording(&recorded);
        // The tab is looked up again rather than held: a recorded command can
        // switch tabs, and the one the recording started in is the one whose
        // colours are stale either way.
        let from = match self.tabs.get_mut(index) {
            Some(tab) => {
                tab.editor.ensure_caret_visible();
                before.min(tab.editor.caret_line())
            }
            None => before,
        };
        self.refresh_from(from);
        let message = format!("macro played, {steps} steps");
        self.say(&message, false);
    }

    /// Replays `recorded` against the document in front, running a recorded menu
    /// command through this shell's own dispatch.
    ///
    /// The recording is walked in runs rather than in one call, because a command
    /// step needs the whole shell and the editor it works on lives inside
    /// `self.tabs`: `Macro::play_with` hands its callback the editor alone, and a
    /// shell's dispatch cannot be reached from inside `&mut self.tabs[..]`. Cutting
    /// at the command steps keeps the recorded order exactly, and each run is
    /// played by `nn_core` itself, so a text step means here what it means there.
    fn play_recording(&mut self, recorded: &Macro) -> usize {
        if recorded.is_recording() {
            return 0;
        }
        let steps = recorded.steps();
        let mut ran = 0;
        let mut start = 0;
        for (index, step) in steps.iter().enumerate() {
            let Recorded::Command(name) = step else {
                continue;
            };
            ran += self.play_steps(&steps[start..index]);
            // A command this build no longer has is a step that does nothing,
            // which is the rule a pattern that no longer compiles follows: a
            // macro is a sequence of things someone asked for, not a promise that
            // the menu never moves.
            if let Some(action) = Action::from_name(name) {
                self.run(action);
            }
            ran += 1;
            start = index + 1;
        }
        ran += self.play_steps(&steps[start..]);
        ran
    }

    /// Plays `steps` against the document in front, and answers how many ran.
    fn play_steps(&mut self, steps: &[Recorded]) -> usize {
        if steps.is_empty() {
            return 0;
        }
        let run = Macro::from_steps(steps.to_vec());
        let tab = &mut self.tabs[self.active];
        let ran = run.play(&mut tab.editor);
        tab.editor.ensure_caret_visible();
        ran
    }

    /// Saves the recording into the settings, and puts its row in the Macro menu.
    ///
    /// The steps are what is saved. Until this pass the row was a name with
    /// nothing behind it -- "Macro (5 steps)" went into the *Run* menu as a
    /// command line -- so choosing it tried to run a program called `Macro` and
    /// the recording was gone at the next start.
    /// The facts a command line can refer to, read from the document in front.
    ///
    /// The window's `run_context` in a cell grid, field for field: the same
    /// macros have to mean the same things in two front-ends, and `program`
    /// rather than `directory` decides the editor's own path for both.
    fn run_context(&mut self) -> nn_core::run::RunContext {
        let words = self.settings.words();
        let editor = self.editor();
        let caret = editor.caret();
        let line = editor.doc.char_to_line(caret);
        let column = caret - editor.doc.line_to_char(line);
        let program = std::env::current_exe().unwrap_or_default();
        nn_core::run::RunContext {
            path: editor.doc.path().map(Path::to_path_buf),
            line: line + 1,
            column: column + 1,
            word: editor.doc.word_at(caret, &words).unwrap_or_default(),
            line_text: editor.doc.line(line),
            selection: editor.selected_text(),
            directory: program
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
            program,
        }
    }

    /// The folder the Run field's browser opens on.
    ///
    /// The document's own, because the program a reader browses for is usually
    /// the compiler or the formatter beside the file being worked on; the folder
    /// the editor was started in when no document has a path, which is what the
    /// browser shows for `File > Open` in the same state.
    fn run_directory(&self) -> PathBuf {
        self.tabs[self.active]
            .editor
            .doc
            .path()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    }

    /// Runs `command` through the shell, and remembers it in the Run menu.
    ///
    /// Remembered before it runs, which is the window's order as well: a command
    /// that fails is exactly the one a reader wants to fix and try again, and a
    /// command that vanished on failure would have to be retyped to be fixed.
    ///
    /// The shell runs on a thread. `sh -c` with a compiler in it takes minutes,
    /// the terminal owns the screen, and a frame that waited would be a screen
    /// nobody can type in -- which is why the child's output is collected rather
    /// than left to the terminal it would otherwise write over.
    fn start_run(&mut self, command: &str) {
        if command.trim().is_empty() {
            return;
        }
        self.settings
            .runs
            .add(nn_core::run::RunCommand::new(command));
        self.settings.save();
        self.rebuild_menus();
        let context = self.run_context();
        let expanded = nn_core::run::expand(command, &context);
        // A command line that is nothing but an address is a place to look at
        // rather than a program to start, and there is no output to collect.
        if let Some(url) = nn_core::run::url_of(&expanded) {
            match nn_core::run::open_url(url) {
                Ok(_) => {
                    let said = format!("opening {url}");
                    self.say(&said, false);
                }
                Err(error) => {
                    let said = format!("open failed: {error}");
                    self.say(&said, true);
                }
            }
            return;
        }
        // The document's folder when it has one, which is what a command that
        // builds the file in front expects: the shell's own directory is
        // wherever the editor was started from.
        let directory = context
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        self.running
            .start(command, &expanded, directory.as_deref());
        let said = format!("running {command}");
        self.say(&said, false);
        // A macro this build does not know is left as written, and the shell is
        // handed a `$(CURRNET_LINE)` to complain about in its own words. Saying
        // which name it was, last, leaves the typo on the message row; `Tab` in
        // the field is where the right name is.
        if let Some(name) = nn_core::run::unknown(command).first() {
            let said = format!("no macro $({name}) -- Tab completes the names");
            self.say(&said, true);
        }
    }

    /// Collects what a finished command printed, and shows it.
    ///
    /// Polled rather than pushed, because the thread that finishes has nothing to
    /// interrupt: this loop already wakes five times a second for the clock.
    fn pump_loads(&mut self) {
        if self.loading.is_empty() {
            return;
        }
        let mut still = Vec::new();
        let mut arrived = Vec::new();
        for mut opening in std::mem::take(&mut self.loading) {
            // A tab closed while its file was still arriving takes the load with
            // it: nothing is left to show the rest, and a line counting bytes
            // for a document that is no longer open is a line about nothing.
            if !self.has_tab(opening.path()) {
                continue;
            }
            match opening.poll() {
                None => {
                    self.say(&loading_line(&opening), false);
                    still.push(opening);
                }
                Some(answer) => arrived.push((opening.path().to_path_buf(), answer)),
            }
        }
        self.loading = still;
        for (path, answer) in arrived {
            self.finish_load(&path, answer);
        }
    }

    /// Puts the whole document in the tab that was showing its first page.
    ///
    /// The tab is found by its path rather than by the index it had when the
    /// read started: a file that took four seconds to arrive is a file in front
    /// of which the reader has had time to open another one, and swapping the
    /// document under the wrong tab would replace somebody's work with the file
    /// they were waiting for.
    fn finish_load(&mut self, path: &Path, answer: std::io::Result<Document>) {
        let doc = match answer {
            Ok(doc) => doc,
            Err(error) => {
                self.say(&format!("cannot open {}: {error}", path.display()), true);
                return;
            }
        };
        let lines = doc.len_lines();
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.editor.doc.path() == Some(path))
        else {
            // The tab went while the read was running: nothing to fill, and
            // nothing to say.
            return;
        };
        {
            // A tab that has been written to -- a buffer recovered from the last
            // session, an edit made while the read was running -- is no longer a
            // page of the file: what it holds is worth more than what came back,
            // so it stays and the read is dropped.
            if self.tabs[index].editor.doc.is_dirty() {
                return;
            }
            self.tabs[index] = Tab::new(doc, &self.langs);
        }
        let name = path_name(path);
        let said = format!("{name}: {} lines", lines.saturating_sub(1).max(1));
        self.say(&said, false);
    }

    fn pump_runs(&mut self) {
        for (command, output) in self.running.finished() {
            self.show_run_output(&command, &output);
        }
    }

    /// Opens what `command` printed in a buffer of its own, and says how it
    /// ended.
    ///
    /// A buffer rather than a pane: the output of a build is text somebody
    /// scrolls and searches, and the two front-ends already have a place for
    /// text. It is read-only, so the console cannot be edited into a lie about
    /// what the command said.
    fn show_run_output(&mut self, command: &str, output: &nn_core::run::Output) {
        let mut doc = Document::from_text(&output.text);
        doc.set_read_only(true);
        self.tabs.push(Tab::new(doc, &self.langs));
        self.active = self.tabs.len() - 1;
        let ended = runlog::ending(output.code);
        let label: String = command.chars().take(40).collect();
        let said = format!("{label}: {ended}");
        self.say(&said, output.code != Some(0));
    }

    fn save_macro(&mut self) {
        if self.recorder.is_empty() {
            self.say("nothing recorded to save", true);
            return;
        }
        self.settings.macros.add(self.recorder.steps().to_vec());
        self.settings.save();
        self.rebuild_menus();
        let count = self.settings.macros.len();
        self.say(&format!("Macro {count} saved to the Macro menu"), false);
    }

    /// Asks which saved macro to delete, or says there is none to delete.
    ///
    /// Notepad++'s dialog lists the macros and offers both a shortcut and a
    /// delete. The chord half is the Shortcut Mapper's now -- the saved rows are
    /// on its list, which they were not before -- so this row is the other half.
    fn ask_macro_delete(&mut self) {
        if self.settings.macros.is_empty() {
            self.say("There is no saved macro to delete", true);
            return;
        }
        self.prompt.open(PromptKind::MacroDelete);
    }

    /// Asks which saved run command to delete, or says there is none.
    fn ask_run_delete(&mut self) {
        if self.settings.runs.is_empty() {
            self.say("There is no saved command to delete", true);
            return;
        }
        self.prompt.open(PromptKind::DeleteRunCommand);
    }

    /// Deletes the saved command `typed` names, counted from one.
    fn delete_run_command(&mut self, typed: &str) {
        let Some(number) = typed.parse::<usize>().ok().filter(|n| *n > 0) else {
            self.say("Type the number of a command", true);
            return;
        };
        if !self.settings.runs.remove(number - 1) {
            let said = format!("There is no command {number}");
            self.say(&said, true);
            return;
        }
        // A chord names its row by number, so it goes with the row and the ones
        // above move down, as they do for a macro.
        self.settings.keymap.remove_saved_run(number - 1);
        self.settings.save();
        self.rebuild_menus();
        let said = format!("Command {number} deleted");
        self.say(&said, false);
    }

    /// Deletes the macro `typed` names, counted from one as the menu counts.
    fn delete_macro(&mut self, typed: &str) {
        let Some(number) = typed.parse::<usize>().ok().filter(|n| *n > 0) else {
            self.say("Type the number of a macro", true);
            return;
        };
        if !self.settings.macros.remove(number - 1) {
            let said = format!("There is no macro {number}");
            self.say(&said, true);
            return;
        }
        // The rows are numbered commands, so the chord bound to the number goes
        // with it and the ones above move down: `Macro 2` is now what `Macro 3`
        // was, and a chord left on the old number would play a different macro.
        self.settings.keymap.remove_saved_macro(number - 1);
        self.settings.save();
        self.rebuild_menus();
        let said = format!("Macro {number} deleted");
        self.say(&said, false);
    }

    /// Plays the `index`th saved macro.
    fn play_saved_macro(&mut self, index: usize) {
        let Some(steps) = self.settings.macros.get(index).map(<[Recorded]>::to_vec) else {
            self.say("that macro is no longer saved", true);
            return;
        };
        let saved = Macro::from_steps(steps);
        let index = self.active;
        let before = self.tabs[index].editor.caret_line();
        let played = self.play_recording(&saved);
        let from = match self.tabs.get_mut(index) {
            Some(tab) => {
                tab.editor.ensure_caret_visible();
                before.min(tab.editor.caret_line())
            }
            None => before,
        };
        self.refresh_from(from);
        self.say(&format!("Macro {} played, {played} steps", index + 1), false);
    }

    /// Plays the macro `which` names, `repeat` times or until it stops.
    ///
    /// The count is clamped rather than refused, and to `nn_core`'s cap rather
    /// than a number of this shell's: the window makes the same promise about the
    /// same recording. "Until it stops" is one iteration that changes neither the
    /// document's length nor the caret -- a macro that moves down a line stops at
    /// the last line, which is the reference's own example -- and the cap is what
    /// ends a macro that never settles, since a loop with no end is a frozen
    /// editor.
    fn run_macro_multiple(&mut self, which: Which, typed: &str) {
        let Some(repeat) = Repeat::parse(typed) else {
            self.say("play macro times: type a number or `all`", true);
            return;
        };
        let macro_ = match which {
            Which::Recording => {
                if self.recorder.is_empty() {
                    self.say("no macro recorded", true);
                    return;
                }
                self.recorder.clone()
            }
            Which::Saved(index) => {
                let Some(steps) = self.settings.macros.get(index).map(<[Recorded]>::to_vec) else {
                    self.say("that macro is no longer saved", true);
                    return;
                };
                Macro::from_steps(steps)
            }
        };
        let limit = repeat.limit();
        let mut played = 0;
        for _ in 0..limit {
            let before = {
                let editor = &self.tabs[self.active].editor;
                (editor.doc.len_chars(), editor.caret())
            };
            let index = self.active;
            let kept = self.tabs[index].editor.caret_line();
            self.play_recording(&macro_);
            let from = match self.tabs.get_mut(index) {
                Some(tab) => {
                    tab.editor.ensure_caret_visible();
                    kept.min(tab.editor.caret_line())
                }
                None => kept,
            };
            self.refresh_from(from);
            played += 1;
            if repeat == Repeat::UntilItStops {
                let editor = &self.tabs[self.active].editor;
                if (editor.doc.len_chars(), editor.caret()) == before {
                    break;
                }
            }
        }
        let name = match which {
            Which::Recording => "macro".to_string(),
            Which::Saved(index) => format!("Macro {}", index + 1),
        };
        let said = match repeat {
            Repeat::Times(_) => format!("{name} played {played} time(s)"),
            Repeat::UntilItStops if played >= limit => {
                format!("{name} played {played} time(s), until the cap")
            }
            Repeat::UntilItStops => format!("{name} played {played} time(s), until it stopped"),
        };
        self.say(&said, false);
    }

    /// Records the macro the first prompt named and asks the second question.
    fn choose_macro(&mut self, typed: &str) {
        let Some(which) = Which::parse(typed, self.settings.macros.len()) else {
            self.say("play which macro: 0 for the recording, or a saved number", true);
            return;
        };
        // Nothing to play is said now rather than after the second question: an
        // answer that would play nothing is worth refusing before the user types
        // another one.
        if which == Which::Recording && self.recorder.is_empty() {
            self.say("no macro recorded", true);
            return;
        }
        self.pending_macro = Some(which);
        self.prompt.open(PromptKind::MacroRepeat);
    }

    /// Shows the folder the document is in as a tree, or takes the dock down.
    ///
    /// The window's command and the window's starting folder: the one the
    /// document in front lives in, and this shell's working directory for a
    /// buffer that has no file yet.
    /// A dock tree from `roots`, following links when the row says so.
    ///
    /// The window's helper, one for one: the folder panel and the ten project
    /// panels are the same scan and answer the same preference.
    fn panel_tree(&self, roots: &[PathBuf]) -> Tree {
        Tree::scan(roots).with_follow_symlinks(self.settings.follow_symlinks)
    }

    fn toggle_workspace(&mut self) {
        // The dock holds one tree: showing the folder is what puts a project
        // panel away, so the slot is forgotten here rather than left to say a
        // project is up when the folder is.
        self.project_slot = None;
        if self.workspace.is_open() {
            self.workspace.close();
            return;
        }
        let root = self.workspace_root();
        let tree = self.panel_tree(&[root]);
        self.workspace.show(tree, "Folder as Workspace");
    }

    /// Shows project panel `index`, or puts it away when it is the one up.
    fn toggle_project_panel(&mut self, index: usize) {
        if self.workspace.is_open() && self.project_slot == Some(index) {
            self.workspace.close();
            self.project_slot = None;
            return;
        }
        self.open_project_panel(index);
    }

    /// Opens project panel `index`, creating the slot if it is empty.
    ///
    /// The window's rule: a slot nobody has used is named after its number, and
    /// a project with no roots gets the folder the document in front is in. An
    /// empty tree would be a dead end the reader has to escape from a menu row
    /// they have not found, and a tree showing where they already are is a
    /// starting point.
    fn open_project_panel(&mut self, index: usize) {
        while self.projects.projects.len() <= index {
            let next = self.projects.projects.len() + 1;
            if self.projects.add(format!("Project {next}")).is_none() {
                break;
            }
        }
        let root = self.workspace_root();
        let mut created = false;
        if let Some(project) = self.projects.projects.get_mut(index) {
            if project.is_empty() {
                project.add_root(root);
                created = true;
            }
        }
        if created {
            nn_core::project::save(&self.projects);
        }
        if !self.projects.set_active(index) {
            return;
        }
        let roots = self.projects.active_roots().to_vec();
        let name = self
            .projects
            .active_project()
            .map(|project| project.name.clone())
            .unwrap_or_else(|| format!("Project {}", index + 1));
        let tree = self.panel_tree(&roots);
        self.workspace.show(tree, name);
        self.project_slot = Some(index);
    }

    /// Adds the folder the document in front is in to the active project.
    ///
    /// The window's row, including what it does when there is no project yet: a
    /// first one is made rather than the command refusing on a fresh machine.
    fn add_project_root(&mut self) {
        let root = self.workspace_root();
        if self.projects.projects.is_empty() {
            self.projects.add("Project 1");
        }
        let index = self.projects.active();
        let added = match self.projects.projects.get_mut(index) {
            Some(project) => project.add_root(root),
            None => false,
        };
        if !added {
            self.say("Already in the project", true);
            return;
        }
        nn_core::project::save(&self.projects);
        self.open_project_panel(index);
    }

    /// Re-reads the filesystem behind the tree, whether it holds a folder or a
    /// project: a file added by another program is one the reader expects to see
    /// without closing the dock and opening it again.
    fn refresh_workspace(&mut self) {
        if !self.workspace.is_open() {
            self.say("no folder tree to refresh", true);
            return;
        }
        self.workspace.tree_mut().rescan();
        self.say("folder tree refreshed", false);
    }

    /// The folder a workspace command starts from.
    fn workspace_root(&self) -> PathBuf {
        self.tab()
            .editor
            .doc
            .path()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Shows a typed folder as the workspace tree.
    ///
    /// A path that is not a folder is refused in the bar rather than shown as an
    /// empty tree, which is what the window says and what keeps an empty panel
    /// from looking like an empty folder.
    fn adopt_workspace(&mut self, typed: &str) {
        if typed.is_empty() {
            self.say("folder: type a path", true);
            return;
        }
        let path = absolute(Path::new(typed));
        if !path.is_dir() {
            let message = format!("{} is not a folder", path.display());
            self.say(&message, true);
            return;
        }
        let tree = self.panel_tree(std::slice::from_ref(&path));
        self.workspace.show(tree, "Folder as Workspace");
        self.project_slot = None;
        self.say(&format!("workspace: {}", path.display()), false);
    }

    /// Opens the row the tree's cursor is standing on.
    ///
    /// A folder opens or closes where it stands and the tree stays up, because
    /// the reader is still walking it. A file is opened and the dock goes: on a
    /// terminal the tree holds the arrows while it is up, so arriving somewhere
    /// has to hand them back. The window keeps its panel because a click on the
    /// text is a way to hand them back that a terminal does not have.
    fn choose_workspace_row(&mut self, index: usize) {
        let Some(path) = self.workspace.path_at(index) else {
            return;
        };
        if self.workspace.is_dir_at(index) {
            self.workspace.tree_mut().toggle(&path);
            return;
        }
        self.workspace.close();
        self.open_path(&path.display().to_string());
    }

    /// Shows what the document in front declares, or puts the list away.
    ///
    /// The window's command, and the window's rule for a document the scan finds
    /// nothing in: no symbols means no list. The shell says so in the bar,
    /// because a terminal has no column to be visibly absent.
    ///
    /// Opening it puts the results list away, and a search does the same to it
    /// in turn: the two share the rows over the status bar, and a frame that
    /// showed both would leave the document a few rows of its own.
    fn toggle_function_list(&mut self) {
        if self.symbols.is_open() {
            self.symbols.close();
            return;
        }
        let tab = self.tab();
        let symbols = nn_shared::symbols::scan_with(
            &self.function_lists,
            &self.langs,
            tab.language,
            &tab.editor.doc.text(),
        );
        self.symbols.set_symbols(symbols);
        if !self.symbols.is_open() {
            self.say("no symbols in this document", true);
            return;
        }
        self.results.close();
        self.docs.close();
    }

    /// Shows the open documents, or puts the list away.
    ///
    /// The window's command, answered with a list of the strip's names: the
    /// window shows it at the caret as a menu, and a terminal has no pointer, so
    /// the same rows are a list you walk and `Enter` switches to.
    ///
    /// The order is the window's: the documents as they were last in front, so
    /// the first row is the one the reader is in and the second is the one they
    /// came from. A row carries the tab it stands for, because that order is not
    /// the strip's, and the cursor starts on the active document wherever the
    /// order put it.
    ///
    /// Opening it puts the other two lists away, and they do the same to it in
    /// turn: all three share the rows over the status bar, and a frame that
    /// showed two of them would leave the document a few rows of its own.
    fn document_list(&mut self) {
        if self.docs.is_open() {
            self.docs.close();
            return;
        }
        self.docs
            .set_view(self.settings.doc_list_columns.clone(), self.settings.doc_list_sort);
        let rows = self.document_rows();
        self.docs.refresh(rows);
        self.docs.open();
        if !self.docs.is_open() {
            return;
        }
        self.symbols.close();
        self.results.close();
    }

    /// The strip as the Document List panel reads it: one row per document, in
    /// the strip's own order, with the facts the columns show.
    fn document_rows(&self) -> Vec<nn_shared::doclist::Row> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let doc = &tab.editor.doc;
                nn_shared::doclist::Row {
                    title: strip_name(doc),
                    path: doc.path().map(Path::to_path_buf),
                    language: tab.language.name(&self.langs),
                    lines: doc.len_lines(),
                    modified: doc
                        .path()
                        .and_then(nn_shared::windoworder::modified_seconds),
                    tab: index,
                    active: index == self.active,
                }
            })
            .collect()
    }

    /// Runs a fold command on the document in front, and keeps the caret out of
    /// a block that just closed over it.
    ///
    /// The caret's line is the one thing folding may not take away: a block that
    /// closes around it would move the reader somewhere they did not go, so the
    /// header above it opens again. The window does the same, for the same
    /// reason.
    fn fold_with(&mut self, change: impl FnOnce(&mut Document)) {
        let line = self.editor().caret_line();
        let tab = &mut self.tabs[self.active];
        // A folding command is a question about the whole file, so the file is
        // coloured and its levels written before it is asked: they are written a
        // page at a time as the reader scrolls, and a Fold All over half a file
        // would fold the half that had been visited.
        tab.style_all();
        change(&mut tab.editor.doc);
        tab.editor.doc.reveal_line(line);
    }

    /// Colours the lines a pane is about to show, and a margin below them.
    ///
    /// Pages rather than files, because that is the difference between a still
    /// frame and a frame: the whole document cost 906 ms on 19.6 MB and 3.6 s on
    /// 75 MB, and no reader has ever looked at more than a screenful of it at a
    /// time. The margin is what makes a scroll of one line cost one line rather
    /// than a page.
    /// Rebuilds the smart highlight from the caret.
    ///
    /// The rule is `nn_shared::smart`'s, so both front-ends tint the same words
    /// under the same two preferences rows. What is left here is the cache: the
    /// scan is one pass over the document, and the frame after a caret move
    /// inside the same word must not pay for it again.
    /// The characters the pane's screen shows, with a screen either side.
    ///
    /// `behind` asks about the other half of a split, whose scroll is its own.
    /// The row count is the last frame's, which is the only answer there is
    /// before the first one has been drawn: forty rows is a terminal's own
    /// height, and a taller one only ever widens the margin.
    fn smart_window(&mut self, behind: bool) -> std::ops::Range<usize> {
        let rows = self.view_rows.max(40);
        let (scroll, doc) = match behind {
            true => match self.other.as_mut() {
                Some(pane) => (pane.tab().scroll_line, &mut pane.tab_mut().editor.doc),
                None => return 0..0,
            },
            false => (self.tab().scroll_line, &mut self.tabs[self.active].editor.doc),
        };
        nn_shared::smart::window(doc, scroll, rows)
    }

    fn refresh_smart(&mut self) {
        let (find_case, find_word, _, _) = self.find.remembered();
        let rules = (find_case, find_word);
        // The window is the screen, not the file: the tint is asked for about the
        // rows that are drawn, and a pass over the whole document on every
        // keystroke that changed the word was 9.9 ms of a ten millisecond
        // keystroke on fifteen megabytes.
        let window = self.smart_window(false);
        let key = nn_shared::smart::key_in(&self.settings, rules, &self.tab().editor, window);
        if (self.active, key.clone()) != self.smart_key {
            let ranges = nn_shared::smart::occurrences(&self.tab().editor, &key);
            self.smart = ranges;
            self.smart_key = (self.active, key);
        }
        // The pane beside this one lights its own tab's word: a split is two
        // documents, and the word the reader is standing in is not the word the
        // other half shows.
        if self.other.is_none() {
            return;
        }
        let window = self.smart_window(true);
        let Some(other) = &self.other else {
            return;
        };
        let key = nn_shared::smart::key_in(&self.settings, rules, &other.tab().editor, window);
        if (other.active, key.clone()) != self.other_smart_key {
            let ranges = nn_shared::smart::occurrences(&other.tab().editor, &key);
            self.other_smart = ranges;
            self.other_smart_key = (other.active, key);
        }
    }

    /// Colours what the pane in front -- or the one behind -- owes a plugin.
    ///
    /// Split out because the two panes are `self.tabs` and `self.other`, and
    /// `self.plugins` is a third field: the borrows have to be taken apart here
    /// rather than inside the frame.
    fn colour_plugin_page(&mut self, behind: bool) {
        let plugins = &mut self.plugins;
        match self.other.as_mut() {
            Some(pane) if behind => {
                let index = pane.active;
                pane.tabs[index].colour_plugin(plugins);
            }
            _ if !behind => {
                let index = self.active;
                self.tabs[index].colour_plugin(plugins);
            }
            _ => {}
        }
    }

    fn style_page(&mut self, top: usize, rows: usize, behind: bool) {
        const MARGIN: usize = 40;
        // The plugin half of the page, for a document wearing a plugin's
        // language: a tab cannot colour itself with a lexer that borrows the
        // host, so this is where the two meet.
        self.colour_plugin_page(behind);
        if rows == 0 {
            return;
        }
        let end = top.saturating_add(rows).saturating_add(MARGIN);
        let tab = if behind {
            match self.other.as_mut() {
                Some(pane) => pane.tab_mut(),
                None => return,
            }
        } else {
            &mut self.tabs[self.active]
        };
        let (styled_from, styled_to) = (tab.styled_from, tab.styled_to);
        let inside = top >= styled_from && top <= styled_to;
        if inside && end <= styled_to {
            return;
        }
        // A page that moved down one line is written from the end of what is
        // there, not from its own top: otherwise every line of a scroll would
        // re-lex the screenful under it.
        let from = if inside { styled_to } else { top };
        tab.style_lines(from, end);
        if inside && styled_from < top {
            // The range grew downwards rather than moving, so what was written
            // above it is still written.
            tab.styled_from = styled_from;
        }
    }

    /// Shows the About box.
    ///
    /// The lines are `nn-shared`'s -- the version, the copyright, the licence and
    /// the warranty notice the licence asks an interactive program to display --
    /// because the window shows the same ones, and two About boxes that disagreed
    /// about the version would be the same program telling two stories.
    fn about(&mut self) {
        // The manual's Easter egg: a selection naming one of the quotes types it
        // in a new tab instead of opening the box. `noEasterEggs.xml` turns this
        // half off, and the switches on the command line stay on either way.
        if let Some(request) = self.selected_quote() {
            self.type_quote(&request);
            return;
        }
        self.about.show();
    }

    /// Runs the update check and puts the answer up.
    ///
    /// A press is always a fresh question: an answer that said "up to date"
    /// yesterday says nothing about today, and a failure is worth retrying by
    /// hand. A check already in flight answers the same question, so it is not
    /// started twice.
    fn start_update_check(&mut self) {
        self.update_box = true;
        if !self.updates.busy() {
            self.updates.start_check();
        }
        self.show_update_box();
    }

    /// Reads whatever the update thread has said since the last frame.
    ///
    /// Told on the status line as well as in the box, because the box is a thing
    /// the user can dismiss: a download that finishes after its dialog was
    /// closed must not finish silently.
    fn pump_updates(&mut self) {
        if !self.updates.pump() {
            return;
        }
        if let Some(line) = self.updates.status() {
            self.say(&line, false);
        }
        if !self.update_box && self.updates.question().is_some() && !self.updates.offered() {
            self.update_box = true;
            self.updates.mark_offered();
        }
        if self.update_box {
            self.show_update_box();
        }
    }

    /// Whether the updater may put its question up now.
    ///
    /// One confirm box serves every asker, and each asker keeps its own flag for
    /// the answer. A box taken from under one of them leaves that flag set, so
    /// the answer to the next Enter goes to whichever question is still waiting
    /// rather than to the one on screen -- a forced updater question answered by
    /// the keystroke meant for a tree-wide replace. The updater is the only asker
    /// that can arrive while another question is up, so it is the one that
    /// checks.
    fn update_box_may_ask(&self) -> bool {
        !self.pending_update && !self.confirm.is_open()
    }

    /// Puts the updater's box up, whichever of the two dialogs it is.
    ///
    /// A newer version is a question -- Install, or Later -- and everything else
    /// is a sheet with one Close key: what is being checked, what is
    /// downloading, what failed, what is installed.
    ///
    /// Only one of the two is up at a time, for the reason the window's own has:
    /// both are centred boxes, and the sheet that said a check was running would
    /// otherwise stay under the question that replaced it, its title through the
    /// sentence and its Close key through Install.
    fn show_update_box(&mut self) {
        if let Some((question, answers)) = self.updates.question() {
            // Asked once: a pump per event would re-ask it and put the keyboard
            // back on the first answer at the moment Enter is pressed.
            if !self.pending_update {
                // Never over a box that is already up. A confirm carries one
                // answer routing and one `pending_*` flag per asker, so a box
                // replaced under its owner leaves that flag set, and the next
                // Enter -- meant for a "save changes?" prompt -- answers the
                // question that is no longer on screen. The question waits: the
                // pump comes back.
                if !self.update_box_may_ask() {
                    return;
                }
                self.about.close();
                self.confirm.ask(&question, &answers);
                self.pending_update = true;
            }
            return;
        }
        // The question is answered or gone, so the box holding it goes too.
        if self.pending_update {
            self.pending_update = false;
            self.confirm.close();
        }
        let lines = self.updates.body();
        self.about.show_sheet("Check for Updates", lines);
    }

    /// Puts the document at `index` in front, and says which one it is.
    ///
    /// An index past the end is not an error: the list is a snapshot, and a tab
    /// can be closed between the list being built and a row being chosen. The
    /// sentence is the strip's own name for the tab, which is what the reader
    /// just picked from.
    fn focus_document(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.active = index;
        let name = strip_name(&self.editor().doc);
        let count = self.tabs.len();
        let message = format!("{name} ({}/{count})", self.active + 1);
        self.say(&message, false);
    }

    /// Puts the caret on the line a symbol is declared on, and closes the list.
    ///
    /// The line's first column, which is where the window puts it when a row of
    /// its own column is clicked. The bar says which row of how many, the way it
    /// does for a hit: a list that vanishes on a keypress leaves nothing to say
    /// where the reader landed.
    fn goto_symbol(&mut self, index: usize) {
        let Some((line, name)) = self.symbols.symbol(index).map(|symbol| {
            (symbol.line, symbol.name.clone())
        }) else {
            return;
        };
        let position = self.symbols.position();
        let count = self.symbols.symbols().len();
        self.editor().goto_position(line, 0);
        self.symbols.close();
        let message = format!("{name}:{} ({position}/{count})", line + 1);
        self.say(&message, false);
    }

    /// Writes the document to `typed` and adopts that path.
    ///
    /// The language follows the extension, as it does when a file is opened: a
    /// buffer saved as `x.rs` should colour itself as Rust from the next line on,
    /// not keep the lexer of the name it used to have.
    ///
    /// A name typed without a suffix gains the document's own when the Append
    /// Extension row is on, which is the manual's Save As checkbox: the type
    /// being saved is the language the buffer is highlighted as, so its first
    /// extension is the one appended. Nothing here knows it is a terminal, so the
    /// window does the same thing with the same name.
    fn save_as(&mut self, typed: &str) {
        if typed.is_empty() {
            self.say("save as: type a path", true);
            return;
        }
        let typed = if self.settings.append_extension {
            let extension = self
                .tab()
                .language
                .first_extension(&self.langs);
            with_extension(typed, extension.as_deref())
        } else {
            typed.to_string()
        };
        let path = absolute(Path::new(&typed));
        let mut written = false;
        match self.editor().doc.save_as(&path) {
            Ok(()) => {
                // The name decides the language again, which is the window's rule:
                // saving a scratch buffer as `notes.py` highlights it as Python
                // without anyone asking.
                let langs = self.langs.clone();
                let tab = self.tab_mut();
                let language = Language::for_document(&langs, &tab.editor.doc);
                tab.set_language(&langs, language);
                self.refresh_all();
                self.record_recent(&path);
                self.say(&format!("saved {}", path.display()), false);
                written = true;
            }
            Err(error) => self.say(&format!("save failed: {error}"), true),
        }
        // A close that answered "Save" on an untitled buffer is waiting for this
        // path. The document is on disk now, so the tab can go -- but only if the
        // write happened, because a failed Save As has to leave the text where it
        // can still be rescued.
        if self.close_after_save {
            self.close_after_save = false;
            if written {
                self.close_document_now();
            }
        }
    }

    /// Puts `doc` in front, dropping everything that described the one before it.
    ///
    /// Scroll, the remembered row and the quit warning all belong to the document
    /// that was open, so a new one starts at its first line with nothing armed.
    fn load(&mut self, doc: Document) {
        let tab = Tab::new(doc, &self.langs);
        self.load_tab(tab);
    }

    /// Puts an already built tab in the slot the document in front holds.
    ///
    /// Split out of [`App::load`] because a blank page is built as a tab, with the
    /// preferences baked in, rather than as a document that then needs a lexer
    /// swapped underneath it.
    fn load_tab(&mut self, tab: Tab) {
        self.tabs[self.active] = tab;
        self.quit_armed = false;
    }

    /// Quits, or warns once that there is unsaved work.
    fn ask_to_quit(&mut self) {
        if self.editor().doc.is_dirty() && !self.quit_armed {
            self.quit_armed = true;
            self.say("unsaved changes: Ctrl+Q again discards them", true);
            return;
        }
        self.quit = true;
    }

    /// Runs an edit that can have changed any line, and re-lexes what it did.
    ///
    /// The closure answers whether it changed anything, which is what the engine
    /// returns: an edit that was a no-op -- indent on a line that is already
    /// indented to the stop -- costs no undo step and no refresh.
    fn edit(&mut self, edit: impl FnOnce(&mut Editor) -> bool) {
        if edit(self.editor()) {
            self.refresh_all();
        }
    }

    /// Runs one of the text commands the engine owns over the selected lines.
    ///
    /// The options are the ones the window passes: the tab width from the
    /// settings, a fresh seed for the two shuffling commands, and the sort's own
    /// direction. The comment marker stays the default `//` here as it does
    /// there -- a per-language marker is a pass of its own, and the two
    /// front-ends should answer the same command the same way in the meantime.
    fn text_command(&mut self, action: Action) {
        let name = action.name();
        let options = nn_core::ops::Options {
            width: usize::from(self.settings.tab_width),
            seed: nn_core::now_secs() as u64,
            sort: match action {
                Action::SortLines(sort) => sort.options(),
                _ => Default::default(),
            },
            ..Default::default()
        };
        self.edit(|editor| {
            // The caret stays on its line: the command is about the text, and a
            // caret parked at the end of the block would make the second press
            // of the same chord reach the next line the terminal was handed. A
            // column block is the core's to read, which is what makes its sort
            // reorder the fragments rather than the lines.
            editor.text_command(name, &options)
        });
    }

    /// Sets or clears the read-only flag on the documents `scope` covers.
    ///
    /// The document refuses the edits itself -- `nn_core` has held that guard
    /// since before either front-end asked for it -- so this only decides how far
    /// a command reaches, which is the one part a shell decides on its own.
    fn apply_read_only(&mut self, scope: ReadScope, read_only: bool) {
        match scope {
            ReadScope::Current => self.editor().doc.set_read_only(read_only),
            ReadScope::All => {
                for tab in &mut self.tabs {
                    tab.editor.doc.set_read_only(read_only);
                }
            }
        }
    }

    /// Jumps to the next or the previous bookmark, or says there is none.
    ///
    /// The window's words for the same refusal, on the bar rather than on
    /// stderr: a terminal has a line for what it could not do, and a key that
    /// does nothing at all is a key a reader presses twice.
    fn step_bookmark(&mut self, forward: bool) {
        if !self.tab_mut().editor.goto_bookmark(forward) {
            self.say("no bookmarks", true);
        }
    }

    /// Says, once, what the language file held that no language could be made of.
    ///
    /// The greyed rows in the Language menu carry the same sentences, and this is
    /// for the reader who never opens that menu: a language that did not load is
    /// not a thing to find out about weeks later. The bar is one line, so only
    /// the first is said, with a count of the rest.
    fn report_language_problems(&mut self) {
        let Some(first) = self.langs.problems().first().cloned() else {
            return;
        };
        let more = self.langs.problems().len().saturating_sub(1);
        let text = if more == 0 {
            format!("Language: {first}")
        } else {
            format!("Language: {first} (and {more} more)")
        };
        self.say(&text, true);
    }

    fn say(&mut self, text: &str, alert: bool) {
        self.message = Some(Message {
            text: text.to_string(),
            alert,
        });
    }

    /// Hands `text` to the terminal's clipboard and remembers it.
    ///
    /// One place rather than five: an entry that reached the terminal but not the
    /// history would be a copy the list cannot give back, and five assignments are
    /// five chances for the next row to forget the second half.
    fn copy(&mut self, text: String) {
        self.history.remember(&text);
        self.clipboard = Some(text);
    }

    /// Hands `bytes` to the terminal's clipboard, and not to the history.
    ///
    /// The list is text a reader pastes back into a document, and a binary
    /// copy is the file's own bytes: a row that pasted the decoded text back
    /// would be a copy the list could not return, which is the opposite of
    /// what it is for.
    fn copy_bytes(&mut self, bytes: Vec<u8>) {
        self.clipboard_bytes = Some(bytes);
    }

    /// Hands `url` to the desktop, and says what came back.
    ///
    /// The window's answer to a Help row is the browser window itself, which is
    /// why it writes nothing; a terminal's browser opens on another screen, so the
    /// line under the text names the address. A browser that would not start is
    /// the one failure that has to be said, or the row would look like a keystroke
    /// that did nothing.
    fn open_page(&mut self, url: &str) {
        match nn_shared::desktop::open_url(url) {
            Ok(()) => {
                let said = nn_shared::host::opened_page(url);
                self.say(&said, false);
            }
            Err(error) => {
                let said = nn_shared::host::cannot_open_browser(&error);
                self.say(&said, true);
            }
        }
    }

    /// Re-lexes from `line` down, which is all an edit can have changed.
    fn refresh_from(&mut self, line: usize) {
        // Through one binding: the highlighter writes spans into the document it
        // reads, so the two halves of a tab have to be borrowed together.
        let tab = &mut self.tabs[self.active];
        tab.highlighter.highlight_from(&mut tab.editor.doc, line);
        // Folding reads the styles the highlighter just wrote, and a large file
        // is left unfolded for the reason it is left unhighlighted.
        if !tab.editor.is_large() {
            tab.folder.apply_from(&mut tab.editor.doc, line);
        }
    }

    /// Opens the list by itself, when the Auto-Completion page says the moment
    /// has come.
    ///
    /// The decision is `nn_shared::completion::AutoOptions::opens`, which is the
    /// same one the window asks, so the two shells open their lists on the same
    /// letter. What is here is the three facts the rule needs and the answers the
    /// page's other two boxes ask for.
    fn auto_complete(&mut self) {
        let options = self.settings.auto_complete();
        if !options.enabled {
            return;
        }
        // The same refusal the chord gets, without the sentence: this runs on a
        // keystroke, and a message per letter is not a message.
        if self.editor().is_large()
            && !self.settings.allows_in_large(LargeFeature::Complete)
        {
            return;
        }
        let words = self.settings.words();
        let caret = self.editor().caret();
        // Off the document rather than out of a copy of it: this runs on every
        // keystroke, and the copy was 6.4 ms of a 15 MB file's letter.
        let doc = &self.tabs[self.active].editor.doc;
        let Some((_, prefix)) = prefix_at(doc, caret, &words) else {
            return;
        };
        let ends_word = ends_word_at(doc, caret, &words);
        if !options.opens(&prefix, ends_word) {
            return;
        }
        // What the list holds when it opens by itself: the popup's own row, the
        // same three values the window honours.
        match self.settings.auto_complete_status {
            nn_shared::settings::AutoStatus::Word => {
                self.open_completion(CompletionMode::Word);
            }
            nn_shared::settings::AutoStatus::Function => {
                self.open_completion(CompletionMode::Function);
            }
            // A declaration on the line is worth more than a word repeated from
            // it, so the functions come first and the words fill what is left.
            nn_shared::settings::AutoStatus::Both => {
                self.open_completion(CompletionMode::Function);
                if self.complete.len() < MAX_CANDIDATES {
                    self.append_word_completion();
                }
            }
        }
        if options.single && self.complete.len() == 1 {
            self.accept_completion();
        }
    }

    /// Adds the document's words behind the rows already on offer, for the
    /// `Both` setting of the Auto-Completion status.
    ///
    /// Appended rather than rebuilt: the functions were built against the same
    /// prefix, and a second `open_completion` would replace them. A word a
    /// declaration already spells is skipped, so the same name does not appear
    /// twice in one list.
    fn append_word_completion(&mut self) {
        let caret = self.editor().caret();
        let words = self.settings.words();
        let doc = &self.tabs[self.active].editor.doc;
        let extra = if self.settings.vocabulary {
            vocabulary_items_of(doc, caret, &words, &self.vocabulary, MAX_CANDIDATES)
        } else {
            word_items_of(doc, caret, &words, MAX_CANDIDATES)
        };
        let mut items = self.complete.items().to_vec();
        for item in extra {
            if items.len() >= MAX_CANDIDATES {
                break;
            }
            let lower = item.label.to_lowercase();
            if items.iter().any(|have| {
                have.label.to_lowercase() == lower
                    || have.label.to_lowercase().starts_with(&format!("{lower}("))
            }) {
                continue;
            }
            items.push(item);
        }
        let mode = self.complete.mode();
        self.complete.show(mode, items);
    }

    /// The names the API file for the document in front carries.
    ///
    /// Only a built-in language has a key the folder is indexed by: a
    /// user-defined language brings its words in its own document, and Plain
    /// Text has none by definition.
    fn api_names(&self) -> Vec<&str> {
        match self.tab().language {
            Language::Spec(index) => match nn_core::LANGS.get(index) {
                Some(spec) => self.apis.words(spec),
                None => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// Fills the completion list for `mode`, and keeps it closed when there is
    /// nothing to offer.
    ///
    /// Every mode but path completion copies the document, which a large file
    /// cannot afford per keystroke, so the chord says so rather than doing
    /// nothing. The words, the cap and the rows themselves come from
    /// `nn-shared`, which is where the window's list comes from too; the anchor
    /// is the frame's business, and it is worked out where the frame is drawn.
    fn open_completion(&mut self, mode: CompletionMode) {
        // Every mode but path completion copies the document, which a large file
        // cannot afford per keystroke; a directory listing is not the document.
        // The Performance page can say otherwise, and then the file pays for the
        // completion because the reader asked it to.
        if mode != CompletionMode::Path
            && self.editor().is_large()
            && !self.settings.allows_in_large(LargeFeature::Complete)
        {
            self.complete.close();
            self.say("Completion is off for large files", true);
            return;
        }
        let caret = self.editor().caret();
        let words = self.settings.words();
        let items = match mode {
            // Off the document's own chunks: this mode opens on every keystroke,
            // and it does not build a copy of the text to answer with.
            CompletionMode::Word => {
                // The learned words ride beside the document's own when the
                // preference row is on, which is the shape Notepad++ gives a
                // word list that survives a restart.
                let doc = &self.tabs[self.active].editor.doc;
                if self.settings.vocabulary {
                    vocabulary_items_of(doc, caret, &words, &self.vocabulary, MAX_CANDIDATES)
                } else {
                    word_items_of(doc, caret, &words, MAX_CANDIDATES)
                }
            }
            CompletionMode::Document => {
                // Every open document, large ones skipped and the pool capped:
                // document completion is a convenience, and copying a hundred
                // megabytes of text per keystroke would make it a liability.
                const MAX_POOL_BYTES: usize = 4 * 1024 * 1024;
                let mut texts: Vec<String> = Vec::new();
                let mut total = 0usize;
                for tab in &self.tabs {
                    if tab.editor.is_large() {
                        continue;
                    }
                    let text = tab.editor.doc.text();
                    total += text.len();
                    texts.push(text);
                    if total >= MAX_POOL_BYTES {
                        break;
                    }
                }
                let pool: Vec<&str> = texts.iter().map(String::as_str).collect();
                let text = self.editor().doc.text();
                pooled_items(&text, caret, &words, &pool, MAX_CANDIDATES)
            }
            CompletionMode::Function => {
                let text = self.editor().doc.text();
                // The language's own file rides beside the document's
                // declarations when the preference row is on, which is the
                // window's rule and the reason the names are collected before
                // the list is built.
                let names = if self.settings.api_file {
                    self.api_names()
                } else {
                    Vec::new()
                };
                function_items_with_api(&text, caret, &words, &names, MAX_CANDIDATES)
            }
            // The file's names alone, which is the row Notepad++ gives them: a
            // declaration in front of the reader is what Function Completion is
            // for, and this is the language's own vocabulary.
            CompletionMode::Api => {
                let text = self.editor().doc.text();
                let names = self.api_names();
                api_items(&text, caret, &words, &names, MAX_CANDIDATES)
            }
            CompletionMode::Path => {
                let text = self.editor().doc.text();
                let base = self
                    .tab()
                    .editor
                    .doc
                    .path()
                    .and_then(|path| path.parent())
                    .map(std::path::Path::to_path_buf);
                path_items(&text, caret, base.as_deref(), MAX_CANDIDATES)
            }
        };
        if items.is_empty() {
            self.complete.close();
            return;
        }
        self.complete.show(mode, items);
    }

    /// Replaces the word before the caret with the row under the cursor.
    ///
    /// The insertion is not the label: a function row shows its signature but
    /// inserts `name()`, and the caret then steps back between the parentheses.
    /// The prefix is replaced through the editor, so undo, the highlight and the
    /// caret all see one edit.
    fn accept_completion(&mut self) {
        let Some(item) = self.complete.selected().cloned() else {
            self.complete.close();
            return;
        };
        let caret = self.editor().caret();
        // A path fragment can hold dots and dashes and a slash, so it is read by
        // the path rule; the three word modes extend the word before the caret,
        // read off the document itself.
        let range = match self.complete.mode() {
            CompletionMode::Path => {
                let text = self.editor().doc.text();
                let doc = &self.tabs[self.active].editor.doc;
                path_prefix(&text, caret)
                    .map(|range| doc.byte_to_char(range.start)..doc.byte_to_char(range.end))
            }
            _ => prefix_at(&self.tabs[self.active].editor.doc, caret, &self.settings.words())
                .map(|(range, _)| range),
        };
        let Some(range) = range else {
            self.complete.close();
            return;
        };
        let (start, end) = (range.start, range.end);
        let line = self.tabs[self.active].editor.caret_line();
        self.complete.close();
        let editor = self.editor();
        editor.select_range(start..end);
        editor.insert(&item.insert);
        for _ in 0..item.back {
            editor.move_caret(Motion::CharLeft, false);
        }
        self.refresh_from(line);
    }

    /// Re-lexes everything: undo and redo can have changed any line.
    fn refresh_all(&mut self) {
        if self.editor().is_large() {
            let line = self.editor().caret_line();
            self.refresh_from(line);
        } else {
            let tab = &mut self.tabs[self.active];
            tab.highlighter.highlight_all(&mut tab.editor.doc);
            tab.folder.apply(&mut tab.editor.doc);
        }
        // The change history is a list of what has just been edited, so every
        // edit is a row: this is the one place they all pass through.
        self.refresh_change_history();
    }

    /// Moves the caret by rows instead of by lines, while wrapping is on.
    ///
    /// Answers whether it took the key. With wrapping off, or with several
    /// carets, the core's own motion is the right one and this says so by
    /// declining: a stack of carets walks a block in parallel there, and a row
    /// motion written for one caret would have to answer what happens to the
    /// others.
    ///
    /// A row is `view_cols` cells of a line, so a line taller than the window is
    /// walked a row at a time, and stepping past its last row arrives on the
    /// first row of the line below. What survives a run of these moves is the
    /// column *inside* the row, which is the only column that means the same
    /// thing on the next row: the remembered one is clamped to a short row and
    /// not lost, so passing through a short line does not pull the caret left for
    /// good.
    fn move_by_rows(&mut self, key: Key) -> bool {
        // The find bar takes Up and Down as "the match before" and "the match
        // after", and it is asked *after* this move, so a bar that is up is a
        // reason to decline rather than a reason to move the caret by a row.
        if self.find.is_open()
            || !self.settings.wrap
            || self.view_cols == 0
            || self.editor().selections.len() > 1
            // A rectangle is a matter of lines and columns, and a row of a
            // wrapped line is neither: column mode moves by line so that the
            // block it grows is the one `select_block` can describe.
            || self.column_mode
        {
            return false;
        }
        let (delta, extend) = match key {
            Key::Up => (-1isize, false),
            Key::Down => (1, false),
            Key::ExtendUp => (-1, true),
            Key::ExtendDown => (1, true),
            Key::PageUp => (-(self.view_rows as isize), false),
            Key::PageDown => (self.view_rows as isize, false),
            _ => return false,
        };
        let cols = self.view_cols;
        let line = self.tab().editor.caret_line();
        let column = self.tab().editor.caret_column();
        let display = self.display_column(line, column);
        let row_col = *self.tab_mut().desired_row.get_or_insert(display % cols);
        let mut at = (line, display / cols);
        // How many rows the line the caret is on takes, counted once per line it
        // crosses: a page walks every row of a tall line, and counting a line of
        // a hundred thousand characters again for each of those rows is the kind
        // of cost a keypress should not have.
        let mut rows = self.row_count(at.0);
        for _ in 0..delta.unsigned_abs() {
            match self.row_neighbour(at.0, at.1, rows, delta > 0) {
                Some(next) => {
                    if next.0 != at.0 {
                        rows = self.row_count(next.0);
                    }
                    at = next;
                }
                // The first or the last row of the document: the move stays
                // where it is rather than wrapping round.
                None => break,
            }
        }
        let width = self.display_column(at.0, self.line_length_here(at.0));
        let target = (at.1 * cols + row_col).min(width);
        let position = self.editor().doc.line_to_char(at.0) + self.char_at_display(at.0, target);
        if extend {
            self.editor().selections.primary_mut().extend_to(position);
        } else {
            self.editor().selections.set_caret(position);
        }
        true
    }

    /// The row above or below `segment` of a line of `rows` rows, or `None` at
    /// the document's ends.
    fn row_neighbour(
        &self,
        line: usize,
        segment: usize,
        rows: usize,
        down: bool,
    ) -> Option<(usize, usize)> {
        if down {
            if segment + 1 < rows {
                Some((line, segment + 1))
            } else {
                (line + 1 < self.tab().editor.doc.len_lines()).then_some((line + 1, 0))
            }
        } else if segment > 0 {
            Some((line, segment - 1))
        } else if line > 0 {
            Some((line - 1, self.row_count(line - 1) - 1))
        } else {
            None
        }
    }

    /// How many rows `line` takes once wrapped, which is at least one.
    ///
    /// Counted in cells, not characters: a tab stands for the stop it jumps to
    /// and a wide glyph for two columns, which is what the drawing does and
    /// therefore what the rows are.
    fn row_count(&self, line: usize) -> usize {
        let width = self.display_column(line, self.line_length_here(line));
        width.div_ceil(self.view_cols.max(1)).max(1)
    }

    /// The character of `line` that stands at display column `target`, or the
    /// one past its last character.
    fn char_at_display(&self, line: usize, target: usize) -> usize {
        let mut display = 0usize;
        for (index, ch) in self.tab().editor.doc.line_chars(line).enumerate() {
            if ch == '\n' || ch == '\r' || display >= target {
                return index;
            }
            display = advance(display, ch, self.settings.tab_width);
        }
        self.line_length_here(line)
    }

    /// The display column of character `column` of `line`, with tabs expanded.
    fn display_column(&self, line: usize, column: usize) -> usize {
        let mut display = 0;
        for (index, ch) in self.tab().editor.doc.line_chars(line).enumerate() {
            if index >= column || ch == '\n' || ch == '\r' {
                break;
            }
            display = advance(display, ch, self.settings.tab_width);
        }
        display
    }

    /// Draws the whole window.
    pub fn draw(&mut self, grid: &mut Grid) {
        // The document this frame is drawn for is the one the reader is in, so
        // this is where the order of the Document List is told. Every path that
        // switches tabs -- a chord, a row of the list, a close, the session
        // coming back -- ends in a frame, and none of them has to remember this.
        self.mru.touch(self.tabs[self.active].stamp);
        // The colours the document in front is drawn in: rebuilt here when the
        // tab's language differs from the one the escapes were built for, so a
        // language picked from the menu, a tab switched, or a document opened
        // reaches the grid without the four paths that do those things each
        // remembering to say so.
        self.sync_palette();
        // Before anything is read out of a tab: a twin's text is brought up to
        // date here, so no frame ever shows a clone that is a keystroke behind.
        self.sync_clones();
        // And before the find bar's count is drawn: the bar cannot see the edits
        // the shell makes around it, so the frame tells it when the document has
        // moved. `seen` is compared, not tracked, which is why a new edit path
        // cannot forget to say so.
        self.find
            .invalidate_if_moved(&self.tabs[self.active].editor.doc);
        self.screen = [grid.width() as u32, grid.height() as u32];
        // The mode is the screen rather than a box over it, so it is drawn here
        // and nothing else is.
        if let Some(play) = &self.playground {
            play.draw(grid);
            return;
        }
        // The word under the caret lights up its other occurrences, which is a
        // scan of the document rather than of a screen: asked once a frame and
        // cached on what the answer depends on, so a frame that only scrolled
        // costs two comparisons.
        self.refresh_smart();
        let width = grid.width();
        let height = grid.height();
        if width == 0 || height == 0 {
            return;
        }
        // The dock is counted first, because the gutter is counted after it: a
        // line number sits beside the text, and the tree sits beside the line
        // number. A third of the screen, and never more than the window's own
        // column aims to be -- a tree is read for the names on it, and a
        // terminal that gave it half its width would have given the document
        // nothing.
        let dock = if self.workspace.is_open() {
            (width / 3).min(28)
        } else {
            0
        };
        // The bar is the window's bar unless `Hide Menu Bar` took it away: the
        // titles stand on row 0 from the first frame, and Midnight Commander's
        // bar -- drawn only while a menu is up -- becomes the other option.
        // Distraction-free mode is the screen with no furniture, and the bar is
        // the first of it.
        let bar = self.menus.bar_is_permanent() && !self.distraction_free;
        // The strip is drawn only when there is more than one document to name,
        // which is the window's rule, and only on a screen tall enough to spare
        // the row: two documents and two rows is a shell with nowhere to type.
        // A permanent bar takes a row of its own, so the strip needs one more.
        let strip = self.tabs.len() > 1
            && height >= 3 + usize::from(bar)
            && !self.distraction_free;
        // Where the text starts: under the bar, and under the strip when it is
        // there as well.
        let furniture = usize::from(bar) + usize::from(strip);
        // The bottom of the screen, counted upwards: the results list sits on the
        // status row and the prompt or the find bar sits above it. A list is a
        // convenience over the document, so it never takes more than half the
        // rows the text could have had.
        //
        // Which of the two is up decides where the block starts, and they are not
        // the same question: the bar row is the prompt's or the find bar's, and a
        // list on its own must not claim it -- the find bar would be drawn over
        // the list's header.
        let find_rows = if self.prompt.is_open() {
            1
        } else {
            self.find.rows()
        };
        // One row for the status bar, unless it is hidden or the mode has
        // taken it: the row the bar was on becomes a row of the document, and
        // everything stacked above it moves down with it.
        let status = usize::from(!self.distraction_free && !self.settings.hide_status_bar);
        let room = height.saturating_sub(find_rows + status) / 2;
        // A plugin's panel is the newest thing on screen and it came from a
        // command the reader ran, so it takes the band rather than waiting
        // behind a list: what it says is the answer to what was just asked.
        let plugin_rows = self.plugin_panels.screen_rows(room);
        let results_rows = if plugin_rows > 0 {
            plugin_rows
        } else if self.docs.is_open() {
            self.docs.screen_rows(room)
        } else if self.symbols.is_open() {
            self.symbols.screen_rows(room)
        } else if self.changes.is_open() {
            self.changes.screen_rows(room)
        } else {
            self.results.screen_rows(room)
        };
        let block_top = height.saturating_sub(status + find_rows + results_rows);
        let layout = Layout {
            dock,
            list: (results_rows > 0).then(|| (block_top + find_rows, results_rows)),
            bar_row: (find_rows > 0).then_some(block_top),
            // One past the last row rather than on it, when there is no bar to
            // draw: in distraction-free mode and with the row hidden, the row
            // the status was on is a row of text. The count is what the text
            // area is measured from, so it is the only place the difference has
            // to be written down.
            status_row: height - status,
        };
        let status_row = layout.status_row;
        // The area the panes share: under the strip, above whatever is stacked
        // over the bar, to the right of the tree. A window that is not split
        // gives all of it to one pane; a split shares it and keeps a cell for
        // the divider. `self.other` has to be there as well as the setting: a
        // split that was undone leaves `Split::None` behind, but a pane is only
        // drawn when a pane exists.
        let area = Rect {
            top: furniture,
            left: dock,
            rows: layout.bottom().saturating_sub(furniture),
            cols: width.saturating_sub(dock),
        };
        let divided =
            split::panes(self.split, area).filter(|_| self.other.is_some());
        let (front, behind) = match divided {
            Some((first, second)) if self.focused_second => (second, Some(first)),
            Some((first, second)) => (first, Some(second)),
            None => (area, None),
        };
        // A fold hides lines, and only the row table says which ones: asking for
        // the count is what builds it. The drawer below has a shared borrow, so
        // the frame asks here, once per pane, before anything reads it.
        self.tab_mut().editor.doc.visible_line_count();
        if let Some(other) = self.other.as_mut() {
            other.tab_mut().editor.doc.visible_line_count();
        }
        // The two panes follow each other when the preference says so: the pane
        // in front is the one being scrolled, so its position is the one the
        // other takes. Done per frame rather than per keystroke because a frame
        // is when the two panes have to agree, and the whole of it is two field
        // copies.
        if self.settings.sync_scroll_v {
            let (line, segment) = (self.tab().scroll_line, self.tab().scroll_seg);
            if let Some(other) = self.other.as_mut() {
                let tab = other.tab_mut();
                tab.scroll_line = line;
                tab.scroll_seg = segment;
            }
        }
        let mut view = Viewport::of(self.tab(), front, self.settings.change_history);
        let text_rows = view.rows();

        // The core moves by a screenful on Page Up and Page Down, and it takes
        // "a screenful" from the viewport. In cells, a line is one unit high.
        let viewport = &mut self.editor().viewport;
        viewport.height = text_rows as f32;
        viewport.line_height = 1.0;
        viewport.char_width = 1.0;
        viewport.width = view.cols as f32;

        let caret_line = self.editor().caret_line();
        let caret_col = self.editor().caret_column();
        let caret_display = self.display_column(caret_line, caret_col);

        let wrap = self.settings.wrap && view.cols > 0;
        if !wrap {
            self.tab_mut().scroll_seg = 0;
        }
        if wrap {
            // Wrapping means the caret is somewhere on a line that may take
            // several rows, so the question is not which column is on screen but
            // which rows the last frame had.
            self.tab_mut().scroll_col = 0;
            self.reveal_wrapped(caret_line, caret_display, view);
        } else {
            // Keep the caret on the screen, scrolling the least that will do it.
            if caret_line < self.tab_mut().scroll_line {
                self.tab_mut().scroll_line = caret_line;
            }
            if text_rows > 0 && caret_line >= self.tab_mut().scroll_line + text_rows {
                self.tab_mut().scroll_line = caret_line + 1 - text_rows;
            }
            if caret_display < self.tab_mut().scroll_col {
                self.tab_mut().scroll_col = caret_display;
            }
            let room = self.tab().scroll_col + view.cols;
            if view.cols > 0 && caret_display >= room {
                self.tab_mut().scroll_col = caret_display + 1 - view.cols;
            }
            self.tab_mut().visible_until = self.tab_mut().scroll_line + text_rows;
        }

        // The reveal has moved the scroll, so the viewport the lines are drawn
        // through is read once more: a frame that drew through the numbers it
        // had before the reveal would be a frame drawn a line behind.
        view.scroll_line = self.tab().scroll_line;
        view.scroll_col = self.tab().scroll_col;
        view.scroll_seg = self.tab().scroll_seg;
        self.view_cols = view.cols;
        self.view_rows = text_rows;
        // The page that is about to be read is the page that gets coloured: a
        // file is no longer coloured whole when its tab is built, and a scroll
        // into lines nobody has written is what writes them. The split's own
        // pane is asked too, because it can be scrolled somewhere else.
        self.style_page(view.scroll_line, text_rows, false);
        if let Some(rect) = behind {
            if let Some(other) = self.other.as_ref() {
                let behind_view = Viewport::of(other.tab(), rect, self.settings.change_history);
                self.style_page(behind_view.scroll_line, behind_view.rows(), true);
            }
        }
        // The pane behind first: a box opens over the text, and what is drawn
        // last is what it may cover. Its own scroll is what it was left at --
        // only the pane in front follows the caret, because only it has one.
        if let Some(rect) = behind {
            if let Some(other) = self.other.as_ref() {
                let behind = Viewport::of(other.tab(), rect, self.settings.change_history);
                // Its own tab's caret is the one it was left at, and that is
                // the word it lights: the window lights both halves, and the two
                // front-ends say the same thing.
                self.draw_pane(grid, other.tab(), behind, &self.other_smart);
            }
        }
        // Where the caret ended up on the screen, which is where the completion
        // list hangs from: only the line the caret is on can answer that, and
        // only once it has been drawn.
        let (mut caret_cell, mut last_line, mut filled) =
            self.draw_pane(grid, self.tab(), view, &self.smart);
        // A caret the frame could not fit costs another pass. With wrapping on,
        // a line is several rows, so the one line the reveal moves by can free
        // fewer rows than the caret's line needs -- an empty line after a long
        // one, which is exactly what Enter makes. Without this the caret would
        // be off the bottom until the next keystroke or the next tick, and the
        // reader would be typing somewhere they cannot see. The pane is drawn
        // again while the caret's line is the last one it started or past it --
        // a line cut at the bottom counts, which is how a long line hides a
        // caret on its last segment. A pane pass is a rectangle of cells, and at
        // most a screenful of them can be needed, because each moves the top
        // past one line.
        let mut passes = 0;
        while wrap && caret_cell.is_none() && caret_line + 1 >= last_line && passes < text_rows {
            passes += 1;
            let top = self.tab().scroll_line + 1;
            self.tab_mut().scroll_line = top;
            self.tab_mut().scroll_seg = 0;
            view.scroll_line = top;
            view.scroll_seg = 0;
            (caret_cell, last_line, filled) =
                self.draw_pane(grid, self.tab(), view, &self.smart);
        }
        // A pane that ran out of rows knows where the screen ends; one that ran
        // out of lines has nothing below the document to hide, so its screen
        // ends a screenful past its top. Saying the former in the second case is
        // what made Enter scroll a document that was still mostly empty: the
        // caret's new line looked like the first one past the bottom when the
        // bottom was rows of nothing.
        let until = if filled {
            last_line
        } else {
            self.tab().scroll_line + text_rows
        };
        self.tab_mut().visible_until = until;
        // The divider last of the three, so neither pane can paint over it.
        if let Some(bar) = split::divider(self.split, area) {
            let glyph = if self.split == Split::Vertical {
                '│'
            } else {
                '─'
            };
            for row in bar.top..bar.top + bar.rows {
                for column in bar.left..bar.left + bar.cols {
                    grid.put(row, column, glyph, Tone::MenuBorder);
                }
            }
        }
        if strip {
            self.draw_strip(grid, usize::from(bar), width);
        }
        // The tab's menu hangs under the strip, over the text: it is about the
        // tab rather than about the document, so it never covers the tab itself.
        if self.strip_menu.is_open() {
            self.strip_menu.draw(grid, usize::from(bar) + usize::from(strip));
        }
        if layout.dock > 0 {
            self.workspace.draw(grid, view.top, text_rows, layout.dock);
        }
        if let Some((top, rows)) = layout.list {
            if self.plugin_panels.is_open() {
                self.plugin_panels.draw(grid, top, rows, width);
            } else if self.docs.is_open() {
                // A panel, not a snapshot: the strip as it stands this frame, and
                // whatever the reader changed about the columns or the order
                // written down before it is drawn again.
                let fresh = self.document_rows();
                self.docs.refresh(fresh);
                self.docs.draw(grid, top, rows, width);
            } else if self.symbols.is_open() {
                self.symbols.draw(grid, top, rows, width);
            } else if self.changes.is_open() {
                self.changes.draw(grid, top, rows, width);
            } else {
                self.results.draw(grid, top, rows, width);
            }
        }
        if let Some(row) = layout.bar_row {
            if self.prompt.is_open() {
                self.prompt.draw(grid, row, width);
            } else {
                self.find.draw(grid, row, width);
            }
        }
        // The search as a box over the text, when that is the presentation the
        // preferences asked for: `find.rows()` is zero there, so the rows went to
        // the document and this puts the box back over them. Drawn here, under
        // the other floating boxes and under the menus, because a search is not
        // modal -- Find Next is only worth having if the text can still be
        // edited behind it.
        if self.find.floating() && self.find.is_open() {
            self.find.draw_floating(grid, area);
        }
        if !self.distraction_free && !self.settings.hide_status_bar {
            self.draw_status(grid, status_row, width);
        }
        // The completion list over the text: it is the answer to a chord the
        // reader pressed and it has to be readable, but it is a box beside the
        // caret rather than a mode, so a dropdown or the preferences dialog
        // still covers it.
        if let Some(cell) = caret_cell {
            self.hint.draw(grid, cell);
            self.complete.draw(grid, cell);
        }
        // The character grid over the text and under the menus: it floats where
        // the window's does, in the middle of the screen, and a dropdown opens
        // above it because the menu is what a reader reaches for when the table
        // has not got what they came for.
        self.charset.draw(grid);
        // The clipboard list sits at the same level: it is drawn over the text and
        // under the menus, and only one of the two boxes can be open at a time
        // because each takes the keys the other would.

        self.picker.draw(grid, self.history.entries());
        // The file browser over the text and under the boxes that are about the
        // editor itself: a reader opens it from a menu, and a preferences dialog
        // opened over it would be the one that takes the keys.
        self.browser.draw(grid);
        // The menus last: a dropdown is an overlay, and the bar takes the top
        // row -- always, unless `Hide Menu Bar` asked for Midnight Commander's
        // bar, which is drawn only while it is up. A menu opened in the
        // distraction-free mode is drawn as well: the mode is the document and
        // nothing else, but a key it does not answer has to answer something.
        if bar || self.menus.is_open() {
            self.menus.draw(grid);
        }
        // And the preferences dialog over everything: it is the most modal thing
        // the shell has, and a dropdown cannot be open at the same time.
        self.prefs.draw(grid, &self.settings);
        // The Style Configurator sits at the same level, and the two can never be
        // open together: a modal box is the only thing a keystroke reaches.
        self.styles.draw(grid, &self.theme);
        // The language box at the same level, and it cannot be open with the
        // other one either.
        self.udl.draw(grid, &self.theme);
        // The Shortcut Mapper at the same level, and it cannot be open with the
        // other box either: a modal box is the only thing a keystroke reaches.
        self.shortcuts.draw(grid);
        self.plugins.draw(grid);
        // And the About box at the same level: it is a box with nothing behind it
        // that can be reached, so it is drawn last.
        self.about.draw(grid);
        // The question after it, because a question interrupts whatever was on
        // screen -- including a box -- and has to be the thing that is read.
        self.confirm.draw(grid);
    }

    /// Opens the tab's own menu under the tab in front.
    ///
    /// The rows are the shared table's, so what a tab offers is one list in two
    /// front-ends; the state they are built from is this shell's own, which is
    /// why a pinned tab's row reads `Unpin Tab` here as it does in the window.
    fn open_strip_menu(&mut self) {
        self.message = None;
        self.complete.close();
        let tab = self.tabs.get(self.active);
        let rows = nn_shared::context::tab_entries(
            self.tabs.len(),
            self.active,
            tab.is_some_and(|tab| tab.editor.doc.is_read_only()),
            tab.is_some_and(|tab| tab.pinned),
            tab.map_or(TabColour::None, |tab| tab.colour),
        );
        // Under the tab it is about, which is the column the strip's layout says
        // the name in front starts at.
        let width = self.view_cols.max(1);
        let (_, _, column) = self.strip_span(width);
        self.strip_menu.open(rows, column);
    }

    /// What the strip writes for each tab: the pin mark, the name, and the two
    /// marks a document can carry.
    fn strip_names(&self) -> Vec<String> {
        self.tabs
            .iter()
            .map(|tab| {
                let marks = tab_marks(&tab.editor.doc);
                let pin = pin_mark(tab.pinned);
                // The same limit the window's strip takes, and the same count:
                // characters, not cells, so a name in one script does not eat
                // the row that a name in another would fit in.
                let name = nn_shared::tabs::label(
                    &strip_name(&tab.editor.doc),
                    self.settings.tab_label_length,
                );
                format!(" {pin}{name}{marks} ")
            })
            .collect()
    }

    /// Which tabs the strip shows in `width` columns, and the column the one in
    /// front starts at.
    ///
    /// The name in front, then as many of its neighbours as the row holds -- to
    /// the right first, then to the left with what is left. That order is the
    /// whole rule: the document in front is the one name that is always drawn,
    /// and it is drawn whole unless it is wider than the screen. Three answers
    /// rather than two because the strip's menu hangs under the tab in front,
    /// and it has to ask where that tab starts without repeating the rule.
    fn strip_span(&self, width: usize) -> (usize, usize, usize) {
        let names = self.strip_names();
        if names.is_empty() {
            return (0, 0, 0);
        }
        let active = self.active.min(names.len() - 1);
        let mut used = names[active].chars().count();
        let mut end = active + 1;
        while end < names.len() && used + names[end].chars().count() <= width {
            used += names[end].chars().count();
            end += 1;
        }
        let mut start = active;
        while start > 0 && used + names[start - 1].chars().count() <= width {
            start -= 1;
            used += names[start].chars().count();
        }
        // Every tab to the left of the one in front that is drawn, in order: the
        // column the one in front starts at is their widths together.
        let column = names
            .iter()
            .take(active)
            .skip(start)
            .map(|name| name.chars().count())
            .sum();
        (start, end, column)
    }

    /// The strip of open documents, along the top row.
    ///
    /// The window's tab strip, in the one row a terminal gives it: the name of
    /// each document, the one in front lit by the same tone an open menu's title
    /// gets, a `*` after the name of one with unsaved changes and a `!` after one
    /// whose file changed underneath it, and the rest of the row painted the
    /// strip's own colour so it reads as a bar rather than as a line of text.
    ///
    /// A strip longer than the screen drops the names on the left until what is
    /// left fits, because the one thing a strip must never do is hide the
    /// document in front. The row is cut rather than wrapped for the same reason:
    /// a second row of names would be a second line of the document's.
    fn draw_strip(&self, grid: &mut Grid, row: usize, width: usize) {
        for column in 0..width {
            grid.put(row, column, ' ', Tone::Menu);
        }
        let names = self.strip_names();
        let (start, end, _) = self.strip_span(width);
        let mut column = 0usize;
        for (index, name) in names.iter().enumerate().take(end).skip(start) {
            if column >= width {
                break;
            }
            let tone = if index == self.active {
                Tone::MenuHover
            } else {
                Tone::Menu
            };
            // A tab the user painted is written in that colour, over the paper
            // its tone names: the ink says which tab it is and the tone says
            // whether it is the one in front, which is the pair of things a
            // colour on the window's strip says too. The cell of padding on each
            // side is the strip's rather than the tab's, so it stays plain --
            // which also keeps the escape runs to the name.
            let ink = self.tabs.get(index).and_then(|tab| tab.colour.rgb());
            let cells = name.chars().count();
            for (offset, ch) in name.chars().enumerate() {
                if column >= width {
                    break;
                }
                match ink {
                    Some(ink) if offset > 0 && offset + 1 < cells => {
                        grid.ink(row, column, ch, tone, ink);
                    }
                    _ => {
                        grid.put(row, column, ch, tone);
                    }
                }
                column += 1;
            }
        }
    }

    /// Puts the line number, right-aligned, at the left of `row`, then the
    /// margin cells: the plugin's mark, the bookmark's, the fold's, and the
    /// change history's.
    #[allow(clippy::too_many_arguments)]
    fn draw_gutter(
        &self,
        grid: &mut Grid,
        tab: &Tab,
        row: usize,
        line: usize,
        left: usize,
        gutter: usize,
        caret: usize,
        margin: &Margin,
    ) {
        // The change-history cell is last, against the text, so everything after
        // the number moves one column left when the column is off. The plugin's
        // cell is the first margin and only there when the document carries a
        // mark, so a document with none of them draws the gutter it always drew.
        let history = usize::from(self.settings.change_history);
        let plugin = usize::from(tab.plugin_marks.has_markers());
        if gutter <= left + 2 + history + plugin {
            return;
        }
        // The lit number is the one indicator a cell grid always has, so it is
        // what `Frame` is drawn as: a rectangle round a line needs a pixel above
        // and below the text, and a cell holds one glyph one row high. `None`
        // takes even this away, which leaves the caret block to say where the
        // caret is.
        let marked = line == caret && self.settings.current_line != CurrentLine::None;
        let tone = if marked {
            Tone::GutterActive
        } else {
            Tone::Gutter
        };
        let number = format!(
            "{:>width$}",
            line + 1,
            width = gutter - left - 2 - history - plugin
        );
        grid.text(row, left, &number, tone);
        // The cells between the number and the text are the margins, as they are
        // in the window: the mark a plugin put on the line, then a dot on the
        // lines that carry a bookmark, then the fold -- a triangle pointing right
        // on a collapsed block, down on one that can be collapsed, and the
        // gutter's own blank everywhere else, so the numbers never shift.
        if plugin == 1 {
            // A thin vertical stroke against the number, which is the bar the
            // window draws in the same margin: a mark is a line, not a shape, and
            // a cell has one glyph to say a line is marked.
            let (glyph, cell) = if tab.plugin_marks.marked(line) {
                ('\u{2502}', Tone::PluginMark)
            } else {
                (' ', tone)
            };
            grid.put(row, gutter - 3 - history, glyph, cell);
        }
        let bookmark = gutter - 2 - history;
        if tab.editor.doc.is_bookmarked(line) {
            grid.put(row, bookmark, '\u{2022}', Tone::Bookmark);
        } else {
            grid.put(row, bookmark, ' ', tone);
        }
        let fold = if tab.editor.doc.is_folded(line) {
            '\u{25b8}'
        } else if tab.editor.doc.is_foldable(line) {
            '\u{25be}'
        } else {
            ' '
        };
        grid.put(row, gutter - 1 - history, fold, tone);
        // The change-history bar: a full block in the state's colour, or the
        // gutter's own blank. The window draws the same four colours in a strip
        // four pixels wide; a cell is what a cell grid has to say it with.
        if history == 1 {
            let status = margin.status(line + 1);
            let bar = if status.is_marked() { '\u{2588}' } else { ' ' };
            let bar_tone = if status.is_marked() {
                status_tone(status)
            } else {
                tone
            };
            grid.put(row, gutter - 1, bar, bar_tone);
        }
    }

    /// Where the caret has to be for the view to hold it, while wrapping is on.
    ///
    /// A wrapped line is several rows of one line, so `scroll_line` alone cannot
    /// say whether the caret is on the screen: `scroll_seg` names the segments of
    /// the top line that are above it, and `visible_until` -- the first line the
    /// last frame had no room for -- says whether the caret's line was one of
    /// them at all. The near case moves the view by one line, so that a caret
    /// walked off the bottom of the screen scrolls it as it always did; the far
    /// case, a jump or a first frame, puts the caret's line at the top.
    fn reveal_wrapped(
        &mut self,
        caret_line: usize,
        caret_display: usize,
        view: Viewport,
    ) {
        let rows = view.rows();
        let columns = view.cols.max(1);
        let segment = caret_display / columns;
        if caret_line < self.tab_mut().scroll_line {
            self.tab_mut().scroll_line = caret_line;
            self.tab_mut().scroll_seg = 0;
        }
        if self.tab_mut().visible_until <= self.tab_mut().scroll_line {
            // Nothing is known about what fits -- a first frame, or a window that
            // has just changed size -- so the caret's line is given the benefit.
            self.tab_mut().visible_until = self.tab_mut().scroll_line + rows;
        }
        if caret_line >= self.tab_mut().visible_until {
            self.tab_mut().scroll_line = if rows > 0 && caret_line < self.tab_mut().visible_until + rows {
                // One line past the bottom: the view moves one line, which is
                // what a reader pressing Enter on the last row expects. Putting
                // the first line the frame had no room for at the top instead
                // scrolls a whole screen, and every line above the caret -- the
                // paragraph being written -- disappears from view.
                self.tab_mut().scroll_line + 1
            } else {
                // A jump: the caret's line is a screen or more away, so the
                // least that can show it is the caret's line at the bottom.
                (caret_line + 1).saturating_sub(rows)
            };
            self.tab_mut().scroll_seg = 0;
        }
        if caret_line == self.tab_mut().scroll_line && rows > 0 {
            if segment < self.tab_mut().scroll_seg {
                self.tab_mut().scroll_seg = segment;
            }
            if segment >= self.tab_mut().scroll_seg + rows {
                self.tab_mut().scroll_seg = segment + 1 - rows;
            }
        }
    }

    /// Where the cell at display column `display` of a line starting on `row`
    /// goes.
    fn cell_of(
        &self,
        row: usize,
        display: usize,
        view: Viewport,
        wrap: bool,
        skip: usize,
    ) -> CellAt {
        if view.cols == 0 {
            return CellAt::Past;
        }
        if wrap {
            let segment = display / view.cols;
            if segment < skip {
                // Above the top of the screen: the caret can still be in it.
                return CellAt::Hidden;
            }
            let at_row = row + segment - skip;
            if at_row >= view.bottom {
                return CellAt::Past;
            }
            CellAt::Put(at_row, view.left + display % view.cols)
        } else {
            if display < view.scroll_col {
                return CellAt::Hidden;
            }
            let column = view.left + display - view.scroll_col;
            if column >= view.edge() {
                return CellAt::Past;
            }
            CellAt::Put(row, column)
        }
    }

    /// Draws one pane: its gutter and its text, line by line.
    ///
    /// Answers where the pane's caret landed on the screen -- which is where a
    /// box hangs from, and `None` when the caret is off the screen or the pane
    /// has no caret to show -- the first line the frame had no room for, and
    /// whether it stopped for want of rows or for want of lines. That last one
    /// is the difference between a screen that ends below the text and a
    /// document that ends above the screen.
    fn draw_pane(
        &self,
        grid: &mut Grid,
        tab: &Tab,
        view: Viewport,
        lit: &[Range<usize>],
    ) -> (Option<(usize, usize)>, usize, bool) {
        // Every row is painted edge to edge, in the two tones the windowed
        // editor uses for the same strips. Leaving the cells past the end of a
        // line alone would let the terminal's own background through, and it
        // would leave a menu's box behind after a dropdown closed over those
        // cells: a frame that only writes what it has something to say about
        // cannot erase.
        for row in view.top..view.bottom {
            for column in view.gutter..view.left.min(view.edge()) {
                grid.put(row, column, ' ', Tone::Gutter);
            }
            for column in view.left..view.edge() {
                grid.put(row, column, ' ', Tone::Text);
            }
        }
        let wrap = self.settings.wrap && view.cols > 0;
        let caret = tab.editor.caret();
        let caret_line = tab.editor.caret_line();
        // Every caret and every selection, not only the primary one: the rows
        // that add a caret would otherwise look like rows that did nothing, and
        // a keystroke that lands on four carets has to be visible at four places.
        let carets: Vec<usize> = tab
            .editor
            .selections
            .iter()
            .map(|selection| selection.caret)
            .collect();
        let selections: Vec<Range<usize>> = tab
            .editor
            .selections
            .iter()
            .filter(|selection| !selection.is_empty())
            .map(|selection| selection.range())
            .collect();
        // The lines, one after another, each taking as many rows as it needs:
        // one while wrapping is off, a screenful or more for a long line while
        // it is on.
        // The ranges a plugin coloured, read once for the pane and in
        // characters, which is what a cell is counted in: the host keeps them in
        // bytes, because a byte is what a plugin can measure.
        let plugin = tab.plugin_marks.ranges(&tab.editor.doc);
        // The change-history bars, read once for the pane: a margin rebuilt per
        // line would walk the whole undo stack for every row on the screen.
        let margin = Margin::of(
            tab.editor.history(),
            tab.editor.redo_history(),
            tab.saved_depth,
        );
        let mut row = view.top;
        let mut line = view.scroll_line;
        let mut skip = if wrap { view.scroll_seg } else { 0 };
        let mut caret_cell = None;
        while row < view.bottom && line < tab.editor.doc.len_lines() {
            // A collapsed block occupies no row at all: its lines are stepped
            // over rather than drawn blank, and the line that follows takes the
            // row this one would have had.
            if tab.editor.doc.is_hidden_now(line) {
                line += 1;
                skip = 0;
                continue;
            }
            if skip == 0 {
                // A line wears its number on its first row, and a continuation
                // row has none: the strip reads as one line rather than as
                // several with the same number.
                let (start, text) = (view.gutter, view.left);
                self.draw_gutter(grid, tab, row, line, start, text, caret_line, &margin);
            }
            let drawn = self.draw_line(
                grid,
                tab,
                row,
                line,
                view,
                caret,
                &carets,
                &selections,
                skip,
                wrap,
                lit,
                &plugin,
            );
            if drawn.caret.is_some() {
                caret_cell = drawn.caret;
            }
            row += drawn.rows;
            line += 1;
            skip = 0;
        }
        // Whether the pane stopped because it ran out of rows or because it ran
        // out of lines: the first means the next line is off the screen, the
        // second that there are empty rows below the document, and a caret
        // moving into them has not gone anywhere.
        (caret_cell, line, row >= view.bottom)
    }

    /// Puts the line on the screen, from its first visible row, and answers how
    /// many rows it took.
    ///
    /// With wrapping on a row holds a segment of the line, and a line too long
    /// for the rows that are left is drawn as far as they go: the rest of it is
    /// below the screen and the frame after this one starts where this one ran
    /// out.
    #[allow(clippy::too_many_arguments)]
    fn draw_line(
        &self,
        grid: &mut Grid,
        tab: &Tab,
        row: usize,
        line: usize,
        view: Viewport,
        caret: usize,
        carets: &[usize],
        selections: &[Range<usize>],
        skip: usize,
        wrap: bool,
        lit: &[Range<usize>],
        plugin: &[Range<usize>],
    ) -> Drawn {
        let line_start = tab.editor.doc.line_to_char(line);
        let tab_width = usize::from(self.settings.tab_width).max(1);
        let show_whitespace = self.show_whitespace;
        let show_guides = self.show_indent_guides;
        let mut display = 0usize;
        let mut used = 1usize;
        let mut caret_cell = None;
        // One caret and nothing selected is what a screen of text is almost
        // always, and the two answers below are a comparison each in that case
        // rather than a scan of a list per cell.
        let alone = carets.len() == 1;
        let unselected = selections.is_empty();
        // How far the line's leading whitespace reaches, in columns, which is what
        // an indent guide is drawn against.
        let mut indent = 0usize;
        // Whether a character that is not whitespace has been seen yet. Until one
        // is, the line is still in its indentation.
        let mut seen_text = false;
        // Where the smart highlight stands on this line. The ranges are in
        // document order and the characters are walked in order, so one cursor
        // that only ever moves forward answers "is this cell lit" in a
        // comparison or two, instead of a scan of the list per character.
        let mut lit_at = lit.partition_point(|range| range.end <= line_start);
        // Where a plugin's coloured range stands, found the same way and for the
        // same reason: the ranges are in document order and the characters are
        // walked in order, so one forward cursor is a comparison per cell.
        let mut plugin_at = plugin.partition_point(|range| range.end <= line_start);
        // Whether this line is the one under the caret and the preferences row
        // asks for a band behind it. The band is the lowest of the backgrounds --
        // the window paints it before the search marks and the smart highlight --
        // so it answer below both.
        let banded = self.settings.current_line == CurrentLine::Highlight
            && line == tab.editor.caret_line();
        // The line's styles once, rather than a lookup per character: the store
        // is per line, and asking it for one character means walking the rope to
        // find which line that character is on.
        let styles = tab.editor.doc.line_styles(line);
        for (index, ch) in tab.editor.doc.line_chars(line).enumerate() {
            if ch == '\n' || ch == '\r' {
                break;
            }
            let width = ch.width().unwrap_or(1);
            let at = display;
            display = advance(display, ch, self.settings.tab_width);
            match ch {
                ' ' if !seen_text => indent = at + 1,
                '\t' if !seen_text => indent = display,
                _ => seen_text = true,
            }
            let char_index = line_start + index;
            // `here` is any caret's cell, and the tone says so; the primary one
            // is the cell the terminal's own cursor goes to, which is a separate
            // question and answered below.
            let here = if alone {
                char_index == caret
            } else {
                carets.contains(&char_index)
            };
            while lit
                .get(lit_at)
                .is_some_and(|range| range.end <= char_index)
            {
                lit_at += 1;
            }
            let lit_here = lit
                .get(lit_at)
                .is_some_and(|range| range.start <= char_index);
            while plugin
                .get(plugin_at)
                .is_some_and(|range| range.end <= char_index)
            {
                plugin_at += 1;
            }
            let plugin_here = plugin
                .get(plugin_at)
                .is_some_and(|range| range.start <= char_index);
            let tone = if here {
                Tone::Caret
            } else if !unselected
                && selections
                    .iter()
                    .any(|selection| selection.contains(&char_index))
            {
                Tone::Selection
            } else {
                // The tint goes under the colour the language gave the word: a
                // keyword stays a keyword, which is what the window's own
                // rectangle leaves it as. The band is the background a cell gets
                // when nothing else is on it.
                // A plugin's range takes the tint the smart highlight takes,
                // because a cell has one background for text a mark stands on
                // and the ink has to stay the language's: the window draws the
                // same rectangle in the same colour behind the same characters.
                let tone = palette::tone(styles.get(index).copied().unwrap_or(0));
                if lit_here || plugin_here {
                    tone.lit()
                } else if banded {
                    tone.banded()
                } else {
                    tone
                }
            };
            // A tab is a run of cells rather than a character, and a run can
            // straddle the column a wrapped row ends on: each cell is placed on
            // its own. Any other character is one cell -- two for a wide glyph,
            // which the grid writes itself.
            let (from, cells, plain) = match ch {
                '\t' => (at, display.saturating_sub(at).max(1), ' '),
                // A control character has no glyph, and writing the byte to the
                // terminal would not draw one: it would move the cursor, change a
                // colour or ring the bell. The cell is blank here, and the box
                // below is what says a character of the document is in it.
                c if c.is_control() => (at, 1, ' '),
                _ if width == 0 => {
                    // A combining mark: this shell draws the base character only.
                    continue;
                }
                _ => (at, 1, ch),
            };
            let boxed = boxed_mark(ch, self.show_non_printing, self.show_control_chars);
            for step in 0..cells {
                match self.cell_of(row, from + step, view, wrap, skip) {
                    CellAt::Hidden => {}
                    CellAt::Put(at_row, column) => {
                        // What the cell shows, once the marks are counted in. A
                        // mark takes a blank cell and nothing else, so text keeps
                        // its character, and the caret keeps both its character
                        // and its tone -- a mode that hid the cursor would be a
                        // mode that lost it. A selected blank gets the mark in the
                        // selection's colour, which is what the window does by
                        // painting its dot over the highlight.
                        //
                        // A guide stands on the last cell of a level, which is
                        // where the window's rule stands: the left edge of that
                        // level's first column. The last cell is what keeps it off
                        // the first character of the line.
                        let at_cell = from + step;
                        let level_end = show_guides
                            && at_cell < indent
                            && (at_cell + 1) % tab_width == 0;
                        let (drawn, marked) = if here {
                            (plain, false)
                        } else if level_end {
                            ('\u{2502}', true)
                        } else if boxed {
                            ('\u{25a1}', true)
                        } else if show_whitespace && ch == ' ' {
                            ('\u{b7}', true)
                        } else if show_whitespace && ch == '\t' && step == 0 {
                            // A tab is a run of cells, and a bar over its whole run
                            // would read as a mark that has width: the arrow in its
                            // first cell says the same thing in one.
                            ('\u{2192}', true)
                        } else {
                            (plain, false)
                        };
                        // A mark is drawn in the theme's mark colour, except under
                        // a selection, where it keeps the selection's: the character
                        // says what the cell holds, the colour says what is on top
                        // of it, and the highlight is on top.
                        let tone = if marked && tone != Tone::Selection {
                            Tone::Mark
                        } else {
                            tone
                        };
                        grid.put(at_row, column, drawn, tone);
                        used = used.max(at_row - row + 1);
                        if char_index == caret {
                            caret_cell = Some((at_row, column));
                        }
                    }
                    CellAt::Past => {
                        // Nothing after this fits. With wrapping on that is the
                        // bottom of the screen, and every row left belongs to
                        // this line; with it off it is the right-hand edge, and
                        // the line is as tall as it ever was.
                        return Drawn {
                            rows: if wrap {
                                view.bottom.saturating_sub(row).max(1)
                            } else {
                                used
                            },
                            caret: caret_cell,
                        };
                    }
                }
            }
        }
        // The rows of text this line took, before the caret is allowed to add
        // one: a row the caret alone stands on is the caret's, not a soft break.
        let text_rows = used;
        // A caret past the last character takes a cell of its own, and a line
        // that fills its rows exactly gets one more for it: the caret is a thing
        // the line is a cell wider for, not an ornament on the last character.
        // Every caret that stands there, because two of them can: a column of
        // carets grown down a block of long lines ends at the same cell in each.
        let the_end = line_start + Self::line_length(tab, line);
        let mut at_the_end = false;
        for &one in carets.iter().filter(|&&one| one == the_end) {
            at_the_end = true;
            match self.cell_of(row, display, view, wrap, skip) {
                CellAt::Put(at_row, column) => {
                    grid.put(at_row, column, ' ', Tone::Caret);
                    used = used.max(at_row - row + 1);
                    if one == caret {
                        caret_cell = Some((at_row, column));
                    }
                }
                CellAt::Hidden => {}
                CellAt::Past => {
                    return Drawn {
                        rows: if wrap {
                            view.bottom.saturating_sub(row).max(1)
                        } else {
                            used
                        },
                        caret: caret_cell,
                    };
                }
            }
        }
        if !at_the_end && self.show_eol {
            // The end-of-line mark sits one column past the last character, where
            // the window puts it. Only when the caret is elsewhere: the two want
            // the same cell, and the caret is the one that has to be seen. This
            // one is an ornament, so it does not make the line taller -- a wrapped
            // line that ends exactly on a row boundary must not push the next line
            // down for a mark that is one cell wide.
            if let CellAt::Put(at_row, column) = self.cell_of(row, display, view, wrap, skip) {
                grid.put(at_row, column, '\u{b6}', Tone::Mark);
            }
        }
        // The soft breaks of a wrapped line, said in the margin: every row after
        // the line's first one continues it, and a row with no number on it has
        // no fold to mark either, so the fold's own cell is free. The window puts
        // its chevron past the last column of a row that breaks, which is a margin
        // a terminal does not have; this says the same thing from the other side
        // of the break, and never covers a character.
        if self.show_wrap_symbol && view.left > view.gutter {
            for extra in (row + 1)..(row + text_rows) {
                grid.put(extra, view.left - 1, '\u{21a9}', Tone::Mark);
            }
        }
        Drawn {
            rows: used,
            caret: caret_cell,
        }
    }

    /// How many characters `line` of `tab` holds, without its terminator.
    fn line_length(tab: &Tab, line: usize) -> usize {
        tab.editor.doc.line_len(line)
    }

    /// The same, for the tab in front, which is all a motion ever asks about.
    fn line_length_here(&self, line: usize) -> usize {
        Self::line_length(self.tab(), line)
    }

    /// Inserts the character the grid's cursor stands on.
    ///
    /// Nothing happens on a control character, which the grid shows and refuses:
    /// inserting one would put a NUL or a BEL into a file that every tool reading
    /// it afterwards would trip over, and the readout has already said `control`.
    fn insert_hovered_char(&mut self) {
        let Some(ch) = self.charset.hovered_char() else {
            self.say("that character cannot be inserted", true);
            return;
        };
        let mut buf = [0u8; 4];
        let text = ch.encode_utf8(&mut buf).to_string();
        // Recorded as well as inserted, so a macro that inserts a character
        // replays the character rather than the arrow presses that found it.
        self.record(Recorded::Insert(text.clone()));
        self.editor().insert(&text);
        self.refresh_all();
        // The code point, in the words the window's status bar uses, so the two
        // shells name the same cell the same way.
        let said = format!("inserted U+{:04X}", ch as u32);
        self.say(&said, false);
    }

    /// Says which way a mark was switched, for the three Show Symbol rows.
    ///
    /// `what` names the mark in the plural the menu uses, so the sentence reads
    /// `space and tab marks shown`. The words are this shell's own: the window
    /// leaves a tick in the menu and says nothing on its status bar.
    fn mark_said(&mut self, what: &str, on: bool) {
        let text = format!("{what} {}", if on { "shown" } else { "hidden" });
        self.say(&text, false);
    }

    /// The text a copy takes: the selection, or the caret's line with its
    /// break, which is the window's rule and Notepad++'s before it.
    fn copy_source(&self) -> String {
        let editor = &self.tabs[self.active].editor;
        let selected = editor.selected_text();
        if !selected.is_empty() {
            return selected;
        }
        editor.line_with_break(editor.caret_line())
    }

    /// The sentence a copy or a cut leaves on the bar.
    ///
    /// What was taken, and how much of it. The window says nothing here, having
    /// a clipboard it can trust; the escape this shell writes is one the
    /// terminal may ignore, so the words name what left and leave the promise
    /// out.
    fn took_said(verb: &str, selected: bool, text: &str) -> String {
        if !selected {
            return format!("{verb} the line");
        }
        let count = text.chars().count();
        let plural = if count == 1 { "character" } else { "characters" };
        format!("{verb} {count} {plural}")
    }

    /// The sentence a binary copy or cut leaves on the bar.
    ///
    /// The count is bytes and the set is named, because those are the two
    /// things that make the row worth having beside a plain copy: a selection
    /// of four characters is eight bytes in UTF-16 and four in a code page,
    /// and the reader is owed the number that left.
    fn took_bytes_said(cut: bool, bytes: &[u8], encoding: &str) -> String {
        let verb = if cut { "Cut" } else { "Copied" };
        let count = bytes.len();
        let plural = if count == 1 { "byte" } else { "bytes" };
        format!("{verb} {count} {plural} of {encoding}")
    }

    /// Deletes every selection as one step, and records it.
    ///
    /// Silent, as the window's own delete is: the text going is the message.
    fn delete_the_selection(&mut self) {
        let line = self.editor().caret_line();
        if !self.editor().delete_all_selections() {
            return;
        }
        self.record(Recorded::DeleteSelection);
        self.refresh_from(line);
    }

    /// The bar at the bottom: where the file is, and where the caret is in it.
    fn draw_status(&self, grid: &mut Grid, row: usize, width: usize) {
        for column in 0..width {
            grid.put(row, column, ' ', Tone::StatusBar);
        }
        let mut left = self.tabs[self.active]
            .editor
            .doc
            .path()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "[No Name]".to_string());
        if self.tab().editor.doc.is_dirty() {
            left.push_str(" [+]");
        }
        let tone = match &self.message {
            Some(message) => {
                left = message.text.clone();
                if message.alert {
                    Tone::Alert
                } else {
                    Tone::StatusBar
                }
            }
            None => Tone::StatusBar,
        };
        let line = self.tab().editor.caret_line() + 1;
        let column = self.tab().editor.caret_column() + 1;
        // The recording indicator, in the window's words and in front of the
        // labels the window puts after it: a recording is the one state the bar
        // has to announce, because nothing else on the screen shows it.
        let rec = if self.recorder.is_recording() {
            format!("REC {}  ", self.recorder.len())
        } else {
            String::new()
        };
        // The plugin's slot stands in front of the recording marker: a plugin
        // that has said something is answering a question the reader asked, and
        // a recording is a state the bar has to show -- so the one that is
        // harder to find elsewhere keeps the leftmost cell.
        let plugin = match &self.plugin_field {
            Some(text) => format!("{text}  "),
            None => String::new(),
        };
        let right = format!(
            "{plugin}{rec}Ln {}, Col {}  {}  {} ",
            line,
            column,
            self.tab().editor.doc.encoding().name(),
            self.tab().editor.doc.eol().name()
        );
        let start = width.saturating_sub(right.chars().count());
        // The half on the left gives way to the half on the right: a narrow
        // window cuts the path rather than the line and column, which are the
        // two numbers a reader is looking at while typing.
        if left.chars().count() >= start {
            left = left.chars().take(start.saturating_sub(1)).collect();
        }
        grid.text(row, 0, &left, tone);
        grid.text(row, start, &right, Tone::StatusBar);
    }
}

/// Where a character leaves the display column.
///
/// A tab is a jump to the next tab stop rather than a character, so the width it
/// jumps by is the one the preferences dialog holds -- the same setting the
/// windowed editor passes to its own view, and the same default of four.
/// The file's own name, or its whole path when it has no name.
///
/// The status row is one line, and a path is most of it: what a reader looking
/// at `loading` wants to know is which file, and the file's name is that.
fn path_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

/// The status line while a file is still arriving: `big.txt: loading 12 of 52 MB`.
fn loading_line(opening: &nn_core::opening::Opening) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let (read, total) = opening.progress();
    format!(
        "{}: loading {:.0} of {:.0} MB",
        path_name(opening.path()),
        read as f64 / MB,
        total as f64 / MB
    )
}

fn advance(column: usize, ch: char, tab_width: u16) -> usize {
    if ch == '\t' {
        let stop = usize::from(tab_width).max(1);
        (column / stop + 1) * stop
    } else {
        column + ch.width().unwrap_or(1)
    }
}

/// What the strip calls a document: its file name, or `[No Name]` for one that
/// has never been written.
///
/// The window's strip says `new` for such a document, which is the core's own
/// word for it; the terminal's bar has said `[No Name]` since its first frame, and
/// one screen calling one document two things is worse than either word. For a
/// document that has a file the two agree, because `display_name` is where the
/// window got the name as well.
fn strip_name(doc: &Document) -> String {
    if doc.path().is_none() {
        return "[No Name]".to_string();
    }
    doc.display_name()
}

/// The mark a pinned tab wears, in the cell before its name.
///
/// The window draws a pin at the left edge of the title, and a terminal has one
/// cell there. `^` rather than `*`, because `*` after a name is already unsaved
/// work and a reader has to be able to tell the two apart at a glance -- which is
/// the same reason `*` and `!` are two marks rather than one.
fn pin_mark(pinned: bool) -> &'static str {
    if pinned {
        "^"
    } else {
        ""
    }
}

/// The two marks the window's strip puts after a tab's name.
///
/// `*` is unsaved work and `!` is a file that changed underneath it, as the
/// window's own `title` has them: two marks because they mean different things,
/// and a reader has to be able to tell them apart at a glance. Written once here
/// because the strip and the document list both show the same tab.
fn tab_marks(doc: &Document) -> String {
    let mut marks = String::new();
    if doc.is_dirty() {
        marks.push('*');
    }
    if doc.has_disk_conflict() {
        marks.push('!');
    }
    marks
}

/// The user-defined languages, read from beside the settings.
///
/// A missing file is not an error: most installations have none, and the Language
/// menu then shows only its built-in rows. The reader and the writer are
/// `nn_core`'s, so this shell and the window read the same format -- which is
/// Notepad++'s, so a language defined there can be dropped in and one defined
/// here can be taken back.
fn load_langs() -> UdlSet {
    let Some(dir) = nn_core::paths::config_app_dir() else {
        return UdlSet::new();
    };
    // The single document and the folder of one-per-language, from the reader
    // the window uses: a language installed in either front-end is one the
    // other draws.
    nn_shared::udlfiles::load(&dir)
}

/// Writes the languages back beside the settings.
///
/// Only an import writes them here: a language is defined by editing the file,
/// which the `Define your language` row opens, and a second writer would be a
/// second way to say the same thing.
fn save_langs(langs: &UdlSet) {
    let Some(dir) = nn_core::paths::config_app_dir() else {
        return;
    };
    nn_shared::udlfiles::save(&dir, langs);
}

/// The lexer for a language choice.
///
/// The window's own mapping, including its fallbacks: a built-in index past the
/// end of the table, and a user-defined index past the end of the set, both give
/// the C-like lexer rather than a panic. A language can disappear when a
/// configuration is imported, and a tab pointing at it should lose its colours
/// rather than take the shell down.
/// What this shell does when a command from the shared table is run.
///
/// The two shells answer these through their own operations rather than in the
/// match, so the shared table stays a table of *what happens* and each program
/// decides *where*. Nothing here draws: the terminal's own drawing and its redraw
/// flag stay in [`App::run`].
///
/// Where a method here has the same name as one of the shell's own, the call goes
/// through the type -- `App::toggle_wrap(self)` -- although a method call would
/// resolve to the shell's own anyway, because a body that reads as a call to
/// itself is a stack overflow waiting for the next edit.
impl nn_shared::host::Host for App {
    fn find_previous(&mut self) {
        self.search_step(false);
    }

    fn new_document(&mut self) {
        App::new_document(self);
    }

    fn open_document(&mut self) {
        let start = self.start_directory();
        // An empty answer is a shell that has not opened a file yet: the box
        // opens on the working directory, which is where the window's own
        // browser falls back to as well.
        let dir = if start.is_empty() {
            std::env::current_dir().unwrap_or_default()
        } else {
            PathBuf::from(start)
        };
        self.browser.open_files(&dir);
    }

    fn save_document(&mut self) {
        self.save();
    }

    fn save_document_as(&mut self) {
        let start = match self.tab().editor.doc.path() {
            Some(path) => path.display().to_string(),
            None => self.start_directory(),
        };
        self.prompt.open_with(PromptKind::SaveAs, &start);
    }

    fn close_document(&mut self) {
        App::close_document(self);
    }

    fn close_all_documents(&mut self) {
        self.close_all();
    }

    fn reload_document(&mut self) {
        self.reload();
    }

    fn next_document(&mut self) {
        self.cycle_document(true);
    }

    fn previous_document(&mut self) {
        self.cycle_document(false);
    }

    fn open_recent(&mut self, index: usize) {
        if let Some(path) = self.session.recent.get(index).cloned() {
            self.open_path(&path.display().to_string());
        }
    }

    fn clear_recent(&mut self) {
        self.session.recent.clear();
        self.rebuild_menus();
        self.say("the recent list is empty", false);
    }

    fn restore_recent(&mut self) {
        // The newest entry no tab holds, for the window's reason: a row that
        // switched to a tab already in front would be a row that did nothing.
        let next = self
            .session
            .recent
            .iter()
            .find(|path| !self.has_tab(path.as_path()))
            .cloned();
        match next {
            Some(path) => self.open_path(&path.display().to_string()),
            None => self.say("every recent file is open", false),
        }
    }

    fn open_all_recent(&mut self) {
        let paths: Vec<PathBuf> = self
            .session
            .recent
            .iter()
            .filter(|path| !self.has_tab(path.as_path()))
            .cloned()
            .collect();
        let count = paths.len();
        for path in paths {
            self.open_path(&path.display().to_string());
        }
        // One line for the row, not one per file: twenty tabs appearing and
        // twenty sentences to read would bury each other.
        let said = match count {
            0 => "every recent file is open".to_string(),
            1 => "opened 1 recent file".to_string(),
            n => format!("opened {n} recent files"),
        };
        self.say(&said, false);
    }

    fn toggle_wrap(&mut self) {
        App::toggle_wrap(self);
    }

    fn split_pane(&mut self, split: nn_shared::host::Split) {
        let wanted = match split {
            nn_shared::host::Split::Vertical => Split::Vertical,
            nn_shared::host::Split::Horizontal => Split::Horizontal,
        };
        self.split_window(wanted);
    }

    fn unsplit_pane(&mut self) {
        self.unsplit();
    }

    fn rotate_split(&mut self) {
        App::rotate_split(self);
    }

    fn move_to_other_pane(&mut self) {
        self.move_to_other();
    }

    fn clone_to_other_pane(&mut self) {
        self.clone_to_other();
    }

    fn focus_other_pane(&mut self) {
        self.focus_other();
    }

    fn goto_brace(&mut self) {
        App::goto_brace(self);
    }

    fn select_between_braces(&mut self) {
        App::select_between_braces(self);
    }

    fn begin_end_select(&mut self) {
        App::begin_end_select(self);
    }

    fn open_find(&mut self) {
        self.find.open(&self.tabs[self.active].editor);
    }

    fn open_replace(&mut self) {
        self.find.open_replace(&self.tabs[self.active].editor);
    }

    fn find_next(&mut self) {
        self.search_step(true);
    }

    fn find_in_files(&mut self) {
        self.prompt.open(PromptKind::FindInFiles);
    }

    fn replace_in_files(&mut self) {
        self.prompt.open(PromptKind::ReplaceInFiles);
    }

    fn show_search_results(&mut self) {
        self.search_results_window();
    }

    fn next_result(&mut self) {
        self.step_hit(true);
    }

    fn previous_result(&mut self) {
        self.step_hit(false);
    }

    fn copy_result(&mut self) {
        App::copy_result(self);
    }

    fn copy_all_results(&mut self) {
        App::copy_all_results(self);
    }

    fn find_in_results(&mut self) {
        App::find_in_results(self);
    }

    fn replace_result(&mut self) {
        App::replace_result(self);
    }

    fn toggle_function_list(&mut self) {
        App::toggle_function_list(self);
    }

    fn toggle_folder_workspace(&mut self) {
        self.toggle_workspace();
    }

    fn open_folder_as_workspace(&mut self) {
        self.browser.open_folder(&self.workspace_root());
    }

    fn open_completion(&mut self, mode: CompletionMode) {
        App::open_completion(self, mode);
    }

    fn toggle_parameter_hint(&mut self) {
        if self.hint.is_open() {
            self.hint.close();
        } else {
            self.follow_hint();
        }
    }

    fn next_parameter(&mut self) {
        self.hint.step(1);
    }

    fn previous_parameter(&mut self) {
        self.hint.step(-1);
    }

    fn toggle_recording(&mut self) {
        App::toggle_recording(self);
    }

    fn stop_recording(&mut self) {
        App::stop_recording(self);
    }

    fn play_macro(&mut self) {
        App::play_macro(self);
    }

    /// Asks which macro, then how often.
    ///
    /// Two prompts rather than one line with a grammar: the reference's dialog is
    /// a dropdown and a count, and a user who has one macro in mind answers the
    /// first question with `0` and never learns there was a second thing to name.
    fn ask_macro_repeat(&mut self) {
        self.pending_macro = None;
        self.prompt.open(PromptKind::MacroChoice);
    }

    fn toggle_bookmark(&mut self) {
        let line = self.editor().caret_line();
        self.tab_mut().editor.doc.toggle_bookmark(line);
    }

    fn next_bookmark(&mut self) {
        self.step_bookmark(true);
    }

    fn previous_bookmark(&mut self) {
        self.step_bookmark(false);
    }

    fn clear_bookmarks(&mut self) {
        self.tab_mut().editor.doc.clear_bookmarks();
    }

    fn bookmark_lines(&mut self, command: Lines) {
        let doc = &self.tab().editor.doc;
        let marked = marks::marked(doc);
        if marked.is_empty() && command != Lines::Inverse {
            self.say(marks::none(), true);
            return;
        }
        let count = marked.len();
        match command {
            // The text leaves as the escape the loop writes, and a terminal may
            // ignore it, so the sentence names what was taken rather than
            // promising a paste that works everywhere -- which is what `Copy
            // Path` says too.
            Lines::Copy | Lines::Cut => {
                let text = marks::text_of(&self.tab().editor.doc, &marked);
                self.copy(text);
                let verb = if command == Lines::Cut {
                    "Cut"
                } else {
                    "Copied"
                };
                let said = format!("{verb} {count} bookmarked line(s)");
                if command == Lines::Cut {
                    let edits = marks::removal_edits(&self.tab().editor.doc, &marked);
                    self.edit(|ed| {
                        ed.replace_ranges(&edits);
                        true
                    });
                }
                self.say(&said, false);
            }
            // The one row the terminal cannot answer: `OSC 52` carries text out
            // and a terminal does not answer a question about what it holds, so a
            // paste has to come from the terminal's own paste key, which types
            // the block into the program.
            Lines::Paste => {
                self.say(
                    "paste to bookmarked lines: the terminal's own paste key, usually Ctrl+Shift+V",
                    false,
                );
            }
            Lines::Remove => {
                let edits = marks::removal_edits(&self.tab().editor.doc, &marked);
                self.edit(|ed| {
                    ed.replace_ranges(&edits);
                    true
                });
                let said = format!("Removed {count} bookmarked line(s)");
                self.say(&said, false);
            }
            Lines::RemoveUnmarked => {
                let drop = marks::others(&self.tab().editor.doc, &marked);
                let edits = marks::removal_edits(&self.tab().editor.doc, &drop);
                self.edit(|ed| {
                    ed.replace_ranges(&edits);
                    true
                });
                // The count is the lines that were kept rather than the lines
                // that went: the document's last line is an empty one with no
                // break, and a number that counted it would be a number the reader
                // could not find on the screen.
                let said = format!("Kept {count} bookmarked line(s)");
                self.say(&said, false);
            }
            Lines::Inverse => {
                let lines = self.tab().editor.doc.len_lines();
                for line in 0..lines {
                    self.tab_mut().editor.doc.toggle_bookmark(line);
                }
                let now = marks::marked(&self.tab().editor.doc).len();
                let said = format!("{now} of {lines} line(s) bookmarked");
                self.say(&said, false);
            }
        }
    }

    fn fold_all(&mut self) {
        self.fold_with(Document::fold_all);
    }

    fn unfold_all(&mut self) {
        self.fold_with(Document::unfold_all);
    }

    fn toggle_fold(&mut self) {
        let line = self.editor().caret_line();
        self.fold_with(|doc| doc.toggle_fold(line));
    }

    fn fold_current_level(&mut self, fold: bool) {
        let caret_line = self.editor().caret_line();
        let depth = self.editor().doc.fold_depth(caret_line);
        let mut changed = 0usize;
        self.fold_with(|doc| {
            for line in 0..doc.len_lines() {
                if doc.fold_depth(line) != depth {
                    continue;
                }
                if fold {
                    if doc.is_foldable(line) && !doc.is_folded(line) {
                        doc.fold(line);
                        changed += 1;
                    }
                } else if doc.is_folded(line) {
                    doc.unfold(line);
                    changed += 1;
                }
            }
        });
        let text = nn_shared::host::folded_at_level(fold, changed, depth);
        self.say(&text, false);
    }

    fn fold_to_level(&mut self, level: u16, fold: bool) {
        self.fold_with(|doc| {
            if fold {
                doc.fold_to_level(level);
            } else {
                doc.unfold_to_level(level);
            }
        });
        let text = nn_shared::host::folded_to_level(fold, level);
        self.say(&text, false);
    }

    fn hide_lines(&mut self) {
        let hidden = self.editor().hide_selected_lines();
        self.refresh_from(0);
        let text = nn_shared::host::hidden_blocks(hidden);
        self.say(&text, false);
    }

    fn set_eol(&mut self, eol: EolMode) {
        self.tab_mut().editor.doc.set_eol(eol);
        let text = nn_shared::host::eol_changed(eol);
        self.say(text, false);
    }

    fn reinterpret(&mut self, encoding: Encoding) {
        // The window's rule, and its reason: a file that is saved and unchanged is
        // read again under the new assumption, while a buffer with edits keeps them
        // and only records the encoding for the next save. The text is re-lexed and
        // re-folded afterwards, because every style in it may now be of a different
        // character.
        let tab = &mut self.tabs[self.active];
        let message = if tab.editor.doc.path().is_some() && !tab.editor.doc.is_dirty() {
            match tab.editor.doc.reload_as(encoding) {
                Ok(()) => {
                    if !tab.editor.is_large() {
                        tab.highlighter.highlight_all(&mut tab.editor.doc);
                        tab.folder.apply(&mut tab.editor.doc);
                    }
                    let caret = tab.editor.caret();
                    tab.editor.set_caret(caret);
                    nn_shared::host::reinterpreted(encoding)
                }
                Err(error) => nn_shared::host::reinterpret_failed(&error.to_string()),
            }
        } else {
            tab.editor.doc.set_encoding(encoding);
            nn_shared::host::encoding_pending(encoding)
        };
        self.say(&message, false);
    }

    fn convert_encoding(&mut self, encoding: Encoding) {
        self.tab_mut().editor.doc.set_encoding(encoding);
        let text = nn_shared::host::encoding_converted(encoding);
        self.say(&text, false);
    }

    /// Saves every named document, asking first when the preference says so.
    ///
    /// The window's `save_all`, with the window's question: `Yes` writes, `No`
    /// writes nothing this time and asks again on the next press, `Always Yes`
    /// writes and clears the preference that asked.
    fn save_all(&mut self) {
        if self.settings.save_all_confirm {
            let question = self.tr(nn_shared::host::SAVE_ALL_QUESTION);
            let answers: Vec<String> = nn_shared::host::SAVE_ALL_ANSWERS
                .iter()
                .map(|answer| self.tr(answer))
                .collect();
            let answers: Vec<&str> = answers.iter().map(String::as_str).collect();
            self.confirm.ask(&question, &answers);
            self.pending_save_all = true;
            return;
        }
        self.save_all_now();
    }

    fn pin_tab(&mut self) {
        let pinned = !self.tab().pinned;
        self.tab_mut().pinned = pinned;
        if pinned {
            let tab = self.tabs.remove(self.active);
            // After the last pinned tab, so pinning twice keeps the order they
            // were pinned in.
            let at = self.tabs.iter().take_while(|tab| tab.pinned).count();
            self.tabs.insert(at, tab);
            self.active = at;
        }
        let title = strip_name(&self.editor().doc);
        let text = nn_shared::host::pin_state(pinned, &title);
        self.say(&text, false);
    }

    fn close_tabs(&mut self, keep: KeepTabs) {
        App::close_tabs(self, keep);
    }

    fn open_preferences(&mut self) {
        // The two per-language rows are about the language of the document in
        // front, which is the one the reader is looking at.
        let name = self.tab().language.name(&self.langs);
        self.prefs.set_language(Some(&name));
        self.prefs.open();
    }

    fn open_styles(&mut self) {
        // The document in front's language picks the table the box opens on,
        // when the set names one -- the window's dialog does the same.
        let language = self.tab().language.name(&self.langs);
        self.styles
            .open(self.stylers.clone(), Some(&language));
    }

    fn toggle_playground(&mut self) {
        App::toggle_playground(self);
    }

    fn open_plugin_manager(&mut self) {
        self.plugins.open();
    }

    fn reload_plugins(&mut self) {
        App::reload_plugins(self);
    }

    fn run_plugin(&mut self, plugin: usize, command: usize) {
        App::run_plugin(self, plugin, command);
    }

    fn undo(&mut self) {
        // Three of the commands below have a step the recorder can write down, and
        // the step is recorded here rather than where the chord is read: a macro
        // recorded with the chords then replays what happened, not what the keys
        // spelled.
        self.record(Recorded::Undo);
        if self.editor().undo() {
            self.refresh_all();
        }
    }

    fn redo(&mut self) {
        self.record(Recorded::Redo);
        if self.editor().redo() {
            self.refresh_all();
        }
    }

    fn select_all(&mut self) {
        self.record(Recorded::SelectAll);
        self.editor().select_all();
    }

    fn select_line(&mut self) {
        self.editor().select_line();
    }

    fn duplicate_line(&mut self) {
        self.edit(|ed| ed.duplicate_lines());
    }

    fn move_line_up(&mut self) {
        self.edit(|ed| ed.move_lines(true));
    }

    fn move_line_down(&mut self) {
        self.edit(|ed| ed.move_lines(false));
    }

    fn delete_line(&mut self) {
        self.edit(|ed| ed.delete_lines());
    }

    fn go_to_line(&mut self) {
        self.prompt.open(PromptKind::GotoLine);
    }

    fn toggle_read_only(&mut self) {
        // Delivered after the flip, so a handler that asks the document whether
        // it is read-only hears the new answer.
        self.notify_plugins(Notify::ReadOnlyChanged);
        let next = !self.editor().doc.is_read_only();
        App::apply_read_only(self, ReadScope::Current, next);
        let text = nn_shared::host::read_only_toggled(next);
        self.say(text, false);
    }

    fn set_read_only(&mut self, scope: ReadScope, read_only: bool) {
        App::apply_read_only(self, scope, read_only);
        let text = nn_shared::host::read_only_set(scope, read_only);
        self.say(text, false);
    }

    fn toggle_monitoring(&mut self) {
        App::toggle_monitoring(self);
    }

    fn document_list(&mut self) {
        App::document_list(self);
    }

    fn windows_list(&mut self) {
        // A terminal has no caret to hang a list from, so `Window > Windows...`
        // opens the panel: one list, asked for from two rows.
        App::document_list(self);
    }

    fn focus_document(&mut self, index: usize) {
        App::focus_document(self, index);
    }

    fn goto_tab(&mut self, at: TabAt) {
        let index = match at {
            TabAt::Index(index) => index,
            TabAt::First => 0,
            TabAt::Last => self.tabs.len().saturating_sub(1),
        };
        // The same landing as a pick from the document list, and the same
        // sentence: `2nd Tab` and the second row of that list are one act.
        App::focus_document(self, index);
    }

    fn move_tab(&mut self, to: TabMove) {
        self.notify_plugins(Notify::DocOrderChanged);
        let count = self.tabs.len();
        if count <= 1 {
            self.say("only one document is open", true);
            return;
        }
        let last = count - 1;
        let target = match to {
            TabMove::Start => 0,
            TabMove::End => last,
            TabMove::Forward => (self.active + 1).min(last),
            TabMove::Backward => self.active.saturating_sub(1),
        };
        // A row that cannot move the tab says so rather than answering nothing:
        // the end of the strip is where two of these four rows land on nothing.
        if target == self.active {
            let end = match to {
                TabMove::Start | TabMove::Backward => "first",
                TabMove::End | TabMove::Forward => "last",
            };
            let said = format!("the tab is already {end}");
            self.say(&said, true);
            return;
        }
        let tab = self.tabs.remove(self.active);
        let name = strip_name(&tab.editor.doc);
        self.tabs.insert(target, tab);
        self.active = target;
        let said = format!("moved {name} to {}/{count}", target + 1);
        self.say(&said, false);
    }

    fn colour_tab(&mut self, colour: TabColour) {
        self.tab_mut().colour = colour;
        let text = nn_shared::host::tab_colour(colour);
        self.say(&text, false);
    }

    fn sort_windows(&mut self, sort: WindowSort) {
        let active = self.active;
        let order = {
            let windows: Vec<nn_shared::windoworder::Window<'_>> = self
                .tabs
                .iter()
                .map(|tab| {
                    let path = tab.editor.doc.path();
                    nn_shared::windoworder::Window {
                        title: strip_name(&tab.editor.doc),
                        path,
                        chars: tab.editor.doc.len_chars(),
                        modified: path.and_then(nn_shared::windoworder::modified_seconds),
                    }
                })
                .collect();
            nn_shared::windoworder::order(sort, &windows)
        };
        // The one rule of the strip a sort may not break: a pinned tab stays in
        // front. `pin_tab` inserts the next pin after the pinned ones, so a
        // pinned tab sent to the middle would leave that insertion in the middle
        // of the strip too. Both groups are in the order the key asked for.
        let (pinned, rest): (Vec<usize>, Vec<usize>) = order
            .into_iter()
            .partition(|&index| self.tabs[index].pinned);
        let order: Vec<usize> = pinned.into_iter().chain(rest).collect();
        // Taken out and put back rather than cloned, for the window's reason: a
        // `Tab` owns an editor, a highlighter and a fold tree.
        let mut slots: Vec<Option<Tab>> = self.tabs.drain(..).map(Some).collect();
        self.tabs = order
            .iter()
            .filter_map(|&index| slots.get_mut(index).and_then(Option::take))
            .collect();
        self.active = order.iter().position(|&index| index == active).unwrap_or(0);
        let said = format!("sorted by {}", sort.label());
        self.say(&said, false);
    }

    fn recent_document(&mut self) {
        self.cycle_document(false);
    }

    fn about(&mut self) {
        App::about(self);
    }

    fn check_for_updates(&mut self) {
        self.start_update_check();
    }

    fn text_command(&mut self, action: Action) {
        App::text_command(self, action);
    }
    fn motion(&mut self, step: nn_shared::motions::Step) {
        // The five rows that scroll the view are the window's, and say so.
        if let Some(reason) = crate::refusal::why_motion(step) {
            let said = format!("{}: {reason}", step.label());
            self.say(&said, true);
            return;
        }
        // The six that move the caret are the calculation `motions` owns, run
        // over this shell's own editor: a paragraph, a word part, a transposed
        // line, a form feed. The row count is the frame's, and the six ignore it.
        let rows = self.view_rows.max(1);
        if matches!(
            nn_shared::motions::apply(self.editor(), step, rows),
            nn_shared::motions::Effect::Done
        ) {
            self.refresh_all();
        }
    }
    fn own(&mut self, action: Action) {
        match action {
            // A row of `Settings > Theme`. The window's answer to the same
            // command, in the terminal's words: the choice is written into the
            // settings, the palette is resolved again from it, and the file is
            // saved, because closing the program is the only thing that happens
            // between one run and the next. A theme already in force is not an
            // edit, so the file is left alone -- but the sentence is said either
            // way, since a press that changed nothing is still a press.
            Action::Theme(index) => {
                let Some(row) = nn_shared::themes::rows().get(index).cloned() else {
                    return;
                };
                let in_force = row.in_force(
                    self.settings.theme,
                    self.settings.theme_path.as_deref(),
                );
                // A file has to be read before it is recorded: one that will
                // not parse would leave the screen on the theme it was already
                // drawing while the settings named a theme that never appears,
                // and the next start would be wrong in the same silence.
                if !in_force {
                    if let Some(path) = row.path() {
                        if let Err(reason) = nn_shared::theme::read_stylers(path) {
                            self.say(&reason, true);
                            return;
                        }
                    }
                    match row.choice() {
                        Some(choice) => {
                            self.settings.theme = choice;
                            // The file goes: it wins over the palette, so a
                            // built-in picked while one was in force would
                            // otherwise change nothing on screen.
                            self.settings.theme_path = None;
                        }
                        None => self.settings.theme_path = row.stored_path(),
                    }
                    self.apply_theme();
                    self.apply_saved_theme();
                    self.settings.save();
                }
                let said = format!("theme: {}", row.label());
                self.say(&said, false);
            }
            // The window's `Ctrl+Alt+T`, by brightness rather than by identity:
            // the theme in force may be one of the imported ones, which is
            // neither of the two built-ins, and a toggle that did nothing there
            // would be the one chord a reader stops trusting.
            Action::ToggleTheme => {
                let next = if self.theme.background.luminance() < 128 {
                    nn_shared::theme::ThemeChoice::Light
                } else {
                    nn_shared::theme::ThemeChoice::Dark
                };
                self.settings.theme = next;
                self.apply_theme();
                let said = format!("theme: {}", next.label());
                self.say(&said, false);
            }
            // `Ctrl+Alt+D`: the window's own stamp, from the one function that
            // writes it, so the two front-ends paste the same shape of date.
            Action::InsertDateTime => {
                let stamp = nn_core::local_stamp(nn_core::now_secs());
                let line = self.editor().caret_line();
                self.record(Recorded::Insert(stamp.clone()));
                self.editor().insert(&stamp);
                self.refresh_from(line);
                let said = format!("inserted {stamp}");
                self.say(&said, false);
            }
            // `Ctrl+Alt+I`, which the window answers with a bar that searches as
            // the query is typed. The find bar is that bar: it refreshes on every
            // keystroke, so opening it and typing is the search.
            Action::IncrementalSearch => self.open_find(),
            // The four selection searches. They step from what is selected and
            // ask no bar, so the rule they wrap by is `nn_core::next_match` --
            // the same function the window's rows use, which is why the two
            // front-ends land on the same hit.
            Action::SelectAndFindNext => self.select_and_find(true),
            Action::SelectAndFindPrev => self.select_and_find(false),
            // The window's two listing buttons, which a terminal reaches from
            // the Search menu instead: the bar's row is spent on the marks and
            // a menu row costs nothing until it is opened.
            Action::FindAll => self.find_all_in_document(),
            Action::FindAllOpened => self.find_all_in_opened_documents(),
            Action::CopyResult => self.copy_result(),
            Action::CopyAllResults => self.copy_all_results(),
            Action::FindInResults => self.find_in_results(),
            Action::ReplaceResult => self.replace_result(),
            Action::VolatileFindNext => self.volatile_find(true),
            Action::VolatileFindPrev => self.volatile_find(false),
            // The window's `F12`, less the parts a terminal has not got: there is
            // no toolbar here, so the menu bar, the strip and the status row are
            // the whole of the furniture, and the mode takes all three. The
            // sentence is the window's own, because it says the same thing about
            // the same mode -- the way out is the key that came in.
            Action::DistractionFree => {
                self.distraction_free = !self.distraction_free;
                let text = if self.distraction_free {
                    "Distraction Free Mode"
                } else {
                    "Normal mode"
                };
                self.say(text, false);
            }
            // The three Show Symbol rows that only change how a line is drawn, and
            // that a terminal can draw: a space, a tab, the end of a line, and a
            // rule at each level of indentation. Picking one is the whole edit, as
            // it is in the window, and the line below the text says which way it
            // went -- the window leaves a tick in the menu and a terminal has no
            // tick to leave.
            Action::ShowWhitespace => {
                self.show_whitespace = !self.show_whitespace;
                let on = self.show_whitespace;
                self.mark_said("space and tab marks", on);
            }
            Action::ShowEol => {
                self.show_eol = !self.show_eol;
                let on = self.show_eol;
                self.mark_said("end-of-line marks", on);
            }
            Action::ShowIndentGuides => {
                self.show_indent_guides = !self.show_indent_guides;
                let on = self.show_indent_guides;
                self.mark_said("indent guides", on);
            }
            // The character grid, which the window floats over the text and this
            // shell draws as a box in the middle of the screen: the same 256
            // cells, the same rule about the control characters, and the same
            // readout. It is a palette in both, so the sentence says which way it
            // went rather than pretending a mode changed.
            Action::CharPanel => {
                self.charset.toggle();
                let said = if self.charset.is_open() {
                    "character grid open: arrows move, Enter inserts"
                } else {
                    "character grid closed"
                };
                self.say(said, false);
            }
            Action::ShowNonPrinting => {
                self.show_non_printing = !self.show_non_printing;
                let on = self.show_non_printing;
                self.mark_said("non-printing marks", on);
            }
            Action::ShowControlChars => {
                self.show_control_chars = !self.show_control_chars;
                let on = self.show_control_chars;
                self.mark_said("control-character marks", on);
            }
            Action::ShowWrapSymbol => {
                self.show_wrap_symbol = !self.show_wrap_symbol;
                let on = self.show_wrap_symbol;
                self.mark_said("wrap marks", on);
            }
            // "Show All Characters" is a command and not a sixth flag, as it is in
            // the window: it turns the five rows above on together, or all of them
            // off, so the menu cannot reach a state where "all" is on and one of
            // them is not.
            Action::ShowAllChars => {
                let on = !(self.show_whitespace
                    && self.show_eol
                    && self.show_indent_guides
                    && self.show_non_printing
                    && self.show_control_chars);
                self.show_whitespace = on;
                self.show_eol = on;
                self.show_indent_guides = on;
                self.show_non_printing = on;
                self.show_control_chars = on;
                self.mark_said("all character marks", on);
            }
            // The count is a sentence, and a sentence is what the line below the
            // text is for. The words are `nn-shared`'s, so the terminal counts what
            // the window counts.
            Action::Summary => {
                let times = match self.editor().doc.path() {
                    Some(path) => nn_shared::summary::Times::of(path),
                    None => nn_shared::summary::Times::default(),
                };
                let rows = nn_shared::summary::details(self.editor(), times);
                let mut lines: Vec<String> = Vec::new();
                for (label, value) in rows {
                    let label = self.tr(label);
                    lines.push(format!("{label}: {value}"));
                }
                let title = self.tr("Summary").to_string();
                self.about.show_sheet(&title, lines);
            }
            // One row that cycles rather than six that each set a colour, which
            // is the window's arrangement: the row's label names the colour the
            // tab is painted, so stepping it is the whole edit.
            Action::TabColour => {
                let colour = self.tab().colour.next();
                self.tab_mut().colour = colour;
                let text = nn_shared::host::tab_colour(colour);
                self.say(&text, false);
            }
            // The path goes to the clipboard the terminal shares, through the
            // escape the loop writes for it.
            Action::CopyPath => match self.tab().editor.doc.path() {
                Some(path) => {
                    let path = path.to_path_buf();
                    self.copy(path.display().to_string());
                    let text = nn_shared::host::copied(&path);
                    self.say(&text, false);
                }
                None => {
                    let text = nn_shared::host::no_file().to_string();
                    self.say(&text, false);
                }
            },
            // The four rows that hand a name or a path over. `nn_shared::paths`
            // composes what goes, so the bytes on the clipboard are the bytes the
            // window would have put there; what is left here is the terminal's
            // clipboard and the sentence.
            action @ (Action::CopyFilename | Action::CopyDirPath) => {
                let whole = matches!(action, Action::CopyDirPath);
                match self.tab().editor.doc.path().map(|path| path.to_path_buf()) {
                    Some(path) => {
                        let text = nn_shared::paths::one(&path, whole);
                        let said = nn_shared::host::copied_text(&text);
                        self.copy(text);
                        self.say(&said, false);
                    }
                    None => {
                        let text = nn_shared::host::no_file().to_string();
                        self.say(&text, false);
                    }
                }
            }
            // Every open document at once, one per line. A buffer that has no file
            // is skipped rather than named after its tab: the row promises a list
            // of files, and a name that is not one would be pasted somewhere and
            // found wrong there.
            action @ (Action::CopyAllFilenames | Action::CopyAllFilePaths) => {
                let whole = matches!(action, Action::CopyAllFilePaths);
                let paths = self.tabs.iter().filter_map(|tab| tab.editor.doc.path());
                let lines = nn_shared::paths::all(paths, whole);
                if lines.is_empty() {
                    let said = nn_shared::host::no_saved_files().to_string();
                    self.say(&said, false);
                } else {
                    let said = nn_shared::host::copied_files(lines.len());
                    self.copy(lines.join("\n"));
                    self.say(&said, false);
                }
            }
            // The history's ten rows. The window shows them as a popup at the
            // caret; this shell shows a box in the middle of the screen. A terminal
            // can write its clipboard and not read it, so the entries are the ones
            // this program put there -- the same list the window keeps, from
            // `nn_shared::clipboard`.
            Action::ClipboardHistory => {
                if self.history.is_empty() {
                    let said = nn_shared::host::nothing_copied_yet().to_string();
                    self.say(&said, false);
                } else {
                    self.picker.open();
                }
            }
            Action::PasteClipboard(index) => {
                if let Some(text) = self.history.get(index).map(str::to_string) {
                    self.paste(&text);
                }
            }
            // The Column Editor asks one question, as it does in the window: the
            // text, with `%d` for a number. The column is the caret's, and the
            // lines are the selection's, so the edit is `Editor::insert_column`
            // in both shells.
            Action::ColumnEditor => self.prompt.open(PromptKind::ColumnText),
            // `1 1 dec 0` is the prefill, so the grammar is on screen: first,
            // step, format, digits.
            Action::InsertNumber => {
                let spec = nn_core::Numbering::default().describe();
                self.prompt.open_with(PromptKind::NumberSpec, &spec);
            }
            // The mapper, which is the window's dialog with the same rows. A
            // terminal rebinds only what it can send, and the box says which keys
            // those are by refusing the rest.
            Action::ShortcutMapper => {
                let saved = nn_shared::shortcuts::saved_rows(
                    self.settings.macros.len(),
                    self.settings.runs.len(),
                );
                // A plugin's rows come last, and a chord given to one is kept by
                // the plugin's name and the command's, not by an index.
                let inventory: Vec<nn_shared::menu::PluginMenu> = self
                    .plugins
                    .inventory()
                    .into_iter()
                    .map(|plugin| nn_shared::menu::PluginMenu {
                        name: plugin.name,
                        enabled: plugin.enabled,
                        commands: plugin.commands,
                        checked: plugin.checked,
                    })
                    .collect();
                let plugins = nn_shared::menu::running_plugins(&inventory);
                self.shortcuts
                    .open_with(&self.settings.keymap, &saved, &plugins)
            }
            // The two rows that trade the keymap with Notepad++. The file's shape
            // is `nn_shared::nppshortcuts`', so what is here is the prompt and the
            // sentence: the same two in the window, from the same place.
            Action::ExportShortcuts => {
                let default = nn_core::paths::config_file("shortcuts.xml")
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                self.prompt.open_with(PromptKind::ExportShortcuts, &default);
            }
            Action::ValidateShortcuts => {
                self.prompt.open(PromptKind::ValidateShortcuts);
            }
            // A `stylers.xml` is read by `nn-shared`'s own parser, so what the
            // terminal owes is the question and the palette that follows it.
            Action::ImportTheme => self.prompt.open(PromptKind::ImportTheme),
            // A directory, or any of the three files inside it: the shared
            // reader takes either, so the field does not have to say which.
            Action::ImportNotepad => {
                self.prompt
                    .open_with(PromptKind::ImportNotepad, &nppconfig::default_dir())
            }
            // A file, so the field opens empty: a terminal has no file dialog to
            // start the reader in, and a guessed path would be a path to correct.
            Action::ImportPlugin => self.prompt.open(PromptKind::ImportPlugin),
            // Both fields open empty, for `ImportPlugin`'s reason: a terminal
            // has no file dialog, and a guessed path is a path to correct.
            Action::ImportLanguage => self.prompt.open(PromptKind::ImportLanguage),
            Action::ExportLanguage => {
                let name = match self.tabs.get(self.active).map(|tab| tab.language) {
                    Some(Language::Udl(index)) => self.langs.get(index).map(|udl| udl.name.clone()),
                    _ => None,
                };
                match name {
                    Some(name) => {
                        let suggested = format!("{name}.xml");
                        self.prompt
                            .open_with(PromptKind::ExportLanguage, &suggested)
                    }
                    None => self.say("The language in front is not a user-defined one", true),
                }
            }
            // The theme's own export: the field opens on the name the set is
            // kept under, because a terminal has no file dialog and a guessed
            // path is a path to correct.
            Action::ExportTheme => {
                let stem = nn_shared::styles::stem_or_default(&self.settings.style_set);
                let suggested = format!("{stem}.xml");
                self.prompt.open_with(PromptKind::ExportTheme, &suggested);
            }
            // The two session rows. The field opens on the file the editor
            // restores, because that is the one a reader means by "the session";
            // a path written elsewhere is typed over it.
            Action::LoadSession => {
                let default = Session::path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                self.prompt.open_with(PromptKind::LoadSession, &default);
            }
            Action::SaveSession => {
                let default = Session::path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                self.prompt.open_with(PromptKind::SaveSessionFile, &default);
            }
            // The three digest rows, from the one implementation of each, so a
            // digest computed in the terminal is the digest the window computes.
            // Generate asks for the text first, as the window's dialog does: an
            // empty answer is the document, which is what the row used to do
            // without asking.
            Action::HashGenerate(hash) => {
                self.pending_hash = Some(hash);
                self.prompt.open(PromptKind::HashText);
            }
            Action::HashToClipboard(hash) => self.hash_selection(hash),
            Action::HashFromFile(hash) => {
                self.pending_hash = Some(hash);
                self.prompt.open(PromptKind::HashFile);
            }
            // The two rows that ask a question with a one-word answer, and the
            // one that splits a block of lines: the answers are the window's,
            // from `nn_core::lines` for the split.
            Action::SplitLines => self.prompt.open_with(PromptKind::SplitLines, ","),
            Action::Rename => {
                let initial = self
                    .tab()
                    .editor
                    .doc
                    .path()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.prompt.open_with(PromptKind::Rename, &initial);
            }
            // The three stamp rows: the two fixed patterns the order box decides
            // and the one the Custom Date Time Format row holds, all read from
            // `nn-shared` so the window writes the same strings.
            Action::InsertDateTimeShort => {
                let pattern = nn_shared::stamp::short(self.settings.datetime_reverse);
                self.insert_stamp(pattern);
            }
            Action::InsertDateTimeLong => {
                let pattern = nn_shared::stamp::long(self.settings.datetime_reverse);
                self.insert_stamp(pattern);
            }
            Action::InsertDateTimeCustom => {
                let pattern = self.settings.datetime_pattern().to_string();
                self.insert_stamp(&pattern);
            }
            Action::InsertBlankAbove => self.insert_blank_line(true),
            Action::InsertBlankBelow => self.insert_blank_line(false),
            // The address a Search on Internet asks, kept in the settings file
            // so the next search uses it -- the window's own key in that file.
            Action::ChangeSearchEngine => {
                let engine = self.settings.search_engine.clone();
                self.prompt.open_with(PromptKind::SearchEngine, &engine);
            }
            // The two rows that open what the selection names, and the two that
            // edit it: the same functions the window's rows call.
            Action::OpenSelectedFile => self.open_selected(false),
            Action::OpenSelectedFolder => self.open_selected(true),
            Action::RedactSelection => self.redact_selection(),
            Action::FindCharInRange => self.prompt.open(PromptKind::FindChar),
            // Vertical scroll sync is a setting and a line in the frame; the
            // horizontal one has nothing to move, so it says why instead.
            Action::SyncScrollV => {
                self.settings.sync_scroll_v = !self.settings.sync_scroll_v;
                self.settings.save();
                let said = if self.settings.sync_scroll_v {
                    "Vertical scrolling: synchronized"
                } else {
                    "Vertical scrolling: independent"
                };
                self.say(said, false);
            }
            // The window's `Ctrl+Tab` chooser and its Document List are one list
            // here: a terminal has no pointer to hover a strip with, so the rows
            // are a list you walk and Enter switches to.
            Action::DocumentPeeker => App::document_list(self),
            // The four browser rows: the file's own `file:` address, handed to
            // the browser the row names. A buffer with no name has no address to
            // open, which is the window's refusal in the window's words.
            Action::ViewInBrowser(kind) => {
                match self.tab().editor.doc.path().map(Path::to_path_buf) {
                    Some(path) => {
                        let url = nn_shared::desktop::file_url(&path);
                        match nn_shared::desktop::open_url_with(kind.command(), &url) {
                            Ok(()) => {
                                let said = format!("{}: {url}", kind.label());
                                self.say(&said, false);
                            }
                            Err(error) => {
                                let said = nn_shared::host::cannot_open_browser(&error);
                                self.say(&said, true);
                            }
                        }
                    }
                    None => self.say(
                        "Save the file before viewing it in a browser",
                        false,
                    ),
                }
            }
            // The folder the user-defined languages live in, handed to the
            // desktop: a terminal has no file manager of its own, so the line
            // under the text says which folder was opened rather than leaving a
            // row that looks like a keystroke that did nothing.
            // The language editor: see `open_udl`.
            Action::DefineLanguage => self.open_udl(),
            Action::OpenUdlFolder => match nn_core::paths::config_app_dir() {
                Some(dir) => match nn_shared::desktop::open_path(&dir) {
                    Ok(()) => {
                        let said = format!("user defined languages: {}", dir.display());
                        self.say(&said, false);
                    }
                    Err(error) => {
                        let said = format!("cannot open {}: {error}", dir.display());
                        self.say(&said, true);
                    }
                },
                None => self.say("No configuration directory", false),
            },
            // The folder the Function List reads its definitions from, opened
            // through the same rule the window uses -- `nn_shared::symbols`
            // makes it and names it -- and said on the line under the text, for
            // the reason the row above is: a terminal has no file manager of
            // its own to show the reader what happened.
            Action::OpenFunctionListFolder => match nn_shared::symbols::definitions_folder() {
                Ok(dir) => match nn_shared::desktop::open_path(&dir) {
                    Ok(()) => {
                        let said = nn_shared::host::opened(&dir);
                        self.say(&said, false);
                    }
                    Err(error) => {
                        let said = nn_shared::host::cannot_open_folder(&error);
                        self.say(&said, true);
                    }
                },
                Err(reason) => self.say(&reason, true),
            },
            // The collection the window opens, at the address it opens: one
            // constant in `nn_shared::links` would be the second place to keep it
            // in step, and this row is one row.
            Action::UdlCollection => self.open_page(
                "https://github.com/notepad-plus-plus/userDefinedLanguages",
            ),
            // A step back or forward through the edits, which is what the
            // window's two rows do: `undo` and `redo` are the same stack.
            Action::ChangeNext => self.step_change(true),
            Action::ChangePrev => self.step_change(false),
            // The panel, which is the window's `Change History` row: the undo
            // stack of the active document, as a list a reader can pick from.
            Action::ChangeHistory => self.toggle_change_history(),
            Action::ClearChangeHistory => {
                self.editor().clear_history();
                self.refresh_all();
                self.say("Change history cleared", false);
            }
            // The two report rows. The window prints them to the terminal it was
            // started from; this shell has that terminal, so it cannot print into
            // it without writing over its own frame. The lines go to the
            // clipboard instead, which is where a bug report needs them, and the
            // bar says which of the two was taken.
            Action::CommandLineArgs => {
                let args: Vec<String> = std::env::args_os()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect();
                let mut lines = vec![format!("npp-tui: {} argument(s)", args.len())];
                for (index, arg) in args.iter().enumerate() {
                    lines.push(format!("  [{index}] {arg}"));
                }
                self.copy(lines.join("\n"));
                let said = format!("{} command line argument(s)", args.len());
                self.say(&said, false);
            }
            Action::DebugInfo => {
                let (installed, running) = self.plugins.counts();
                let lines = vec![
                    "Neko++ debug info".to_owned(),
                    format!("  version: {}", env!("CARGO_PKG_VERSION")),
                    format!("  target: {}", std::env::consts::ARCH),
                    format!("  os: {}", std::env::consts::OS),
                    format!("  config: {:?}", nn_core::paths::config_dir()),
                    format!("  documents: {}", self.tabs.len()),
                    format!("  plugins: {installed} ({running} running)"),
                    format!("  languages: {}", nn_core::LANGS.len()),
                    format!("  theme: {}", self.settings.theme.key()),
                    format!(
                        "  terminal: {}x{} cells, {} colour",
                        self.screen[0],
                        self.screen[1],
                        if self.playground_colour {
                            "per-cell"
                        } else {
                            "16"
                        }
                    ),
                ];
                self.copy(lines.join("\n"));
                self.say("Debug info copied to the clipboard", false);
            }
            // The placeholder row in an empty Plugins menu: the window draws it
            // and does nothing when it is pressed, and so does this shell.
            Action::NoOp => {}
            // The two rows that take text out, taking what the window takes:
            // the selection, or the caret's line. The text leaves as the escape
            // the loop writes, and a terminal may ignore it, so the sentence
            // names what was taken rather than promising a paste that works
            // everywhere -- the same reason `Copy Path` says where it went.
            Action::Copy | Action::Cut => {
                let cut = matches!(action, Action::Cut);
                let selected = !self.editor().selected_text().is_empty();
                let text = self.copy_source();
                if text.is_empty() {
                    let said = if cut {
                        "nothing to cut"
                    } else {
                        "nothing to copy"
                    };
                    self.say(said, true);
                } else {
                    let verb = if cut { "Cut" } else { "Copied" };
                    let said = App::took_said(verb, selected, &text);
                    self.copy(text);
                    // A cut takes the selection away too. With nothing selected
                    // the line is copied and stays where it is, which is what
                    // the window's cut does as well: there its delete has
                    // nothing to remove either.
                    if cut && selected {
                        self.delete_the_selection();
                    }
                    self.say(&said, false);
                }
            }
            // The same two rows in the file's own bytes. A terminal writes its
            // clipboard and cannot read it, but the escape it writes is base64
            // over bytes, so a Latin-1 or Shift-JIS selection travels unchanged:
            // the paste side is what this shell has no answer for. The encoding
            // is the document's, the same one a save would use, because that is
            // what "the file's own bytes" means.
            Action::CopyBinary | Action::CutBinary => {
                let cut = matches!(action, Action::CutBinary);
                let selected = !self.editor().selected_text().is_empty();
                let text = self.copy_source();
                if text.is_empty() {
                    let said = if cut {
                        "nothing to cut"
                    } else {
                        "nothing to copy"
                    };
                    self.say(said, true);
                } else {
                    let encoding = self.tab().editor.doc.encoding();
                    let bytes = nn_shared::clipboard::binary_bytes(&text, encoding);
                    let said = App::took_bytes_said(cut, &bytes, encoding.name());
                    self.copy_bytes(bytes);
                    if cut && selected {
                        self.delete_the_selection();
                    }
                    self.say(&said, false);
                }
            }
            // The Edit menu's `Delete`, which is the window's
            // `DeleteSelection`. The `Delete` key is not this row -- no chord
            // binds it, and the key itself deletes the character after the
            // caret, as it always has.
            Action::Delete => self.delete_the_selection(),
            // The clipboard can be written and not read: `OSC 52` carries
            // text one way, and the terminal that would answer a question about
            // its contents is not one a shell can count on. The terminal's own
            // paste key needs no answer -- it types the block into the program,
            // which takes it for text because of the markers around it -- so
            // the row says where that key is instead of doing nothing.
            Action::Paste => {
                self.say(
                    "paste: the terminal's own paste key, usually Ctrl+Shift+V",
                    false,
                );
            }
            // Extra carets, which the window grows with `Ctrl+Alt+Up` and
            // `Ctrl+Alt+Down`. The chords reach this shell too -- the modifier
            // travels inside the arrow's sequence, which is what pass 350 taught
            // `keys` and `chord_of` -- so these rows are the menu's way at the
            // same commands rather than the only way. The set grows from the
            // outside inwards, so the caret a press added last is the one the
            // next press takes away; `Shift` on top is that press. The sentence
            // counts what is on screen, because a reader who grew the set on a
            // short file is owed the reason it stopped growing.
            Action::AddCaretAbove | Action::AddCaretBelow => {
                let above = matches!(action, Action::AddCaretAbove);
                let editor = &mut self.tabs[self.active].editor;
                let added = if above {
                    editor.add_caret_above()
                } else {
                    editor.add_caret_below()
                };
                let count = editor.caret_count();
                let said = if added {
                    nn_shared::carets::counted(count)
                } else if above {
                    "no line above to put a caret on".to_string()
                } else {
                    "no line below to put a caret on".to_string()
                };
                self.say(&said, !added);
            }
            // The other half of the same set, which is the window's
            // `Ctrl+Click`-on-a-caret rule: the outer edge is the toggle that
            // press performs, because it is the caret the last press made.
            Action::RemoveCaretAbove | Action::RemoveCaretBelow => {
                let above = matches!(action, Action::RemoveCaretAbove);
                let outcome = nn_shared::carets::remove_outer(
                    &mut self.tabs[self.active].editor,
                    above,
                );
                let said = match outcome {
                    nn_shared::carets::Outcome::Caret(left) => nn_shared::carets::counted(left),
                    nn_shared::carets::Outcome::Last => nn_shared::host::one_caret_left().to_string(),
                };
                self.say(&said, !outcome.went());
            }
            // The multi-edit rows: every occurrence of the word under the caret,
            // one more at a time, skipping one, and taking the last one back.
            // Each row carries its own match mode, so the menu's three "Select
            // All" rows stay three different answers here, and the sentences are
            // `nn-shared`'s so the two shells count the same way.
            Action::MultiSelectAll(mode) => {
                let count = self
                    .editor()
                    .select_all_occurrences(mode.match_case, mode.whole_word);
                let said = nn_shared::host::occurrences_selected(count);
                self.say(&said, false);
            }
            Action::MultiSelectNext(mode) => {
                let added = self
                    .editor()
                    .select_next_occurrence(mode.match_case, mode.whole_word);
                let said = if added {
                    nn_shared::host::occurrence_added()
                } else {
                    nn_shared::host::no_further_occurrence()
                };
                self.say(said, !added);
            }
            // The window's skip is case-sensitive and not whole-word, and the
            // row carries no mode of its own: it is the one that steps over the
            // occurrence the reader does not want.
            Action::MultiSelectSkip => {
                let skipped = self.editor().skip_occurrence(true, false);
                let said = if skipped {
                    nn_shared::host::occurrence_skipped()
                } else {
                    nn_shared::host::no_further_occurrence()
                };
                self.say(said, !skipped);
            }
            // Column mode, which changes what `Shift` and an arrow mean rather
            // than doing anything to the text: the sentence is the only sign it
            // is on, as the mode itself is invisible until a selection is made.
            Action::ColumnMode => {
                self.column_mode = !self.column_mode;
                let said = if self.column_mode {
                    "Column mode on"
                } else {
                    "Column mode off"
                };
                self.say(said, false);
                // Leaving the mode takes the half-drawn rectangle with it: a
                // corner that outlived the mode would put a block on screen the
                // reader did not ask for the next time they held `Shift`.
                if !self.column_mode {
                    self.tab_mut().block_anchor = None;
                }
                self.apply_virtual_space();
            }
            // The Edit menu's "Begin/End Select in Column Mode": the first run
            // puts the corner down, the second reports the block it would make.
            // The window's row does not select either -- the rectangle is drawn
            // by `Shift` and an arrow -- and its words are the window's.
            Action::BeginEndSelectColumn => {
                let (line, column) = self.editor().caret_point();
                match self.tab().block_anchor {
                    None => {
                        self.tab_mut().block_anchor = Some((line, column));
                        self.say(
                            "column select from here: move, then run it again",
                            false,
                        );
                    }
                    Some((from_line, from_column)) => {
                        let said = format!(
                            "column block {}:{} to {}:{}",
                            from_line + 1,
                            from_column + 1,
                            line + 1,
                            column + 1
                        );
                        self.say(&said, false);
                    }
                }
            }
            Action::MultiSelectUndo => {
                let dropped = self.editor().undo_multi_select();
                let said = if dropped {
                    nn_shared::host::caret_dropped()
                } else {
                    nn_shared::host::one_caret_left()
                };
                self.say(said, !dropped);
            }
            // The Help menu's five page rows. A terminal opens a browser as
            // readily as a window does, and the address is the same one the
            // window would open because both ask `nn_shared::links`.
            action @ (Action::HomePage
            | Action::ProjectPage
            | Action::OnlineManual
            | Action::Forum
            | Action::License) => {
                if let Some(url) = nn_shared::links::page_of(action) {
                    self.open_page(url);
                }
            }
            // Handing the folder to the desktop is the window's own call, from
            // the crate that decides which program opens a folder.
            Action::OpenContainingFolder => {
                let dir = self
                    .tab()
                    .editor
                    .doc
                    .path()
                    .and_then(|path| path.parent())
                    .map(|path| path.to_path_buf());
                match dir {
                    Some(dir) => match nn_shared::desktop::open_path(&dir) {
                        Ok(()) => {
                            let text = nn_shared::host::opened(&dir);
                            self.say(&text, false);
                        }
                        Err(error) => {
                            let text = nn_shared::host::cannot_open_folder(&error);
                            self.say(&text, true);
                        }
                    },
                    None => {
                        let text = nn_shared::host::no_folder().to_string();
                        self.say(&text, false);
                    }
                }
            }
            // The Language menu: the row per entry in the table, and the one
            // row for nothing at all. The same rows the window offers, doing the
            // same thing -- the tab keeps the language until Save As re-derives
            // it from the name it was given.
            Action::Language(index) => {
                // The user-defined set is cloned for the borrow the same way the
                // window clones it: a few hundred words, on a menu click.
                let name = self
                    .langs
                    .get(index)
                    .map_or("Plain Text", |udl| udl.name.as_str())
                    .to_string();
                self.set_language(Language::Udl(index));
                let said = format!("Language: {name}");
                self.say(&said, false);
            }
            Action::LanguagePlain => {
                self.set_language(Language::Plain);
                self.say("Language: Plain Text", false);
            }
            Action::LanguagePlugin(slot) => {
                // The row is the plugin's own name, and the language is its
                // lexer: the frame colours the page with it.
                let said = format!("Language: {}", Language::Plugin(slot).name(&self.langs));
                self.set_language(Language::Plugin(slot));
                self.say(&said, false);
            }
            Action::LanguageBuiltIn(index) => {
                let name = nn_core::LANGS
                    .get(index)
                    .map_or("Plain Text", |spec| spec.name);
                self.set_language(Language::Spec(index));
                let said = format!("Language: {name}");
                self.say(&said, false);
            }
            // `Run...`, the reference's F5: a shell command with the document's
            // facts in it. The row asks for the line, and the answer runs it.
            Action::Run => self.prompt.open(crate::prompt::Kind::Command),
            Action::RunSaved(index) => {
                if let Some(saved) = self.settings.runs.get(index) {
                    let command = saved.command.clone();
                    self.start_run(&command);
                }
            }
            // The three project panels, and the root that makes one worth
            // showing. The tree is the folder dock's own widget, so the two rows
            // are a scan and a slot number rather than a second panel.
            Action::ProjectPanel(index) => self.toggle_project_panel(index),
            Action::AddProjectRoot => self.add_project_root(),
            Action::RefreshFolder => self.refresh_workspace(),
            Action::ForgetLearnedWords => self.forget_words(),
            // The row that reads a language's `.api` file. A cell grid has no
            // `autoCompletion` folder to read, so the list is the document's own
            // declarations rather than an empty box.
            Action::CompletionFromFile => self.open_completion(CompletionMode::Api),
            Action::SaveMacro => self.save_macro(),
            Action::DeleteMacro => self.ask_macro_delete(),
            Action::DeleteRunCommand => self.ask_run_delete(),
            Action::PlaySavedMacro(index) => self.play_saved_macro(index),
            // Everything else here is a command this shell has not got. A terminal
            // opens no dialog and arranges no toolbar, and a key that does nothing
            // at all is a key a reader presses twice. The words come from the
            // action, so a row added to the menu says its own name without anyone
            // writing it down a second time.
            other => {
                let label = other.label();
                // Two refusals, and they are not the same promise: `refusal`
                // names the rows a cell grid can never carry, and everything
                // else here is a conversion still to come.
                let said = match crate::refusal::why(other) {
                    Some(reason) => format!("{label}: {reason}"),
                    None => format!("{label}: not in the terminal yet"),
                };
                self.say(&said, true);
            }
        }
    }

    fn quit(&mut self) {
        // Nothing is delivered after this: `NPPN_SHUTDOWN` is a plugin's last
        // chance to write something down.
        self.notify_plugins(Notify::Shutdown);
        self.ask_to_quit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::Frame;
    use crate::SETTINGS_LOCK;
    use nn_shared::action::{MatchMode, Sort};
    use nn_shared::dock::Panel;
    use nn_shared::settings::DefaultDirectory;
    use nn_shared::theme::ThemeChoice;

    /// The caret, as a line and a column.
    fn caret(app: &App) -> (usize, usize) {
        let editor = &app.tabs[app.active].editor;
        (editor.caret_line(), editor.caret_column())
    }

    /// An app on `text`, with the default settings rather than the ones on the
    /// machine that runs the tests.
    ///
    /// The settings file of whoever runs the suite decides the keymap and the
    /// theme, and a test that read them would pass where it was written and fail
    /// on the next machine. `Ctrl+Q` in this crate's tests means what it means in
    /// a fresh installation.
    ///
    /// It is also drawn the way every test in this file reads it: with the
    /// document on row 0 and no menu bar above it. The bar is furniture by
    /// default -- `Hide Menu Bar` off, as in the window -- and a shell that
    /// draws it starts the document on row 1. Every row and column here was
    /// written against the other layout, so these tests ask for it; the bar's
    /// own layout is pinned by the tests further down.
    fn app(text: &str) -> App {
        let mut app = App::with_document(Document::from_text(text));
        *app.settings_mut() = Settings::default();
        app.settings_mut().hide_menu_bar = true;
        app.apply_settings();
        app
    }

    /// The gutter's width for this app, as the frame draws it.
    ///
    /// A function rather than a constant because the change-history column is a
    /// setting: a test that computed the text's first column from the number of
    /// digits alone would be a column out whenever the column is on.
    fn gutter_of(app: &App) -> usize {
        gutter_width(
            &app.tab().editor.doc,
            app.settings.change_history,
            app.tab().plugin_marks.has_markers(),
        )
    }

    /// The same app with the settings every launch has: the bar on screen.
    fn bare(text: &str) -> App {
        let mut app = App::with_document(Document::from_text(text));
        *app.settings_mut() = Settings::default();
        app.apply_settings();
        app
    }

    /// An app a test built itself, with the bar put away: row 0 is the first
    /// row of the page, as everywhere in this file.
    ///
    /// Only the bar is asked for; the settings the app loaded stay as they are,
    /// because a few of these tests write the settings file and read it back.
    fn no_bar(mut app: App) -> App {
        app.settings_mut().hide_menu_bar = true;
        app.apply_settings();
        app
    }

    /// Where the caret is drawn, if it is drawn at all.
    fn caret_cell(grid: &Grid) -> Option<(usize, usize)> {
        for row in 0..grid.height() {
            for column in 0..grid.width() {
                if grid.get(row, column).tone == Tone::Caret {
                    return Some((row, column));
                }
            }
        }
        None
    }

    fn drawn(app: &mut App, width: usize, height: usize) -> Vec<String> {
        let mut grid = Grid::new(width, height);
        app.draw(&mut grid);
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|column| grid.get(row, column).ch)
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn typing_lands_in_the_document_and_on_the_screen() {
        let mut app = app("");
        for ch in "hello".chars() {
            app.handle(Key::Char(ch));
        }
        assert_eq!(app.tab().editor.doc.text(), "hello");
        let rows = drawn(&mut app, 60, 4);
        assert!(rows[0].contains("hello"), "{:?}", rows);
        // The line number is there, in the gutter.
        assert!(rows[0].starts_with("1 "), "{:?}", rows);
        assert!(rows[0].trim_end().ends_with("hello"), "{:?}", rows);
    }

    #[test]
    fn ctrl_space_lists_the_words_of_the_document_and_enter_takes_one() {
        // A new line under a document that already says `alpha`, which is the
        // case completion exists for.
        let mut app = app("alpha beta\n\n");
        app.tabs[0].editor.goto_position(1, 0);
        for ch in "alph".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Ctrl(' '));
        assert!(app.complete.is_open(), "the chord opened the list");
        assert_eq!(
            app.complete.selected().map(|item| item.label.as_str()),
            Some("alpha")
        );
        // The box is drawn over the text, under the caret's row and column.
        let rows = drawn(&mut app, 30, 10);
        assert!(rows[2].contains('┌'), "{rows:?}");
        assert!(rows[2].contains('┐'), "{rows:?}");
        assert!(rows[3].contains("alpha"), "{rows:?}");
        app.handle(Key::Enter);
        assert!(!app.complete.is_open());
        assert_eq!(app.tab().editor.doc.text(), "alpha beta\nalpha\n");
        assert_eq!(caret(&app), (1, 5));
    }

    #[test]
    fn the_list_opens_by_itself_only_when_the_page_says_so() {
        let mut app = app("alpha beta\n\n");
        app.tabs[0].editor.goto_position(1, 0);
        // Off by default: the letters open nothing, which is what this build did
        // before the page had a row for it.
        for ch in "al".chars() {
            app.handle(Key::Char(ch));
        }
        assert!(!app.complete.is_open(), "the list opened with the page off");
        // On, and the third letter is enough -- no chord was typed.
        app.settings.auto_complete = true;
        app.settings.auto_complete_chars = 3;
        app.handle(Key::Char('p'));
        assert!(app.complete.is_open(), "the page was on and nothing opened");
        assert_eq!(
            app.complete.selected().map(|item| item.label.as_str()),
            Some("alpha")
        );
    }

    #[test]
    fn the_status_row_decides_what_a_list_that_opens_by_itself_holds() {
        use nn_shared::settings::AutoStatus;
        // A declaration and a word that share the two letters typed, so the row
        // is the only thing deciding what the list becomes.
        let mut app = app("fn alpine() {}\nalpha\n\n");
        app.settings.auto_complete = true;
        app.settings.auto_complete_chars = 2;
        app.tabs[0].editor.goto_position(2, 0);
        for ch in "al".chars() {
            app.handle(Key::Char(ch));
        }
        let labels = |app: &App| -> Vec<String> {
            app.complete
                .items()
                .iter()
                .map(|item| item.label.clone())
                .collect()
        };
        // The declarations row: the scan's row carries the parameters, and the
        // plain words are not offered at all.
        app.settings.auto_complete_status = AutoStatus::Function;
        app.complete.close();
        app.auto_complete();
        assert_eq!(labels(&app), ["alpine()"]);
        // Both: the declaration first, then the word it does not already spell.
        // `alpine` is one name whichever source found it, so it is offered once.
        app.settings.auto_complete_status = AutoStatus::Both;
        app.complete.close();
        app.auto_complete();
        assert_eq!(labels(&app), ["alpine()", "alpha"]);
        // The file row: a language's `autoCompletion` file and nothing else,
        // which is the window's reading of the row. This app read no folder --
        // `with_document` starts both empty so a test cannot pick up the
        // definitions of whoever runs it -- so there is nothing to offer and
        // the box stays shut rather than opening on the document's words.
        app.complete.close();
        app.run(Action::CompletionFromFile);
        assert!(!app.complete.is_open());
    }

    #[test]
    fn a_single_candidate_is_taken_without_the_list_when_the_page_says_so() {
        let mut app = app("alpha beta\n\n");
        app.settings.auto_complete = true;
        app.settings.auto_complete_chars = 3;
        app.settings.auto_complete_single = true;
        app.tabs[0].editor.goto_position(1, 0);
        for ch in "alp".chars() {
            app.handle(Key::Char(ch));
        }
        // `alpha` is the only word `alph` can become, so the page's fourth box
        // writes it rather than asking: the list was never on screen.
        assert!(!app.complete.is_open(), "the single candidate was shown");
        assert_eq!(app.tab().editor.doc.text(), "alpha beta\nalpha\n");
    }

    #[test]
    fn a_letter_narrows_the_open_list_and_a_space_ends_it() {
        let mut app = app("alpha alpine beta\n\n");
        app.tabs[0].editor.goto_position(1, 0);
        for ch in "al".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Ctrl(' '));
        let names: Vec<&str> = app
            .complete
            .items()
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(names, ["alpha", "alpine"]);
        // Typing `p` keeps both: they start with `alp`.
        app.handle(Key::Char('p'));
        assert!(app.complete.is_open());
        assert_eq!(app.complete.len(), 2);
        // A space is not a word character: the list goes and the space is typed.
        app.handle(Key::Char(' '));
        assert!(!app.complete.is_open());
        assert_eq!(app.tab().editor.doc.text(), "alpha alpine beta\nalp \n");
    }

    #[test]
    fn escape_puts_the_list_away_and_leaves_the_word_alone() {
        // A prefix that matches nothing opens no box and says nothing.
        let mut blank = app("alpha\n");
        blank.handle(Key::Ctrl(' '));
        assert!(!blank.complete.is_open());
        let mut app = app("alpha\n\n");
        app.tabs[0].editor.goto_position(1, 0);
        for ch in "al".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Ctrl(' '));
        assert!(app.complete.is_open());
        app.handle(Key::Escape);
        assert!(!app.complete.is_open());
        assert_eq!(app.tab().editor.doc.text(), "alpha\nal\n");
        assert_eq!(caret(&app), (1, 2));
    }

    #[test]
    fn typing_an_open_parenthesis_shows_the_signature_of_the_call() {
        let mut app = app("fn save(path: &Path) {}\n");
        app.tabs[0].editor.goto_position(1, 0);
        for ch in "save(".chars() {
            app.handle(Key::Char(ch));
        }
        assert!(app.hint.is_open(), "the parenthesis asked for the signature");
        assert_eq!(app.hint.text(), "save(path: &Path)");
        // And it is on the screen, under the caret's row.
        let rows = drawn(&mut app, 40, 8);
        assert!(
            rows.iter().any(|row| row.contains("save(path: &Path)")),
            "{rows:?}"
        );
        // The caret is in the first argument, which is the lit one.
        assert_eq!(app.hint.active(), Some(5..16));
        // Typing past the closing parenthesis leaves the call, so the hint goes.
        app.handle(Key::Char(')'));
        assert!(!app.hint.is_open());
    }

    #[test]
    fn the_menu_rows_step_the_lit_argument_without_moving_the_caret() {
        let mut app = app("fn save(a: u8, b: u8) {}\n");
        app.tabs[0].editor.goto_position(1, 0);
        for ch in "save(".chars() {
            app.handle(Key::Char(ch));
        }
        assert!(app.hint.is_open());
        let before = caret(&app);
        app.run(Action::ParamHintNext);
        assert_eq!(caret(&app), before, "the highlight walks, the caret does not");
        assert_eq!(app.hint.active(), Some(12..17));
        // And back again, wrapping as it does in the window.
        app.run(Action::ParamHintPrev);
        assert_eq!(app.hint.active(), Some(5..10));
        // The hint row is a toggle: it puts the hint away and brings it back.
        app.run(Action::ParamHint);
        assert!(!app.hint.is_open());
        app.run(Action::ParamHint);
        assert!(app.hint.is_open());
    }

    #[test]
    fn path_completion_lists_the_documents_own_directory() {
        // A document in a scratch directory with a file beside it: a relative
        // fragment is measured from the document, not from where the shell was
        // started, which is what makes the row usable.
        let dir = temp("complete-path");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("main.rs"), "x\n").expect("write");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "open ./ma\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.handle(Key::LineEnd);
        app.run(Action::CompletePath);
        assert!(app.complete.is_open(), "a directory row was offered");
        assert_eq!(
            app.complete.selected().map(|item| item.label.as_str()),
            Some("main.rs")
        );
        app.handle(Key::Enter);
        assert!(!app.complete.is_open());
        assert_eq!(app.tab().editor.doc.text(), "open ./main.rs\n");
        // A caret with nothing before it on the line offers nothing, and says
        // nothing: an empty list is a closed list.
        let mut plain = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        plain.tabs[0].editor.goto_position(0, 4);
        plain.run(Action::CompletePath);
        assert!(!plain.complete.is_open());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_launch_that_names_a_big_file_shows_a_page_of_it_and_keeps_reading() {
        let dir = temp("launch-big");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("big.txt");
        let mut text = String::new();
        for line in 0..300_000 {
            text.push_str(&format!("line {line}\n"));
        }
        std::fs::write(&path, &text).expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        // The tab is up on a page of the file, and the reader for the rest is on
        // the list the loop polls. Before the opener reached the launch line,
        // this shell could not draw until the whole file had been read.
        assert_eq!(app.loading.len(), 1, "the file is still arriving");
        assert!(app.tab().editor.doc.is_read_only(), "a page is not the file");
        assert!(
            app.tab().editor.doc.len_chars() < text.chars().count(),
            "the page is only a page"
        );
        // Then the rest turns up and is swapped in.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !app.loading.is_empty() && std::time::Instant::now() < deadline {
            app.pump_loads();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.loading.is_empty(), "the reader never answered");
        assert_eq!(app.tab().editor.doc.text(), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_line_wraps_onto_the_row_below() {
        // Thirteen columns and a gutter of four -- the digits, the bookmark, the
        // fold and the change history -- leave nine of text, so the sixteen
        // characters of the first line take two rows; and the second of them
        // carries no line number, because it is not a line.
        let mut app = app("0123456789ABCDEF\nab\n");
        app.settings_mut().wrap = true;
        let rows = drawn(&mut app, 13, 5);
        assert_eq!(rows[0], "1   012345678", "{:?}", rows);
        assert_eq!(rows[1], "    9ABCDEF  ", "{:?}", rows);
        assert_eq!(rows[2], "2   ab       ", "{:?}", rows);
        // With wrapping off the same line is cut at the edge instead, and the
        // second line of the document starts one row higher.
        app.settings_mut().wrap = false;
        let rows = drawn(&mut app, 13, 5);
        assert_eq!(rows[0], "1   012345678", "{:?}", rows);
        assert_eq!(rows[1], "2   ab       ", "{:?}", rows);
    }

    #[test]
    fn wrapped_rows_carry_the_caret_and_the_tone_of_their_text() {
        let mut app = app("fn main() { let value = 1; }\n");
        app.settings_mut().wrap = true;
        app.editor().goto_position(0, 14);
        let mut grid = Grid::new(13, 4);
        app.draw(&mut grid);
        // The caret is at display column fourteen, which is the sixth cell of
        // the second row: four of gutter and five more.
        assert_eq!(grid.get(0, 4).ch, 'f', "{:?}", (0, 4));
        assert_eq!(ink(grid.get(0, 4).tone), Tone::Keyword);
        assert_eq!(grid.get(1, 9).ch, 't', "{:?}", (1, 9));
        assert_eq!(grid.get(1, 9).tone, Tone::Caret);
        // The row a line continues on is text, not gutter: it starts with the
        // character the previous row ran out of room for, and the cells past the
        // end of it keep the text background.
        assert_eq!(grid.get(1, 5).ch, '{', "{:?}", (1, 5));
        assert_eq!(ink(grid.get(1, 5).tone), Tone::Operator);
        assert_eq!(ink(grid.get(1, 12).tone), Tone::Text);
    }

    #[test]
    fn a_line_taller_than_the_window_scrolls_to_hold_the_caret() {
        // Fifty characters on one line and two rows of text: the caret at the
        // end of it is five segments below the start, which no line number can
        // bring onto the screen. The segment offset does.
        let line: String = "abcdefghij".repeat(5);
        let mut app = app(&format!("{line}\n"));
        app.settings_mut().wrap = true;
        app.editor().goto_position(0, line.chars().count());
        let rows = drawn(&mut app, 13, 3);
        // Segments four and five: the last ten characters, then the caret on the
        // blank cell after them.
        assert_eq!(rows[0], "    ghijabcde", "{:?}", rows);
        assert_eq!(&rows[1][..4], "    ", "{:?}", rows);
        let mut grid = Grid::new(13, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(1, 9).tone, Tone::Caret, "{:?}", rows);
    }

    #[test]
    fn down_walks_the_rows_of_one_wrapped_line() {
        // Thirteen columns and a one-line document: a gutter of four, nine
        // columns of text, and twenty-five characters in three rows.
        let mut app = app("0123456789ABCDEFGHIJKLMNO");
        app.settings_mut().wrap = true;
        let mut grid = Grid::new(13, 4);
        app.draw(&mut grid);
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.caret_column(), 9);
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.caret_column(), 18);
        // The third row is seven characters long, and the caret arrives at the
        // start of it: a row move keeps the column inside the row, which is zero.
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.caret_column(), 18);
        // Which is also the last row of the document: one more Down stays put.
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.caret_column(), 18);
        // And Up walks back, arriving on the same two columns.
        app.handle(Key::Up);
        assert_eq!(app.tab().editor.caret_column(), 9);
        app.handle(Key::Up);
        assert_eq!(app.tab().editor.caret_column(), 0);
        app.handle(Key::Up);
        assert_eq!(app.tab().editor.caret_column(), 0);
    }

    #[test]
    fn the_column_inside_the_row_survives_a_short_line() {
        let text = "0123456789ABCDEFGHIJKLMNO\nab\n0123456789ABCDEFGHIJKLMNO\n";
        let mut app = app(text);
        app.settings_mut().wrap = true;
        // Thirteen columns and a gutter of four leave the nine of a row.
        let mut grid = Grid::new(13, 4);
        app.draw(&mut grid);
        app.editor().goto_position(0, 3);
        app.draw(&mut grid);
        // Down the rows of the same line: three more cells along, nine in.
        app.handle(Key::Down);
        assert_eq!(caret(&app), (0, 12));
        app.handle(Key::Down);
        assert_eq!(caret(&app), (0, 21));
        // Down onto `ab`: the remembered column is three, the line has two.
        app.handle(Key::Down);
        assert_eq!(caret(&app), (1, 2));
        // And the memory is not the clamp: the next line gets its own row read
        // from the column that was asked for, not from the two cells it gave.
        app.handle(Key::Down);
        assert_eq!(caret(&app), (2, 3));
    }

    #[test]
    fn up_from_the_first_row_arrives_on_the_last_row_of_the_line_above() {
        let mut app = app("0123456789ABCDEF\nabcdefghij\n");
        app.settings_mut().wrap = true;
        let mut grid = Grid::new(13, 4);
        app.draw(&mut grid);
        app.editor().goto_position(1, 2);
        app.draw(&mut grid);
        // The line above takes two rows, so Up lands on its second row, two cells
        // in -- not at the end of its first.
        app.handle(Key::Up);
        assert_eq!(caret(&app), (0, 11));
    }

    #[test]
    fn a_page_moves_a_screenful_of_rows_and_a_tab_covers_its_cells() {
        // Four rows of text, so a page is four rows: three tabs' worth of cells
        // is six, and the document is five lines of four tabs.
        let mut app = app("\t\t\t\t\n\t\t\t\t\n\t\t\t\t\n\t\t\t\t\n\t\t\t\t\n");
        app.settings_mut().wrap = true;
        let mut grid = Grid::new(12, 5);
        app.draw(&mut grid);
        // A tab reaches the next stop of four, so a line of four is sixteen cells
        // and two rows of nine.
        app.handle(Key::PageDown);
        assert_eq!(caret(&app).0, 2, "a page of four rows is two lines");
        app.handle(Key::PageDown);
        assert_eq!(app.tab().editor.caret_line(), 4);
        app.handle(Key::PageUp);
        assert_eq!(app.tab().editor.caret_line(), 2);
    }

    #[test]
    fn with_wrapping_off_a_vertical_move_is_still_a_line() {
        let mut app = app("0123456789ABCDEFGHIJ\nab\n0123456789ABCDEFGHIJ\n");
        let mut grid = Grid::new(12, 4);
        app.draw(&mut grid);
        app.editor().goto_position(0, 3);
        app.draw(&mut grid);
        // The second line holds two characters, the third none of the first
        // line's tail: the core's motion clamps to each line and remembers the
        // column, and nothing here interfered with it.
        app.handle(Key::Down);
        assert_eq!(caret(&app), (1, 2));
        app.handle(Key::Down);
        assert_eq!(caret(&app), (2, 3));
    }

    #[test]
    fn walking_down_a_wrapped_document_brings_the_caret_with_it() {
        // Twelve columns leave nine of text, and every line is sixty characters:
        // each one is seven rows tall, so the screen -- four rows of text -- does
        // not even hold one whole line. Following the caret through that is the
        // case a line number alone cannot describe.
        let line: String = "x".repeat(60);
        let text: String = (0..30).map(|_| format!("{line}\n")).collect();
        let mut app = app(&text);
        app.settings_mut().wrap = true;
        let mut grid = Grid::new(12, 5);
        app.draw(&mut grid);
        for _ in 0..12 {
            app.handle(Key::Down);
            app.draw(&mut grid);
            assert!(caret_cell(&grid).is_some(), "the caret left the screen");
        }
        // Twelve rows down is most of two lines of seven rows, so the caret is
        // on the second line -- where a line motion would have put it on the
        // thirteenth.
        assert_eq!(app.tab().editor.caret_line(), 1);
        // And the same walk back up returns it to where it started, which is what
        // makes the two motions inverses of one another.
        for _ in 0..12 {
            app.handle(Key::Up);
            app.draw(&mut grid);
            assert!(caret_cell(&grid).is_some(), "the caret left the screen");
        }
        assert_eq!(app.tab().editor.caret(), 0);
    }

    #[test]
    fn the_screen_scrolls_to_keep_the_caret_visible() {
        let text: String = (0..200).map(|n| format!("line {n}\n")).collect();
        let mut app = app(&text);
        for _ in 0..50 {
            app.handle(Key::Down);
        }
        let rows = drawn(&mut app, 60, 6);
        // Five rows of text and the bar; the caret's line is the last of them.
        assert!(rows[4].trim_start().starts_with("51   line 50"), "{:?}", rows);
        assert!(rows[0].trim_start().starts_with("47   line 46"), "{:?}", rows);
        assert!(rows[5].contains("Ln 51"), "{:?}", rows);
    }

    #[test]
    fn a_tab_takes_the_next_stop_and_a_wide_character_two_cells() {
        let mut app = no_bar(App::with_document(Document::from_text("\tx中y\n")));
        let mut grid = Grid::new(20, 3);
        app.draw(&mut grid);
        let row: Vec<char> = (0..20).map(|column| grid.get(0, column).ch).collect();
        // The gutter is four columns, the tab reaches the fourth stop, so `x`
        // is the eighth character of the row.
        assert_eq!(row[..8].iter().collect::<String>(), "1       ", "{row:?}");
        assert_eq!(row[8], 'x', "{row:?}");
        // A wide character covers two cells: the glyph and its marker.
        assert_eq!(row[9], '中', "{row:?}");
        assert_eq!(row[10], '\0', "{row:?}");
        assert_eq!(row[11], 'y', "{row:?}");
    }

    #[test]
    fn tab_types_what_the_indentation_settings_say() {
        let mut spaces = app("ab\n");
        spaces.handle(Key::Tab);
        assert_eq!(spaces.tab().editor.doc.text().as_str(), "    ab\n");
        // `Indent Using: Tab characters` types the tab itself, at any column.
        let mut tabs = app("ab\n");
        tabs.settings_mut().indent_using = nn_shared::settings::IndentUsing::Tab;
        tabs.handle(Key::Tab);
        assert_eq!(tabs.tab().editor.doc.text().as_str(), "\tab\n");
    }

    #[test]
    fn backspace_takes_back_a_whole_stop_when_the_settings_say_so() {
        // Off, which is the default: the press eats one space of the six.
        let mut one = app("      ab\n");
        one.tabs[one.active].editor.set_caret(6);
        one.handle(Key::Backspace);
        assert_eq!(one.tab().editor.doc.text().as_str(), "     ab\n");
        // On: the press goes back to the stop at column four.
        let mut two = app("      ab\n");
        two.settings_mut().backspace_unindents = true;
        two.tabs[two.active].editor.set_caret(6);
        two.handle(Key::Backspace);
        assert_eq!(two.tab().editor.doc.text().as_str(), "    ab\n");
        assert_eq!(two.tab().editor.caret(), 4);
    }

    #[test]
    fn enter_puts_on_the_next_line_what_auto_indent_says() {
        let mut none = app("if x {\n");
        none.settings_mut().auto_indent = nn_core::AutoIndent::None;
        none.tabs[none.active].editor.set_caret(7);
        none.handle(Key::Char('a'));
        none.handle(Key::Enter);
        none.handle(Key::Char('b'));
        // None: the newline and nothing else, where Advanced would have opened
        // a level under the `{`.
        assert_eq!(none.tab().editor.doc.text().as_str(), "if x {\na\nb");
    }

    #[test]
    fn the_tab_width_is_the_one_the_dialog_holds() {
        let mut app = no_bar(App::with_document(Document::from_text("\tx\n")));
        app.settings_mut().tab_width = 8;
        let mut grid = Grid::new(20, 3);
        app.draw(&mut grid);
        let row: Vec<char> = (0..20).map(|column| grid.get(0, column).ch).collect();
        // The gutter is `1   ` -- four columns -- and the tab jumps from there
        // to the eighth stop, so `x` stands at index twelve.
        let expected: String = std::iter::once('1')
            .chain(std::iter::repeat_n(' ', 11))
            .collect();
        assert_eq!(row[..12].iter().collect::<String>(), expected, "{row:?}");
        assert_eq!(row[12], 'x', "{row:?}");
    }

    #[test]
    fn the_line_ending_rows_say_what_the_next_save_will_write() {
        let path = temp("encoding-eol.txt");
        std::fs::write(&path, "one\r\ntwo\r\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        // The bar's own indicator already says which the file turned out to be.
        assert!(drawn(&mut app, 80, 4)[3].contains("CRLF"), "the file opened CRLF");
        app.run(Action::EolUnix);
        assert_eq!(app.message(), Some("Unix line endings (LF)"));
        assert!(app.tab().editor.doc.is_dirty(), "the next save writes LF");
        // The text has no line endings of its own; only the bar changes.
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\n");
        let rows = drawn(&mut app, 80, 4);
        assert!(rows[3].contains(" LF"), "{rows:?}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_encoding_rows_read_the_file_again_or_mark_it_to_be_written() {
        // A file whose bytes are not UTF-8: read again as the code page they were
        // written in, the one byte becomes the one character it stands for.
        let latin = temp("encoding-latin1.txt");
        std::fs::write(&latin, [0xE9u8]).expect("write");
        let mut opened = no_bar(App::open_from(Some(&latin), Session::default(), true).expect("open"));
        opened.run(Action::EncodingSet(Encoding::CodePage(
            nn_core::codepage::CodePage::Windows1252,
        )));
        assert_eq!(
            opened.message(),
            Some("Reinterpreted as Windows-1252")
        );
        assert_eq!(opened.tab().editor.doc.text(), "\u{e9}");
        let _ = std::fs::remove_file(&latin);

        // A buffer with no file cannot be read again, and one with edits must not
        // be: both record the encoding for the next save and say so.
        let mut plain = app("one\ntwo\n");
        plain.run(Action::EncodingSet(Encoding::Utf8Bom));
        assert_eq!(
            plain.message(),
            Some("Encoding set to UTF-8 BOM \u{2014} save to write it")
        );
        let rows = drawn(&mut plain, 80, 4);
        assert!(rows[3].contains("UTF-8 BOM"), "{rows:?}");
        // Converting is the other half: the text does not change, and the buffer is
        // marked so that saving writes it as the bytes of the new encoding.
        plain.run(Action::EncodingConvert(Encoding::Utf16Le));
        assert_eq!(
            plain.message(),
            Some("Converted to UTF-16 LE \u{2014} save to write it")
        );
        assert_eq!(plain.tab().editor.doc.text(), "one\ntwo\n");
        assert_eq!(plain.tab().editor.doc.encoding(), Encoding::Utf16Le);
        assert!(plain.tab().editor.doc.is_dirty());
    }

    #[test]
    fn fold_all_collapses_every_block_and_the_gutter_says_so() {
        let mut app = app("fn a() {\n  one();\n  two();\n}\nfn b() {}\n");
        // Nothing is folded yet: the header wears the open triangle, in the cell
        // before the text, and the lines inside the block are on the screen.
        let rows = drawn(&mut app, 40, 8);
        assert_eq!(rows[0].chars().nth(2), Some('\u{25be}'), "{rows:?}");
        assert!(rows[1].contains("one()"), "{rows:?}");
        app.run(Action::FoldAll);
        let rows = drawn(&mut app, 40, 8);
        // The block is one row now -- its header, with the closed triangle -- and
        // the line that closes it comes up under it, as it does in the window: a
        // fold runs from its header to the line before the one that closes it.
        assert_eq!(rows[0].chars().nth(2), Some('\u{25b8}'), "{rows:?}");
        assert!(rows[1].contains('}'), "{rows:?}");
        assert!(rows[2].contains("fn b()"), "{rows:?}");
        assert!(!rows.iter().any(|row| row.contains("one()")), "{rows:?}");
        app.run(Action::UnfoldAll);
        let rows = drawn(&mut app, 40, 8);
        assert!(rows[1].contains("one()"), "{rows:?}");
        assert_eq!(rows[0].chars().nth(2), Some('\u{25be}'), "{rows:?}");
    }

    #[test]
    fn hide_lines_hides_what_the_selection_covers() {
        let mut block = app("fn a() {\n  one();\n  two();\n}\nfn b() {}\n");
        // The whole document: five lines, folded or not. A block of includes or
        // a table's rows has nothing foldable in it, and this hides it too,
        // which is the manual's row rather than the folder's.
        block.run(Action::SelectAll);
        block.run(Action::HideLines);
        assert_eq!(
            block.message().unwrap_or_default(),
            "Hid 5 block(s)",
            "the bar counts the lines that went"
        );
        let rows = drawn(&mut block, 40, 8);
        assert!(!rows.iter().any(|row| row.contains("one()")), "{rows:?}");
        // A second press over the same, already hidden, run has nothing to do.
        block.run(Action::SelectAll);
        block.run(Action::HideLines);
        assert_eq!(
            block.message().unwrap_or_default(),
            "Nothing on these lines can be hidden"
        );
        // Unhide All brings every run back, and the rows return with them.
        block.run(Action::UnfoldAll);
        let rows = drawn(&mut block, 40, 8);
        assert!(rows.iter().any(|row| row.contains("one()")), "{rows:?}");
    }

    #[test]
    fn a_fold_that_would_swallow_the_caret_opens_again() {
        let mut app = app("fn a() {\n  one();\n  two();\n}\nfn b() {}\n");
        app.editor().goto_position(2, 2);
        app.run(Action::FoldAll);
        // The caret's line is inside the block Fold All just closed, so the
        // header above it opens rather than the caret being moved.
        assert_eq!(caret(&app).0, 2);
        assert!(!app.editor().doc.is_hidden(2), "the caret's line is hidden");
        let rows = drawn(&mut app, 40, 8);
        assert!(rows[2].contains("two()"), "{rows:?}");
    }

    #[test]
    fn fold_level_closes_what_is_below_the_level_it_is_given() {
        let mut app = app("fn a() {\n  if x {\n    y();\n  }\n}\n");
        // The nested block starts at depth one, so level one closes it and leaves
        // the function around it open.
        app.run(Action::FoldLevel(1));
        assert_eq!(app.message().unwrap_or_default(), "Folded to level 1");
        let rows = drawn(&mut app, 40, 8);
        assert!(rows[1].contains("if x"), "{rows:?}");
        assert!(!rows.iter().any(|row| row.contains("y()")), "{rows:?}");
        // And the same row the other way opens it again, saying which level.
        app.run(Action::UnfoldLevel(1));
        assert_eq!(app.message().unwrap_or_default(), "Unfolded to level 1");
        let rows = drawn(&mut app, 40, 8);
        assert!(rows[2].contains("y()"), "{rows:?}");
    }

    #[test]
    fn fold_current_level_works_on_the_depth_of_the_caret() {
        let mut app = app("fn a() {\n  if x {\n    y();\n  }\n}\n");
        app.editor().goto_position(1, 3);
        app.run(Action::FoldCurrentLevel);
        assert_eq!(
            app.message().unwrap_or_default(),
            "Folded 1 block(s) at level 1"
        );
        let rows = drawn(&mut app, 40, 8);
        assert!(!rows.iter().any(|row| row.contains("y()")), "{rows:?}");
        app.run(Action::UnfoldCurrentLevel);
        assert_eq!(
            app.message().unwrap_or_default(),
            "Unfolded 1 block(s) at level 1"
        );
    }

    #[test]
    fn the_theme_the_settings_name_is_the_one_the_screen_uses() {
        let mut app = app("");
        // Both choices are set rather than assumed: the settings file of whoever
        // runs the tests is not this test's business, and a default read from it
        // would make the assertions depend on the machine.
        app.settings_mut().theme = ThemeChoice::Dark;
        app.apply_settings();
        let dark = app.palette().sgr(Tone::Text).to_string();
        app.settings_mut().theme = ThemeChoice::Light;
        app.apply_settings();
        let light = app.palette().sgr(Tone::Text);
        assert_ne!(dark, light, "the theme changed and the colours did not");
        // And back: the same choice twice is the same escapes.
        app.settings_mut().theme = ThemeChoice::Dark;
        app.apply_settings();
        assert_eq!(app.palette().sgr(Tone::Text), dark);
    }

    #[test]
    fn the_style_configurator_opens_from_its_menu_row() {
        let mut app = app("fn one() {}\n");
        app.handle(Key::Down);
        let before = caret(&app);
        app.run(Action::StyleConfigurator);
        let text = drawn(&mut app, 80, 24).join("\n");
        assert!(text.contains("Style Configurator"), "{text}");
        // The box is modal: a letter typed while it is up is not an edit, and an
        // arrow walks its rows rather than the document behind it.
        app.handle(Key::Char('x'));
        app.handle(Key::Down);
        assert_eq!(app.tabs[0].editor.doc.text(), "fn one() {}\n");
        assert_eq!(caret(&app), before);
    }

    #[test]
    fn a_colour_stepped_in_the_dialog_reaches_the_palette_on_the_same_press() {
        let mut app = app("");
        app.run(Action::StyleConfigurator);
        let before = app.palette().sgr(Tone::Keyword).to_string();
        // Down from `Default text` to `Keyword`, then one step to the right.
        app.handle(Key::Down);
        app.handle(Key::Right);
        assert_eq!(app.settings.styles.len(), 1);
        assert_ne!(
            app.palette().sgr(Tone::Keyword),
            before,
            "the colour was stepped and the screen kept the old escape"
        );
        // Closing is not tested through the shell: it writes the settings file,
        // and the file of whoever runs the suite is not this test's business.
        // `Styles::handle` covers the close on its own.
    }

    #[test]
    fn the_shortcut_mapper_opens_from_its_menu_row_and_takes_every_key() {
        let mut app = app("one\ntwo\n");
        app.run(Action::ShortcutMapper);
        let text = drawn(&mut app, 100, 30).join("\n");
        assert!(text.contains(" Shortcut Mapper "), "{text}");
        // The same two columns and the same first command the window shows, from
        // the shared list, plus the hint under the rows.
        assert!(text.contains("Command"), "{text}");
        let first = nn_shared::action::Action::BINDABLE[0].label();
        assert!(text.contains(&first), "{text}");
        // Modal: an arrow walks the rows and a letter is not an edit.
        let before = caret(&app);
        app.handle(Key::Down);
        app.handle(Key::Char('x'));
        assert_eq!(app.tabs[0].editor.doc.text(), "one\ntwo\n");
        assert_eq!(caret(&app), before, "the arrow moved the caret");
        app.handle(Key::Escape);
        assert!(!drawn(&mut app, 100, 30)
            .join("\n")
            .contains(" Shortcut Mapper "));
        // Nothing was bound, so nothing was written: closing a box that changed
        // nothing leaves the settings file alone, as it must for a suite that
        // runs on a machine with a file of its own.
        assert_eq!(app.message(), None);
    }

    /// A file of this test's own, in a folder of its own.
    fn scratch_file(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("npp-tui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        dir.join("shortcuts.xml")
    }

    /// Types `text` into the prompt that is up.
    fn type_in(app: &mut App, text: &str) {
        for ch in text.chars() {
            app.handle(Key::Char(ch));
        }
    }

    #[test]
    fn alt_walks_the_overloads_of_the_call_being_typed() {
        // A document that declares the same name twice, with the caret on the
        // call: typing the parenthesis is the moment the hint appears unasked.
        let text = concat!(
            "fn insert(a: u8) {}\n",
            "fn insert(a: u8, b: u8) {}\n",
            "insert",
        );
        let mut app = app(text);
        // `app` puts the caret at the top of the document; the call being typed is
        // at the end of it.
        app.handle(Key::DocEnd);
        app.handle(Key::Char('('));
        assert!(app.hint.is_open());
        assert_eq!(app.hint.text(), "insert(a: u8)  (1/2)");
        // Alt+Down and Alt+Up walk the declarations, and round the ends.
        app.handle(Key::AltDown);
        assert_eq!(app.hint.text(), "insert(a: u8, b: u8)  (2/2)");
        app.handle(Key::AltDown);
        assert_eq!(app.hint.text(), "insert(a: u8)  (1/2)");
        app.handle(Key::AltUp);
        assert_eq!(app.hint.text(), "insert(a: u8, b: u8)  (2/2)");
        // Alt and a number names one outright; a number past the last declaration
        // changes nothing rather than wrapping.
        app.handle(Key::Alt('1'));
        assert_eq!(app.hint.text(), "insert(a: u8)  (1/2)");
        app.handle(Key::Alt('9'));
        assert_eq!(app.hint.text(), "insert(a: u8)  (1/2)");
        // A bare arrow is still the caret's: the hint must not take navigation
        // away from the text. Moving out of the call closes it, which is the rule
        // the box already had.
        let (line, _) = caret(&app);
        app.handle(Key::Up);
        assert_ne!(caret(&app).0, line);
        assert!(!app.hint.is_open());
    }

    #[test]
    fn the_export_row_asks_where_and_writes_the_file_the_window_writes() {
        let mut app = app("one\n");
        app.run(Action::ExportShortcuts);
        let rows = drawn(&mut app, 200, 30).join("\n");
        assert!(rows.contains("Export to:"), "{rows}");
        // Escape rather than Enter: the field holds the machine's own
        // configuration directory, and a suite must not write there. The write
        // is the same function the answer calls, one line below.
        app.handle(Key::Escape);
        let path = scratch_file("export");
        app.export_shortcuts(&path.display().to_string());
        // The bytes are the shared writer's, so the terminal's file is the
        // window's file, and the sentence is the export's own summary.
        let export = nn_shared::nppshortcuts::render_shortcuts(
            &app.settings.keymap,
            &app.settings.runs,
        );
        let written = std::fs::read_to_string(&path).expect("the file was written");
        assert_eq!(written, export.text);
        assert_eq!(app.message(), Some(export.summary().as_str()));
        let _ = std::fs::remove_dir_all(path.parent().expect("a folder"));
    }

    #[test]
    fn a_session_brings_the_folds_the_bookmarks_and_the_scroll_back() {
        // The three things a session did not carry until now: a collapsed
        // block, a bookmark and where the text was scrolled to. Written by one
        // run, read by the next, and taken from the tab rather than from the
        // file so a second save says the same thing.
        let path = temp("session-view.rs");
        std::fs::write(&path, "fn main() {\n    one();\n    two();\n}\n").expect("write");
        let view = TabView {
            folded: vec![0],
            bookmarks: vec![2],
            top: 1,
            left: 3,
        };
        let mut shell = app("");
        shell.session = Session {
            tabs: vec![SessionTab {
                path: path.clone(),
                line: 1,
                column: 4,
                pinned: false,
                colour: TabColour::None,
                language: None,
                wrap: None,
                view: view.clone(),
            }],
            active: 0,
            last_directory: None,
            ..Session::default()
        };
        shell.launch_tabs(None).expect("open");
        assert!(shell.tab().editor.doc.is_folded(0), "the block is open");
        assert!(shell.tab().editor.doc.is_bookmarked(2), "no bookmark");
        assert_eq!(shell.tab().scroll_line, 1);
        assert_eq!(shell.tab().scroll_col, 3);
        // And the tab writes the same view back, which is what makes a second
        // restart the same window.
        let saved = shell.session_now();
        assert_eq!(saved.tabs[0].view.folded, vec![0]);
        assert_eq!(saved.tabs[0].view.bookmarks, vec![2]);
        // The caret's line is what the screen follows, so a restored top that
        // the caret is above is the next frame's business: what the file says
        // is what the tab's own counters are.
        assert_eq!(saved.tabs[0].view.left, 3);
        // A session written before the view was carried opens at the top, with
        // no folds and no bookmarks, rather than refusing the tab.
        let mut plain = app("");
        plain.session = Session {
            tabs: vec![SessionTab {
                path: path.clone(),
                line: 0,
                column: 0,
                pinned: false,
                colour: TabColour::None,
                language: None,
                wrap: None,
                view: TabView::default(),
            }],
            active: 0,
            last_directory: None,
            ..Session::default()
        };
        plain.launch_tabs(None).expect("open");
        assert!(!plain.tab().editor.doc.is_folded(0));
        assert_eq!(plain.tab().scroll_line, 0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_saved_run_command_is_a_row_in_the_run_menu() {
        // The row a user saves is the row they press next: the menu is rebuilt
        // when the list changes, and the label is the command line, which is
        // what the saved row is recognised by.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        own_config("run-row");
        let mut app = app("\n");
        app.settings
            .runs
            .add(nn_core::run::RunCommand::new("cargo test"));
        app.rebuild_menus();
        let menu = app
            .menus
            .tree()
            .iter()
            .find(|menu| menu.title == "Run")
            .expect("the Run menu");
        let row = menu
            .items
            .iter()
            .position(|item| item.english == "cargo test")
            .expect("a row for the command");
        assert_eq!(menu.items[row].action, Action::RunSaved(0));
        // And pressing it runs the same command the window would.
        assert_eq!(menu.items[row].label, "cargo test");
    }

    #[test]
    fn a_saved_run_command_is_in_the_export_and_comes_back_from_it() {
        // The whole trip through the file both editors read: a command and its
        // chord out, then the same file back in as a Run menu row with the same
        // chord on it.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = std::env::temp_dir().join(format!("npp-tui-run-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let mut app = app("one\n");
        app.settings.runs.add(nn_core::run::RunCommand::new("cargo test"));
        let chord = nn_shared::keymap::Chord::parse("Ctrl+Alt+9").unwrap();
        app.settings.keymap.set(Action::RunSaved(0), chord);
        let path = home.join("shortcuts.xml");
        app.export_shortcuts(&path.display().to_string());
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("1 command"), "{said}");
        // Forgetting the row and reading the file back is the import a user does
        // on a machine that never had the command.
        app.settings.runs = nn_core::run::RunList::default();
        app.settings.keymap.unbind(Action::RunSaved(0));
        app.settings.keymap.unbind(Action::Save);
        app.import_notepad(&path.display().to_string());
        assert_eq!(app.settings.runs.len(), 1);
        assert_eq!(app.settings.runs.commands()[0].command, "cargo test");
        // The chord came back on the row, and the row is in the menu: the menus
        // are rebuilt when the number of commands changes.
        assert_eq!(app.settings.keymap.lookup(&chord), Some(Action::RunSaved(0)));
        let menu = app
            .menus
            .tree()
            .iter()
            .find(|menu| menu.title == "Run")
            .expect("the Run menu");
        assert!(
            menu.items.iter().any(|item| item.label == "cargo test"),
            "the Run menu has no row for the command: {:?}",
            menu.items.iter().map(|item| &item.label).collect::<Vec<_>>()
        );
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("1 run command"), "{said}");
        if let Some(previous) = previous {
            std::env::set_var("XDG_CONFIG_HOME", previous);
        } else {
            std::env::remove_var("XDG_CONFIG_HOME");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_plugin_chord_does_nothing_when_that_plugin_is_not_installed() {
        let mut app = app("one\n");
        let chord = Chord::parse("Ctrl+Alt+P").unwrap();
        app.settings_mut()
            .keymap
            .set_plugin("ConTeXt", "Show outline", chord);
        app.apply_settings();
        // The binding names a pair, not a row number, so the chord resolves to a
        // command only when the plugin is there to name one. A key that is held
        // by an absent plugin must not fall back to any other command.
        assert_eq!(app.chord_action(Key::CtrlAlt('p')), None);
        assert_eq!(app.plugin_action("ConTeXt", "Show outline"), None);
        assert_eq!(
            app.keymap.plugin_at(&chord).map(|row| row.command.as_str()),
            Some("Show outline")
        );
    }

    #[test]
    fn a_theme_picked_from_the_menu_is_applied_and_saved() {
        // The row writes the settings, so it takes the lock and points the
        // configuration directory at a folder of its own, as the import row
        // below does: the file of whoever runs the suite is never touched.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = std::env::temp_dir().join(format!("npp-tui-menu-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let mut app = app("one\n");
        let before = app.palette().sgr(Tone::Keyword).to_string();
        // The eighth of the fifty: a named theme from the catalogue rather than
        // either of the two built-ins, so the press lands on a row a reader
        // scrolled to.
        let at = 8;
        let choice = ThemeChoice::ALL[at];
        app.run(Action::Theme(at));
        assert_eq!(app.settings.theme, choice);
        assert_ne!(
            app.palette().sgr(Tone::Keyword).to_string(),
            before,
            "the palette kept the old escapes"
        );
        let said = app.message().unwrap_or_default().to_string();
        assert_eq!(said, format!("theme: {}", choice.label()));
        let written = home.join("npp").join("settings.txt");
        let text = std::fs::read_to_string(&written).expect("the settings file");
        assert!(text.contains(&format!("theme {}", choice.key())), "{text}");
        // The theme already in force is not an edit: the sentence is said again
        // and the file is left alone, which is why nothing is written here.
        std::fs::remove_file(&written).expect("the file");
        app.run(Action::Theme(at));
        assert!(!written.exists(), "the same theme was written again");
        assert_eq!(app.settings.theme, choice);
        assert_eq!(
            app.message().unwrap_or_default(),
            format!("theme: {}", choice.label())
        );
        // A row past the end of the list is nothing to apply and says nothing,
        // rather than putting the terminal on a theme that does not exist.
        app.run(Action::Theme(ThemeChoice::ALL.len()));
        assert_eq!(app.settings.theme, choice);
        assert!(app.message().is_none(), "{:?}", app.message());
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_dark_mode_tone_row_reaches_the_screen_and_leaves_the_page_alone() {
        // The row writes the settings when the dialog closes, so this takes the
        // lock and a configuration folder of its own like the two rows above.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("tone");
        let mut app = app("one\n");
        let plain = app.theme;
        // The default palette, untinted: Black is the chrome this build has
        // always drawn.
        assert_eq!(plain.menu_background, nn_shared::theme::Theme::DARK.menu_background);
        app.prefs.open();
        let row = nn_shared::prefs::Row::ALL
            .iter()
            .position(|held| *held == nn_shared::prefs::Row::Tone)
            .expect("the tone row");
        app.prefs.set_selected(row);
        // One press down from Black is Red, and the row says so.
        app.handle(Key::Right);
        assert_eq!(app.settings.tone, nn_shared::tone::Tone::Red);
        assert_eq!(
            nn_shared::prefs::value_of(
                &app.settings,
                nn_shared::prefs::Row::Tone,
                &[],
                &|word| word.to_string(),
            ),
            "Red"
        );
        // Closing the dialog is what puts it on screen.
        app.handle(Key::Escape);
        assert!(!app.prefs.is_open(), "the dialog stayed up");
        assert_ne!(app.theme.menu_background, plain.menu_background);
        assert_eq!(
            app.theme.menu_background,
            nn_shared::tone::toned(plain, nn_shared::tone::Tone::Red).menu_background
        );
        // The tint stops at the furniture: the page, its margin and its text are
        // the palette's own.
        assert_eq!(app.theme.background, plain.background);
        assert_eq!(app.theme.foreground, plain.foreground);
        assert_eq!(app.theme.gutter_background, plain.gutter_background);
        // And the palette the cell grid draws with followed, rather than the
        // theme being resolved twice and the two disagreeing.
        assert_eq!(
            app.palette().background(crate::palette::Tone::Menu),
            app.theme.menu_background
        );
        // The word is in the file, so the tone survives a restart.
        let text = std::fs::read_to_string(home.join("npp").join("settings.txt"))
            .expect("the settings file");
        assert!(text.contains("tone red"), "{text}");
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_theme_row_takes_the_colours_from_a_file_and_keeps_its_path() {
        // This row saves the settings, so it takes the lock and points the
        // configuration directory at a folder of its own: the file of whoever
        // runs the suite is never written, and everything is put back after.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = std::env::temp_dir().join(format!("npp-tui-theme-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let mut app = app("one\n");
        app.run(Action::ImportTheme);
        let rows = drawn(&mut app, 120, 30).join("\n");
        assert!(rows.contains("Import theme from:"), "{rows}");
        let before = app.palette().sgr(Tone::Keyword).to_string();
        // A file of this test's own: a dark page and one keyword colour that is
        // nothing like the built-in one, so the change is visible in the escape
        // the screen writes rather than only in the settings.
        let dir = std::env::temp_dir().join(format!("npp-tui-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("stylers.xml");
        std::fs::write(
            &path,
            concat!(
                "<NotepadPlus><GlobalStyles>",
                r#"<WidgetStyle name="GlobalStyles" fgColor="C0C0C0" bgColor="101820" />"#,
                "</GlobalStyles><LexerStyles><LexerType name=\"c\"><WordsStyle name=\"KEYWORD\" ",
                r#"fgColor="FF00AA" bgColor="101820" />"#,
                "</LexerType></LexerStyles></NotepadPlus>",
            ),
        )
        .expect("the file");
        type_in(&mut app, &path.display().to_string());
        app.handle(Key::Enter);
        assert_eq!(
            app.settings.theme_path.as_deref(),
            Some(path.display().to_string().as_str())
        );
        assert_ne!(
            app.palette().sgr(Tone::Keyword),
            before,
            "the palette kept the old escape"
        );
        let said = app.message().unwrap_or_default().to_string();
        assert_eq!(said, format!("Theme imported from {}", path.display()));
        // And it survives a settings change, because the file is read again
        // rather than remembered: this is what a restart does.
        app.apply_settings();
        assert_eq!(
            app.palette().sgr(Tone::Keyword),
            Palette::of(&nn_shared::theme::read_stylers(&path).expect("the file"))
                .sgr(Tone::Keyword)
        );
        // A file that is not there is refused in the shared words, which name it.
        app.run(Action::ImportTheme);
        let missing = dir.join("gone.xml");
        type_in(&mut app, &missing.display().to_string());
        app.handle(Key::Enter);
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.starts_with("Cannot read "), "{said}");
        assert!(said.contains("gone.xml"), "{said}");
        // And the file it wrote went to the folder this test named, which is the
        // whole point of the lock at the top.
        let written = home.join("npp").join("settings.txt");
        let text = std::fs::read_to_string(&written).expect("the settings file");
        assert!(text.contains(&format!("theme_path {}", path.display())), "{text}");
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_theme_file_in_the_folder_is_a_row_that_sticks_and_lets_go() {
        // The settings are written by this row, so it takes the lock and points
        // the configuration directory at a folder of its own: the file of
        // whoever runs the suite is never touched.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = std::env::temp_dir().join(format!("npp-tui-themes-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let themes = home.join("npp").join("themes");
        std::fs::create_dir_all(&themes).expect("the themes folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        // One file, written the way a user would: a `stylers.xml` copied into
        // the folder. Its keyword colour is nothing like the built-in one, so
        // the change shows in the escape the screen writes.
        let path = themes.join("mine.xml");
        std::fs::write(
            &path,
            concat!(
                "<NotepadPlus><GlobalStyles>",
                r#"<WidgetStyle name="GlobalStyles" fgColor="C0C0C0" bgColor="101820" />"#,
                "</GlobalStyles><LexerStyles><LexerType name=\"c\"><WordsStyle name=\"KEYWORD\" ",
                r#"fgColor="FF00AA" bgColor="101820" />"#,
                "</LexerType></LexerStyles></NotepadPlus>",
            ),
        )
        .expect("the file");
        let mut app = app("one\n");
        let before = app.palette().sgr(Tone::Keyword).to_string();
        // The files come after the built-in palettes, so the first one is the
        // next index. `Action::Theme` runs the same list the menu was built
        // from, which is what makes the row addressable at all.
        let row = ThemeChoice::ALL.len();
        app.run(Action::Theme(row));
        assert_eq!(
            app.settings.theme_path.as_deref(),
            Some(path.display().to_string().as_str()),
            "the row did not keep the file"
        );
        assert_ne!(
            app.palette().sgr(Tone::Keyword),
            before,
            "the palette kept the old escape"
        );
        let said = app.message().unwrap_or_default().to_string();
        assert_eq!(said, "theme: mine");
        // The written file is what the next start reads, which is the only
        // reason the row writes anything at all.
        let text = std::fs::read_to_string(home.join("npp").join("settings.txt"))
            .expect("the settings file");
        assert!(
            text.contains(&format!("theme_path {}", path.display())),
            "{text}"
        );
        // Naming a built-in puts the file down: it wins over the palette when
        // the settings are applied, so leaving it in place would tell the user
        // their press worked while the screen kept the imported colours.
        app.run(Action::Theme(0));
        assert_eq!(app.settings.theme_path, None, "the file stayed in force");
        assert_eq!(
            app.palette().sgr(Tone::Keyword),
            before,
            "the palette kept the file's escape"
        );
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_configuration_row_takes_what_a_terminal_can_use_and_leaves_the_rest() {
        // The other test that writes a settings file: it holds the same lock and
        // keeps the file in a folder of its own.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = std::env::temp_dir().join(format!("npp-tui-config-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let mut app = app("one\n");
        let font = app.settings.font_size;
        // A Notepad++ directory of this test's own: light mode, a four-column
        // tab, a font size, and one user-defined language.
        let dir = std::env::temp_dir().join(format!("npp-tui-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        std::fs::write(
            dir.join("config.xml"),
            concat!(
                r#"<GUIConfig name="DarkMode" enable="no" />"#,
                r#"<GUIConfig name="TabSettings" tabSize="4" />"#,
                r#"<WidgetStyle name="Default Style" fontSize="12" />"#,
            ),
        )
        .expect("the configuration");
        std::fs::write(
            dir.join("userDefineLang.xml"),
            concat!(
                r#"<UserLang name="Logfile" ext="log">"#,
                r#"<KeywordLists><Keywords name="Keywords1">ERROR</Keywords></KeywordLists>"#,
                "</UserLang>",
            ),
        )
        .expect("the language");
        app.run(Action::ImportNotepad);
        let rows = drawn(&mut app, 120, 30).join("\n");
        assert!(rows.contains("Import from:"), "{rows}");
        type_in(&mut app, &dir.display().to_string());
        app.handle(Key::Enter);
        // The colours and the tab width are the terminal's to use.
        assert_eq!(app.settings.theme, ThemeChoice::Light);
        assert_eq!(app.settings.tab_width, 4);
        // The font is not: a terminal's font is the terminal's, so the setting
        // keeps the number it had instead of taking one this shell cannot draw.
        assert_eq!(app.settings.font_size, font);
        let said = app.message().unwrap_or_default().to_string();
        assert_eq!(said, "Imported theme, tab width, 1 language (font for the window)");
        // And what was kept went to the settings file this test named.
        let written = std::fs::read_to_string(home.join("npp").join("settings.txt"))
            .expect("the settings file");
        assert!(written.contains("tab_width 4"), "{written}");
        assert!(written.contains(&format!("font_size {font}")), "{written}");
        // The language came too, in the format both readers understand, and the
        // Language menu lists it: a user-defined language needs no restart.
        let saved = std::fs::read_to_string(home.join("npp").join("userDefineLang.xml"))
            .expect("the languages");
        assert!(saved.contains("Logfile"), "{saved}");
        assert_eq!(app.langs.by_name("Logfile"), Some(0));
        let menu = drawn(&mut app, 120, 30).join("\n");
        assert!(!menu.contains("Logfile"), "a closed menu draws no rows");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&home);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn the_plugin_row_copies_the_file_into_the_folder_and_names_it() {
        // The third test that writes outside the source tree: it needs a
        // configuration folder of its own, because that is where the copy goes.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = std::env::temp_dir().join(format!("npp-tui-plugin-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        // The app's plugin host reads the same folder the copy lands in, which is
        // what a restart would do.
        let plugins = home.join("npp").join("plugins");
        let mut app = app("one\n");
        app.set_plugins(Plugins::new(Some(plugins.clone()), &[]));
        // A file of this test's own. The bytes are not a module, so the reload
        // counts no commands: what is under test is the copy and the sentence,
        // and loading a module has tests of its own in `nn-core`.
        let dir = std::env::temp_dir().join(format!("npp-tui-plugin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let source = dir.join("one.wasm");
        std::fs::write(&source, b"\0asm").expect("the file");
        app.run(Action::ImportPlugin);
        let rows = drawn(&mut app, 120, 30).join("\n");
        assert!(rows.contains("Import plugin from:"), "{rows}");
        type_in(&mut app, &source.display().to_string());
        app.handle(Key::Enter);
        assert_eq!(
            std::fs::read(plugins.join("one.wasm")).expect("the copy"),
            b"\0asm"
        );
        assert_eq!(app.message(), Some("Imported one.wasm: 0 command(s)"));
        // A path that is not there is refused in the shared words, which name it.
        app.run(Action::ImportPlugin);
        let missing = dir.join("gone.wasm");
        type_in(&mut app, &missing.display().to_string());
        app.handle(Key::Enter);
        assert_eq!(
            app.message(),
            Some(format!("No such file: {}", missing.display()).as_str())
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&home);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_language_file_is_taken_in_and_the_language_in_front_written_out() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = own_config("language-exchange");
        let mut app = app("one\n");
        let dir = temp("language-exchange-files");
        std::fs::create_dir_all(&dir).expect("a folder");
        let source = dir.join("Handed.xml");
        std::fs::write(
            &source,
            r#"<NotepadPlus><UserLang name="Ini" ext="ini" /></NotepadPlus>"#,
        )
        .expect("the file");
        // The row asks where, and what it reads lands in the folder the next
        // launch reads, in a document named after the language.
        app.run(Action::ImportLanguage);
        let rows = drawn(&mut app, 120, 30).join("\n");
        assert!(rows.contains("Import language from:"), "{rows}");
        type_in(&mut app, &source.display().to_string());
        app.handle(Key::Enter);
        assert_eq!(app.message(), Some("Imported Ini"));
        let landed = home.join("npp").join("userDefineLangs").join("Ini.xml");
        assert!(landed.is_file(), "{landed:?}");
        // And it is on the menu the same day, without a restart.
        app.run(Action::Language(0));
        let target = dir.join("out").join("Ini.xml");
        prompt(
            &mut app,
            Action::ExportLanguage,
            &target.display().to_string(),
        );
        let written = std::fs::read_to_string(&target).expect("the document");
        assert!(written.contains(r#"<UserLang name="Ini""#), "{written}");
        assert_eq!(
            app.message(),
            Some(format!("Exported Ini to {}", target.display()).as_str())
        );
        // A document whose language is not a user-defined one says so rather
        // than writing a document with nothing in it.
        app.run(Action::LanguagePlain);
        app.run(Action::ExportLanguage);
        assert_eq!(
            app.message(),
            Some("The language in front is not a user-defined one")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_theme_row_writes_the_colours_on_screen_where_it_is_told() {
        // What leaves is the theme the reader is looking at, as a file the same
        // reader takes back as those colours: a copy, not a likeness.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let _home = own_config("theme-export");
        let mut app = app("one\n");
        let dir = temp("theme-export-files");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let target = dir.join("mine.xml");
        // The row asks where, and the field opens on the name the set is kept
        // under, because a terminal has no file dialog to start a reader off.
        app.run(Action::ExportTheme);
        let rows = drawn(&mut app, 120, 30).join("\n");
        assert!(rows.contains("Export theme to:"), "{rows}");
        assert!(rows.contains("stylers.xml"), "{rows}");
        prompt(&mut app, Action::ExportTheme, &target.display().to_string());
        assert_eq!(
            app.message(),
            Some(format!("Theme exported to {}", target.display()).as_str())
        );
        let written = std::fs::read_to_string(&target).expect("the file");
        assert!(
            written.contains(r#"<WidgetStyle name="GlobalStyles""#),
            "{written}"
        );
        // And it comes back as what was on screen, through the reader the import
        // uses rather than through a comparison of two strings.
        let back = nn_shared::theme::read_stylers(&target).expect("a theme");
        assert_eq!(back.background, app.theme.background);
        assert_eq!(back.syntax, app.theme.syntax);
        let _ = std::fs::remove_dir_all(&dir);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn the_validation_row_counts_what_the_file_names_and_says_which_it_does_not() {
        let mut app = app("one\n");
        let path = scratch_file("check");
        std::fs::write(
            &path,
            concat!(
                "<NotepadPlus><InternalCommands>",
                r#"<ScintKey menuCmdID="41005" Ctrl="yes" Alt="no" Shift="no" Key="83" />"#,
                r#"<ScintKey menuCmdID="43001" Ctrl="no" Alt="yes" Shift="no" Key="70" />"#,
                r#"<ScintKey menuCmdID="99999" Ctrl="yes" Alt="no" Shift="no" Key="71" />"#,
                "</InternalCommands></NotepadPlus>",
            ),
        )
        .expect("the file");
        app.run(Action::ValidateShortcuts);
        let rows = drawn(&mut app, 200, 30).join("\n");
        assert!(rows.contains("shortcuts.xml:"), "{rows}");
        type_in(&mut app, &path.display().to_string());
        app.handle(Key::Enter);
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.ends_with(": 2 shortcut(s), 1 not recognised"), "{said}");
        assert!(said.starts_with(&path.display().to_string()), "{said}");
        // A file that is not there is the one thing worth refusing, and it says
        // which file rather than counting nothing.
        app.run(Action::ValidateShortcuts);
        let missing = path.with_file_name("gone.xml");
        type_in(&mut app, &missing.display().to_string());
        app.handle(Key::Enter);
        let said = app.message().unwrap_or_default().to_string();
        assert_eq!(said, format!("No such file: {}", missing.display()));
        let _ = std::fs::remove_dir_all(path.parent().expect("a folder"));
    }

    /// A plugin folder of this test's own, so the one on the machine is never
    /// read and a folder of the developer's own plugins cannot change a screen.
    fn plugin_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("npp-tui-app-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        dir
    }

    #[test]
    fn the_plugin_manager_opens_from_its_menu_row_and_takes_every_key() {
        let mut app = app("one\n");
        app.set_plugins(Plugins::new(Some(plugin_dir("manager")), &[]));
        app.run(Action::ManagePlugins);
        let text = drawn(&mut app, 80, 24).join("\n");
        assert!(text.contains("Plugin Manager"), "{text}");
        // An empty folder says so rather than drawing an empty box.
        assert!(text.contains("No Plugins Installed"), "{text}");
        // Modal: a letter is not an edit, and the box is still up.
        app.handle(Key::Char('x'));
        assert_eq!(app.tabs[0].editor.doc.text(), "one\n");
        assert!(drawn(&mut app, 80, 24).join("\n").contains("Esc closes"));
        app.handle(Key::Escape);
        assert!(!drawn(&mut app, 80, 24).join("\n").contains("Plugin Manager"));
    }

    #[test]
    fn a_plugin_command_with_no_plugin_behind_it_says_so_and_leaves_the_text() {
        let mut app = app("one\n");
        app.set_plugins(Plugins::new(Some(plugin_dir("missing")), &[]));
        app.run(Action::Plugin(0, 0));
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.starts_with("Plugin failed:"), "{message}");
        assert_eq!(app.tabs[0].editor.doc.text(), "one\n");
    }

    #[test]
    fn reloading_the_plugins_says_how_many_are_running() {
        let mut app = app("one\n");
        app.set_plugins(Plugins::new(Some(plugin_dir("reload")), &[]));
        app.run(Action::ReloadPlugins);
        assert_eq!(
            app.message(),
            Some("0 of 0 plugin(s) enabled"),
            "{:?}",
            app.message()
        );
    }

    #[test]
    fn the_playground_replaces_the_screen_and_escape_gives_the_editor_back() {
        let mut app = app("one\ntwo\n");
        app.run(Action::Playground);
        let text = drawn(&mut app, 80, 24).join("\n");
        // The mode is the screen: the page and its way out, and none of the
        // editor's furniture behind it.
        assert!(text.contains("Esc leaves"), "{text}");
        assert!(!text.contains("UTF-8"), "{text}");
        // Every key is the mode's while it is up, so a letter is not an edit.
        app.handle(Key::Char('x'));
        assert_eq!(app.tabs[0].editor.doc.text(), "one\ntwo\n");
        app.handle(Key::Escape);
        assert!(drawn(&mut app, 80, 24).join("\n").contains("UTF-8"));
        assert_eq!(app.tabs[0].editor.doc.text(), "one\ntwo\n");
    }

    #[test]
    fn the_chord_the_menu_prints_opens_the_playground_and_an_unbound_alt_does_not_type() {
        // `Ctrl+Alt+K` is the chord the View menu shows beside the row, and
        // `ESC` then `Ctrl+K` is what a terminal sends for it. Before the shell
        // read that shape the press did nothing at all.
        // The helper is named before the binding shadows it.
        let make = app;
        let mut app = app("one\n");
        app.handle(Key::CtrlAlt('k'));
        let text = drawn(&mut app, 80, 24).join("\n");
        assert!(text.contains("Esc leaves"), "{text}");
        app.handle(Key::Escape);
        // `F` is the letter drawn on the `File` title, so `Alt+f` opens that
        // menu rather than cancelling and typing an `f`.
        let mut fresh = make("");
        fresh.handle(Key::Alt('f'));
        assert_eq!(fresh.tabs[0].editor.doc.text(), "");
        assert!(fresh.menus.is_open(), "the press opened nothing");
        // A letter no title carries is still the two keys it could have been,
        // and the second is the letter, which is what the shell did before it
        // could tell the shapes apart.
        let mut other = make("");
        other.handle(Key::Alt('z'));
        assert_eq!(other.tabs[0].editor.doc.text(), "z");
        assert!(!other.menus.is_open());
    }

    #[test]
    fn alt_plus_a_menu_letter_reaches_a_row_without_walking_the_bar() {
        let mut app = app("one\n");
        // `F` opens `File`, whose first row is `New`.
        app.handle(Key::Alt('f'));
        let text = drawn(&mut app, 80, 24).join("\n");
        assert!(text.contains("Open..."), "{text}");
        // `N` is the letter drawn on `New`, so the row runs on the second press
        // -- a menu command in two keystrokes, with no arrow key between them.
        app.handle(Key::Alt('n'));
        assert_eq!(app.tabs.len(), 2, "New did not open a tab");
        assert!(!app.menus.is_open(), "the menus stayed open");
        // The letter a row carries is not typed into the document either.
        assert_eq!(app.tabs[1].editor.doc.text(), "");
    }

    #[test]
    fn the_bar_is_drawn_from_the_first_frame_and_the_text_starts_under_it() {
        let mut app = bare("one\n");
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[0].contains("File"), "{rows:?}");
        assert!(rows[0].contains("Edit"), "{rows:?}");
        // One document, so no strip: the page is the row under the bar.
        assert!(rows[1].starts_with('1'), "{rows:?}");
        assert!(rows[1].contains("one"), "{rows:?}");
    }

    #[test]
    fn the_strip_hangs_under_the_bar_and_the_text_under_both() {
        let path = temp("under-the-bar.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = App::open_from(Some(&path), Session::default(), true).expect("open");
        *app.settings_mut() = Settings::default();
        app.apply_settings();
        app.run(Action::New);
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[0].contains("File"), "{rows:?}");
        // `[No Name]` is the tab in front, so the strip is the row under the bar.
        assert!(rows[1].contains("[No Name]"), "{rows:?}");
        assert!(rows[2].starts_with('1'), "the page: {rows:?}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn f9_reaches_the_rows_at_once_when_the_bar_is_already_up() {
        let mut app = bare("one\n");
        // One press, not two: there is nothing for it to reveal, so it opens
        // `File` as well.
        app.handle(Key::Function(9));
        assert!(app.menus.is_open(), "the press opened nothing");
        let rows = drawn(&mut app, 40, 12);
        assert!(rows[0].contains("File"), "{rows:?}");
        assert!(rows[2].contains("New"), "{rows:?}");
        // `Escape` puts the dropdown away and leaves the bar, with no title lit.
        app.handle(Key::Escape);
        assert!(!app.menus.is_open());
        let mut grid = Grid::new(40, 6);
        app.draw(&mut grid);
        let lit = (0..40).any(|column| grid.get(0, column).tone == Tone::MenuHover);
        assert!(!lit, "a title stayed lit");
        let row: String = (0..40).map(|column| grid.get(0, column).ch).collect();
        assert!(row.contains("File"), "{row}");
    }

    #[test]
    fn hiding_the_bar_puts_the_page_back_on_the_first_row() {
        let mut app = app("one\n");
        let rows = drawn(&mut app, 40, 6);
        assert!(!rows[0].contains("File"), "{rows:?}");
        assert!(rows[0].starts_with('1'), "{rows:?}");
        // And `F9` still brings it up, over the row the text was on.
        app.handle(Key::Function(9));
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[0].contains("File"), "{rows:?}");
    }

    #[test]
    fn distraction_free_takes_the_bar_with_the_rest_of_the_furniture() {
        let mut app = bare("one\n");
        app.run(Action::DistractionFree);
        let rows = drawn(&mut app, 40, 6);
        assert!(!rows[0].contains("File"), "{rows:?}");
        assert!(rows[0].starts_with('1'), "{rows:?}");
    }

    #[test]
    fn a_screen_too_short_for_the_strip_keeps_the_bar() {
        let path = temp("short-screen.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = App::open_from(Some(&path), Session::default(), true).expect("open");
        *app.settings_mut() = Settings::default();
        app.apply_settings();
        app.run(Action::New);
        // Three rows: the bar, one row of text, the status. Two documents and a
        // bar leave nowhere to type, so the strip is the row that goes.
        let rows = drawn(&mut app, 40, 3);
        assert!(rows[0].contains("File"), "{rows:?}");
        assert!(rows[1].starts_with('1'), "no strip on a screen this short: {rows:?}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_mode_asks_for_the_faster_tick_and_leaves_the_editor_s_alone() {
        let mut app = app("");
        // The tier is the terminal's answer, so a test that counts the clock picks
        // one rather than taking the machine's.
        app.set_playground_colour(false);
        assert_eq!(app.tick_ms(), TICK_MS);
        app.run(Action::Playground);
        assert_eq!(app.tick_ms(), 40);
        // The mode's own action closes it again, which is what the menu row does.
        app.run(Action::Playground);
        assert_eq!(app.tick_ms(), TICK_MS);
        // And stepping the clock with the editor up is nothing at all.
        app.advance();
    }

    #[test]
    fn a_coloured_playground_ticks_faster_and_paints_a_colour_of_its_own() {
        // The wiring, not the cost: the mode asks its own tick, and the cells reach
        // the grid with an ink on them. What a second of it costs is the mode's own
        // measurement, in `playground`.
        let inked = |colour: bool| {
            let mut app = app("one\ntwo\n");
            app.set_playground_colour(colour);
            app.run(Action::Playground);
            assert_eq!(app.tick_ms(), if colour { 25 } else { 40 });
            let mut grid = Grid::new(80, 24);
            app.draw(&mut grid);
            let mut count = 0;
            for row in 0..24 {
                for column in 0..80 {
                    if grid.get(row, column).ink.is_some() {
                        count += 1;
                    }
                }
            }
            count
        };
        assert_eq!(inked(false), 0, "the plain tier painted a colour");
        assert!(inked(true) > 8, "{} cells in colour", inked(true));
    }

    #[test]
    fn return_keeps_the_indent_of_the_line_above() {
        let mut app = app("    let x = 1;\n");
        app.handle(Key::LineEnd);
        app.handle(Key::Enter);
        app.handle(Key::Char('a'));
        assert_eq!(app.tab().editor.doc.text(), "    let x = 1;\n    a\n");
    }

    #[test]
    fn a_chord_runs_the_command_the_settings_bind_it_to() {
        // Ctrl+D is `duplicate_line` in the default keymap and Ctrl+L is
        // `delete_line`; both act on the caret's line when nothing is selected.
        let mut app = app("one\ntwo\n");
        app.handle(Key::Ctrl('d'));
        assert_eq!(app.tab().editor.doc.text(), "one\none\ntwo\n");
        app.editor().goto_line(1);
        app.handle(Key::Ctrl('l'));
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\n");
    }

    #[test]
    fn a_chord_the_settings_do_not_bind_does_nothing() {
        let mut app = app("one\n");
        app.settings_mut().keymap.unbind(Action::DuplicateLine);
        app.apply_settings();
        app.handle(Key::Ctrl('d'));
        let text = app.tab().editor.doc.text();
        assert_eq!(text, "one\n", "an unbound chord edited the file");
    }

    #[test]
    fn the_text_commands_run_over_the_selected_lines() {
        let mut app = app("b\na\n");
        // A caret alone means "the caret's line", which is what the window does
        // too: these commands are about a selection, and the shell does not
        // invent one for them.
        app.run(Action::SelectAll);
        app.run(Action::UpperCase);
        assert_eq!(app.tab().editor.doc.text(), "B\nA\n");
        // An edit replaces what it was given, so the selection is gone after it:
        // the next command needs one of its own.
        app.run(Action::SelectAll);
        app.run(Action::SortAsc);
        assert_eq!(app.tab().editor.doc.text(), "A\nB\n");
        app.run(Action::SelectAll);
        // The engine indents with a tab, not with `tab_width` spaces: the
        // column a tab stands for is a display question, and the file keeps the
        // character that is one keystroke away from the one it replaces.
        app.run(Action::Indent);
        assert_eq!(app.tab().editor.doc.text(), "\tA\n\tB\n");
        app.run(Action::SelectAll);
        app.run(Action::Unindent);
        assert_eq!(app.tab().editor.doc.text(), "A\nB\n");
    }

    #[test]
    fn the_line_commands_move_and_delete() {
        let mut app = app("one\ntwo\n");
        app.run(Action::MoveLineDown);
        assert_eq!(app.tab().editor.doc.text(), "two\none\n");
        app.editor().goto_line(1);
        app.run(Action::MoveLineUp);
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\n");
        // The caret is left at the end of the block the move touched, which is
        // the empty line after the last newline; a delete needs it somewhere
        // with a line under it.
        app.editor().goto_line(0);
        app.run(Action::DeleteLine);
        assert_eq!(app.tab().editor.doc.text(), "two\n");
        // The text commands leave a message when they cannot run, and these do
        // not: they answered.
        assert_eq!(app.message(), None);
    }

    #[test]
    fn the_summary_is_a_sheet_the_window_and_the_terminal_share() {
        let mut app = app("one two\nthree\n");
        app.run(Action::Summary);
        // A box rather than a sentence now, titled with the command's own word
        // and carrying the rows `nn_shared::summary` builds.
        assert!(app.about.is_open());
        assert_eq!(app.about.title(), "Summary");
        let rows = drawn(&mut app, 60, 16).join("\n");
        assert!(rows.contains(" Summary "), "{rows}");
        assert!(rows.contains("Path: [No Name]"), "{rows}");
        assert!(rows.contains("Size: 14 bytes"), "{rows}");
        // Characters are counted without the two terminators.
        assert!(rows.contains("Characters: 12"), "{rows}");
        assert!(rows.contains("Words: 3"), "{rows}");
        assert!(rows.contains("Lines: 3"), "{rows}");
        // An untitled buffer has no dates, so neither row is there.
        assert!(!rows.contains("Modified:"), "{rows}");
        // Escape puts it away, and the document behind it is untouched.
        app.handle(Key::Escape);
        assert!(!app.about.is_open());
        assert_eq!(app.tab().editor.doc.text().as_str(), "one two\nthree\n");
    }

    #[test]
    fn a_read_only_command_marks_the_document_and_the_bar_says_which() {
        let mut app = app("one\ntwo\n");
        app.run(Action::ReadOnly);
        assert!(app.editor().doc.is_read_only());
        assert_eq!(app.message(), Some("Read only"));
        // The guard is the document's own, so the keys stop changing it and the
        // shell does not have to remember to ask.
        app.handle(Key::Char('x'));
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\n");
        // Every open document, and then every one of them editable again.
        app.run(Action::ReadOnlyAll);
        assert_eq!(app.message(), Some("All documents are read only"));
        app.run(Action::ClearReadOnlyAll);
        assert!(!app.editor().doc.is_read_only());
        assert_eq!(app.message(), Some("All documents are editable"));
        app.editor().set_caret(0);
        app.handle(Key::Char('x'));
        assert_eq!(app.tab().editor.doc.text(), "xone\ntwo\n");
    }

    #[test]
    fn a_monitoring_toggle_marks_the_tab_and_the_bar_says_which() {
        let mut app = app("one\n");
        app.run(Action::Monitoring);
        assert!(app.tabs[0].monitoring);
        let on = app.message().unwrap_or_default().to_string();
        assert!(on.starts_with("Monitoring "), "{on}");
        assert!(on.ends_with("changes are reloaded as they happen"), "{on}");
        app.run(Action::Monitoring);
        assert!(!app.tabs[0].monitoring);
        let off = app.message().unwrap_or_default();
        assert!(off.starts_with("Stopped monitoring "), "{off}");
    }

    #[test]
    fn a_file_that_changed_on_disk_is_read_again_unless_it_has_unsaved_work() {
        let path = temp("polled.txt");
        std::fs::write(&path, "one\n").expect("write");
        let doc = Document::from_file(&path).expect("open");
        let mut clean = Tab::new(doc, &UdlSet::new());
        // Nothing has changed yet, so a poll does nothing at all.
        assert_eq!(poll_tab(&mut clean, true), Polled::Nothing);
        // The file grows: a clean tab is re-read, styling and all.
        std::fs::write(&path, "one\ntwo\n").expect("write");
        assert_eq!(poll_tab(&mut clean, true), Polled::Reloaded);
        assert_eq!(clean.editor.doc.text(), "one\ntwo\n");

        // The same file, changed again under unsaved edits: the person's work
        // wins and the tab is flagged instead.
        let mut dirty = Tab::new(Document::from_file(&path).expect("open"), &UdlSet::new());
        dirty.editor.insert("x");
        assert!(dirty.editor.doc.is_dirty());
        std::fs::write(&path, "one\ntwo\nthree\n").expect("write");
        assert_eq!(poll_tab(&mut dirty, true), Polled::Conflict);
        assert_eq!(dirty.editor.doc.text(), "xone\ntwo\n");
        assert!(dirty.editor.doc.has_disk_conflict());

        // Monitored, the newest bytes are the point, so they win.
        let mut watched = Tab::new(Document::from_file(&path).expect("open"), &UdlSet::new());
        watched.monitoring = true;
        watched.editor.insert("x");
        std::fs::write(&path, "one\ntwo\nthree\nfour\n").expect("write");
        assert_eq!(poll_tab(&mut watched, true), Polled::Reloaded);
        assert_eq!(watched.editor.doc.text(), "one\ntwo\nthree\nfour\n");

        // And the shell says which, on the bar.
        let mut app = app("first\n");
        app.load(Document::from_file(&path).expect("open"));
        std::fs::write(&path, "changed\n").expect("write");
        app.poll_disk();
        assert_eq!(
            app.message(),
            Some("Reloaded 1 file(s) changed on disk"),
            "{:?}",
            app.message()
        );
        assert_eq!(app.tab().editor.doc.text(), "changed\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_updater_never_displaces_a_question_that_is_already_up() {
        // The box was taken from under whatever asker owned it, and the answer to
        // the next Enter went to that asker's stale flag: a "save changes?"
        // prompt answered by the keystroke meant for a tree-wide replace.
        let mut app = app("one\n");
        assert!(app.update_box_may_ask());
        app.confirm.ask("Save changes?", &["Yes", "No"]);
        assert!(
            !app.update_box_may_ask(),
            "the updater would take the box from the question on screen"
        );
        app.confirm.close();
        assert!(app.update_box_may_ask(), "the question waits rather than dies");
    }

    #[test]
    fn the_backup_directory_row_opens_the_field_and_stores_what_is_typed() {
        // The row answers by writing the settings file, and that file is one
        // path in the environment: the lock keeps another test from writing it
        // at the same moment, and the folder is this test's own.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        own_config("backup-dir");
        let mut app = app("one\n");
        app.prefs.open();
        let row = nn_shared::prefs::Row::ALL
            .iter()
            .position(|row| *row == nn_shared::prefs::Row::BackupDirectory)
            .expect("the row");
        app.prefs.set_selected(row);
        // Enter opens the field, empty because nothing is set yet.
        app.handle(Key::Enter);
        assert!(app.prompt.is_open(), "the row opened nothing");
        for ch in "/tmp/npp-bk".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert_eq!(app.settings.backup_dir, "/tmp/npp-bk");
        let said = app.message().unwrap_or_default().to_string();
        assert_eq!(said, "backup directory: /tmp/npp-bk");
        // A relative path is refused with the reason, and the setting stands.
        // The field opens seeded with what the row holds, so the erase comes
        // first: a path is edited, not retyped.
        app.prefs.set_selected(row);
        app.handle(Key::Enter);
        for _ in 0.."/tmp/npp-bk".chars().count() {
            app.handle(Key::Backspace);
        }
        for ch in "bk".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert_eq!(app.settings.backup_dir, "/tmp/npp-bk");
        let said = app.message().unwrap_or_default().to_string();
        assert_eq!(said, nn_core::backup::RELATIVE);
        // And an empty answer puts the built-in location back.
        app.prefs.set_selected(row);
        app.handle(Key::Enter);
        for _ in 0.."/tmp/npp-bk".chars().count() {
            app.handle(Key::Backspace);
        }
        app.handle(Key::Enter);
        assert!(app.settings.backup_dir.is_empty());
        assert_eq!(
            app.message().unwrap_or_default(),
            "backup directory: beside the file"
        );
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_save_keeps_the_bytes_it_replaced_when_the_mode_says_so() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = temp("backed.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = app("first\n");
        app.load(Document::from_file(&path).expect("open"));
        app.settings_mut().backup_mode = nn_core::backup::BackupMode::Simple;
        app.editor().insert("two\n");
        app.save();
        // The file holds the new text and the backup the text it replaced.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\none\n");
        // Appended rather than replaced: `with_file_name` would look for
        // `/tmp/backed.txt.bak`, which is not where a backup of this file goes.
        let backup = std::path::PathBuf::from(format!("{}.bak", path.display()));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "one\n");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&backup);
    }

    #[test]
    fn save_all_keeps_the_bytes_it_replaces_too() {
        // `Save` took the copy and `Save All` did not, so a reader with backups on
        // got them from one command out of three: the file a Save All wrote over
        // was gone with no copy beside it. Both go through `keep_previous` now,
        // and so does the write a Close All answers with.
        let path = temp("saved-all.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = app("first\n");
        app.load(Document::from_file(&path).expect("open"));
        app.settings_mut().backup_mode = nn_core::backup::BackupMode::Simple;
        app.editor().insert("two\n");
        app.save_all_now();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\none\n");
        let backup = std::path::PathBuf::from(format!("{}.bak", path.display()));
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            "one\n",
            "Save All overwrote the file with no copy beside it"
        );
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&backup);
    }

    #[test]
    fn with_update_silently_off_a_change_on_disk_is_a_question() {
        let path = temp("asked.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = app("first\n");
        app.load(Document::from_file(&path).expect("open"));
        app.settings_mut().update_silently = false;
        std::fs::write(&path, "changed\n").expect("write");
        app.poll_disk();
        // The box is up and names the file; the buffer has not been touched.
        assert!(app.confirm.is_open(), "no question was asked");
        let question = app.confirm.message().to_string();
        assert!(question.contains("asked.txt"), "{question}");
        assert_eq!(app.tab().editor.doc.text(), "one\n");
        // The poll runs again before the answer arrives, and it does not ask
        // twice about the same file.
        app.poll_disk();
        assert_eq!(app.pending_reloads.len(), 0);
        // Keep -- by Escape, which is the key a reader presses to dismiss a box
        // and must therefore not be the answer that loses the buffer. The
        // buffer stays, and the file is flagged as changed under it.
        app.handle(Key::Escape);
        assert!(!app.confirm.is_open());
        assert_eq!(app.tab().editor.doc.text(), "one\n");
        assert!(app.tab().editor.doc.has_disk_conflict());
        // A second change is a second question, and this time the file wins.
        std::fs::write(&path, "second\n").expect("write");
        app.poll_disk();
        assert!(app.confirm.is_open(), "the second change was silent");
        app.answer_confirm(1);
        assert_eq!(app.tab().editor.doc.text(), "second\n");
        assert_eq!(app.message(), Some("Reloaded 1 file(s) changed on disk"));
        // And with the switch back on, nothing is asked at all.
        app.settings_mut().update_silently = true;
        std::fs::write(&path, "third\n").expect("write");
        app.poll_disk();
        assert!(!app.confirm.is_open(), "the switch asked anyway");
        assert_eq!(app.tab().editor.doc.text(), "third\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_language_s_own_tab_width_is_what_tab_types() {
        let path = temp("indent.rs");
        std::fs::write(&path, "fn main() {}\n").expect("write");
        let mut app = app("");
        assert!(app.show_file(&path));
        app.editor().set_caret(0);
        // `Rust` is the language the file opened as, and the default width is
        // four: this is the row the override is for.
        assert_eq!(app.tab().language.name(&app.langs), "Rust");
        app.settings_mut().tab_width = 4;
        app.sync_editor();
        app.handle(Key::Tab);
        assert_eq!(app.tab().editor.doc.text(), "    fn main() {}\n");

        // The language's own width is two, and `Tab character` rather than
        // spaces: the file is a Rust file, so the override is the one that
        // answers.
        app.settings_mut().set_indent_override(
            "Rust",
            nn_shared::settings::IndentOverride {
                tab_width: Some(2),
                indent_using: Some(nn_shared::settings::IndentUsing::Tab),
            },
        );
        app.sync_editor();
        app.editor().set_caret(0);
        app.handle(Key::Tab);
        assert_eq!(app.tab().editor.doc.text(), "\t    fn main() {}\n");

        // A file of another language is untouched by the override.
        let plain = temp("indent.mk.txt");
        std::fs::write(&plain, "all:\n").expect("write");
        assert!(app.show_file(&plain));
        app.editor().set_caret(0);
        app.sync_editor();
        app.handle(Key::Tab);
        assert_eq!(app.tab().editor.doc.text(), "    all:\n");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&plain);
    }

    #[test]
    fn the_file_status_mode_decides_which_documents_are_read_again() {
        let first = temp("mode-first.txt");
        let second = temp("mode-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = app("scratch\n");
        assert!(app.show_file(&first));
        assert!(app.show_file(&second));
        // The second document is in front, so `This document` is about it.
        assert_eq!(app.active, 2);
        std::fs::write(&first, "one changed\n").expect("write");
        std::fs::write(&second, "two changed\n").expect("write");

        // `Disable` reads nothing, however the files moved.
        app.settings_mut().file_status = FileStatus::Off;
        app.poll_disk();
        assert_eq!(app.tabs[1].editor.doc.text(), "one\n");
        assert_eq!(app.tabs[2].editor.doc.text(), "two\n");
        assert_eq!(app.message(), None);

        // `This document` reads the one in front and leaves the rest alone.
        app.settings_mut().file_status = FileStatus::Current;
        app.poll_disk();
        assert_eq!(app.tabs[2].editor.doc.text(), "two changed\n");
        assert_eq!(app.tabs[1].editor.doc.text(), "one\n");

        // `All documents` reads that one too.
        app.settings_mut().file_status = FileStatus::All;
        app.poll_disk();
        assert_eq!(app.tabs[1].editor.doc.text(), "one changed\n");
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn a_reload_can_follow_the_end_of_the_file() {
        let path = temp("followed.txt");
        let mut long = String::new();
        for line in 0..200 {
            long.push_str(&format!("line {line}\n"));
        }
        std::fs::write(&path, &long).expect("write");
        let mut app = app("");
        app.load(Document::from_file(&path).expect("open"));
        // The view is on the first line after an open.
        assert_eq!(app.tab().editor.viewport.first_line, 0);
        std::fs::write(&path, format!("{long}tail\n")).expect("write");
        app.settings_mut().scroll_after_reload = true;
        app.poll_disk();
        // The caret is on the last line, which is the only place a terminal can
        // put the view, and the frame draws that line instead of line 0.
        let len = app.tab().editor.doc.len_chars();
        assert_eq!(app.tab().editor.caret(), len);
        let rows = drawn(&mut app, 60, 10);
        assert!(
            rows.iter().any(|row| row.contains("tail")),
            "the screen shows the top: {rows:?}"
        );
        assert!(
            !rows.iter().any(|row| row.contains("line 0")),
            "the screen still starts at the first line: {rows:?}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_find_bar_comes_back_with_the_options_it_was_left_with() {
        // `one` and `ONE`: with case off the search finds both, with case on it
        // finds one, and the count on the row is what tells them apart.
        let mut app = app("one ONE\n");
        app.run(Action::Find);
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        let rows = drawn(&mut app, 100, 6);
        assert!(rows.iter().any(|row| row.contains("/2")), "{:?}", rows);
        app.handle(Key::Escape);
        // The setting a previous run left behind, put in force the way the
        // settings file puts it.
        app.settings_mut().find_case = true;
        app.apply_settings();
        app.run(Action::Find);
        let rows = drawn(&mut app, 100, 6);
        assert!(rows.iter().any(|row| row.contains("/1")), "{:?}", rows);
    }

    #[test]
    fn a_selection_fills_the_find_field() {
        let mut app = app("one two one\ntwo one\n");
        // `two` on the first line: `Ctrl+F` with a word highlighted means that
        // word, in this shell as in the window.
        app.tab_mut().editor.select_range(4..7);
        app.run(Action::Find);
        let rows = drawn(&mut app, 100, 6);
        assert!(
            rows.iter().any(|row| row.starts_with("Find: two")),
            "{:?}",
            rows
        );
        // The bar counted what the pattern it was filled with finds: `two`
        // stands twice in the document, and the count starts after the caret.
        assert!(rows.iter().any(|row| row.contains("0/2")), "{:?}", rows);
    }

    #[test]
    fn a_selection_that_spans_lines_leaves_the_pattern_alone() {
        let mut app = app("one two\nthree four\n");
        app.run(Action::Find);
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Escape);
        // From the `t` of `two` to the `e` of `three`: two lines, so it cannot
        // be a pattern and the field keeps what it had.
        app.tab_mut().editor.select_range(4..14);
        app.run(Action::Find);
        let rows = drawn(&mut app, 100, 6);
        assert!(
            rows.iter().any(|row| row.starts_with("Find: one")),
            "{:?}",
            rows
        );
    }

    #[test]
    fn a_floating_search_takes_no_row_and_floats_over_the_text() {
        let mut app = app("one two one\ntwo one\n");
        // The preference the dialog offers, put in force the way the dialog does.
        app.settings.find_floating = true;
        app.apply_settings();
        app.run(Action::Find);
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        let rows = drawn(&mut app, 100, 6);
        // No band above the status row: the last text row is still the line
        // before it, and the status row is where it always was.
        assert!(
            rows.iter().all(|row| !row.starts_with("Find:")),
            "{:?}",
            rows
        );
        assert!(rows[5].contains("Ln 1, Col 1"), "{:?}", rows);
        // The box is over the text, in the top right corner, carrying the pattern
        // and the count the band would have carried.
        assert!(rows[0].contains("Find"), "{:?}", rows);
        assert!(rows[0].contains('\u{250c}'), "{:?}", rows);
        assert!(rows[1].contains("Find: one"), "{:?}", rows);
        assert!(rows[1].contains("0/3"), "{:?}", rows);
        // And the text behind it is still there on the left of the box.
        assert!(rows[0].starts_with("1   one two one"), "{:?}", rows);
        // Turning it off puts the band back and gives the box up.
        app.settings.find_floating = false;
        app.apply_settings();
        let rows = drawn(&mut app, 100, 6);
        assert!(rows.iter().any(|row| row.starts_with("Find: one")), "{:?}", rows);
        assert!(
            rows.iter().all(|row| !row.contains('\u{250c}')),
            "{:?}",
            rows
        );
    }

    #[test]
    fn the_change_history_lists_the_edits_and_picking_one_reverts_to_it() {
        let mut app = app("one\n");
        // Two edits, so there is something to revert to. A run of typing is one
        // step, so the second one is set apart the way a person sets it apart:
        // the caret moves back before the next key.
        for ch in "two".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Left);
        app.handle(Key::Char('X'));
        assert_eq!(app.tab().editor.doc.text(), "twXoone\n");
        app.run(Action::ChangeHistory);
        let rows = drawn(&mut app, 40, 10);
        assert!(
            rows.iter().any(|row| row.contains("2 changes")),
            "{rows:?}"
        );
        assert_eq!(app.changes.rows().len(), 2);
        // The cursor stands on the newest row; the oldest is the typing.
        app.handle(Key::LineStart);
        app.handle(Key::Enter);
        // Which is what "revert to this row" means: one step kept, the `X`
        // taken back.
        assert_eq!(app.tab().editor.doc.text(), "twoone\n");
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("Reverted 1 change"), "{said}");
        // The list is still up, a row shorter.
        assert!(app.changes.is_open());
        assert_eq!(app.changes.rows().len(), 1);
    }

    #[test]
    fn a_paste_lands_in_the_find_field_rather_than_the_document() {
        let mut app = app("one two one\n");
        app.handle(Key::Ctrl('f'));
        // A block off a file, with the line break that ended its line: the
        // field takes the words, and the newline is counted and said.
        app.paste("one\r\n");
        assert_eq!(app.tab().editor.doc.text(), "one two one\n", "the document is untouched");
        let rows = drawn(&mut app, 48, 5);
        assert!(rows[3].starts_with("Find: one"), "{:?}", rows);
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("2 characters"), "{said}");
        // With the bar put away the same block is text again, at the caret.
        app.handle(Key::Escape);
        app.paste("more\n");
        assert_eq!(app.tab().editor.doc.text(), "more\none two one\n");
    }

    #[test]
    fn the_find_bar_takes_a_row_and_walks_the_matches() {
        let mut app = app("one two one\n");
        // Ctrl+F is `find` in the default keymap, as it is in the window.
        app.handle(Key::Ctrl('f'));
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        // Typing went into the bar, not into the document.
        assert_eq!(app.tab().editor.doc.text(), "one two one\n");
        // Wide enough for the pattern to be read beside the nine marks.
        let rows = drawn(&mut app, 48, 5);
        // The bar is the row above the status bar, and the text lost the row.
        assert!(rows[3].starts_with("Find: one"), "{:?}", rows);
        assert!(rows[3].ends_with("0/2 "), "{:?}", rows);
        assert!(rows[4].contains("Ln 1, Col 1"), "{:?}", rows);
        app.handle(Key::Enter);
        let rows = drawn(&mut app, 48, 5);
        assert!(rows[3].ends_with("1/2 "), "{:?}", rows);
        // Escape closes and leaves the match selected, and the text gets its row
        // back: the row the bar was on is a line of the document again.
        app.handle(Key::Escape);
        let rows = drawn(&mut app, 48, 5);
        assert!(!rows[3].contains("Find:"), "{:?}", rows);
        assert!(rows[4].contains("Ln 1, Col 4"), "{:?}", rows);
    }

    #[test]
    fn f3_walks_the_matches_after_the_bar_has_closed() {
        let mut app = app("one two one\n");
        app.run(Action::Find);
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Escape);
        assert!(!app.find.is_open());
        // The caret is still where the search left it: at the start, having
        // never stepped anywhere.
        app.handle(Key::Function(3));
        assert_eq!(app.tab().editor.selection_start(), 0);
        app.handle(Key::Function(3));
        assert_eq!(app.tab().editor.selection_start(), 8);
        // A chord the bar does not want is the shell's, even with the bar up.
        app.run(Action::Find);
        app.handle(Key::Ctrl('s'));
        assert!(app.message().unwrap_or_default().contains("no file name"));
    }

    #[test]
    fn ctrl_g_asks_for_a_line_and_moves_the_caret_there() {
        let text: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let mut app = app(&text);
        app.handle(Key::Ctrl('g'));
        let rows = drawn(&mut app, 40, 8);
        // The prompt takes the row above the status line, as the window's does.
        assert!(rows[6].starts_with("Go to line:"), "{:?}", rows);
        assert!(rows[7].contains("Ln 1, Col 1"), "{:?}", rows);
        // A chord dropped on the prompt does not leave: the field is modal.
        app.handle(Key::Ctrl('q'));
        assert!(!app.take_quit(), "a chord left with the prompt up");
        for ch in "12".chars() {
            app.handle(Key::Char(ch));
        }
        let rows = drawn(&mut app, 40, 8);
        assert!(rows[6].starts_with("Go to line: 12"), "{:?}", rows);
        app.handle(Key::Enter);
        let rows = drawn(&mut app, 40, 8);
        assert!(!rows[6].starts_with("Go to line:"), "{:?}", rows);
        assert!(rows[7].contains("Ln 12, Col 1"), "{:?}", rows);
        // And the line the caret arrived on is on the screen, the view having
        // scrolled the least that would show it. The prompt's row went back to
        // the document when it closed, so the frame holds seven lines again.
        assert!(rows[6].contains("line 12"), "{:?}", rows);
    }

    #[test]
    fn ctrl_h_adds_the_replacement_row_and_enter_replaces() {
        let mut app = app("one two one\n");
        let rows = drawn(&mut app, 40, 6);
        assert!(!rows[3].contains("Find:"), "{:?}", rows);
        app.run(Action::Replace);
        let rows = drawn(&mut app, 40, 6);
        // The bar takes the two rows above the status line, and the document
        // gives up one to make room for the second.
        assert!(rows[3].contains("Find:"), "{:?}", rows);
        assert!(rows[4].starts_with("Replace:"), "{:?}", rows);
        assert!(rows[5].contains("Ln 1, Col 1"), "{:?}", rows);
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        // Tab ten times: the seven marks, then the marks tab's two chips, then
        // the replacement field.
        for _ in 0..10 {
            app.handle(Key::Tab);
        }
        app.handle(Key::Char('1'));
        app.handle(Key::Enter);
        assert_eq!(app.tab().editor.doc.text().as_str(), "1 two one\n");
        // The shell heard the bar's edit: the line is drawn again with the new
        // text on it, not with the one it replaced.
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[0].contains("1 two one"), "{:?}", rows);
        // And the whole replacement is one press of undo.
        app.handle(Key::Escape);
        app.handle(Key::Ctrl('z'));
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[0].contains("one two one"), "{:?}", rows);
    }

    #[test]
    fn the_bookmarked_line_rows_cut_copy_keep_and_invert() {
        let text = "one\ntwo\nthree\nfour\n";
        let mut app = app(text);
        // The rows that need a bookmark say so, in the window's words.
        app.run(Action::RemoveBookmarkedLines);
        assert_eq!(app.message(), Some("No bookmarked lines"));
        app.tab_mut().editor.doc.toggle_bookmark(1);
        app.tab_mut().editor.doc.toggle_bookmark(3);
        // A copy takes the two lines and leaves the document alone.
        app.run(Action::CopyBookmarkedLines);
        assert_eq!(app.clipboard.as_deref(), Some("two\nfour"));
        assert_eq!(app.message(), Some("Copied 2 bookmarked line(s)"));
        assert_eq!(app.tab().editor.doc.text(), text);
        // A cut takes them out, break and all, so no blank row is left behind.
        app.run(Action::CutBookmarkedLines);
        assert_eq!(app.message(), Some("Cut 2 bookmarked line(s)"));
        assert_eq!(app.tab().editor.doc.text(), "one\nthree\n");
        // Keeping the marked lines drops every other one.
        let mut app = self::app("one\ntwo\nthree\nfour\n");
        app.tab_mut().editor.doc.toggle_bookmark(1);
        app.run(Action::RemoveNonBookmarkedLines);
        assert_eq!(app.message(), Some("Kept 1 bookmarked line(s)"));
        assert_eq!(app.tab().editor.doc.text(), "two\n");
        // Inverting turns every line's mark round, and the bar counts what is
        // left marked: four lines and the empty one after the last break.
        let mut app = self::app("one\ntwo\nthree\nfour\n");
        app.tab_mut().editor.doc.toggle_bookmark(1);
        app.run(Action::InverseBookmarks);
        assert_eq!(app.message(), Some("4 of 5 line(s) bookmarked"));
        assert!(!app.tab().editor.doc.is_bookmarked(1));
        assert!(app.tab().editor.doc.is_bookmarked(0));
        // The paste row cannot read a terminal's clipboard back, and says where
        // the paste key is instead of doing nothing.
        app.run(Action::PasteToBookmarkedLines);
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("paste key"), "{said}");
    }

    #[test]
    fn the_mark_chip_bookmarks_the_line_a_match_lands_on() {
        let mut app = app("one\ntwo\n");
        app.run(Action::Find);
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        // Tab stands on the marks; the eighth is `B`, the bookmark chip that is
        // the window's Mark tab read in a terminal.
        for _ in 0..8 {
            app.handle(Key::Tab);
        }
        app.handle(Key::Char(' '));
        // Back to the field, where Enter walks to the match.
        app.handle(Key::Tab);
        app.handle(Key::Tab);
        app.handle(Key::Enter);
        assert!(app.tab().editor.doc.is_bookmarked(0));
        // The dot is the one the margin already draws for a bookmark, so the
        // two ways of marking a line look alike.
        let rows = drawn(&mut app, 48, 6);
        assert!(rows[0].contains('\u{2022}'), "{:?}", rows);
    }

    #[test]
    fn a_vertical_split_draws_two_panes_and_a_divider() {
        let mut app = app("one\ntwo\n");
        app.run(Action::SplitVertical);
        let rows = drawn(&mut app, 60, 6);
        // Sixty columns, one of them the divider: thirty either side of it, the
        // first pane numbered from the left edge and the second from its own.
        assert_eq!(rows[0].chars().nth(29), Some('│'), "{:?}", rows);
        assert!(rows[0].starts_with("1   one"), "{:?}", rows);
        let right: String = rows[0].chars().skip(30).collect();
        assert!(right.starts_with("1"), "the second pane drew {right:?}");
        assert!(right.trim_start_matches('1').trim().is_empty(), "{right:?}");
        // Both panes run the whole height above the status bar.
        assert_eq!(rows[4].chars().nth(29), Some('│'), "{:?}", rows);
        assert!(!rows[5].contains('│'), "the bar is not divided: {:?}", rows);
    }

    #[test]
    fn a_split_gives_each_pane_its_own_document_and_f6_moves_between_them() {
        let mut app = app("one\n");
        app.run(Action::SplitVertical);
        // The keyboard is in the left pane, so a letter goes into the file that
        // was there before the split.
        app.handle(Key::Char('x'));
        assert_eq!(app.tab().editor.doc.text().as_str(), "xone\n");
        // F6 is this front-end's own chord, because the window focuses a pane
        // with the mouse and a terminal has none.
        app.handle(Key::Function(6));
        assert_eq!(
            app.tab().editor.doc.path(),
            None,
            "the blank page is in front after F6"
        );
        app.handle(Key::Char('y'));
        assert_eq!(app.tab().editor.doc.text().as_str(), "y");
        let rows = drawn(&mut app, 60, 6);
        // The left pane still shows the file it had, untouched by the letter the
        // other pane just took.
        // The typed line carries the change-history bar in the gutter's last
        // cell, so the row reads: the number, the bookmark's blank, the fold's
        // blank, the bar.
        assert!(rows[0].starts_with("1  \u{2588}xone"), "{:?}", rows);
        // The right pane holds one empty line and nothing under it, so the row
        // below its number is the pane's own blank.
        assert!(
            rows[1].chars().skip(30).all(|ch| ch == ' '),
            "{:?}",
            rows[1]
        );
        // And F6 comes back to where it started.
        app.handle(Key::Function(6));
        assert_eq!(app.tab().editor.doc.text().as_str(), "xone\n");
    }

    #[test]
    fn a_horizontal_split_stacks_the_panes_under_a_row_of_dividers() {
        let mut app = app("one\ntwo\n");
        app.run(Action::SplitHorizontal);
        let rows = drawn(&mut app, 40, 8);
        // Seven rows of text, one of them the divider: three above, three below.
        assert!(rows[0].starts_with("1   one"), "{:?}", rows);
        assert!(rows[3].trim_end().chars().all(|ch| ch == '─'), "{:?}", rows[3]);
        assert_eq!(rows[3].chars().count(), 40, "{:?}", rows);
        // The lower pane numbers its own document from one again.
        assert!(rows[4].trim_end().ends_with('1'), "{:?}", rows[4]);
        assert!(!rows[4].contains("│"), "a stacked split has no column");
    }

    #[test]
    fn unsplitting_keeps_both_documents_as_tabs() {
        let mut app = app("one\n");
        app.run(Action::SplitVertical);
        app.handle(Key::Function(6));
        app.handle(Key::Char('y'));
        app.run(Action::Unsplit);
        // Two documents, the strip naming both, and no divider anywhere.
        let rows = drawn(&mut app, 60, 8);
        assert!(rows[0].contains("[No Name]"), "{:?}", rows);
        assert!(!rows.join("").contains('│'), "{:?}", rows);
        assert_eq!(app.tabs.len(), 2, "the second document was dropped");
        // The document the split opened with and nobody typed in is dropped
        // rather than carried back as a third tab.
        let mut app = self::tests::app("one\n");
        app.run(Action::SplitVertical);
        app.run(Action::Unsplit);
        assert_eq!(app.tabs.len(), 1);
    }

    /// The colour `tone` is drawn in, with the highlights that sit on top of it
    /// taken back off.
    ///
    /// A cell carries one tone, so the band behind the caret's line and the tint
    /// on a smart occurrence replace the ink rather than layering under it. A test
    /// that asks which colour a word is drawn in is asking about the ink, and the
    /// band and the tint have tests of their own.
    fn ink(tone: Tone) -> Tone {
        match tone {
            Tone::LitText | Tone::BandText => Tone::Text,
            Tone::LitKeyword | Tone::BandKeyword => Tone::Keyword,
            Tone::LitType | Tone::BandType => Tone::Type,
            Tone::LitString | Tone::BandString => Tone::String,
            Tone::LitComment | Tone::BandComment => Tone::Comment,
            Tone::LitNumber | Tone::BandNumber => Tone::Number,
            Tone::LitFunction | Tone::BandFunction => Tone::Function,
            Tone::LitOperator | Tone::BandOperator => Tone::Operator,
            Tone::LitPreprocessor | Tone::BandPreprocessor => Tone::Preprocessor,
            other => other,
        }
    }

    /// The tone of `word` on the row it is drawn on, if that row is on screen.
    ///
    /// The ink, not the highlights: a word on the caret's line is banded, and the
    /// question these tests ask is which colour the lexer gave it.
    fn tone_of(app: &mut App, word: &str) -> Option<Tone> {
        let mut grid = Grid::new(60, 8);
        app.draw(&mut grid);
        for row in 0..8 {
            let line: String = (0..60).map(|col| grid.get(row, col).ch).collect();
            if let Some(at) = line.find(word) {
                return Some(ink(grid.get(row, at).tone));
            }
        }
        None
    }

    #[test]
    fn the_switches_describe_the_documents_the_launch_named() {
        let path = temp("launch.txt");
        std::fs::write(&path, "one\ntwo\nthree\n").expect("the file");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        let launch = nn_shared::cli::parse([
            "-nosession",
            "-ro",
            "-L",
            "Haskell",
            "-p",
            "3,2",
            &path.display().to_string(),
        ])
        .expect("a valid command line");
        app.apply_launch(&launch);
        // The whole point of `-ro`: the buffer refuses the edit, which is what
        // the flag means everywhere else in the shell.
        assert!(app.editor().doc.is_read_only());
        // `-p` is one-based, and the pair is a line and a column.
        assert_eq!(app.editor().caret_line(), 2);
        assert_eq!(app.editor().caret_column(), 1);
        // `newtype` is a word Haskell's definition knows and the fallback lexer
        // does not, so the tone is what tells the two apart.
        app.editor().doc.set_read_only(false);
        app.tabs[0].editor.doc.set_text("newtype Foo = Foo");
        app.tabs[0].relex();
        assert_eq!(tone_of(&mut app, "newtype"), Some(Tone::Keyword));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn full_read_only_marks_every_document_and_read_only_only_the_named_ones() {
        // `-ro` is about the files the command line named, `-fullReadOnly` about
        // every document the run opens -- the session's tabs among them. The two
        // are told apart by a session planted in a configuration directory of its
        // own, so the file of whoever runs the suite is never read.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("fullro-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp")).expect("a folder");
        let planted = temp("planted-ro.txt");
        std::fs::write(&planted, "planted\n").expect("the file");
        let named = temp("named-ro.txt");
        std::fs::write(&named, "named\n").expect("the file");
        std::fs::write(
            home.join("npp").join("session.txt"),
            format!("tab 0 0 {}\nactive 0\n", planted.display()),
        )
        .expect("the session");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let text = named.display().to_string();
        let one = nn_shared::cli::parse(["-ro", &text]).expect("a command line");
        let named_only = App::open_args(&one).expect("open");
        let all = nn_shared::cli::parse(["-fullReadOnly", &text]).expect("a command line");
        let every = App::open_args(&all).expect("open");
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let read_only = |app: &App, path: &Path| {
            app.tabs
                .iter()
                .find(|tab| tab.editor.doc.path() == Some(path))
                .is_some_and(|tab| tab.editor.doc.is_read_only())
        };
        assert!(read_only(&named_only, &named));
        assert!(
            !read_only(&named_only, &planted),
            "-ro marked a tab the line did not name"
        );
        assert!(read_only(&every, &named));
        assert!(
            read_only(&every, &planted),
            "-fullReadOnly missed a tab the session opened"
        );
        let _ = std::fs::remove_file(&planted);
        let _ = std::fs::remove_file(&named);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_typo_in_a_run_command_is_named_on_the_message_row() {
        // The macro is left as written into the command, so the shell is handed
        // `$(CURRNET_LINE)` and complains about it in its own words. This row is
        // the one that says which name was meant to be one.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("run-typo-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp")).expect("a folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let mut app = app("one\n");
        prompt(&mut app, Action::Run, "true $(CURRNET_LINE)");
        let message = app.message().unwrap_or_default().to_string();
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        assert!(message.contains("no macro $(CURRNET_LINE)"), "{message}");
        assert!(message.contains("Tab completes"), "{message}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn run_asks_for_a_line_and_remembers_it_in_the_menu() {
        // The reference's F5. The row opens the prompt rather than a box, and
        // what is typed is remembered before it runs -- a command that failed
        // is the one a reader wants to fix and try again. `true` is the command
        // because this test is about the wiring, not about the shell.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("run-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp")).expect("a folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let mut app = app("one\n");
        app.run(Action::Run);
        assert!(app.prompt.is_open(), "F5 does not open the prompt");
        prompt(&mut app, Action::Run, "true");
        let saved: Vec<String> = app
            .settings
            .runs
            .commands()
            .iter()
            .map(|command| command.command.clone())
            .collect();
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        assert_eq!(saved, ["true"], "the command did not reach the Run menu");
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("running true"), "{message}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn ctrl_o_in_the_run_field_browses_for_the_program_and_writes_it_in() {
        // The Run dialog's `...`, in cells: the field asks for the browser, the
        // browser answers with a file, and the file becomes the first word of
        // the line with the arguments left where they were.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("run-browse");
        let dir = temp("run-browse-doc");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        // A name with a space in it, so the quoting is tested through the shell
        // rather than only in `nn_shared`.
        let program = dir.join("my cc");
        std::fs::write(&program, "#!/bin/sh\n").expect("a file");
        std::fs::write(dir.join("aaa"), "#!/bin/sh\n").expect("a file");
        let doc = dir.join("notes.txt");
        std::fs::write(&doc, "one\ntwo\n").expect("a document");
        let mut app = app("one\ntwo\n");
        // The document's own folder is where the box opens, so the tab has to
        // have a path: a new buffer has none, and the box would show the folder
        // the editor was started in.
        app.tabs[0].editor.doc.set_path(&doc);
        app.run(Action::Run);
        for ch in "gcc -O2".chars() {
            app.handle(Key::Char(ch));
        }
        // The chord is the terminal's `...`: the box opens on the document's own
        // folder, with the program job rather than the open-files one.
        app.handle(Key::Ctrl('o'));
        assert!(app.browser.is_open(), "Ctrl+O opened nothing");
        assert_eq!(app.browser.caption(), " Program to Run ", "the wrong job");
        // Typing filters the listing, as the open-files box does, and `Enter` on
        // the one row answers the field rather than opening a tab.
        for ch in "my".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert!(!app.browser.is_open(), "the box stayed up over its answer");
        assert_eq!(app.tabs.len(), 1, "the program was opened as a document");
        assert!(app.prompt.is_open(), "the field closed on its own answer");
        // The path, quoted for the space in it, in front of the arguments that
        // were already typed: the line is rebuilt by `nn_shared::runfield`.
        assert_eq!(app.prompt.text(), format!("'{}' -O2", program.display()));
        app.prompt.close();
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_a_command_printed_lands_in_a_read_only_buffer() {
        // The console the reference has a window for. In a cell grid the place
        // for text is a buffer, and it is read-only so the console cannot be
        // edited into a lie about what the command said.
        let mut app = app("one\n");
        let output = nn_core::run::Output {
            code: Some(0),
            text: "compiled\n".to_string(),
        };
        app.show_run_output("make", &output);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tab().editor.doc.text().as_str(), "compiled\n");
        assert!(app.tab().editor.doc.is_read_only());
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("make: exited 0"), "{message}");
        // A command that failed says the status it failed with, and the bar
        // marks the sentence as a refusal.
        let failed = nn_core::run::Output {
            code: Some(2),
            text: String::new(),
        };
        app.show_run_output("make", &failed);
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("exited with 2"), "{message}");
    }

    #[test]
    fn a_running_command_brings_the_loop_back_until_its_output_lands() {
        let mut app = app("one\n");
        assert_eq!(app.tick_ms(), TICK_MS);
        // The channel is not an event, so the loop shortens its sleep for as long
        // as a command is out: without that the output would wait for a keypress.
        app.running.start("printf", "printf out", None);
        assert_eq!(app.tick_ms(), RUNNING_TICK_MS);
        for _ in 0..200 {
            app.pump_runs();
            if app.tabs.len() > 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(app.tabs.len(), 2, "the output opened a tab");
        assert_eq!(app.tab().editor.doc.text().as_str(), "out");
        assert!(app.tab().editor.doc.is_read_only());
        // And once it is in, the loop goes back to its own cadence.
        assert_eq!(app.tick_ms(), TICK_MS);
    }

    #[test]
    fn monitoring_covers_the_named_files_and_the_all_switch_covers_the_session() {
        // `-monitor` is `-ro`'s set -- the files the line named -- and
        // `-monitoringMode` is `-fullReadOnly`'s: every document the run opens,
        // the session's tabs among them. The two are told apart by a session
        // planted in a configuration directory of its own, so the file of
        // whoever runs the suite is never read.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("monitor-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp")).expect("a folder");
        let planted = temp("planted-monitor.txt");
        std::fs::write(&planted, "planted\n").expect("the file");
        let named = temp("named-monitor.txt");
        std::fs::write(&named, "named\n").expect("the file");
        std::fs::write(
            home.join("npp").join("session.txt"),
            format!("tab 0 0 {}\nactive 0\n", planted.display()),
        )
        .expect("the session");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let text = named.display().to_string();
        let one = nn_shared::cli::parse(["-monitor", &text]).expect("a command line");
        let named_only = App::open_args(&one).expect("open");
        let all = nn_shared::cli::parse(["-monitoringMode", &text]).expect("a command line");
        let every = App::open_args(&all).expect("open");
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let watched = |app: &App, path: &Path| {
            app.tabs
                .iter()
                .find(|tab| tab.editor.doc.path() == Some(path))
                .is_some_and(|tab| tab.monitoring)
        };
        assert!(watched(&named_only, &named));
        assert!(
            !watched(&named_only, &planted),
            "-monitor marked a tab the line did not name"
        );
        assert!(watched(&every, &named));
        assert!(
            watched(&every, &planted),
            "-monitoringMode missed a tab the session opened"
        );
        let _ = std::fs::remove_file(&planted);
        let _ = std::fs::remove_file(&named);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_missing_session_file_comes_back_as_a_placeholder_when_the_row_is_on() {
        // The reference's Remember inaccessible files: with the switch on, a
        // session entry whose file is gone comes back as an empty read-only tab
        // instead of vanishing from the session in silence. The session is
        // planted in a configuration directory of its own, so the file of
        // whoever runs the suite is never read.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("inaccessible-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp")).expect("a folder");
        let present = temp("inaccessible-present.txt");
        std::fs::write(&present, "here\n").expect("the file");
        let gone = temp("inaccessible-gone.txt");
        let _ = std::fs::remove_file(&gone);
        std::fs::write(
            home.join("npp").join("session.txt"),
            format!(
                "tab 0 0 {}\ntab 0 0 {}\nactive 1\n",
                present.display(),
                gone.display()
            ),
        )
        .expect("the session");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let launch = nn_shared::cli::parse(Vec::<String>::new()).expect("a command line");
        // Off, which is the default and what this build did before the row
        // existed: the entry is dropped, so one tab comes back.
        let off = App::open_args(&launch).expect("open");
        assert_eq!(off.tabs.len(), 1, "the missing entry was kept");
        // On, it is a tab: empty, read-only, and carrying the path so a Reload
        // from Disk has somewhere to read from and a save cannot write over a
        // file that is merely not mounted.
        std::fs::write(
            home.join("npp").join("settings.txt"),
            "remember_inaccessible on\n",
        )
        .expect("the settings");
        let on = App::open_args(&launch).expect("open");
        let placeholder = on
            .tabs
            .iter()
            .find(|tab| tab.editor.doc.path() == Some(gone.as_path()));
        let placeholder = placeholder.expect("the missing entry came back");
        assert!(placeholder.editor.doc.is_read_only());
        assert_eq!(placeholder.editor.doc.text(), "");
        assert!(!placeholder.editor.doc.is_dirty());
        // The file that is there is still read, so the two entries are told
        // apart by what happened to them and not by the switch.
        assert!(on
            .tabs
            .iter()
            .any(|tab| tab.editor.doc.path() == Some(present.as_path())));
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_file(&present);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_launch_without_plugins_reads_no_folder_and_the_reload_row_says_so() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("noplugin-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp").join("plugins")).expect("a folder");
        // A file that is not a module. The scan reports it as a failure, which is
        // how this test tells a folder that was read from one that was not: it is
        // the half of `-noPlugin` that has effects, since a scan runs each module
        // it finds.
        std::fs::write(
            home.join("npp").join("plugins").join("junk.wasm"),
            b"not a module",
        )
        .expect("the file");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let plain = nn_shared::cli::parse(Vec::<String>::new()).expect("a command line");
        let scanned = App::open_args(&plain).expect("open");
        let launch = nn_shared::cli::parse(["-noPlugin"]).expect("a command line");
        let mut quiet = App::open_args(&launch).expect("open");
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        assert_eq!(scanned.plugins.failures(), 1, "the folder was not read");
        assert_eq!(quiet.plugins.failures(), 0, "-noPlugin read the folder");
        // And the reload row cannot undo the switch by reading it now.
        quiet.run(Action::ReloadPlugins);
        assert_eq!(quiet.plugins.failures(), 0, "the reload row read it anyway");
        let said = quiet.message().unwrap_or_default().to_string();
        assert!(said.contains("-noPlugin"), "{said}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_language_switch_takes_a_user_defined_language_and_the_page_switch_refuses() {
        // The languages come from a configuration folder of this test's own, so
        // a definition on the machine that runs the suite changes nothing here.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("udl-launch-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp")).expect("a folder");
        std::fs::write(
            home.join("npp").join("userDefineLang.xml"),
            concat!(
                r#"<UserLang name="Logfile" ext="log">"#,
                r#"<KeywordLists><Keywords name="Keywords1">ERROR</Keywords></KeywordLists>"#,
                "</UserLang>",
            ),
        )
        .expect("the language");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let path = temp("refuse-launch.txt");
        // A leading space keeps the caret off the word: the cell the caret
        // stands on is drawn in its own tone, and the word it stands on is
        // tinted by smart highlighting. What is being asked here is the lexer.
        std::fs::write(&path, " ERROR\n").expect("the file");
        let text = path.display().to_string();
        // `-udl` names one of the definitions the file holds, and the document
        // comes up highlighted by it without a second launch.
        let udl = nn_shared::cli::parse(["-nosession", "-udl=Logfile", &text])
            .expect("a command line");
        let mut language = App::open_args(&udl).expect("open");
        assert_eq!(language.tabs[language.active].language, Language::Udl(0));
        assert_eq!(tone_of(&mut language, "RROR"), Some(Tone::Keyword));
        // A name that is in no definition is said out loud rather than dropped.
        let nope = nn_shared::cli::parse(["-nosession", "-udl=Nope", &text])
            .expect("a command line");
        let unknown = App::open_args(&nope).expect("open");
        assert_eq!(
            unknown.message(),
            Some("No user-defined language called Nope")
        );
        // A page is the one switch left that a cell grid cannot carry.
        let print = nn_shared::cli::parse(["-nosession", "-quickPrint", &text])
            .expect("a command line");
        let printing = App::open_args(&print).expect("open");
        assert_eq!(
            printing.message(),
            Some("-quickPrint: printing is the window's")
        );
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&home);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_launch_with_no_session_reads_no_session_and_a_launch_without_it_does() {
        // The switch is the difference between a tab list that comes from this
        // machine and one that comes from the command line alone, so the test
        // plants a session in a configuration directory of its own: the file of
        // whoever runs the suite is never read or written.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("launch-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp")).expect("a folder");
        let planted = temp("planted.txt");
        std::fs::write(&planted, "planted\n").expect("the file");
        std::fs::write(
            home.join("npp").join("session.txt"),
            format!("tab 0 0 {}\nactive 0\n", planted.display()),
        )
        .expect("the session");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let plain = nn_shared::cli::parse(Vec::<String>::new()).expect("a command line");
        let with = App::open_args(&plain).expect("open");
        let quiet = nn_shared::cli::parse(["-nosession"]).expect("a command line");
        let without = App::open_args(&quiet).expect("open");
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let holds_planted = |app: &App| {
            app.tabs
                .iter()
                .any(|tab| tab.editor.doc.path() == Some(planted.as_path()))
        };
        assert!(holds_planted(&with), "the session did not come back");
        assert!(!holds_planted(&without), "-nosession read the session");
        let _ = std::fs::remove_file(&planted);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_new_document_takes_the_preferences_the_dialog_set() {
        let mut app = app("one\n");
        app.settings.new_eol = EolMode::CrLf;
        app.settings.new_encoding = Encoding::Utf8Bom;
        // The language by name, because that is what the settings hold and what a
        // language file dropped in the folder cannot shift.
        app.settings.new_language = Some("Haskell".to_string());
        app.new_document();
        let doc = &app.editor().doc;
        assert_eq!(doc.eol(), EolMode::CrLf);
        assert_eq!(doc.encoding(), Encoding::Utf8Bom);
        // A brand new buffer has nothing to save, whatever it was created with.
        assert!(!doc.is_dirty(), "a new buffer claims unsaved work");
        // And it is coloured as the language the row names: `newtype` is a word
        // Haskell's definition knows and the fallback lexer does not, so the tone
        // is the one fact that tells the two apart.
        type_in(&mut app, "newtype Foo = Foo");
        assert_eq!(tone_of(&mut app, "newtype"), Some(Tone::Keyword));
        // The same words in a buffer with no language set are drawn as plain
        // code, which is what makes the assertion above about the setting.
        let mut plain = self::tests::app("");
        plain.new_document();
        type_in(&mut plain, "newtype Foo = Foo");
        assert_ne!(tone_of(&mut plain, "newtype"), Some(Tone::Keyword));
    }

    #[test]
    fn moving_a_document_to_the_other_view_takes_the_focus_with_it() {
        let mut app = app("one\n");
        app.run(Action::SplitVertical);
        // The focused pane holds one document, so moving it empties that pane and
        // the split goes with it: a view with nothing in it is not a view.
        app.run(Action::MoveToOtherView);
        assert_eq!(app.tabs.len(), 1);
        let rows = drawn(&mut app, 60, 6);
        assert!(!rows.join("").contains('│'), "{:?}", rows);
        // With two documents the pane keeps one of them and the split stays, and
        // the document that moved is the one being typed into.
        let mut app = self::tests::app("one\n");
        app.new_document();
        app.run(Action::SplitVertical);
        app.run(Action::MoveToOtherView);
        let rows = drawn(&mut app, 60, 6);
        assert!(rows[0].chars().nth(29) == Some('│'), "{:?}", rows);
        assert_eq!(app.tab().editor.doc.path(), None, "the focus did not follow");
    }

    #[test]
    fn a_brace_jump_lands_on_the_bracket_that_balances_it() {
        let mut app = app("a{b}c\n");
        app.editor().set_caret(1);
        app.run(Action::GotoBrace);
        // The bracket the caret is beside, and the one that closes it.
        assert_eq!(app.tab().editor.caret(), 3);
        // And back again, from the closing side.
        app.run(Action::GotoBrace);
        assert_eq!(app.tab().editor.caret(), 1);
        // Nesting is counted rather than guessed at: the first `}` closes the
        // inner brace, not the one the caret is beside.
        let mut app = self::tests::app("f{a{b}c}d\n");
        app.editor().set_caret(1);
        app.run(Action::GotoBrace);
        assert_eq!(app.tab().editor.caret(), 7);
        // A jump that goes nowhere says so instead of doing nothing, which is
        // the one thing a reader pressing a key twice cannot tell apart.
        let mut app = self::tests::app("no brackets here\n");
        app.run(Action::GotoBrace);
        assert_eq!(app.message(), Some("No matching brace here"));
        assert_eq!(app.tab().editor.caret(), 0, "the caret moved anyway");
    }

    #[test]
    fn select_between_braces_takes_the_text_and_not_the_brackets() {
        let mut app = app("a{bcd}e\n");
        app.editor().set_caret(1);
        app.run(Action::SelectBetweenBraces);
        assert_eq!(app.tab().editor.selected_text(), "bcd");
        // Nothing beside a bracket means nothing to select, and the bar says so.
        let mut app = self::tests::app("plain\n");
        app.run(Action::SelectBetweenBraces);
        assert_eq!(app.message(), Some("No matching brace here"));
        assert_eq!(app.tab().editor.selection_len(), 0);
    }

    #[test]
    fn begin_end_select_marks_a_place_then_takes_the_range() {
        let mut app = app("abcdef\n");
        app.editor().set_caret(1);
        app.run(Action::BeginEndSelect);
        assert_eq!(
            app.message(),
            Some("Select from here: move the caret, then run it again")
        );
        // The mark survives the moves, which is the whole point of it.
        app.editor().set_caret(4);
        app.run(Action::BeginEndSelect);
        assert_eq!(app.tab().editor.selected_text(), "bcd");
        // The mark is spent, so a third run marks a new place rather than
        // selecting the same range a second time.
        app.run(Action::BeginEndSelect);
        assert_eq!(
            app.message(),
            Some("Select from here: move the caret, then run it again")
        );
    }

    #[test]
    fn a_half_finished_selection_belongs_to_its_own_document() {
        // A terminal has no click to clear a stale mark, so the mark is kept on
        // the tab: the same command in another document starts a new one.
        let mut app = app("abcdef\n");
        app.editor().set_caret(1);
        app.run(Action::BeginEndSelect);
        app.run(Action::New);
        assert_eq!(app.tabs.len(), 2);
        app.run(Action::BeginEndSelect);
        assert_eq!(
            app.message(),
            Some("Select from here: move the caret, then run it again"),
            "the mark from the other document completed a selection here"
        );
        assert_eq!(app.tab().editor.selection_len(), 0);
    }

    #[test]
    fn cloning_the_document_puts_a_second_view_of_it_in_the_other_pane() {
        let mut app = app("one\ntwo\n");
        app.editor().goto_line(1);
        let caret = app.editor().caret();
        app.run(Action::CloneToOtherView);
        let split = app.other.as_ref().expect("no split");
        assert_eq!(split.tabs.len(), 1, "the blank page was cloned beside");
        assert_eq!(split.tabs[0].editor.caret(), caret, "the clone moved the caret");
        assert_eq!(split.tabs[0].editor.doc.text(), app.tabs[0].editor.doc.text());
        assert_eq!(
            split.tabs[0].group, app.tabs[0].group,
            "the two tabs are separate documents, not one file in two views"
        );
        // The focus stays where the reader was reading; a clone is made to watch
        // two places in one file, not to move the keyboard.
        assert!(!app.focused_second);
        assert_eq!(app.message(), Some("cloned [No Name] to the other view"));
        // And no second copy of the file is made to bring them into step: the two
        // stamps are set as the clone is built.
        assert_eq!(app.tabs[0].mirror_rev, app.tabs[0].editor.doc.revision());
        assert_eq!(split.tabs[0].mirror_rev, split.tabs[0].editor.doc.revision());
    }

    #[test]
    fn a_keystroke_in_one_view_reaches_the_other() {
        let mut app = app("one\n");
        app.run(Action::CloneToOtherView);
        app.handle(Key::Char('X'));
        // The frame is what copies the text across, so nothing is asserted before
        // one has been drawn.
        drawn(&mut app, 40, 6);
        let twin = &app.other.as_ref().expect("split").tabs[0];
        assert_eq!(twin.editor.doc.text(), "Xone\n");
        assert_eq!(twin.mirror_rev, twin.editor.doc.revision());
        // The other way round as well: the clone is a document with a caret, so
        // typing over there comes back here.
        app.run(Action::FocusOtherView);
        app.handle(Key::Char('Y'));
        drawn(&mut app, 40, 6);
        assert_eq!(app.tabs[0].editor.doc.text(), "YXone\n");
        assert_eq!(
            app.other.as_ref().expect("split").tabs[0].editor.doc.text(),
            "YXone\n"
        );
    }

    #[test]
    fn saving_one_view_clears_the_unsaved_mark_on_both() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = temp("clone-save.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.run(Action::CloneToOtherView);
        app.handle(Key::Char('!'));
        drawn(&mut app, 40, 6);
        assert!(app.tabs[0].editor.doc.is_dirty());
        assert!(app.other.as_ref().expect("split").tabs[0].editor.doc.is_dirty());
        app.run(Action::Save);
        drawn(&mut app, 40, 6);
        assert!(!app.tabs[0].editor.doc.is_dirty());
        assert!(
            !app.other.as_ref().expect("split").tabs[0].editor.doc.is_dirty(),
            "the twin still says the file differs from itself"
        );
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "!one\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rotating_a_split_turns_it_a_quarter_and_a_narrow_terminal_refuses_one() {
        let mut app = app("one\n");
        app.run(Action::SplitVertical);
        app.run(Action::RotateSplit);
        let rows = drawn(&mut app, 60, 8);
        assert!(!rows.join("").contains('│'), "{:?}", rows);
        assert!(rows[3].trim_end().chars().all(|ch| ch == '─'), "{:?}", rows);
        // A terminal sixteen columns wide cannot hold two panes of eight, and
        // says so rather than drawing two slivers.
        let mut app = self::tests::app("one\n");
        drawn(&mut app, 16, 6);
        app.run(Action::SplitVertical);
        assert_eq!(app.message(), Some("the terminal is too small to split"));
        let rows = drawn(&mut app, 16, 6);
        assert!(!rows.join("").contains('│'), "{:?}", rows);
        // And F6 with one pane says where the split is not.
        app.handle(Key::Function(6));
        assert_eq!(app.message(), Some("the window is not split"));
    }

    #[test]
    fn a_bookmark_puts_a_dot_in_the_margin_and_f2_walks_to_it() {
        let mut app = app("one\ntwo\nthree\n");
        // F2 with nothing marked says so, rather than doing nothing in silence.
        app.handle(Key::Function(2));
        assert_eq!(app.message(), Some("no bookmarks"));
        // Ctrl+F2 marks the caret's line, and the margin says which one.
        app.handle(Key::CtrlFunction(2));
        assert!(app.tab().editor.doc.is_bookmarked(0));
        let rows = drawn(&mut app, 30, 8);
        assert!(rows[0].contains('\u{2022}'), "{:?}", rows);
        assert!(!rows[1].contains('\u{2022}'), "{:?}", rows);
        // Another line, another mark, and F2 comes back round to the first.
        app.handle(Key::Down);
        app.handle(Key::Down);
        app.handle(Key::CtrlFunction(2));
        assert!(app.tab().editor.doc.is_bookmarked(2));
        app.handle(Key::Function(2));
        assert_eq!(app.tab().editor.caret_line(), 0, "F2 wrapped past the end");
        // Shift+F2 walks the other way, and Clear All empties the margin.
        app.handle(Key::ShiftFunction(2));
        assert_eq!(app.tab().editor.caret_line(), 2);
        app.run(Action::ClearBookmarks);
        assert_eq!(app.tab().editor.doc.bookmark_count(), 0);
        let rows = drawn(&mut app, 30, 8);
        assert!(rows.iter().all(|row| !row.contains('\u{2022}')), "{:?}", rows);
    }

    #[test]
    fn a_mark_that_cannot_light_says_why_on_the_shells_own_line() {
        let mut app = app("one two one\n");
        app.run(Action::Find);
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        // Seven tabs from the field: case, word, the three readings, wrap, and
        // the selection mark, which has nothing to stand on.
        for _ in 0..7 {
            app.handle(Key::Tab);
        }
        app.handle(Key::Char(' '));
        assert_eq!(app.message(), Some("select the text to search in"));
        // The bar kept the whole document: the count is still both matches.
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[4].contains("0/2"), "{:?}", rows);
    }

    #[test]
    fn walking_past_the_last_match_wraps_in_the_shell_until_the_mark_is_pressed() {
        // The bar's wrap mark is remembered in the settings file: the same
        // lock, and a folder of this test's own.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        own_config("find-wrap");
        let mut app = app("one two one\n");
        app.run(Action::Find);
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        // Down three times wraps round to the first match, which is what a
        // search does by default.
        for _ in 0..3 {
            app.handle(Key::Down);
        }
        assert_eq!(app.tab().editor.selection_start(), 0);
        // Wrap off: the sixth tab is that mark, and pressing it stops the wrap.
        for _ in 0..6 {
            app.handle(Key::Tab);
        }
        app.handle(Key::Char(' '));
        for _ in 0..3 {
            app.handle(Key::Down);
        }
        assert_eq!(
            app.tab().editor.selection_start(),
            8,
            "the search wrapped with the mark off"
        );
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[4].contains("2/2"), "{:?}", rows);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_regex_typed_in_the_bar_is_the_pattern_the_document_is_walked_by() {
        // The bar's three reading marks are remembered in the settings file:
        // the same lock, and a folder of this test's own.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        own_config("find-regex");
        let mut app = app("a.c abc\n");
        app.run(Action::Find);
        for ch in "a.c".chars() {
            app.handle(Key::Char(ch));
        }
        // Five tabs from the field: case, word, and the three ways to read the
        // pattern. The last one is `.*`, and Space presses it.
        for _ in 0..5 {
            app.handle(Key::Tab);
        }
        app.handle(Key::Char(' '));
        // The bar takes the row above the status line: four rows of document,
        // then the pattern, then the bar's own line.
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[4].contains("0/2"), "{:?}", rows);
        // The arrows walk the matches from any focus, and the second one is the
        // `abc` that only a regex reads as a match.
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.selection_start(), 0);
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[4].contains("1/2"), "{:?}", rows);
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.selection_start(), 4);
        let _ = rows;
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn the_find_bar_keeps_its_arrows_while_lines_wrap() {
        // A pattern with two matches on one long line: Down in the bar means the
        // match after, not the row below, even though the document wraps.
        let text = format!("{} needle {} needle\n", "x".repeat(200), "y".repeat(200));
        let mut app = no_bar(App::with_document(Document::from_text(&text)));
        *app.settings_mut() = Settings {
            wrap: true,
            ..Settings::default()
        };
        app.apply_settings();
        // A frame first: the row motion works in the cells the last frame drew,
        // so without one it has no width to divide by and declines for that
        // reason instead of this one.
        drawn(&mut app, 40, 6);
        app.run(Action::Find);
        for ch in "needle".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.selection_start(), 201);
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.selection_start(), 409);
    }

    #[test]
    fn a_document_is_coloured_a_page_at_a_time() {
        use nn_core::lexer::style::KEYWORD;
        let mut text = String::new();
        for line in 0..5_000 {
            text.push_str(&format!("fn f{line}() {{}}\n"));
        }
        let mut app = app(&text);
        // The page the tab was built with is coloured; the far end of the file
        // is not, and that is the whole point: colouring it was 906 ms of a
        // still frame on a document this size.
        assert_eq!(app.tab().editor.doc.line_styles(0)[0], KEYWORD);
        assert_eq!(app.tab().editor.doc.line_styles(4_000)[0], 0);
        // A frame that shows those lines is what colours them.
        app.tab_mut().editor.goto_position(4_000, 0);
        let _ = drawn(&mut app, 80, 24);
        assert_eq!(app.tab().editor.doc.line_styles(4_000)[0], KEYWORD);
    }

    #[test]
    fn a_big_file_shows_a_read_only_first_page_and_then_the_whole_document() {
        let path = temp("loading-big.txt");
        // Twelve thousand long lines rather than a million short ones: the
        // fixture only has to be bigger than a first page, and a test that
        // re-lexes a million lines in a debug build is a minute of the suite
        // spent on the same two assertions.
        let mut text = String::new();
        for line in 0..12_000 {
            text.push_str(&format!("{line:0>99}\n"));
        }
        assert!(text.len() > nn_core::opening::FIRST_PAGE, "the fixture is too small");
        std::fs::write(&path, &text).expect("write");
        let mut app = app("");
        assert!(app.show_file(&path));
        // The page is on screen at once, it is not the whole file, and it
        // cannot be edited: a file that is still arriving has nothing to
        // protect, so the tab refuses the keystroke rather than losing it.
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.loading.len(), 1, "the rest is not being read");
        assert!(app.tab().editor.doc.is_read_only());
        assert!(app.tab().editor.doc.len_lines() < 12_001);
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("loading"), "{said}");
        let before = app.tab().editor.doc.len_chars();
        app.handle(Key::Char('x'));
        assert_eq!(app.tab().editor.doc.len_chars(), before, "the page took an edit");
        // Then the whole document replaces the page, and the row says how much
        // of it there is.
        for _ in 0..600 {
            app.advance();
            if app.loading.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.loading.is_empty(), "the read never finished");
        assert!(!app.tab().editor.doc.is_read_only());
        assert_eq!(app.tab().editor.doc.len_lines(), 12_001);
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("lines"), "{said}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn find_all_lists_the_matches_of_the_document_in_front() {
        let mut front = app("one needle\ntwo\nthree needle\n");
        front.run(Action::Find);
        for ch in "needle".chars() {
            front.handle(Key::Char(ch));
        }
        front.run(Action::FindAll);
        assert!(front.results.is_open(), "the list stayed down");
        assert_eq!(front.results.hits().len(), 2);
        assert_eq!(front.message(), Some("\"needle\": 2 hits"));
        // Stepping to a hit puts the caret on it, which is what the list is for.
        front.open_hit(1);
        let caret = front.tab().editor.caret();
        assert_eq!(front.tab().editor.doc.char_to_line(caret), 2);
        // With no pattern there is nothing to list, and the row says so rather
        // than opening an empty list.
        let mut empty = app("one needle\n");
        empty.run(Action::FindAll);
        assert!(!empty.results.is_open());
        assert_eq!(empty.message(), Some("find all: type a pattern first"));
    }

    #[test]
    fn find_all_in_every_opened_document_reads_the_buffers_and_switches_to_them() {
        let first = temp("find-all-opened-first.txt");
        let second = temp("find-all-opened-second.txt");
        std::fs::write(&first, "a needle\n").expect("write");
        std::fs::write(&second, "b\nneedle\n").expect("write");
        let mut app = app("");
        app.tabs = vec![
            Tab::new(Document::from_file(&first).expect("first"), &UdlSet::new()),
            Tab::new(Document::from_file(&second).expect("second"), &UdlSet::new()),
        ];
        app.active = 0;
        // A third tab nobody saved: the folder search cannot see it, this one
        // must, because the command is about the buffers.
        app.tabs
            .push(Tab::new(Document::from_text("c\nneedle here\n"), &UdlSet::new()));
        app.run(Action::Find);
        for ch in "needle".chars() {
            app.handle(Key::Char(ch));
        }
        app.run(Action::FindAllOpened);
        assert_eq!(app.results.hits().len(), 3);
        assert_eq!(app.message(), Some("\"needle\": 3 hits, 3 of 3 files"));
        // The hit in the unsaved buffer switches to that buffer rather than
        // trying to open a file that does not exist.
        app.open_hit(2);
        assert_eq!(app.active, 2);
        let caret = app.tab().editor.caret();
        assert_eq!(app.tab().editor.doc.char_to_line(caret), 1);
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    /// A folder of two files that share the word `needle`, for the searches.
    ///
    /// Named per test rather than once: the tests of one binary are threads of
    /// one process, so a shared folder would be removed by whichever test
    /// finished first while the others were still searching it.
    fn search_folder(name: &str) -> std::path::PathBuf {
        let dir = temp(&format!("search-{name}"));
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("one.txt"), "nothing\nneedle here\n").expect("write");
        std::fs::write(dir.join("two.txt"), "needle again\n").expect("write");
        dir
    }

    #[test]
    fn replace_in_files_asks_with_the_count_and_writes_when_it_is_answered() {
        let dir = search_folder("replace_in_files_asks_and_writes");
        let mut app =
            no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        // The line is the search's own, with the replacement after `=>`.
        prompt(&mut app, Action::ReplaceInFiles, "needle => pin");
        // Nothing is written yet: the question is up, and it carries the count.
        assert!(app.confirm.is_open(), "no question");
        assert_eq!(
            std::fs::read_to_string(dir.join("one.txt")).unwrap(),
            "nothing\nneedle here\n"
        );
        app.handle(Key::Enter);
        assert_eq!(
            std::fs::read_to_string(dir.join("one.txt")).unwrap(),
            "nothing\npin here\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("two.txt")).unwrap(),
            "pin again\n"
        );
        // The tab in front was showing one of those files, so it was reloaded
        // rather than left with the old text and a clean flag.
        assert!(app.tabs[0].editor.doc.text().contains("pin here"));
        assert!(!app.tabs[0].editor.doc.is_dirty());
        let said = app.message.as_ref().map(|m| m.text.clone()).unwrap_or_default();
        assert!(said.contains("2 hits"), "{said}");
        assert!(said.contains("2 files"), "{said}");
    }

    #[test]
    fn a_folder_search_reads_an_unsaved_tab_before_the_disk() {
        let dir = search_folder("a_folder_search_reads_an_unsaved_tab");
        let mut app =
            no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        // The tab holds a word that is nowhere on the disk. It is found because
        // the walk asks the dirty tabs before it reads a file.
        app.tab_mut().editor.doc.set_text("nothing\nhidden here\n");
        prompt(&mut app, Action::FindInFiles, "hidden");
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.ends_with(": 1 hit"), "{said}");
        // And the other way round: `needle` is on the disk in both files and in
        // neither tab now, so the tab's text is what was searched -- one hit,
        // from the file no tab holds.
        prompt(&mut app, Action::FindInFiles, "needle");
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.ends_with(": 1 hit"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_replace_in_files_writes_an_unsaved_tab_and_leaves_its_file_alone() {
        let dir = search_folder("a_replace_in_files_writes_an_unsaved_tab");
        let mut app =
            no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        app.tab_mut().editor.doc.set_text("nothing\nneedle here\n");
        prompt(&mut app, Action::ReplaceInFiles, "needle => pin");
        assert!(app.confirm.is_open(), "no question");
        app.handle(Key::Enter);
        // The tab that held the unsaved text got the answer, and is unsaved still:
        // the file behind it was never what was matched.
        assert!(app.tabs[0].editor.doc.text().contains("pin here"));
        assert!(app.tabs[0].editor.doc.is_dirty(), "a replaced buffer is unsaved");
        assert_eq!(
            std::fs::read_to_string(dir.join("one.txt")).unwrap(),
            "nothing\nneedle here\n"
        );
        // The file no tab holds went to the disk, as it always did.
        assert_eq!(
            std::fs::read_to_string(dir.join("two.txt")).unwrap(),
            "pin again\n"
        );
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("1 unsaved"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_replace_in_files_line_without_the_arrow_asks_again_and_writes_nothing() {
        let dir = search_folder("replace_in_files_no_arrow");
        let mut app =
            no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        prompt(&mut app, Action::ReplaceInFiles, "needle");
        assert!(!app.confirm.is_open(), "a line with no replacement asked anyway");
        let said = app.message.as_ref().map(|m| m.text.clone()).unwrap_or_default();
        assert!(said.contains("=>"), "{said}");
        assert_eq!(
            std::fs::read_to_string(dir.join("two.txt")).unwrap(),
            "needle again\n"
        );
    }

    #[test]
    fn a_replace_in_files_that_finds_nothing_says_so_without_asking() {
        let dir = search_folder("replace_in_files_nothing");
        let mut app =
            no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        prompt(&mut app, Action::ReplaceInFiles, "haystack => pin");
        assert!(!app.confirm.is_open(), "an empty search asked anyway");
        let said = app.message.as_ref().map(|m| m.text.clone()).unwrap_or_default();
        assert!(said.contains("nothing to replace"), "{said}");
    }

    #[test]
    fn find_in_files_lists_what_it_found_and_says_where_it_looked() {
        let dir = search_folder("find_in_files_lists_what_it_found_and_says_where_it_looked");
        let mut app = no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        prompt(&mut app, Action::FindInFiles, "needle");
        // The folder holding the document is the one searched, which is what the
        // bar says and what makes the panel's short rows readable.
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.starts_with("searched "), "{message}");
        assert!(message.ends_with(": 2 hits"), "{message}");
        assert!(app.results.is_open());
        let rows = drawn(&mut app, 60, 12);
        let header = rows
            .iter()
            .position(|row| row.contains("2 results in 2 files"))
            .unwrap_or_else(|| panic!("no header: {rows:?}"));
        // Header first, then a row per file with its matches indented under it,
        // and a line names the file above it and counts from one.
        assert!(rows[header + 1].contains("one.txt (1 line)"), "{rows:?}");
        assert!(rows[header + 2].contains("2: needle here"), "{rows:?}");
        assert!(rows[header + 3].contains("two.txt (1 line)"), "{rows:?}");
        assert!(rows[header + 4].contains("1: needle again"), "{rows:?}");
        // The document keeps the rows above the list.
        assert!(rows[0].contains("nothing"), "{rows:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_suffix_scopes_the_search_to_another_folder() {
        let dir = search_folder("the_suffix_scopes_the_search_to_another_folder");
        // A document outside the folder, and the pattern saying where to look:
        // the prompt's whole syntax, and the window's.
        let other = temp("search-elsewhere.txt");
        std::fs::write(&other, "no needle here\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&other), Session::default(), true).expect("open"));
        let typed = format!("needle in {}", dir.display());
        prompt(&mut app, Action::FindInFiles, &typed);
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains(&dir.display().to_string()), "{message}");
        assert!(message.ends_with(": 2 hits"), "{message}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&other);
    }

    #[test]
    fn the_filter_clause_narrows_what_the_walk_reads() {
        let dir = search_folder("the_filter_clause_narrows_what_the_walk_reads");
        // A folder the filters exclude, holding a file that would otherwise be a
        // hit, and a file the exclusions do not name.
        std::fs::create_dir_all(dir.join("vendor")).expect("mkdir");
        std::fs::write(dir.join("vendor/three.txt"), "needle in vendor\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));

        // Only `.txt` files, and not the ones under `vendor`: the two hits the
        // folder had before, and nothing from the excluded folder.
        let typed = format!("needle in {} filters *.txt !vendor", dir.display());
        prompt(&mut app, Action::FindInFiles, &typed);
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.ends_with(": 2 hits"), "{message}");

        // Every file, which is the same two plus the one in `vendor`.
        let typed = format!("needle in {}", dir.display());
        prompt(&mut app, Action::FindInFiles, &typed);
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.ends_with(": 3 hits"), "{message}");

        // A filter that matches nothing searches nothing rather than everything.
        let typed = format!("needle in {} filters *.rs", dir.display());
        prompt(&mut app, Action::FindInFiles, &typed);
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.ends_with(": 0 hits"), "{message}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hit_is_opened_where_the_match_is_and_puts_the_list_away() {
        let dir = search_folder("a_hit_is_opened_where_the_match_is_and_puts_the_list_away");
        let mut app = no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        prompt(&mut app, Action::FindInFiles, "needle");
        // The list is a tree: the first row is a file and the next is its line,
        // so the match in the other file is three rows down. Enter opens it in a
        // tab of its own -- not a second one for a file already open -- and puts
        // the caret on the match.
        app.handle(Key::Down);
        app.handle(Key::Down);
        app.handle(Key::Down);
        app.handle(Key::Enter);
        assert!(!app.results.is_open(), "the list stayed on screen");
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tab().editor.doc.path(), Some(dir.join("two.txt").as_path()));
        assert_eq!(app.tab().editor.caret_line(), 0);
        assert_eq!(app.tab().editor.caret_column(), 0);
        let message = app.message().unwrap_or_default().to_string();
        assert_eq!(message, "two.txt:1 (2/2)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_and_previous_search_result_walk_the_hits_and_wrap() {
        let dir = search_folder("next_and_previous_search_result_walk_the_hits_and_wrap");
        let mut app = no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        // Nothing to step through before a search, and the bar says so.
        app.run(Action::NextSearchResult);
        assert_eq!(app.message(), Some("no search results yet"));
        prompt(&mut app, Action::FindInFiles, "needle");
        app.handle(Key::Escape);
        assert!(!app.results.is_open());
        // The first step opens the first hit, the window's rule; the list stays
        // down while stepping, because reading the matches is what this is for.
        app.run(Action::NextSearchResult);
        assert_eq!(app.message(), Some("one.txt:2 (1/2)"));
        assert_eq!(app.tab().editor.caret_line(), 1);
        app.run(Action::NextSearchResult);
        assert_eq!(app.message(), Some("two.txt:1 (2/2)"));
        // Wrapping at both ends, and Previous from the second hit is the first.
        app.run(Action::NextSearchResult);
        assert_eq!(app.message(), Some("one.txt:2 (1/2)"));
        app.run(Action::PrevSearchResult);
        assert_eq!(app.message(), Some("two.txt:1 (2/2)"));
        assert!(!app.results.is_open(), "stepping opened the list");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_results_list_comes_back_from_the_menu_with_the_same_search() {
        let dir = search_folder("the_results_list_comes_back_from_the_menu_with_the_same_search");
        let mut app = no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        app.run(Action::SearchResultsWindow);
        assert_eq!(app.message(), Some("no search results yet"));
        prompt(&mut app, Action::FindInFiles, "needle");
        app.handle(Key::Escape);
        app.run(Action::SearchResultsWindow);
        assert_eq!(app.message(), Some("2 results in the list"));
        assert!(app.results.is_open());
        let rows = drawn(&mut app, 60, 12);
        assert!(rows.iter().any(|row| row.contains("2 results in 2 files")), "{rows:?}");
        // Escape closes it again, which is the only way out of a list that is not
        // modal: the arrows move its cursor while it is up.
        app.handle(Key::Escape);
        assert!(!app.results.is_open());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_pattern_is_refused_on_the_bar() {
        let mut app = app("x\n");
        // Whitespace is trimmed before the search, so a field of spaces is an
        // empty pattern: walked, it would match every line of every file.
        prompt(&mut app, Action::FindInFiles, "   ");
        assert_eq!(app.message(), Some("find in files: type a pattern"));
        assert!(!app.results.is_open());
    }

    #[test]
    fn a_row_the_terminal_can_never_run_is_drawn_dim_before_anyone_presses_enter() {
        let mut app = app("one\n");
        // The View menu: its first two rows are the window's alone -- the icon
        // bar and the frame -- its twelfth is a command this shell answers, and
        // its fourteenth is another one.
        app.handle(Key::Function(9));
        app.handle(Key::Right);
        app.handle(Key::Right);
        app.handle(Key::Right);
        app.handle(Key::Down);
        for _ in 0..11 {
            app.handle(Key::Down);
        }
        let mut grid = Grid::new(60, 30);
        app.draw(&mut grid);
        let label_cell = |grid: &Grid, needle: &str| -> (usize, usize) {
            for row in 0..grid.height() {
                let text: String = (0..grid.width()).map(|column| grid.get(row, column).ch).collect();
                if let Some(at) = text.find(needle) {
                    let column = text.get(..at).unwrap_or_default().chars().count();
                    return (row, column);
                }
            }
            panic!("{needle} is not drawn");
        };
        // The frame rows cannot arrive and say so in grey; a row that works keeps
        // the menu's own ink; and the row under the cursor is lit whatever it is,
        // which is the strip's rule as well: the highlight says where the cursor
        // is, not whether the row can run.
        //
        // The ink is read off a cell that is not the row's letter, because that
        // one is drawn in the letter's own two inks whatever the row is.
        let ink_of = |needle: &str| -> Tone {
            let (row, column) = label_cell(&grid, needle);
            (0..needle.chars().count())
                .map(|offset| grid.get(row, column + offset).tone)
                .find(|tone| !matches!(tone, Tone::MenuHot | Tone::MenuHotHover))
                .unwrap_or_else(|| panic!("{needle} has no cell of its own ink"))
        };
        assert_eq!(ink_of("Always on Top"), Tone::MenuDim);
        assert_eq!(ink_of("Hide Lines"), Tone::Menu);
        assert_eq!(ink_of("Word wrap"), Tone::MenuHover);
    }

    #[test]
    fn a_help_row_that_opens_a_page_is_not_drawn_as_a_row_that_cannot() {
        let mut app = app("one\n");
        // The Help menu is the twelfth in the bar, and its first row is the
        // command line; two presses down -- the second skips the separator -- are
        // the project's home page.
        app.handle(Key::Function(9));
        for _ in 0..12 {
            app.handle(Key::Right);
        }
        app.handle(Key::Down);
        app.handle(Key::Down);
        let mut grid = Grid::new(120, 30);
        app.draw(&mut grid);
        let label_cell = |grid: &Grid, needle: &str| -> (usize, usize) {
            for row in 0..grid.height() {
                let text: String = (0..grid.width()).map(|column| grid.get(row, column).ch).collect();
                if let Some(at) = text.find(needle) {
                    let column = text.get(..at).unwrap_or_default().chars().count();
                    return (row, column);
                }
            }
            panic!("{needle} is not drawn");
        };
        // A page row is one the terminal runs, so it keeps the menu's ink and the
        // cursor's highlight still lands on it: adding one of these five actions to
        // the refusal table would grey it, or drop it from the menu, and either is
        // a row a reader would stop reaching for.
        //
        // Read beside the row's letter, which is drawn in the letter's own inks.
        let ink_of = |needle: &str| -> Tone {
            let (row, column) = label_cell(&grid, needle);
            (0..needle.chars().count())
                .map(|offset| grid.get(row, column + offset).tone)
                .find(|tone| !matches!(tone, Tone::MenuHot | Tone::MenuHotHover))
                .unwrap_or_else(|| panic!("{needle} has no cell of its own ink"))
        };
        assert_eq!(ink_of("Neko++ Home"), Tone::MenuHover);
        assert_eq!(ink_of("Neko++ Issues"), Tone::Menu);
    }

    #[test]
    fn no_row_of_the_menu_is_waiting_for_a_conversion_any_more() {
        let mut app = app("x\n");
        // The rows that were the last debts. Each of them is a prompt, a box or
        // a command now, so none of them answers with the sentence that named a
        // conversion to come. The arm that says it stays where it is: it is what
        // a row added to the window's menu answers until this shell catches up.
        for action in [
            Action::ImportPlugin,
            Action::ImportNotepad,
            Action::ImportTheme,
            Action::ExportShortcuts,
            Action::ValidateShortcuts,
            Action::ShortcutMapper,
            Action::ManagePlugins,
        ] {
            app.run(action);
            let message = app.message().unwrap_or_default().to_string();
            assert!(
                !message.contains("not in the terminal yet"),
                "{action:?}: {message}"
            );
        }
        // A row a cell grid can never carry is not a debt: every one of them
        // says what it wanted instead of promising a conversion.
        for action in [
            Action::AlwaysOnTop,
            Action::FullScreen,
            Action::PostIt,
            Action::ToggleToolbar,
            Action::ToggleMinimap,
            Action::DocumentMap,
            Action::ZoomIn,
            Action::ZoomOut,
            Action::ZoomReset,
            Action::ZoomSync,
            Action::Mark,
            Action::MarkAll,
            Action::StyleAll(0),
            Action::StyleOne(0),
            Action::ClearStyle(0),
            Action::ClearAllStyles,
            Action::JumpUp(None),
            Action::JumpDown(Some(0)),
            Action::CopyStyled(None),
            Action::Print,
            Action::PrintNow,
        ] {
            app.run(action);
            let message = app.message().unwrap_or_default().to_string();
            assert!(message.contains(": "), "{action:?}: {message}");
            assert!(
                !message.contains("not in the terminal yet"),
                "{action:?}: {message}"
            );
        }
    }

    /// A document with four declarations, one of them nested.
    fn declarations() -> App {
        app(concat!(
            "fn main() {\n",
            "    let x = 1;\n",
            "}\n",
            "fn helper() {\n",
            "}\n",
            "impl Thing {\n",
            "    fn method(&self) {\n",
            "    }\n",
            "}\n",
        ))
    }

    #[test]
    fn the_function_list_lists_what_the_document_declares() {
        let mut app = declarations();
        app.run(Action::ToggleFunctionList);
        assert!(app.symbols.is_open());
        let rows = drawn(&mut app, 60, 16);
        let header = rows
            .iter()
            .position(|row| row.trim() == "4 symbols")
            .unwrap_or_else(|| panic!("no header: {rows:?}"));
        // One row per declaration, in the order they are declared, and the
        // nested one indented: the window's rows and the window's indent,
        // because both read them from `nn-shared`.
        assert_eq!(rows[header + 1].trim_end(), " main");
        assert_eq!(rows[header + 2].trim_end(), " helper");
        assert_eq!(rows[header + 3].trim_end(), " Thing");
        assert_eq!(rows[header + 4].trim_end(), "   method");
        // The document keeps the rows above the list.
        assert!(rows[0].contains("fn main"), "{rows:?}");
    }

    #[test]
    fn a_row_of_the_function_list_puts_the_caret_on_the_declaration() {
        let mut app = declarations();
        app.run(Action::ToggleFunctionList);
        app.handle(Key::Down);
        app.handle(Key::Down);
        app.handle(Key::Enter);
        // The third row is the `impl`, which is declared on the sixth line.
        assert!(!app.symbols.is_open(), "the list stayed on screen");
        assert_eq!(app.tab().editor.caret_line(), 5);
        assert_eq!(app.tab().editor.caret_column(), 0);
        assert_eq!(app.message(), Some("Thing:6 (3/4)"));
    }

    #[test]
    fn a_document_with_nothing_to_list_says_so_and_opens_nothing() {
        let mut app = app("just text\n");
        app.run(Action::ToggleFunctionList);
        assert!(!app.symbols.is_open());
        assert_eq!(app.message(), Some("no symbols in this document"));
        // The command on an open list puts it away, as the window's toggle does.
        let mut app = declarations();
        app.run(Action::ToggleFunctionList);
        app.run(Action::ToggleFunctionList);
        assert!(!app.symbols.is_open());
    }

    /// Where `needle` starts in `row`, counted in characters rather than bytes.
    ///
    /// A row is a string of cells, and the border glyph and the ellipsis are
    /// three bytes each: a byte offset would name a column no reader has.
    fn column_of(row: &str, needle: &str) -> Option<usize> {
        let bytes = row.find(needle)?;
        Some(row.get(..bytes)?.chars().count())
    }

    #[test]
    fn a_recording_replays_the_edits_it_caught() {
        let mut app = app("x\n");
        app.run(Action::ToggleRecording);
        app.handle(Key::Char('a'));
        app.handle(Key::Char('b'));
        app.run(Action::ToggleRecording);
        assert_eq!(app.message(), Some("macro recorded, 2 steps"));
        assert_eq!(app.tab().editor.doc.text(), "abx\n");
        // The caret is where the typing left it, so the replay lands there: the
        // steps are editor calls, not keys.
        app.run(Action::PlayMacro);
        assert_eq!(app.message(), Some("macro played, 2 steps"));
        assert_eq!(app.tab().editor.doc.text(), "ababx\n");
    }

    #[test]
    fn the_virtual_space_row_decides_how_far_the_caret_goes() {
        let mut app = app("long line\nab\nlonger line\n");
        // Off is the default, and what this build did before the row existed: a
        // vertical move ends on the short line's last character.
        app.tab_mut().editor.set_caret(8);
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.caret_line(), 1);
        assert_eq!(app.tab().editor.caret_column(), 2, "the caret stops at `ab`");
        assert!(!app.tab().editor.virtual_space());

        // Turned on, the same move keeps the column it was coming from, and the
        // caret stands in the six columns past the end of the short line.
        app.settings_mut().virtual_space = nn_shared::settings::VirtualSpace::Enabled;
        app.apply_settings();
        app.tab_mut().editor.set_caret(8);
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.caret_line(), 1);
        assert_eq!(app.tab().editor.caret_column(), 8, "past the end of `ab`");

        // The middle value reads the rectangle: nothing is being drawn after the
        // preference is applied, so the caret is back on the text.
        app.settings_mut().virtual_space = nn_shared::settings::VirtualSpace::Rectangular;
        app.apply_settings();
        assert!(!app.tab().editor.virtual_space(), "no rectangle, no space");
        app.tab_mut().editor.set_caret(8);
        app.handle(Key::Down);
        assert_eq!(app.tab().editor.caret_column(), 2, "the caret stops again");
        // With the corner down the space is allowed, which is the middle value's
        // whole meaning.
        app.run(Action::ColumnMode);
        app.handle(Key::ExtendDown);
        assert!(app.tab().editor.virtual_space(), "the rectangle is being drawn");
        // And the first motion that is not an extension puts the corner away,
        // which is the same press turning the space off again.
        app.handle(Key::Down);
        assert!(!app.tab().editor.virtual_space(), "the rectangle ended");
    }

    #[test]
    fn a_recording_keeps_a_menu_command_and_plays_it_back() {
        let mut app = app("one\ntwo\n");
        app.run(Action::ToggleRecording);
        // A selection first, because the text commands work on the lines a
        // selection covers. That row is a step of its own, and the row after it is
        // the new kind: not a keystroke, and none of the six rows a shell already
        // writes as a step -- an undo, a select-all, a delete and the two
        // find-nexts -- because those carry what a command does not and a command
        // step on top would double them.
        app.run(Action::SelectAll);
        app.run(Action::ReverseLineOrder);
        app.run(Action::ToggleRecording);
        assert_eq!(
            app.recorder.steps(),
            &[
                Recorded::SelectAll,
                Recorded::Command("reverse_line_order".to_string()),
            ]
        );
        assert_eq!(app.tab().editor.doc.text(), "two\none\n");
        // Reversed again, which is where the document started: the row ran a
        // second time, and it ran as a step of the recording rather than as
        // something the replay skipped.
        app.run(Action::PlayMacro);
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\n");
        assert_eq!(app.message(), Some("macro played, 2 steps"));
    }

    #[test]
    fn a_recording_keeps_two_commands_in_the_order_they_ran() {
        let mut app = app("c\na\nb\n");
        app.run(Action::ToggleRecording);
        app.run(Action::SelectAll);
        app.run(Action::SortAsc);
        // A text command works on the lines a selection covers and leaves none
        // behind, so the second one needs selecting again -- which is also what
        // puts a step between two commands in the recording.
        app.run(Action::SelectAll);
        app.run(Action::ReverseLineOrder);
        app.run(Action::ToggleRecording);
        assert_eq!(
            app.recorder.steps(),
            &[
                Recorded::SelectAll,
                Recorded::Command("sort_asc".to_string()),
                Recorded::SelectAll,
                Recorded::Command("reverse_line_order".to_string()),
            ]
        );
        // Sorted and then reversed. The other order would leave the document
        // sorted, so where it ended is the order it was recorded in.
        assert_eq!(app.tab().editor.doc.text(), "c\nb\na\n");
    }

    #[test]
    fn a_recording_refuses_the_macro_rows_themselves() {
        // A macro that played a macro would be a recursion with no end the
        // recording could name, and the recorder's own two rows are its hand on
        // the recording rather than steps of it.
        let mut app = app("x\n");
        app.run(Action::ToggleRecording);
        app.run(Action::PlayMacro);
        app.run(Action::RunMacroMultiple);
        app.run(Action::ToggleRecording);
        assert!(app.recorder.is_empty(), "{:?}", app.recorder.steps());
    }

    #[test]
    fn a_recording_catches_what_enter_and_the_arrows_did() {
        let mut app = app("ab\n");
        app.run(Action::ToggleRecording);
        app.handle(Key::Enter);
        app.handle(Key::Right);
        app.handle(Key::Backspace);
        app.run(Action::ToggleRecording);
        // A newline with the auto-indent it carried, a motion and a delete.
        assert_eq!(app.recorder.len(), 3);
        assert_eq!(
            app.recorder.steps(),
            &[
                Recorded::Insert("\n".to_string()),
                Recorded::Move(Motion::CharRight, false),
                Recorded::Backspace,
            ]
        );
    }

    #[test]
    fn a_recording_catches_a_find_next_and_replays_it() {
        let mut app = app("one two one\n");
        // The search is set up before the recording: what a macro keeps is the
        // step, not the state the bar happened to be in.
        app.run(Action::Find);
        for ch in "one".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Escape);
        app.run(Action::ToggleRecording);
        app.handle(Key::Function(3));
        app.handle(Key::Function(3));
        app.run(Action::ToggleRecording);
        let step = Recorded::Find(FindStep {
            pattern: "one".to_string(),
            options: nn_core::SearchOptions::default(),
            wrap: true,
            backwards: false,
        });
        assert_eq!(app.recorder.steps(), &[step.clone(), step]);
        // Replayed against the document as it stands, from the caret: the same
        // two walks, landing on the second `one` the second time.
        app.tab_mut().editor.select_range(0..0);
        app.run(Action::PlayMacro);
        assert_eq!(app.tab().editor.selection_start(), 8);
        assert_eq!(app.tab().editor.selection_end(), 11);
        // Find Previous is the same step the other way, so a recording that
        // walked back replays back.
        app.run(Action::ToggleRecording);
        app.run(Action::FindPrev);
        app.run(Action::ToggleRecording);
        assert_eq!(
            app.recorder.steps(),
            &[Recorded::Find(FindStep {
                pattern: "one".to_string(),
                options: nn_core::SearchOptions::default(),
                wrap: true,
                backwards: true,
            })]
        );
    }

    #[test]
    fn a_find_with_no_pattern_is_not_a_step() {
        let mut app = app("one two one\n");
        app.run(Action::ToggleRecording);
        // F3 with nothing ever searched for: a step that would do nothing the
        // day it played is not worth keeping.
        app.handle(Key::Function(3));
        app.run(Action::ToggleRecording);
        assert!(app.recorder.steps().is_empty(), "{:?}", app.recorder.steps());
    }

    #[test]
    fn a_launch_message_reaches_a_plugin_and_the_bar_says_what_it_answered() {
        let dir = plugin_dir("message");
        let module = nn_core::plugin::fixture::handler_module("Listener", "");
        std::fs::write(dir.join("npp_listener.wasm"), module).expect("write");
        let mut app = app("one\n");
        app.set_plugins(Plugins::new(Some(dir.clone()), &["Listener".to_string()]));
        app.deliver_plugin_message("Listener.script=/tmp/init.py");
        // The handler logs the sender -- empty, because a launch argument comes
        // from the user and not from a plugin -- and then what was said, and the
        // bar says the last of the two.
        assert_eq!(app.message(), Some("Listener.script=/tmp/init.py"));
        // Nothing was installed under the name it answers, so no chain started.
        let rows = drawn(&mut app, 80, 4);
        assert!(rows[3].contains("Listener.script=/tmp/init.py"), "{:?}", rows[3]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_shell_tells_a_plugin_which_event_happened() {
        let dir = plugin_dir("notified");
        let module = nn_core::plugin::fixture::notified_module();
        std::fs::write(dir.join("npp_notified.wasm"), module).expect("write");
        let mut app = app("one\n");
        app.set_plugins(Plugins::new(Some(dir.clone()), &["Notified".to_string()]));
        // The fixture logs the event's name when it is `NPPN_READY` and `Else`
        // otherwise, so the two calls say the code arrived rather than a constant.
        app.notify_plugins(Notify::Ready);
        assert_eq!(app.message(), Some("Ready"));
        app.notify_plugins(Notify::FileSaved);
        assert_eq!(app.message(), Some("Else"));
        // And a hook, not just the door: switching documents says nothing of its
        // own, so what the bar holds afterwards is the handler's word.
        app.run(Action::New);
        app.message = None;
        app.run(Action::NextTab);
        assert_eq!(app.message(), Some("Else"), "the tab switch told the plugin");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_command_reaches_every_tab_the_session_has_open() {
        let dir = plugin_dir("reader");
        // The fixture reads two documents rather than the one in front: the
        // first one's path and the first bytes of the second one's text, so
        // what the bar holds afterwards says which two were reached.
        std::fs::write(
            dir.join("npp_reader.wasm"),
            nn_core::plugin::fixture::reader_module(),
        )
        .expect("write");
        let mut app = app("one\n");
        app.tab_mut()
            .editor
            .doc
            .set_path(std::path::Path::new("/tmp/notes/a.txt"));
        app.run(Action::New);
        app.edit(|ed| {
            let len = ed.doc.len_chars();
            ed.replace_ranges(&[(0..len, "two".to_string())]);
            true
        });
        app.set_plugins(Plugins::new(Some(dir.clone()), &["Reader".to_string()]));
        app.tabs[1].editor.doc.set_path(std::path::Path::new("/tmp/notes/b.txt"));
        app.run_plugin(0, 0);
        assert_eq!(app.message(), Some("/tmp/notes/a.txt; two"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plugin_s_mark_is_a_margin_cell_and_its_range_is_a_tint() {
        let dir = plugin_dir("marks");
        // The fixture marks line 1 and colours the first two bytes of the
        // document, which is one character each on a line of ASCII.
        std::fs::write(
            dir.join("npp_marks.wasm"),
            nn_core::plugin::fixture::mark_module(),
        )
        .expect("write");
        let mut app = app("alpha\nbeta\n");
        // The change-history column off, so the arithmetic below is the plugin's
        // own: with it on the gutter is one wider for a reason this row did not
        // add. Smart highlighting is off for the same reason -- the word under
        // the caret would be tinted as well, and the two tints are one colour.
        app.settings_mut().change_history = false;
        app.settings_mut().smart_highlight = false;
        app.apply_settings();
        app.set_plugins(Plugins::new(Some(dir.clone()), &["Marks".to_string()]));
        // Nothing marked yet: the number and its two margin cells, and the text
        // from the fourth column.
        let before = drawn(&mut app, 40, 4);
        assert!(before[0].starts_with("1  alpha"), "{:?}", before[0]);
        app.run_plugin(0, 0);
        assert!(app.tab().plugin_marks.marked(1));
        assert!(!app.tab().plugin_marks.marked(0));
        let after = drawn(&mut app, 40, 4);
        // A column for the mark, and the mark on the line the plugin named and
        // nowhere else. The text moves one column right on every row, because a
        // gutter is one width for the document.
        assert!(after[0].starts_with("1   alpha"), "{:?}", after[0]);
        assert!(after[1].starts_with("2\u{2502}  beta"), "{:?}", after[1]);
        // The range, in the tint the smart highlight uses: a cell has one
        // background for text a mark stands on, and the ink stays the
        // language's -- which is what the window's rectangle leaves it as.
        let mut grid = Grid::new(40, 4);
        app.draw(&mut grid);
        // The caret is on the first of the two, and a caret is drawn as itself:
        // the tint is a background and the caret is what the reader is looking
        // for. The cell after it keeps the tint -- which wins over the band the
        // caret's line is drawn on, as the smart highlight does -- and the third
        // is outside the range and takes the band alone.
        assert_eq!(grid.get(0, 4).tone, crate::palette::Tone::Caret);
        assert_eq!(grid.get(0, 5).tone, crate::palette::Tone::LitText);
        assert_eq!(grid.get(0, 6).tone, crate::palette::Tone::BandText);
        // The line under it is outside the range and off the caret's line.
        assert_eq!(grid.get(1, 4).tone, crate::palette::Tone::Text);
        // The mark belongs to the document it was put on: another tab has no
        // column and no tint, and closing that tab would take the marks with it.
        app.run(Action::New);
        let elsewhere = drawn(&mut app, 40, 4);
        // Two tabs, so the strip has taken the first row: the document starts
        // under it, and its gutter is the three columns of a document with no
        // plugin marks in it.
        assert!(elsewhere[1].starts_with("1  "), "{:?}", elsewhere[1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_menu_command_a_plugin_asks_for_runs_and_its_tick_is_drawn() {
        let dir = plugin_dir("menus");
        // The fixture asks for `Save` and ticks its second row, so one run shows
        // both halves of the row: the editor's command, and the plugin's own
        // checkable row.
        std::fs::write(
            dir.join("npp_menus.wasm"),
            nn_core::plugin::fixture::menu_module(),
        )
        .expect("write");
        // A file of its own, because `Save` is what the plugin asks for and a
        // buffer with no name would open the Save As prompt instead.
        let files = std::env::temp_dir().join(format!("npp-tui-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&files);
        std::fs::create_dir_all(&files).expect("a folder");
        let path = files.join("one.txt");
        std::fs::write(&path, "one\n").expect("the file");
        let mut app = app("one\n");
        app.tab_mut().editor.doc.set_path(&path);
        app.edit(|ed| {
            let len = ed.doc.len_chars();
            ed.replace_ranges(&[(0..len, "two\n".to_string())]);
            true
        });
        app.set_plugins(Plugins::new(Some(dir.clone()), &["Menus".to_string()]));
        assert!(!app.plugins.inventory()[0].checked[1]);
        app.run_plugin(0, 0);
        // The editor's own command ran, and it ran after the plugin's own work:
        // the file holds what the tab held when the command returned.
        assert_eq!(std::fs::read_to_string(&path).expect("the file"), "two\n");
        // And the tick the same command made is on the plugin's own row.
        assert!(app.plugins.inventory()[0].checked[1]);
        // Drawn: the submenu's second row wears the tick and its first does not.
        app.handle(Key::Alt('p'));
        for _ in 0..3 {
            app.handle(Key::Down);
        }
        app.handle(Key::Enter);
        let rows = drawn(&mut app, 80, 24).join("\n");
        assert!(rows.contains("\u{2714} Other"), "{rows}");
        assert!(rows.contains(" Toggle"), "{rows}");
        assert!(!rows.contains("\u{2714} Toggle"), "{rows}");
        let _ = std::fs::remove_dir_all(&files);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plugin_writes_the_bar_and_gives_it_back() {
        let mut app = app("x\n");
        app.set_plugin_field("3 of 12 replaced");
        let rows = drawn(&mut app, 80, 4);
        // In front of the numbers the reader is watching while it edits.
        assert!(
            rows[3].contains("3 of 12 replaced  Ln 1, Col 1"),
            "{:?}",
            rows[3]
        );
        // An empty string is the field given back: the bar starts where it did
        // before rather than keeping a gap.
        app.set_plugin_field("");
        let rows = drawn(&mut app, 80, 4);
        assert!(rows[3].contains("Ln 1, Col 1"), "{:?}", rows[3]);
        assert!(!rows[3].contains("replaced"), "{:?}", rows[3]);
        // A recording and a plugin's field share the bar without hiding either.
        app.set_plugin_field("busy");
        app.run(Action::ToggleRecording);
        let rows = drawn(&mut app, 80, 4);
        assert!(rows[3].contains("busy  REC 0"), "{:?}", rows[3]);
    }

    #[test]
    fn the_bar_says_rec_and_counts_the_steps_it_caught() {
        let mut app = app("x\n");
        app.run(Action::ToggleRecording);
        app.handle(Key::Char('a'));
        let rows = drawn(&mut app, 80, 4);
        assert!(rows[3].contains("REC 1"), "{:?}", rows[3]);
        // Stopped, the count goes and the bar says what was caught.
        app.run(Action::StopRecording);
        let rows = drawn(&mut app, 80, 4);
        assert!(!rows[3].contains("REC"), "{:?}", rows[3]);
        assert!(rows[3].contains("macro recorded, 1 steps"), "{:?}", rows[3]);
    }

    #[test]
    fn a_macro_nobody_recorded_says_so() {
        let mut app = app("x\n");
        app.run(Action::PlayMacro);
        assert_eq!(app.message(), Some("no macro recorded"));
        // Stopping a recording that is not running is a refusal too.
        app.run(Action::StopRecording);
        assert_eq!(app.message(), Some("not recording"));
        assert!(app.recorder.steps().is_empty());
    }

    #[test]
    fn a_macro_can_be_deleted_and_its_chord_goes_with_it() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        own_config("macro-delete");
        let mut app = app("\n");
        // Two recordings, saved, and a chord on the second.
        for typed in ["a", "b"] {
            app.run(Action::ToggleRecording);
            app.handle(Key::Char(typed.chars().next().unwrap()));
            app.run(Action::StopRecording);
            app.run(Action::SaveMacro);
        }
        assert_eq!(app.settings.macros.len(), 2);
        let chord = nn_shared::keymap::Chord::parse("Ctrl+Alt+2").unwrap();
        app.settings.keymap.set(Action::PlaySavedMacro(1), chord);
        // The row asks which macro, in the menu's own numbering.
        app.run(Action::DeleteMacro);
        let rows = drawn(&mut app, 80, 6).join("\n");
        assert!(rows.contains("Delete macro number:"), "{rows}");
        type_in(&mut app, "2");
        app.handle(Key::Enter);
        assert_eq!(app.message(), Some("Macro 2 deleted"));
        assert_eq!(app.settings.macros.len(), 1);
        // The chord went with the row, and the menu is one row shorter.
        assert_eq!(app.settings.keymap.lookup(&chord), None);
        let rows: Vec<&str> = app
            .menus
            .tree()
            .iter()
            .flat_map(|menu| menu.items.iter())
            .filter(|item| matches!(item.action, Action::PlaySavedMacro(_)))
            .map(|item| item.english.as_str())
            .collect();
        assert_eq!(rows, ["Macro 1 (1 step)"], "{rows:?}");
        // A number that names nothing says so and deletes nothing.
        app.run(Action::DeleteMacro);
        type_in(&mut app, "9");
        app.handle(Key::Enter);
        assert_eq!(app.message(), Some("There is no macro 9"));
        assert_eq!(app.settings.macros.len(), 1);
        // And with none left, the row says that rather than opening a field.
        app.run(Action::DeleteMacro);
        type_in(&mut app, "1");
        app.handle(Key::Enter);
        assert_eq!(app.message(), Some("Macro 1 deleted"));
        app.run(Action::DeleteMacro);
        assert_eq!(app.message(), Some("There is no saved macro to delete"));
    }

    #[test]
    fn a_saved_run_command_can_be_deleted_and_its_chord_goes_with_it() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        own_config("run-delete");
        let mut app = app("\n");
        for command in ["printf one", "printf two"] {
            app.settings.runs.add(nn_core::run::RunCommand::new(command));
        }
        let chord = nn_shared::keymap::Chord::parse("Ctrl+Alt+7").unwrap();
        app.settings.keymap.set(Action::RunSaved(1), chord);
        app.run(Action::DeleteRunCommand);
        let rows = drawn(&mut app, 80, 6).join("\n");
        assert!(rows.contains("Delete run command number:"), "{rows}");
        type_in(&mut app, "1");
        app.handle(Key::Enter);
        assert_eq!(app.message(), Some("Command 1 deleted"));
        // `printf one` went, `printf two` is the first row now, and its chord is
        // still its own: the number it was bound to moved with the row.
        assert_eq!(app.settings.runs.len(), 1);
        assert_eq!(
            app.settings.runs.commands()[0].command.as_str(),
            "printf two"
        );
        assert_eq!(
            app.settings.keymap.lookup(&chord),
            Some(Action::RunSaved(0))
        );
        // A word where the number goes, and a number past the end, are said.
        app.run(Action::DeleteRunCommand);
        type_in(&mut app, "first");
        app.handle(Key::Enter);
        assert_eq!(app.message(), Some("Type the number of a command"));
        app.run(Action::DeleteRunCommand);
        type_in(&mut app, "4");
        app.handle(Key::Enter);
        assert_eq!(app.message(), Some("There is no command 4"));
        app.run(Action::DeleteRunCommand);
        type_in(&mut app, "1");
        app.handle(Key::Enter);
        assert_eq!(app.message(), Some("Command 1 deleted"));
        app.run(Action::DeleteRunCommand);
        assert_eq!(app.message(), Some("There is no saved command to delete"));
    }

    #[test]
    fn a_saved_macro_keeps_its_steps_and_plays_them_back() {
        // Saving a macro writes the settings file: the same lock, and a folder
        // of this test's own.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        own_config("macro-play");
        let mut app = app("\n");
        app.run(Action::ToggleRecording);
        app.handle(Key::Char('a'));
        app.handle(Key::Char('b'));
        app.run(Action::StopRecording);
        app.run(Action::SaveMacro);
        // The steps are in the settings, not a name in the Run menu.
        assert_eq!(app.settings.macros.len(), 1);
        // One `Insert` per keystroke, because that is what was recorded: the
        // replay is what joins them, not the file.
        assert_eq!(
            app.settings.macros.get(0),
            Some(
                &[
                    Recorded::Insert("a".to_string()),
                    Recorded::Insert("b".to_string()),
                ][..]
            )
        );
        assert_eq!(app.message(), Some("Macro 1 saved to the Macro menu"));
        // And the row is in the Macro menu, labelled by what it does and
        // carrying the index that plays it.
        let labels: Vec<String> = app
            .menus
            .tree()
            .iter()
            .find(|menu| menu.english == "Macro")
            .map(|menu| menu.items.iter().map(|item| item.english.clone()).collect())
            .expect("the Macro menu");
        assert!(labels.iter().any(|row| row == "Macro 1 (2 steps)"), "{labels:?}");
        assert!(
            app.menus
                .tree()
                .iter()
                .any(|menu| menu.items.iter().any(|item| item.action == Action::PlaySavedMacro(0)))
        );
        // Choosing it plays the recording, into whatever document is in front.
        app.tab_mut().editor.doc = Document::from_text("\n");
        app.run(Action::PlaySavedMacro(0));
        // Inserted at the caret, which a fresh document puts at the start.
        assert_eq!(app.tab().editor.doc.text(), "\nab");
        assert_eq!(app.message(), Some("Macro 1 played, 2 steps"));
        // A row that outlived its macro says so rather than doing nothing.
        app.run(Action::PlaySavedMacro(7));
        assert_eq!(app.message(), Some("that macro is no longer saved"));
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn saving_nothing_says_so_and_adds_no_row() {
        let mut app = app("x\n");
        app.run(Action::SaveMacro);
        assert_eq!(app.message(), Some("nothing recorded to save"));
        assert!(app.settings.macros.is_empty());
    }

    /// Answers the two questions `Run a Macro Multiple Times` asks: which macro,
    /// then how often.
    fn macro_prompt(app: &mut App, which: &str, count: &str) {
        prompt(app, Action::RunMacroMultiple, which);
        // The second question is already open: running the command again would
        // ask the first one over, so the answer goes into the field as it stands.
        assert!(app.prompt.is_open(), "the count question did not open");
        app.handle(Key::LineStart);
        for _ in 0..64 {
            app.handle(Key::Delete);
        }
        type_in(app, count);
        app.handle(Key::Enter);
    }

    #[test]
    fn a_macro_can_be_played_several_times_from_the_prompt() {
        let mut app = app("\n");
        app.run(Action::ToggleRecording);
        app.handle(Key::Char('z'));
        app.run(Action::StopRecording);
        macro_prompt(&mut app, "0", "3");
        assert_eq!(app.message(), Some("macro played 3 time(s)"));
        assert_eq!(app.tab().editor.doc.text(), "zzzz\n");
        // A count that is neither a number nor the word for "as many as it takes"
        // is refused in the bar rather than played.
        macro_prompt(&mut app, "0", "many");
        assert_eq!(
            app.message(),
            Some("play macro times: type a number or `all`")
        );
        assert_eq!(app.tab().editor.doc.text(), "zzzz\n");
    }

    #[test]
    fn the_first_question_names_the_macro_and_the_saved_ones_count_from_one() {
        let mut app = app("\n");
        app.run(Action::ToggleRecording);
        app.handle(Key::Char('z'));
        app.run(Action::StopRecording);
        // A saved macro of this test's own, so the row a user would name exists.
        app.settings.macros.add(vec![Recorded::Insert("q".into())]);
        macro_prompt(&mut app, "1", "2");
        assert_eq!(app.message(), Some("Macro 1 played 2 time(s)"));
        // The recording left the caret after its `z`, so the saved macro's two
        // `q`s land after it.
        assert_eq!(app.tab().editor.doc.text(), "zqq\n");
        // Nought is the recording, and the count still applies to it.
        macro_prompt(&mut app, "0", "1");
        assert_eq!(app.message(), Some("macro played 1 time(s)"));
        assert_eq!(app.tab().editor.doc.text(), "zqqz\n");
        // A number past the last saved macro names nothing and is refused before
        // anybody is asked how often.
        prompt(&mut app, Action::RunMacroMultiple, "7");
        assert_eq!(
            app.message(),
            Some("play which macro: 0 for the recording, or a saved number")
        );
        assert!(!app.prompt.is_open(), "the count question was asked anyway");
    }

    #[test]
    fn all_runs_the_macro_until_an_iteration_changes_nothing() {
        // Three lines, and a macro that walks down one line at a time: the third
        // iteration lands on the last line, and the fourth changes nothing -- so
        // `all` stops there rather than at a number nobody counted.
        let mut app = app("one\ntwo\nthree\n");
        app.settings
            .macros
            .add(vec![Recorded::Move(Motion::LineDown, false)]);
        macro_prompt(&mut app, "1", "all");
        // Four lines, because the text ends in a line break: three moves reach the
        // last one, and the fourth is the iteration that changed nothing and
        // stopped the loop -- which is why the count is four and not three.
        assert_eq!(app.message(), Some("Macro 1 played 4 time(s), until it stopped"));
        assert_eq!(caret(&app).0, 3);
        // And a macro that never settles ends at the cap rather than hanging.
        app.settings.macros.add(vec![Recorded::Insert("x".into())]);
        macro_prompt(&mut app, "2", "ALL");
        assert_eq!(
            app.message(),
            Some("Macro 2 played 1000 time(s), until the cap")
        );
    }

    /// A folder holding two files, for the workspace tests.
    fn workspace_folder(name: &str) -> PathBuf {
        let dir = temp(&format!("workspace-{name}"));
        std::fs::create_dir_all(dir.join("sub")).expect("mkdir");
        std::fs::write(dir.join("one.txt"), "the document\n").expect("write");
        std::fs::write(dir.join("two.txt"), "the other one\n").expect("write");
        std::fs::write(dir.join("sub/deep.txt"), "deeper\n").expect("write");
        dir
    }

    /// Presses `Down` until the tree's cursor is on the row named `name`.
    fn walk_to(app: &mut App, name: &str) {
        let count = app.workspace.row_count();
        for index in 0..count {
            let here = app
                .workspace
                .path_at(index)
                .and_then(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()));
            if here.as_deref() == Some(name) {
                for _ in 0..index {
                    app.handle(Key::Down);
                }
                return;
            }
        }
        panic!("no row called {name} in {} rows", count);
    }

    #[test]
    fn the_workspace_dock_lists_the_folder_beside_the_text() {
        let dir = workspace_folder("dock");
        let mut app = no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        app.run(Action::FolderAsWorkspace);
        assert!(app.workspace.is_open());
        let rows = drawn(&mut app, 60, 12);
        // The dock takes a third of the width, its header says what the panel
        // is, and its last column is the border rather than a row of the tree.
        let dock = 60 / 3;
        // The title is cut to the column the dock got, as the window's is cut
        // to its own column: on a third of a terminal there is no room for the
        // count and the name both.
        assert!(rows[0].contains("Folder as"), "{rows:?}");
        assert!(rows[0].chars().nth(dock - 1) == Some('│'), "{rows:?}");
        assert!(rows.iter().any(|row| row.contains("two.txt")), "{rows:?}");
        // The document starts after the dock and its line number, and it is the
        // document the whole time: the dock takes columns, not the screen.
        let text = rows
            .iter()
            .position(|row| row.contains("the document"))
            .unwrap_or_else(|| panic!("no text: {rows:?}"));
        assert_eq!(
            column_of(&rows[text], "the document"),
            Some(dock + 4),
            "{rows:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_dock_follows_a_link_only_when_the_row_is_on() {
        let dir = workspace_folder("symlink");
        // A link to the subfolder, so the same file is reachable two ways.
        if std::os::unix::fs::symlink(dir.join("sub"), dir.join("linked")).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let mut app = no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        // Off, which is the default: the link is a row with nothing under it.
        app.run(Action::FolderAsWorkspace);
        let mut off = Vec::new();
        for index in 0..app.workspace.row_count() {
            let path = app.workspace.path_at(index).expect("a row");
            off.push(path.to_string_lossy().into_owned());
        }
        assert!(
            !off.iter().any(|path| path.contains("/linked/")),
            "{off:?}"
        );
        // On: the row is the folder it names, so opening it shows what stands
        // behind the link. The dock is rebuilt with the row on, which is what
        // pressing Folder as Workspace again does.
        app.workspace.close();
        app.settings.follow_symlinks = true;
        app.run(Action::FolderAsWorkspace);
        walk_to(&mut app, "linked");
        app.handle(Key::Enter);
        let mut on = Vec::new();
        for index in 0..app.workspace.row_count() {
            let path = app.workspace.path_at(index).expect("a row");
            on.push(path.to_string_lossy().into_owned());
        }
        assert!(
            on.iter().any(|path| path.ends_with("/linked/deep.txt")),
            "{on:?}"
        );
        // Flipping the row reaches the tree that is already open, which is what
        // `apply_settings` is for: no second Folder as Workspace press.
        app.settings.follow_symlinks = false;
        app.apply_settings();
        let mut again = Vec::new();
        for index in 0..app.workspace.row_count() {
            let path = app.workspace.path_at(index).expect("a row");
            again.push(path.to_string_lossy().into_owned());
        }
        assert!(
            !again.iter().any(|path| path.contains("/linked/")),
            "{again:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_row_opens_where_it_stands_and_a_file_row_opens_a_tab() {
        let dir = workspace_folder("rows");
        let mut app = no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        app.run(Action::FolderAsWorkspace);
        // A folder nobody has opened yet, one level in: `Enter` opens it, and
        // the dock stays up because the reader is still walking it.
        walk_to(&mut app, "sub");
        let before = app.workspace.row_count();
        app.handle(Key::Enter);
        assert!(app.workspace.is_open(), "the dock went away");
        assert!(app.workspace.row_count() > before, "the folder stayed shut");
        // A file is opened in a tab of its own, and the dock goes: on a terminal
        // the tree holds the arrows while it is up.
        walk_to(&mut app, "two.txt");
        app.handle(Key::Enter);
        assert!(!app.workspace.is_open(), "the dock stayed up");
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tab().editor.doc.path(), Some(dir.join("two.txt").as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Points the configuration directory at a folder of its own.
    ///
    /// The two tests below write `projects.conf`, and a suite that wrote the
    /// file of whoever runs it would be a suite that changed a reader's projects
    /// while claiming to check a panel.
    fn own_config(name: &str) -> std::path::PathBuf {
        let home = temp(name);
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a folder");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        home
    }

    #[test]
    fn saving_teaches_the_words_the_document_holds_and_the_forget_row_empties_them() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("learned-words");
        let dir = temp("learned-words-doc");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "quicksilver and the quicksilver again\n").expect("write");
        let mut app = no_bar(
            App::open_from(Some(&path), Session::default(), true).expect("open"),
        );
        app.run(Action::Save);
        // `and` and `the` are three letters, so they are learned too: the store
        // is about the words a reader types, not about the ones a dictionary
        // would keep.
        let held = app.vocabulary.words("quick", 5);
        assert_eq!(held, ["quicksilver"], "the save taught nothing");
        let file = nn_core::paths::config_file("words.txt").expect("a config dir");
        assert!(file.starts_with(&home), "{}", file.display());
        let text = std::fs::read_to_string(&file).expect("the words file");
        assert!(text.contains("quicksilver 2 "), "{text}");

        // The row under Settings drops them, and the file with them, so the
        // next start does not read back what was just forgotten.
        app.run(Action::ForgetLearnedWords);
        assert!(app.vocabulary.is_empty());
        let text = std::fs::read_to_string(&file).expect("the words file");
        assert!(text.is_empty(), "{text}");
        // And it says what it did rather than doing it in silence.
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("forgot"), "{said}");

        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_large_document_is_not_learnt_when_it_is_saved() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("large-learned");
        let file = nn_core::paths::config_file("words.txt").expect("a config dir");
        assert!(file.starts_with(&home), "{}", file.display());
        let dir = temp("large-learned-doc");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("notes.txt");
        std::fs::write(&path, "quicksilver and the quicksilver again\n").expect("write");
        let mut app = no_bar(
            App::open_from(Some(&path), Session::default(), true).expect("open"),
        );
        // A ceiling under the document's own length, which is what the
        // performance page does to a file too big to highlight well.
        app.editor().set_large_limit(1);
        app.run(Action::Save);
        assert!(
            app.vocabulary.is_empty(),
            "a document above the ceiling taught {} words",
            app.vocabulary.len()
        );
        assert!(!file.exists(), "the words file was written anyway");

        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_word_learned_in_one_run_completes_in_the_next() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("vocabulary-restart");
        let file = nn_core::paths::config_file("words.txt").expect("a config dir");
        assert!(file.starts_with(&home), "{}", file.display());
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("mkdir");
        std::fs::write(&file, "quicksilver 9 1000000\n").expect("write");
        let dir = temp("vocabulary-restart-doc");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("blank.txt");
        std::fs::write(&path, "quic\n").expect("write");
        let mut app = no_bar(
            App::open_from(Some(&path), Session::default(), true).expect("open"),
        );
        // The word is not in the document, so nothing but the store can offer
        // it. `End` puts the caret after `quic`, which is the position word
        // completion asks about: it replaces the run that ends at the caret.
        app.handle(Key::LineEnd);
        app.run(Action::CompleteWord);
        let labels: Vec<&str> = app.complete.items().iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"quicksilver"), "{labels:?}");

        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_project_panel_shows_the_project_and_a_second_press_puts_it_away() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("project-panel");
        let dir = workspace_folder("project");
        let mut app = no_bar(
            App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"),
        );
        // The first slot is empty and starts where the reader already is: a tree
        // of the document's own folder, under the name the slot was given.
        app.run(Action::ProjectPanel(0));
        assert!(app.workspace.is_open());
        let rows = drawn(&mut app, 80, 14);
        assert!(rows[0].contains("Project 1"), "{rows:?}");
        assert!(rows.iter().any(|row| row.contains("two.txt")), "{rows:?}");
        // The slot is written the moment it gains its root, so the window opens
        // the same project next time.
        let file = home.join("npp").join("projects.conf");
        let text = std::fs::read_to_string(&file).expect("the project file");
        assert!(text.contains("project Project 1"), "{text}");
        assert!(text.contains(&format!("root {}", dir.display())), "{text}");
        // A second press puts it away, a third brings it back to the same root
        // rather than seeding another one.
        app.run(Action::ProjectPanel(0));
        assert!(!app.workspace.is_open());
        app.run(Action::ProjectPanel(0));
        assert!(app.workspace.is_open());
        assert_eq!(app.projects.projects[0].roots.len(), 1, "a root per press");
        // A second slot is its own project: the dock switches rather than
        // closing, which is what a panel number is for.
        app.run(Action::ProjectPanel(1));
        let rows = drawn(&mut app, 80, 14);
        assert!(rows[0].contains("Project 2"), "{rows:?}");
        assert_eq!(app.projects.projects.len(), 2);
        // The folder tree is the same dock, and showing it forgets the slot: the
        // two panels cannot both be up.
        app.run(Action::FolderAsWorkspace);
        assert!(!app.workspace.is_open(), "the dock stayed up");
        app.run(Action::FolderAsWorkspace);
        let rows = drawn(&mut app, 80, 14);
        assert!(rows[0].contains("Folder as"), "{rows:?}");
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&dir);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_second_root_is_added_and_the_tree_is_read_again_from_disk() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("project-roots");
        let one = workspace_folder("root-one");
        let two = workspace_folder("root-two");
        let mut app = no_bar(
            App::open_from(Some(&one.join("one.txt")), Session::default(), true).expect("open"),
        );
        // No project exists yet: the row makes one instead of refusing, which is
        // what the window does on a machine that has never had one.
        app.run(Action::AddProjectRoot);
        assert_eq!(app.projects.projects.len(), 1);
        assert_eq!(app.projects.projects[0].roots, [one.clone()]);
        assert!(app.workspace.is_open(), "the panel did not show");
        let before = app.workspace.row_count();
        // A document from another folder adds a second root, and the tree lists
        // both: one scan per root, one after the other.
        app.open_path(&two.join("one.txt").display().to_string());
        app.run(Action::AddProjectRoot);
        assert_eq!(app.projects.projects[0].roots, [one.clone(), two.clone()]);
        assert!(app.workspace.row_count() > before, "the second root is blank");
        // The same folder twice is refused and said, rather than listed twice.
        app.run(Action::AddProjectRoot);
        assert_eq!(app.projects.projects[0].roots.len(), 2);
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("Already in the project"), "{said}");
        // A file written by another program arrives on `Refresh Folder`.
        std::fs::write(one.join("later.txt"), "later\n").expect("write");
        let rows = drawn(&mut app, 90, 16);
        assert!(!rows.iter().any(|row| row.contains("later.txt")), "{rows:?}");
        app.run(Action::RefreshFolder);
        let rows = drawn(&mut app, 90, 16);
        assert!(rows.iter().any(|row| row.contains("later.txt")), "{rows:?}");
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&one);
        let _ = std::fs::remove_dir_all(&two);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_letter_narrows_the_dock_and_never_reaches_the_document() {
        let dir = workspace_folder("filter");
        let mut app = no_bar(App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"));
        app.run(Action::FolderAsWorkspace);
        let all = app.workspace.row_count();
        let text = app.tab().editor.doc.text();
        // `de` is in `deep.txt` and nowhere in the folder's own name, so the
        // tree narrows to that file and the path down to it.
        app.handle(Key::Char('d'));
        app.handle(Key::Char('e'));
        assert_eq!(app.tab().editor.doc.text(), text, "the letter was typed");
        assert_eq!(app.workspace.row_count(), 3, "the rows did not narrow");
        let rows = drawn(&mut app, 60, 12);
        assert!(rows[1].contains("Filter: de_"), "{rows:?}");
        // One Escape is the filter's, the next is the dock's.
        app.handle(Key::Escape);
        assert!(app.workspace.is_open(), "the dock went with the filter");
        assert_eq!(app.workspace.row_count(), all);
        app.handle(Key::Escape);
        assert!(!app.workspace.is_open(), "the dock stayed up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_browser_opens_every_marked_file_as_its_own_tab() {
        let dir = std::env::temp_dir().join(format!("npp-tui-marked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("one.txt"), "one\n").expect("write");
        std::fs::write(dir.join("two.txt"), "two\n").expect("write");
        let mut app = no_bar(
            App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"),
        );
        // The box opens on the folder the document is in, and names both files.
        app.run(Action::Open);
        assert!(app.browser.is_open());
        let rows = drawn(&mut app, 60, 16);
        let text = rows.join("\n");
        assert!(text.contains("one.txt"), "{text}");
        assert!(text.contains("two.txt"), "{text}");
        // `..`, `one.txt`, `two.txt`: the second file is two rows down.
        app.handle(Key::Down);
        app.handle(Key::Down);
        app.handle(Key::Char(' '));
        app.handle(Key::Enter);
        assert!(!app.browser.is_open(), "the box stayed up");
        assert_eq!(app.tabs.len(), 2, "the marked file did not open");
        assert_eq!(app.tab().editor.doc.path(), Some(dir.join("two.txt").as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn escape_puts_the_browser_away_and_opens_nothing() {
        let path = temp("open-escape.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = app("first\n");
        app.run(Action::Open);
        assert!(app.browser.is_open());
        // A letter is the box's, not the document's, while it is up.
        app.handle(Key::Char('x'));
        assert_eq!(
            app.tab().editor.doc.text(),
            "first\n",
            "a letter reached the page"
        );
        let rows = drawn(&mut app, 60, 14);
        assert!(rows.join("\n").contains("Filter: x"), "{rows:?}");
        // The first `Escape` is the filter's, and the second is the box's.
        app.handle(Key::Escape);
        assert!(app.browser.is_open(), "the box closed on the first press");
        app.handle(Key::Escape);
        assert!(!app.browser.is_open(), "the box stayed up");
        assert_eq!(app.tabs.len(), 1, "a press opened a tab");
        assert!(app.message().unwrap_or_default().contains("closed"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_folder_can_be_chosen_from_the_browser() {
        let dir = workspace_folder("prompt");
        let mut app = app("just text\n");
        prompt(&mut app, Action::OpenFolderAsWorkspace, &dir.display().to_string());
        assert!(app.workspace.is_open());
        assert_eq!(
            app.message(),
            Some(&*format!("workspace: {}", dir.display()))
        );
        // A path that is not a folder is refused rather than shown as an empty
        // tree, which is what the window says.
        let file = dir.join("one.txt");
        prompt(&mut app, Action::OpenFolderAsWorkspace, &file.display().to_string());
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.ends_with("is not a folder"), "{message}");
        // And the command that shows the document's folder closes it again.
        app.run(Action::FolderAsWorkspace);
        assert!(!app.workspace.is_open(), "the dock stayed up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_about_row_opens_a_box_that_owns_the_keyboard() {
        let mut app = app("one\n");
        app.run(Action::About);
        assert!(app.about.is_open());
        let rows = drawn(&mut app, 80, 24).join("\n");
        assert!(rows.contains(" About "), "{rows}");
        // The notice the licence asks for, in the shared words.
        assert!(rows.contains("ABSOLUTELY NO WARRANTY"), "{rows}");
        // Modal: a letter is not an edit, and the box stays up.
        app.handle(Key::Char('x'));
        assert_eq!(app.tabs[0].editor.doc.text(), "one\n");
        assert!(app.about.is_open());
        app.handle(Key::Escape);
        assert!(!app.about.is_open());
        // And the keys belong to the document again.
        app.handle(Key::Char('x'));
        assert_eq!(app.tabs[0].editor.doc.text(), "xone\n");
    }

    #[test]
    fn the_document_list_lists_the_tabs_and_a_row_switches_to_them() {
        let mut app = app("first\n");
        app.run(Action::New);
        app.run(Action::New);
        app.tabs[0].editor.doc.set_path(Path::new("/tmp/one.txt"));
        app.tabs[1].editor.doc.set_path(Path::new("/tmp/two.txt"));
        // The second document is in front, so the list opens on its row.
        app.active = 1;
        app.run(Action::DocumentList);
        assert!(app.docs.is_open());
        let rows = drawn(&mut app, 60, 20);
        let header = rows
            .iter()
            .position(|row| row.contains("Document List"))
            .unwrap_or_else(|| panic!("no list: {rows:?}"));
        // The header is the panel's second line, and the rows are sorted by
        // name: the unnamed buffer, then `one.txt`, then `two.txt`.
        assert!(rows[header + 1].contains("Name"), "{rows:?}");
        assert!(rows[header + 2].contains("[No Name]"), "{rows:?}");
        assert!(rows[header + 3].contains("one.txt"), "{rows:?}");
        assert!(rows[header + 4].contains("two.txt"), "{rows:?}");
        // The document in front is marked, in the window's own way.
        assert!(rows[header + 4].contains("*"), "{rows:?}");
        assert!(!rows[header + 3].contains("*"), "{rows:?}");
        // A row is chosen with Enter, which switches and leaves the panel up:
        // it is a panel, not the picker it used to be.
        app.handle(Key::Up);
        app.handle(Key::Enter);
        assert_eq!(app.active, 0, "the row above `two.txt` is `one.txt`");
        assert!(app.docs.is_open(), "the panel closed on the row it chose");
        assert_eq!(app.message(), Some("one.txt (1/3)"));
        // Escape puts it away without switching anything.
        app.handle(Key::Escape);
        assert!(!app.docs.is_open());
        assert_eq!(app.active, 0);
    }

    #[test]
    fn the_document_list_sorts_by_name_while_the_strip_keeps_its_own_order() {
        // The space that turns the order round writes the settings file, so this
        // takes the lock and a configuration folder of its own like every other
        // row that writes one.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("doc-list-sort");
        let mut app = app("first\n");
        app.run(Action::New);
        app.run(Action::New);
        // The strip in one order, the names in another: `three.txt` is the last
        // tab and sorts last anyway, and the two before it swap.
        app.tabs[0].editor.doc.set_path(Path::new("/tmp/two.txt"));
        app.tabs[1].editor.doc.set_path(Path::new("/tmp/one.txt"));
        app.tabs[2].editor.doc.set_path(Path::new("/tmp/three.txt"));
        app.active = 1;
        app.run(Action::DocumentList);
        let rows = drawn(&mut app, 60, 20);
        let header = rows
            .iter()
            .position(|row| row.contains("Document List"))
            .unwrap_or_else(|| panic!("no list: {rows:?}"));
        // By name: one, three, two -- which is not the strip's order.
        assert!(rows[header + 2].contains("one.txt"), "{rows:?}");
        assert!(rows[header + 3].contains("three.txt"), "{rows:?}");
        assert!(rows[header + 4].contains("two.txt"), "{rows:?}");
        // And a row switches to the document it names, not to the tab of its own
        // number: the row under the cursor is `three.txt`, which is the last tab
        // while the row above it is the second.
        app.handle(Key::Down);
        assert!(app.docs.is_open());
        app.handle(Key::Enter);
        assert_eq!(app.active, 2);
        assert_eq!(app.message(), Some("three.txt (3/3)"));
        // Turned round, the list is the strip's order back again.
        app.handle(Key::Char(' '));
        let rows = drawn(&mut app, 60, 20);
        let header = rows
            .iter()
            .position(|row| row.contains("Document List"))
            .unwrap();
        assert!(rows[header + 2].contains("two.txt"), "{rows:?}");
        assert!(rows[header + 4].contains("one.txt"), "{rows:?}");
        // And the order is written down, so the next start draws it that way.
        let text = std::fs::read_to_string(home.join("npp").join("settings.txt"))
            .expect("the settings file");
        assert!(text.contains("doc_list_sort -name"), "{text}");
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_three_lists_share_the_rows_above_the_status_bar() {
        let mut app = declarations();
        app.run(Action::New);
        // Back to the document that declares something, so the second list can be
        // opened at all: a blank page has no symbols to show.
        app.active = 0;
        app.run(Action::DocumentList);
        assert!(app.docs.is_open());
        // The function list takes the rows over, and so does a search.
        app.run(Action::ToggleFunctionList);
        assert!(app.symbols.is_open(), "{}", app.message().unwrap_or(""));
        assert!(!app.docs.is_open(), "both lists claimed the rows");
        app.run(Action::DocumentList);
        assert!(app.docs.is_open());
        app.results.set_hits(vec![nn_core::Hit {
            path: PathBuf::from("/tmp/notes.txt"),
            line: 0,
            column: 0,
            text: "a hit".to_string(),
            tab: None,
        }]);
        app.run(Action::SearchResultsWindow);
        assert!(!app.docs.is_open(), "both lists claimed the rows");
        let rows = drawn(&mut app, 60, 20);
        assert!(!rows.iter().any(|row| row.contains("Document List")), "{rows:?}");
    }

    #[test]
    fn the_two_lists_share_the_rows_above_the_status_bar() {
        let mut app = declarations();
        app.results.set_hits(vec![nn_core::Hit {
            path: PathBuf::from("/tmp/notes.txt"),
            line: 0,
            column: 0,
            text: "a hit".to_string(),
            tab: None,
        }]);
        app.run(Action::ToggleFunctionList);
        assert!(app.symbols.is_open());
        assert!(!app.results.is_open(), "both lists claimed the rows");
        let rows = drawn(&mut app, 60, 16);
        assert!(rows.iter().any(|row| row.trim() == "4 symbols"), "{rows:?}");
        assert!(!rows.iter().any(|row| row.contains("1 result")), "{rows:?}");
    }

    #[test]
    fn unsaved_changes_take_two_presses_of_ctrl_q() {
        let mut app = app("text");
        app.handle(Key::Char('!'));
        assert!(app.tab().editor.doc.is_dirty());
        app.handle(Key::Ctrl('q'));
        assert!(!app.take_quit(), "the first press left without asking");
        assert!(app.message().unwrap_or_default().contains("unsaved"));
        app.handle(Key::Ctrl('q'));
        assert!(app.take_quit(), "the second press did not leave");
    }

    #[test]
    fn saving_writes_the_file_and_clears_the_mark() {
        let path = std::env::temp_dir().join(format!("npp-tui-save-{}.txt", std::process::id()));
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.handle(Key::LineEnd);
        app.handle(Key::Char('!'));
        assert!(app.tab().editor.doc.is_dirty());
        app.handle(Key::Ctrl('s'));
        let dirty = app.tab().editor.doc.is_dirty();
        assert!(!dirty, "{}", app.message().unwrap_or(""));
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "one!\n");
        let _ = std::fs::remove_file(&path);
    }

    /// A path in the temporary directory, named after this test binary.
    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("npp-tui-{}-{name}", std::process::id()))
    }

    /// Opens the prompt `action` asks for and types `text` into it.
    ///
    /// The field is emptied first, because Save As starts with the document's
    /// own path in it and Save As on an untitled buffer starts with the
    /// Default Directory row's directory: these tests are about the name that
    /// is typed, not about what stood in front of it. `Delete` and not
    /// `Backspace`, because the caret opens at the end of the prefilled text.
    fn prompt(app: &mut App, action: Action, text: &str) {
        app.run(action);
        // `Open` and *Folder as Workspace* are answered by the file browser now,
        // and its filter is where a path is typed: the same helper, because a
        // test says which answer it gives rather than which widget takes it.
        if app.browser.is_open() {
            for ch in text.chars() {
                app.handle(Key::Char(ch));
            }
            app.handle(Key::Enter);
            return;
        }
        if app.prompt.is_open() {
            app.handle(Key::LineStart);
            for _ in 0..512 {
                app.handle(Key::Delete);
            }
        }
        for ch in text.chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
    }

    #[test]
    fn a_bracket_and_a_quote_are_typed_as_a_pair() {
        for (opener, expected) in [('(', "()"), ('[', "[]"), ('{', "{}"), ('"', "\"\""), ('\'', "''")]
        {
            let mut app = app("");
            app.handle(Key::Char(opener));
            // The pair is written and the caret sits between its halves, which is
            // where the next character goes.
            assert_eq!(app.tabs[0].editor.doc.text(), expected, "{opener}");
            assert_eq!(app.tabs[0].editor.caret(), 1, "{opener}");
            // A closer that is already in front of the caret is stepped over
            // rather than doubled.
            app.handle(Key::Char(expected.chars().nth(1).unwrap()));
            assert_eq!(app.tabs[0].editor.doc.text(), expected, "{opener}");
            assert_eq!(app.tabs[0].editor.caret(), 2, "{opener}");
        }
    }

    #[test]
    fn typing_a_tag_in_html_writes_its_partner_and_leaves_the_caret_inside() {
        let path = temp("tags.html");
        std::fs::write(&path, "").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        for ch in "<div>".chars() {
            app.handle(Key::Char(ch));
        }
        assert_eq!(app.tabs[0].editor.doc.text(), "<div></div>");
        assert_eq!(app.tabs[0].editor.caret(), 5);
        // A void element has no partner, and neither does a tag that closes
        // itself or a closing tag.
        for ch in "<br>".chars() {
            app.handle(Key::Char(ch));
        }
        assert!(app.tabs[0].editor.doc.text().contains("<br>"), "{:?}", app.tabs[0].editor.doc.text());
        assert!(!app.tabs[0].editor.doc.text().contains("<br></br>"));
    }

    #[test]
    fn a_tag_is_only_closed_in_markup_and_only_when_the_switch_is_on() {
        // A `<div>` in a text buffer is a `<div>` and nothing more: a `Vec<T>` in
        // Rust must not sprout a `</T>`.
        let mut app = app("");
        for ch in "<div>".chars() {
            app.handle(Key::Char(ch));
        }
        assert_eq!(app.tabs[0].editor.doc.text(), "<div>");

        let path = temp("tags-off.html");
        std::fs::write(&path, "").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.settings_mut().auto_close_tags = false;
        for ch in "<div>".chars() {
            app.handle(Key::Char(ch));
        }
        assert_eq!(app.tabs[0].editor.doc.text(), "<div>");
    }

    #[test]
    fn ctrl_o_opens_the_file_that_was_typed() {
        let path = temp("open.txt");
        std::fs::write(&path, "one\ntwo\n").expect("write");
        let mut app = app("first\n");
        app.handle(Key::Ctrl('o'));
        // The box names itself in the window's words, and a typed absolute path
        // goes straight to it rather than being walked to.
        let rows = drawn(&mut app, 60, 14);
        assert!(
            rows.iter().any(|row| row.contains("Open File")),
            "{:?}",
            rows
        );
        for ch in path.display().to_string().chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert_eq!(app.tab().editor.doc.path(), Some(path.as_path()));
        assert_eq!(app.tab().editor.doc.text().as_str(), "one\ntwo\n");
        assert_eq!(app.tab().editor.caret(), 0, "the caret did not go to the top");
        assert!(app.message().unwrap_or_default().starts_with("opened"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_name_that_is_not_there_opens_a_blank_page_for_it() {
        let path = temp("not-yet.txt");
        let _ = std::fs::remove_file(&path);
        let app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("a missing name is not an error"));
        assert_eq!(app.tab().editor.doc.path(), Some(path.as_path()));
        assert!(!app.tab().editor.doc.is_dirty(), "the blank page started dirty");
        assert_eq!(app.tab().editor.doc.text().as_str(), "");
    }

    #[test]
    fn save_as_appends_the_extension_of_the_documents_language() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = temp("append-extension");
        let _ = std::fs::remove_file(&path);
        let mut typed_app = app("one\n");
        typed_app.set_language(Language::Spec(nn_core::lang_by_name("Rust").expect("Rust")));
        // Off, the name is written as typed: the manual's unchecked box.
        prompt(&mut typed_app, Action::SaveAs, &path.display().to_string());
        assert!(path.exists(), "the typed name is the file");
        assert_eq!(typed_app.tab().editor.doc.path(), Some(path.as_path()));
        let _ = std::fs::remove_file(&path);
        // On, it gains the language's first extension.
        let mut named_app = app("one\n");
        named_app.settings.append_extension = true;
        named_app.set_language(Language::Spec(nn_core::lang_by_name("Rust").expect("Rust")));
        prompt(&mut named_app, Action::SaveAs, &path.display().to_string());
        let named = path.with_extension("rs");
        assert!(named.exists(), "the suffix was appended");
        assert_eq!(named_app.tab().editor.doc.path(), Some(named.as_path()));
        // A name that carries a suffix already is left alone, which is the case
        // the manual describes as typing the extension you want.
        let chosen = path.with_extension("cxx");
        let _ = std::fs::remove_file(&chosen);
        prompt(&mut named_app, Action::SaveAs, &chosen.display().to_string());
        assert!(chosen.exists(), "the typed suffix stands");
        let _ = std::fs::remove_file(&chosen);
        let _ = std::fs::remove_file(&named);
    }

    #[test]
    fn save_as_writes_the_file_and_adopts_the_name() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = temp("save-as.txt");
        let _ = std::fs::remove_file(&path);
        let mut app = app("one\n");
        prompt(&mut app, Action::SaveAs, &path.display().to_string());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "one\n");
        assert_eq!(app.tab().editor.doc.path(), Some(path.as_path()));
        assert!(!app.tab().editor.doc.is_dirty());
        assert!(app.message().unwrap_or_default().starts_with("saved"));
        // Once the message has been cleared by the next keystroke, the bar names
        // the file the buffer now holds.
        app.handle(Key::Down);
        let rows = drawn(&mut app, 60, 4);
        let name = path.file_name().expect("a file name").to_string_lossy();
        assert!(rows[3].contains(&*name), "{:?}", rows);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_makefile_is_highlighted_as_a_makefile() {
        // `#` starts a comment in a Makefile and in no C-like language, so the
        // tone tells the two apart without reaching into the lexer. The file has
        // to be called `Makefile`, and the temporary name carries a prefix, so
        // it goes in a directory of its own.
        let dir = temp("makefile-dir");
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("Makefile");
        std::fs::write(&path, "# a comment\nall:\n\techo hi\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        // The caret tone is drawn over the text's, so it moves out of the way.
        app.handle(Key::Down);
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        // Column 4 is the first cell of the text: the first four are the gutter.
        assert_eq!(grid.get(0, 4).tone, Tone::Comment);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_is_read_from_its_first_line() {
        // No extension: the only thing that says `#!/bin/sh` is the first line.
        let path = temp("tool");
        std::fs::write(&path, "#!/bin/sh\n# a comment\necho hi\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        // Down and LineEnd put the caret past the `#`, which the caret tone
        // would otherwise cover.
        app.handle(Key::Down);
        app.handle(Key::LineEnd);
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        assert_eq!(ink(grid.get(1, 4).tone), Tone::Comment);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn saving_under_a_new_name_changes_the_language_with_it() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = temp("language.json");
        let _ = std::fs::remove_file(&path);
        let mut app = app("fn main() {}\n");
        // The caret stands on the `f`, and the caret's tone is drawn over the
        // text's, so it is moved out of the way first.
        app.handle(Key::LineEnd);
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        // The document has no name, so it is drawn as code, and `fn` is a keyword.
        assert_eq!(ink(grid.get(0, 4).tone), Tone::Keyword);
        prompt(&mut app, Action::SaveAs, &path.display().to_string());
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        assert_ne!(
            grid.get(0, 4).tone,
            Tone::Keyword,
            "the buffer kept the lexer of the name it used to have"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn new_gives_a_blank_page_in_a_tab_of_its_own() {
        let path = temp("new.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.run(Action::New);
        assert_eq!(app.tab().editor.doc.path(), None);
        assert_eq!(app.tab().editor.doc.text().as_str(), "");
        // The file that was open is still open, with its own text: that is what
        // the window's `New` does and what this now does too.
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs[0].editor.doc.text().as_str(), "one\n");
        // The strip names both documents and the text has moved down a row to
        // make room for it; the bar keeps naming the one in front.
        let rows = drawn(&mut app, 40, 4);
        assert!(rows[0].contains("new.txt"), "{:?}", rows);
        assert!(rows[0].contains("[No Name]"), "{:?}", rows);
        assert!(rows[1].starts_with('1'), "{:?}", rows);
        assert!(rows[3].trim_start().starts_with("[No Name]"), "{:?}", rows);
        // A second `New` is a third tab, and the first two keep what they had --
        // including the character typed into the second one.
        app.handle(Key::Char('x'));
        app.run(Action::New);
        assert_eq!(app.tabs.len(), 3);
        assert_eq!(app.tabs[1].editor.doc.text().as_str(), "x");
        assert!(app.tabs[1].editor.doc.is_dirty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_second_document_does_not_cost_the_first_its_changes() {
        let first = temp("tab-first.txt");
        let second = temp("tab-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        app.handle(Key::Char('X'));
        // Opening while the buffer is dirty used to be refused; a tab is the
        // answer that loses nothing, and it is the window's.
        prompt(&mut app, Action::Open, &second.display().to_string());
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tab().editor.doc.text().as_str(), "two\n");
        assert_eq!(app.tabs[0].editor.doc.text().as_str(), "Xone\n");
        assert!(app.tabs[0].editor.doc.is_dirty());
        // `Ctrl+PageUp` goes back, and the edit and the caret are both there.
        app.handle(Key::CtrlPageUp);
        assert_eq!(app.tab().editor.doc.text().as_str(), "Xone\n");
        assert_eq!(caret(&app), (0, 1));
        let rows = drawn(&mut app, 100, 4);
        assert!(rows[0].contains("tab-first.txt"), "{:?}", rows);
        assert!(rows[0].contains("tab-second.txt"), "{:?}", rows);
        assert!(rows[1].starts_with("1  \u{2588}Xone"), "{:?}", rows);
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn the_recent_rows_follow_the_count_and_the_submenu_row() {
        let mut app = app("scratch");
        let mut written = Vec::new();
        for index in 0..12 {
            let path = temp(&format!("recent-{index}.txt"));
            std::fs::write(&path, "x\n").expect("write");
            app.session.push_recent(&path);
            written.push(path);
        }
        app.settings_mut().recent_count = 3;
        app.rebuild_menus();
        let file = &app.menus.tree()[0].items;
        let listed: Vec<&str> = file
            .iter()
            .filter(|item| matches!(item.action, Action::OpenRecent(_)))
            .map(|item| item.english.as_str())
            .collect();
        assert_eq!(listed.len(), 3);
        // The newest first, and the row still opens the file it names: the
        // index counts from the top of the truncated list and of the session
        // alike.
        assert!(listed[0].ends_with("recent-11.txt"), "{}", listed[0]);
        assert!(file.iter().any(|item| item.action == Action::ClearRecent));
        app.run(Action::OpenRecent(2));
        assert_eq!(
            app.tab().editor.doc.path(),
            Some(written[9].as_path()),
        );
        // The submenu row is where they stand, not how many there are.
        app.settings_mut().recent_submenu = true;
        app.rebuild_menus();
        let file = &app.menus.tree()[0].items;
        assert!(!file
            .iter()
            .any(|item| matches!(item.action, Action::OpenRecent(_))));
        let submenu = file
            .iter()
            .find(|item| item.english == "Recent Files")
            .expect("a Recent Files submenu");
        assert_eq!(
            submenu
                .children
                .iter()
                .filter(|item| matches!(item.action, Action::OpenRecent(_)))
                .count(),
            3
        );
        for path in written {
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn the_file_prompts_start_where_the_default_directory_row_says() {
        let dir = temp("startdir");
        std::fs::create_dir_all(&dir).expect("a directory");
        let nested = dir.join("n.txt");
        std::fs::write(&nested, "one\n").expect("write");
        let mut app = app("scratch");
        // Following the document is the default, and an untitled buffer has no
        // directory of its own to follow.
        assert_eq!(app.start_directory(), "");
        // The Open field starts with the path of the file in front, so a Save
        // As or an Open is one keystroke from where the work is.
        prompt(&mut app, Action::Open, &nested.display().to_string());
        assert_eq!(app.start_directory(), format!("{}/", dir.display()));
        // A new buffer follows nothing, so the default row leaves the field
        // empty -- while the memory the answered dialog left is still there.
        app.run(Action::New);
        assert_eq!(app.start_directory(), "");
        app.settings_mut().default_directory = DefaultDirectory::LastUsed;
        assert_eq!(app.start_directory(), format!("{}/", dir.display()));
        // Which is what the bar shows, not just what the helper returns.
        app.run(Action::Open);
        let rows = drawn(&mut app, 100, 8);
        assert!(
            rows.iter().any(|row| row.contains(&format!("{}/", dir.display()))),
            "{:?}",
            rows
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_painted_tab_is_drawn_in_its_colour_and_a_plain_one_is_not() {
        let first = temp("paint-first.txt");
        let second = temp("paint-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        let mut grid = Grid::new(60, 4);
        app.draw(&mut grid);
        // Nothing painted: every cell of the strip has the tone's own colours.
        let strip: Vec<_> = (0..60).map(|column| grid.get(0, column)).collect();
        assert!(strip.iter().all(|cell| cell.ink.is_none()));
        // Paint the second tab, and its cells carry the colour as ink while the
        // tab in front still carries its lit tone.
        app.tab_mut().colour = TabColour::Blue;
        let mut grid = Grid::new(60, 4);
        app.draw(&mut grid);
        let blue = TabColour::Blue.rgb().expect("blue has a colour");
        let name = "paint-second.txt";
        let at = {
            let row: String = (0..60).map(|column| grid.get(0, column).ch).collect();
            row.find(name).expect("the tab is on the strip")
        };
        assert_eq!(grid.get(0, at).ink, Some(blue));
        assert_eq!(grid.get(0, at).tone, Tone::MenuHover, "the lit one");
        // The other tab keeps its own look.
        assert!(grid.get(0, 0).ink.is_none(), "{:?}", grid.get(0, 0));
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn the_strip_names_the_documents_and_lights_the_one_in_front() {
        let first = temp("strip-first.txt");
        let second = temp("strip-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        // One document is no strip at all, so its first line is on row nought.
        let rows = drawn(&mut app, 40, 4);
        assert!(rows[0].starts_with("1   one"), "{:?}", rows);
        prompt(&mut app, Action::Open, &second.display().to_string());
        // Wide enough for both names: the two temporary files carry the process
        // id in their names, and the strip drops what does not fit.
        let rows = drawn(&mut app, 80, 4);
        assert!(rows[0].contains("strip-first.txt"), "{:?}", rows);
        assert!(rows[0].contains("strip-second.txt"), "{:?}", rows);
        // The one in front wears the tone an open menu's title wears, and the
        // other one the strip's own; both are the window's menu colours.
        let mut grid = Grid::new(80, 4);
        app.draw(&mut grid);
        let strip: String = (0..80).map(|column| grid.get(0, column).ch).collect();
        let tone_of = |needle: &str| {
            let at = strip.find(needle).expect("on the strip");
            grid.get(0, at).tone
        };
        assert_eq!(tone_of("strip-first.txt"), Tone::Menu);
        assert_eq!(tone_of("strip-second.txt"), Tone::MenuHover);
        // Unsaved changes put a `*` after the name, which is the mark the bar
        // uses as well.
        app.handle(Key::Char('!'));
        let rows = drawn(&mut app, 80, 4);
        assert!(rows[0].contains("strip-second.txt*"), "{:?}", rows);
        // A strip wider than the screen keeps the document in front whole and
        // drops the name to its left, because the one being typed into is the one
        // that must not be hidden. Forty columns hold the second name and not the
        // two of them.
        let mut narrow = Grid::new(40, 4);
        app.draw(&mut narrow);
        let row: String = (0..40).map(|column| narrow.get(0, column).ch).collect();
        assert!(row.contains("strip-second.txt*"), "{row:?}");
        assert!(!row.contains("first"), "{row:?}");
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn pinning_moves_the_tab_to_the_front_of_the_strip_and_marks_it() {
        let first = temp("pin-first.txt");
        let second = temp("pin-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        // The second tab is in front, so it is the one that gets pinned.
        app.run(Action::PinTab);
        assert!(app.tabs[0].pinned, "the pinned tab did not move to the front");
        assert!(!app.tabs[1].pinned);
        assert_eq!(app.tab().editor.doc.path(), Some(second.as_path()));
        assert!(app.message().unwrap_or_default().starts_with("Pinned "));
        // A `^` says so, ASCII because a terminal draws nothing wider and the
        // other two marks are `*` and `!`.
        let rows = drawn(&mut app, 80, 4);
        assert!(rows[0].starts_with(" ^"), "{:?}", rows);
        assert!(rows[0].contains("pin-second.txt"), "{:?}", rows);
        // Unpinning puts the mark away and leaves the tab where it stands.
        app.run(Action::PinTab);
        let rows = drawn(&mut app, 80, 4);
        assert!(!rows[0].contains('^'), "{:?}", rows);
        assert!(app.message().unwrap_or_default().starts_with("Unpinned "));
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn a_bulk_close_keeps_the_pinned_tabs_and_the_side_it_was_asked_for() {
        let first = temp("bulk-first.txt");
        let second = temp("bulk-second.txt");
        let third = temp("bulk-third.txt");
        for (path, text) in [(&first, "one\n"), (&second, "two\n"), (&third, "three\n")] {
            std::fs::write(path, text).expect("write");
        }
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        prompt(&mut app, Action::Open, &third.display().to_string());
        assert_eq!(app.tabs.len(), 3);
        // Pinning the middle one and then closing the others leaves it alone,
        // even though it is neither in front nor on the kept side.
        app.handle(Key::CtrlPageUp);
        app.run(Action::PinTab);
        app.run(Action::CloseOthers);
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].pinned);
        // Close To Left keeps the tab in front and what stands to its right.
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        prompt(&mut app, Action::Open, &third.display().to_string());
        app.handle(Key::CtrlPageUp);
        app.run(Action::CloseToLeft);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs[0].editor.doc.path(), Some(second.as_path()));
        // Close To Right keeps the tab in front and what stands to its left.
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        prompt(&mut app, Action::Open, &third.display().to_string());
        app.handle(Key::CtrlPageUp);
        app.run(Action::CloseToRight);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs[1].editor.doc.path(), Some(second.as_path()));
        // Closing the last one leaves a blank page, because a pane always holds
        // a document.
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        app.run(Action::CloseAll);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].editor.doc.path(), None);
        for path in [&first, &second, &third] {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn a_bulk_close_refuses_whole_while_a_doomed_tab_holds_an_edit() {
        let first = temp("dirty-first.txt");
        let second = temp("dirty-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        // The edit goes in the tab that Close Others would drop, since the tab
        // in front is the one it keeps.
        app.handle(Key::Char('!'));
        prompt(&mut app, Action::Open, &second.display().to_string());
        app.run(Action::CloseOthers);
        // Nothing was closed: a bulk close has no prompt to catch an edit one
        // tab at a time, so it refuses and says what stands in the way.
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(
            app.message(),
            Some("1 unsaved tab(s) \u{2014} save or close them first")
        );
        // Close All But Pinned never dooms the pinned tab, not even when it is
        // the one holding an edit.
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        app.handle(Key::Char('!'));
        app.run(Action::PinTab);
        app.run(Action::CloseAllButPinned);
        assert_eq!(app.tabs.len(), 1, "the pinned tab is not doomed");
        assert_eq!(app.tabs[0].editor.doc.text().as_str(), "!two\n");
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn save_all_asks_when_the_row_is_ticked() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = temp("save-all-asked.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.handle(Key::Char('!'));
        app.settings.save_all_confirm = true;
        app.run(Action::SaveAll);
        // The box is up, and nothing was written while it waits.
        assert!(app.confirm.is_open(), "no question was asked");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "one\n");
        // `No` writes nothing and says so; the row stays ticked, so the next
        // press asks again.
        app.answer_confirm(1);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "one\n");
        assert_eq!(app.message(), Some("Save All cancelled"));
        assert!(app.settings.save_all_confirm);
        // `Yes` writes.
        app.run(Action::SaveAll);
        app.answer_confirm(0);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "!one\n");
        // `Always Yes` writes, and clears the row that asked.
        app.handle(Key::Char('?'));
        app.run(Action::SaveAll);
        app.answer_confirm(2);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "!?one\n");
        assert!(!app.settings.save_all_confirm);
        assert_eq!(app.message(), Some("Save All will not ask again"));
        // With the row clear the command is one keystroke again.
        app.handle(Key::Char('#'));
        app.run(Action::SaveAll);
        assert!(!app.confirm.is_open());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "!?#one\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn save_all_writes_every_named_tab_and_counts_them() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let first = temp("save-all-first.txt");
        let second = temp("save-all-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        // The edit is in the second tab; the first one is saved as it was.
        app.handle(Key::Char('!'));
        // An unnamed buffer is skipped rather than counted, because there is no
        // file to write.
        app.run(Action::New);
        app.run(Action::SaveAll);
        assert_eq!(std::fs::read_to_string(&first).expect("read"), "one\n");
        assert_eq!(std::fs::read_to_string(&second).expect("read"), "!two\n");
        assert_eq!(app.message(), Some("Saved 2 file(s)"));
        assert!(!app.tabs[0].editor.doc.is_dirty());
        assert!(!app.tabs[1].editor.doc.is_dirty());
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    /// Walks the strip's menu to the first row whose label starts with `label`.
    fn walk_menu_to(app: &mut App, label: &str) -> bool {
        for _ in 0..30 {
            let Some(row) = app.strip_menu.current() else {
                return false;
            };
            if row.text().starts_with(label) {
                return true;
            }
            app.handle(Key::Down);
        }
        false
    }

    #[test]
    fn shift_f10_opens_the_tab_menu_under_the_strip() {
        let mut app = app("one\ntwo\n");
        app.handle(Key::ShiftFunction(10));
        let rows = drawn(&mut app, 60, 20);
        // The strip is not drawn with one tab, so the box starts on row 0 and
        // the first of its rows is `Close`: one tab means Close Others and both
        // sides are dim, but the rows are there.
        assert!(rows[0].starts_with('\u{250c}'), "{:?}", rows[0]);
        assert!(rows[1].contains("Close"), "{:?}", rows[1]);
        assert!(rows[2].contains("Close Others"), "{:?}", rows[2]);
        // A dim row is drawn, and drawn in the window's dim colour rather than
        // the normal one.
        let mut grid = Grid::new(60, 20);
        app.draw(&mut grid);
        let text: String = (0..60).map(|column| grid.get(2, column).ch).collect();
        let at = text.find("Close Others").expect("on the row");
        assert_eq!(grid.get(2, at).tone, Tone::MenuDim);
    }

    #[test]
    fn the_strip_menu_pins_the_tab_and_then_offers_to_unpin_it() {
        let mut app = app("one\n");
        app.handle(Key::ShiftFunction(10));
        assert!(walk_menu_to(&mut app, "Pin Tab"), "no Pin Tab row");
        app.handle(Key::Enter);
        assert!(app.tab().pinned, "the row did not pin");
        assert!(app.message().unwrap_or_default().starts_with("Pinned "));
        // Opened again, the same row reads the other way and Close is dim.
        app.handle(Key::ShiftFunction(10));
        assert!(walk_menu_to(&mut app, "Unpin Tab"), "the row did not flip");
        let rows = drawn(&mut app, 60, 20);
        assert!(rows[1].contains("Close "), "{:?}", rows[1]);
    }

    #[test]
    fn the_strip_menu_steps_the_colour_and_says_which() {
        let mut app = app("one\n");
        app.handle(Key::ShiftFunction(10));
        assert!(walk_menu_to(&mut app, "Tab Colour: No Colour"), "no colour row");
        app.handle(Key::Enter);
        assert_eq!(app.tab().colour, TabColour::Yellow);
        assert_eq!(app.message(), Some("Tab colour: Yellow"));
        // The row names the colour it landed on, which is what the label is for.
        app.handle(Key::ShiftFunction(10));
        let rows = drawn(&mut app, 60, 20);
        assert!(
            rows.iter().any(|row| row.contains("Tab Colour: Yellow")),
            "{rows:?}"
        );
    }

    #[test]
    fn the_strip_menus_clone_row_is_the_last_one_that_refused_and_now_it_does_not() {
        // Every row of this menu answers now, which is what makes the menu the
        // terminal's rather than a list of the window's commands with a note
        // beside some of them. The general answer for a command a shell has not
        // got is still there, and its own test is the one that drives `Zoom In`.
        let mut app = app("one\n");
        app.handle(Key::ShiftFunction(10));
        assert!(
            walk_menu_to(&mut app, "Clone to Other View"),
            "no Clone row"
        );
        app.handle(Key::Enter);
        assert_eq!(app.message(), Some("cloned [No Name] to the other view"));
        assert!(!app.strip_menu.is_open(), "the menu stayed open");
        assert_eq!(app.other.as_ref().expect("no split").tabs.len(), 1);
    }

    #[test]
    fn copy_path_hands_the_path_to_the_terminal_and_says_which() {
        let path = temp("copy-path.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.run(Action::CopyPath);
        assert_eq!(
            app.message(),
            Some(format!("Copied {}", path.display()).as_str())
        );
        // The clipboard belongs to the terminal, so the text leaves through the
        // loop's writer: the app hands it over once and keeps nothing.
        assert_eq!(
            app.take_clipboard(),
            Some(path.display().to_string())
        );
        assert_eq!(app.take_clipboard(), None, "it was handed over twice");
        // A buffer with no file has no path to copy, and the window says so too.
        let mut unnamed = self::app("one\n");
        unnamed.run(Action::CopyPath);
        assert_eq!(unnamed.message(), Some("This tab has no file"));
        assert_eq!(unnamed.take_clipboard(), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_history_keeps_what_was_copied_and_a_row_of_it_pastes_back() {
        let mut app = app("one\ntwo\n");
        // Nothing copied yet: the row says so rather than opening an empty box.
        app.run(Action::ClipboardHistory);
        assert_eq!(app.message(), Some("Nothing has been copied yet"));
        assert!(!app.picker.is_open());
        // A copy of everything, then a copy of the first line: two entries, newest
        // first, and the same line copied twice would not be a third.
        app.run(Action::SelectAll);
        app.run(Action::Copy);
        assert_eq!(app.history.entries(), ["one\ntwo\n"]);
        app.editor().goto_line(0);
        app.run(Action::SelectLine);
        app.run(Action::Copy);
        assert_eq!(app.history.entries(), ["one", "one\ntwo\n"]);
        app.run(Action::Copy);
        assert_eq!(app.history.len(), 2, "a repeat is not an entry");
        // The caret goes to the end with nothing selected, so what a paste inserts
        // is the entry and nothing else.
        let end = app.tab().editor.doc.len_chars();
        app.editor().set_caret(end);
        // The row opens the box, its first row is the newest entry, and `Enter`
        // pastes it as one step -- the paste path, not a run of keystrokes.
        app.run(Action::ClipboardHistory);
        assert!(app.picker.is_open());
        app.handle(Key::Enter);
        assert!(!app.picker.is_open(), "the box stayed open after the pick");
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\none");
        // The same thing through the action the window's popup rows carry, and the
        // second row of the list is the copy before it.
        // Pasted text is text: one undo takes the whole entry back, which is what
        // separates this from typing the same characters by hand.
        app.run(Action::Undo);
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\n");
        // And the same pick through the action the window's popup rows carry: the
        // entry arrives at the caret rather than replacing the document.
        app.run(Action::PasteClipboard(1));
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\none\ntwo\n");
    }

    #[test]
    fn the_column_editor_asks_for_the_text_and_writes_it_at_the_caret_s_column() {
        let mut app = app("one\ntwo\n");
        // Two lines selected, with the caret at the end of the second: column three,
        // which is the end of both.
        app.editor().select_range(0..7);
        // The row opens a prompt rather than doing anything, and the prompt is the
        // window's question word for word.
        app.run(Action::ColumnEditor);
        assert!(app.prompt.is_open(), "the dialog did not open");
        let mut grid = Grid::new(40, 12);
        app.draw(&mut grid);
        // The question is drawn somewhere above the status line, so the whole frame
        // is read rather than the row it was assumed to be on.
        let mut rows: Vec<String> = Vec::new();
        for row in 0..grid.height() {
            rows.push((0..grid.width()).map(|column| grid.get(row, column).ch).collect());
        }
        assert!(
            rows.iter().any(|row| row.contains("Insert at column:")),
            "{rows:?}"
        );
        // Typing the text and pressing Enter is the whole answer, and it writes on
        // every line the selection covers, as one undo step.
        for ch in "!".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert!(!app.prompt.is_open(), "the dialog stayed open");
        assert_eq!(app.tab().editor.doc.text(), "one!\ntwo!\n");
        app.run(Action::Undo);
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\n");
    }

    #[test]
    fn the_number_row_asks_for_the_four_values_and_numbers_the_block() {
        let mut app = app("one\ntwo\nthree\n");
        // The whole document, with the caret at its end: column five, so the
        // numbers land after each line rather than in front of it.
        app.editor().select_range(0..13);
        app.run(Action::InsertNumber);
        assert!(app.prompt.is_open(), "the prompt did not open");
        // The field comes prefilled with the grammar, so the four values are
        // read off the screen rather than out of a manual.
        let mut grid = Grid::new(40, 12);
        app.draw(&mut grid);
        let rows: Vec<String> = (0..grid.height())
            .map(|row| (0..grid.width()).map(|column| grid.get(row, column).ch).collect())
            .collect();
        assert!(
            rows.iter().any(|row| row.contains("Insert numbers: 1 1 dec 0")),
            "{rows:?}"
        );
        // Erase the prefill and ask for hexadecimal, two digits, stepping by two.
        for _ in 0..9 {
            app.handle(Key::Backspace);
        }
        for ch in "1 2 hex 2".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert!(!app.prompt.is_open(), "the prompt stayed open");
        assert_eq!(app.tab().editor.doc.text(), "one01\ntwo03\nthree05\n");
        // One undo takes the whole column back.
        app.run(Action::Undo);
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\nthree\n");
    }

    #[test]
    fn a_number_line_that_does_not_parse_writes_nothing_and_says_why() {
        let mut app = app("one\ntwo\n");
        app.editor().select_range(0..8);
        app.run(Action::InsertNumber);
        for _ in 0..9 {
            app.handle(Key::Backspace);
        }
        for ch in "1 1 roman".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\n");
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("dec, hex, oct or bin"), "{said}");
    }

    #[test]
    fn a_placeholder_in_the_column_text_counts_and_the_repeat_holds_a_number_back() {
        let mut app = app("one\ntwo\nthree\n");
        app.editor().select_range(0..13);
        // The Column Editor's text field is a numbering with words around it:
        // `%d` takes the number and the rest is written as it stands.
        app.run(Action::ColumnEditor);
        for ch in " %d.".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert_eq!(app.tab().editor.doc.text(), "one 1.\ntwo 2.\nthree 3.\n");
        app.run(Action::Undo);
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\nthree\n");
        // The fifth value of the number line is the repeat, and it puts the same
        // number on two lines before counting on.
        app.editor().select_range(0..13);
        app.run(Action::InsertNumber);
        for _ in 0..9 {
            app.handle(Key::Backspace);
        }
        for ch in "1 1 dec 0 2".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert_eq!(app.tab().editor.doc.text(), "one1\ntwo1\nthree2\n");
    }

    #[test]
    fn the_four_path_rows_hand_over_a_name_or_a_path_and_skip_what_has_no_file() {
        let path = temp("copy-name.txt");
        std::fs::write(&path, "one\n").expect("write");
        // The fixture's name carries the process id, so the expected name is read
        // from the path rather than written down twice.
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .expect("a file name");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        // The name row copies the file's name, which is what makes it worth having
        // beside the path row: pasting a whole path where a name was wanted is the
        // mistake these four rows exist to avoid.
        app.run(Action::CopyFilename);
        assert_eq!(app.take_clipboard(), Some(name.clone()));
        assert_eq!(app.message(), Some(format!("Copied {name}").as_str()));
        app.run(Action::CopyDirPath);
        assert_eq!(
            app.take_clipboard(),
            Some(path.display().to_string()),
            "the path row copies the path"
        );
        assert_eq!(app.message(), Some(format!("Copied {}", path.display()).as_str()));
        // A second tab with no file is skipped rather than named after its tab:
        // the row promises a list of files, and a name that is not one would be
        // pasted somewhere and found wrong there.
        app.run(Action::New);
        app.run(Action::CopyAllFilenames);
        assert_eq!(app.take_clipboard(), Some(name.clone()));
        assert_eq!(app.message(), Some("Copied 1 file name(s)"));
        app.run(Action::CopyAllFilePaths);
        assert_eq!(
            app.take_clipboard(),
            Some(path.display().to_string()),
            "one line, and the unsaved tab is not one of them"
        );
        // Nothing saved is open at all: the rows say so instead of handing the
        // terminal an empty escape, which a paste would read as an empty clipboard.
        let mut unnamed = self::app("one\n");
        unnamed.run(Action::CopyFilename);
        assert_eq!(unnamed.message(), Some("This tab has no file"));
        assert_eq!(unnamed.take_clipboard(), None);
        unnamed.run(Action::CopyAllFilenames);
        assert_eq!(unnamed.message(), Some("No saved files are open"));
        assert_eq!(unnamed.take_clipboard(), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_copy_takes_the_selection_or_the_line_and_leaves_the_text_alone() {
        let mut app = app("one\ntwo\n");
        // Nothing selected: the caret's line with its break, which is what the
        // window copies and what Notepad++ has always copied.
        app.run(Action::Copy);
        assert_eq!(app.take_clipboard(), Some("one\n".to_string()));
        assert_eq!(app.message(), Some("Copied the line"));
        assert_eq!(app.tab().editor.doc.text(), "one\ntwo\n");
        // A selection is what a selection copy takes, and the count is the
        // sentence's way of saying that something left.
        app.run(Action::SelectAll);
        app.run(Action::Copy);
        assert_eq!(app.take_clipboard(), Some("one\ntwo\n".to_string()));
        assert_eq!(app.message(), Some("Copied 8 characters"));
        // An empty document has nothing to take, and says so rather than
        // handing the terminal an empty escape.
        let mut empty = self::app("");
        empty.run(Action::Copy);
        assert_eq!(empty.take_clipboard(), None);
        assert_eq!(empty.message(), Some("nothing to copy"));
    }

    #[test]
    fn a_cut_takes_the_selection_away_and_the_delete_row_removes_it() {
        let mut app = app("one\ntwo\n");
        app.run(Action::SelectAll);
        app.run(Action::Cut);
        assert_eq!(app.take_clipboard(), Some("one\ntwo\n".to_string()));
        assert_eq!(app.tab().editor.doc.text(), "");
        assert_eq!(app.message(), Some("Cut 8 characters"));
        // With nothing selected a cut copies the line and leaves it: the
        // window's delete has nothing to remove there either.
        let mut line = self::app("one\ntwo\n");
        line.run(Action::Cut);
        assert_eq!(line.take_clipboard(), Some("one\n".to_string()));
        assert_eq!(line.tab().editor.doc.text(), "one\ntwo\n");
        assert_eq!(line.message(), Some("Cut the line"));
        // The Edit menu's Delete row removes the selection and says nothing,
        // and the Delete key is still the character after the caret.
        let mut rows = self::app("one\ntwo\n");
        rows.run(Action::SelectAll);
        rows.run(Action::Delete);
        assert_eq!(rows.tab().editor.doc.text(), "");
        assert_eq!(rows.message(), None);
        let mut keys = self::app("one\n");
        keys.handle(Key::LineStart);
        keys.handle(Key::Delete);
        assert_eq!(keys.tab().editor.doc.text(), "ne\n");
    }

    #[test]
    fn a_binary_copy_hands_over_the_files_own_bytes_and_leaves_the_history_alone() {
        let mut app = app("café\ntwo\n");
        let cp = nn_core::encoding::Encoding::by_name("Windows-1252").expect("a code page");
        app.tab_mut().editor.doc.set_encoding(cp);
        // The line's own bytes, in the set the document says it is written in:
        // one byte for the accent, which is the whole point of the row.
        app.run(Action::CopyBinary);
        assert_eq!(
            app.take_clipboard_bytes(),
            Some(vec![0x63, 0x61, 0x66, 0xE9, 0x0A])
        );
        assert_eq!(app.message(), Some("Copied 5 bytes of Windows-1252"));
        // The text payload is untouched, so the loop writes one escape.
        assert_eq!(app.take_clipboard(), None);
        // The list is text a reader pastes back, and these bytes are not that:
        // a row that pasted the decoded text would give back a different copy.
        assert!(app.history.is_empty());
        // Nothing selected takes the caret's line, as the plain copy does, and
        // an empty buffer has nothing to hand over.
        let mut whole = self::app("héllo\n");
        whole.run(Action::SelectAll);
        whole.run(Action::CopyBinary);
        assert_eq!(whole.take_clipboard_bytes(), Some("héllo\n".into()));
        assert_eq!(whole.message(), Some("Copied 7 bytes of UTF-8"));
        let mut empty = self::app("");
        empty.run(Action::CopyBinary);
        assert_eq!(empty.take_clipboard_bytes(), None);
        assert_eq!(empty.message(), Some("nothing to copy"));
    }

    #[test]
    fn a_binary_cut_takes_the_selection_away_and_the_bytes_with_it() {
        let mut app = app("one\ntwo\n");
        app.run(Action::SelectAll);
        app.run(Action::CutBinary);
        assert_eq!(app.take_clipboard_bytes(), Some(b"one\ntwo\n".to_vec()));
        assert_eq!(app.tab().editor.doc.text(), "");
        assert_eq!(app.message(), Some("Cut 8 bytes of UTF-8"));
        // With nothing selected the line is copied and stays, as a plain cut
        // of a line does: there is nothing for the delete to remove.
        let mut line = self::app("one\ntwo\n");
        line.run(Action::CutBinary);
        assert_eq!(line.take_clipboard_bytes(), Some(b"one\n".to_vec()));
        assert_eq!(line.tab().editor.doc.text(), "one\ntwo\n");
        assert_eq!(line.message(), Some("Cut 4 bytes of UTF-8"));
        let mut empty = self::app("");
        empty.run(Action::CutBinary);
        assert_eq!(empty.take_clipboard_bytes(), None);
        assert_eq!(empty.message(), Some("nothing to cut"));
    }

    #[test]
    fn a_paste_inserts_the_block_as_one_step_to_undo() {
        let mut app = app("a\n");
        app.handle(Key::LineEnd);
        app.paste("one\ntwo\r\nthree");
        assert_eq!(app.tab().editor.doc.text(), "aone\ntwo\nthree\n");
        // One step: the whole block comes back out at once, which is what a
        // paste means and what pressing its bytes as keys would not give.
        app.run(Action::Undo);
        assert_eq!(app.tab().editor.doc.text(), "a\n");
        // An empty paste is nothing at all, not an undo step that does nothing.
        app.paste("");
        assert_eq!(app.tab().editor.doc.text(), "a\n");
    }

    #[test]
    fn an_extra_caret_is_drawn_on_its_line_and_typed_into() {
        let mut app = app("aaa\nbbb\n");
        app.run(Action::AddCaretBelow);
        assert_eq!(app.message(), Some("2 carets"));
        assert_eq!(app.tab().editor.caret_count(), 2);
        let mut grid = Grid::new(12, 4);
        app.draw(&mut grid);
        // Both carets take a cell, each on its own line: four cells of gutter
        // and then the first character.
        assert_eq!(grid.get(0, 4).tone, Tone::Caret);
        assert_eq!(grid.get(1, 4).tone, Tone::Caret);
        // One keystroke lands at every caret.
        app.handle(Key::Char('x'));
        assert_eq!(app.tab().editor.doc.text(), "xaaa\nxbbb\n");
        // A caret past the last character has a cell of its own, and two of them
        // can stand there together.
        let mut end = self::app("a\nb\n");
        end.editor().goto_position(0, 1);
        end.run(Action::AddCaretBelow);
        let mut grid = Grid::new(12, 4);
        end.draw(&mut grid);
        assert_eq!(grid.get(0, 5).tone, Tone::Caret);
        assert_eq!(grid.get(1, 5).tone, Tone::Caret);
    }

    #[test]
    fn a_caret_cannot_grow_past_the_last_line() {
        // No trailing newline: with one, the document has a second, empty line
        // and there is somewhere for the caret to go.
        let mut below = app("only");
        below.run(Action::AddCaretBelow);
        assert_eq!(below.message(), Some("no line below to put a caret on"));
        assert_eq!(below.tab().editor.caret_count(), 1);
        let mut above = self::app("one\ntwo\n");
        above.run(Action::AddCaretAbove);
        assert_eq!(above.message(), Some("no line above to put a caret on"));
        assert_eq!(above.tab().editor.caret_count(), 1);
    }

    #[test]
    fn the_outermost_caret_is_the_one_a_press_takes_back() {
        let mut app = app("aaa\nbbb\nccc\n");
        app.run(Action::AddCaretBelow);
        app.run(Action::AddCaretBelow);
        assert_eq!(app.message(), Some("3 carets"));
        // The bottom of the block goes first: it is the caret the last `Add Caret
        // Below` made, which is what makes the pair a toggle rather than two
        // commands that work on different carets.
        app.run(Action::RemoveCaretBelow);
        assert_eq!(app.tab().editor.caret_count(), 2);
        assert_eq!(app.message(), Some("2 carets"));
        // Then the top, and the sentence counts down to the singular.
        app.run(Action::RemoveCaretAbove);
        assert_eq!(app.tab().editor.caret_count(), 1);
        assert_eq!(app.message(), Some("1 caret"));
        // The last one stays: a document with no caret has nowhere to type, and
        // the bar says so rather than pretending the press did something.
        app.run(Action::RemoveCaretBelow);
        assert_eq!(app.tab().editor.caret_count(), 1);
        assert_eq!(app.message(), Some("Only one caret left"));
    }

    #[test]
    fn the_caret_chords_reach_the_set_through_the_keymap() {
        // Both halves arrive as a sequence whose modifier is a number, so the
        // menus are a reading aid rather than the only way in.
        let mut app = app("aaa\nbbb\n");
        app.handle(Key::CtrlAltDown);
        assert_eq!(app.message(), Some("2 carets"));
        assert_eq!(app.tab().editor.caret_count(), 2);
        app.handle(Key::CtrlAltShiftDown);
        assert_eq!(app.message(), Some("1 caret"));
        assert_eq!(app.tab().editor.caret_count(), 1);
        // Upwards is the same pair with the other arrow, and the top caret is
        // the one it takes away.
        app.handle(Key::CtrlAltUp);
        app.handle(Key::CtrlAltShiftUp);
        assert_eq!(app.tab().editor.caret_count(), 1);
    }

    #[test]
    fn the_motion_chords_move_the_caret_through_the_editor() {
        // `Ctrl+Up` and `Ctrl+Down` are the paragraph pair and `Ctrl+T` the
        // transposing line; all three arrive as a shape this shell already reads
        // -- a control byte, or a modifier number on the arrow.
        let mut prose = self::app("one\ntwo\nthree\n\nfour\n");
        prose.editor().goto_position(1, 1);
        prose.handle(Key::CtrlDown);
        assert_eq!(
            prose.tab().editor.caret_line(),
            2,
            "the end of the paragraph"
        );
        assert_eq!(prose.tab().editor.caret_column(), 5);
        prose.handle(Key::CtrlUp);
        assert_eq!(prose.tab().editor.caret_line(), 0, "the start of it");
        // A word part, on the `Ctrl+Alt` arrow the caret pair leaves one
        // modifier number down.
        let mut words = self::app("foo.bar\n");
        words.editor().goto_position(0, 7);
        words.handle(Key::CtrlAltLeft);
        assert_eq!(words.tab().editor.caret_column(), 4);
        words.handle(Key::CtrlAltLeft);
        assert_eq!(words.tab().editor.caret_column(), 3);
        // And `Ctrl+T`, which is a control byte like the rest.
        let mut lines = self::app("alpha\nbeta\n");
        lines.editor().goto_position(1, 2);
        lines.handle(Key::Ctrl('t'));
        assert_eq!(lines.tab().editor.doc.text(), "beta\nalpha\n");
        assert_eq!(lines.tab().editor.caret_line(), 1);
    }

    #[test]
    fn the_five_view_motions_say_why_a_cell_grid_does_not_have_them() {
        // The five rows scroll the view on its own, and this shell recomputes
        // the view from the caret every frame: the row is refused by name rather
        // than quietly undone on the next frame.
        for action in [
            Action::LineScrollUp,
            Action::LineScrollDown,
            Action::StutteredPageUp,
            Action::StutteredPageDown,
            Action::VerticalCentreCaret,
        ] {
            let mut view = self::app("one\ntwo\n");
            view.run(action);
            let said = view.message().unwrap_or_default().to_string();
            assert!(
                said.contains("follows the caret"),
                "{action:?}: {said}"
            );
        }
        // And the form feed is a character, which is not.
        let mut feed = self::app("one\n");
        feed.run(Action::FormFeed);
        assert_eq!(feed.tab().editor.doc.text(), "\u{c}one\n");
    }

    #[test]
    fn the_multi_edit_rows_take_every_occurrence_and_give_one_back() {
        let mut app = app("ab ab ab\n");
        app.editor().goto_position(0, 1);
        let mode = MatchMode {
            match_case: true,
            whole_word: true,
        };
        app.run(Action::MultiSelectAll(mode));
        assert_eq!(app.message(), Some("3 occurrences selected"));
        assert_eq!(app.tab().editor.caret_count(), 3);
        // Every occurrence is lit, not only the primary one.
        let mut grid = Grid::new(12, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, 4).tone, Tone::Selection);
        assert_eq!(grid.get(0, 7).tone, Tone::Selection);
        assert_eq!(grid.get(0, 10).tone, Tone::Selection);
        // One back at a time, and the last one cannot go: a document with no
        // caret has nowhere to type.
        app.run(Action::MultiSelectUndo);
        assert_eq!(app.tab().editor.caret_count(), 2);
        assert_eq!(app.message(), Some("Dropped the last caret"));
        app.run(Action::MultiSelectUndo);
        assert_eq!(app.tab().editor.caret_count(), 1);
        assert_eq!(app.message(), Some("Dropped the last caret"));
        // The last caret is the one that stays: a document with no caret has
        // nowhere to type, so the row says so instead of dropping it.
        app.run(Action::MultiSelectUndo);
        assert_eq!(app.tab().editor.caret_count(), 1);
        assert_eq!(app.message(), Some("Only one caret left"));
        // And one more at a time, up to the last occurrence.
        let mut next = self::app("ab ab\n");
        next.editor().goto_position(0, 1);
        next.run(Action::MultiSelectNext(mode));
        assert_eq!(next.tab().editor.caret_count(), 2);
        assert_eq!(next.message(), Some("Added the next occurrence"));
        next.run(Action::MultiSelectNext(mode));
        assert_eq!(next.message(), Some("No further occurrence"));
    }

    #[test]
    fn column_mode_makes_a_shift_arrow_select_a_rectangle() {
        let mut app = app("abc\nabc\nabc\n");
        app.run(Action::ColumnMode);
        assert_eq!(app.message(), Some("Column mode on"));
        // The first extending motion puts the corner down where the caret stood,
        // and the block grows from there.
        app.handle(Key::ExtendDown);
        app.handle(Key::ExtendDown);
        app.handle(Key::ExtendRight);
        assert_eq!(app.tab().block_anchor, Some((0, 0)));
        assert_eq!(app.tab().editor.caret_count(), 3);
        assert_eq!(app.tab().editor.selected_text(), "a\na\na");
        // A keystroke lands on every line of the block, which is what column
        // editing is.
        app.handle(Key::Char('X'));
        assert_eq!(app.tab().editor.doc.text(), "Xbc\nXbc\nXbc\n");
        // With wrapping on as well: a row of a wrapped line is not a line, so
        // the vertical motion is the block's rather than the row walk's.
        let mut wrapped = self::app("abc\nabc\n");
        wrapped.settings_mut().wrap = true;
        wrapped.apply_settings();
        wrapped.run(Action::ColumnMode);
        wrapped.handle(Key::ExtendDown);
        assert_eq!(wrapped.tab().editor.caret_count(), 2);
        assert_eq!(wrapped.tab().editor.selected_text(), "");
        wrapped.handle(Key::ExtendRight);
        assert_eq!(wrapped.tab().editor.selected_text(), "a\na");
    }

    #[test]
    fn turning_column_mode_off_drops_the_corner_and_shift_selects_a_run_again() {
        let mut app = app("abc\nabc\n");
        app.run(Action::ColumnMode);
        app.handle(Key::ExtendDown);
        assert!(app.tab().block_anchor.is_some());
        // A plain motion is a new intent: the corner goes.
        app.handle(Key::Left);
        assert_eq!(app.tab().block_anchor, None);
        app.run(Action::ColumnMode);
        assert_eq!(app.message(), Some("Column mode off"));
        // And with the mode off `Shift` and an arrow are a run again: the first
        // line and its break, four characters, rather than a column.
        let mut run = self::app("abc\nabc\n");
        run.handle(Key::ExtendDown);
        assert_eq!(run.tab().editor.selected_text(), "abc\n");
    }

    #[test]
    fn the_column_select_row_puts_the_corner_down_and_says_where_it_is() {
        let mut app = app("abc\ndef\n");
        // The row is the window's: it puts a corner down, and it is column mode
        // that makes a `Shift` press grow a rectangle from it.
        app.run(Action::ColumnMode);
        app.run(Action::BeginEndSelectColumn);
        assert_eq!(
            app.message(),
            Some("column select from here: move, then run it again")
        );
        assert_eq!(app.tab().block_anchor, Some((0, 0)));
        // The corner survives an extending motion, which is the one that draws
        // the rectangle: it is a plain motion that drops it, here as in the
        // window, so the row is the one that puts a corner down before the
        // `Shift` presses rather than after them.
        app.handle(Key::ExtendDown);
        app.handle(Key::ExtendRight);
        assert_eq!(app.tab().editor.selected_text(), "a\nd");
        app.run(Action::BeginEndSelectColumn);
        assert_eq!(app.message(), Some("column block 1:1 to 2:2"));
        assert_eq!(app.tab().block_anchor, Some((0, 0)));
    }

    #[test]
    fn the_paste_row_says_where_the_terminal_s_paste_key_is() {
        let mut app = app("one\n");
        app.run(Action::Paste);
        let said = app.message().expect("a sentence");
        assert!(said.contains("paste key"), "{said}");
        assert_eq!(app.tab().editor.doc.text(), "one\n", "the row edited");
    }

    #[test]
    fn opening_the_containing_folder_refuses_a_buffer_with_no_file() {
        // The refusal rather than the launch: what a terminal does with a folder
        // is the desktop's business, and a test that started a file manager
        // would be a test that opened a window on whoever ran it.
        let mut app = app("one\n");
        app.run(Action::OpenContainingFolder);
        assert_eq!(app.message(), Some("This tab has no folder"));
    }

    #[test]
    fn a_keystroke_belongs_to_the_open_menu_rather_than_to_the_document() {
        let mut app = app("one\n");
        app.handle(Key::ShiftFunction(10));
        app.handle(Key::Char('x'));
        assert_eq!(app.tab().editor.doc.text().as_str(), "one\n");
        // Esc puts everything back, and the strip's menu is the only thing that
        // was open: no dropdown, no prompt.
        app.handle(Key::Escape);
        assert!(!app.strip_menu.is_open());
    }

    #[test]
    fn a_pin_and_a_colour_survive_the_session_file() {
        let path = temp("strip-session.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.run(Action::PinTab);
        app.tab_mut().colour = TabColour::Purple;
        let session = app.session_now();
        assert_eq!(session.tabs.len(), 1);
        assert!(session.tabs[0].pinned, "the pin was written from the wrong place");
        assert_eq!(session.tabs[0].colour, TabColour::Purple);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_pinned_tab_refuses_to_close_on_its_own() {
        let path = temp("pinned-close.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.run(Action::PinTab);
        app.run(Action::CloseTab);
        assert_eq!(app.tabs.len(), 1, "a pinned tab closed anyway");
        assert_eq!(
            app.message(),
            Some("This tab is pinned \u{2014} unpin it to close it")
        );
        // Once unpinned it closes like any other.
        app.run(Action::PinTab);
        app.run(Action::CloseTab);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].editor.doc.path(), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_wrapped_line_folds_below_the_strip_and_not_into_the_bar() {
        let mut app = app("short\n");
        app.settings_mut().wrap = true;
        app.apply_settings();
        app.run(Action::New);
        // One long line in the second document: sixty-one cells over a text area
        // thirty-eight wide, so two rows of it.
        app.handle(Key::Char('x'));
        app.tabs[app.active].editor.insert(&"0123456789".repeat(6));
        let mut grid = Grid::new(40, 4);
        app.draw(&mut grid);
        let row = |r: usize| -> String { (0..40).map(|c| grid.get(r, c).ch).collect() };
        assert!(row(0).contains("[No Name]"), "the strip is there: {:?}", row(0));
        // The line's number is on its first row and its continuation has none, so
        // the second row of the line starts in the text rather than the gutter.
        assert!(row(1).starts_with("1 "), "{:?}", row(1));
        assert!(row(2).starts_with("  "), "{:?}", row(2));
        // The caret is on the second row of the line, one row below the strip, and
        // the bar keeps the last row whatever the text does.
        let caret = caret_cell(&grid).expect("the caret is on screen");
        assert_eq!(caret.0, 2, "the caret follows the folded row");
        assert!(row(3).contains("Ln 1"), "the bar: {:?}", row(3));
    }

    #[test]
    fn the_page_chords_walk_the_documents_and_wrap() {
        let mut app = app("one\ntwo\n");
        // One document is nowhere to go, and a chord that looks broken is worse
        // than a sentence.
        app.handle(Key::CtrlPageDown);
        assert_eq!(app.tabs.len(), 1);
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("only one document"), "{message}");
        app.run(Action::New);
        app.handle(Key::CtrlPageDown);
        assert_eq!(app.active, 0, "two tabs wrap from the second to the first");
        app.handle(Key::CtrlPageDown);
        assert_eq!(app.active, 1);
        app.handle(Key::CtrlPageUp);
        assert_eq!(app.active, 0);
        // The chords are the window's, so the arrow-and-page pair is also on the
        // View menu, and the menu answers them through the same command.
        app.run(Action::PrevTab);
        assert_eq!(app.active, 1);
    }

    #[test]
    fn the_strip_rows_walk_the_documents_by_name() {
        let mut app = app("one\ntwo\n");
        app.run(Action::New);
        app.run(Action::New);
        // The numbered rows, in from either end, and the two that name an end.
        app.run(Action::GotoTab(2));
        assert_eq!(app.active, 2);
        app.run(Action::FirstTab);
        assert_eq!(app.active, 0);
        app.run(Action::LastTab);
        assert_eq!(app.active, 2);
        // A row built against a strip that has since lost a tab lands nowhere,
        // rather than panicking or wrapping somewhere else.
        app.run(Action::GotoTab(9));
        assert_eq!(app.active, 2);
        // The sentence is the strip's own name for the tab, as a pick from the
        // document list says it.
        app.run(Action::GotoTab(1));
        assert_eq!(app.message(), Some("[No Name] (2/3)"));
    }

    #[test]
    fn moving_a_tab_moves_one_entry_and_keeps_it_in_front() {
        let one = temp("move-1.txt");
        let two = temp("move-2.txt");
        let three = temp("move-3.txt");
        for path in [&one, &two, &three] {
            std::fs::write(path, "x\n").expect("write");
        }
        let mut app = app("first\n");
        prompt(&mut app, Action::Open, &one.display().to_string());
        prompt(&mut app, Action::Open, &two.display().to_string());
        prompt(&mut app, Action::Open, &three.display().to_string());
        // Compared by path rather than by label: three files whose names share
        // the prefix this harness gives them would read alike in the strip.
        let order = |app: &App| -> Vec<Option<std::path::PathBuf>> {
            app.tabs
                .iter()
                .map(|tab| tab.editor.doc.path().map(|path| path.to_path_buf()))
                .collect()
        };
        // Three tabs after the one the app was built with: the nameless buffer
        // first, then the three files in the order they were opened.
        assert_eq!(
            order(&app),
            [None, Some(one.clone()), Some(two.clone()), Some(three.clone())]
        );
        app.run(Action::GotoTab(1));
        app.run(Action::MoveTabForward);
        assert_eq!(
            order(&app),
            [None, Some(two.clone()), Some(one.clone()), Some(three.clone())]
        );
        assert_eq!(app.active, 2, "the moved tab stays in front");
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.ends_with("to 3/4"), "{said}");
        assert!(said.contains("move-1.txt"), "{said}");
        app.run(Action::MoveTabStart);
        assert_eq!(
            order(&app),
            [Some(one.clone()), None, Some(two.clone()), Some(three.clone())]
        );
        assert_eq!(app.active, 0);
        app.run(Action::MoveTabEnd);
        assert_eq!(
            order(&app),
            [None, Some(two.clone()), Some(three.clone()), Some(one.clone())]
        );
        assert_eq!(app.active, 3);
        // The end of the strip is a place two of the four rows land on nothing,
        // and the bar says which end rather than staying quiet.
        app.run(Action::MoveTabForward);
        assert_eq!(app.message(), Some("the tab is already last"));
        app.run(Action::MoveTabBackward);
        assert_eq!(
            order(&app),
            [None, Some(two.clone()), Some(one.clone()), Some(three.clone())]
        );
        assert_eq!(app.active, 2);
        for path in [&one, &two, &three] {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn the_five_paints_are_the_five_rows_and_the_strip_shows_the_one_picked() {
        let mut app = app("one\n");
        // Two documents, because a strip of one is not drawn at all: it would be
        // a row of chrome that never says anything.
        app.run(Action::New);
        app.run(Action::FirstTab);
        app.run(Action::TabColourSet(Some(1)));
        assert_eq!(app.tab().colour, TabColour::Green);
        assert_eq!(app.message(), Some("Tab colour: Green"));
        // The strip paints the name in that colour, which is the reason the row
        // exists: the cell says what the tab is called and its colour says which
        // tab it is.
        let mut grid = Grid::new(40, 6);
        app.draw(&mut grid);
        let painted = (0..40)
            .filter(|&column| grid.get(0, column).ink == TabColour::Green.rgb())
            .count();
        assert!(painted > 0, "the painted tab is in the strip");
        // The last row removes the paint again, and the strip goes back to the
        // theme's colour for a tab.
        app.run(Action::TabColourSet(None));
        assert_eq!(app.tab().colour, TabColour::None);
        assert_eq!(app.message(), Some("Tab colour: No Colour"));
        let mut grid = Grid::new(40, 6);
        app.draw(&mut grid);
        let painted = (0..40)
            .filter(|&column| grid.get(0, column).ink == TabColour::Green.rgb())
            .count();
        assert_eq!(painted, 0, "nothing is painted after Remove Color");
    }

    #[test]
    fn a_column_block_sorts_its_own_fragments_from_the_edit_menu() {
        let mut app = app("b 3 x\na 1 y\nc 2 z\n");
        // A rectangle round the middle column, which is the shape the terminal's
        // column mode draws, and the menu's first sort row.
        app.editor().select_block((0, 2), (2, 3));
        app.run(Action::SortLines(Sort::LexAsc));
        assert_eq!(app.tab().editor.doc.text(), "b 1 x\na 2 y\nc 3 z\n");
        // One undo takes the whole column back, and a second sort of the same
        // rectangle is the same block rather than the caret's one line.
        app.run(Action::Undo);
        assert_eq!(app.tab().editor.doc.text(), "b 3 x\na 1 y\nc 2 z\n");
        app.editor().select_block((0, 2), (2, 3));
        app.run(Action::SortLines(Sort::LexDesc));
        assert_eq!(app.tab().editor.doc.text(), "b 3 x\na 2 y\nc 1 z\n");
    }

    #[test]
    fn sorting_the_strip_reorders_it_and_keeps_the_same_document_in_front() {
        let b = temp("sort-b.txt");
        let a = temp("sort-a.txt");
        for path in [&b, &a] {
            std::fs::write(path, "x\n").expect("write");
        }
        let mut app = app("first\n");
        prompt(&mut app, Action::Open, &b.display().to_string());
        prompt(&mut app, Action::Open, &a.display().to_string());
        // The file opened last is in front, and it is the one that has to stay in
        // front after the strip is sorted around it.
        assert_eq!(app.tab().editor.doc.path(), Some(a.as_path()));
        app.run(Action::SortWindows(WindowSort::NameAsc));
        let order: Vec<Option<std::path::PathBuf>> = app
            .tabs
            .iter()
            .map(|tab| tab.editor.doc.path().map(|path| path.to_path_buf()))
            .collect();
        assert_eq!(order, [None, Some(a.clone()), Some(b.clone())]);
        assert_eq!(app.active, 1, "the same document, at its new place");
        assert_eq!(app.tab().editor.doc.path(), Some(a.as_path()));
        assert_eq!(app.message(), Some("sorted by Name A to Z"));
        // And the other way, which puts the file the strip ends with in front.
        app.run(Action::SortWindows(WindowSort::ModifiedDesc));
        assert_eq!(app.tab().editor.doc.path(), Some(a.as_path()));
        for path in [&a, &b] {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn a_sorted_strip_keeps_its_pinned_tabs_in_front() {
        let z = temp("pin-z.txt");
        let a = temp("pin-a.txt");
        for path in [&z, &a] {
            std::fs::write(path, "x\n").expect("write");
        }
        let mut app = app("first\n");
        prompt(&mut app, Action::Open, &z.display().to_string());
        prompt(&mut app, Action::Open, &a.display().to_string());
        // Pin the file whose name sorts last, then sort by name: the pin is what
        // decides the front of the strip, and the key decides the rest.
        app.run(Action::GotoTab(2));
        app.run(Action::PinTab);
        assert_eq!(app.active, 0, "a pin moves the tab to the front");
        assert_eq!(app.tab().editor.doc.path(), Some(a.as_path()));
        app.run(Action::SortWindows(WindowSort::NameAsc));
        let order: Vec<Option<std::path::PathBuf>> = app
            .tabs
            .iter()
            .map(|tab| tab.editor.doc.path().map(|path| path.to_path_buf()))
            .collect();
        assert_eq!(order, [Some(a.clone()), None, Some(z.clone())]);
        assert_eq!(app.active, 0, "and it is still in front");
        for path in [&a, &z] {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn the_recent_window_row_walks_back_one_tab() {
        let mut app = app("one\n");
        app.run(Action::New);
        app.run(Action::New);
        app.run(Action::RecentWindow);
        assert_eq!(app.active, 1);
        app.run(Action::RecentWindow);
        assert_eq!(app.active, 0);
    }

    #[test]
    fn a_file_that_was_opened_goes_on_the_recent_list_and_the_file_menu() {
        let path = temp("recent-a.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = app("first\n");
        // Nothing has been opened yet, so the File menu is the short one.
        app.handle(Key::Function(9));
        app.handle(Key::Down);
        let rows = drawn(&mut app, 60, 30);
        assert!(!rows.iter().any(|row| row.contains("recent-a.txt")), "{rows:?}");
        app.handle(Key::Escape);
        prompt(&mut app, Action::Open, &path.display().to_string());
        assert_eq!(app.session.recent.first(), Some(&path));
        // The copy read at startup is untouched by an open: what gets written is
        // `session_now`, which is the tabs this shell has at exit.
        assert!(app.session.tabs.is_empty());
        // And the bar's File menu now carries the row, above `Reload from Disk`.
        app.handle(Key::Function(9));
        app.handle(Key::Down);
        let rows = drawn(&mut app, 60, 30);
        let at = rows
            .iter()
            .position(|row| row.contains("recent-a.txt"))
            .unwrap_or_else(|| panic!("no recent row: {rows:?}"));
        let reload = rows
            .iter()
            .position(|row| row.contains("Reload from Disk"))
            .expect("the menu is drawn");
        assert!(at < reload, "a recent row comes before Reload: {rows:?}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_recent_rows_open_their_file_and_clearing_empties_the_list() {
        let first = temp("recent-b.txt");
        let second = temp("recent-c.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = app("first\n");
        prompt(&mut app, Action::Open, &first.display().to_string());
        prompt(&mut app, Action::Open, &second.display().to_string());
        // Most recent first, which is the order the rows are in.
        assert_eq!(app.session.recent.first(), Some(&second));
        assert_eq!(app.session.recent.get(1), Some(&first));
        // The row opens the file and comes to front, rather than opening it twice.
        let tabs = app.tabs.len();
        app.run(Action::OpenRecent(1));
        assert_eq!(app.tabs.len(), tabs);
        assert_eq!(app.tab().editor.doc.path(), Some(first.as_path()));
        app.run(Action::ClearRecent);
        assert!(app.session.recent.is_empty());
        assert_eq!(app.message(), Some("the recent list is empty"));
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn the_two_reopen_rows_take_only_the_files_no_tab_holds() {
        let first = temp("reopen-a.txt");
        let second = temp("reopen-b.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = app("blank\n");
        prompt(&mut app, Action::Open, &first.display().to_string());
        prompt(&mut app, Action::Open, &second.display().to_string());
        // Both are open, so there is nothing to restore -- and the row says that
        // rather than switching to a tab that is already in front.
        let tabs = app.tabs.len();
        app.run(Action::RestoreRecent);
        assert_eq!(app.tabs.len(), tabs);
        assert_eq!(app.message(), Some("every recent file is open"));
        // Closed, the newest comes back by name.
        app.run(Action::CloseTab);
        app.run(Action::RestoreRecent);
        assert_eq!(app.tab().editor.doc.path(), Some(second.as_path()));
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.starts_with("opened "), "{said}");
        // And with both closed, the row that opens them all says how many, in
        // one line rather than one per file.
        app.run(Action::CloseTab);
        app.run(Action::CloseTab);
        app.run(Action::OpenAllRecent);
        assert_eq!(app.message(), Some("opened 2 recent files"));
        assert_eq!(app.tab().editor.doc.path(), Some(first.as_path()));
        // A second press has nothing left to open.
        app.run(Action::OpenAllRecent);
        assert_eq!(app.message(), Some("every recent file is open"));
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn the_language_a_tab_was_highlighted_with_survives_the_session() {
        let path = temp("language-session.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut shell = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        // A `.txt` opens as the built-in lexer; the reader picks Rust by hand,
        // which is the whole point of a Language menu.
        let rust = nn_core::lang_by_name("Rust").expect("a language");
        shell.run(Action::LanguageBuiltIn(rust));
        assert_eq!(shell.tab().language.name(&shell.langs), "Rust");
        let session = shell.session_now();
        assert_eq!(session.tabs[0].language.as_deref(), Some("Rust"));
        // The file is a `.txt`, so the extension would answer `C-like`: the name
        // in the session is what brings Rust back.
        let mut restored = self::app("");
        restored.session = session;
        restored.launch_tabs(None).expect("open");
        assert_eq!(restored.tab().language.name(&restored.langs), "Rust");
        // A name nothing answers to leaves the extension's answer in place
        // rather than a tab with no colours.
        let mut stale = self::app("");
        stale.session = Session {
            tabs: vec![SessionTab {
                path: path.clone(),
                line: 0,
                column: 0,
                pinned: false,
                colour: TabColour::None,
                language: Some("Klingon".to_string()),
                wrap: None,
                view: TabView::default(),
            }],
            active: 0,
            last_directory: None,
            ..Session::default()
        };
        stale.launch_tabs(None).expect("open");
        assert_eq!(stale.tab().language.name(&stale.langs), "C-like");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_launch_adds_a_blank_page_when_the_row_asks_for_one() {
        let path = temp("startup-blank.txt");
        std::fs::write(&path, "one\n").expect("write");
        let session = Session {
            tabs: vec![SessionTab {
                path: path.clone(),
                line: 0,
                column: 0,
                pinned: false,
                colour: TabColour::None,
                language: None,
                wrap: None,
                view: TabView::default(),
            }],
            active: 0,
            last_directory: None,
            ..Session::default()
        };
        // Off, which is the default: the session's tab and nothing else.
        let mut quiet = app("");
        quiet.session = session.clone();
        quiet.launch_tabs(None).expect("open");
        assert_eq!(quiet.tabs.len(), 1);
        // On: the blank page joins it and is the one in front, because nothing
        // was named on the command line and a reader who asked for a blank page
        // asked to type in it.
        let mut eager = app("");
        eager.session = session.clone();
        eager.settings.new_document_at_startup = true;
        eager.launch_tabs(None).expect("open");
        assert_eq!(eager.tabs.len(), 2);
        assert_eq!(eager.active, 1);
        assert_eq!(eager.tab().editor.doc.path(), None);
        // A file on the command line stays in front: the launch named it, and
        // the blank page is the addition, not the answer.
        let mut named = app("");
        named.session = session;
        named.settings.new_document_at_startup = true;
        named.launch_tabs(Some(&path)).expect("open");
        assert_eq!(named.tabs.len(), 2);
        assert_eq!(named.tab().editor.doc.path(), Some(path.as_path()));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_tabs_a_session_remembers_come_back_in_order_with_their_carets() {
        let first = temp("restore-a.txt");
        let second = temp("restore-b.txt");
        std::fs::write(&first, "one\ntwo\nthree\n").expect("write");
        std::fs::write(&second, "four\n").expect("write");
        let mut restored = app("");
        restored.session = Session {
            recent: Vec::new(),
            tabs: vec![
                SessionTab {
                    path: first.clone(),
                    line: 2,
                    column: 1,
                    pinned: true,
                    colour: TabColour::Yellow,
                    language: None,
                    wrap: None,
                    view: TabView::default(),
                },
                // A file that is gone is skipped, and the tabs after it still
                // open: a stale entry is a convenience lost, not an error.
                SessionTab {
                    path: temp("restore-gone.txt"),
                    line: 0,
                    column: 0,
                    pinned: false,
                    colour: TabColour::None,
                    language: None,
                    wrap: None,
                    view: TabView::default(),
                },
                SessionTab {
                    path: second.clone(),
                    line: 0,
                    column: 0,
                    pinned: false,
                    colour: TabColour::None,
                    language: None,
                    wrap: None,
                    view: TabView::default(),
                },
            ],
            active: 2,
            last_directory: None,
        };
        restored.launch_tabs(None).expect("open");
        assert_eq!(restored.tabs.len(), 2, "the missing file is skipped");
        assert_eq!(restored.tabs[0].editor.doc.path(), Some(first.as_path()));
        assert_eq!(restored.tabs[1].editor.doc.path(), Some(second.as_path()));
        // The caret is where the session left it: the third line, second
        // character.
        assert_eq!(restored.tabs[0].editor.caret_line(), 2);
        assert_eq!(restored.tabs[0].editor.caret_column(), 1);
        // The index counts the tabs that survived, not the ones that did not.
        assert_eq!(restored.active, 1);
        assert_eq!(restored.tab().editor.doc.path(), Some(second.as_path()));
        // A session that restores nothing leaves the blank page in place.
        let mut empty = self::app("");
        empty.session = Session {
            tabs: vec![SessionTab {
                path: temp("restore-gone-too.txt"),
                line: 0,
                column: 0,
                pinned: false,
                colour: TabColour::None,
                language: None,
                wrap: None,
                view: TabView::default(),
            }],
            active: 0,
            last_directory: None,
            ..Session::default()
        };
        empty.launch_tabs(None).expect("open");
        assert_eq!(empty.tabs.len(), 1);
        assert_eq!(empty.tab().editor.doc.path(), None);
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn a_file_on_the_command_line_reopens_the_session_beside_it() {
        let first = temp("launch-a.txt");
        let second = temp("launch-b.txt");
        let named = temp("launch-c.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        std::fs::write(&named, "three\n").expect("write");
        let mut shell = app("");
        shell.session = Session {
            recent: Vec::new(),
            tabs: vec![
                SessionTab {
                    path: first.clone(),
                    line: 0,
                    column: 0,
                    pinned: true,
                    colour: TabColour::None,
                    language: None,
                    wrap: None,
                    view: TabView::default(),
                },
                SessionTab {
                    path: second.clone(),
                    line: 0,
                    column: 0,
                    pinned: false,
                    colour: TabColour::None,
                    language: None,
                    wrap: None,
                    view: TabView::default(),
                },
            ],
            active: 1,
            last_directory: None,
        };
        shell.launch_tabs(Some(&named)).expect("open");
        // Three tabs: the session's two and the file that was asked for, which
        // is the one in front.
        assert_eq!(shell.tabs.len(), 3);
        assert_eq!(shell.tabs[0].editor.doc.path(), Some(first.as_path()));
        assert_eq!(shell.tabs[1].editor.doc.path(), Some(second.as_path()));
        assert_eq!(shell.tabs[2].editor.doc.path(), Some(named.as_path()));
        assert_eq!(shell.active, 2);
        // A name the session already holds is not opened a second time, and it
        // is still the tab in front.
        let mut again = app("");
        again.session = Session {
            recent: Vec::new(),
            tabs: vec![SessionTab {
                path: second.clone(),
                line: 0,
                column: 0,
                pinned: false,
                colour: TabColour::None,
                language: None,
                wrap: None,
                view: TabView::default(),
            }],
            active: 0,
            last_directory: None,
        };
        again.launch_tabs(Some(&second)).expect("open");
        assert_eq!(again.tabs.len(), 1, "one file is one tab");
        assert_eq!(again.active, 0);
        for path in [&first, &second, &named] {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn what_the_shell_writes_is_the_tabs_it_has_where_they_stand() {
        let first = temp("now-a.txt");
        let second = temp("now-b.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        app.tabs[1].editor.goto_position(0, 2);
        // A buffer with no file has nothing to reopen, so it is not written --
        // and the tab that was in front before it keeps the front.
        app.run(Action::New);
        let session = app.session_now();
        assert_eq!(session.tabs.len(), 2, "the unnamed buffer is skipped");
        assert_eq!(session.tabs[0].path, first);
        assert_eq!(session.tabs[1].path, second);
        assert_eq!(session.tabs[1].column, 2);
        assert_eq!(session.active, 1);
        // A pin and a colour are the tab's own now that the strip's menu can set
        // them, so they are written from the tab. The copy read at startup was
        // where they came from while nothing here could set either, and writing
        // that copy back over the tabs is exactly what would lose a pin.
        app.tabs[1].pinned = true;
        app.tabs[1].colour = TabColour::Purple;
        let session = app.session_now();
        assert!(!session.tabs[0].pinned);
        assert_eq!(session.tabs[0].colour, TabColour::None);
        assert!(session.tabs[1].pinned);
        assert_eq!(session.tabs[1].colour, TabColour::Purple);
        // The recent list is the copy read at startup, kept whole.
        assert_eq!(session.recent, app.session.recent);
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn the_shared_dispatcher_reaches_this_shell_own_operations() {
        // Two of the trait's names are `App`'s as well, which is a thing to pin:
        // whatever the impl writes, the shell's own operation has to be the one
        // that runs, and an open document that appears twice would say it was not.
        let mut app = app("fn main() {}\n");
        let before = app.tabs.len();
        nn_shared::host::Host::new_document(&mut app);
        assert_eq!(app.tabs.len(), before + 1);
        assert_eq!(app.active, before);
        // A document nobody typed into closes without asking.
        nn_shared::host::Host::close_document(&mut app);
        assert_eq!(app.tabs.len(), before);
    }

    #[test]
    fn opening_a_file_that_is_already_open_switches_to_it() {
        let first = temp("again-first.txt");
        let second = temp("again-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        assert_eq!(app.tabs.len(), 2);
        // The same file again: no third tab, and the one that has it comes
        // forward rather than a second buffer writing over the first.
        prompt(&mut app, Action::Open, &first.display().to_string());
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active, 0);
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.starts_with("already open:"), "{message}");
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn the_tab_label_length_shortens_what_the_strip_writes() {
        let first = temp("alpha-long-name.txt");
        let second = temp("bravo-long-name.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        // The temporary names carry the process id, so the test asks the label
        // function what each one should read rather than writing it out.
        let full = first
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        assert!(full.chars().count() > 10);
        // No limit is the default, and the strip writes the name whole.
        assert_eq!(app.strip_names()[0], format!(" {full} "));
        // Ten characters, dots counted inside them: seven of the name and three
        // dots, which is what the window's strip writes for the same limit.
        app.settings_mut().tab_label_length = 10;
        app.apply_settings();
        let cut = nn_shared::tabs::label(&full, 10);
        assert_eq!(cut.chars().count(), 10);
        assert_eq!(app.strip_names()[0], format!(" {cut} "));
        let rows = drawn(&mut app, 80, 4);
        assert!(rows[0].contains(&cut), "{:?}", rows);
        assert!(!rows[0].contains(&full), "{:?}", rows);
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn closing_the_last_document_quits_when_the_row_says_so() {
        // With the row off the bar keeps its blank page, which is what it did
        // before the row existed.
        let mut keeping = app("text\n");
        keeping.run(Action::CloseTab);
        assert!(!keeping.take_quit());
        assert_eq!(keeping.tab().editor.doc.text().as_str(), "");
        // With it on the loop is told to stop, and the document stays where it
        // is: nothing was thrown away, the program is on its way out.
        let mut quitting = app("text\n");
        quitting.settings_mut().tab_exit_on_last = true;
        quitting.apply_settings();
        quitting.run(Action::CloseTab);
        assert!(quitting.take_quit());
        assert_eq!(quitting.tab().editor.doc.text().as_str(), "text\n");
    }

    #[test]
    fn closing_a_dirty_document_asks_first_and_cancel_keeps_it() {
        let first = temp("close-first.txt");
        let second = temp("close-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        // A dirty buffer opens the question, and the tab is still there while it
        // is up: the question is not the answer.
        app.handle(Key::Char('!'));
        app.run(Action::CloseTab);
        assert_eq!(app.tabs.len(), 2);
        assert!(app.confirm.is_open());
        assert!(app.confirm.message().contains("close-second.txt"), "{:?}", app.confirm.message());
        // Escape is Cancel, and the document stays exactly as it was.
        app.handle(Key::Escape);
        assert!(!app.confirm.is_open());
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tab().editor.doc.text().as_str(), "!two\n");
        // "Don't Save" throws the edit away and closes, and the neighbour takes
        // its place.
        app.run(Action::CloseTab);
        app.handle(Key::Char('d'));
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tab().editor.doc.text().as_str(), "one\n");
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.starts_with("closed "), "{message}");
        // The last one leaves a blank page rather than an empty strip.
        app.run(Action::CloseTab);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tab().editor.doc.path(), None);
        assert_eq!(app.tab().editor.doc.text().as_str(), "");
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn save_on_the_question_writes_the_file_and_closes_it() {
        let path = temp("close-save.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.handle(Key::Char('!'));
        assert!(app.editor().doc.is_dirty());
        app.run(Action::CloseTab);
        // The first answer is Save, and `S` reaches it.
        app.handle(Key::Char('s'));
        assert!(app.editor().doc.path().is_none(), "the tab closed");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "!one\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn save_on_an_untitled_buffer_asks_for_a_path_and_closes_after_the_write() {
        let path = temp("close-untitled.txt");
        let mut app = app("plain\n");
        app.handle(Key::Char('!'));
        app.run(Action::CloseTab);
        app.handle(Key::Char('s'));
        // The question became the Save As prompt, and the buffer is still here:
        // there is nowhere to write it to yet.
        assert!(app.prompt.is_open(), "the path prompt");
        assert_eq!(app.editor().doc.text().as_str(), "!plain\n");
        for ch in path.display().to_string().chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        // Written, and only then closed.
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "!plain\n");
        assert!(app.editor().doc.path().is_none(), "the tab closed");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_cancelled_save_as_closes_nothing_and_forgets_the_close() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut app = app("plain\n");
        app.handle(Key::Char('!'));
        app.run(Action::CloseTab);
        app.handle(Key::Char('s'));
        // Escape on the path prompt is a cancelled Save As, which is a cancelled
        // close: the buffer stays and nothing is left armed.
        app.handle(Key::Escape);
        assert_eq!(app.editor().doc.text().as_str(), "!plain\n");
        assert!(!app.close_after_save);
        // A save from the menu afterwards writes the file and leaves it open.
        let path = temp("close-then-save.txt");
        prompt(&mut app, Action::SaveAs, &path.display().to_string());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "!plain\n");
        assert_eq!(app.editor().doc.path(), Some(path.as_path()));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_clean_document_closes_without_a_question() {
        let path = temp("close-clean.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = app("plain\n");
        prompt(&mut app, Action::Open, &path.display().to_string());
        app.run(Action::CloseTab);
        assert!(!app.confirm.is_open(), "a saved document asks nothing");
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tab().editor.doc.path(), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn close_all_asks_about_each_dirty_tab_and_writes_the_ones_answered_yes() {
        let first = temp("close-all-first.txt");
        let second = temp("close-all-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        // One edit each, so the command has two questions to ask.
        app.handle(Key::Char('!'));
        app.handle(Key::CtrlPageUp);
        app.handle(Key::Char('!'));
        app.run(Action::CloseAll);
        assert_eq!(app.tabs.len(), 2, "the question closed something");
        assert!(app.confirm.is_open(), "a dirty set was not asked about");
        let asked = app.confirm.message().to_string();
        assert!(asked.contains("close-all-first.txt"), "{asked}");
        // `Yes` is about the document the question names, and the next one is
        // asked about in the same breath.
        app.answer_confirm(0);
        assert!(app.confirm.is_open(), "the second document was not asked about");
        let asked = app.confirm.message().to_string();
        assert!(asked.contains("close-all-second.txt"), "{asked}");
        assert_eq!(app.tabs.len(), 2, "a question closed the strip");
        app.answer_confirm(0);
        // Both were written before anything closed, and one blank page is left
        // behind because an editor with no document has nowhere to type.
        assert_eq!(std::fs::read_to_string(&first).expect("read"), "!one\n");
        assert_eq!(std::fs::read_to_string(&second).expect("read"), "!two\n");
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tab().editor.doc.path(), None);
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn close_all_no_drops_the_edit_and_leaves_the_file_alone() {
        let path = temp("close-all-no.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        app.handle(Key::Char('!'));
        app.run(Action::CloseAll);
        assert!(app.confirm.is_open());
        app.answer_confirm(1);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "one\n",
            "`No` wrote the file"
        );
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tab().editor.doc.path(), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn close_all_cancel_closes_nothing_and_writes_nothing() {
        let first = temp("close-all-cancel-first.txt");
        let second = temp("close-all-cancel-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        app.handle(Key::Char('!'));
        app.handle(Key::CtrlPageUp);
        app.handle(Key::Char('!'));
        app.run(Action::CloseAll);
        // `Yes` on the first, then a change of heart: the answer stands as an
        // answer, but nothing is written until the last question has one.
        app.answer_confirm(0);
        assert!(app.confirm.is_open());
        app.answer_confirm(2);
        assert!(!app.confirm.is_open());
        assert_eq!(app.tabs.len(), 2, "`Cancel` closed a document");
        assert_eq!(
            std::fs::read_to_string(&first).expect("read"),
            "one\n",
            "a cancelled close wrote the file it had been answered about"
        );
        assert!(app.tabs[0].editor.doc.is_dirty(), "the edit was dropped");
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("Close All cancelled"), "{message}");
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn close_all_yes_to_all_writes_the_rest_without_asking() {
        let first = temp("close-all-rest-first.txt");
        let second = temp("close-all-rest-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        app.handle(Key::Char('!'));
        app.handle(Key::CtrlPageUp);
        app.handle(Key::Char('!'));
        app.run(Action::CloseAll);
        app.answer_confirm(nn_shared::closeall::YES_TO_ALL);
        assert!(!app.confirm.is_open(), "a question was left on screen");
        assert_eq!(std::fs::read_to_string(&first).expect("read"), "!one\n");
        assert_eq!(std::fs::read_to_string(&second).expect("read"), "!two\n");
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tab().editor.doc.path(), None);
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn close_all_asks_for_a_name_before_writing_an_untitled_buffer() {
        let path = temp("close-all-named.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = app("plain\n");
        app.handle(Key::Char('!'));
        prompt(&mut app, Action::Open, &path.display().to_string());
        app.handle(Key::Char('!'));
        app.run(Action::CloseAll);
        // The strip holds the untitled buffer first, so that is the first
        // question, and it has no name to put in the sentence.
        assert!(app.confirm.is_open());
        let asked = app.confirm.message().to_string();
        assert!(asked.contains("new file"), "{asked}");
        app.answer_confirm(0);
        // `Yes` on a buffer with nowhere to write stops the close and says why.
        assert_eq!(app.tabs.len(), 2, "an unnamed buffer was closed unwritten");
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("no name yet"), "{message}");
        assert_eq!(app.tabs[0].editor.doc.text().as_str(), "!plain\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn close_all_leaves_a_pinned_tab_alone_without_asking_about_it() {
        let first = temp("close-all-pinned-first.txt");
        let second = temp("close-all-pinned-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        // The pinned tab is dirty, and the close neither asks about it nor
        // touches it: the question is about what is being closed.
        app.handle(Key::Char('!'));
        app.run(Action::PinTab);
        prompt(&mut app, Action::Open, &second.display().to_string());
        app.handle(Key::Char('!'));
        app.run(Action::CloseAll);
        assert!(app.confirm.is_open());
        let asked = app.confirm.message().to_string();
        assert!(asked.contains("close-all-pinned-second.txt"), "{asked}");
        app.answer_confirm(1);
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].pinned, "the pinned tab was closed");
        assert_eq!(app.tabs[0].editor.doc.text().as_str(), "!one\n");
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn close_all_on_a_clean_set_asks_nothing_and_leaves_one_blank_page() {
        let first = temp("close-all-clean-first.txt");
        let second = temp("close-all-clean-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&first), Session::default(), true).expect("open"));
        prompt(&mut app, Action::Open, &second.display().to_string());
        app.run(Action::CloseAll);
        assert!(!app.confirm.is_open(), "a clean set was asked about");
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tab().editor.doc.path(), None);
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("closed 2 documents"), "{message}");
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    /// A launch whose switches apply to a document this run makes.
    fn launch(words: &[&str]) -> nn_shared::cli::Args {
        nn_shared::cli::parse(words.iter().copied()).expect("a command line")
    }

    #[test]
    fn a_ghost_type_launch_writes_its_text_a_frame_at_a_time() {
        let launch = launch(&["-qt=Ghost typing.", "-qSpeed2"]);
        let mut app = app("");
        app.apply_launch(&launch);
        // A tab of its own, with no path and nothing in it yet: the text arrives
        // on the frames that follow, which is the whole of the Easter egg.
        assert_eq!(app.tabs.len(), 2, "the text did not get a tab");
        assert_eq!(app.tab().editor.doc.path(), None);
        assert_eq!(app.tab().editor.doc.text(), "");
        assert!(app.ghost.is_some(), "nothing was set to type");
        // Thirteen characters at a hundred and sixty a second is five frames of a
        // sixtieth, and each frame types some of it rather than all of it.
        app.type_ghost(1.0 / 60.0);
        let after_one = app.tab().editor.doc.text();
        assert!(!after_one.is_empty(), "the first frame typed nothing");
        assert!(after_one.len() < 13, "{after_one:?} arrived in one frame");
        let mut frames = 1;
        while app.ghost.is_some() && frames < 100 {
            app.type_ghost(1.0 / 60.0);
            frames += 1;
        }
        assert_eq!(app.tab().editor.doc.text(), "Ghost typing.");
        assert!(app.ghost.is_none(), "the typist kept running past the end");
        assert!(app.tab().editor.doc.is_dirty(), "ghost typed text is unsaved");
        assert!((2..=10).contains(&frames), "{frames} frames for thirteen characters");
        // The caret ends after the text it wrote, which is where a typist's does.
        assert_eq!(app.tab().editor.caret(), 13);
    }

    #[test]
    fn the_speed_switch_decides_how_fast_the_text_arrives() {
        let mut slow = app("");
        slow.apply_launch(&launch(&["-qt=one", "-qSpeed1"]));
        let mut quick = app("");
        quick.apply_launch(&launch(&["-qt=one", "-qSpeed3"]));
        let slow_speed = slow.ghost.as_ref().map(nn_shared::ghost::Typist::speed);
        let quick_speed = quick.ghost.as_ref().map(nn_shared::ghost::Typist::speed);
        assert_eq!(slow_speed, Some(nn_shared::ghost::Speed::Slow));
        assert_eq!(quick_speed, Some(nn_shared::ghost::Speed::Fastest));
        // And the loop knows it has something to wake for.
        assert_eq!(quick.tick_ms(), GHOST_TICK_MS);
        assert_eq!(app("").tick_ms(), TICK_MS, "a quiet app still idles");
    }

    #[test]
    fn a_quote_nothing_carries_is_refused_before_anything_is_typed() {
        let mut app = app("");
        app.apply_launch(&launch(&["-qn=no such quote"]));
        assert_eq!(app.tabs.len(), 1, "an empty tab was left behind");
        assert!(app.ghost.is_none());
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("no such quote"), "{message}");
        assert!(message.contains("random"), "the refusal names the way out: {message}");
    }

    #[test]
    fn a_quote_is_typed_at_the_default_speed_and_carries_its_own_language() {
        let mut app = app("");
        app.apply_launch(&launch(&["-qn=caret", "-qSpeed3", "-LRust"]));
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(
            app.ghost.as_ref().map(nn_shared::ghost::Typist::speed),
            Some(nn_shared::ghost::Speed::Fast),
            "-qSpeed is ignored for -qn, which is the manual's own caveat"
        );
        // `-lLang` reaches the document the run made, which is the one the loop
        // over `opened` tabs would have missed.
        assert_ne!(
            app.tab().language,
            nn_shared::language::Language::Plain,
            "the language switch was dropped"
        );
    }

    #[test]
    fn the_about_box_types_a_selected_quote_instead_of_opening() {
        let quote = nn_shared::ghost::named("caret").expect("a quote called caret");
        let mut app = app("caret\n");
        app.run(Action::SelectAll);
        app.run(Action::About);
        assert!(!app.about.is_open(), "the box opened over a quote");
        assert_eq!(app.tabs.len(), 2, "the quote did not get a tab");
        assert_eq!(app.tab().editor.doc.path(), None);
        let mut frames = 0;
        while app.ghost.is_some() && frames < 400 {
            app.type_ghost(0.25);
            frames += 1;
        }
        assert_eq!(app.tab().editor.doc.text(), quote);
        // The document the name was typed into is untouched.
        assert_eq!(app.tabs[0].editor.doc.text(), "caret\n");
    }

    #[test]
    fn a_selection_that_names_nothing_still_opens_the_about_box() {
        // A bare caret names nothing either, for the reason the find bar's fill
        // leaves it alone: a word under a caret is not a selection.
        let mut bare = app("caret\n");
        let mut selected = app("not a quote\n");
        selected.run(Action::SelectAll);
        selected.run(Action::About);
        assert!(selected.about.is_open(), "the box should have opened");
        assert_eq!(selected.tabs.len(), 1);
        assert!(selected.ghost.is_none());
        bare.run(Action::About);
        assert!(bare.about.is_open());
        assert_eq!(bare.tabs.len(), 1);
    }

    #[test]
    fn the_marker_file_turns_the_about_box_s_easter_egg_off() {
        // `noEasterEggs.xml` is read once, when the shell is built, so a test
        // turns the field off rather than planting a file under the settings of
        // whoever runs the suite.
        let mut app = app("caret\n");
        app.eggs = false;
        app.run(Action::SelectAll);
        app.run(Action::About);
        assert!(app.about.is_open(), "the box should have opened with the eggs off");
        assert_eq!(app.tabs.len(), 1);
        assert!(app.ghost.is_none());
    }

    #[test]
    fn reload_reads_the_file_again_and_says_what_it_dropped() {
        // A buffer with no file has nothing to read again.
        let mut unnamed = app("text\n");
        unnamed.run(Action::Reload);
        let message = unnamed.message().unwrap_or_default().to_string();
        assert!(message.contains("nothing to reload"), "{message}");
        let path = temp("reload.txt");
        std::fs::write(&path, "one\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        std::fs::write(&path, "two\nthree\n").expect("rewrite");
        app.run(Action::Reload);
        assert_eq!(app.tab().editor.doc.text().as_str(), "two\nthree\n");
        assert!(!app.tab().editor.doc.is_dirty());
        assert!(app.message().unwrap_or_default().starts_with("reloaded"));
        // What was typed is dropped, with the bar saying so.
        app.handle(Key::Char('!'));
        app.run(Action::Reload);
        assert_eq!(app.tab().editor.doc.text().as_str(), "two\nthree\n");
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("were dropped"), "{message}");
        let _ = std::fs::remove_file(&path);
        // A file deleted since it was opened is an error, not a blank page.
        app.run(Action::Reload);
        let message = app.message().unwrap_or_default().to_string();
        assert!(message.contains("cannot reload"), "{message}");
        assert_eq!(app.tab().editor.doc.text().as_str(), "two\nthree\n");
    }

    #[test]
    fn a_buffer_with_no_file_refuses_to_save_and_says_why() {
        let mut app = app("text");
        app.handle(Key::Ctrl('s'));
        assert!(app.message().unwrap_or_default().contains("no file name"));
    }

    #[test]
    fn the_status_bar_counts_the_caret_from_one() {
        let mut app = app("one\ntwo\n");
        app.handle(Key::Down);
        app.handle(Key::Char('x'));
        let rows = drawn(&mut app, 60, 4);
        assert!(rows[3].contains("Ln 2, Col 2"), "{:?}", rows);
        assert!(rows[3].trim_start().starts_with("[No Name] [+]"), "{:?}", rows);
    }

    #[test]
    fn hiding_the_status_bar_gives_its_row_to_the_document() {
        // Status Bar > Hide, which the window has had since pass 260 and the
        // cell grid never read: the row the bar was on becomes a row of text,
        // which is the only thing "hide" can mean in a fixed grid.
        let mut app = app("one\ntwo\nthree\nfour\n");
        let shown = drawn(&mut app, 20, 4);
        assert!(shown[3].contains("Ln 1, Col 1"), "{:?}", shown);
        assert!(!shown[3].contains("four"), "{:?}", shown);
        app.settings_mut().hide_status_bar = true;
        app.apply_settings();
        let hidden = drawn(&mut app, 20, 4);
        assert!(!hidden[3].contains("Ln 1"), "{:?}", hidden);
        // The fourth line, under its number in the gutter: the row the bar was
        // on is text now.
        assert!(hidden[3].trim_end().ends_with("four"), "{:?}", hidden);
    }

    #[test]
    fn a_keystroke_costs_a_fraction_of_a_screen_and_of_a_millisecond() {
        // The number this shell lives or dies by. A terminal is paid for in
        // bytes, and a frame that repaints the screen to move a caret is what
        // makes a TUI feel slow over ssh. The bounds are loose enough to survive
        // a busy machine; the printed numbers are the ones to compare across
        // passes.
        let text: String = (0..500).map(|n| format!("let value_{n} = {n};\n")).collect();
        let mut app = app(&text);
        let mut frame = Frame::new(120, 40);
        app.draw(frame.grid());
        let paint = frame.render().len();

        let mut bytes = Vec::new();
        let mut nanos = Vec::new();
        for _ in 0..100 {
            app.handle(Key::Char('x'));
            let start = std::time::Instant::now();
            app.draw(frame.grid());
            let written = frame.render().len();
            nanos.push(start.elapsed().as_nanos() as u64);
            bytes.push(written);
        }
        bytes.sort_unstable();
        nanos.sort_unstable();
        let median = bytes[bytes.len() / 2];
        let micros = nanos[nanos.len() / 2] as f64 / 1000.0;
        println!("first paint {paint} bytes; a keystroke {median} bytes in {micros:.1} us");

        assert!(paint > 5_000, "the first paint was only {paint} bytes");
        assert!(
            median * 10 < paint,
            "a keystroke cost {median} bytes of a {paint}-byte screen"
        );
        assert!(median < 600, "a keystroke cost {median} bytes");
        assert!(micros < 5_000.0, "a keystroke took {micros} us");

        // The other shape the shell takes: eight rows of search results over the
        // document. The list repaints its own rows and nothing else, so the cost
        // of putting it up is a band of the screen rather than a screen.
        app.results.set_hits(
            (0..8)
                .map(|line| nn_core::Hit {
                    path: PathBuf::from("/tmp/notes.txt"),
                    line,
                    column: 0,
                    text: format!("the line the search found, number {line}"),
                    tab: None,
                })
                .collect(),
        );
        let start = std::time::Instant::now();
        app.draw(frame.grid());
        let list = frame.render().len();
        let list_micros = start.elapsed().as_nanos() as f64 / 1000.0;
        println!("opening the results list {list} bytes in {list_micros:.1} us");
        assert!(list < paint, "the list cost {list} bytes of a {paint}-byte screen");

        // And the function list's shape: one row per declaration, over a
        // document that declares five hundred of them. The scan runs once, on
        // the command -- no keystroke pays for it -- and the frame that puts the
        // rows up repaints the band they cover.
        let declarations: String = (0..500).map(|n| format!("fn value_{n}() {{}}\n")).collect();
        let mut listing = no_bar(App::with_document(Document::from_text(&declarations)));
        *listing.settings_mut() = Settings::default();
        listing.apply_settings();
        let mut listed = Frame::new(120, 40);
        listing.draw(listed.grid());
        let before = listed.render().len();
        let start = std::time::Instant::now();
        listing.run(Action::ToggleFunctionList);
        assert!(listing.symbols.is_open(), "the scan found nothing to list");
        listing.draw(listed.grid());
        let rows = listed.render().len();
        let rows_micros = start.elapsed().as_nanos() as f64 / 1000.0;
        println!("opening the function list {rows} bytes in {rows_micros:.1} us");
        assert!(rows < before, "the list cost {rows} bytes of a {before}-byte screen");

        // The third shape: a completion box beside the caret. Same discipline --
        // the box repaints the rows inside its own frame, so a chord that offers
        // ten candidates costs a band of the screen and not a screen.
        let words: String = (0..200).map(|n| format!("value_{n} ")).collect();
        let mut typing = no_bar(App::with_document(Document::from_text(&words)));
        *typing.settings_mut() = Settings::default();
        typing.apply_settings();
        typing.tabs[0].editor.goto_position(0, 6);
        typing.draw(frame.grid());
        frame.render();
        typing.handle(Key::Ctrl(' '));
        assert!(typing.complete.is_open(), "the box is what is being measured");
        let start = std::time::Instant::now();
        typing.draw(frame.grid());
        let box_bytes = frame.render().len();
        let box_micros = start.elapsed().as_nanos() as f64 / 1000.0;
        println!("opening the completion list {box_bytes} bytes in {box_micros:.1} us");
        assert!(
            box_bytes < paint,
            "the box cost {box_bytes} bytes of a {paint}-byte screen"
        );

        // And the parameter hint, which is three rows: one of signature between
        // two of border. Same band, same rule.
        typing.complete.close();
        typing.draw(frame.grid());
        frame.render();
        typing.hint.show(nn_shared::hint::Hint {
            signatures: vec!["save(path: &Path, force: bool)".to_string()],
            chosen: 0,
            argument: Some(0),
        });
        let start = std::time::Instant::now();
        typing.draw(frame.grid());
        let hint_bytes = frame.render().len();
        let hint_micros = start.elapsed().as_nanos() as f64 / 1000.0;
        println!("opening the parameter hint {hint_bytes} bytes in {hint_micros:.1} us");
        assert!(
            hint_bytes < paint,
            "the hint cost {hint_bytes} bytes of a {paint}-byte screen"
        );

        // With wrapping on a vertical move walks rows, and counting the rows a
        // line takes is a pass over that line. That is the same order as the
        // line the move used to walk, but it is a pass per line crossed, so the
        // number is measured rather than assumed to have stayed put.
        let long: String = (0..100).map(|_| "0123456789".repeat(30) + "\n").collect();
        let mut wrapped = no_bar(App::with_document(Document::from_text(&long)));
        *wrapped.settings_mut() = Settings {
            wrap: true,
            ..Settings::default()
        };
        wrapped.apply_settings();
        let mut frame = Frame::new(120, 40);
        wrapped.draw(frame.grid());
        let mut moves = Vec::new();
        for _ in 0..100 {
            let start = std::time::Instant::now();
            wrapped.handle(Key::Down);
            moves.push(start.elapsed().as_nanos() as u64);
        }
        moves.sort_unstable();
        let wrapped_micros = moves[moves.len() / 2] as f64 / 1000.0;
        println!("a Down across wrapped rows takes {wrapped_micros:.1} us");
        assert!(wrapped_micros < 1_000.0, "a wrapped Down took {wrapped_micros} us");
    }

    #[test]
    fn the_whitespace_marks_are_drawn_only_while_they_are_asked_for() {
        let mut app = app("a b\n\tc\n");
        let width = gutter_of(&app);
        let rows = drawn(&mut app, 40, 4);
        assert!(!rows.iter().any(|row| row.contains('\u{b7}')), "{rows:?}");
        assert!(!rows.iter().any(|row| row.contains('\u{2192}')), "{rows:?}");
        app.run(Action::ShowWhitespace);
        let rows = drawn(&mut app, 40, 4);
        // The space between the two letters is a mark now, and the tab is an
        // arrow in the first cell of its run rather than a bar across all four.
        assert!(rows[0].contains("a\u{b7}b"), "{rows:?}");
        assert_eq!(rows[1].chars().nth(width), Some('\u{2192}'), "{rows:?}");
        assert_eq!(rows[1].chars().nth(width + 1), Some(' '), "{rows:?}");
        assert_eq!(rows[1].chars().nth(width + 4), Some('c'), "{rows:?}");
        // The bar below the text says which way it went, which is what the window
        // says with a tick in the menu.
        assert_eq!(app.message(), Some("space and tab marks shown"));
        app.run(Action::ShowWhitespace);
        assert_eq!(app.message(), Some("space and tab marks hidden"));
        let rows = drawn(&mut app, 40, 4);
        assert!(!rows.iter().any(|row| row.contains('\u{b7}')), "{rows:?}");
    }

    #[test]
    fn a_mark_never_covers_the_caret() {
        let mut app = app("a b\n");
        let width = gutter_of(&app);
        app.run(Action::ShowWhitespace);
        // The caret opens on the `a`, so the space beside it is a mark.
        let rows = drawn(&mut app, 40, 3);
        assert!(rows[0].contains("a\u{b7}b"), "{rows:?}");
        // Moved onto the space, the cell keeps the byte it holds and the caret's
        // tone: a mode that hid the cursor would be a mode that lost it.
        app.handle(Key::Right);
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width).ch, 'a');
        assert_eq!(grid.get(0, width + 1).ch, ' ');
        assert_eq!(grid.get(0, width + 1).tone, Tone::Caret);
    }

    #[test]
    fn a_mark_under_a_selection_keeps_the_selection_colour() {
        let mut app = app("a b\n");
        let width = gutter_of(&app);
        app.run(Action::ShowWhitespace);
        app.run(Action::SelectAll);
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        // The character is the mark's, the colour is the selection's: the window
        // paints its dot over the highlight for the same reason.
        assert_eq!(grid.get(0, width + 1).ch, '\u{b7}');
        assert_eq!(grid.get(0, width + 1).tone, Tone::Selection);
    }

    #[test]
    fn the_end_of_a_line_carries_a_mark_one_cell_past_its_last_character() {
        let mut app = app("ab\ncd\n");
        let width = gutter_of(&app);
        let rows = drawn(&mut app, 40, 4);
        assert!(!rows.iter().any(|row| row.contains('\u{b6}')), "{rows:?}");
        app.run(Action::ShowEol);
        assert_eq!(app.message(), Some("end-of-line marks shown"));
        let rows = drawn(&mut app, 40, 4);
        assert_eq!(rows[0].chars().nth(width + 2), Some('\u{b6}'), "{rows:?}");
        assert_eq!(rows[1].chars().nth(width + 2), Some('\u{b6}'), "{rows:?}");
        // On the end of the first line the caret takes that cell, and the mark
        // gives way to it rather than the other way round.
        app.handle(Key::LineEnd);
        let rows = drawn(&mut app, 40, 4);
        assert!(!rows[0].contains('\u{b6}'), "{rows:?}");
        assert_eq!(rows[1].chars().nth(width + 2), Some('\u{b6}'), "{rows:?}");
    }

    #[test]
    fn an_indent_guide_stands_on_the_last_cell_of_each_level() {
        // One level per four spaces, which is the tab width the settings start at.
        let mut app = app("<a>\n    <b>\n        <c>\n    </b>\n</a>\n");
        let width = gutter_of(&app);
        let rows = drawn(&mut app, 40, 8);
        assert!(!rows.iter().any(|row| row.contains('\u{2502}')), "{rows:?}");
        app.run(Action::ShowIndentGuides);
        assert_eq!(app.message(), Some("indent guides shown"));
        let rows = drawn(&mut app, 40, 8);
        // The first line has no indentation of its own, so nothing stands on it.
        assert_eq!(rows[0].chars().nth(width), Some('<'), "{rows:?}");
        // `    <b>` gets one rule, on the last of its four spaces, so the `<` that
        // follows it is untouched.
        assert_eq!(rows[1].chars().nth(width + 3), Some('\u{2502}'), "{rows:?}");
        assert_eq!(rows[1].chars().nth(width + 4), Some('<'), "{rows:?}");
        // `        <c>` is two levels deep and gets one rule per level.
        assert_eq!(rows[2].chars().nth(width + 3), Some('\u{2502}'), "{rows:?}");
        assert_eq!(rows[2].chars().nth(width + 7), Some('\u{2502}'), "{rows:?}");
        assert_eq!(rows[2].chars().nth(width + 8), Some('<'), "{rows:?}");
        // With the whitespace marks on as well, the cells a guide did not take are
        // dots: one cell holds one character, and the guide's wins.
        app.run(Action::ShowWhitespace);
        let rows = drawn(&mut app, 40, 8);
        let row: Vec<char> = rows[1].chars().skip(width).take(5).collect();
        assert_eq!(row, ['\u{b7}', '\u{b7}', '\u{b7}', '\u{2502}', '<'], "{rows:?}");
    }

    #[test]
    fn a_character_with_no_glyph_is_a_blank_cell_and_never_a_byte() {
        // A bell and a delete: neither has a glyph, and writing either to the
        // terminal would move the cursor, change a colour or ring it.
        let mut app = app("a\u{1}b\u{7f}c\n");
        let width = gutter_of(&app);
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        for row in 0..3 {
            for column in 0..40 {
                assert!(
                    !grid.get(row, column).ch.is_control(),
                    "a control character reached the screen at {row},{column}"
                );
            }
        }
        // Blank, and silent: nothing says a character is there until it is asked.
        assert_eq!(grid.get(0, width + 1).ch, ' ');
        app.run(Action::ShowNonPrinting);
        assert_eq!(app.message(), Some("non-printing marks shown"));
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width + 1).ch, '\u{25a1}');
        assert_eq!(grid.get(0, width + 1).tone, Tone::Mark);
        assert_eq!(grid.get(0, width + 3).ch, '\u{25a1}');
    }

    #[test]
    fn a_separator_is_boxed_by_the_row_that_names_it() {
        // The line separator is not a control character, so the row above leaves
        // it alone and this one boxes it -- which is the difference the window
        // draws between the two settings.
        let mut app = app("a\u{2028}b\n");
        let width = gutter_of(&app);
        app.run(Action::ShowNonPrinting);
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width + 1).ch, '\u{2028}');
        app.run(Action::ShowControlChars);
        assert_eq!(app.message(), Some("control-character marks shown"));
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width + 1).ch, '\u{25a1}');
        assert_eq!(grid.get(0, width + 1).tone, Tone::Mark);
    }

    #[test]
    fn show_all_characters_turns_the_five_rows_on_and_off_together() {
        let mut app = app("a \u{1}\n");
        let rows = drawn(&mut app, 40, 3);
        assert!(!rows.iter().any(|row| row.contains('\u{b7}')), "{rows:?}");
        app.run(Action::ShowAllChars);
        assert_eq!(app.message(), Some("all character marks shown"));
        let rows = drawn(&mut app, 40, 3);
        // A space, the box for the bell, and the end of the line, all at once.
        assert!(rows[0].contains('\u{b7}'), "{rows:?}");
        assert!(rows[0].contains('\u{25a1}'), "{rows:?}");
        assert!(rows[0].contains('\u{b6}'), "{rows:?}");
        // The same command is what puts them away again, and it puts away all of
        // them: the menu has no way to leave one row on.
        app.run(Action::ShowAllChars);
        assert_eq!(app.message(), Some("all character marks hidden"));
        let rows = drawn(&mut app, 40, 3);
        assert!(!rows.iter().any(|row| row.contains('\u{b7}')), "{rows:?}");
        assert!(!rows.iter().any(|row| row.contains('\u{25a1}')), "{rows:?}");
        assert!(!rows.iter().any(|row| row.contains('\u{b6}')), "{rows:?}");
    }

    #[test]
    fn a_continuation_row_says_where_the_break_was() {
        let text = "a line long enough to wrap over several rows of this pane\n";
        let mut app = no_bar(App::with_document(Document::from_text(text)));
        *app.settings_mut() = Settings {
            wrap: true,
            hide_menu_bar: true,
            ..Settings::default()
        };
        app.apply_settings();
        let rows = drawn(&mut app, 20, 8);
        assert!(!rows.iter().any(|row| row.contains('\u{21a9}')), "{rows:?}");
        app.run(Action::ShowWrapSymbol);
        assert_eq!(app.message(), Some("wrap marks shown"));
        let rows = drawn(&mut app, 20, 8);
        // The first row of the line wears its number, and the rows that continue
        // it wear the chevron in the margin cell the fold leaves free.
        assert!(!rows[0].contains('\u{21a9}'), "{rows:?}");
        assert!(rows[1].contains('\u{21a9}'), "{rows:?}");
        assert!(rows[2].contains('\u{21a9}'), "{rows:?}");
        // In the margin, never over a character: the text starts one cell after.
        let width = gutter_of(&app);
        assert_eq!(rows[1].chars().nth(width - 1), Some('\u{21a9}'));
        assert_ne!(rows[1].chars().nth(width), Some(' '), "{rows:?}");
    }

    #[test]
    fn the_character_grid_inserts_at_the_caret_and_leaves_the_rest_of_the_keys() {
        let mut app = app("");
        app.run(Action::CharPanel);
        assert_eq!(
            app.message(),
            Some("character grid open: arrows move, Enter inserts")
        );
        // The cursor opens on the first cell, which is a control character: shown
        // in the table, and refused here, so a press of Enter says so rather than
        // putting a NUL into the document.
        app.handle(Key::Enter);
        assert_eq!(app.tab().editor.doc.text(), "");
        assert_eq!(app.message(), Some("that character cannot be inserted"));
        // `A` is four rows down and one column right of it. Enter inserts and the
        // table stays up, because picking one character is rarely the errand.
        for _ in 0..4 {
            app.handle(Key::Down);
        }
        app.handle(Key::Right);
        app.handle(Key::Enter);
        assert_eq!(app.tab().editor.doc.text(), "A");
        assert_eq!(app.message(), Some("inserted U+0041"));
        // A letter is not one of the table's six keys, so it reaches the document
        // behind it: that is the whole difference between a palette and a dialog.
        app.handle(Key::Char('z'));
        assert_eq!(app.tab().editor.doc.text(), "Az");
        // And Escape puts the table away and gives the arrows back to the caret.
        app.handle(Key::Escape);
        assert_eq!(app.message(), Some("character grid closed"));
        app.handle(Key::Left);
        assert_eq!(app.tab().editor.caret_column(), 1);
    }

    #[test]
    fn a_keyword_is_drawn_in_its_own_tone() {
        let mut app = app("fn main() {}\n");
        // The caret is on the `f` when the document opens, and the caret is
        // drawn over the character it stands on, so move it out of the way first.
        app.handle(Key::LineEnd);
        let mut grid = Grid::new(40, 3);
        app.draw(&mut grid);
        // `fn` starts after the gutter, which is four columns for two lines: the
        // number, the bookmark, the fold and the change history.
        assert_eq!(grid.get(0, 4).ch, 'f');
        assert_eq!(ink(grid.get(0, 4).tone), Tone::Keyword);
        assert_eq!(ink(grid.get(0, 5).tone), Tone::Keyword);
        // The space after the word, then the name of the function, then a
        // bracket: three tones in seven columns, which is what a line of code
        // costs to draw.
        assert_eq!(ink(grid.get(0, 6).tone), Tone::Text);
        assert_eq!(ink(grid.get(0, 7).tone), Tone::Function);
        assert_eq!(ink(grid.get(0, 11).tone), Tone::Operator);
    }
    #[test]
    fn the_change_history_column_marks_a_line_and_can_be_turned_off() {
        let mut app = app("one\ntwo\n");
        // Nothing has been changed, so the column is there and empty: the digits,
        // then the bookmark, the fold and the history cells.
        let width = gutter_of(&app);
        assert_eq!(width, 4, "the digits, two margins and the history column");
        let mut grid = Grid::new(20, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width - 1).ch, ' ');
        assert_eq!(grid.get(0, width).ch, 'o', "the text starts after the column");
        // Typing makes the line's text the buffer's rather than the file's.
        app.handle(Key::Char('x'));
        let mut grid = Grid::new(20, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width - 1).ch, '\u{2588}');
        assert_eq!(grid.get(0, width - 1).tone, Tone::ChangeModified);
        assert_eq!(grid.get(0, width).ch, 'x');
        // Undo takes the line back to the file's own text, and with nothing
        // saved there is nothing left to say about it.
        app.run(Action::Undo);
        let mut grid = Grid::new(20, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width - 1).ch, ' ');
        // Switched off, the column is not there at all and the text moves left:
        // the same document, one cell narrower of gutter.
        app.settings_mut().change_history = false;
        let mut grid = Grid::new(20, 3);
        app.draw(&mut grid);
        assert_eq!(gutter_of(&app), 3);
        assert_eq!(grid.get(0, 3).ch, 'o');
    }

    #[test]
    fn a_saved_line_reads_green_and_an_undo_of_it_reads_pale_blue() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let path = temp("change-history.txt");
        std::fs::write(&path, "one\ntwo\n").expect("write");
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        let width = gutter_of(&app);
        app.handle(Key::Char('x'));
        let mut grid = Grid::new(20, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width - 1).tone, Tone::ChangeModified);
        // The save writes the line, so the bar becomes the manual's green.
        app.run(Action::Save);
        let mut grid = Grid::new(20, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width - 1).tone, Tone::ChangeSaved);
        // Undoing it now takes the line back to the text the file was loaded
        // with, which is the pale blue the manual calls revert to origin.
        app.run(Action::Undo);
        let mut grid = Grid::new(20, 3);
        app.draw(&mut grid);
        assert_eq!(grid.get(0, width - 1).tone, Tone::ChangeRevertedOriginal);
        let _ = std::fs::remove_file(&path);
    }

    /// A snapshot directory for one test, with the buffers a run would write in
    /// it.
    ///
    /// Never the user's own: the restore takes its directory as a parameter,
    /// which is the seam that keeps this suite from reading, writing or clearing
    /// the buffers of whoever runs it.
    fn snapshot_dir(name: &str) -> std::path::PathBuf {
        let dir = temp(&format!("snapshot-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    /// One entry of a manifest, pointed at a file in [`snapshot_dir`].
    fn snapshot_entry(path: Option<&Path>, file: &str) -> nn_shared::snapshot::SnapshotEntry {
        nn_shared::snapshot::SnapshotEntry {
            path: path.map(Path::to_path_buf),
            line: 0,
            column: 0,
            file: file.to_string(),
        }
    }

    #[test]
    fn an_untitled_buffer_comes_back_with_its_text_its_caret_and_its_mark() {
        let dir = snapshot_dir("untitled");
        // Written by the call the run makes, so the bytes are the ones a restore
        // would find on disk.
        nn_shared::snapshot::Snapshot::write_buffer_in(&dir, "0.txt", "one\ntwo\nthree\n")
            .expect("write");
        let mut entry = snapshot_entry(None, "0.txt");
        entry.line = 2;
        entry.column = 3;
        let snapshot = nn_shared::snapshot::Snapshot {
            entries: vec![entry],
        };
        let mut app = app("");
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.restore_snapshot(&snapshot, &dir, false), 1);
        // The empty buffer a fresh start opens is not a document, so it goes.
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tab().editor.doc.text().as_str(), "one\ntwo\nthree\n");
        assert!(
            app.tab().editor.doc.is_dirty(),
            "a recovered buffer is unsaved work, and says so"
        );
        assert_eq!(caret(&app), (2, 3), "the caret came back with it");
        assert_eq!(
            app.message(),
            Some("Restored 1 unsaved buffer(s) from the last session")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_buffer_the_session_reopened_is_replaced_rather_than_opened_twice() {
        let dir = snapshot_dir("existing");
        let path = temp("snapshot-existing.txt");
        std::fs::write(&path, "saved\n").expect("write");
        nn_shared::snapshot::Snapshot::write_buffer_in(&dir, "0.txt", "unsaved edit\n")
            .expect("write");
        let snapshot = nn_shared::snapshot::Snapshot {
            entries: vec![snapshot_entry(Some(&path), "0.txt")],
        };
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        assert_eq!(app.restore_snapshot(&snapshot, &dir, true), 1);
        assert_eq!(app.tabs.len(), 1, "one tab, not two copies of one file");
        assert_eq!(app.tab().editor.doc.text().as_str(), "unsaved edit\n");
        assert!(app.tab().editor.doc.is_dirty());
        // A snapshot whose text already matches the file comes back clean: the
        // mark would otherwise be permanent and the snapshot would never empty.
        nn_shared::snapshot::Snapshot::write_buffer_in(&dir, "1.txt", "saved\n").expect("write");
        let same = nn_shared::snapshot::Snapshot {
            entries: vec![snapshot_entry(Some(&path), "1.txt")],
        };
        let mut app = no_bar(App::open_from(Some(&path), Session::default(), true).expect("open"));
        assert_eq!(app.restore_snapshot(&same, &dir, true), 1);
        assert!(!app.tab().editor.doc.is_dirty(), "the text matches the file");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_buffer_whose_file_is_gone_comes_back_untitled() {
        let dir = snapshot_dir("gone");
        let path = temp("snapshot-gone.txt");
        let _ = std::fs::remove_file(&path);
        nn_shared::snapshot::Snapshot::write_buffer_in(&dir, "0.txt", "the only copy\n")
            .expect("write");
        let snapshot = nn_shared::snapshot::Snapshot {
            entries: vec![snapshot_entry(Some(&path), "0.txt")],
        };
        let mut app = app("");
        assert_eq!(app.restore_snapshot(&snapshot, &dir, false), 1);
        assert_eq!(app.tab().editor.doc.text().as_str(), "the only copy\n");
        assert_eq!(app.tab().editor.doc.path(), None, "the path is lost");
        assert!(app.tab().editor.doc.is_dirty(), "the text is not");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restored_buffers_queue_behind_the_file_the_command_line_named() {
        let dir = snapshot_dir("named");
        let first = temp("snapshot-named-first.txt");
        let second = temp("snapshot-named-second.txt");
        std::fs::write(&first, "one\n").expect("write");
        std::fs::write(&second, "two\n").expect("write");
        nn_shared::snapshot::Snapshot::write_buffer_in(&dir, "0.txt", "draft\n").expect("write");
        let snapshot = nn_shared::snapshot::Snapshot {
            entries: vec![snapshot_entry(None, "0.txt")],
        };
        // A name on the command line is the file the user asked to see, so the
        // recovered buffer goes behind it rather than taking the front.
        let mut app = no_bar(App::with_document(Document::from_file(&first).expect("first")));
        app.tabs
            .push(Tab::new(Document::from_file(&second).expect("second"), &UdlSet::new()));
        app.active = 0;
        assert_eq!(app.restore_snapshot(&snapshot, &dir, true), 1);
        assert_eq!(app.tabs.len(), 3);
        assert_eq!(app.active, 0, "the named file keeps the front");
        // With no name, the recovered buffer is the one to show: it is the work
        // that would have been lost.
        let mut app = no_bar(App::with_document(Document::from_file(&first).expect("first")));
        app.tabs
            .push(Tab::new(Document::from_file(&second).expect("second"), &UdlSet::new()));
        app.active = 0;
        assert_eq!(app.restore_snapshot(&snapshot, &dir, false), 1);
        assert_eq!(app.tabs.len(), 3);
        assert_eq!(app.active, 2, "the recovered buffer is in front");
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_entry_whose_text_is_not_there_is_skipped() {
        let dir = snapshot_dir("missing");
        let snapshot = nn_shared::snapshot::Snapshot {
            entries: vec![snapshot_entry(None, "9.txt")],
        };
        let mut app = app("kept\n");
        assert_eq!(app.restore_snapshot(&snapshot, &dir, false), 0);
        // Nothing was restored, so the document in front is untouched and the
        // bar says nothing about a restore that did not happen.
        assert_eq!(app.tab().editor.doc.text().as_str(), "kept\n");
        assert_eq!(app.message(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_snapshot_timer_is_the_interval_and_only_while_something_is_dirty() {
        let mut clean = app("text\n");
        assert_eq!(clean.snapshot_in(), None, "nothing unsaved, nothing to write");
        clean.handle(Key::Char('x'));
        let wait = clean.snapshot_in().expect("a dirty buffer wants a snapshot");
        let interval = std::time::Duration::from_secs(u64::from(Settings::default().autosave_seconds));
        assert!(wait <= interval, "{wait:?}");
        assert!(wait > interval - std::time::Duration::from_secs(1), "{wait:?}");
        // A split hides half the documents from most commands, and an edit in the
        // pane behind is still work a crash would cost.
        let mut split = app("text\n");
        let mut behind = Tab::new(Document::new(), &UdlSet::new());
        behind.editor.doc.set_text("edited\n");
        split.other = Some(Pane::new(behind));
        assert!(split.snapshot_in().is_some(), "the other pane counts");
        // Off is off, whatever the buffers hold.
        let mut quiet = app("text\n");
        quiet.handle(Key::Char('x'));
        quiet.settings_mut().autosave_seconds = 0;
        assert_eq!(quiet.snapshot_in(), None);
    }

    /// Enter on the last visible row moves the view by one row, not by a screen.
    ///
    /// The wrapped reveal had two cases, and the near one -- a caret one line
    /// past the bottom -- was answered with the first line the last frame had no
    /// room for, which is a screenful down. Pressing Enter at the bottom then
    /// hid every line the reader had been looking at.
    #[test]
    fn enter_on_the_last_visible_row_scrolls_by_one_row_not_by_a_screen() {
        let text: String = (1..=60).map(|i| format!("line {i:02}\n")).collect();
        for wrap in [false, true] {
            let mut app = app(&text);
            app.settings_mut().wrap = wrap;
            // One frame first, so the view knows which lines fit: fourteen rows
            // are thirteen lines of text and the status row.
            drawn(&mut app, 40, 14);
            let top = app.tab().scroll_line;
            // The caret to the last line of those thirteen, which is the row
            // Enter is pressed on when the complaint happens.
            for _ in 0..12 {
                app.handle(Key::Down);
            }
            drawn(&mut app, 40, 14);
            assert_eq!(app.tab().scroll_line, top, "thirteen lines fit, wrap {wrap}");
            app.handle(Key::Enter);
            drawn(&mut app, 40, 14);
            assert_eq!(
                app.tab().scroll_line,
                top + 1,
                "the view moved by a screen, wrap {wrap}"
            );
        }
    }


    /// Enter in a document shorter than the pane does not move the view.
    ///
    /// A frame that ran out of lines instead of rows leaves empty rows below
    /// the document, and the line an Enter makes lands in them: there is
    /// nothing to scroll towards, so the top line stays where it is. Reading
    /// the end of the document as the end of the screen scrolled a three-line
    /// file up one row per Enter, and the first line left the screen while a
    /// dozen rows of it were still blank -- the GUI never does that, because
    /// its viewport asks about rows and not about lines.
    #[test]
    fn enter_in_a_document_shorter_than_the_pane_does_not_scroll_the_view() {
        for wrap in [false, true] {
            let mut app = app("one\ntwo\nthree\n");
            app.settings_mut().wrap = wrap;
            // Twelve rows of text and the status row.
            drawn(&mut app, 40, 13);
            // The caret onto the empty line the file ends with, which is where
            // a document that is still being written grows.
            for _ in 0..3 {
                app.handle(Key::Down);
            }
            assert_eq!(app.tab().editor.caret_line(), 3, "wrap {wrap}");
            for press in 1..=6 {
                app.handle(Key::Enter);
                let rows = drawn(&mut app, 40, 13);
                assert_eq!(app.tab().scroll_line, 0, "press {press}, wrap {wrap}");
                assert!(
                    rows[0].contains("one"),
                    "press {press}, wrap {wrap}: {:?}",
                    rows[0]
                );
            }
        }
    }

    /// The caret is drawn in the frame the edit makes, even below a long line.
    ///
    /// Nine short lines, then one that takes four rows of forty columns, then
    /// the empty line the file ends with -- which is the shape Enter leaves
    /// behind at the end of a wrapped line. The reveal moves the view by one
    /// line, which frees one row where the caret's line needs four, so the pane
    /// is drawn again until the caret lands: the reader must not be typing
    /// somewhere they cannot see.
    #[test]
    fn the_caret_is_drawn_in_the_frame_that_follows_a_long_wrapped_line() {
        let mut text: String = (1..=9).map(|i| format!("line {i:02}\n")).collect();
        text.push_str(&"y".repeat(150));
        text.push('\n');
        let mut app = app(&text);
        app.settings_mut().wrap = true;
        // Ten rows of text and the status row.
        drawn(&mut app, 40, 11);
        for _ in 0..10 {
            app.handle(Key::Down);
        }
        let mut grid = Grid::new(40, 11);
        app.draw(&mut grid);
        assert!(
            caret_cell(&grid).is_some(),
            "the caret is off the bottom of the screen"
        );
    }

    #[test]
    fn the_language_rows_lex_the_tab_as_the_window_does() {
        // A leading space keeps the caret off the word being read: the caret is
        // drawn in its own tone, and a keyword under it would answer with that.
        let mut app = app(" newtype Foo = Foo\n");
        let index = nn_core::lang_by_name("Haskell").expect("a built-in language");
        app.run(Action::LanguageBuiltIn(index));
        assert_eq!(tone_of(&mut app, "newtype"), Some(Tone::Keyword));
        assert_eq!(app.message(), Some("Language: Haskell"));
        // Plain Text is the row that takes the colours away again, and it says
        // the name the window says rather than the name of a lexer.
        app.run(Action::LanguagePlain);
        assert_ne!(tone_of(&mut app, "newtype"), Some(Tone::Keyword));
        assert_eq!(app.message(), Some("Language: Plain Text"));
    }

    /// The tones of the row holding `needle`, from the cell it starts on.
    ///
    /// The gutter is stepped over by starting at the needle rather than at the
    /// row, which is what keeps the indices in the tests below about the text.
    fn painted(app: &mut App, needle: &str, width: usize, height: usize) -> Vec<Tone> {
        let mut grid = Grid::new(width, height);
        app.draw(&mut grid);
        for row in 0..height {
            let line: String = (0..width).map(|col| grid.get(row, col).ch).collect();
            if let Some(at) = line.find(needle) {
                return (at..width).map(|col| grid.get(row, col).tone).collect();
            }
        }
        panic!("{needle} is not on screen");
    }

    #[test]
    fn the_other_occurrences_of_the_word_under_the_caret_are_tinted() {
        let mut app = app("total = total + total\n");
        // The band behind the caret's line would replace the same ink, so it is
        // out of the way here: what these two tests read is the smart tint.
        app.settings.current_line = CurrentLine::None;
        let tones = painted(&mut app, "total", 40, 8);
        // The cell the caret stands on keeps its own tone and the rest of the
        // word it stands on is tinted, like the two occurrences after it.
        assert_eq!(tones[0], Tone::Caret);
        assert_eq!(&tones[1..5], [Tone::LitText; 4], "the caret's word");
        assert_eq!(&tones[8..13], [Tone::LitText; 5], "the second");
        assert_eq!(&tones[16..21], [Tone::LitText; 5], "the third");
        // And the gaps are not: the tint marks the word, not the line. The `=`
        // keeps the tone its lexer gave it.
        assert_eq!(
            &tones[5..8],
            [Tone::Text, Tone::Operator, Tone::Text],
            "the gap after the first word"
        );
    }

    #[test]
    fn both_panes_light_the_word_their_own_caret_stands_in() {
        let mut app = app("alpha beta alpha\n");
        app.run(Action::SplitVertical);
        // The half beside the caret holds a document of its own, with a word of
        // its own in it: a split is two documents, not two windows on one.
        {
            let other = app.other.as_mut().expect("a split");
            other.tabs[other.active].editor.insert("delta epsilon delta");
        }
        // Drawing is what asks for both answers.
        let mut grid = Grid::new(80, 8);
        app.draw(&mut grid);
        // Each pane lights the word its own caret stands in, and neither list is
        // the other's: the focused half says `alpha`, the half beside it `delta`.
        assert_eq!(app.smart, vec![0..5, 11..16], "the focused half");
        assert_eq!(app.other_smart, vec![0..5, 14..19], "the half beside it");
    }

    #[test]
    fn the_smart_rows_say_which_words_the_frame_tints() {
        let mut app = app("total = TOTAL\n");
        app.settings.current_line = CurrentLine::None;
        let tones = painted(&mut app, "total", 20, 8);
        assert_eq!(
            &tones[0..5],
            [Tone::Caret, Tone::LitText, Tone::LitText, Tone::LitText, Tone::LitText]
        );
        // `TOTAL` is another word while case matters, and the same one when the
        // row says it is not.
        assert_eq!(&tones[8..13], [Tone::Text; 5], "case matters");
        app.settings.smart_case = false;
        let tones = painted(&mut app, "total", 20, 8);
        assert_eq!(&tones[8..13], [Tone::LitText; 5], "case folded");
        // The switch takes the whole thing away, without a keystroke: the frame
        // asks the rows, and the rows have changed.
        app.settings.smart_highlight = false;
        let tones = painted(&mut app, "total", 20, 8);
        assert_eq!(&tones[1..5], [Tone::Text; 4], "switched off");
    }

    #[test]
    fn the_performance_page_decides_what_a_large_file_still_does() {
        // A ceiling of zero rather than a megabyte of text: the same answer,
        // paid for in a line. The band behind the caret's line would replace the
        // ink these cells are read for, so it is out of the way.
        let mut app = app("alpha alpha\n");
        app.settings.current_line = CurrentLine::None;
        app.tab_mut().editor.set_large_limit(0);
        assert!(app.tab().editor.is_large(), "not over the ceiling");
        app.tab_mut().editor.set_caret(1);
        assert_eq!(app.tab().editor.caret(), 1, "the caret did not move");
        // Smart highlighting is a box like the other two, and it starts cleared:
        // the pass it would cost is one scan of the whole document per frame.
        // The cell the caret stands on keeps its own ink either way, so the
        // three after it are what the tint would have changed.
        let tones = painted(&mut app, "alpha", 20, 8);
        assert_eq!(&tones[2..5], [Tone::Text; 3], "the tint ran anyway");
        // Completion is the box that starts cleared, and the file says why.
        app.run(Action::CompleteWord);
        assert!(!app.complete.is_open(), "the list opened");
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.contains("off for large files"), "{said}");
        // The box ticked, the same file completes: the pause is what the reader
        // asked for.
        app.settings.large_allow_complete = true;
        app.run(Action::CompleteWord);
        assert!(app.complete.is_open(), "the list stayed shut");
        app.complete.close();
        // Ticked, the tint comes back with no keystroke, because the frame asks
        // the rows every time it is drawn rather than only when an edit lands.
        app.settings.large_allow_smart = true;
        let tones = painted(&mut app, "alpha", 20, 8);
        assert_eq!(&tones[2..5], [Tone::LitText; 3], "the box ticked");
        app.settings.large_allow_smart = false;
        let tones = painted(&mut app, "alpha", 20, 8);
        assert_eq!(&tones[2..5], [Tone::Text; 3], "the box cleared");
    }

    #[test]
    fn the_current_line_row_marks_the_caret_s_line_the_three_ways_it_names() {
        /// The row holding `needle`, from the left edge, so a test can read the
        /// gutter beside the text.
        fn row(app: &mut App, needle: &str) -> Vec<(char, Tone)> {
            let mut grid = Grid::new(20, 4);
            app.draw(&mut grid);
            for row in 0..4 {
                let line: String = (0..20).map(|col| grid.get(row, col).ch).collect();
                if line.contains(needle) {
                    return (0..20)
                        .map(|col| (grid.get(row, col).ch, grid.get(row, col).tone))
                        .collect();
                }
            }
            panic!("{needle} is not on screen");
        }

        let mut app = app("total = 1\nsecond\n");
        // Highlight, the default: the line's own cells take the band, which keeps
        // the ink and paints the theme's current-line colour behind it, and the
        // number in the margin is lit.
        let cells = row(&mut app, "total");
        assert_eq!(cells[0], ('1', Tone::GutterActive), "the number is lit");
        assert_eq!(cells[4], ('t', Tone::Caret), "{cells:?}");
        // The space after the word is the band and nothing else: the word itself
        // is lit by smart highlighting, which is a background of its own.
        assert_eq!(cells[9], (' ', Tone::BandText));
        // None: the line is drawn like every other line, and even the number goes
        // back to the gutter's own tone.
        app.settings.current_line = CurrentLine::None;
        let cells = row(&mut app, "total");
        assert_eq!(cells[0].1, Tone::Gutter);
        assert_eq!(cells[9], (' ', Tone::Text));
        // Frame: no band, because a cell grid has no pixel between two rows to
        // draw a rectangle in, and the lit number is what says which line it is.
        app.settings.current_line = CurrentLine::Frame;
        let cells = row(&mut app, "total");
        assert_eq!(cells[0].1, Tone::GutterActive);
        assert_eq!(cells[9], (' ', Tone::Text));
        // The line the caret is not on is banded in no mode, which is what makes
        // the mark mean anything.
        let second = row(&mut app, "second");
        assert_eq!(ink(second[4].1), Tone::Text);
    }

    #[test]
    fn a_definition_of_the_users_own_wins_its_extension_and_the_menu_offers_it() {
        let langs = UdlSet::parse(concat!(
            r#"<UserLang name="Logfile" ext="log">"#,
            r#"<KeywordLists><Keywords name="Keywords1">ERROR</Keywords></KeywordLists>"#,
            "</UserLang>",
        ));
        assert_eq!(langs.by_name("Logfile"), Some(0), "the definition parsed");
        // A document of a type the shell has no lexer for, with a word only the
        // definition knows about: what is being asked is whether opening a file
        // consults the definitions at all.
        let path = temp("claims.log");
        // The leading space is the two tones' doing: the cell under the caret has
        // one of its own, and smart highlighting tints the occurrence the caret
        // stands on.
        std::fs::write(&path, " ERROR\n").expect("the file");
        let mut app = app("plain\n");
        app.langs = langs;
        app.rebuild_menus();
        assert!(app.show_file(&path), "the file opened");
        assert_eq!(app.tabs[app.active].language, Language::Udl(0));
        assert_eq!(tone_of(&mut app, "RROR"), Some(Tone::Keyword));
        // The Language menu offers the definition beside the built-in ones, and
        // choosing that row is what `-udl` does from a command line.
        fn labels(items: &[nn_shared::menu::Item], out: &mut Vec<String>) {
            for item in items {
                out.push(item.label.clone());
                labels(&item.children, out);
            }
        }
        let language = app
            .menus
            .tree()
            .iter()
            .find(|menu| menu.title == "Language")
            .expect("a Language menu");
        let mut rows = Vec::new();
        labels(&language.items, &mut rows);
        assert!(rows.iter().any(|row| row == "Logfile"), "{rows:?}");
        // A tab highlighted by something else takes the definition back.
        let kept = app.langs.clone();
        app.tabs[app.active].set_language(&kept, Language::Plain);
        assert_eq!(tone_of(&mut app, "RROR"), Some(Tone::Text));
        app.run(Action::Language(0));
        assert_eq!(tone_of(&mut app, "RROR"), Some(Tone::Keyword));
        assert_eq!(app.message(), Some("Language: Logfile"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_define_row_opens_the_box_and_writes_a_language_it_created() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("define-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp")).expect("a folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let file = home.join("npp").join("userDefineLang.xml");
        let mut app = app("sentinel\n");
        app.run(Action::DefineLanguage);
        // The box, not a tab: the row is the form now, in this shell as in the
        // window, and nothing is written until it closes on an edit.
        assert!(app.udl.is_open());
        assert_eq!(app.tabs.len(), 1, "no tab was opened for it");
        type_in(&mut app, "Server log");
        app.handle(Key::Ctrl('n'));
        assert_eq!(app.message(), Some("Language `Server log` created"));
        app.handle(Key::Escape);
        assert!(!app.udl.is_open());
        let written = std::fs::read_to_string(&file).expect("the file");
        assert!(written.contains("Server log"), "{written}");
        assert_eq!(app.langs.by_name("Server log"), Some(0));
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.starts_with("User-defined languages written to "), "{said}");
        let _ = std::fs::remove_dir_all(&home);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn the_box_renames_a_language_and_the_menu_follows_at_once() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = temp("define-saved-home");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("npp")).expect("a folder");
        std::fs::write(
            home.join("npp").join("userDefineLang.xml"),
            concat!(
                "<NotepadPlus>\n",
                r#"<UserLang name="Logfile" ext="log">"#,
                r#"<KeywordLists><Keywords name="Keywords1">ERROR</Keywords></KeywordLists>"#,
                "</UserLang>\n",
                "</NotepadPlus>\n",
            ),
        )
        .expect("the language");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        // The tab list starts with no languages, as a shell opened before the file
        // was written would: what fills the set is the save below.
        let mut app = app("sentinel\n");
        assert_eq!(app.langs.by_name("Logfile"), None);
        app.run(Action::DefineLanguage);
        assert!(app.udl.is_open());
        assert_eq!(app.udl.name(), "Logfile");
        // Select the whole name and type over it: the field's caret starts at the
        // end, and `Backspace` four times is the four lines' worth of typing a
        // reader would do.
        for _ in 0..7 {
            app.handle(Key::Backspace);
        }
        type_in(&mut app, "Server");
        app.handle(Key::Ctrl('r'));
        app.handle(Key::Escape);
        assert_eq!(app.langs.by_name("Server"), Some(0));
        assert_eq!(app.langs.by_name("Logfile"), None);
        fn labels(items: &[nn_shared::menu::Item], out: &mut Vec<String>) {
            for item in items {
                out.push(item.label.clone());
                labels(&item.children, out);
            }
        }
        let mut rows = Vec::new();
        if let Some(menu) = app.menus.tree().iter().find(|menu| menu.title == "Language") {
            labels(&menu.items, &mut rows);
        }
        assert!(rows.iter().any(|row| row == "Server"), "{rows:?}");
        let kept = std::fs::read_to_string(home.join("npp").join("userDefineLang.xml"))
            .expect("the file");
        assert!(kept.contains("name=\"Server\""), "{kept}");
        assert!(!kept.contains("name=\"Logfile\""), "{kept}");
        let _ = std::fs::remove_dir_all(&home);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn the_two_session_rows_write_and_read_one_file() {
        // Holds the lock for the whole test: a save writes the words file into
        // whatever `XDG_CONFIG_HOME` says, and another test setting it is what
        // made the words test read a file a save had just emptied.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let first = temp("session-one.txt");
        let second = temp("session-two.txt");
        std::fs::write(&first, "one\n").expect("the first file");
        std::fs::write(&second, "two\n").expect("the second file");
        let mut writer = app("");
        assert!(writer.show_file(&first));
        assert!(writer.show_file(&second));
        let session = temp("session.txt");
        // The field opens on the file the editor restores, and a suite must not
        // write there: Escape asks nothing, and the write is the same function
        // the answer calls, one line below.
        writer.run(Action::SaveSession);
        let rows = drawn(&mut writer, 120, 30).join("\n");
        assert!(rows.contains("Save session as:"), "{rows}");
        writer.handle(Key::Escape);
        writer.save_session_to(&session.display().to_string());
        assert_eq!(
            writer.message(),
            Some(format!("Saved 2 tab(s) to {}", session.display()).as_str())
        );
        // The file is the shared session format, so reading it back gives the
        // two paths again -- in a fresh shell, which is what reopening means.
        let mut reader = app("");
        reader.run(Action::LoadSession);
        let rows = drawn(&mut reader, 120, 30).join("\n");
        assert!(rows.contains("Load session:"), "{rows}");
        reader.handle(Key::Escape);
        reader.load_session_from(&session.display().to_string());
        assert_eq!(
            reader.message(),
            Some(format!("Loaded 2 of 2 tab(s) from {}", session.display()).as_str())
        );
        // The fresh shell keeps the empty tab it starts on, as the window does,
        // and the two files are added after it.
        assert_eq!(reader.tabs.len(), 3);
        assert_eq!(reader.tabs[1].editor.doc.path(), Some(first.as_path()));
        assert_eq!(reader.tabs[2].editor.doc.path(), Some(second.as_path()));
        let _ = std::fs::remove_file(&session);
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn a_file_with_the_session_extension_opens_as_a_session() {
        let first = temp("session-ext-one.txt");
        std::fs::write(&first, "one\n").expect("the first file");
        let saved = Session {
            tabs: vec![SessionTab {
                path: first.clone(),
                line: 0,
                column: 0,
                pinned: false,
                colour: TabColour::None,
                language: None,
                wrap: None,
                view: TabView::default(),
            }],
            active: 0,
            last_directory: None,
            ..Session::default()
        };
        let session = temp("session-ext.nps");
        std::fs::write(&session, saved.render()).expect("the session file");
        // With the row empty the file is a document like any other, which is
        // what this build did before the row existed.
        let mut plain = app("");
        assert!(plain.show_file(&session));
        assert_eq!(plain.tab().editor.doc.path(), Some(session.as_path()));
        // With the row set, the same call opens the tabs the session lists and
        // never the session file itself. `show_file` is File > Open, a drop and
        // the command line at once, so this is every way in.
        let mut reader = app("");
        reader.settings.session_ext = "nps".to_string();
        assert!(reader.show_file(&session));
        assert_eq!(reader.tabs.len(), 2);
        assert_eq!(reader.tabs[1].editor.doc.path(), Some(first.as_path()));
        assert_eq!(
            reader.message(),
            Some(format!("Loaded 1 of 1 tab(s) from {}", session.display()).as_str())
        );
        assert!(reader
            .tabs
            .iter()
            .all(|tab| tab.editor.doc.path() != Some(session.as_path())));
        let _ = std::fs::remove_file(&session);
        let _ = std::fs::remove_file(&first);
    }

    #[test]
    fn the_session_extension_row_holds_what_is_typed() {
        // The row answers by writing the settings file, and that file is one
        // path in the environment: the lock keeps another test from writing it
        // at the same moment, and the folder is this test's own.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        own_config("session-ext");
        let mut app = app("one\n");
        app.prefs.open();
        let row = nn_shared::prefs::Row::ALL
            .iter()
            .position(|row| *row == nn_shared::prefs::Row::SessionExt)
            .expect("the row");
        app.prefs.set_selected(row);
        // Enter opens the field, empty because nothing is set yet.
        app.handle(Key::Enter);
        assert!(app.prompt.is_open(), "the row opened nothing");
        for ch in " .nps ".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        // Trimmed and without the dot, which is the one form the setting has.
        assert_eq!(app.settings.session_ext, "nps");
        assert_eq!(
            app.message().unwrap_or_default(),
            "session file extension: nps"
        );
        // The field opens on what stands, so a correction is an edit; a word
        // that is not one extension is refused with the reason and nothing is
        // written.
        app.prefs.set_selected(row);
        app.handle(Key::Enter);
        for _ in 0..3 {
            app.handle(Key::Backspace);
        }
        for ch in "nps old".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert_eq!(app.settings.session_ext, "nps");
        assert_eq!(
            app.message().unwrap_or_default(),
            nn_shared::prefs::NOT_AN_EXTENSION
        );
        // And an empty answer puts the unticked row back.
        app.prefs.set_selected(row);
        app.handle(Key::Enter);
        for _ in 0..3 {
            app.handle(Key::Backspace);
        }
        app.handle(Key::Enter);
        assert!(app.settings.session_ext.is_empty());
        assert_eq!(
            app.message().unwrap_or_default(),
            "session file extension: none"
        );
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn the_language_additions_row_gives_the_language_in_front_a_suffix_and_a_word() {
        // The row writes a file beside the settings, and that directory is one
        // in the environment: the lock keeps another test from moving it, and
        // the folder is this test's own.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("language-additions");
        let mut app = app("def hello():\n    return 1\n");
        // The document in front is Python, which is the language the row is
        // about: the line it writes names the language by the menu's name.
        let python = nn_core::lang_by_name("Python").expect("Python");
        app.set_language(Language::Spec(python));
        app.prefs.open();
        let row = nn_shared::prefs::Row::ALL
            .iter()
            .position(|row| *row == nn_shared::prefs::Row::LanguageAdditions)
            .expect("the row");
        app.prefs.set_selected(row);
        // Enter opens the field, empty because the language has been given
        // nothing yet: a suffix first, then `word` and the word.
        app.handle(Key::Enter);
        assert!(app.prompt.is_open(), "the row opened nothing");
        for ch in "mylang word zzyzx".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert_eq!(
            app.message().unwrap_or_default(),
            "Python: ext mylang word zzyzx"
        );
        // The file beside the settings holds the line, in the shape the
        // window's row writes and a reader can edit by hand.
        let path = home.join("npp").join(nn_shared::userlang::FILE);
        let text = std::fs::read_to_string(&path).expect("the file the row wrote");
        assert!(text.contains("[Python]"), "{text}");
        assert!(text.contains("ext = mylang"), "{text}");
        assert!(text.contains("word = zzyzx"), "{text}");
        // And it is in force: a `.mylang` file is Python from now on.
        assert_eq!(nn_core::lang::for_extension("mylang"), Some(python));
        // A second press opens on the line, so a correction is an edit of it.
        app.prefs.set_selected(row);
        app.handle(Key::Enter);
        assert_eq!(app.prompt.text(), "ext mylang word zzyzx");
        app.handle(Key::Escape);
        nn_core::lang::clear_user_langs();
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn a_file_with_the_workspace_extension_fills_the_panels() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let home = own_config("workspace-ext");
        let dir = workspace_folder("workspace-ext");
        // A workspace file in the shared project format: one project naming the
        // folder. The file the row is about is exactly this, which is why the
        // panel is what opens and not a tab.
        let mut projects = nn_core::project::Projects::new();
        let index = projects.add("Work").expect("a slot");
        projects.projects[index].add_root(dir.clone());
        let workspace = temp("workspace-ext.npp-ws");
        std::fs::write(&workspace, projects.render()).expect("the workspace file");
        let mut app = no_bar(
            App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"),
        );
        // With the row empty the file is a document like any other.
        assert!(app.show_file(&workspace));
        assert_eq!(app.tab().editor.doc.path(), Some(workspace.as_path()));
        // With the row set, the same call fills the slots and opens the first
        // panel, and the workspace file never becomes a tab.
        let mut reader = no_bar(
            App::open_from(Some(&dir.join("one.txt")), Session::default(), true).expect("open"),
        );
        reader.settings.workspace_ext = "npp-ws".to_string();
        assert!(reader.show_file(&workspace));
        assert_eq!(reader.projects.projects.len(), 1);
        assert_eq!(reader.projects.projects[0].name, "Work");
        assert_eq!(reader.projects.projects[0].roots, [dir.clone()]);
        assert_eq!(reader.project_slot, Some(0));
        assert!(reader.workspace.is_open(), "the panel did not show");
        assert_eq!(reader.tabs.len(), 1, "the workspace file became a tab");
        assert_eq!(
            reader.message().unwrap_or_default(),
            format!("Loaded 1 project(s) from {}", workspace.display())
        );
        // The slots are what the next run reads, the window's rule too.
        let file = home.join("npp").join("projects.conf");
        let text = std::fs::read_to_string(&file).expect("the project file");
        assert!(text.contains("project Work"), "{text}");
        // A file that names no project is refused rather than emptying the
        // slots the reader had.
        let empty = temp("workspace-ext-empty.npp-ws");
        std::fs::write(&empty, "# nothing\n").expect("the empty file");
        assert!(reader.show_file(&empty));
        assert_eq!(reader.projects.projects.len(), 1);
        assert!(
            reader
                .message()
                .unwrap_or_default()
                .contains("names no project"),
            "{:?}",
            reader.message()
        );
        let _ = std::fs::remove_file(&workspace);
        let _ = std::fs::remove_file(&empty);
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&dir);
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn the_workspace_extension_row_holds_what_is_typed() {
        // The row answers by writing the settings file, and that file is one
        // path in the environment: the lock keeps another test from writing it
        // at the same moment, and the folder is this test's own.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        own_config("workspace-ext");
        let mut app = app("one\n");
        app.prefs.open();
        let row = nn_shared::prefs::Row::ALL
            .iter()
            .position(|row| *row == nn_shared::prefs::Row::WorkspaceExt)
            .expect("the row");
        app.prefs.set_selected(row);
        app.handle(Key::Enter);
        assert!(app.prompt.is_open(), "the row opened nothing");
        for ch in "npp-ws".chars() {
            app.handle(Key::Char(ch));
        }
        app.handle(Key::Enter);
        assert_eq!(app.settings.workspace_ext, "npp-ws");
        // The two rows hold two settings, which is what keeps a session
        // extension from opening the project panel.
        assert!(app.settings.session_ext.is_empty());
        assert_eq!(
            app.message().unwrap_or_default(),
            "workspace file extension: npp-ws"
        );
        app.prefs.set_selected(row);
        app.handle(Key::Enter);
        for _ in 0..6 {
            app.handle(Key::Backspace);
        }
        app.handle(Key::Enter);
        assert!(app.settings.workspace_ext.is_empty());
        assert_eq!(
            app.message().unwrap_or_default(),
            "workspace file extension: none"
        );
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn the_digest_rows_say_the_digest_and_copy_it() {
        let mut app = app("abc");
        app.run(Action::HashGenerate(Hash::Md5));
        // Generate asks for the text first, and an empty answer is the document
        // in front -- which is what the row used to digest without asking.
        assert!(app.prompt.is_open());
        app.handle(Key::Enter);
        // The empty copy is the documented MD5 of `abc`.
        assert_eq!(
            app.clipboard.as_deref(),
            Some("900150983cd24fb0d6963f7d28e17f72")
        );
        assert_eq!(
            app.message(),
            Some("MD5: 900150983cd24fb0d6963f7d28e17f72")
        );
        // Typed text is digested as it stands, spaces and all, and it is not the
        // document's digest.
        prompt(&mut app, Action::HashGenerate(Hash::Md5), "abc ");
        assert_eq!(
            app.clipboard.as_deref(),
            Some(Hash::Md5.digest(b"abc ").as_str())
        );
        assert_ne!(app.clipboard.as_deref(), Some("900150983cd24fb0d6963f7d28e17f72"));
        // The selection row digests what is selected, and falls back to the
        // document when nothing is: `b` alone is a different digest.
        app.tab_mut().editor.select_range(1..2);
        app.run(Action::HashToClipboard(Hash::Md5));
        let selected = Hash::Md5.digest(b"b");
        assert_eq!(app.clipboard.as_deref(), Some(selected.as_str()));
        // The file row reads bytes rather than text, so a file of `abc` digests
        // the same as the document that held it.
        let path = temp("digest.txt");
        std::fs::write(&path, "abc").expect("the file");
        prompt(&mut app, Action::HashFromFile(Hash::Md5), &path.display().to_string());
        assert_eq!(
            app.clipboard.as_deref(),
            Some("900150983cd24fb0d6963f7d28e17f72")
        );
        assert_eq!(
            app.message(),
            Some(format!("MD5 of {}: 900150983cd24fb0d6963f7d28e17f72", path.display()).as_str())
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_selection_searches_step_from_the_selection_and_wrap() {
        let mut stepped = app("one two one two one\n");
        stepped.tab_mut().editor.select_range(0..3);
        // The next occurrence is selected outright, which is the volatile row.
        stepped.run(Action::VolatileFindNext);
        assert_eq!(stepped.tab().editor.selected_text(), "one");
        assert_eq!(stepped.tab().editor.selection_start(), 8);
        // Select and Find grows the selection instead: the anchor stays, so the
        // second press covers everything between the two hits.
        let mut grown = app("one two one two one\n");
        grown.tab_mut().editor.select_range(0..3);
        grown.run(Action::SelectAndFindNext);
        assert_eq!(grown.tab().editor.selection_start(), 0);
        assert_eq!(grown.tab().editor.selected_text(), "one two one");
        // With nothing selected and the caret on a space there is no word to
        // search for, and the row says so rather than doing nothing.
        let mut empty = app("");
        empty.run(Action::VolatileFindNext);
        assert_eq!(
            empty.message(),
            Some("Select something to search for")
        );
    }

    #[test]
    fn the_blank_line_rows_insert_above_and_below_the_caret() {
        let mut app = app("one\ntwo\n");
        app.run(Action::InsertBlankBelow);
        assert_eq!(app.tab().editor.doc.text(), "one\n\ntwo\n");
        // The caret is on the blank line the first press made, so a second press
        // above it adds another one there rather than moving.
        app.run(Action::InsertBlankAbove);
        assert_eq!(app.tab().editor.doc.text(), "one\n\n\ntwo\n");
    }

    #[test]
    fn the_split_row_asks_for_the_delimiter_and_splits_the_lines() {
        let mut split = app("a,b\nc,d\n");
        split.run(Action::SelectAll);
        split.run(Action::SplitLines);
        let rows = drawn(&mut split, 60, 10).join("\n");
        assert!(rows.contains("Split on:"), "{rows}");
        // The field starts on a comma, which is the delimiter this row exists
        // for, so Enter alone is the usual answer.
        split.handle(Key::Enter);
        assert_eq!(split.tab().editor.doc.text(), "a\nb\nc\nd\n");
        // A space is a delimiter like any other, and it is not trimmed away:
        // the comma the field started on is taken back first.
        let mut spaces = app("one two\n");
        spaces.run(Action::SelectAll);
        spaces.run(Action::SplitLines);
        spaces.handle(Key::Backspace);
        spaces.handle(Key::Char(' '));
        spaces.handle(Key::Enter);
        assert_eq!(spaces.tab().editor.doc.text(), "one\ntwo\n");
    }

    #[test]
    fn the_rename_row_asks_with_the_current_name_and_renames_the_file() {
        let old = temp("rename-old.txt");
        std::fs::write(&old, "one\n").expect("the file");
        let mut app = app("");
        assert!(app.show_file(&old));
        app.run(Action::Rename);
        let rows = drawn(&mut app, 100, 10).join("\n");
        assert!(rows.contains("Rename to:"), "{rows}");
        assert!(rows.contains("rename-old.txt"), "{rows}");
        app.handle(Key::Escape);
        app.rename_to("rename-new.txt");
        let new = old.with_file_name("rename-new.txt");
        assert_eq!(
            app.message(),
            Some(format!("Renamed to {}", new.display()).as_str())
        );
        assert!(!old.exists(), "the old name is gone");
        assert!(new.exists(), "the new name is there");
        assert_eq!(app.tab().editor.doc.path(), Some(new.as_path()));
        let _ = std::fs::remove_file(&new);
    }

    #[test]
    fn the_three_stamp_rows_insert_the_date_and_time() {
        let mut short = app("");
        short.run(Action::InsertDateTimeShort);
        // `HH:MM:SS`: the row is the short stamp, and the bar says what it put.
        assert_eq!(short.tab().editor.doc.text().len(), 8);
        assert!(short.message().unwrap_or("").starts_with("inserted "));
        let mut long = app("");
        long.run(Action::InsertDateTimeLong);
        // `HH:MM:SS  YYYY-MM-DD`, with the window's two spaces between them.
        assert_eq!(long.tab().editor.doc.text().len(), 20);
        // The custom row inserts the pattern the preference holds rather than
        // asking for one: the row in the preferences dialog is what edits it.
        let mut custom = app("");
        custom.settings_mut().datetime_format = "%Y".to_string();
        custom.run(Action::InsertDateTimeCustom);
        assert!(
            !custom.prompt.is_open(),
            "the menu row asked for a pattern it already has"
        );
        assert_eq!(custom.tab().editor.doc.text().len(), 4);
    }

    #[test]
    fn the_order_box_turns_both_fixed_stamps_round() {
        let mut forward_first = app("");
        forward_first.settings_mut().datetime_reverse = true;
        // The date first: ten characters, a space, the clock's eight.
        forward_first.run(Action::InsertDateTimeShort);
        assert_eq!(forward_first.tab().editor.doc.text().len(), 19);
        let reversed = forward_first.tab().editor.doc.text().to_string();
        assert_eq!(reversed.chars().nth(4), Some('-'), "{reversed:?}");
        assert_eq!(reversed.chars().nth(10), Some(' '), "{reversed:?}");
        // And the long one is the same two halves in the other order.
        let mut long = app("");
        long.settings_mut().datetime_reverse = true;
        long.run(Action::InsertDateTimeLong);
        let text = long.tab().editor.doc.text().to_string();
        assert_eq!(text.len(), 20, "{text:?}");
        assert_eq!(text.chars().nth(4), Some('-'), "{text:?}");
        // The two spaces sit between the date and the clock, at the same
        // columns the forward stamp puts them.
        assert_eq!(text.chars().nth(10), Some(' '), "{text:?}");
        assert_eq!(text.chars().nth(11), Some(' '), "{text:?}");
    }

    #[test]
    fn the_format_row_asks_for_the_pattern_and_writes_nothing_in_the_document() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        own_config("date-format-row");
        let mut shell = app("keep this\n");
        shell.prefs.open();
        let row = nn_shared::prefs::Row::ALL
            .iter()
            .position(|row| *row == nn_shared::prefs::Row::DateFormat)
            .expect("the row");
        shell.prefs.set_selected(row);
        // Enter opens the field rather than stepping the row.
        shell.handle(Key::Enter);
        assert!(shell.prompt.is_open(), "the row opened nothing");
        // Taken as it stands, the answer changes nothing and writes nothing:
        // the row edits a setting, and no text arrives in the document behind
        // the dialog.
        shell.handle(Key::Enter);
        assert_eq!(
            shell.settings.datetime_format,
            nn_shared::settings::DEFAULT_DATETIME_FORMAT
        );
        assert_eq!(shell.tab().editor.doc.text(), "keep this\n");
        // The field opens on the pattern in force, so three backspaces are a
        // trim rather than a retype: the answer is the seed without its tail.
        shell.prefs.set_selected(row);
        shell.handle(Key::Enter);
        for _ in 0..3 {
            shell.handle(Key::Backspace);
        }
        shell.handle(Key::Enter);
        assert_eq!(shell.settings.datetime_format, "%Y-%m-%d %H:%M");
        assert_eq!(
            shell.message().unwrap_or_default(),
            "date time format: %Y-%m-%d %H:%M"
        );
        // And an empty answer puts the default back rather than inserting
        // nothing, since a command that writes no text looks broken.
        shell.prefs.set_selected(row);
        shell.handle(Key::Enter);
        for _ in 0.."%Y-%m-%d %H:%M".chars().count() {
            shell.handle(Key::Backspace);
        }
        shell.handle(Key::Enter);
        assert_eq!(
            shell.settings.datetime_format,
            nn_shared::settings::DEFAULT_DATETIME_FORMAT
        );
        assert_eq!(shell.tab().editor.doc.text(), "keep this\n");
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }

    #[test]
    fn the_search_engine_row_asks_for_the_address_it_searches_with() {
        let mut app = app("one\n");
        let stored = app.settings.search_engine.clone();
        app.run(Action::ChangeSearchEngine);
        let rows = drawn(&mut app, 120, 10).join("\n");
        assert!(rows.contains("Search URL:"), "{rows}");
        // The field opens on the address already in force, so the answer is a
        // correction rather than a retype.
        assert!(rows.contains(&stored), "{rows}");
        // Escape rather than Enter: the answer saves the settings file, and a
        // suite must not write the file of whoever runs it.
        app.handle(Key::Escape);
    }

    #[test]
    fn the_redact_row_masks_the_selection_with_blocks() {
        let mut masked = app("password=hunter2\n");
        masked.tab_mut().editor.select_range(9..16);
        masked.run(Action::RedactSelection);
        // One block per character, so the field keeps the width it had and the
        // text cannot be read back out of the log.
        assert_eq!(
            masked.tab().editor.doc.text(),
            "password=\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\n"
        );
        // One block per character and not per byte: `é` is two bytes and an
        // emoji four, and either would leave a longer run behind than the text
        // it hides. Six characters, six blocks, and the newline not selected is
        // still there.
        let mut wide = app("café 🙂\n");
        wide.tab_mut().editor.select_range(0..6);
        wide.run(Action::RedactSelection);
        assert_eq!(
            wide.tab().editor.doc.text(),
            format!("{}\n", "\u{2588}".repeat(6))
        );
        let mut empty = app("one\n");
        empty.run(Action::RedactSelection);
        assert_eq!(empty.message(), Some("Select what to redact first"));
    }

    #[test]
    fn the_find_char_row_takes_a_code_in_either_base() {
        let mut found = app("a\u{a0}b.c\n");
        found.run(Action::FindCharInRange);
        let rows = drawn(&mut found, 60, 10).join("\n");
        assert!(rows.contains("Character code:"), "{rows}");
        for ch in "160".chars() {
            found.handle(Key::Char(ch));
        }
        found.handle(Key::Enter);
        // The non-breaking space is at index 1, and the selection is the one
        // character, so the reader can see what they found.
        assert_eq!(found.tab().editor.selection_start(), 1);
        assert_eq!(found.tab().editor.selected_text(), "\u{a0}");
        // The bar names the character the way Rust writes it, which is the only
        // way to say "non-breaking space" in one line.
        assert_eq!(
            found.message(),
            Some(format!("Found {:?} at 1", '\u{a0}').as_str())
        );
        // The same row in hex, which is how a code point is usually written.
        let mut hex = app("a\u{a0}b.c\n");
        hex.tab_mut().editor.select_range(0..0);
        hex.run(Action::FindCharInRange);
        for ch in "0x2e".chars() {
            hex.handle(Key::Char(ch));
        }
        hex.handle(Key::Enter);
        assert_eq!(hex.tab().editor.selected_text(), ".");
    }

    #[test]
    fn the_two_open_rows_take_the_selection_as_a_path() {
        let dir = std::env::temp_dir().join(format!("npp-tui-open-sel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let file = dir.join("one.txt");
        std::fs::write(&file, "one\n").expect("the file");
        // A folder opens as the workspace, which is the row's promise.
        let mut folder = app(&format!("{}\n", dir.display()));
        folder
            .tab_mut()
            .editor
            .select_range(0..dir.display().to_string().len());
        folder.run(Action::OpenSelectedFolder);
        assert!(folder.workspace.is_open());
        // A file opens as a tab beside the one it was named in.
        let mut file_app = app(&format!("{}\n", file.display()));
        let len = file.display().to_string().len();
        file_app.tab_mut().editor.select_range(0..len);
        file_app.run(Action::OpenSelectedFile);
        assert_eq!(file_app.tabs.len(), 2);
        assert_eq!(file_app.tabs[1].editor.doc.path(), Some(file.as_path()));
        // Nothing selected is a sentence rather than an empty path.
        let mut nothing = app("one\n");
        nothing.run(Action::OpenSelectedFile);
        assert_eq!(nothing.message(), Some("Select a path first"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_vertical_scroll_pair_keeps_the_two_panes_together() {
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home = std::env::temp_dir().join(format!("npp-tui-sync-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a folder");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let text: String = (0..40).map(|line| format!("line {line}\n")).collect();
        let mut app = app(&text);
        app.run(Action::SplitVertical);
        app.run(Action::SyncScrollV);
        assert_eq!(
            app.message(),
            Some("Vertical scrolling: synchronized")
        );
        app.tab_mut().scroll_line = 12;
        drawn(&mut app, 60, 12);
        let other = app.other.as_ref().expect("a second pane");
        assert_eq!(other.tab().scroll_line, 12, "the other pane followed");
        // Off again: the panes part company, and the sentence says so.
        app.run(Action::SyncScrollV);
        assert_eq!(app.message(), Some("Vertical scrolling: independent"));
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_horizontal_half_of_the_pair_says_why_it_has_nothing_to_move() {
        let mut app = app("one\n");
        // Drawn from the menu's own table: the row is one the terminal refuses,
        // so it is dim in the dropdown and says the reason when pressed.
        let reason = crate::refusal::why(Action::SyncScrollH).expect("a refusal");
        assert!(reason.contains("cuts a long line"), "{reason}");
        app.probe(Action::SyncScrollH);
        let rows = drawn(&mut app, 100, 10).join("\n");
        assert!(rows.contains("cuts a long line"), "{rows}");
    }

    #[test]
    fn the_peeker_row_opens_the_same_list_as_the_document_list() {
        let mut app = app("first\n");
        app.run(Action::New);
        app.run(Action::DocumentPeeker);
        assert!(app.docs.is_open(), "the chooser is the list this shell has");
        let rows = drawn(&mut app, 60, 20).join("\n");
        assert!(rows.contains("Document List"), "{rows}");
    }

    #[test]
    fn the_change_rows_walk_the_edits_and_say_where_they_stop() {
        let mut app = app("one\n");
        app.editor().insert("x");
        app.refresh_all();
        app.run(Action::ChangeNext);
        assert_eq!(app.tab().editor.doc.text(), "one\n");
        // The oldest change is where the walk stops, and the bar says so rather
        // than the row doing nothing.
        app.run(Action::ChangeNext);
        assert_eq!(app.message(), Some("Already at the oldest change"));
        app.run(Action::ChangePrev);
        assert_eq!(app.tab().editor.doc.text(), "xone\n");
        app.run(Action::ChangePrev);
        assert_eq!(app.message(), Some("Already at the newest change"));
        // Clearing the history is a command of its own, and afterwards there is
        // nothing for the walk to find.
        app.run(Action::ClearChangeHistory);
        assert_eq!(app.message(), Some("Change history cleared"));
        app.run(Action::ChangeNext);
        assert_eq!(app.message(), Some("Already at the oldest change"));
    }

    #[test]
    fn the_context_menu_row_says_a_terminal_has_no_right_click_menu() {
        let mut app = app("one\n");
        let reason = crate::refusal::why(Action::EditContextMenu).expect("a refusal");
        assert!(reason.contains("right-click"), "{reason}");
        app.probe(Action::EditContextMenu);
        let rows = drawn(&mut app, 100, 10).join("\n");
        assert!(rows.contains("right-click menu"), "{rows}");
    }

    #[test]
    fn the_dock_rows_say_a_terminal_has_no_edges_to_move_a_panel_between() {
        let mut app = app("one\n");
        let reason = crate::refusal::why(Action::DockCycle(Panel::Results)).expect("a refusal");
        assert!(reason.contains("rows, not edges"), "{reason}");
        // Pressed from the menu, the row says the sentence on the bar rather
        // than moving anything: the terminal's panels are a frame, not a dock.
        app.probe(Action::DockCycle(Panel::Results));
        let rows = drawn(&mut app, 100, 10).join("\n");
        assert!(rows.contains("rows, not edges"), "{rows}");
        // Every one of the five rows answers the same way, which is what makes
        // the submenu honest rather than five rows that do nothing.
        for panel in Panel::ALL {
            assert!(crate::refusal::why(Action::DockCycle(panel)).is_some());
        }
    }

    #[test]
    fn the_browser_rows_refuse_a_buffer_that_has_no_address() {
        let mut app = app("one\n");
        app.run(Action::ViewInBrowser(
            nn_shared::action::BrowserKind::Firefox,
        ));
        // Nothing was spawned: a buffer with no file has no `file:` address, and
        // the sentence is the window's.
        assert_eq!(
            app.message(),
            Some("Save the file before viewing it in a browser")
        );
    }

    #[test]
    fn the_two_report_rows_put_what_they_say_on_the_clipboard() {
        let mut app = app("one\n");
        app.run(Action::DebugInfo);
        let copied = app.clipboard.clone().expect("the report");
        assert!(copied.starts_with("Neko++ debug info\n"), "{copied}");
        assert!(copied.contains("version: "), "{copied}");
        assert!(copied.contains("terminal: "), "{copied}");
        assert_eq!(app.message(), Some("Debug info copied to the clipboard"));
        // The other row is the arguments this shell was started with, one per
        // line, counted in the bar the way the window counts them.
        app.run(Action::CommandLineArgs);
        let copied = app.clipboard.clone().expect("the arguments");
        assert!(copied.starts_with("npp-tui: "), "{copied}");
        let counted = copied.lines().count() - 1;
        assert_eq!(
            app.message(),
            Some(format!("{counted} command line argument(s)").as_str())
        );
    }

    #[test]
    fn the_function_list_reads_the_language_s_own_definition_file() {
        // A definition the reader dropped in the `functionList` folder answers
        // for its language, and a language the folder says nothing about keeps
        // the compiled scan, so no document loses the list it had.
        let dir = std::env::temp_dir().join(format!("npp-tui-fnlist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch folder");
        std::fs::write(
            dir.join("python.xml"),
            r#"<NotepadPlus><functionList>
                <parser id="python" displayName="Python" comment="(#.*?$)">
                    <function mainExpr="^[ \t]*((async[ \t]+)?def[ \t]+\w+)">
                        <functionName>
                            <nameExpr expr="(?&lt;=def[ \t]+)\w+" />
                        </functionName>
                    </function>
                </parser>
            </functionList></NotepadPlus>
"#,
        )
        .expect("a definition");

        let mut listed = app("def alpha():\n    pass\ndef beta():\n    pass\n");
        listed.set_language(Language::Spec(
            nn_core::lang_by_name("Python").expect("Python is a language"),
        ));
        listed.function_lists = nn_core::functionlist::FunctionLists::read_dir(&dir);
        listed.run(Action::ToggleFunctionList);
        assert!(listed.symbols.is_open());
        let rows = drawn(&mut listed, 60, 16);
        let header = rows
            .iter()
            .position(|row| row.trim() == "2 symbols")
            .unwrap_or_else(|| panic!("no header: {rows:?}"));
        assert_eq!(rows[header + 1].trim_end(), " alpha");
        assert_eq!(rows[header + 2].trim_end(), " beta");

        // A language the folder does not describe: the compiled scan, which is
        // what this shell listed before the folder was read at all.
        let mut rust = app("fn main() {}\nstruct Thing;\n");
        rust.set_language(Language::Spec(
            nn_core::lang_by_name("Rust").expect("Rust is a language"),
        ));
        rust.function_lists = nn_core::functionlist::FunctionLists::read_dir(&dir);
        rust.run(Action::ToggleFunctionList);
        let rows = drawn(&mut rust, 60, 16);
        assert!(
            rows.iter().any(|row| row.trim_end().ends_with(" main")),
            "{rows:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_function_list_folder_row_says_why_when_it_cannot_make_the_folder() {
        // The row opens `functionList` in the desktop's file manager, which a
        // test must not start -- the same reason the window's folder rows are
        // never pressed here. What is testable is the half before it: the folder
        // is made, and a folder that cannot be made is said on the line under
        // the text rather than leaving a row that looks like a keystroke that
        // did nothing.
        let _guard = SETTINGS_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let home =
            std::env::temp_dir().join(format!("npp-tui-fnlist-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("a folder");
        // A file where the application's directory should be: there is nothing
        // below it to make the folder in.
        std::fs::write(home.join("npp"), b"not a folder").expect("a file");
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", &home);
        let mut app = app("one\n");
        app.run(Action::OpenFunctionListFolder);
        let said = app.message().unwrap_or_default().to_string();
        assert!(said.starts_with("cannot make "), "{said}");
        assert!(said.contains("functionList"), "{said}");
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_file_row_reads_the_language_s_auto_completion_file() {
        // The folder is `autoCompletion`, one file per language, and the file's
        // stem is the language's own key -- what `ApiSet::get` indexes by. A
        // file dropped in is what the File row offers, in this shell as in the
        // window.
        let dir = std::env::temp_dir().join(format!("npp-tui-api-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch folder");
        std::fs::write(
            dir.join("python.xml"),
            "<NotepadPlus><AutoComplete language=\"Python\">\
             <KeyWord name=\"alpine\" /><KeyWord name=\"altitude\" />\
             </AutoComplete></NotepadPlus>\n",
        )
        .expect("an api file");

        let mut file = app("al\n");
        file.set_language(Language::Spec(
            nn_core::lang_by_name("Python").expect("Python is a language"),
        ));
        file.apis = nn_core::api::ApiSet::read_dir(&dir);
        file.tabs[0].editor.goto_position(0, 2);
        file.run(Action::CompletionFromFile);
        assert!(file.complete.is_open(), "the file's names were not offered");
        let labels: Vec<&str> = file
            .complete
            .items()
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, ["alpine", "altitude"]);

        // The Function row takes the file's names beside the document's
        // declarations when the preference row is on, and leaves them out when
        // it is off -- the window's rule, asked of the same folder.
        let mut declarations = app("def alpine():\n    pass\nal\n");
        declarations.set_language(Language::Spec(
            nn_core::lang_by_name("Python").expect("Python is a language"),
        ));
        declarations.apis = nn_core::api::ApiSet::read_dir(&dir);
        declarations.tabs[0].editor.goto_position(2, 2);
        // The preference row is on by default, so the file's names ride beside
        // the declaration and the declaration comes first.
        assert!(declarations.settings.api_file);
        declarations.open_completion(CompletionMode::Function);
        let with_file: Vec<String> = declarations
            .complete
            .items()
            .iter()
            .map(|item| item.label.clone())
            .collect();
        assert_eq!(
            with_file,
            ["alpine()", "altitude"],
            "the declaration first, then the file's other name"
        );
        // Off, and the list is the document's own: the row is a preference about
        // the folder, not about the file the reader is in.
        declarations.complete.close();
        declarations.settings.api_file = false;
        declarations.open_completion(CompletionMode::Function);
        let without: Vec<String> = declarations
            .complete
            .items()
            .iter()
            .map(|item| item.label.clone())
            .collect();
        assert_eq!(without, ["alpine()"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_user_defined_language_folds_by_its_own_words_in_this_shell_too() {
        // The definition names `If` / `Else` / `End If`; the folder comes from
        // `nn_shared::fold`, so the terminal and the window fold by the same
        // words, and a definition that names none keeps the brackets.
        const BLOCKS: &str = r#"<UserLang name="Block" ext="blk">
            <KeywordLists>
              <Keywords name="Folders in code1, open">If</Keywords>
              <Keywords name="Folders in code1, middle">Else</Keywords>
              <Keywords name="Folders in code1, close">End If</Keywords>
            </KeywordLists>
        </UserLang>"#;

        let mut blocks = app("If x\n  body\nEnd If\n");
        blocks.langs.add(nn_core::Udl::parse(BLOCKS).remove(0));
        blocks.set_language(Language::Udl(0));
        let doc = &blocks.tab().editor.doc;
        assert!(
            nn_core::is_fold_header(doc.fold_level(0)),
            "the `If` line opens a block"
        );
        assert_eq!(doc.fold_end(0), 1, "the block holds the one body line");

        // The same text under a language with no folding words: brackets, and
        // no header on the `If` line.
        let mut plain = app("If x\n  body\nEnd If\n");
        plain
            .langs
            .add(nn_core::Udl::parse(r#"<UserLang name="Plain" ext="pl" />"#).remove(0));
        plain.set_language(Language::Udl(0));
        let doc = &plain.tab().editor.doc;
        assert!(!nn_core::is_fold_header(doc.fold_level(0)));
    }

    #[test]
    fn a_plugins_panel_is_a_band_above_the_status_bar() {
        let mut app = app("the document\n");
        assert!(!app.plugin_panels.is_open());
        app.plugin_panels.set(&[nn_core::plugin::PluginPanel {
            title: "Lint".to_string(),
            text: "one problem\nline two".to_string(),
            open: true,
        }]);
        // Twelve rows with the bar hidden: the status bar takes the last of
        // them, and the panel takes the three above it -- its title, its first
        // line and its second.
        let rows = drawn(&mut app, 40, 12);
        assert!(rows[8].contains(" Lint"), "{rows:?}");
        assert!(rows[9].contains(" one problem"), "{rows:?}");
        assert!(rows[10].contains(" line two"), "{rows:?}");
        assert!(rows[11].contains("Ln 1"), "the status bar: {rows:?}");
        // The document keeps its own rows above the band: a panel is an answer,
        // not a mode.
        assert!(rows[0].contains("the document"), "{rows:?}");
        // A page down walks the lines the band cannot show, and the band stays
        // where it is.
        let long: Vec<String> = (0..12).map(|line| format!("line {line:02}")).collect();
        app.plugin_panels.set(&[nn_core::plugin::PluginPanel {
            title: "Lint".to_string(),
            text: long.join("\n"),
            open: true,
        }]);
        let rows = drawn(&mut app, 40, 12);
        assert!(rows.iter().any(|row| row.contains("line 00")), "{rows:?}");
        // The band is five rows -- a title and four lines -- so a page is four
        // lines here, and it moves by what the reader can see.
        app.handle(Key::PageDown);
        let rows = drawn(&mut app, 40, 12);
        assert!(!rows.iter().any(|row| row.contains("line 00")), "{rows:?}");
        assert!(rows.iter().any(|row| row.contains("line 04")), "{rows:?}");
        // Closing the panel gives the rows back to the document.
        app.plugin_panels.clear();
        let rows = drawn(&mut app, 40, 12);
        assert!(!rows.iter().any(|row| row.contains(" Lint")), "{rows:?}");
    }

    #[test]
    fn a_plugin_language_leaves_the_page_to_the_host() {
        // A document wearing a plugin's language cannot colour itself: the tab
        // records the range, and the frame -- which holds the host -- is what
        // colours it. With no plugin of that name running, the page is left in
        // the styles it had rather than in a half-written one.
        nn_shared::pluginlang::set_names(&["Lint".to_string()]);
        let mut app = app("alpha\nbeta\n");
        app.set_language(Language::Plugin(0));
        assert_eq!(app.tab().language, Language::Plugin(0));
        assert_eq!(app.tab().styled_from, 0);
        assert_eq!(app.tab().styled_to, 0, "nothing was marked styled");
        // A language change asks for the whole document, and a page asked for
        // afterwards does not narrow that: half a file coloured by a new lexer
        // would leave the rest in the old one's styles.
        app.tab_mut().style_lines(0, 2);
        assert!(matches!(app.tab().plugin_pending, PluginPending::Whole));
        // A frame drains it: no plugin is running here, so the text is what it
        // was, and the range is marked from the pass that ran.
        let rows = drawn(&mut app, 40, 6);
        assert!(rows[0].contains("alpha"), "{rows:?}");
        assert!(matches!(
            app.tab().plugin_pending,
            PluginPending::Nothing
        ));
        assert_eq!(app.tab().styled_to, app.tab().editor.doc.len_lines());
        // A page alone is a page: the same tab, one edit later.
        app.tab_mut().style_lines(1, 2);
        assert!(matches!(
            app.tab().plugin_pending,
            PluginPending::Page(1, 2)
        ));
        // The name a plugin language answers to is `nn_shared::pluginlang`'s,
        // and that list is process-wide: another test opening an app resets it
        // to its own empty plugin folder, so the name is pinned by
        // `pluginlang::tests::a_language_is_named_by_its_plugin_and_read_back_the_same_way`
        // rather than here, where it would be a race.
        nn_shared::pluginlang::set_names(&[]);
    }
}
