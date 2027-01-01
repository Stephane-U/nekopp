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

//! Neko++ — a GPU-rendered Notepad++ workalike.
//!
//! The program is `npp` and the product is Neko++. The crate is `nn-app`: `nn`
//! names the workspace and `npp` names the program, so the two cannot drift
//! apart by accident.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nn_app::{
    AboutBox, Action, Browser, BrowserKind, Catalog, ChangeHistory, ChangeRow, CharPanel, Chord, Chrome,
    CompletionMode, Confirm,
    CompletionPopup, ContextMenu,
    DocumentPanel, DocumentPeeker, EditorView, Entry, FileDialog,
    FindBar, FindDialog, FolderPanel, FunctionList, Gpu, Import,
    KeyName, Keymap, MatchMode, MenuBar, Mode, Palette, PaneRef, ParamHint, PluginList,
    PluginMenu, PluginPanels, PluginRow, Plugins, Playground, Preferences,
    PrintPreview,
    PromptBar,
    PromptKind,
    Renderer,
    ResultsPanel, Session,
    SessionTab, Settings, Shortcuts, Snapshot, SnapshotEntry, Split, StatusBar, StyleConfigurator,
    UdlDialog,
    TabView,
    HashDialog, TabBar, TabColour, TabInfo, TabLayout, TextDirection, Theme, ThemeChoice, Toolbar,
    ToolbarList, Tooltip, WindowSort,
};
use nn_app::context;
use nn_app::plugin::Context;
use nn_app::renderer::UiMetrics;
use nn_app::layout::{self, Rect};
use nn_shared::nppconfig::{self, Honoured};
use nn_core::wasm::abi::Notify;
use nn_shared::nppshortcuts;
use nn_app::themes;
use nn_core::run::{RunCommand, RunContext};
use nn_core::{
    lines, path_prefix,
    parse_query, split_replacement,
    Document, Editor, Encoding, EolMode, FindInFiles, Highlighter, Macro, Motion,
    Find, Projects, Repeat, Step, Tree, Typed, UdlSet, Which,
    MAX_CANDIDATES,
};
use nn_shared::dock::{Edge, Panel};
use nn_shared::completion::{
    api_items, ends_word_at, function_items_with_api, path_items, pooled_items, prefix_at,
    vocabulary_items_of, word_items_of,
};
use nn_shared::group::fresh_group;
use nn_shared::language::Language;
use nn_shared::host::{KeepTabs, ReadScope, TabAt, TabMove};
use nn_shared::marks::{self, Lines};
use nn_shared::results::{files_noun, hits_noun};
use nn_shared::saveas::with_extension;
use nn_shared::settings::LargeFeature;
use winit::platform::startup_notify::{EventLoopExtStartupNotify, WindowAttributesExtStartupNotify};
use winit::platform::x11::WindowAttributesExtX11;
use winit::{
    application::ApplicationHandler,
    dpi::{PhysicalPosition, PhysicalSize},
    event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key, ModifiersState, NamedKey},
    window::{CursorIcon, Fullscreen, Window, WindowId, WindowLevel},
};

/// How far the pointer has to travel before a press on a tab becomes a drag.
///
/// The platform's own double-click slop, for the same reason: a click that is
/// meant to select a tab must not move it, and a hand resting on a button moves
/// a pixel or two while it decides.
const TAB_DRAG_SLOP: f64 = 6.0;

/// How far the pointer travels before a press inside a selection becomes a
/// carry rather than a click.
///
/// The same distance a tab drag uses, and for the same reason: below it, a hand
/// that is only pressing should not move a block of text a character or two.
const DRAG_SLOP: f64 = 6.0;

/// How long two presses count as one click, and how far apart they may land.
///
/// Half a second and four pixels, which is what every desktop uses for a double
/// click. A press that misses either bound starts a new click, so a slow or a
/// wandering double click selects nothing rather than the wrong word; both
/// bounds are measured from the press before it, not from the first of a run, so
/// a triple click has to be three presses in a row that all pass.
const CLICK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
const CLICK_SLOP: f64 = 4.0;

/// What a press on a panel's chrome started.
///
/// Two gestures, one state: a title bar carries the panel to another edge or off
/// the window, and a splitter makes it thicker. Both end when the button comes
/// up, and neither needs a value of its own per pixel moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DockDrag {
    /// The name strip, which moves the panel.
    Title(Panel),
    /// The splitter against the text, which resizes it.
    Grip(Panel),
}

/// How often the open files are checked for changes made by another program.
///
/// One second is the interval every editor that polls uses, and it is well under
/// the time it takes a human to notice a stale buffer.
const DISK_POLL: std::time::Duration = std::time::Duration::from_millis(1000);

/// How often the loop looks at a file it is reading on a thread.
///
/// Fifty milliseconds is a status line that counts up without being a frame
/// timer: the work in between is a `try_recv` and one sentence.
const LOAD_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// A number that changes between presses, for the quote `random` lands on.
///
/// A clock rather than a counter because two launches a second apart should not
/// land on the same quote, and a `u64` because that is what `ghost::pick` takes.
fn ghost_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.subsec_nanos() as u64 ^ since.as_secs())
        .unwrap_or(0)
}

/// How often the loop draws another frame of ghost typing.
///
/// The fastest switch is a hundred characters a frame at sixty frames a second,
/// so sixteen milliseconds is what it means; `Fast` spends most of a frame owed a
/// fraction of a character and types two or three.
const GHOST_POLL: std::time::Duration = std::time::Duration::from_millis(16);

/// How often the loop looks for a command that has finished.
///
/// The same fifty milliseconds, for the same reason: an answer on a channel is
/// not an event, and an idle window that only woke for the keyboard would show
/// a build's output on the next keypress.
const RUN_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// How long a key that arrives right after the window regained the focus is
/// treated as part of the window switch rather than as typing.
///
/// A window switcher hands back the very key that made the switch. `Alt+Tab` is
/// a grab the window manager owns, so the client never sees the `Tab` -- until
/// the switch commits and the grab is released, and then a `Tab` press that was
/// already in the queue is delivered to the window that just got the focus. It
/// physically predates the switch, so it belongs to the switch, and the editor
/// that takes it for typing indents over the selection the user just copied.
///
/// The measured gap is two milliseconds -- the same instant, from the loop's
/// point of view -- while the first key of someone who switched windows on
/// purpose comes hundreds of milliseconds later, after their hand has moved. So
/// a small number is enough, and a big one would eat real typing.
const LEAKED_KEY_GRACE: std::time::Duration = std::time::Duration::from_millis(60);

/// How long to wait before asking a window that reported itself occluded for a
/// frame again.
///
/// Long enough that the window is back in front and the compositor has finished
/// the switch, short enough that nobody sees the old frame first.
const OCCLUDED_RETRY: std::time::Duration = std::time::Duration::from_millis(120);

/// How often a glide asks for the frame that moves it.
///
/// Eight milliseconds is a little over a 120 Hz refresh: the frame is drawn on
/// the next vsync whatever this says, and asking faster would only queue frames
/// the display cannot show. Every glide stops asking as soon as it lands.
const GLIDE_STEP: std::time::Duration = std::time::Duration::from_millis(8);

/// How long a panel that has appeared takes to slide into place.
///
/// Shorter than a scroll glide and longer than a frame: a panel is chrome, and
/// chrome that arrives over a third of a second is a dialog, not a panel.
const PANEL_SLIDE: std::time::Duration = std::time::Duration::from_millis(180);

/// How long a page takes to turn, in milliseconds.
const PAGE_TURN: std::time::Duration = std::time::Duration::from_millis(220);

/// How far a panel leans when it arrives, in degrees.
///
/// Twelve is as far as it goes without the title strip reading as a trapezoid: a
/// panel is something you read, and a panel leaning like a billboard is an
/// animation at the reader's expense.
const PANEL_TILT: f32 = 12.0;

/// How long the two panes take to hand the wash over when the focus moves.
const PANE_FADE: std::time::Duration = std::time::Duration::from_millis(120);

/// How much of the page colour the pane without the caret sits under.
///
/// Enough to read as "this one is not listening" from a metre away, little
/// enough that the text in it is still readable: the pane is not disabled, it is
/// the one a keystroke would not reach.
const PANE_DIM: f32 = 0.35;

/// How much of the previous frame a gliding document leaves behind.
///
/// A fifth: enough that a fast glide is read as movement rather than as a jump,
/// little enough that the text under it stays the text you are reading. It is
/// laid over the new frame once per frame, so it decays on its own.
const TRAIL: f32 = 0.2;

/// How long a resize has to stop before a wrapped document reflows.
///
/// A width change renumbers every row of a wrapped document, which is a walk
/// of the whole file: on a drag that walk would run once per step, and on a
/// file of tens of megabytes it costs more than the frame it was meant to
/// draw. The reflow happens once, this long after the last step.
const WRAP_SETTLE: std::time::Duration = std::time::Duration::from_millis(120);

/// How many of those frames are asked for before giving up.
///
/// A window that really is hidden would otherwise ask eight times a second for
/// an image it cannot have, and a window that really is in front needs one.
const REPAINT_TRIES: u8 = 5;

/// The seed the playground's first room is built from.
///
/// Fixed, so the first press of the shortcut always opens the same room on the
/// same seed -- a mode that cannot be reproduced cannot be checked. Every later
/// visit mixes in the visit count and the clock.
const PLAYGROUND_SEED: u64 = 0x5EED_1CA7_2D0B_90F1;

/// Where verbose backups are written.
///
/// Inside the configuration directory rather than beside the file, which is the
/// whole point of the verbose mode: it works on read-only media and it does not
/// put anything into a source tree.
fn backup_dir() -> PathBuf {
    nn_app::paths::config_file("backup").unwrap_or_default()
}

/// The file-type filters the system dialog offers.
///
/// Two, because a longer list is a longer list to read and the portal's own
/// search covers the rest. `*` first so the dialog opens showing everything: a
/// filter that hides the file the user came for is worse than no filter.
fn portal_filters(langs: &nn_core::UdlSet) -> Vec<nn_app::portal::Filter> {
    use nn_app::portal::Filter;
    // The reference's pulldown: every language of the Language menu with the
    // extensions it claims, user-defined ones included, the same list the built-in
    // browser draws. One row per language and `All files` first.
    nn_shared::filetype::types(langs)
        .into_iter()
        .map(|kind| Filter {
            // The portal matches on glob patterns rather than on the language
            // table, so a row is offered with the one suffix its label shows.
            // `All files` has no suffix and gets the match-everything pattern.
            patterns: kind
                .first_extension()
                .map(|extension| vec![format!("*.{extension}")])
                .unwrap_or_else(|| vec!["*".to_string()]),
            name: kind.label(),
        })
        .collect()
}

/// Copies `path` aside before it is overwritten, according to `settings`.
///
/// Failures are reported and then ignored. A backup that cannot be written is
/// not a reason to refuse the save the user asked for: the alternative is an
/// editor that will not save because a directory is full, which loses more than
/// it protects.
fn backup_before_write(path: &Path, settings: &Settings) {
    // To the millisecond: two saves inside one second used to write one file
    // where `Keep N generations` had promised two.
    let stamp = nn_core::backup_stamp();
    if let nn_shared::backup::Kept::Trouble(reason) =
        nn_shared::backup::before_save(settings, path, &backup_dir(), &stamp)
    {
        // The save goes ahead regardless: an editor that will not save because a
        // backup directory is full loses more than it protects.
        eprintln!("npp: {reason}");
    }
}

/// Writes `tab`'s document, keeping a copy of what it replaces.
///
/// Every save goes through here so that no path can forget the backup. A save
/// that skipped it would be the one that mattered.
fn write_tab(tab: &mut Tab, settings: &Settings) -> std::io::Result<()> {
    let Some(path) = tab.editor.doc.path().map(Path::to_path_buf) else {
        return Ok(());
    };
    backup_before_write(&path, settings);
    tab.editor.doc.save()
}

/// One open document and the state that belongs to it.
/// Reads the user-defined languages from beside the settings.
///
/// A missing file is not an error: most installations have none, and the
/// Language menu then shows only its two built-in rows.
/// Scans the plugins directory, without running anything it finds.
///
/// A missing directory is the normal case, not an error: most installations
/// have no plugins and an editor that said so on every start would be noise.
///
/// Nothing is switched on here. Installation is a file in this folder; running
/// is a name in the settings file, and that list is applied by `load_settings`
/// -- which happens later, because the settings are read after the window
/// exists. A scan that loaded everything would make the manager's switches
/// meaningless on the next start.
fn load_plugins() -> Plugins {
    let mut plugins = match nn_app::paths::config_file("plugins") {
        Some(dir) => Plugins::discover(&dir),
        None => Plugins::default(),
    };
    // The folder a plugin may keep its own files in, which is the configuration
    // directory this editor already has rather than a fourth place: `config_dir`
    // is a path a plugin joins, so a run with no home directory answers nothing
    // rather than a guess.
    plugins.set_config_dir(nn_app::paths::config_app_dir());
    // The commands a plugin may ask for by name. The editor's own list rather
    // than an argument the caller assembles, so the two front-ends offer the same
    // rows: one per bindable action, which is what `menu_command` resolves.
    plugins.set_menu(nn_shared::action::Action::menu_commands());
    plugins
}

fn load_langs() -> UdlSet {
    let Some(dir) = nn_app::paths::config_app_dir() else {
        return UdlSet::new();
    };
    // The single document and the folder of one-per-language, in the order
    // Notepad++ reads them: `nn_shared::udlfiles` owns which is which, because
    // the terminal reads the same two places.
    nn_shared::udlfiles::load(&dir)
}

/// Writes the user-defined languages beside the settings.
///
/// The file is the format Notepad++ reads, so a language imported from a
/// Notepad++ installation can be edited here and taken back.
fn save_langs(langs: &UdlSet) {
    let Some(dir) = nn_app::paths::config_app_dir() else {
        return;
    };
    nn_shared::udlfiles::save(&dir, langs);
}

struct Tab {
    editor: Editor,
    highlighter: Highlighter,
    /// The folder this document's language asks for: brackets, or a
    /// user-defined language's own words. Chosen once, when the language is
    /// set, by `nn_shared::fold::Folder::for_language`.
    folder: nn_shared::fold::Folder,
    /// The language highlighting this document.
    ///
    /// The choice is per tab rather than per extension so that a file with the
    /// wrong extension can still be highlighted correctly, which is the whole
    /// point of a Language menu.
    language: Language,
    /// Whether the tab is pinned.
    ///
    /// A pinned tab is moved to the front of the strip and refuses to be closed
    /// by anything but an explicit Unpin. It is a promise about the tab, not a
    /// decoration: the point is that a bulk close cannot take it.
    pinned: bool,
    /// The colour the user painted the tab with.
    colour: TabColour,
    /// Whether the file is reloaded whenever it changes on disk.
    ///
    /// Notepad++'s "Monitoring (tail -f)". Per tab rather than global because it
    /// is a statement about one file: a log you are watching, not a policy for
    /// every document you have open.
    monitoring: bool,
    /// The document group this tab belongs to.
    ///
    /// One tab is one group. A clone shares its source's group, and the group is
    /// what makes the two tabs one document: the sync copies text from whichever
    /// member changed to the others, before each frame. The number is handed out
    /// by `nn_shared::group`, because the terminal opens documents too.
    group: u64,
    /// Which way this document reads.
    ///
    /// Notepad++'s Text Direction RTL and LTR rows, which belong to the document
    /// and not to the program: a Hebrew file and a Latin one sit in the same
    /// window and one of them is mirrored. `nn_core::Document` has no field for
    /// it and this pass may not add one, so the choice lives here beside the tab
    /// and is handed to the view before each frame; the day the core grows a
    /// field beside `wrap`, it moves onto the document and nothing else changes.
    ///
    /// The session does not carry it either -- `nn_shared::session` has no line
    /// for it -- so a reopened document comes back with the direction its own
    /// first line reads in, and a reader who wants the other one presses the row
    /// again.
    direction: TextDirection,
    /// Whether the reader has chosen the direction above.
    ///
    /// Until they have, the tab follows its own text: the paragraph level of its
    /// first line, read when the tab comes to the front. A folder of Hebrew files
    /// then opens the right way up without pressing a menu row twice per file,
    /// and a document whose text is not what its reader wants still has the two
    /// rows.
    direction_chosen: bool,
    /// How deep the undo stack was when this tab's file was last written.
    ///
    /// The save point the change-history margin reads: the steps below it are the
    /// ones the file on disk holds, and the ones above it are changes made since.
    /// Zero for a document that has not been saved since it was loaded, which is
    /// the file's own text.
    saved_depth: usize,
    /// The document revision this tab was last seen at.
    ///
    /// Compared with `doc.revision()` at the top of a frame: a difference means
    /// this tab is the one that changed, and its group has to be brought up to
    /// date. A stamp rather than a diff, because the sync does not care what
    /// changed, only that something did.
    mirror_rev: u64,
    /// An identity no other tab of this run has, for the order the documents
    /// were last in front.
    ///
    /// A number of its own rather than the strip position, because positions
    /// move: a tab is closed, the strip is sorted, a pinned tab goes to the
    /// front. The Document List would then be an order of documents the reader
    /// never chose. `nn_shared::mru` hands it out, so the terminal's stamps and
    /// the window's come from one counter and mean one thing.
    stamp: u64,
    /// The lines whose styles and fold levels are written: `from..to`.
    ///
    /// The whole file is no longer coloured when its tab is built -- that pass
    /// is 906 ms on a 19.6 MB document and 3.6 s on a 75 MB one, all of it in
    /// front of a frame -- so a frame colours the page it is about to read and
    /// keeps the range it has written.
    styled_from: usize,
    styled_to: usize,
    /// What a plugin put on this document: a mark on a line, a range coloured.
    ///
    /// On the tab rather than in the shell, because a mark belongs to the text it
    /// was put on: closing the document takes its marks with it, and that is the
    /// whole of `Outcome::{markers, indicators}`' lifetime here.
    plugin_marks: nn_shared::pluginmarks::Marks,
    /// What a plugin-coloured document still has to be coloured.
    ///
    /// A plugin's lexer borrows the host, which a tab does not have, so a tab
    /// never colours itself with one: `style_lines` and `style_all` record what
    /// they wanted and the frame -- which holds both -- does it.
    plugin_pending: PluginPending,
}

/// What a plugin-coloured tab still owes the frame.
///
/// A tab colours itself with a `Highlighter`, whose lexer is owned; a plugin's
/// lexer is a borrow on the host, so the tab records the work and the frame --
/// which has the host -- does it. `Whole` is a command that asked about the whole
/// file, and it wins over a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PluginPending {
    #[default]
    Nothing,
    /// The page at `(from, to)`, in lines.
    Page(usize, usize),
    Whole,
}

/// How many lines a tab colours when it is built, before any frame asks.
///
/// Deeper than any window is tall, and under a millisecond whatever the file's
/// size: a document that is opened and immediately searched is coloured where
/// the search results point.
const FIRST_PAGE_LINES: usize = 300;

/// A blank page in a tab, as Preferences > New Document describes it.
///
/// Every empty document comes through here -- the blank tab at startup, New, and
/// the tab that takes the place of the last one closed -- so the three settings
/// hold for all of them and not only for the one New makes. The language is set
/// after the tab is built because that is what re-highlights.
/// The tab to show once a bulk close has removed `doomed`, or `None` when the
/// pane has no tab left.
///
/// `active` is the tab that was in front before the close, and it may be one of
/// the doomed: `Close All But Pinned` and `Close All Unchanged` both name tabs
/// they cannot keep. What survives is the nearest tab to where it stood.
fn active_after_close(active: usize, doomed: &[usize], left: usize) -> Option<usize> {
    if left == 0 {
        return None;
    }
    let removed_before = doomed.iter().filter(|&&index| index < active).count();
    Some(active.saturating_sub(removed_before).min(left - 1))
}

fn blank_tab(settings: &Settings, langs: &UdlSet) -> Tab {
    let mut tab = Tab::new(nn_shared::prefs::new_document(settings), langs);
    if let Some(index) = settings
        .new_language
        .as_deref()
        .and_then(nn_core::lang_by_name)
    {
        tab.set_language(langs, Language::Spec(index));
    }
    tab
}

impl Tab {
    /// Opens `doc` and highlights it, unless it is too big to be worth it.
    ///
    /// A large file opens unhighlighted and unfolded. Both passes are O(file) and
    /// together they cost ten seconds on a 100 MB file, which is the difference
    /// between opening and appearing to hang.
    fn new(doc: Document, langs: &UdlSet) -> Self {
        let editor = Editor::new(doc);
        // The first line, because a script with no extension is read from its
        // `#!` line. One line of one file, read once, at the moment the file is
        // opened: it is not on any path a keystroke takes.
        let head = editor.doc.line(0);
        let language = Language::for_path(langs, editor.doc.path(), &head);
        let highlighter = Highlighter::new(language.lexer(langs));
        let folder = nn_shared::fold::Folder::for_language(langs, language);
        let mirror_rev = editor.doc.revision();
        let mut tab = Self {
            editor,
            highlighter,
            folder,
            language,
            styled_from: 0,
            styled_to: 0,
            plugin_pending: PluginPending::Nothing,
            plugin_marks: nn_shared::pluginmarks::Marks::default(),
            pinned: false,
            colour: TabColour::None,
            monitoring: false,
            group: fresh_group(),
            direction: TextDirection::Ltr,
            direction_chosen: false,
            mirror_rev,
            saved_depth: 0,
            stamp: nn_shared::mru::stamp(),
        };
        // The page, not the file: a 19.6 MB document used to be coloured and
        // folded whole when its tab was built, which is 906 ms and 409 ms of a
        // still frame for colour nobody is looking at. The frame that shows a
        // line is what colours it.
        tab.style_lines(0, FIRST_PAGE_LINES);
        tab
    }

    /// Colours and folds `from..to`, and remembers that it did.
    ///
    /// The two passes a tab used to run over the whole file, bounded by the page
    /// that asked for them. Folding reads the styles the highlighter writes, so it
    /// runs second.
    fn style_lines(&mut self, from: usize, to: usize) {
        let lines = self.editor.doc.len_lines();
        let to = to.min(lines);
        if from >= to {
            return;
        }
        // A plugin's lexer is the host's to lend, so a tab wearing one writes
        // down the range and lets the frame colour it; the range is *not* marked
        // styled here, because it has not been.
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
    /// alone, because the pass there is seconds of waiting for levels nobody can
    /// see. Anything smaller gets it: a Fold All over a file whose levels were
    /// only written for the pages visited would fold half of what it says.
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

    /// Forgets that any line of the page is styled, so the next frame colours
    /// the lines it can see.
    ///
    /// For the edits that throw the styling away rather than change it. A tab
    /// whose buffer was replaced -- `Document::set_text`, which is what the
    /// API's `document.set` and a command run over the whole document do -- has
    /// a fresh rope and a table of default ink: every style and every lexer
    /// state the page had is gone, and `highlight_from` cannot recover them,
    /// because it stops at the first line whose state matches the one it
    /// computed and every line now says zero. What is left claiming the page is
    /// drawn is this tab's own record of the range it coloured, so the record is
    /// reset and the frame asks again.
    ///
    /// The lines the reader has scrolled away from stay unstyled until they come
    /// back, which is the rule every page follows: colouring a 13 MB file whole
    /// to show one screenful is the cost this design exists to avoid.
    fn forget_styling(&mut self) {
        self.styled_from = 0;
        self.styled_to = 0;
    }

    /// Colours what a plugin-coloured tab owes, now that the host is here.
    ///
    /// Called once per frame per pane, by the same code that colours the page:
    /// a document wearing a plugin's language has no other way to be coloured,
    /// and every edit and every language change has already recorded the range.
    fn colour_plugin(&mut self, plugins: &mut nn_core::plugin::Plugins) {
        let Language::Plugin(index) = self.language else {
            return;
        };
        match std::mem::take(&mut self.plugin_pending) {
            PluginPending::Nothing => {}
            PluginPending::Page(from, to) => {
                nn_shared::pluginlang::highlight_lines(
                    plugins,
                    index,
                    &mut self.editor.doc,
                    from,
                    to.saturating_sub(from),
                );
                self.styled_from = self.styled_from.min(from);
                self.styled_to = self.styled_to.max(to);
            }
            PluginPending::Whole => {
                let lines = self.editor.doc.len_lines();
                nn_shared::pluginlang::highlight_all(plugins, index, &mut self.editor.doc);
                self.styled_from = 0;
                self.styled_to = lines;
            }
        }
    }

    /// Switches the language and re-highlights from the top.
    ///
    /// A language change invalidates every line's state, so there is no cheaper
    /// path than a full pass. A large file is left alone for the same reason it
    /// is left alone on open.
    fn set_language(&mut self, langs: &UdlSet, language: Language) {
        if self.language == language {
            return;
        }
        self.language = language;
        self.highlighter.set_lexer(language.lexer(langs));
        // A plugin's language is coloured by the host, so the page it already
        // had is no longer styled by anybody: the frame reads this and asks the
        // plugin for the whole document.
        if let Language::Plugin(_) = language {
            self.forget_styling();
            self.plugin_pending = PluginPending::Whole;
        }
        // A language's folding words come with it, so the folder is chosen
        // again: a definition that names `If`/`End If` folds by them, and one
        // that names nothing keeps the brackets it had.
        self.folder = nn_shared::fold::Folder::for_language(langs, language);
        // Every line's state is written by a new lexer, so a large document is
        // left with the page it had and anything else is coloured whole, which
        // is what a language change has always meant.
        if self.editor.is_large() {
            let (from, to) = (self.styled_from, self.styled_to);
            self.style_lines(from, to);
        } else {
            self.style_all();
        }
    }

    /// The title shown in the tab strip.
    ///
    /// Two markers, because they mean different things and a user has to be able
    /// to tell them apart at a glance: `*` is unsaved work, `!` is a file that
    /// changed underneath it.
    fn title(&self) -> String {
        let mut marker = String::new();
        if self.editor.doc.is_dirty() {
            marker.push_str(" *");
        }
        if self.editor.doc.has_disk_conflict() {
            marker.push_str(" !");
        }
        format!("{}{}", self.editor.doc.display_name(), marker)
    }

    /// The name of this tab's language, for the API.
    ///
    /// The user-defined set is passed in because a tab stores the index of its
    /// language rather than the language: the definitions can be reloaded while
    /// the tab is open, and the name has to be looked up in the current ones.
    fn language_name(&self, langs: &UdlSet) -> String {
        self.language.name(langs)
    }

    /// The title as the tab strip shows it.
    ///
    /// The dirty marker is left off: the strip draws a pencil for that, and a
    /// `*` beside a pencil says the same thing twice. The conflict marker stays,
    /// because nothing else on the strip says it.
    fn strip_title(&self, limit: usize) -> String {
        let mut title = self.editor.doc.display_name();
        if self.editor.doc.has_disk_conflict() {
            title.push_str(" !");
        }
        // The limit counts the dots it puts in, as Notepad++'s does: a strip
        // set to ten characters shows ten, not thirteen.
        nn_shared::tabs::label(&title, limit)
    }
}

/// A fold command, from a key binding or the fold margin.
#[derive(Debug, Clone, Copy)]
enum FoldCommand {
    Toggle,
    All,
    None,
}

/// Which of the multi-select commands a menu row stands for.
///
/// The four share everything but the editor call, so they share one helper and
/// differ by this. Passing the command rather than four near-identical arms keeps
/// the status message in one place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MultiCommand {
    /// Put a caret on every occurrence.
    All,
    /// Add the next occurrence.
    Next,
    /// Drop this occurrence and move on.
    Skip,
    /// Drop the last caret added.
    Undo,
}

/// Percent-encodes `text` for use as a query string value.
///
/// Only the characters that would otherwise change the meaning of the URL are
/// escaped: a space becomes `%20` rather than `+`, because `+` is only a space in
/// a form body and a search engine reading the path would take it literally.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The chord a key event stands for, if the keymap could name it.
///
/// Shift is dropped for punctuation by `Chord::from_char`: `Ctrl++` arrives as
/// `Ctrl+Shift++` on any layout where `+` needs shift, and a binding that only
/// fired on some layouts would be a trap.
fn chord_of(
    logical_key: &winit::keyboard::Key,
    ctrl: bool,
    shift: bool,
    alt: bool,
) -> Option<Chord> {
    let key = match logical_key {
        Key::Character(c) => return Some(Chord::from_char(c.chars().next()?, ctrl, shift, alt)),
        Key::Named(named) => match named {
            NamedKey::Space => KeyName::Space,
            NamedKey::Tab => KeyName::Tab,
            NamedKey::Enter => KeyName::Enter,
            NamedKey::Escape => KeyName::Escape,
            NamedKey::Backspace => KeyName::Backspace,
            NamedKey::Delete => KeyName::Delete,
            NamedKey::ArrowUp => KeyName::Up,
            NamedKey::ArrowDown => KeyName::Down,
            NamedKey::ArrowLeft => KeyName::Left,
            NamedKey::ArrowRight => KeyName::Right,
            NamedKey::Home => KeyName::Home,
            NamedKey::End => KeyName::End,
            NamedKey::PageUp => KeyName::PageUp,
            NamedKey::PageDown => KeyName::PageDown,
            NamedKey::F1 => KeyName::Function(1),
            NamedKey::F2 => KeyName::Function(2),
            NamedKey::F3 => KeyName::Function(3),
            NamedKey::F4 => KeyName::Function(4),
            NamedKey::F5 => KeyName::Function(5),
            NamedKey::F6 => KeyName::Function(6),
            NamedKey::F7 => KeyName::Function(7),
            NamedKey::F8 => KeyName::Function(8),
            NamedKey::F9 => KeyName::Function(9),
            NamedKey::F10 => KeyName::Function(10),
            NamedKey::F11 => KeyName::Function(11),
            NamedKey::F12 => KeyName::Function(12),
            NamedKey::F13 => KeyName::Function(13),
            NamedKey::F14 => KeyName::Function(14),
            NamedKey::F15 => KeyName::Function(15),
            NamedKey::F16 => KeyName::Function(16),
            NamedKey::F17 => KeyName::Function(17),
            NamedKey::F18 => KeyName::Function(18),
            NamedKey::F19 => KeyName::Function(19),
            NamedKey::F20 => KeyName::Function(20),
            NamedKey::F21 => KeyName::Function(21),
            NamedKey::F22 => KeyName::Function(22),
            NamedKey::F23 => KeyName::Function(23),
            NamedKey::F24 => KeyName::Function(24),
            _ => return None,
        },
        _ => return None,
    };
    Some(Chord {
        ctrl,
        shift,
        alt,
        key,
    })
}

/// The chords a press is looked up by, in the order they are tried.
///
/// The key the layout typed comes first, which is what keeps a Dvorak reader's
/// `Ctrl+O` on the O they can see. The position on the board comes second, and
/// only while a modifier is held: on a Hebrew, Greek or Russian layout the key
/// where `S` sits arrives as that layout's letter, so `Ctrl+S` would be `Ctrl+ד`
/// and bind nothing. The key cap still says S, and a shortcut on such a keyboard
/// means the cap -- which is what Notepad++ gets for free from virtual-key codes.
///
/// A plain press never falls back. Without a modifier the press inserts the
/// letter the layout types, and a Hebrew keyboard that inserted Latin letters
/// into a Hebrew document would be a worse bug than the one this fixes.
fn chords_to_try(
    logical: &winit::keyboard::Key,
    physical: &winit::keyboard::PhysicalKey,
    ctrl: bool,
    shift: bool,
    alt: bool,
    other: bool,
) -> [Option<Chord>; 2] {
    let typed = chord_of(logical, ctrl, shift, alt);
    let placed = if ctrl || alt || other {
        physical_chord(physical, ctrl, shift, alt)
    } else {
        None
    };
    [typed, placed]
}

/// The chord the key at a position on the board stands for, if it has one.
fn physical_chord(
    physical: &winit::keyboard::PhysicalKey,
    ctrl: bool,
    shift: bool,
    alt: bool,
) -> Option<Chord> {
    let winit::keyboard::PhysicalKey::Code(code) = physical else {
        return None;
    };
    let ch = physical_char(*code)?;
    Some(Chord::from_char(ch, ctrl, shift, alt))
}

/// The character on the key at `code`, on the layout the board was designed for.
///
/// Only the keys a chord can be written with: the letters, the digits, and the
/// punctuation `Chord::parse` names. Everything else -- an arrow, a function
/// key, a dead key -- is left to the logical key, which already answers for it.
fn physical_char(code: winit::keyboard::KeyCode) -> Option<char> {
    use winit::keyboard::KeyCode as Code;
    Some(match code {
        Code::KeyA => 'a',
        Code::KeyB => 'b',
        Code::KeyC => 'c',
        Code::KeyD => 'd',
        Code::KeyE => 'e',
        Code::KeyF => 'f',
        Code::KeyG => 'g',
        Code::KeyH => 'h',
        Code::KeyI => 'i',
        Code::KeyJ => 'j',
        Code::KeyK => 'k',
        Code::KeyL => 'l',
        Code::KeyM => 'm',
        Code::KeyN => 'n',
        Code::KeyO => 'o',
        Code::KeyP => 'p',
        Code::KeyQ => 'q',
        Code::KeyR => 'r',
        Code::KeyS => 's',
        Code::KeyT => 't',
        Code::KeyU => 'u',
        Code::KeyV => 'v',
        Code::KeyW => 'w',
        Code::KeyX => 'x',
        Code::KeyY => 'y',
        Code::KeyZ => 'z',
        Code::Digit0 => '0',
        Code::Digit1 => '1',
        Code::Digit2 => '2',
        Code::Digit3 => '3',
        Code::Digit4 => '4',
        Code::Digit5 => '5',
        Code::Digit6 => '6',
        Code::Digit7 => '7',
        Code::Digit8 => '8',
        Code::Digit9 => '9',
        Code::Semicolon => ';',
        Code::Equal => '=',
        Code::Comma => ',',
        Code::Minus => '-',
        Code::Period => '.',
        Code::Slash => '/',
        Code::Backquote => '`',
        Code::BracketLeft => '[',
        Code::Backslash => '\\',
        Code::BracketRight => ']',
        Code::Quote => '\'',
        _ => return None,
    })
}

/// Whether an input method may compose into this window's text.
///
/// Two answers have to agree, and they are asked separately because they fail
/// differently. The preference is a reader turning the input method off for the
/// whole program -- a keyboard whose composition window steals a key meant for
/// the editor is the reason the row exists. The second is whether the text has
/// the keyboard at all: a dialog with a field of its own, the question box and
/// the playground are not places to compose into a document.
///
/// Free rather than a method on the window, so the answer can be asserted
/// without a GPU and an event loop.
fn ime_available(preference: bool, text_has_keyboard: bool) -> bool {
    preference && text_has_keyboard
}

/// The rectangle the candidate window is anchored to, as `(x, y, width, height)`
/// in physical pixels.
///
/// The caret's own cell. The platform puts the list of candidates under the
/// point it is given and falls back to a corner of the screen when nobody says
/// anything, which is what a composition typed into this window looked like
/// before it was asked: the syllables went to the top left, the caret was
/// somewhere else. Built from `caret_point` rather than from a column count, so
/// a wrapped line and a mirrored one place it in the same spot the caret is
/// drawn.
fn caret_area(view: &EditorView, editor: &mut Editor) -> (f32, f32, f32, f32) {
    let (x, y) = view.caret_point(editor);
    (x, y, view.char_width(), view.line_height())
}

/// What an input method's events may do to the text.
///
/// A trait rather than four calls on the window, so a whole composition can be
/// played through the code the window runs. `State`'s implementation hands a
/// commit to [`State::type_text`], which is the function a typed character
/// takes; a test's hands it to the same insertion on a bare editor. A `State`
/// needs a GPU and an event loop, and the four sentences below need neither.
trait Composer {
    /// Whether a composition may be shown: the preference, and whether the text
    /// has the keyboard.
    fn composing(&self) -> bool;
    /// Shows a composition, or takes it away with `None`.
    fn show_composition(&mut self, text: Option<String>);
    /// Types text the input method committed.
    fn type_committed(&mut self, text: &str);
}

/// Plays one input-method event against `composer`.
///
/// The four events are the whole protocol: a composition that arrives
/// (`Preedit`), one that is committed (`Commit`), and the two that say whether
/// anything may arrive at all. A preedit is never typed -- that is the promise
/// this function keeps, and the reason the overlay exists -- while a commit
/// arrives whole and goes to the typing path as one string, so undo takes the
/// composed word back in one step rather than syllable by syllable.
fn play_ime(composer: &mut impl Composer, event: &Ime) {
    match event {
        // The platform says it is listening. Nothing to show and nothing to
        // type: the next frame hands it the caret's rectangle.
        Ime::Enabled => {}
        Ime::Preedit(text, _cursor) if composer.composing() => {
            // An empty preedit is the platform clearing its composition, which
            // is spelled `None` here rather than as an empty string.
            let shown = (!text.is_empty()).then(|| text.clone());
            composer.show_composition(shown);
        }
        // A composition that may not exist is taken away rather than drawn: a
        // ghost line over a document nobody is typing into is worse than none.
        Ime::Preedit(..) => composer.show_composition(None),
        Ime::Commit(text) => {
            composer.show_composition(None);
            if composer.composing() && !text.is_empty() {
                composer.type_committed(text);
            }
        }
        Ime::Disabled => composer.show_composition(None),
    }
}

/// One editor pane: its tabs, which one is showing, and how it draws.
///
/// A single view is a `State` with `other: None`. A split keeps the focused pane
/// in the `State`'s own fields and the unfocused one here, which is what lets the
/// two hundred call sites that say `self.tabs` and `self.view` keep working
/// without knowing that splits exist. Focusing the other pane swaps the two.
struct Pane {
    tabs: Vec<Tab>,
    active: usize,
    view: EditorView,
    tab_bar: TabBar,
    /// The smart highlight this pane's view was last given, and the key it was
    /// built from: `(active tab, key)`, the same pair the focused pane keeps on
    /// the window itself. Each pane lights its own caret's word, so each keeps
    /// its own answer.
    smart_key: (usize, nn_shared::smart::Key),
}

impl Pane {
    /// Rebuilds the tab strip titles from the open documents.
    ///
    /// The tab label limit travels in rather than being read here: a pane holds
    /// tabs and a view, not the settings, and the window's copy is the one the
    /// preferences dialog edits.
    fn sync_tabs(&mut self, label_limit: usize) {
        let tabs: Vec<TabInfo> = self
            .tabs
            .iter()
            .map(|tab| TabInfo {
                title: tab.strip_title(label_limit),
                pinned: tab.pinned,
                colour: tab.colour,
                modified: tab.editor.doc.is_dirty(),
            })
            .collect();
        self.tab_bar.set_tabs(tabs, self.active);
    }
}

/// The horizontal scroll a mirrored document needs to keep its caret on screen.
///
/// A left-to-right document scrolls when the caret passes the right edge; a
/// mirrored one starts at that edge, so the column the caret is at is a whole
/// pane's width further along before anything has to move. The arithmetic is the
/// reflection the view draws with: the caret sits `column` cells in from the
/// right edge, and the scroll is what is left of that distance once the pane's
/// width is taken out. One cell is added so the caret lands inside the window
/// rather than on its last pixel.
///
/// Free rather than folded into `follow_direction`, so the answer can be checked
/// against the caret's own mirrored position without a window to scroll.
fn mirrored_scroll(column: usize, char_width: f32, across: f32) -> f32 {
    (column as f32 * char_width - across + char_width).max(0.0)
}

/// The five "Show Symbol" marks, as one value.
///
/// They travel together because Notepad++ sets them together: every one of the
/// five rows writes both views (`NppCommands.cpp:2578-2579`) and the tick beside
/// the row is read back from the view in front, which is only safe because the
/// two cannot differ. `all` is "Show All Characters", which is not a sixth flag
/// but the conjunction of the five, so a window where "all" is ticked and one of
/// them is off is a state that cannot be reached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Marks {
    whitespace: bool,
    eol: bool,
    indent_guides: bool,
    non_printing: bool,
    control_chars: bool,
}

impl Marks {
    /// The marks `view` is drawing.
    fn of(view: &EditorView) -> Self {
        Self {
            whitespace: view.show_whitespace(),
            eol: view.show_eol(),
            indent_guides: view.show_indent_guides(),
            non_printing: view.show_non_printing(),
            control_chars: view.show_control_chars(),
        }
    }

    /// All five on, or all five off.
    fn every(on: bool) -> Self {
        Self {
            whitespace: on,
            eol: on,
            indent_guides: on,
            non_printing: on,
            control_chars: on,
        }
    }

    /// Whether "Show All Characters" is on: all five, and nothing else counts.
    fn all(self) -> bool {
        self.whitespace
            && self.eol
            && self.indent_guides
            && self.non_printing
            && self.control_chars
    }

    /// This set with `mark` the other way round, the other four as they were.
    fn toggled(self, mark: Mark) -> Self {
        mark.written(self, !mark.is_on(self))
    }

    /// What the "Show All Characters" row does to this set.
    ///
    /// The five go on together when any of them is off, and off together when
    /// they are already all on, so the row cannot land on a set it does not
    /// describe.
    fn all_characters(self) -> Self {
        Self::every(!self.all())
    }
}

/// One of the five marks, named rather than copied out five times.
///
/// The rows differ only in which flag they flip, so the five Action arms are one
/// call each: read the set from the view in front, flip this field, write both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Whitespace,
    Eol,
    IndentGuides,
    NonPrinting,
    ControlChars,
}

impl Mark {
    /// The five, in the order the menu lists them.
    ///
    /// The rows name their mark one at a time, so nothing walks this list in the
    /// window itself; it is the tests that press all five and would go stale if
    /// a sixth were ever added without them.
    #[cfg(test)]
    const EVERY: [Mark; 5] = [
        Mark::Whitespace,
        Mark::Eol,
        Mark::IndentGuides,
        Mark::NonPrinting,
        Mark::ControlChars,
    ];

    /// Whether this mark is on in `marks`.
    fn is_on(self, marks: Marks) -> bool {
        match self {
            Mark::Whitespace => marks.whitespace,
            Mark::Eol => marks.eol,
            Mark::IndentGuides => marks.indent_guides,
            Mark::NonPrinting => marks.non_printing,
            Mark::ControlChars => marks.control_chars,
        }
    }

    /// `marks` with this one written to `on`.
    fn written(self, mut marks: Marks, on: bool) -> Marks {
        let field = match self {
            Mark::Whitespace => &mut marks.whitespace,
            Mark::Eol => &mut marks.eol,
            Mark::IndentGuides => &mut marks.indent_guides,
            Mark::NonPrinting => &mut marks.non_printing,
            Mark::ControlChars => &mut marks.control_chars,
        };
        *field = on;
        marks
    }
}

/// Writes `marks` onto `view` and, when the window is split, onto `other`.
///
/// The one function every row that changes a mark goes through, which is what
/// makes the tick beside the row describe the whole window rather than the pane
/// the reader happens to be in. Free rather than a method so a test can hand it
/// two views and no window.
fn set_marks(view: &mut EditorView, other: Option<&mut EditorView>, marks: Marks) {
    write_marks(view, marks);
    if let Some(other) = other {
        write_marks(other, marks);
    }
}

/// Writes `marks` onto one view.
fn write_marks(view: &mut EditorView, marks: Marks) {
    view.set_show_whitespace(marks.whitespace);
    view.set_show_eol(marks.eol);
    view.set_show_indent_guides(marks.indent_guides);
    view.set_show_non_printing(marks.non_printing);
    view.set_show_control_chars(marks.control_chars);
}

/// Gives a pane opened beside another one the marks the front one shows.
///
/// A view is built with every mark off, so a split made after a reader turned
/// Show Whitespace on would draw its new half without the marks while the pane
/// it was made from still showed them -- the same disagreement the five rows
/// are written to both views to prevent, arriving through the split instead of
/// through the menu. Free rather than a method, so a test can open a pair of
/// views the way [`State::ensure_split`] does without a window.
fn inherit_marks(front: &EditorView, opened: &mut EditorView) {
    write_marks(opened, Marks::of(front));
}

/// The smart highlight one pane lights, and the key it was built from.
///
/// Free rather than a method because a split asks it twice, once per pane, and
/// the two panes cannot lend each other a `&mut self`. The large-file box is
/// read inside `smart::key`, which folds it into the rules, so a document over
/// the ceiling answers an empty list without a second rule here.
/// The bracket pair one pane points at, or `None`.
///
/// Free for the reason [`State::refresh_smart`] is. A document over the ceiling keeps the
/// box's answer: the scan runs from the caret to its partner, and a partner
/// twenty thousand lines away is a pass nobody asked this frame for.
fn lit_brace(settings: &Settings, editor: &Editor) -> Option<(usize, usize)> {
    if editor.is_large() && !settings.allows_in_large(LargeFeature::Brace) {
        return None;
    }
    editor.matching_brace()
}

/// Flips one mark and writes the whole set to both panes.
///
/// The set is read from the view in front and written to both, which is what
/// keeps a split in one state: the row and the two screens agree after every
/// press, whatever either half was drawing before.
fn toggle_mark(view: &mut EditorView, other: Option<&mut EditorView>, mark: Mark) {
    set_marks(view, other, Marks::of(view).toggled(mark));
}

/// The two buttons a tab carries at its trailing edge.
///
/// Only the active tab draws them, so neither needs to name a tab: the strip
/// answers "the cross" or "the pin", and the document they act on is the one
/// already in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabButton {
    Close,
    Pin,
}

/// What the second and third presses of a click take.
///
/// A click on text has three granularities: one press takes a character, two a
/// unit, three a line. The unit is kept because the drag that usually follows a
/// double click pulls the selection out by the same amount -- dragging from a
/// word takes whole words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClickUnit {
    Word,
    Line,
}

/// Everything that lives for as long as the window does.
/// A scroll the window is gliding through instead of jumping to.
///
/// The pane is part of it: the wheel scrolls the pane under the pointer, and a
/// glide that outlived a click into the other pane would move the wrong one.
/// The tab is too -- a switch mid-glide would move the document that replaced
/// the one being scrolled.
struct ScrollGlide {
    glide: nn_shared::glide::Glide,
    /// False for the focused pane, true for the second one of a split.
    other: bool,
    /// The tab it started on, so a switch ends it instead of moving the new
    /// document to the old one's position.
    stamp: u64,
}

struct State {
    window: Arc<Window>,
    gpu: Gpu,
    tabs: Vec<Tab>,
    active: usize,
    /// The order the documents were last in front, which is the order both
    /// lists of them show.
    ///
    /// Told once a frame, from the tab the frame is drawn for, rather than by
    /// every command that can switch tabs: there are twenty of those and one
    /// place a frame starts, and a rule with twenty places to keep in step is a
    /// rule that is already out of step somewhere.
    mru: nn_shared::mru::Mru,
    /// Files being read on a worker thread, each with its first page on screen.
    ///
    /// A 50 MB file is 400 ms of the thread that draws, and 400 ms of a still
    /// picture of the document before it. The tab holds the first page while the
    /// thread reads the rest, and the swap happens in `poll_loads`.
    loading: Vec<nn_core::opening::Opening>,
    /// The commands the window has started, and what they printed.
    ///
    /// The terminal's channel, not a second one: a command run from the window
    /// now collects its output the way the terminal's does, and one
    /// implementation is what keeps the two sentences the same.
    running: nn_shared::runlog::Running,
    /// The tabs the peeker's rows stand for.
    ///
    /// A row of the peeker is not the tab of the same number: the rows are in
    /// the order the documents were last in front. Kept beside the peeker
    /// because the box stores what it draws and nothing else, and a row that
    /// answered its own number would switch to the wrong document exactly when
    /// the order mattered.
    peeker_tabs: Vec<usize>,
    view: EditorView,
    find: FindBar,
    /// The floating presentation of the same search.
    ///
    /// It draws the bar's state when the "Floating Search" preference is on, so
    /// the two are never out of step: one search, two ways to show it.
    find_dialog: FindDialog,
    tab_bar: TabBar,
    menu: MenuBar,
    toolbar: Toolbar,
    prompt: PromptBar,
    status: StatusBar,
    /// The Document List's docked panel.
    docs: DocumentPanel,
    results: ResultsPanel,
    history: ChangeHistory,
    charset: CharPanel,
    functions: FunctionList,
    /// The workspace panel: folder-as-workspace or one of the three projects.
    folder: FolderPanel,
    /// The panels plugins opened, one per slot the host handed out.
    ///
    /// Their placement is the dock's like every other panel's; what is here is
    /// the text, the title the strip wears and how far it is scrolled.
    plugin_panels: PluginPanels,
    /// The three project slots and which one the panel is showing.
    projects: Projects,
    /// Which panel the workspace column is showing.
    ///
    /// `None` is the folder-as-workspace tree, `Some(n)` is project `n`. One
    /// column, several sources: two docked panels would halve the width the
    /// text gets for no gain, since a user reads one tree at a time.
    workspace: Option<usize>,
    /// The user-defined languages this installation has.
    ///
    /// Loaded once at startup from `userDefineLang.xml` beside the settings,
    /// and replaced wholesale when a Notepad++ configuration is imported.
    langs: UdlSet,
    /// The per-language style tables, read from the `stylers.xml` the settings
    /// name.
    ///
    /// Loaded once at startup from `<config>/npp/<stem>.xml` and read again
    /// after the Style Configurator saves it or a `stylers.xml` is imported.
    /// A set that names nothing is every document's palette being the theme's,
    /// which is what a fresh install has.
    stylers: nn_core::stylers::Stylers,
    /// The WebAssembly plugins this installation has.
    ///
    /// Loaded once at startup from `plugins/` beside the settings. A plugin
    /// that fails to load is kept in the list's failures rather than dropped,
    /// so the log can say which file and why.
    plugins: Plugins,
    /// Whether `-noPlugin` turned the folder off for this run.
    ///
    /// Only the reload row reads it: the scan happens before this window has a
    /// menu, and a reload that read the folder would be the switch undone by one
    /// keystroke.
    no_plugins: bool,
    /// The accessibility adapter.
    ///
    /// Held for the life of the window: dropping it withdraws the tree from
    /// AT-SPI, which a screen reader reports as the application closing.
    a11y: accesskit_winit::Adapter,
    /// The signatures the open hint came from, kept between keystrokes: asking
    /// the document again is a copy of it, and the answer only changes when a
    /// declaration line does.
    declarations: nn_shared::hint::Declarations,
    /// The signature of the tree last sent.
    ///
    /// `None` means "send the next one whatever it says", which is what the
    /// initial-tree request and a reactivation both need.
    a11y_signature: Option<u64>,
    /// Whether a screen reader has asked for the tree and not gone away since.
    ///
    /// The adapter answers `update_if_active` by dropping the update when
    /// nothing is listening, but building the update copies the menu tree and
    /// the first 64 KiB of the document first: this says so before that work
    /// starts. Kept here rather than asked of the adapter because accesskit
    /// offers no such question.
    a11y_active: bool,
    /// Where a file dialog's answer is delivered from its thread.
    proxy: EventLoopProxy<UserEvent>,
    /// True while a portal dialog is open.
    ///
    /// The portal call blocks on its own thread, so without this a second Open
    /// would start a second dialog and the two answers would arrive in an order
    /// nothing tracks.
    portal_pending: bool,
    /// The bus name this process owns, when it is the single instance.
    ///
    /// `None` when another editor already had the name, when `--new-instance`
    /// was given, or when there is no session bus. Every use is guarded, so a
    /// standalone editor simply never signals anything.
    server: Option<nn_app::single::Server>,
    complete: CompletionPopup,
    /// Which completion mode the popup is serving, so a keystroke knows what to
    /// refilter against.
    completion_mode: CompletionMode,
    /// The signature of the call the caret is inside, when there is one.
    param_hint: ParamHint,
    /// The label that appears when the pointer rests on a toolbar button.
    ///
    /// It owns its own dwell timer, so the application only has to tell it what
    /// is under the pointer and when to wake up.
    tooltip: Tooltip,
    context: ContextMenu,
    /// The order the text area's popup menu shows, when a `contextMenu.xml`
    /// says so. `None` keeps the built-in order.
    context_layout: Option<Vec<String>>,
    peeker: DocumentPeeker,
    about: AboutBox,
    /// The question box: "Save changes?" and any other sentence a row has to
    /// ask before it acts.
    confirm: Confirm,
    /// Whether the pointer is on the About box's link.
    ///
    /// Tracked so the cursor is only changed when it crosses the link's edge:
    /// `set_cursor` is a round trip to the windowing system, and a pointer
    /// moving across a dialog would otherwise make one per motion event.
    link_hover: bool,
    prefs: Preferences,
    /// The plugin manager, closed until something opens it.
    plugin_list: PluginList,
    /// The toolbar customizer, closed until the preferences panel asks for it.
    toolbar_list: ToolbarList,
    /// The Generate dialog of the Tools menu: a text and its digest.
    hash_dialog: HashDialog,
    print: PrintPreview,
    styles: StyleConfigurator,
    /// The Define Your Language dialog, closed until the Language menu asks.
    udl: UdlDialog,
    shortcuts: Shortcuts,
    browser: Browser,
    /// Where the caret and the scroll were when incremental search opened.
    ///
    /// Escape puts them back, which is the whole point of the mode: a search you
    /// abandoned should leave the document where it found it.
    incremental_anchor: Option<(usize, usize, f32)>,
    /// The user's preferences, as last applied.
    settings: Settings,
    /// The loaded translation, kept so a sentence assembled here can be
    /// translated before it is drawn.
    ///
    /// The widgets keep their own: this copy is for the words only this file
    /// says, like the question a close asks. `None` is English.
    catalog: Option<Catalog>,
    /// Whether the document in front should be closed once it has been saved.
    ///
    /// A "Save" answer to the close question ends in a Save As prompt for an
    /// untitled buffer, and the save happens from the dialog's callback several
    /// events later -- so the intent has to be remembered across them. Cleared
    /// on every other path, so a cancelled Save As does not close the next file
    /// that is saved.
    close_after_save: bool,
    /// Set once a close has been refused because the snapshot could not be
    /// written, so the second press means what the first one warned about.
    close_warned: bool,
    /// What the desktop said about its colour scheme, when it said anything.
    ///
    /// `None` means no portal, no session bus, or a desktop with no preference.
    /// Kept here rather than read on demand because the answer arrives on a
    /// thread, and the theme has to be applied from the event loop.
    system_light: Option<bool>,
    renderer: Renderer,
    /// The room behind `Ctrl+Alt+K`, and the idle clock that opens it.
    playground: Playground,
    /// How many times the mode has been opened, which seeds its rooms.
    ///
    /// A counter rather than the clock alone: two visits in the same second
    /// would otherwise be the same room, and pressing the shortcut twice is
    /// exactly how a user finds that out.
    playground_visits: u64,
    modifiers: ModifiersState,
    dragging: bool,
    /// The selection the pointer picked up, where it picked it up, and whether
    /// it has moved far enough to be a carry rather than a click.
    ///
    /// Notepad++'s drag-and-drop: a press inside a selection carries it, and a
    /// release without moving collapses the selection as any click does. The
    /// text is held rather than re-read on the drop, so the edit cannot read a
    /// document its own first half has already changed.
    drag_carry: Option<(nn_shared::dragtext::Carry, (f64, f64), bool)>,
    /// Where the carried text would land, for the drop marker the view draws.
    drag_drop: Option<usize>,
    /// How many presses the press in progress is: one, two for a word, three
    /// for a line.
    click_count: u8,
    /// Where and when the last press landed, so the next one can tell whether
    /// it is a repeat of it or a new click.
    last_press: Option<(f64, f64, std::time::Instant)>,
    /// The unit a double or triple click selected, held for the drag that may
    /// follow it.
    unit_drag: Option<(ClickUnit, (usize, usize))>,
    /// True while the left button is held down on the minimap column.
    minimap_drag: bool,
    /// When a held rewrap may run: this long after the last resize step.
    wrap_hold_until: Option<std::time::Instant>,
    /// The glide in flight, if the window is moving to somewhere rather than
    /// jumping there.
    glide: Option<ScrollGlide>,
    /// The speed the wheel was turning at when it last moved, for the coast
    /// that follows a flick. Cleared whenever the glide is stopped.
    flick: Option<nn_shared::glide::Inertia>,
    /// The palette cross-fade in flight, from the colours on screen to the ones
    /// that were picked.
    theme_fade: Option<nn_shared::glide::Fade>,
    /// Whether a frame has been presented: the first one is drawn with whatever
    /// palette it starts on, not faded into from the default.
    painted: bool,
    /// The opacity the compositor was last told about, so the round trip
    /// happens on a change and not on every frame. `None` is "never told", which
    /// is what the first frame puts back: the write has to be made again once
    /// the window is the one on screen.
    opacity_applied: Option<u8>,
    /// Whether the whole settings path has run once. The two window rows are
    /// answered by a shortcut, and a shortcut taken before the first full pass
    /// would leave the localizations and the palette unread: it waits for the
    /// pass that startup makes.
    settings_applied: bool,
    /// The dropdown's own glide, 0 to 1, and whether a menu was open on the last
    /// frame so the opening can be told from it staying open.
    menu_glide: Option<nn_shared::glide::Glide>,
    menu_seen_open: bool,
    /// When the loop owes the window a frame it could not draw earlier.
    ///
    /// A surface that reports itself occluded hands back no image, and on a
    /// compositing desktop the report outlives the reason for it: the window is
    /// back in front, the focus is back, and the surface still says hidden until
    /// something makes it look again. Retrying at once would spin the loop while
    /// the window really is hidden, and not retrying at all leaves the last
    /// frame on screen until an unrelated event arrives -- which on an idle
    /// window is never. A deadline is the middle: one frame, shortly after.
    repaint_at: Option<std::time::Instant>,
    /// When the caret last turned over, and whether it is drawn now.
    ///
    /// The window's clock rather than the view's: every frame asks, and the two
    /// things that reset it are a keystroke and the deadline below.
    blink_at: std::time::Instant,
    caret_on: bool,
    /// How many of those frames in a row have gone by without one reaching the
    /// screen, so a window that stays hidden stops asking.
    repaint_tries: u8,
    /// When the window last regained the focus, so the key that made the switch
    /// can be told from the first key typed after it.
    focus_at: Option<std::time::Instant>,
    /// The composition an input method is showing, as the reader typed it.
    ///
    /// Kept by the window as well as by the view because they answer different
    /// questions: the view owns the shaped glyphs, and the window decides whether
    /// the composition may exist at all -- a modal taking the keyboard, the
    /// preference being turned off, and the playground all clear it. Never part
    /// of the document, and never on the undo stack.
    composition: Option<String>,
    /// Whether the platform has been told it may send input-method events.
    ///
    /// Remembered because `set_ime_allowed` is a round trip to the windowing
    /// system and the answer is the same on nearly every frame.
    ime_allowed: bool,
    /// The rectangle last handed to `set_ime_cursor_area`, so a frame that did
    /// not move the caret does not make that round trip again.
    ime_area: Option<(f32, f32, f32, f32)>,
    /// Whether the window is borderless full screen.
    full_screen: bool,
    /// Whether the window is pinned above every other one.
    ///
    /// Kept here as well as in the window because `set_window_level` has no
    /// getter: without a copy the row could only ever turn the pin on.
    always_on_top: bool,
    /// Last known cursor position in physical pixels.
    cursor: (f64, f64),
    /// Opened lazily: on a headless or clipboard-less system this stays `None`
    /// and the editor simply has no clipboard rather than failing to start.
    clipboard: Option<arboard::Clipboard>,
    /// The recent file list and the tabs to restore on the next launch.
    session: Session,
    /// Whether this run leaves the session file alone.
    ///
    /// `-nosession` means neither reading it nor writing it: a run that opened
    /// somebody else's tabs and then replaced their session with its own is the
    /// surprise the switch exists to prevent, and the file is written on exit
    /// unless this is false.
    no_session: bool,
    /// Where a column block started, while one is being dragged out.
    block_anchor: Option<(usize, usize)>,
    /// The caret position "Begin/End Select" remembers.
    ///
    /// Notepad++'s version is a two-press command: the first press drops a marker,
    /// the second selects from it to wherever the caret has got to. Keeping the
    /// marker here rather than in the editor means an ordinary click or arrow key
    /// can clear it, which is what makes the mode feel like a mode.
    select_anchor: Option<usize>,
    /// Whether a plain drag selects a rectangle.
    ///
    /// Column mode is a sticky toggle in Notepad++ (Alt+C), not a modifier you
    /// hold, so it has to outlive the drag it was turned on for.
    column_mode: bool,
    /// Which hit in the results panel "Next Search Result" last went to.
    ///
    /// `None` before the first step, so the first press starts at the top rather
    /// than at whatever index zero happens to mean.
    result_cursor: Option<usize>,
    /// The digest a "Generate from files..." prompt is waiting to compute.
    ///
    /// The prompt answers with a path, and the path alone does not say which of
    /// the four digests to use, so the choice is parked here while the field is
    /// open.
    pending_hash: Option<nn_core::hash::Hash>,
    /// The macro the "play which" prompt named, while the count prompt is open.
    ///
    /// `None` is "not chosen yet", which is why it is not a `Which` on its own:
    /// `Which::Recording` is a choice, and the two have to be told apart.
    pending_macro: Option<Which>,
    /// The replace in files waiting on its confirmation, with the words the
    /// question was asked in: the count is answered on one click and the write
    /// happens on the next.
    ///
    /// The writes are where the walk leaves the new text of a file a tab holds:
    /// the tab's unsaved text is what was matched, so the answer goes back into
    /// the tab rather than onto the disk behind it.
    pending_replace: Option<(FindInFiles, String, String, nn_shared::buffers::Writes)>,
    /// Whether the question on screen is Save All's, which is answered on the
    /// next press rather than now.
    pending_save_all: bool,
    /// The files that changed on disk and have not been answered about yet.
    ///
    /// One question at a time, in the order the poll met them: a second box would
    /// be a second thing to answer, and the paths name tabs that a click could
    /// have moved. Kept by path rather than by index for that reason.
    pending_reloads: std::collections::VecDeque<std::path::PathBuf>,
    /// The file the question on screen is about.
    reload_pending: Option<std::path::PathBuf>,
    /// The questions `Close All` still has to ask.
    ///
    /// The queue and the two lists the answers build are
    /// `nn_shared::closeall`'s, so both front-ends ask the same questions in the
    /// same order and a `Yes to All` means the same thing in each.
    close_all_pending: Option<nn_shared::closeall::Pending>,
    /// The ghost typing this launch asked for, until the last character arrives.
    ///
    /// The typist is `nn_shared::ghost`'s, so the terminal types at the same rate
    /// and this side only owns the frame clock.
    ghost: Option<nn_shared::ghost::Typist>,
    /// When the last frame of it was drawn, for the step the next one takes.
    ghost_at: std::time::Instant,
    /// Whether the About box's Easter egg is allowed, read once.
    ///
    /// The manual's `noEasterEggs.xml`. Read at start-up rather than on the
    /// press: a configuration directory does not appear and vanish while the
    /// window is up, and one answer per run is one `stat`.
    eggs: bool,
    /// The program's own update: the release feed, the download and the swap.
    ///
    /// One for the process rather than one per document: there is one program
    /// installed, whichever tab has the caret.
    updates: nn_shared::update::Flow,
    /// The theme row the pointer is on, when a menu is previewing one.
    ///
    /// `Some` while a `Settings > Theme` row is under the highlight: the screen
    /// is drawn in that palette and the settings still name the recorded one, so
    /// leaving the row or closing the menu puts the reader back where they were.
    theme_preview: Option<usize>,
    /// Whether the question on screen is the updater's.
    ///
    /// The updater borrows the Confirm box and the About sheet rather than
    /// building a third dialog, so a keystroke has to be told which of the
    /// things that box is asking about it is answering.
    pending_update: bool,
    /// Whether the updater's box should stay up while the job reports.
    ///
    /// A check the user asked for keeps its box through every phase, including
    /// the failures; the automatic one opens a box only when there is a newer
    /// version to offer, because a program that opens a dialog to say it is
    /// current is a program people learn to dismiss without reading.
    update_box: bool,
    /// The last few things put on the clipboard, newest first.
    ///
    /// A ring rather than a full history: the point is to recover the thing you
    /// copied two copies ago, and a list long enough to need scrolling would be a
    /// worse way to find it than the file it came from. The ring and its rule live
    /// in `nn_shared::clipboard`, because the terminal keeps the same list.
    clipboard_history: nn_shared::clipboard::History,
    /// The words this machine has been taught, read at startup and written after
    /// a save. `None` when the configuration directory cannot be found, which is
    /// the state before there was a store at all.
    vocabulary: nn_shared::vocabulary::Vocabulary,
    /// The API files a language's names come from, read once.
    ///
    /// Read at startup rather than at the first completion because a folder of
    /// thirty-four small XML files is a few milliseconds once and a stall in the
    /// middle of typing otherwise. The shipped folder is `None`: those files are
    /// Notepad++'s and are not redistributed with this editor, so the reader's
    /// own `autoCompletion` folder is the only one read.
    apis: nn_core::api::ApiSet,
    /// The `functionList` folder, read once at start.
    ///
    /// A definition file is per language and the folder is the configuration's
    /// own, so there is no preference row and nothing in the session: a reader
    /// drops a file in, or imports a Notepad++ configuration, and the panel
    /// answers with it. Read once rather than per frame because it is a folder
    /// of files, and the panel asks it on every edit.
    function_lists: nn_core::functionlist::FunctionLists,
    /// The recorded keystrokes, if any.
    recorder: Macro,
    /// The `(tab, revision)` the function list was last scanned at, so a frame
    /// that only moved the caret does not rescan the file. The tab is part of
    /// the key because two documents can sit at the same revision.
    symbols_key: (usize, u64),
    /// The unfocused pane, when the window is split.
    other: Option<Pane>,
    /// True when the focused pane is the second one on screen.
    ///
    /// `self` always names the focused pane, because everything that edits a
    /// document talks about `self.tabs` and `self.view`. Focus still has to be
    /// able to move without moving the documents with it — clicking the right
    /// view in Notepad++ leaves both files where they are — so the geometry
    /// remembers which rectangle the focused pane occupies, and this is that
    /// memory. [`State::pane_rects`] and the renderer both read it, which is what
    /// keeps a click and the pixel under it in agreement.
    focused_second: bool,
    /// How the window is split.
    split: Split,
    /// Where the divider sits, as a fraction of the pane area.
    ratio: f32,
    /// True while the left button is held down on the divider.
    divider_drag: bool,
    /// Where the five panels were placed this frame.
    ///
    /// Kept rather than recomputed by each hit test: a click, a scroll and a
    /// right click all have to agree with the frame the reader is looking at,
    /// and three answers from three recomputations is how a press lands in the
    /// panel next to the one it was aimed at.
    docked: layout::Docked,
    /// The panel chrome a press started a drag on, and where it started.
    ///
    /// A title bar drags the panel to another edge or off the window; a splitter
    /// drag makes it thicker. Both write the settings when the button comes up,
    /// once per gesture rather than once per pixel.
    /// When each panel that has just appeared started its slide, and which
    /// panels were on screen at the last frame.
    ///
    /// Watched rather than called: a panel's open state lives in the panel, so
    /// the one place that knows a panel has appeared is the difference between
    /// two frames of `panel_shown`.
    /// The wash on each pane by position: 0 for the pane with the caret, a
    /// fraction towards the page colour for the other one, and both moving when
    /// the focus changes sides.
    pane_washes: (f32, f32),
    /// The handover in flight: where each pane's wash started, where it is going,
    /// and when it began.
    pane_fade: Option<(f32, f32, f32, f32, std::time::Instant)>,
    panel_slides: Vec<(Panel, std::time::Instant)>,
    /// The page that is turning: when it started, and which way it goes.
    ///
    /// A page turn is not a glide: the view jumps to the new page on the frame
    /// the key arrives, and what moves is the page that was there, folding away
    /// over the new one.
    page_turn: Option<(std::time::Instant, f32)>,
    panels_shown: Vec<Panel>,
    dock_drag: Option<DockDrag>,
    /// What the pointer was over when the drag began: the panel's thickness on
    /// its edge, and where the pointer was.
    dock_grab: (f32, f64, f64),
    /// The tab a left press landed on, and the point it landed at.
    ///
    /// A press becomes a drag only once the pointer has moved
    /// [`TAB_DRAG_SLOP`] pixels, so the click that selects a tab cannot move it
    /// into the other view by mistake.
    tab_press: Option<(usize, f64, f64)>,
    /// The tab being dragged into the other view, if any.
    tab_drag: Option<usize>,
    /// The `(tab, key)` the smart highlight was last built for.
    ///
    /// Building it copies the whole document to search it, so a caret move
    /// inside the same word — which is most arrow-key navigation — must not
    /// pay for it. What the key holds is `nn_shared::smart`'s answer, so the
    /// rows that change the rules cannot leave a stale highlight behind.
    smart_key: (usize, nn_shared::smart::Key),
    /// Which window furniture is drawn.
    ///
    /// Distraction-free mode is a policy about the same window rather than a
    /// second window, so it is one value the renderer reads rather than a flag
    /// consulted at each of a dozen call sites.
    chrome: Chrome,
    /// How big the window furniture is drawn.
    ///
    /// The menu bar, the toolbar, the tab strip, the status bar and the panels
    /// are built once with these metrics, and rebuilding them is the only way a
    /// label changes size: a widget shapes its text when it is made. Which is why
    /// the density is read here, once, rather than asked for at each draw.
    ui: UiMetrics,
    /// When the unsaved buffers were last written to the snapshot directory.
    ///
    /// A timestamp rather than a deadline: the interval can change under it when
    /// the user edits the preference, and comparing an elapsed time against the
    /// current interval needs no bookkeeping when that happens.
    last_snapshot: std::time::Instant,
    /// What each pane's change-history strip was built from, so a frame that
    /// changed nothing does not build it again.
    margin_key: [Option<(usize, usize, usize, u64)>; 2],
    /// The dirty buffers as the last tick left them: path and revision each.
    ///
    /// Compared before a tick writes anything, so an autosave over a document
    /// nobody has touched costs a walk of the tab list rather than a copy and a
    /// rewrite of every dirty buffer.
    snapshot_key: Vec<(Option<PathBuf>, u64)>,
    /// Writes the periodic snapshots on a thread of its own.
    ///
    /// The tick used to write and fsync every dirty buffer on the frame thread:
    /// 130 ms of a 200 MB buffer, every few seconds, while the reader typed in
    /// front of it. The close paths still write synchronously -- a close has to
    /// know whether the work is safe before it happens -- but the tick does not.
    snapshot_writer: nn_shared::snapshot::SnapshotWriter,
    /// Whether the language and font-script warnings are still waiting for the
    /// document to be on screen before they are said.
    reports_pending: bool,
}

impl State {
    /// Rebuilds the other pane's tab strip, if there is one.
    fn sync_other_tabs(&mut self) {
        if let Some(other) = &mut self.other {
            other.sync_tabs(self.settings.tab_label_length);
        }
    }

    /// Whether a pane holds nothing but a pristine untitled buffer.
    ///
    /// A split has to start with a document in each pane, because every
    /// invariant in this file assumes `tabs` is non-empty. That placeholder is
    /// dropped the moment a real tab arrives, so a split does not leave an empty
    /// tab behind for the user to close.
    fn is_placeholder(pane: &Pane) -> bool {
        pane.tabs.len() == 1
            && pane.tabs[0].editor.doc.path().is_none()
            && !pane.tabs[0].editor.doc.is_dirty()
            && pane.tabs[0].editor.doc.len_chars() == 0
    }

    /// Applies `settings` to one view.
    ///
    /// A free function rather than a method because it has to run on either
    /// pane: the focused one lives in `self.view`, the other in `self.other`.
    fn apply_view_settings(
        view: &mut EditorView,
        font_system: &mut cosmic_text::FontSystem,
        settings: &Settings,
        scale: f32,
    ) {
        // The palette is not set here: `apply_theme` owns it, so that a swap can
        // cross-fade instead of being painted in one frame by a helper that did
        // not know a fade was coming. A new pane is given its theme by its
        // constructor; an existing one by the caller.
        // The text follows the display as well as the furniture: a 4K screen that
        // doubled the menu bar and left the document at fifteen pixels would be
        // the same complaint in a different place. The preference stays what it
        // always was, a size in pixels at scale 1, so the number a user typed is
        // the number the dialog still shows.
        view.set_font_size(font_system, (settings.font_size * scale).round());
        // The face the settings name, or the alias. A name this machine has not
        // got is answered with the alias and a sentence, not a refusal.
        view.set_family(font_system, settings.font_family.as_deref());
        view.set_ligatures(settings.ligatures);
        view.set_tab_width(settings.tab_width);
        view.set_wrap_default(settings.wrap);
        view.set_current_line(settings.current_line);
        view.set_edges(settings.edges(), settings.edge_background);
        view.set_show_change_history(settings.change_history);
        view.set_frame_width(f32::from(settings.frame_width));
        view.set_caret(settings.caret);
        view.set_scale(scale);
        view.minimap_mut().set_enabled(settings.minimap);
        // The backdrop is one of the visual effects, so the master has to be on
        // as well as the row: a reader who wants the plain page has both.
        view.set_backdrop(settings.visual_effects && settings.backdrop);
        view.set_grain(settings.visual_effects && settings.grain);
        view.set_caret_glow(settings.visual_effects && settings.caret_glow);
        view.set_crt(settings.visual_effects && settings.crt);
        // The keystroke effects hang off their own master, and each of the three
        // off a switch of its own inside it.
        view.set_sfx(
            settings.sfx && settings.sfx_ripple,
            settings.sfx && settings.sfx_sparks,
            settings.sfx && settings.sfx_wick,
        );
    }

    /// Builds a pane whose view matches the focused one's settings.
    ///
    /// The two panes are two views on the same preferences: a split that showed
    /// the light theme on one side and the dark one on the other would be a bug,
    /// not a feature.
    fn new_pane(&mut self) -> Pane {
        let settings = self.settings.clone();
        let theme = self.view.theme();
        let mut view = EditorView::new(self.renderer.font_system(), theme);
        Self::apply_view_settings(
            &mut view,
            self.renderer.font_system(),
            &settings,
            self.ui.scale(),
        );
        let mut tab_bar = TabBar::new(
            self.ui.metrics(),
            cosmic_text::Family::Monospace,
            view.char_width(),
        );
        tab_bar.set_layout(settings.tab_layout);
        Pane {
            tabs: vec![blank_tab(&settings, &self.langs)],
            active: 0,
            view,
            tab_bar,
            smart_key: (usize::MAX, nn_shared::smart::Key::default()),
        }
    }

    /// Creates the second pane if there is not one already.
    fn ensure_split(&mut self) {
        if self.other.is_some() {
            return;
        }
        let mut pane = self.new_pane();
        // The half that just appeared shows what the half beside it shows, so the
        // row and the two screens agree from the first frame rather than from the
        // next press of a mark.
        inherit_marks(&self.view, &mut pane.view);
        self.other = Some(pane);
        if self.split == Split::None {
            self.split = Split::Vertical;
        }
        self.resize_view();
    }

    /// Splits the window in `split`, or flips an existing split to it.
    fn split_window(&mut self, split: Split) {
        self.ensure_split();
        self.split = split;
        self.resize_view();
        self.window.request_redraw();
    }

    /// Turns the split a quarter turn, keeping the divider where it is.
    ///
    /// The ratio is a fraction of the window, so it survives the turn unchanged:
    /// a divider two thirds of the way across becomes one two thirds of the way
    /// down, which is where a user who dragged it there is looking for it.
    fn rotate_split(&mut self) {
        if !self.split.is_split() || self.other.is_none() {
            return;
        }
        self.split = self.split.flipped();
        self.resize_view();
        self.window.request_redraw();
    }

    /// Swaps the focused pane with the other one.
    ///
    /// The four fields are swapped rather than the two panes being addressed
    /// through an index, because the rest of this file talks about `self.tabs`
    /// and `self.view` and has no idea that a second pane exists. Flipping
    /// [`State::focused_second`] with them is what makes the swap a move of the
    /// focus rather than a move of the documents: the two panes change sides in
    /// the fields and the geometry changes sides with them, so what the user sees
    /// is the same two files in the same two places with the other one active.
    fn swap_panes(&mut self) {
        let Some(mut other) = self.other.take() else {
            return;
        };
        std::mem::swap(&mut self.tabs, &mut other.tabs);
        std::mem::swap(&mut self.active, &mut other.active);
        std::mem::swap(&mut self.view, &mut other.view);
        std::mem::swap(&mut self.tab_bar, &mut other.tab_bar);
        self.other = Some(other);
        self.focused_second = !self.focused_second;
        // Each view is now drawing the document the other one drew, so every
        // mark they hold points at the wrong text. The focused view is given
        // its own back by the `after_tab_change` the callers run.
        self.forget_marks();
    }

    /// Drops the marks that name positions in a document, in both views.
    ///
    /// The search matches, the current match, the bracket pair and the smart
    /// occurrences are byte ranges into the text a view was drawing, so they
    /// cannot survive a view being pointed at another document. The cache key
    /// is cleared with them: it is what makes `refresh_smart` cheap, and a key
    /// that outlived its ranges would skip the recompute that puts the focused
    /// view's own highlight back.
    fn forget_marks(&mut self) {
        self.view.forget_marks();
        if let Some(other) = &mut self.other {
            other.view.forget_marks();
            other.smart_key = (usize::MAX, nn_shared::smart::Key::default());
        }
        self.smart_key = (usize::MAX, nn_shared::smart::Key::default());
    }

    /// Makes the other pane the focused one.
    fn focus_other(&mut self) {
        if self.other.is_none() {
            return;
        }
        self.swap_panes();
        self.after_tab_change();
    }

    /// Moves the active tab into the other pane, creating the split if needed.
    fn move_to_other(&mut self) {
        let active = self.active;
        self.move_tab_to_other(active);
    }

    /// Moves tab `index` of the focused pane into the other one.
    ///
    /// `index` is an index into `self.tabs`, so a drag that started on a tab
    /// which has since been closed moves whatever is now at that position; the
    /// caller passes the index it recorded on the press, and a stale one is
    /// clamped rather than panicking.
    fn move_tab_to_other(&mut self, index: usize) {
        self.ensure_split();
        if index >= self.tabs.len() {
            return;
        }
        let Some(other) = &mut self.other else {
            return;
        };
        if Self::is_placeholder(other) {
            other.tabs.clear();
        }
        let tab = self.tabs.remove(index);
        other.tabs.push(tab);
        other.active = other.tabs.len() - 1;
        // A view that gives away its last document goes away itself, the way it
        // does when that document is closed: Notepad++ returns to a single
        // window instead of leaving an empty pane behind, and dragging the only
        // tab out of a view is the way to get rid of that view.
        let emptied = self.tabs.is_empty();
        if !emptied && self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        // The focus follows the document, which is what Notepad++ does: the
        // point of moving a tab is to go on working on it over there.
        self.swap_panes();
        if emptied {
            // The pane that received the tab is the focused one now, and it is
            // the only one left: the emptied pane has nothing to draw.
            self.other = None;
            self.split = Split::None;
            self.focused_second = false;
        }
        self.after_tab_change();
        if emptied {
            // The surviving view now owns the whole window, so it has to be
            // widened from the rectangle it had on one side of the divider.
            self.resize_view();
        }
        self.sync_other_tabs();
        self.window.request_redraw();
    }

    /// Slides the dragged tab to whichever slot the pointer is over.
    ///
    /// Reordering is live rather than decided on the drop: the strip is the only
    /// feedback the gesture has, and a tab that jumps into place on release has
    /// to be aimed at rather than pushed. Moving the tab under the pointer leaves
    /// the pointer over that same tab afterwards, so the row cannot flicker
    /// between two positions -- which is why the plain hit test is enough here
    /// and no half-way threshold is needed.
    fn drag_tab_to(&mut self, x: f32, y: f32) {
        let Some(from) = self.tab_drag else {
            return;
        };
        if from >= self.tabs.len() {
            return;
        }
        let target = self
            .tab_at(x as f64, y as f64)
            .or_else(|| self.past_strip_end(x, y));
        let Some(to) = target else {
            return;
        };
        if to == from || to >= self.tabs.len() {
            return;
        }
        nn_app::tabbar::move_tab(&mut self.tabs, from, to);
        // The document did not change, only where its tab sits, so the index
        // follows the tab and nothing is reloaded.
        self.active = to;
        self.tab_drag = Some(to);
        self.tab_press = Some((to, x as f64, y as f64));
        self.sync_tabs();
        self.sync_other_tabs();
        self.window.request_redraw();
    }

    /// The last tab, for a pointer dragged past the end of the row.
    ///
    /// [`Self::tab_at`] answers nothing over the empty space beyond the last tab,
    /// so without this a tab dragged to the end would stop one place short. The
    /// pane's own rectangle is checked first: a drag heading for the other view
    /// must not slide along this one on the way.
    fn past_strip_end(&self, x: f32, y: f32) -> Option<usize> {
        if self.tab_bar.layout().is_vertical() {
            return None;
        }
        let (first, _) = self.pane_rects();
        if !first.contains(x, y) || y >= self.strip_band().1 {
            return None;
        }
        self.tab_bar.reorder_end(x, y, self.ui.line_height)
    }

    /// Finishes a tab drag.
    ///
    /// A tab released over the other view moves there. Released inside its own
    /// strip it stays where the drag left it, which is Notepad++'s behaviour: the
    /// reorder is the gesture, and the drop only has to decide between the strip
    /// and the pane beside it.
    fn drop_tab(&mut self) {
        let dragged = self.tab_drag.take();
        self.tab_press = None;
        let Some(index) = dragged else {
            return;
        };
        let Some(second) = self.pane_rects().1 else {
            return;
        };
        if !second.contains(self.cursor.0 as f32, self.cursor.1 as f32) {
            return;
        }
        self.move_tab_to_other(index);
    }

    /// Puts the active document in the other pane as a clone.
    ///
    /// Notepad++ puts one buffer in both views: type in either and the other
    /// follows. This editor has one `Document` per tab, so the clone is a second
    /// document that joins the source's *group*, and the group is what keeps the
    /// text equal — see [`State::sync_clones`], which runs before every frame.
    ///
    /// The clone starts at the source's caret rather than at the top, because
    /// the reason to clone is to watch two places in one file at once: a second
    /// view parked at line 1 would have to be scrolled before it was useful.
    fn clone_to_other(&mut self) {
        self.ensure_split();
        let doc = self.tab().editor.doc.clone();
        let caret = self.tab().editor.caret();
        let group = self.tab().group;
        let Some(other) = &mut self.other else {
            return;
        };
        if Self::is_placeholder(other) {
            other.tabs.clear();
        }
        let mut tab = Tab::new(doc, &self.langs);
        tab.group = group;
        // A clone is another view of one document, and a document reads one way:
        // a Hebrew file cloned into the other pane must not come out mirrored on
        // one side and not the other.
        tab.direction = self.tabs[self.active].direction;
        tab.direction_chosen = self.tabs[self.active].direction_chosen;
        tab.editor.set_caret(caret);
        other.tabs.push(tab);
        other.active = other.tabs.len() - 1;
        self.sync_other_tabs();
        self.window.request_redraw();
    }

    /// Clears the unsaved marker on every tab of `group`.
    ///
    /// Called after a save: the twins hold the text that was just written, so
    /// none of them differs from the file any more.
    fn clear_group_dirty(&mut self, group: u64) {
        // The save point moves with the pencil: the steps the stack holds now are
        // the ones the file holds, which is what turns a bar from orange to green
        // and what a later undo reads as a revert. A twin shares the file, so it
        // takes the same depth even though its own stack is empty.
        for index in 0..self.tabs.len() {
            if self.tabs[index].group == group {
                self.tabs[index].editor.doc.set_dirty(false);
                self.tabs[index].saved_depth = self.tabs[index].editor.history().len();
            }
        }
        if let Some(other) = &mut self.other {
            for index in 0..other.tabs.len() {
                if other.tabs[index].group == group {
                    other.tabs[index].editor.doc.set_dirty(false);
                    other.tabs[index].saved_depth = other.tabs[index].editor.history().len();
                }
            }
        }
    }

    /// The tab at `(second, index)`, in whichever pane that is.
    ///
    /// Two panes, addressed by a flag rather than by an enum because the caller
    /// has already decided: the scans that use this walk both panes in one pass.
    fn pane_tab(&mut self, second: bool, index: usize) -> &mut Tab {
        if second {
            &mut self.other.as_mut().expect("the second pane").tabs[index]
        } else {
            &mut self.tabs[index]
        }
    }

    /// Brings the other clones of a changed document up to date.
    ///
    /// The one place that makes a clone a clone. Each tab carries the revision
    /// of its document as of the last frame; a tab whose revision moved has
    /// changed, and every other tab in its group is given its text, its dirty
    /// marker and a fresh highlight before the frame that would show the
    /// difference is drawn.
    ///
    /// Three things are deliberately *not* shared, and each is a visible
    /// difference from Notepad++ worth knowing:
    ///
    /// - the caret: each view keeps its own, clamped to the new text, which is
    ///   what lets one view watch the top of a file and the other the bottom;
    /// - the undo history: the target's is dropped, because its ranges describe
    ///   text that has just been replaced and replaying one would cut at an
    ///   offset that may be past the end. Undo keeps working in the view the
    ///   user last typed in, which is the view they are looking at;
    /// - the scroll position: the target keeps its own, so cloning does not drag
    ///   the other view along.
    ///
    /// The cost is a copy of the text per edit, paid only while a group has more
    /// than one member.
    fn sync_clones(&mut self) {
        // (second pane?, index, group, revision, stamp), read once so the
        // decision below needs no borrow of a tab.
        let mut members: Vec<(bool, usize, u64, u64, u64)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                (
                    false,
                    index,
                    tab.group,
                    tab.editor.doc.revision(),
                    tab.mirror_rev,
                )
            })
            .collect();
        if let Some(other) = &self.other {
            members.extend(other.tabs.iter().enumerate().map(|(index, tab)| {
                (
                    true,
                    index,
                    tab.group,
                    tab.editor.doc.revision(),
                    tab.mirror_rev,
                )
            }));
        }
        let mut groups: Vec<u64> = Vec::new();
        for (_, _, group, _, _) in &members {
            let shared = members.iter().filter(|member| member.2 == *group).count() > 1;
            if shared && !groups.contains(group) {
                groups.push(*group);
            }
        }
        for group in groups {
            let in_group: Vec<(bool, usize, u64, u64, u64)> = members
                .iter()
                .filter(|member| member.2 == group)
                .copied()
                .collect();
            // At most one member moves between two frames: a keystroke edits one
            // document. If two ever did, the first would win, and the loser's
            // text would be overwritten — which is the same answer as editing a
            // shared buffer from two windows at once.
            let Some(source) = in_group.iter().find(|member| member.3 != member.4) else {
                continue;
            };
            let (source_second, source_index) = (source.0, source.1);
            // Cloned, not borrowed: the loop below needs the other pane
            // mutably, and a `Rope` clone shares its chunks. The clone carries
            // the twin's style bytes as well as its text, so a keystroke in one
            // view costs the other a memcpy rather than a re-lex of the file.
            let source_doc = self
                .pane_tab(source_second, source_index)
                .editor
                .doc
                .clone();
            for (second, index, _, _, _) in &in_group {
                if *second == source_second && *index == source_index {
                    continue;
                }
                let target = self.pane_tab(*second, *index);
                target.editor.adopt(&source_doc);
                // Fold levels came across too, so the folder's marks are
                // already right; only the scroll needs bringing back in line.
                target.editor.ensure_caret_visible();
            }
            // Every member is stamped, not just the targets: the source's own
            // stamp has to move too, or it would look changed again next frame.
            for (second, index, _, _, _) in &in_group {
                let tab = self.pane_tab(*second, *index);
                tab.mirror_rev = tab.editor.doc.revision();
            }
        }
    }

    /// Merges the other pane's tabs back into this one and drops the split.
    fn unsplit(&mut self) {
        let Some(mut other) = self.other.take() else {
            self.split = Split::None;
            return;
        };
        if Self::is_placeholder(&other) {
            other.tabs.clear();
        }
        self.tabs.append(&mut other.tabs);
        self.split = Split::None;
        self.after_tab_change();
        self.resize_view();
    }

    /// The height of the menu bar as the renderer will lay it out this frame.
    ///
    /// Every one of these accessors exists because the chrome policy can hide a
    /// bar, and a hit test that used the bar's nominal height while the renderer
    /// used zero would put the click in the wrong place. Reading the policy in
    /// one place and the geometry in another is how that happens, so both are
    /// read here.
    fn menu_height(&self) -> f32 {
        let line_height = self.ui.line_height;
        if self.chrome.shows_menu(self.cursor.1 as f32, line_height) {
            self.menu.height(line_height)
        } else {
            0.0
        }
    }

    /// The height of the toolbar as the renderer will lay it out this frame.
    fn toolbar_height(&self) -> f32 {
        if self.chrome.shows_toolbar() {
            self.toolbar.height(self.ui.line_height)
        } else {
            0.0
        }
    }

    /// The height of the tab strip as the renderer will lay it out this frame.
    fn tab_height(&self) -> f32 {
        if self.chrome.shows_tabs() {
            self.tab_bar.height(self.ui.line_height)
        } else {
            0.0
        }
    }

    /// The height of the status bar as the renderer will lay it out this frame.
    fn status_height(&self) -> f32 {
        if self.chrome.shows_status() {
            self.status.height(self.ui.line_height)
        } else {
            0.0
        }
    }





    /// The blank margin on each side of the text column, in pixels.
    fn column_inset(&self) -> f32 {
        self.chrome
            .inset(self.gpu.config.width as f32, self.view.char_width())
    }

    /// The pane area as `(left, top, width, height)`.
    ///
    /// The same arithmetic the renderer does, so a click lands in the pane the
    /// user sees under the cursor. Both call `layout::panes`, which is the only
    /// place the split geometry is written down.
    fn pane_area(&self) -> (f32, f32, f32, f32) {
        // The editor area is what the dock left of the window, and the find bar
        // is the band at its bottom: the same division the renderer draws, read
        // rather than repeated.
        let area = self.docked.editor;
        let bar = self.find.height(
            self.gpu.config.width as f32,
            self.ui.line_height,
            self.view.padding(),
        );
        let inset = self.column_inset();
        (
            area.x + inset,
            area.y,
            (area.width - 2.0 * inset).max(1.0),
            (area.height - bar).max(1.0),
        )
    }

    /// The rectangle each pane occupies, in window pixels.
    fn pane_rects(&self) -> (Rect, Option<Rect>) {
        let (left, top, width, height) = self.pane_area();
        let (first, second) = layout::panes(self.split, left, top, width, height, self.ratio);
        // The vertical tab strip lives inside the pane it belongs to, so the
        // text starts to the right of it. Inset here rather than in the renderer
        // alone, because this is what decides which pane a click landed in: a
        // click in the column would otherwise be treated as a click on the text
        // underneath it.
        let column = self.tab_column();
        let first = layout::inset_left(first, column);
        let second = second.map(|rect| layout::inset_left(rect, column));
        layout::by_focus(first, second, self.focused_second)
    }

    /// The width of the vertical tab column, or zero when the strip is a row.
    fn tab_column(&self) -> f32 {
        if self.chrome.shows_tabs() {
            self.tab_bar.width()
        } else {
            0.0
        }
    }

    /// The band the focused pane's tab strip occupies, as `(top, bottom)`.
    ///
    /// The strip is drawn along the top edge of its own pane, so the two strips
    /// only share a height while the panes are side by side. Reading the band
    /// from the window's top instead is what made every click on the lower strip
    /// of a top-and-bottom split fall on nothing.
    fn strip_band(&self) -> (f32, f32) {
        let top = self.pane_rects().0.y;
        (top, top + self.tab_height())
    }

    /// The tab under the pointer, in whichever arrangement is in use.
    ///
    /// The horizontal strip is a band below the toolbar; the vertical column is
    /// the left edge of each pane. Both are derived from the same geometry the
    /// renderer draws with, so a click cannot land on a tab that is not there.
    fn tab_at(&self, x: f64, y: f64) -> Option<usize> {
        let line_height = self.ui.line_height;
        let (x, y) = (x as f32, y as f32);
        if self.tab_bar.layout().is_vertical() {
            let column = self.tab_column();
            if column <= 0.0 {
                return None;
            }
            let (first, second) = self.pane_rects();
            for rect in [Some(first), second].into_iter().flatten() {
                if x >= rect.x - column && x < rect.x && y >= rect.y && y < rect.y + rect.height {
                    return self.tab_bar.tab_at(x, y, line_height);
                }
            }
            return None;
        }
        let (top, bottom) = self.strip_band();
        if y < top || y >= bottom {
            return None;
        }
        self.tab_bar.tab_at(x, y, line_height)
    }

    /// Which scroll arrow of the tab strip the pointer is on, if either.
    ///
    /// `-1` is the left arrow, `1` the right. The column layout never scrolls --
    /// a column is as tall as its tabs, and vertical space is what a split gives
    /// up last -- so only the horizontal strip answers here.
    fn tab_arrow_at(&self, x: f64, y: f64) -> Option<i32> {
        if self.tab_bar.layout().is_vertical() {
            return None;
        }
        let (top, bottom) = self.strip_band();
        let (x, y) = (x as f32, y as f32);
        if y < top || y >= bottom {
            return None;
        }
        self.tab_bar.arrow_at(x, y, self.ui.line_height)
    }

    /// The close or pin button under the pointer, if any.
    ///
    /// Both buttons belong to the active tab, so neither carries an index: the
    /// strip only draws them on the tab you are already looking at, which is
    /// Notepad++'s default. The band guards mirror [`Self::tab_at`] so a click
    /// on the toolbar above cannot be read as a click on a tab's cross.
    fn tab_button_at(&self, x: f64, y: f64) -> Option<TabButton> {
        let line_height = self.ui.line_height;
        let (x, y) = (x as f32, y as f32);
        if self.tab_bar.layout().is_vertical() {
            let column = self.tab_column();
            if column <= 0.0 {
                return None;
            }
            let (first, second) = self.pane_rects();
            for rect in [Some(first), second].into_iter().flatten() {
                if x >= rect.x - column && x < rect.x && y >= rect.y && y < rect.y + rect.height {
                    return self.tab_button_in(x, y, line_height);
                }
            }
            return None;
        }
        let (top, bottom) = self.strip_band();
        if y < top || y >= bottom {
            return None;
        }
        self.tab_button_in(x, y, line_height)
    }

    /// Which of the two buttons the point is on, if either.
    fn tab_button_in(&self, x: f32, y: f32, line_height: f32) -> Option<TabButton> {
        if self.tab_bar.close_at(x, y, line_height).is_some() {
            return Some(TabButton::Close);
        }
        if self.tab_bar.pin_at(x, y, line_height).is_some() {
            return Some(TabButton::Pin);
        }
        None
    }

    /// The bar between the panes, if the window is split.
    fn divider_rect(&self) -> Option<Rect> {
        let (left, top, width, height) = self.pane_area();
        layout::divider(self.split, left, top, width, height, self.ratio)
    }

    /// Moves the divider to follow the pointer.
    fn drag_divider(&mut self, x: f64, y: f64) {
        let (left, top, width, height) = self.pane_area();
        self.ratio = layout::ratio_at(self.split, x as f32, y as f32, left, top, width, height);
        self.window.request_redraw();
    }

    fn new(
        window: Arc<Window>,
        gpu: Gpu,
        a11y: accesskit_winit::Adapter,
        proxy: EventLoopProxy<UserEvent>,
        launch: &nn_app::cli::Args,
        fonts: Option<std::thread::JoinHandle<LoadedFonts>>,
    ) -> Self {
        let size = window.inner_size();
        // Read before anything is built, because every widget below shapes its
        // labels at construction. A display that reports a density of two -- a 4K
        // panel with the desktop's scaling on, which is what "everything is tiny"
        // looks like from inside the program -- gets furniture twice the size.
        // The settings are read here rather than after the tabs, because the
        // interface size they name is needed before any widget is built; whether
        // a session entry whose file is gone comes back is decided below.
        let startup_settings = Settings::load();
        let ui = UiMetrics::at_size(window.scale_factor() as f32, startup_settings.ui_font_size);

        // The scan was started beside the graphics device; joining it here is
        // normally free, and a thread that panicked falls back to doing the work
        // on this one rather than taking the window down with it.
        let (font_system, char_width) = fonts
            .and_then(|thread| thread.join().ok())
            .unwrap_or_else(load_fonts);
        // Closed, and with nothing on the GPU side: the glyph atlas and the
        // pipelines are made the first time the shortcut is pressed, which is
        // where the twenty milliseconds they cost belong. Every launch used to
        // pay them for a page most sessions never open.
        let playground = Playground::new(PLAYGROUND_SEED, std::time::Instant::now(), ui.scale());
        let mut renderer =
            Renderer::with_font_system(&gpu.device, &gpu.queue, gpu.format(), font_system);
        let mut view = EditorView::with_char_width(Theme::DARK, char_width);

        let mut session = if launch.no_session {
            Session::default()
        } else {
            Session::load()
        };
        let langs = load_langs();
        // The extensions and words the user added to a built-in language, read
        // before the first document: the language a tab opens in is decided
        // then, and a `.mylang` file has to be Python from the first frame.
        nn_shared::userlang::load();
        // The style tables come from the settings' own stem, so they are read
        // after the file the settings are in, not before it.
        let stylers = nn_shared::styles::load_settings(&Settings::load());
        // `-noPlugin` is read here rather than after the folder was scanned: a
        // module that ran its `init` and was then dropped would be the switch
        // doing nothing, and `init` is the part of a plugin that has effects.
        let plugins = if launch.no_plugin {
            Plugins::default()
        } else {
            load_plugins()
        };
        // Restoring is best-effort: a file that has been moved or deleted since
        // the last run is skipped, not reported. The session comes back whatever
        // the command line said -- a file named on the launch line is one more
        // tab, not the whole window -- because closing a window full of
        // documents and reopening it from a file manager used to leave one tab
        // standing and every other one gone.
        let mut tabs: Vec<Tab> = Vec::new();
        // The settings were read at the top: the blank tab below wants them, and
        // so did the furniture.
        for saved in &session.tabs {
            let doc = match Document::from_file(&saved.path) {
                Ok(doc) => doc,
                // The file was moved or deleted. With the switch on the tab comes
                // back as an empty read-only placeholder, which keeps the row in
                // the session and refuses a save over a file that is merely not
                // mounted today; with it off the entry is dropped, as it always
                // was. A file that is there and unreadable is dropped either way,
                // because a placeholder would be a save away from replacing it.
                Err(err)
                    if err.kind() == std::io::ErrorKind::NotFound
                        && startup_settings.remember_inaccessible =>
                {
                    match Document::open(&saved.path) {
                        Ok(mut doc) => {
                            doc.set_read_only(true);
                            doc
                        }
                        Err(err) => {
                            eprintln!(
                                "npp: cannot open {}: {err}",
                                saved.path.display()
                            );
                            continue;
                        }
                    }
                }
                Err(_) => continue,
            };
            let mut tab = Tab::new(doc, &langs);
            tab.editor.goto_position(saved.line, saved.column);
            tab.pinned = saved.pinned;
            tab.colour = saved.colour;
            // The language the tab was highlighted with, when its name is
            // still one this build knows. A language that has gone leaves
            // the extension's answer in place, which is what the file would
            // have opened as on its own.
            if let Some(language) = saved.language.as_deref() {
                if let Some(language) = Language::by_name(&langs, language) {
                    tab.set_language(&langs, language);
                }
            }
            // The folds, the bookmarks and the scroll. Best-effort by design: a
            // file edited since the session was written has different lines,
            // and a fold on a line that can no longer hold one is dropped rather
            // than hiding the wrong text.
            saved.view.apply(&mut tab.editor.doc);
            // The wrapping this tab was left with, when the session wrote it
            // down: `None` is a line from before a document could choose, and
            // that one follows the preferences.
            tab.editor.doc.set_wrap_choice(saved.wrap);
            tab.editor.viewport.first_line = saved.view.top;
            tab.editor.viewport.top_offset = 0.0;
            tab.editor.viewport.scroll_x = tab.editor.viewport.column_x(saved.view.left);
            tabs.push(tab);
        }
        // Pinned tabs go to the front, which is where the strip keeps them. The
        // session records the order they were in, and a file that was pinned
        // last run must not come back in the middle. Before the named file is
        // added, because that one is not pinned.
        tabs.sort_by_key(|tab| !tab.pinned);
        let mut active = session.active.min(tabs.len().saturating_sub(1));
        // A folder is not a document: it is the workspace panel, and only
        // `-openFoldersAsWorkspace` says so. Trying to open one here would fail
        // with a message about a directory the user may well have meant.
        let path = launch.files.first().filter(|path| !path.is_dir()).cloned();
        // The named file is read by the opener rather than outright, so a big
        // one shows the window a page of itself instead of holding the window
        // back for the whole read. What is still arriving comes back here and
        // goes into the state below, which polls it like any other page.
        let mut startup_load = None;
        if let Some(p) = &path {
            // `npp notes.txt` in a fresh directory is the usual way to start
            // writing something new, so a name that is not there yet is a blank
            // page of that name and not a recent file until the first save puts
            // it on disk.
            let existed = p.exists();
            let absolute = nn_app::paths::absolute(p);
            match tabs
                .iter()
                .position(|tab| tab.editor.doc.path() == Some(absolute.as_path()))
            {
                // Already open from the session: the file the user asked for is
                // the one to put in front, not a second tab on it.
                Some(index) => active = index,
                None => {
                    // A file that is here comes in as its first page, with the
                    // rest on a thread; a name that is not there is the blank
                    // page its first save creates. Both answers come from the
                    // opener used everywhere else, so a launch cannot read a
                    // file differently from a drop or a dialog.
                    let (doc, waiting) =
                        nn_core::opening::open_or_blank(p).unwrap_or_else(|err| {
                            eprintln!("npp: cannot open {}: {err}", p.display());
                            (Document::new(), None)
                        });
                    if existed {
                        session.push_recent(p);
                    }
                    tabs.push(Tab::new(doc, &langs));
                    active = tabs.len() - 1;
                    startup_load = waiting;
                }
            }
        }
        // A blank page when there is nothing else to show, and one more of them
        // when the row says so -- Notepad++'s `Always open a new document in
        // addition at startup`. It joins the session's tabs rather than
        // replacing them, and it is the one in front unless the launch named a
        // file, because a launch that names a file asked to see that file.
        if tabs.is_empty() {
            // The settings are read here because the window has not loaded them
            // yet: the blank tab is the first thing built. One small file, once,
            // at startup, and it is the same read `load_settings` does a moment
            // later -- cheap enough that a blank page with the wrong line
            // endings, until the first New, is the worse trade.
            tabs.push(blank_tab(&startup_settings, &langs));
            active = 0;
        } else if startup_settings.new_document_at_startup {
            tabs.push(blank_tab(&startup_settings, &langs));
            // The blank page is the one in front when the launch named nothing:
            // a reader who asked for a blank page at startup asked to type in
            // it. A file on the command line stays where the command line put
            // it, because that is what the launch asked to see.
            if path.is_none() {
                active = tabs.len() - 1;
            }
        }
        // One cell of the chrome's own font, measured once: the widgets below
        // count their right-aligned runs in these cells, and the document's cell
        // is a different width whenever Interface Font Size is not Font Size.
        let cell = nn_app::renderer::cell_width(renderer.font_system(), ui.metrics());
        let find = FindBar::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let find_dialog = FindDialog::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let tab_bar = TabBar::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let menu = MenuBar::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
            Keymap::default(),
        );
        let toolbar = Toolbar::new();
        let prompt = PromptBar::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let status = StatusBar::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let results = ResultsPanel::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let docs = DocumentPanel::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let history = ChangeHistory::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let charset = CharPanel::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let functions = FunctionList::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let folder = FolderPanel::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let plugin_panels = PluginPanels::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let complete = CompletionPopup::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let param_hint = ParamHint::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let tooltip = Tooltip::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let peeker = DocumentPeeker::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let mut about = AboutBox::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        // Said in the box as well as on the console: a window at five frames a
        // second makes every animation in the program look broken, and the box
        // that names the version is where a reader looks for the reason.
        if gpu.is_software() {
            about.set_software(Some(gpu.describe()));
        }
        let confirm = Confirm::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let context = ContextMenu::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let prefs = Preferences::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let plugin_list = PluginList::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let toolbar_list = ToolbarList::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let hash_dialog = HashDialog::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let print = PrintPreview::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let styles = StyleConfigurator::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let udl = UdlDialog::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let shortcuts = Shortcuts::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        let browser = Browser::new(
            ui.metrics(),
            cosmic_text::Family::Monospace,
            cell,
        );
        view.resize(
            &mut tabs[active].editor,
            size.width as f32,
            size.height as f32,
        );
        renderer.resize(&gpu.queue, gpu.config.width, gpu.config.height);

        println!("npp: {}", gpu.describe());
        // Said out loud because a software rasterizer is the explanation for
        // every performance complaint that follows, and the adapter name alone
        // ("llvmpipe") does not mean anything to most people.
        if gpu.is_software() {
            println!("npp: software rendering, expect a slower frame rate");
        }
        println!("npp: present modes {:?}", gpu.present_modes());
        if let Some(monitor) = window.current_monitor() {
            if let Some(mhz) = monitor.refresh_rate_millihertz() {
                println!("npp: display refresh {} Hz", mhz as f32 / 1000.0);
            }
        }

        // The update check reads the release page on its own thread and wakes
        // this loop when it has an answer. The proxy is what does the waking;
        // the mutex is there because the closure has to be shared with the
        // thread, and an `EventLoopProxy` is only promised to be `Send`.
        let updates = nn_shared::update::Flow::new(
            nn_shared::update::current_version(),
            nn_shared::update::Target::detect(),
            {
                let proxy = std::sync::Mutex::new(proxy.clone());
                move || {
                    if let Ok(proxy) = proxy.lock() {
                        let _ = proxy.send_event(UserEvent::Update);
                    }
                }
            },
        );
        let mut state = Self {
            window,
            gpu,
            tabs,
            active,
            mru: nn_shared::mru::Mru::new(),
            loading: startup_load.into_iter().collect(),
            running: nn_shared::runlog::Running::new(),
            peeker_tabs: Vec::new(),
            view,
            find,
            find_dialog,
            tab_bar,
            menu,
            toolbar,
            prompt,
            status,
            results,
            docs,
            history,
            charset,
            functions,
            folder,
            plugin_panels,
            projects: Projects::new(),
            workspace: None,
            langs,
            stylers,
            plugins,
            no_plugins: launch.no_plugin,
            a11y,
            declarations: nn_shared::hint::Declarations::default(),
            a11y_signature: None,
            a11y_active: false,
            proxy,
            portal_pending: false,
            server: None,
            complete,
            completion_mode: CompletionMode::Word,
            param_hint,
            tooltip,
            context,
            context_layout: None,
            peeker,
            about,
            confirm,
            link_hover: false,
            prefs,
            plugin_list,
            toolbar_list,
            hash_dialog,
            print,
            styles,
            udl,
            shortcuts,
            browser,
            incremental_anchor: None,
            settings: Settings::default(),
            catalog: None,
            close_after_save: false,
            close_warned: false,
            system_light: None,
            renderer,
            playground,
            playground_visits: 0,
            modifiers: ModifiersState::empty(),
            dragging: false,
            drag_carry: None,
            drag_drop: None,
            minimap_drag: false,
            wrap_hold_until: None,
            flick: None,
            theme_fade: None,
            painted: false,
            opacity_applied: None,
            settings_applied: false,
            menu_glide: None,
            menu_seen_open: false,
            glide: None,
            repaint_at: None,
            blink_at: std::time::Instant::now(),
            caret_on: true,
            repaint_tries: 0,
            focus_at: None,
            composition: None,
            ime_allowed: false,
            ime_area: None,
            full_screen: false,
            always_on_top: false,
            cursor: (0.0, 0.0),
            click_count: 0,
            last_press: None,
            unit_drag: None,
            clipboard: arboard::Clipboard::new().ok(),
            session,
            no_session: launch.no_session,
            block_anchor: None,
            select_anchor: None,
            column_mode: false,
            result_cursor: None,
            pending_hash: None,
            pending_macro: None,
            pending_replace: None,
            pending_save_all: false,
            pending_reloads: std::collections::VecDeque::new(),
            reload_pending: None,
            close_all_pending: None,
            ghost: None,
            ghost_at: std::time::Instant::now(),
            eggs: nn_shared::ghost::eggs_enabled(
                nn_core::paths::config_app_dir().as_deref(),
            ),
            updates,
            theme_preview: None,
            pending_update: false,
            update_box: false,
            clipboard_history: nn_shared::clipboard::History::new(),
            vocabulary: nn_shared::vocabulary::Vocabulary::load(),
            apis: nn_core::api::ApiSet::load(None, nn_core::api::ApiSet::user_dir().as_deref()),
            function_lists: nn_core::functionlist::FunctionLists::load(
                None,
                nn_core::functionlist::FunctionLists::user_dir().as_deref(),
            ),
            symbols_key: (usize::MAX, u64::MAX),
            smart_key: (usize::MAX, nn_shared::smart::Key::default()),
            recorder: Macro::new(),
            other: None,
            focused_second: false,
            split: Split::None,
            ratio: 0.5,
            divider_drag: false,
            docked: layout::Docked::default(),
            pane_washes: (0.0, 0.0),
            pane_fade: None,
            panel_slides: Vec::new(),
            page_turn: None,
            panels_shown: Vec::new(),
            dock_drag: None,
            dock_grab: (0.0, 0.0, 0.0),
            tab_press: None,
            tab_drag: None,
            chrome: Chrome::new(Mode::Normal),
            ui,
            last_snapshot: std::time::Instant::now(),
            margin_key: [None; 2],
            snapshot_key: Vec::new(),
            snapshot_writer: nn_shared::snapshot::SnapshotWriter::new(),
            // The language and font-script warnings are asked for after the first
            // frame rather than before it: the script scan reads the whole font
            // system, and a warning about a missing font is not worth a frame.
            reports_pending: true,
        };
        // Read before the settings are applied, so the first frame is already
        // the right palette rather than the dark one for a frame or two.
        state.system_light =
            nn_app::portal::color_scheme().and_then(|scheme| scheme.is_light());
        state.sync_recent();
        state.sync_runs();
        state.update_title();
        state.load_settings();
        // The first frame already says what is arriving, because the file the
        // launch named is a page of itself until the reader hands over the rest.
        if let Some(opening) = state.loading.first() {
            state.status.set_message(Some(loading_line(opening)));
        }
        state.load_projects();
        state.load_find_history();
        state.sync_language_menu();
        state.sync_plugin_menu();
        state.sync_palette();
        // After the session, so a buffer that is both in the session and in the
        // snapshot is replaced rather than opened twice.
        state.restore_snapshot(path.is_some());
        state.watch_scheme();
        state
    }

    /// Starts the thread that follows the desktop's colour scheme.
    ///
    /// One thread for the life of the process. The subscription is a match rule
    /// on the bus rather than a call on the portal's name, so it survives the
    /// portal restarting; the process exiting is what ends it. A failure is
    /// reported once and not retried -- a session with no bus is not going to
    /// grow one.
    fn watch_scheme(&mut self) {
        let proxy = self.proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("npp-scheme".to_string())
            .spawn(move || {
                let result = nn_app::portal::watch_color_scheme(move |scheme| {
                    let _ = proxy.send_event(UserEvent::Scheme(scheme));
                });
                if let Err(err) = result {
                    eprintln!("npp: colour scheme: {err}");
                }
            });
        if let Err(err) = spawned {
            eprintln!("npp: colour scheme: {err}");
        }
    }

    /// Follows a change in the desktop's colour scheme.
    ///
    /// Only when the user asked to follow it: an explicit Light or Dark is a
    /// decision, and a desktop that changes its mind at sunset does not get to
    /// overrule it. The palette is rebuilt rather than switched, because the
    /// Style Configurator's overrides sit on top of whichever base is in force.
    fn scheme_changed(&mut self, scheme: nn_app::portal::Scheme) {
        let light = scheme.is_light();
        if light == self.system_light {
            return;
        }
        self.system_light = light;
        if self.settings.theme != ThemeChoice::System {
            return;
        }
        let theme = nn_shared::theme::settings_theme(&self.settings, self.system_light);
        self.apply_theme(theme);
        // A `stylers.xml` theme wins over the built-in palette, so it is put
        // back on top of the one just chosen.
        self.apply_saved_theme();
    }

    /// Applies the settings on disk, without writing them back.
    ///
    /// Startup is not a change: a first run should not create a settings file
    /// just because the defaults were applied.
    fn load_settings(&mut self) {
        let settings = Settings::load();
        self.prefs.open(&settings);
        self.apply_settings_quiet();
        self.settings_applied = true;
        self.prefs.close();
        // The tab layout is restored here rather than in `apply_settings_quiet`:
        // the preferences dialog has no tab-strip control, so a dialog round trip
        // must not disturb the arrangement the user made with the View menu.
        //
        // The split is deliberately not among them. A split is an arrangement of
        // documents, and the session records tabs, not panes: restoring one from
        // the settings would open the window with half of it empty on every
        // launch, which is a worse surprise than starting unsplit.
        self.set_tab_layout(settings.tab_layout);
        // Plugins switch on last, because the list of what to run is in the
        // file that was just applied. Nothing has run before this point, which
        // is what "disabled until enabled" means at startup.
        self.plugins.enable_saved(&self.settings.enabled_plugins);
        self.remember_plugin_languages();
        // What those plugins have already put on screen, if anything: the host
        // is the only thing that knows, and a panel opened before this launch
        // is a panel the dock has to place before the first frame.
        self.plugin_panels.set(&self.plugins.panels());
        // `NPPN_READY` is the one event a plugin is guaranteed: it is told once
        // the list of what to run has been read, and nothing has run yet.
        self.notify_plugins(Notify::Ready);
        // The toolbar exists by now, which is the moment a plugin that adds a
        // button is waiting for.
        self.notify_plugins(Notify::ToolbarModification);
        self.sync_plugin_menu();
        self.reload_styles();
        self.resize_view();
    }

    /// Reads the per-language style tables again and repaints both panes.
    ///
    /// Called wherever the set can have changed: at startup, after the Style
    /// Configurator saves, after a `stylers.xml` is imported, and when the
    /// preferences dialog closes -- the last one because the dialog has a field
    /// for the stem. Reading a file at human speed is the cheap half of this;
    /// the palette itself is rebuilt per pane, not per frame.
    fn reload_styles(&mut self) {
        self.stylers = nn_shared::styles::load_settings(&self.settings);
        self.sync_palette();
    }

    /// The page setup the settings describe.
    ///
    /// The paper key is looked up rather than trusted: a settings file edited by
    /// hand can name a size this build does not have, and falling back to A4 is
    /// better than refusing to print.
    fn print_setup(&self) -> nn_core::print::PageSetup {
        nn_core::print::PageSetup {
            paper: nn_core::print::Paper::from_key(&self.settings.print_paper)
                .unwrap_or(nn_core::print::Paper::A4),
            landscape: self.settings.print_landscape,
            margins: nn_core::print::Margins::from_key(&self.settings.print_margins)
                .unwrap_or(nn_core::print::Margins::NORMAL),
            line_numbers: self.settings.print_line_numbers,
            header: self.settings.print_header.clone(),
            footer: self.settings.print_footer.clone(),
            ..nn_core::print::PageSetup::default()
        }
    }

    /// The width of one character at the print font size, in points.
    ///
    /// The view measures its own cell at the editor's font size, so the ratio of
    /// the two sizes converts it. Without this the preview and the PDF would
    /// disagree about how many characters fit on a line.
    fn print_char_width(&self, setup: &nn_core::print::PageSetup) -> f32 {
        let editor_size = self.settings.font_size.max(1.0);
        self.view.char_width() * setup.font_size / editor_size
    }

    /// Opens the print preview on the active document.
    fn open_print_preview(&mut self) {
        let setup = self.print_setup();
        let char_width = self.print_char_width(&setup);
        let tab = &self.tabs[self.active];
        let name = tab.title();
        let path = tab.editor.doc.path().map(|path| path.to_path_buf());
        let text = tab.editor.doc.text();
        // The selection, when there is one, is the third answer the Pages
        // button offers: printing a paragraph out of a long file is what that
        // row is for.
        let selection = tab.editor.selected_text();
        self.print
            .open(&text, &name, path.as_deref(), setup, char_width);
        self.print.set_selection(Some(selection));
        self.window.request_redraw();
    }

    /// Sends the active document straight to the printer, and says whether it
    /// went.
    ///
    /// No preview: this is the command for a document you have already printed
    /// once and know the shape of. The result goes to the status bar, because a
    /// print job that silently failed is worse than one that says why.
    ///
    /// The answer is also handed back, because `-quickPrint` leaves once the
    /// document is printed: a launch that exited on a failure would take the one
    /// sentence that says why with it.
    fn print_now(&mut self) -> bool {
        let setup = self.print_setup();
        let char_width = self.print_char_width(&setup);
        let tab = &self.tabs[self.active];
        let name = tab.title();
        let text = tab.editor.doc.text();
        let fields = nn_core::print::Fields {
            file_name: name.clone(),
            path: tab
                .editor
                .doc
                .path()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            ..nn_core::print::Fields::now()
        };
        let layout = nn_core::print::layout(&text, &setup, char_width, &fields);
        let pdf = nn_core::pdf::render(&layout, &setup, char_width);
        let printed = match nn_app::print::spool(&pdf, &name) {
            Ok(text) => {
                self.status.set_message(Some(text));
                true
            }
            Err(error) => {
                self.status.set_message(Some(format!("Print: {error}")));
                false
            }
        };
        self.window.request_redraw();
        printed
    }

    /// Records a change made in the preview, so it survives the next launch.
    fn save_print_setup(&mut self) {
        let setup = self.print.setup().clone();
        self.settings.print_paper = setup.paper.key.to_string();
        self.settings.print_landscape = setup.landscape;
        self.settings.print_margins = setup.margins.key().to_string();
        self.settings.print_line_numbers = setup.line_numbers;
        self.settings.save();
    }

    /// Handles a key while the print preview is open.
    ///
    /// The preview is modal: every key is either a command it understands or is
    /// swallowed, so a keystroke cannot reach the document behind the sheet.
    fn handle_print_key(&mut self, event: &winit::event::KeyEvent) {
        match &event.logical_key {
            Key::Named(NamedKey::ArrowRight) | Key::Named(NamedKey::PageDown) => {
                self.print.next_page()
            }
            Key::Named(NamedKey::ArrowLeft) | Key::Named(NamedKey::PageUp) => {
                self.print.previous_page()
            }
            Key::Named(NamedKey::Escape) => self.print.close(),
            Key::Named(NamedKey::Enter) => self.print_from_preview(),
            Key::Character(text) => match text.as_str() {
                "p" | "P" => {
                    self.print.cycle_paper();
                    self.save_print_setup();
                }
                "o" | "O" => {
                    self.print.toggle_orientation();
                    self.save_print_setup();
                }
                "l" | "L" => {
                    self.print.toggle_line_numbers();
                    self.save_print_setup();
                }
                "m" | "M" => {
                    self.print.cycle_margins();
                    self.save_print_setup();
                }
                "g" | "G" => self.print.cycle_range(),
                _ => {}
            },
            _ => {}
        }
        self.window.request_redraw();
    }

    /// Prints what the preview is showing.
    fn print_from_preview(&mut self) {
        let pdf = self.print.pdf();
        let name = self.print.name().to_string();
        let message = match nn_app::print::spool(&pdf, &name) {
            Ok(text) => text,
            Err(error) => format!("Print: {error}"),
        };
        self.print.close();
        self.status.set_message(Some(message));
        self.window.request_redraw();
    }

    /// Handles a click while the print preview is open.
    fn handle_print_click(&mut self, x: f64, y: f64) {
        match self.print.control_at(x as f32, y as f32) {
            Some(nn_app::PrintControl::Previous) => self.print.previous_page(),
            Some(nn_app::PrintControl::Next) => self.print.next_page(),
            Some(nn_app::PrintControl::Paper) => {
                self.print.cycle_paper();
                self.save_print_setup();
            }
            Some(nn_app::PrintControl::Orientation) => {
                self.print.toggle_orientation();
                self.save_print_setup();
            }
            Some(nn_app::PrintControl::Margins) => {
                self.print.cycle_margins();
                self.save_print_setup();
            }
            // The range is not saved: what a page run covers is about this
            // print, not about the next document opened.
            Some(nn_app::PrintControl::Range) => self.print.cycle_range(),
            Some(nn_app::PrintControl::LineNumbers) => {
                self.print.toggle_line_numbers();
                self.save_print_setup();
            }
            Some(nn_app::PrintControl::Print) => self.print_from_preview(),
            Some(nn_app::PrintControl::Close) => self.print.close(),
            None => {}
        }
        self.window.request_redraw();
    }

    /// Says on standard output where the localizations came from, once.
    ///
    /// The list is assembled from three folders and the count alone cannot say
    /// why a language is missing: a build run straight out of `target/` has no
    /// folder beside it, so a reader who dropped `swahili.xml` next to the
    /// source finds a list of the seventy in their configuration directory and
    /// nothing that says where to look. One line naming the folders that
    /// answered is the difference between a mystery and a path.
    fn report_localizations(&self) {
        let dirs = nn_core::paths::localization_dirs();
        let folders: Vec<String> = dirs
            .iter()
            .filter(|dir| nn_shared::i18n::holds_localizations(dir))
            .map(|dir| dir.display().to_string())
            .collect();
        // The first entry is English, which is not a file.
        let count = self.prefs.languages().len().saturating_sub(1);
        match folders.is_empty() {
            true => println!("npp: no localization folder found; the menu bar is English"),
            false => println!("npp: {count} localizations from {}", folders.join(", ")),
        }
    }

    /// Loads the localization the settings name, or English when they name none.
    ///
    /// A file that will not parse leaves the menu in English and says so in the
    /// status bar. Refusing to start over a broken translation would cost the
    /// user their editor for a cosmetic fault.
    fn apply_language(&mut self) {
        let dirs = nn_core::paths::localization_dirs();
        self.prefs.set_languages(&Catalog::languages_cached(&dirs));
        // The Settings menu's Languages submenu is the same list, so it is
        // rebuilt here rather than kept beside it: a localization dropped in
        // while the editor runs is a row the next redraw shows.
        let offered = self.prefs.languages().to_vec();
        self.menu.set_interface_languages(&offered);
        let catalog = match self.settings.language.as_deref() {
            Some(file) => match Catalog::load(&nn_core::paths::localization_dirs(), file) {
                Ok(catalog) => Some(catalog),
                Err(error) => {
                    self.status
                        .set_message(Some(format!("Language: {error}")));
                    None
                }
            },
            None => None,
        };
        self.catalog = catalog.clone();
        self.menu.set_catalog(catalog.clone());
        self.plugin_list.set_catalog(catalog.clone());
        self.toolbar_list.set_catalog(catalog.clone());
        self.hash_dialog.set_catalog(catalog.clone());
        self.prefs.set_catalog(catalog.clone());
        self.status.set_catalog(catalog.clone());
        self.prompt.set_catalog(catalog.clone());
        self.find.set_catalog(catalog.clone());
        self.find_dialog.set_catalog(catalog.clone());
        self.about.set_catalog(catalog.clone());
        self.confirm.set_catalog(catalog.clone());
        self.toolbar.set_catalog(catalog);
    }

    /// The translation of `english`, or the English itself with no language
    /// loaded.
    ///
    /// The widgets translate their own labels; this is for the sentences this
    /// file writes, like the one a close has to ask.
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

    /// Applies the dialog's settings and redraws, without writing the file.
    fn apply_settings_quiet(&mut self) {
        let settings = self.prefs.settings().clone();
        // The two window rows end up as one property the compositor reads, so
        // they are answered before the rest of this function exists: a font
        // change has to re-shape the text, an opacity change does not, and the
        // press that moves the slider must not wait for the re-shape.
        if self.settings_applied && self.settings.differs_only_in_window_effects(&settings) {
            self.settings = settings;
            self.sync_window_opacity();
            return;
        }
        let scale = ui_scale(&settings, self.window.scale_factor());
        Self::apply_view_settings(
            &mut self.view,
            self.renderer.font_system(),
            &settings,
            scale,
        );
        if let Some(other) = &mut self.other {
            Self::apply_view_settings(
                &mut other.view,
                self.renderer.font_system(),
                &settings,
                scale,
            );
        }
        self.set_ui_scale(scale, settings.ui_font_size);
        self.toolbar.set_enabled(settings.toolbar);
        // The two bars the preferences can hide on their own. Distraction-free
        // mode is untouched by them: it hides more, and F10 is the way back
        // from either.
        self.chrome
            .set_bars(settings.hide_menu_bar, settings.hide_status_bar);
        self.set_function_list(settings.function_list);
        // The search keeps its pattern and options: the preference moves the
        // presentation, not the search.
        self.find.set_floating(settings.find_floating);
        self.find.set_remembered(
            settings.find_case,
            settings.find_word,
            settings.find_mode,
            settings.find_wrap,
        );
        self.menu.set_keymap(settings.keymap.clone());
        // The bar's two right-hand buttons, which the manual makes a preference.
        self.menu.set_buttons(settings.menu_buttons);
        // And the toolbar's own, which the manual puts behind its
        // Customize Toolbar dialog.
        self.toolbar.set_hidden(&settings.toolbar_hidden);
        // Turning autosave off has to take the snapshot with it. Leaving it
        // behind would restore buffers on the next launch that the user had
        // already decided not to keep.
        if settings.autosave_seconds == 0 && self.settings.autosave_seconds != 0 {
            Snapshot::clear();
        }
        self.settings = settings;
        self.sync_runs();
        self.sync_macros();
        // The File menu's list is built from the settings too: the Recent Files
        // Count row decides how many rows it has and the submenu row decides
        // where they stand.
        self.sync_recent();
        // The workspace panel follows links only when the row says so, and the
        // row is read here rather than on the next scan so that the panel in
        // front changes with the dialog.
        if self.folder.is_open() {
            self.folder
                .tree_mut()
                .set_follow_symlinks(self.settings.follow_symlinks);
        }
        self.apply_language();
        // The theme follows the settings as they change, not at the next start:
        // a row chosen in `Settings > Theme` is applied on the press, which is
        // the one thing a theme menu is for. The base is composed again rather
        // than read from the view, so a tone or a hand-edited colour that moved
        // in the same round trip lands with it.
        self.apply_theme(nn_shared::theme::settings_theme(
            &self.settings,
            self.system_light,
        ));
        // And a `stylers.xml` theme still wins over the built-in palette.
        self.apply_saved_theme();
        // How see-through the window is follows the same rows, and the
        // compositor is told rather than the renderer: nothing is redrawn.
        self.sync_window_opacity();
        self.reload_context_layout();
        // The editor's own settings follow the dialog as it is pressed, not
        // only once it closes: the two panes are drawn while it is open.
        self.sync_editor();
        self.resize_view();
    }

    /// Puts the theme named in the settings into the views.
    ///
    /// Read from the file every time rather than cached: the file is the user's,
    /// and an edit to it should take effect on the next start without a second
    /// import. A path that no longer resolves leaves the built-in theme alone,
    /// which is the only sane fallback -- there is nothing to report to a user
    /// who deleted the file on purpose.
    fn apply_saved_theme(&mut self) {
        let Some(path) = self.settings.theme_path.clone() else {
            return;
        };
        let Some(theme) = nn_shared::theme::saved_theme(&path) else {
            return;
        };
        // The tone is a property of the window rather than of the palette, so an
        // imported `stylers.xml` wears it too -- if its page is dark enough to
        // have a dark chrome at all.
        let theme = nn_shared::tone::toned(theme, self.settings.tone);
        self.view.set_theme(theme);
        if let Some(pane) = &mut self.other {
            pane.view.set_theme(theme);
        }
        self.sync_palette();
    }

    /// Whether any open buffer has a file to watch.
    fn watches_disk(&self) -> bool {
        let focused = self.tabs.iter().any(|tab| tab.editor.doc.path().is_some());
        let other = self
            .other
            .as_ref()
            .is_some_and(|pane| pane.tabs.iter().any(|tab| tab.editor.doc.path().is_some()));
        focused || other
    }

    /// Reloads any clean buffer whose file changed on disk, and flags any dirty
    /// one.
    ///
    /// Polling rather than inotify: a watch per file means a descriptor per file,
    /// a thread or a poll loop to service them, and a dependency. One `stat` per
    /// open file per second costs microseconds and cannot fail in a way that
    /// loses data.
    ///
    /// A dirty buffer is never reloaded. The user's unsaved work wins until they
    /// say otherwise, so the file is flagged and the decision is theirs — which
    /// is the whole difference between noticing a change and losing an edit.
    fn poll_loads(&mut self) {
        if self.loading.is_empty() {
            return;
        }
        let mut still = Vec::new();
        let mut arrived = Vec::new();
        for mut opening in std::mem::take(&mut self.loading) {
            // A tab closed while its file was still arriving takes the load with
            // it. Nothing is left to show the rest, and a status line counting
            // bytes for a file that is no longer open is a line about nothing.
            let held = Self::tab_holding(&self.tabs, opening.path()).is_some()
                || self
                    .other
                    .as_ref()
                    .is_some_and(|pane| Self::tab_holding(&pane.tabs, opening.path()).is_some());
            if !held {
                continue;
            }
            match opening.poll() {
                None => {
                    self.status.set_message(Some(loading_line(&opening)));
                    still.push(opening);
                }
                Some(answer) => arrived.push((opening.path().to_path_buf(), answer)),
            }
        }
        self.loading = still;
        for (path, answer) in arrived {
            self.finish_load(&path, answer);
        }
        self.window.request_redraw();
    }

    /// Opens what each finished command printed, in a buffer of its own.
    fn poll_runs(&mut self) {
        let answers = self.running.finished();
        if answers.is_empty() {
            return;
        }
        for (command, output) in answers {
            self.show_run_output(&command, &output);
        }
        self.window.request_redraw();
    }

    /// Opens `command`'s output in a read-only tab and says how it ended.
    ///
    /// The terminal has done this since pass 279 and the window did not: it
    /// spawned the command detached, so a build's output went to whatever
    /// terminal started the editor -- which, started from a desktop menu, is no
    /// terminal at all. A tab because the output of a compiler is text somebody
    /// scrolls and searches, and read-only so the console cannot be edited into
    /// a lie about what the command said.
    fn show_run_output(&mut self, command: &str, output: &nn_core::run::Output) {
        let mut doc = Document::from_text(&output.text);
        doc.set_read_only(true);
        self.tabs.push(Tab::new(doc, &self.langs));
        self.active = self.tabs.len() - 1;
        self.after_tab_change();
        let ended = nn_shared::runlog::ending(output.code);
        let label: String = command.chars().take(40).collect();
        self.status.set_message(Some(format!("{label}: {ended}")));
    }

    /// Puts the whole document in the tab that was showing its first page.
    ///
    /// The tab is found by its path rather than by the index it had when the
    /// read began: the reader has had a second or more to open something else,
    /// and swapping under the wrong tab would replace their work with the file
    /// they were waiting for.
    fn finish_load(&mut self, path: &Path, answer: std::io::Result<Document>) {
        let doc = match answer {
            Ok(doc) => doc,
            Err(err) => {
                eprintln!("npp: cannot open {}: {err}", path.display());
                self.status
                    .set_message(Some(format!("Cannot open {}: {err}", path.display())));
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
            // nothing to say about it.
            return;
        };
        {
            // A tab that has been written to -- a buffer recovered from the last
            // session, an edit made in the frames the read was running -- is no
            // longer a page of the file: what it holds is worth more than what
            // came back, so it stays and the read is dropped.
            if self.tabs[index].editor.doc.is_dirty() {
                return;
            }
            self.tabs[index] = Tab::new(doc, &self.langs);
            if self.active == index {
                self.after_tab_change();
            }
        }
        let said = format!("{}: {lines} lines", file_title(path));
        self.status.set_message(Some(said));
        self.window.request_redraw();
    }

    fn poll_disk(&mut self) {
        let mode = self.settings.file_status;
        if mode == nn_shared::settings::FileStatus::Off {
            return;
        }
        let follow = self.settings.scroll_after_reload;
        let silently = self.settings.update_silently;
        // The tab in front is at this offset of the flat list: `all_tabs` walks
        // the focused pane first, and `self.active` indexes that pane.
        let front = self.active;
        let mut reloaded = 0;
        let mut conflicts = 0;
        let mut asked: Vec<std::path::PathBuf> = Vec::new();
        for (index, tab) in self.all_tabs().enumerate() {
            if !polls_disk(mode, index, front) {
                continue;
            }
            let change = tab.editor.doc.disk_change();
            // A monitored tab is a file being watched, not edited: the whole
            // point of tail -f is that the newest bytes win. Every other tab
            // keeps the user's unsaved work, and asks when the switch says so.
            match nn_shared::disk::action(change, silently, tab.monitoring) {
                nn_shared::disk::DiskAction::Nothing => continue,
                nn_shared::disk::DiskAction::Flag => {
                    tab.editor.doc.note_disk_conflict();
                    conflicts += 1;
                    continue;
                }
                nn_shared::disk::DiskAction::Ask => {
                    if let Some(path) = tab.editor.doc.path() {
                        asked.push(path.to_path_buf());
                    }
                    continue;
                }
                nn_shared::disk::DiskAction::Adopt => {}
            }
            if tab.editor.doc.reload().is_ok() {
                // The text is new, so the styling and the folds are stale. Both
                // are recomputed from the top: a reload is not an edit and there
                // is no earlier line to resume from. A plugin's marks go with
                // them: a range describes text that is no longer there.
                tab.style_all();
                tab.plugin_marks.clear();
                // The caret may now be past the end of a shorter file.
                let caret = tab.editor.caret();
                tab.editor.set_caret(caret);
                if follow {
                    let total = tab.editor.doc.visible_line_count();
                    tab.editor.viewport.scroll_to_bottom(total);
                }
                println!(
                    "npp: reloaded {} (changed on disk)",
                    tab.editor.doc.display_name()
                );
                reloaded += 1;
            }
        }
        for path in asked {
            // The poll runs five times a second and a question stays up until it
            // is answered, so the same file arrives here again and again: asking
            // twice about one file is a box the reader has to answer twice.
            if self.reload_pending.as_deref() != Some(path.as_path())
                && !self.pending_reloads.contains(&path)
            {
                self.pending_reloads.push_back(path);
            }
        }
        if reloaded > 0 {
            self.status
                .set_message(Some(nn_shared::host::disk_reloaded(reloaded)));
        }
        if conflicts > 0 {
            self.status
                .set_message(Some(nn_shared::host::disk_conflicts(conflicts)));
        }
        if reloaded > 0 || conflicts > 0 {
            self.update_title();
            self.window.request_redraw();
        }
        self.ask_next_reload();
    }

    /// Asks about the next file that changed on disk, if the box is free.
    ///
    /// One question at a time and in the order the poll met them, because the
    /// box is one box: two questions would be two answers to give to the same
    /// key. A path whose tab has gone is skipped rather than asked about.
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
            self.window.request_redraw();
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
        tab.style_all();
        // A plugin's mark is a line and a range, and both were about the text
        // the file no longer holds.
        tab.plugin_marks.clear();
        // The caret may now be past the end of a shorter file.
        let caret = tab.editor.caret();
        tab.editor.set_caret(caret);
        if follow {
            let total = tab.editor.doc.visible_line_count();
            tab.editor.viewport.scroll_to_bottom(total);
        }
        self.update_title();
        true
    }

    /// Keeps the buffer and flags the file as changed under it.
    fn keep_disk_change(&mut self, path: &std::path::Path) {
        if let Some(tab) = self.tab_at_path(path) {
            tab.editor.doc.note_disk_conflict();
        }
        self.update_title();
    }

    /// The tab holding `path`, in either pane.
    fn tab_at_path(&mut self, path: &std::path::Path) -> Option<&mut Tab> {
        let second = self.other.as_mut().map(|pane| pane.tabs.iter_mut());
        self.tabs
            .iter_mut()
            .chain(second.into_iter().flatten())
            .find(|tab| tab.editor.doc.path() == Some(path))
    }

    /// Whether any open buffer has unsaved changes.
    fn any_dirty(&self) -> bool {
        let focused = self.tabs.iter().any(|tab| tab.editor.doc.is_dirty());
        let other = self
            .other
            .as_ref()
            .is_some_and(|pane| pane.tabs.iter().any(|tab| tab.editor.doc.is_dirty()));
        focused || other
    }

    /// How long until the next periodic snapshot, or `None` when none is wanted.
    fn autosave_in(&self) -> Option<std::time::Duration> {
        nn_app::autosave_wait(
            self.settings.autosave_seconds,
            self.any_dirty(),
            self.last_snapshot.elapsed(),
        )
    }

    /// How long the event loop may sleep before something needs doing.
    ///
    /// The two timers are independent and both are optional, so the loop sleeps
    /// until whichever comes first. Returning `None` is what keeps an idle
    /// window at zero CPU: with nothing to watch and nothing unsaved there is no
    /// reason to wake at all.
    fn next_wake(&self) -> Option<std::time::Duration> {
        // A room being drawn is a frame timer, and there is nothing else to
        // wait for: the window is the room.
        let now = std::time::Instant::now();
        if let Some(frame) = self.playground.deadline(now) {
            return Some(frame);
        }
        let disk = self.watches_disk().then_some(DISK_POLL);
        // A load in flight is a timer of its own: the tab is showing a first
        // page, and the rest has to replace it whether or not anybody touches
        // the window.
        let load = (!self.loading.is_empty()).then_some(LOAD_POLL);
        // A command that finished has an answer waiting on a channel, which is
        // not an event: without this timer the output would appear on the next
        // keypress instead.
        let run = self.running.busy().then_some(RUN_POLL);
        // A script still arriving is a timer of its own: a launch that types does
        // it whether or not anyone touches the window.
        let ghost = self.ghost.is_some().then_some(GHOST_POLL);
        // A tooltip waiting out its half second is a third timer. Without it the
        // label would appear on the next unrelated event, which on an idle
        // window is never -- the loop would sleep through the deadline.
        let tip = self.tooltip.deadline(now);
        // A frame owed to the window is the fourth, and the one that matters
        // after an `Alt+Tab`: asleep, the loop would never come back to it.
        let repaint = self.repaint_at.map(|at| at.saturating_duration_since(now));
        // The caret's half period is the sixth: a blink that the loop slept
        // through is a caret that stands still, which is the whole thing the
        // setting is for.
        let blink = self.blink_in(now);
        // The held rewrap is the seventh: without a timer the loop would sleep
        // through it and the text would stay at the old width until the next
        // unrelated event.
        let wrap = self
            .wrap_hold_until
            .map(|at| at.saturating_duration_since(now));
        // The idle timeout is the fifth: a screensaver that the loop sleeps
        // through is a screensaver that never starts.
        nn_app::soonest(
            nn_app::soonest(
                disk,
                nn_app::soonest(load, nn_app::soonest(run, nn_app::soonest(ghost, self.autosave_in()))),
            ),
            nn_app::soonest(
                repaint,
                nn_app::soonest(
                    wrap,
                    nn_app::soonest(tip, nn_app::soonest(blink, self.screensaver_in(now))),
                ),
            ),
        )
    }

    /// How long until the caret has to turn over, or `None` when it does not.
    ///
    /// Anchored on `blink_at`, so the answer stays a half period behind the last
    /// flip rather than restarting on every frame that asked.
    fn blink_in(&self, now: std::time::Instant) -> Option<std::time::Duration> {
        let half = self.blink_half()?;
        Some(half.saturating_sub(now.saturating_duration_since(self.blink_at)))
    }

    /// The half period of the caret's blink, or `None` when it does not blink.
    ///
    /// `None` for three cases at once: a caret the reader hid, a period of zero
    /// -- the steady caret -- and a window without focus, where a blink would
    /// spend frames on a caret nobody is looking at.
    fn blink_half(&self) -> Option<std::time::Duration> {
        if !self.window.has_focus() {
            return None;
        }
        self.settings.caret_blink()
    }

    /// Turns the caret over when its half period is up.
    ///
    /// Called from the frame rather than from a timer: the frame is where the
    /// caret is drawn, so the phase and the drawing cannot drift, and a window
    /// asked to draw twice within one phase does not blink twice.
    fn age_caret(&mut self) {
        if let Some(half) = self.blink_half() {
            let now = std::time::Instant::now();
            if now.saturating_duration_since(self.blink_at) >= half {
                self.caret_on = !self.caret_on;
                // Anchored on the frame that turned it over rather than on the
                // deadline that was due: a window that slept through three
                // periods owes one flip, not three.
                self.blink_at = now;
            }
        }
        self.view.set_caret_shown(self.caret_on);
        if let Some(other) = &mut self.other {
            other.view.set_caret_shown(self.caret_on);
        }
    }

    /// Shows the caret and restarts its phase.
    ///
    /// Every keystroke and every click does this: a caret caught in its hidden
    /// half while a character was typed would look like the character went
    /// nowhere.
    fn wake_caret(&mut self) {
        self.caret_on = true;
        self.blink_at = std::time::Instant::now();
    }

    /// Asks for a frame `after` from now, replacing any earlier promise.
    /// Holds the rewrap until the window has stopped moving for `after`.
    fn hold_wrap(&mut self, after: std::time::Duration) {
        self.wrap_hold_until = Some(std::time::Instant::now() + after);
    }

    fn repaint_in(&mut self, after: std::time::Duration) {
        if self.repaint_tries >= REPAINT_TRIES {
            return;
        }
        let at = std::time::Instant::now() + after;
        self.repaint_at = Some(match self.repaint_at {
            Some(when) => when.min(at),
            None => at,
        });
    }

    /// Requests the frame once its deadline has passed.
    fn repaint_due(&mut self) {
        if self
            .repaint_at
            .is_some_and(|at| at <= std::time::Instant::now())
        {
            self.repaint_at = None;
            self.repaint_tries = self.repaint_tries.saturating_add(1);
            self.window.request_redraw();
        }
    }

    /// Puts the preferences the editor itself reads into the editor in front.
    ///
    /// Called on every key rather than only when the dialog closes: a tab opened
    /// after a change is a new editor with the defaults, and one assignment here
    /// is cheaper than remembering every place an editor is built. Four
    /// settings so far -- how it indents, what it calls a word, which pairs
    /// close themselves, and where it stops highlighting.
    fn apply_virtual_space(&mut self) {
        // Two facts decide it: the preference, and whether a rectangle is being
        // drawn -- which is the middle value's whole meaning, and the reason this
        // is not one line in `sync_editor`. The other pane has no rectangle of
        // its own, so it takes the two values that do not read one.
        let mode = self.settings.virtual_space;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.editor.set_virtual_space(mode.allows(self.block_anchor.is_some()));
        }
        if let Some(pane) = &mut self.other {
            let on = mode.allows(false);
            for tab in &mut pane.tabs {
                tab.editor.set_virtual_space(on);
            }
        }
    }

    fn sync_editor(&mut self) {
        // The two values a language can override are asked for by name; the two
        // that are about the keystroke come straight from the settings.
        let name = {
            let Tab { language, .. } = self.tab();
            match language {
                Language::Plain => "Plain Text".to_string(),
                Language::BuiltIn => "C-like".to_string(),
                Language::Spec(index) => nn_core::LANGS
                    .get(*index)
                    .map(|spec| spec.name.to_string())
                    .unwrap_or_else(|| "C-like".to_string()),
                Language::Udl(index) => match self.langs.get(*index) {
                    Some(udl) => udl.name.clone(),
                    None => "User Defined".to_string(),
                },
                Language::Plugin(_) => language.name(&self.langs),
            }
        };
        let (width, using) = self.settings.indentation(Some(&name));
        let indent = nn_core::Indent {
            width: usize::from(width),
            space: using == nn_shared::settings::IndentUsing::Space,
            backspace_unindents: self.settings.backspace_unindents,
            auto: self.settings.auto_indent,
        };
        let words = self.settings.words();
        let large = self.settings.large_file_limit();
        // A viewport question rather than an editor one: how far the view may
        // scroll past the end of the text it is showing. Read before the
        // editor is borrowed, because it lives on `self` too.
        let beyond = self.settings.scroll_beyond;
        // Read here for the same reason as the ones above: the editor borrows
        // `self` mutably below.
        let pairs = self.settings.auto_pairs();
        let editor = &mut self.tab_mut().editor;
        editor.set_indentation(indent);
        editor.set_words(words);
        editor.set_auto_pairs(pairs);
        editor.set_large_limit(large);
        editor.viewport.set_beyond(beyond);
        self.apply_virtual_space();
    }

    /// Points each view at the direction of the document it is drawing.
    ///
    /// Two panes hold two documents and so can hold two directions: a Hebrew file
    /// beside a Latin one is exactly what the two Edit rows are for. Each view is
    /// told its own tab's choice rather than the focused one's, or a split would
    /// mirror whichever half was not clicked last.
    fn sync_direction(&mut self) {
        let direction = self.tabs[self.active].direction;
        self.view.set_direction(direction);
        if let Some(other) = &mut self.other {
            let active = other.active;
            other.view.set_direction(other.tabs[active].direction);
        }
    }

    /// Sets the active document's direction and draws it again.
    ///
    /// What a direction does, in this build: the rows are placed against the text
    /// area's right edge, the caret's x and the pointer's are read from the shaped
    /// runs and reflected with them, and the horizontal scroll mirrors too -- so
    /// the text, the caret and the pointer agree, and the two rows visibly do
    /// something on a Hebrew or an Arabic document.
    ///
    /// What it does not do: order the letters. cosmic-text runs `unicode-bidi` over
    /// every line it shapes, with the paragraph level taken from that line's own
    /// first strong character, so a Hebrew or Arabic run comes out in reading order
    /// and a Latin word beside it in its own -- and the mapping above is per glyph,
    /// so a mixed line puts the caret on the letter the reader sees. The choice is
    /// what places the row and which edge it is measured from: pressing RTL on a
    /// Latin file right-aligns it and leaves its letters left to right, because
    /// there is no way to hand cosmic-text a paragraph level of its own and the
    /// choice therefore cannot do what Scintilla's `SC_BIDIRECTIONAL_R2L` asks its
    /// platform's text engine for.
    fn set_direction(&mut self, direction: TextDirection) {
        self.tabs[self.active].direction = direction;
        self.tabs[self.active].direction_chosen = true;
        self.sync_direction();
        // The caret may have been on screen a moment ago and off it now: a
        // mirrored document measures its columns from the other edge, so where the
        // caret is in the document and where it is in pixels are two different
        // questions and the scroll has to answer the second.
        self.follow_direction();
        self.status.set_message(Some(
            if direction.is_rtl() {
                "Text direction: right to left"
            } else {
                "Text direction: left to right"
            }
            .to_string(),
        ));
        self.window.request_redraw();
    }

    /// Keeps a mirrored document's caret inside the pane.
    ///
    /// `Editor::ensure_caret_visible` scrolls with the left edge in mind, because
    /// that is where a left-to-right document starts. A right-to-left one starts
    /// at the right edge, so the column it has to keep in view is measured from
    /// there, which is the same arithmetic with the subtraction the other way
    /// round: the caret is on screen while `column * char_width - scroll` still
    /// fits in the pane. Wrapped text never scrolls sideways, and neither does
    /// this.
    fn follow_direction(&mut self) {
        if !self.tabs[self.active].direction.is_rtl() {
            return;
        }
        let char_width = self.view.char_width();
        let across = (self.view.text_right() - self.view.text_left()).max(char_width);
        let tab = &mut self.tabs[self.active];
        if tab.editor.doc.wrap_cols() != 0 {
            return;
        }
        let wanted = mirrored_scroll(tab.editor.caret_column(), char_width, across);
        let current = tab.editor.viewport.scroll_x;
        if (wanted - current).abs() >= 0.5 {
            tab.editor.scroll_x(wanted - current);
        }
    }

    /// Takes the active document's direction from its own first line, unless the
    /// reader has chosen one.
    ///
    /// `unicode-bidi`'s paragraph level, read from the shaped run by
    /// [`TextDirection::of_line`]: a file whose first strong character is Hebrew
    /// or Arabic opens mirrored, without a menu row being pressed, and a Latin
    /// file opens left to right. The line is shaped once per change of tab, which
    /// is one short line of one document at the moment it comes to the front --
    /// not on any path a keystroke takes.
    fn adopt_direction(&mut self) {
        let head = {
            let tab = &self.tabs[self.active];
            if tab.direction_chosen {
                return;
            }
            tab.editor.doc.line(0)
        };
        let wanted = TextDirection::of_line(self.renderer.font_system(), &head);
        self.tabs[self.active].direction = wanted;
    }

    /// Whether an input method may compose into the document in front.
    fn ime_wanted(&self) -> bool {
        ime_available(self.settings.ime, self.text_has_keyboard())
    }

    /// Whether a keystroke would reach the document.
    ///
    /// The questions `handle_key` asks before it lets a key through to the text,
    /// in the same order. The input method is asked the same ones, because a
    /// commit that arrived while the find bar had the keyboard would otherwise be
    /// typed into the document behind it. This build's dialog fields take whole
    /// characters rather than composing, so the input method is turned off there
    /// instead of being aimed at the wrong buffer: typing Japanese into the find
    /// bar is a gap this pass leaves open, and the report says so.
    fn text_has_keyboard(&self) -> bool {
        !(self.playground.is_active()
            || self.context.is_open()
            || self.print.is_open()
            || self.confirm.is_open()
            || self.peeker.is_open()
            || self.about.is_open()
            || self.browser.is_open()
            || self.shortcuts.is_open()
            || self.plugin_list.is_open()
            || self.hash_dialog.is_open()
            || self.toolbar_list.is_open()
            || self.prefs.is_open()
            || self.styles.is_open()
            || self.udl.is_open()
            || self.prompt.is_open()
            || self.find.open
            || self.folder.is_filter_focused()
            || self.charset.is_open())
    }

    /// Tells the platform whether it may compose, and where the caret is.
    ///
    /// Called once a frame rather than from each of the twenty things that can
    /// move the caret, scroll the pane, resize the window or take the keyboard: a
    /// list with twenty places to keep in step is a list that is already out of
    /// step somewhere, and the candidate window landing in a corner of the screen
    /// is what that looks like. Both calls are compared with what was last sent,
    /// because each is a round trip to the windowing system.
    fn sync_ime(&mut self) {
        let allowed = self.ime_wanted();
        if allowed != self.ime_allowed {
            self.ime_allowed = allowed;
            self.window.set_ime_allowed(allowed);
            if !allowed {
                // A composition that outlived its permission would be a line of
                // text over a document nobody may type into.
                self.show_composition(None);
            }
        }
        if !allowed {
            return;
        }
        let area = {
            let editor = &mut self.tabs[self.active].editor;
            caret_area(&self.view, editor)
        };
        if self.ime_area == Some(area) {
            return;
        }
        self.ime_area = Some(area);
        self.window.set_ime_cursor_area(
            PhysicalPosition::new(area.0, area.1),
            PhysicalSize::new(area.2, area.3),
        );
    }

    /// Handles one input-method event.
    ///
    /// The events are handled by `play_ime`, which is also what a test plays a
    /// composition through: what the window adds is the frame that follows.
    fn handle_ime(&mut self, event: &Ime) {
        play_ime(self, event);
        self.window.request_redraw();
    }

    /// Shows a composition, or takes it away with `None`.
    ///
    /// The window's copy of the text and the view's shaped one are set together:
    /// the first is what the Escape key and the next frame consult, the second is
    /// what is drawn, and two copies that could drift apart would leave a line of
    /// glyphs on a page the window believes is clear.
    fn show_composition(&mut self, text: Option<String>) {
        if self.composition == text {
            return;
        }
        self.view
            .set_composition(self.renderer.font_system(), text.as_deref());
        self.composition = text;
        self.window.request_redraw();
    }

    /// Whether the focus came back a moment ago, close enough that a key
    /// arriving now is the one that took it away.
    fn switched_in(&self) -> bool {
        self.focus_at
            .is_some_and(|at| at.elapsed() < LEAKED_KEY_GRACE)
    }

    /// Writes every modified buffer into the snapshot directory.
    ///
    /// Only the modified ones: a clean buffer is already on disk, and copying it
    /// would double the size of the snapshot for nothing.
    ///
    /// The text is written before the manifest, so a crash between the two
    /// leaves a manifest that names a file which is not there. That is the safe
    /// order — the restore skips an entry it cannot read, and a manifest written
    /// first would name files that were never written at all.
    /// Whether the process may go, after a snapshot that may have failed.
    ///
    /// `true` when the recovery set is on disk, when there was nothing unsaved to
    /// lose, or when the reader has already been told once and pressed again.
    /// Otherwise it says so and answers `false`: the one thing a close must not
    /// do is take the work the snapshot was written to keep.
    ///
    /// One gate for both ways out -- the window's close button and the menu's
    /// Exit -- because a full disk is the same disk on either path.
    fn may_leave(&mut self, kept: bool) -> bool {
        if kept || !self.any_dirty() || self.close_warned {
            return true;
        }
        self.close_warned = true;
        self.status.set_message(Some(
            "the unsaved buffers could not be written aside: save them, or close \
             again to leave them"
                .to_string(),
        ));
        self.window.request_redraw();
        false
    }

    /// Answers whether the recovery set on disk now describes the unsaved work.
    ///
    /// `false` means at least one dirty buffer could not be written -- a full
    /// disk, a directory that is gone -- and the manifest from before was left
    /// in place rather than cleared over.
    fn snapshot_now(&mut self) -> bool {
        self.last_snapshot = std::time::Instant::now();
        // What the last tick wrote, as (path, revision) per dirty buffer. A tick
        // whose dirty buffers have not moved since the last one has nothing to
        // write: without this the autosave copied and rewrote every dirty
        // document on every tick, forever, on the frame thread -- a 200 MB
        // buffer being a 200 MB copy and a 200 MB write every few seconds while
        // the reader was still typing in front of it.
        let now_key: Vec<(Option<PathBuf>, u64)> = self
            .all_tabs()
            .filter(|tab| tab.editor.doc.is_dirty())
            .map(|tab| {
                (
                    tab.editor.doc.path().map(Path::to_path_buf),
                    tab.editor.doc.revision(),
                )
            })
            .collect();
        if !now_key.is_empty() && now_key == self.snapshot_key {
            return true;
        }
        let mut entries = Vec::new();
        let mut lost = false;
        for tab in self.all_tabs() {
            if !tab.editor.doc.is_dirty() {
                continue;
            }
            let index = entries.len();
            if Snapshot::write_document(index, &tab.editor.doc).is_err() {
                // A buffer that could not be written is not a buffer that is not
                // there: the recovery set is incomplete, and the caller is told
                // so rather than being handed a manifest that says otherwise.
                lost = true;
                continue;
            }
            let caret = tab.editor.caret();
            let line = tab.editor.doc.char_to_line(caret);
            let column = caret - tab.editor.doc.line_to_char(line);
            entries.push(SnapshotEntry {
                path: tab.editor.doc.path().map(Path::to_path_buf),
                line,
                column,
                file: Snapshot::file_name(index),
            });
        }
        if lost {
            // The old manifest stays where it is: a recovery set that could not
            // be replaced by a complete one is worth more than none, and clearing
            // it here would delete the copy of work the reader still has in front
            // of them at the one moment they are about to lose it.
            return false;
        }
        if entries.is_empty() {
            // Nothing unsaved, so any snapshot on disk is stale. Clearing it
            // here is what stops a clean exit from restoring buffers the user
            // already saved.
            Snapshot::clear();
            self.snapshot_key.clear();
            self.close_warned = false;
            return true;
        }
        match (Snapshot { entries }).save() {
            Ok(()) => {
                // A set that was written clears the warning a refused close put
                // up: the disk came back, and the next close is an ordinary one.
                self.snapshot_key = now_key;
                self.close_warned = false;
                true
            }
            // The warning is kept, so a second press on the close button means
            // what the first one was told.
            Err(_) => false,
        }
    }

    /// Hands the periodic snapshot to the writer thread.
    ///
    /// What the frame thread pays is one rope refcount per dirty buffer and a
    /// channel send; the copying, the writing and the fsync happen on the
    /// writer. A tick that finds the writer still busy is dropped rather than
    /// queued -- a snapshot taken now, behind a snapshot of seven seconds ago,
    /// is one nobody would restore.
    fn snapshot_tick(&mut self) {
        self.last_snapshot = std::time::Instant::now();
        let now_key: Vec<(Option<PathBuf>, u64)> = self
            .all_tabs()
            .filter(|tab| tab.editor.doc.is_dirty())
            .map(|tab| {
                (
                    tab.editor.doc.path().map(Path::to_path_buf),
                    tab.editor.doc.revision(),
                )
            })
            .collect();
        if now_key.is_empty() {
            // Nothing unsaved: the set on disk is stale, and clearing it is what
            // stops a clean exit from restoring buffers already saved.
            Snapshot::clear();
            self.snapshot_key.clear();
            return;
        }
        if now_key == self.snapshot_key {
            // Not a byte has changed since the last set was written.
            return;
        }
        let mut buffers = Vec::new();
        let mut entries = Vec::new();
        for tab in self.all_tabs() {
            if !tab.editor.doc.is_dirty() {
                continue;
            }
            let index = entries.len();
            let caret = tab.editor.caret();
            let line = tab.editor.doc.char_to_line(caret);
            let column = caret - tab.editor.doc.line_to_char(line);
            entries.push(SnapshotEntry {
                path: tab.editor.doc.path().map(Path::to_path_buf),
                line,
                column,
                file: Snapshot::file_name(index),
            });
            buffers.push((
                Snapshot::file_name(index),
                tab.editor.doc.text_snapshot(),
            ));
        }
        self.snapshot_writer.submit(buffers, entries, now_key);
    }

    /// Takes the answer the writer thread left, if one is waiting.
    ///
    /// A set that was written records its key, so the next tick over the same
    /// buffers is skipped; a set that could not be written is said out loud,
    /// because it is recovery that is not there.
    fn poll_snapshot(&mut self) {
        let Some((key, result)) = self.snapshot_writer.poll() else {
            return;
        };
        match result {
            Ok(()) => {
                self.snapshot_key = key;
                self.close_warned = false;
            }
            Err(error) => {
                eprintln!("npp: the unsaved buffers could not be written aside: {error}");
            }
        }
    }

    /// Reopens the buffers a previous run left unsaved.
    ///
    /// Called once at startup, after the session has been restored. A buffer
    /// whose file is already open is replaced in place rather than opened twice,
    /// because the session and the snapshot describe the same tab and two copies
    /// of one file is how an edit gets lost.
    ///
    /// A buffer whose file has since been deleted comes back untitled. The path
    /// is lost, which is a nuisance; the text is not, which is the promise.
    fn restore_snapshot(&mut self, named: bool) {
        let snapshot = Snapshot::load();
        if snapshot.is_empty() {
            return;
        }
        // Another instance is running: the buffers are its *live* ones, not a
        // crash's leftovers, and reading them in would both duplicate its work
        // here and clear its recovery there.
        if Snapshot::owned_by_another() {
            return;
        }
        // A fresh start opens one empty buffer. It is not something the user
        // asked for, so it goes once there is something real to show instead.
        let placeholder = self.tabs.len() == 1
            && self.tabs[0].editor.doc.path().is_none()
            && !self.tabs[0].editor.doc.is_dirty()
            && self.tabs[0].editor.doc.len_chars() == 0;
        let mut restored = 0;
        for entry in &snapshot.entries {
            let Ok(text) = Snapshot::read_buffer(&entry.file) else {
                continue;
            };
            let existing = entry.path.as_ref().and_then(|path| {
                self.tabs
                    .iter()
                    .position(|tab| tab.editor.doc.path() == Some(path.as_path()))
            });
            // A file the launch named is still on its way in, and its tab holds
            // a read-only page of it. The recovered text is the whole buffer, so
            // it replaces the page, and the read-only -- which only ever
            // described a page -- goes with it. `finish_load` then leaves the
            // tab alone, because it has been written to.
            let arriving = entry
                .path
                .as_ref()
                .is_some_and(|path| self.loading.iter().any(|opening| opening.path() == path));
            if let Some(index) = existing {
                // Already open from the session: replace its text rather than
                // opening a second copy of the same file.
                let tab = &mut self.tabs[index];
                if arriving {
                    tab.editor.doc.set_read_only(false);
                }
                tab.editor.doc.set_text(&text);
                // The snapshot holds buffers that were dirty when it was taken,
                // but the file may have been saved since -- by this program in
                // another window, or by anything else. A buffer whose text
                // already matches its file comes back clean, or the marker
                // would be permanent and the snapshot would never empty.
                tab.editor.doc.mark_clean_if_unchanged();
                tab.style_all();
                tab.editor.goto_position(entry.line, entry.column);
                restored += 1;
                continue;
            }
            // A file that has since been deleted comes back untitled. The path
            // is lost, which is a nuisance; the text is not, which is the point.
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
        // Read once, and only once something came back: leaving it would restore
        // the same buffers again on the next launch, on top of whatever the user
        // has done since -- but clearing it when *nothing* could be read threw
        // away every entry's copy to recover nothing at all.
        if restored == 0 {
            return;
        }
        Snapshot::clear();
        if placeholder {
            self.tabs.remove(0);
        }
        // A file named on the command line is the one the user asked to see, so
        // the recovered buffers queue behind it instead of taking the front. The
        // rest of the command line is applied after this, and activates what it
        // opens, so only the first file would have been displaced.
        if !named {
            self.active = self.tabs.len() - 1;
        }
        self.after_tab_change();
        self.status.set_message(Some(format!(
            "Restored {restored} unsaved buffer(s) from the last session"
        )));
        println!("npp: restored {restored} unsaved buffer(s)");
    }

    /// The active tab.
    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    /// The active tab, mutably.
    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// Every open tab, in both panes.
    ///
    /// The focused pane's tabs first, then the other's. Commands that act on
    /// "all documents" — save all, close all, the disk watch, the session — have
    /// to see both, or a split would quietly hide half the open files.
    fn all_tabs(&mut self) -> impl Iterator<Item = &mut Tab> {
        let State { tabs, other, .. } = self;
        let second = other.as_mut().map(|pane| pane.tabs.iter_mut());
        tabs.iter_mut().chain(second.into_iter().flatten())
    }

    /// Rebuilds the tab strip titles from the open documents.
    fn sync_tabs(&mut self) {
        let tabs: Vec<TabInfo> = self
            .tabs
            .iter()
            .map(|tab| TabInfo {
                title: tab.strip_title(self.settings.tab_label_length),
                pinned: tab.pinned,
                colour: tab.colour,
                modified: tab.editor.doc.is_dirty(),
            })
            .collect();
        self.tab_bar.set_tabs(tabs, self.active);
    }

    /// Pushes the recent file list into the File menu.
    /// Points the Run menu at the saved commands.
    fn sync_macros(&mut self) {
        let labels = self.settings.macros.labels();
        self.menu.set_macros(&labels);
    }

    fn sync_runs(&mut self) {
        let labels: Vec<String> = self
            .settings
            .runs
            .commands()
            .iter()
            .map(|command| command.label())
            .collect();
        self.menu.set_runs(&labels);
    }

    /// Whether either pane already has a tab on `path`.
    ///
    /// Both panes, because a file opened in the other one is just as open: a row
    /// that reopened it there would be two buffers on one file.
    fn panes_hold(&self, path: &std::path::Path) -> bool {
        Self::tab_holding(&self.tabs, path).is_some()
            || self
                .other
                .as_ref()
                .is_some_and(|pane| Self::tab_holding(&pane.tabs, path).is_some())
    }

    fn sync_recent(&mut self) {
        // The count is a setting and the list is longer than it: the row says
        // how many of the remembered files the menu lists, and the slice is what
        // decides. `Action::OpenRecent` counts from the top of both, so the rows
        // that are shown still name the files they open.
        let names: Vec<String> = self
            .session
            .recent
            .iter()
            .take(self.settings.recent_count)
            .map(|path| match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned(),
                None => path.display().to_string(),
            })
            .collect();
        self.menu.set_recent(&names, self.settings.recent_submenu);
    }

    /// Opens `path` in a new tab and records it as recent.
    /// Opens what the command line asked for, after the first document is up.
    ///
    /// The first file is already open -- `State::new` took it, because the
    /// window has to exist before there is anywhere to put a document. This
    /// adds the rest, reads standard input when `-` was given, and moves the
    /// caret when `--line`/`--column` asked for it.
    fn apply_args(&mut self, args: &nn_app::cli::Args) {
        // A folder named on the command line is a workspace, not a document, and
        // only the switch says which of the two the user meant. Without it the
        // folder is refused and the message names the switch that would have
        // worked, which is the difference between a refusal and a puzzle.
        for path in &args.files {
            if !path.is_dir() {
                continue;
            }
            if args.open_folders_as_workspace {
                self.adopt_workspace(path);
            } else {
                self.status.set_message(Some(format!(
                    "{} is a folder: -openFoldersAsWorkspace shows it as the workspace",
                    path.display()
                )));
            }
        }
        for path in args.files.iter().skip(1) {
            if !path.is_dir() {
                self.open_path(path);
            }
        }
        if args.stdin {
            let mut text = String::new();
            if std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).is_ok() {
                self.tabs.push(Tab::new(Document::from_text(&text), &self.langs));
                self.active = self.tabs.len() - 1;
                self.after_tab_change();
            }
        }
        // Ghost typing writes into a document of its own rather than into a file
        // the line named, so the tab is made here -- before the loop below, which
        // is where `-L` and `-udl` reach a document this launch opened.
        let ghost_tab = self.start_ghost_tab(args);
        // The two switches that describe the documents rather than the window:
        // the files this launch named, and the pipe. A tab the session brought
        // back is not one of them, whatever it holds.
        let named: Vec<PathBuf> = args
            .files
            .iter()
            .map(|path| nn_app::paths::absolute(path))
            .collect();
        let language = args
            .language
            .as_deref()
            .and_then(nn_core::lang_by_name)
            .map(Language::Spec);
        // `-udl` wins over `-L`, and it wins by being applied second rather than
        // by either one being skipped: a name that matches no user-defined
        // language leaves the built-in one standing and says so, which is better
        // than a switch that quietly did nothing.
        let udl = match args.udl.as_deref() {
            Some(name) => match self.langs.by_name(name) {
                Some(index) => Some(Language::Udl(index)),
                None => {
                    self.status
                        .set_message(Some(format!("No user-defined language called {name}")));
                    None
                }
            },
            None => None,
        };
        for index in 0..self.tabs.len() {
            let opened = match self.tabs[index].editor.doc.path() {
                Some(path) => named.iter().any(|one| one == path),
                None => args.stdin || Some(index) == ghost_tab,
            };
            if !opened {
                continue;
            }
            if args.read_only {
                self.tabs[index].editor.doc.set_read_only(true);
            }
            // `-monitor` is the same set as `-ro`: the files this line named.
            if args.monitor {
                self.tabs[index].monitoring = true;
            }
            if let Some(language) = language {
                self.tabs[index].set_language(&self.langs, language);
            }
            if let Some(language) = udl {
                self.tabs[index].set_language(&self.langs, language);
            }
        }
        // `-fullReadOnly` is the whole run rather than the named files, so it is
        // outside that loop: the tabs the session brought back are documents
        // this launch opened too. The manual's wording is that the read-only can
        // still be toggled off and the document saved, which is `Edit >
        // Read-Only` doing its usual job, so nothing here locks it.
        if args.full_read_only {
            for tab in &mut self.tabs {
                tab.editor.doc.set_read_only(true);
            }
        }
        // `-monitoringMode` is the whole run, sessions included: the reference
        // added it because a recipe that wants every file watched cannot know
        // which ones the session will bring back.
        if args.monitor_all {
            for tab in &mut self.tabs {
                tab.monitoring = true;
            }
        }
        if let Some((line, column)) = args.caret() {
            self.tab_mut().editor.goto_position(line, column);
        }
        // Last, because a plugin's arguments usually name a document and this
        // is the first moment every document this launch opens is open.
        if let Some(message) = &args.plugin_message {
            self.deliver_plugin_message(message);
        }
        self.window.request_redraw();
    }

    /// Hands `message` to every running plugin, once.
    ///
    /// `-pluginMessage=`, and the only thing a plugin hears without a command
    /// being run. The string is the user's, so it goes to all of them and each
    /// one takes its own part of it: the manual's protocol is `Name_Arg=Value`
    /// pairs separated by semicolons, and this side never parses it. What the
    /// handlers log goes where their commands' logs go -- the terminal the
    /// window was started from -- because a launch argument has nobody at the
    /// bar to answer.
    fn deliver_plugin_message(&mut self, message: &str) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let text = tab.editor.doc.text();
        let context = Context {
            text: &text,
            caret: tab.editor.doc.char_to_byte(tab.editor.caret()),
            selection: (
                tab.editor.doc.char_to_byte(tab.editor.selection_start()),
                tab.editor.doc.char_to_byte(tab.editor.selection_end()),
            ),
            read_only: tab.editor.doc.is_read_only(),
        };
        for line in self.plugins.broadcast(&context, message) {
            println!("[plugin] {line}");
        }
    }

    /// Tells every running plugin that `event` has happened.
    ///
    /// The same words as `deliver_plugin_message`: each logged line goes to the
    /// terminal the window was started from, because none of these events has
    /// somebody at the bar to answer. The context is the document in front, or an
    /// empty one when there is no tab -- `Ready` and `Shutdown` arrive either side
    /// of any document.
    fn notify_plugins(&mut self, event: Notify) {
        // Nothing running means nothing to tell: the document is not copied for
        // an event nobody is listening to, which is the state of most windows.
        if !self.plugins.is_running() {
            return;
        }
        // And a document bigger than a plugin's memory cannot be handed over at
        // all -- the command path says so out loud, and this one would say it on
        // every tab switch -- so it is not copied here either.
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
        for line in self.plugins.notify(&context, event) {
            println!("[plugin] {line}");
        }
    }

    /// Opens the documents a second process asked for.
    ///
    /// The "already open" rule lives in `open_path`, so a request and a launch
    /// cannot disagree about it.
    fn open_request(&mut self, request: &nn_app::single::Request) {
        for path in &request.paths {
            self.open_path(std::path::Path::new(path));
        }
        if let Some((line, column)) = request.caret() {
            self.tab_mut().editor.goto_position(line, column);
        }
        self.window.request_redraw();
    }

    /// Tells a waiting `--wait` caller that `path` has closed.
    fn signal_closed(&self, path: &std::path::Path) {
        let Some(server) = &self.server else {
            return;
        };
        server.closed(&path.to_string_lossy());
    }

    /// The index of the tab in `tabs` that holds `path`, if one does.
    ///
    /// The comparison is on the stored path rather than on a canonical form,
    /// because a file that has been deleted still has to match the tab that is
    /// holding its text.
    fn tab_holding(tabs: &[Tab], path: &std::path::Path) -> Option<usize> {
        let open: Vec<Option<PathBuf>> = tabs
            .iter()
            .map(|tab| tab.editor.doc.path().map(|p| p.to_path_buf()))
            .collect();
        nn_app::single::find_open(&open, path)
    }

    /// Opens `path` in a new tab, or brings the tab that already holds it to the
    /// front.
    ///
    /// The second half is not a convenience. Two tabs on one file diverge the
    /// moment either is edited and the last save wins, so every way into the
    /// editor -- the command line, File > Open, a drop, a search hit, a request
    /// from a second process -- has to agree that a file is open at most once.
    /// The startup order is what made this worth writing down: the snapshot is
    /// restored before the command line is applied, so `npp notes.txt` on a
    /// file with unsaved work used to come up with the restored text in one tab
    /// and the disk text in the other.
    ///
    /// The other pane is searched too, and focused when it is the one holding
    /// the file, because a split is a view of the same set of documents.
    fn open_path(&mut self, path: &std::path::Path) {
        // Every way in -- the command line, a drop, a dialog answer, a request
        // from a second process -- has to agree on what "this file" means, and
        // the only form that still means the same file after a restart is the
        // absolute one. `npp test/01-object.json` used to leave a tab, a session
        // line and a recent entry all holding `test/01-object.json`, which named
        // a file only until the next launch.
        let path = &nn_app::paths::absolute(path);
        // A file named with the Session File Extension holds tabs and not text:
        // the session is read and the files it lists are opened in its place.
        // Checked before the tabs and before the opener, because this file is
        // never a document and must never become one -- the reference's own
        // sentence is `rather than showing and editing the contents of the file`.
        if path.exists()
            && nn_shared::filekind::is_session_file(&self.settings.session_ext, path)
        {
            self.load_session(path);
            return;
        }
        // The workspace row is the same idea against the panel: the file holds
        // projects rather than text, so it fills the three slots and opens the
        // first panel instead of becoming a tab.
        if path.exists()
            && nn_shared::filekind::is_workspace_file(&self.settings.workspace_ext, path)
        {
            self.load_workspace(path);
            return;
        }
        if let Some(index) = Self::tab_holding(&self.tabs, path) {
            self.active = index;
            self.after_tab_change();
            return;
        }
        if let Some(index) = self
            .other
            .as_ref()
            .and_then(|pane| Self::tab_holding(&pane.tabs, path))
        {
            self.focus_other();
            self.active = index;
            self.after_tab_change();
            return;
        }
        // A name that is not there opens a blank page that will create it on
        // the first save; anything else that cannot be read is still an error.
        self.notify_plugins(Notify::FileBeforeOpen);
        let existed = path.exists();
        if existed {
            // A file that is here comes in through the opener, which reads a
            // big one on a thread and hands back its first page to show
            // meanwhile. A name that is not there is a blank page below.
            match nn_core::opening::open(path) {
                Ok(mut opening) => {
                    let doc = opening.take_preview();
                    let complete = opening.complete;
                    self.session.push_recent(path);
                    self.sync_recent();
                    self.tabs.push(Tab::new(doc, &self.langs));
                    self.active = self.tabs.len() - 1;
                    self.after_tab_change();
                    self.notify_plugins(Notify::FileOpened);
                    if !complete {
                        self.status.set_message(Some(loading_line(&opening)));
                        self.loading.push(opening);
                    }
                }
                Err(err) => {
                    eprintln!("npp: cannot open {}: {err}", path.display());
                    self.status
                        .set_message(Some(format!("Cannot open {}: {err}", path.display())));
                }
            }
            return;
        }
        match Document::open(path) {
            Ok(doc) => {
                // A buffer for a file that has never been written is not a
                // recent file yet: the list is a history of what was opened,
                // and the first save is what earns the entry.
                if existed {
                    self.session.push_recent(path);
                    self.sync_recent();
                }
                self.tabs.push(Tab::new(doc, &self.langs));
                self.active = self.tabs.len() - 1;
                self.after_tab_change();
                self.notify_plugins(Notify::FileOpened);
            }
            // A recent entry can outlive the file it names, and a click that
            // does nothing looks like a broken menu rather than a missing file.
            Err(err) => {
                eprintln!("npp: cannot open {}: {err}", path.display());
                self.status
                    .set_message(Some(format!("Cannot open {}: {err}", path.display())));
            }
        }
    }

    /// Opens every file a dialog answered with.
    ///
    /// One place rather than a loop at each call site, because "open several"
    /// has to mean the same thing whether the answer came from the system
    /// dialog or from the built-in browser. `open_path` still decides what
    /// "already open" means, and the last file opened is the one left in front,
    /// which is what a user who picked a list expects to be looking at.
    ///
    /// It is also where the last used directory is recorded rather than in
    /// `open_path`, because the Default Directory row is about answered
    /// dialogs: a file the command line named, a drop or a search hit says
    /// where the file is, not where the user would like the next dialog to
    /// start, and remembering those would make the row answer a question
    /// nobody asked it.
    fn open_files(&mut self, paths: &[std::path::PathBuf]) {
        if let Some(first) = paths.first() {
            self.session.remember_directory(first);
        }
        for path in paths {
            self.open_path(path);
        }
    }

    /// Writes the open tabs and their caret positions to the session file.
    ///
    /// Untitled tabs have no path to restore, so they are dropped; the active
    /// index is remapped to the nearest surviving tab.
    fn save_session(&mut self) {
        // `-nosession` covers both directions. A run that did not read the file
        // is not the run that should replace it: the tabs it would write are
        // this launch's, and the next start would reopen them instead of the
        // ones this one took away.
        //
        // Save Session... is not this function: that one writes the file the
        // user names, and a switch on the command line does not refuse an
        // instruction given later.
        if self.no_session {
            return;
        }
        let session = self.session_now();
        session.save();
        self.session = session;
    }

    /// The session as it stands: every tab with a path, and the active index.
    ///
    /// Split out of `save_session` so that "save the session" and "save a session
    /// file" cannot disagree about what is open.
    fn session_now(&self) -> Session {
        let mut session = self.session.clone();
        session.tabs.clear();
        let mut active = 0;
        let mut kept = 0;
        // The focused pane's tabs come first, so the active index still points at
        // the document the user was looking at when the session is restored.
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
                wrap: tab.editor.doc.wrap(),
                view: TabView::capture(
                    &tab.editor.doc,
                    tab.editor.viewport.first_line,
                    tab.editor.viewport.x_to_column(tab.editor.viewport.scroll_x),
                ),
            });
        }
        if let Some(other) = &self.other {
            for tab in &other.tabs {
                let Some(path) = tab.editor.doc.path() else {
                    continue;
                };
                session.tabs.push(SessionTab {
                    path: path.to_path_buf(),
                    line: tab.editor.caret_line(),
                    column: tab.editor.caret_column(),
                    pinned: tab.pinned,
                    colour: tab.colour,
                    language: Some(tab.language.name(&self.langs)),
                    wrap: tab.editor.doc.wrap(),
                    view: TabView::capture(
                        &tab.editor.doc,
                        tab.editor.viewport.first_line,
                        tab.editor.viewport.x_to_column(tab.editor.viewport.scroll_x),
                    ),
                });
            }
        }
        session.active = active;
        session
    }

    /// Opens an empty document in a new tab.
    fn new_tab(&mut self) {
        let tab = blank_tab(&self.settings, &self.langs);
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.after_tab_change();
    }

    /// Pins or unpins the active tab.
    ///
    /// Pinning moves the tab to the front of the strip, after any tabs already
    /// pinned. The move is what makes the pin useful: a pinned tab that stayed
    /// where it was would still be findable, but the strip would not show the
    /// user's own ordering of what matters.
    ///
    /// The tab is moved in `self.tabs` rather than sorted at draw time, so the
    /// strip index and the tab index stay the same number. A strip that
    /// reordered itself would need a mapping from every click back to a tab, and
    /// a mapping that is wrong once is a click that closes the wrong document.
    fn pin_tab(&mut self) {
        let pinned = !self.tabs[self.active].pinned;
        self.tabs[self.active].pinned = pinned;
        if pinned {
            let tab = self.tabs.remove(self.active);
            // After the last pinned tab, so pinning twice keeps the order the
            // user pinned them in.
            let at = self.tabs.iter().take_while(|tab| tab.pinned).count();
            self.tabs.insert(at, tab);
            self.active = at;
        }
        self.after_tab_change();
        let title = self.tabs[self.active].title();
        self.status
            .set_message(Some(nn_shared::host::pin_state(pinned, &title)));
    }

    /// Steps the active tab through the colours, wrapping back to none.
    fn cycle_tab_colour(&mut self) {
        let colour = self.tabs[self.active].colour.next();
        self.paint_tab(colour);
    }

    /// Closes the active tab, keeping at least one open.
    ///
    /// A document with unsaved changes is asked about first: the buffer in the
    /// tab is the only place that text exists, and a Close that dropped it
    /// silently would be the one command in the window that destroys work
    /// without saying so. Everything else ends at [`App::close_tab_now`], so a
    /// clean document closes on one keystroke as it always has.
    fn close_tab(&mut self) {
        if self.tabs[self.active].pinned {
            self.status
                .set_message(Some(nn_shared::host::tab_pinned().to_string()));
            return;
        }
        if !self.tabs[self.active].editor.doc.is_dirty() {
            self.close_tab_now();
            return;
        }
        let question = match self.tabs[self.active].editor.doc.path() {
            Some(path) => {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                self.tr_with(nn_shared::host::SAVE_CHANGES, &name)
            }
            None => self.tr(nn_shared::host::SAVE_NEW_FILE),
        };
        self.confirm
            .ask(&question, &nn_shared::host::CLOSE_ANSWERS);
        self.window.request_redraw();
    }

    /// The rest of a close: the tab goes, and the pane it was in tidies up.
    ///
    /// Split out of [`App::close_tab`] because the answer to the question
    /// arrives several events later, and a close that had to be asked about has
    /// to finish the same way an unasked one does.
    fn close_tab_now(&mut self) {
        // The document in front is the one going, so it is the one a handler is
        // handed -- before it is out of the strip, which is when its text is
        // still readable.
        self.notify_plugins(Notify::FileBeforeClose);
        // Before the tab goes: a `--wait` caller is blocked on this path, and
        // the path is only readable while the tab still exists.
        if let Some(path) = self.tabs[self.active].editor.doc.path() {
            let path = path.to_path_buf();
            self.signal_closed(&path);
        }
        // Notepad++ closes a view with its last document: closing the only tab
        // of one side collapses the split and lets the other side fill the
        // window, rather than leaving an empty pane with an empty tab strip.
        if self.other.is_some() && self.tabs.len() == 1 {
            // The pane that survives is the other one, so its fields move into
            // the focused slot before the split is dropped.
            if let Some(mut kept) = self.other.take() {
                std::mem::swap(&mut self.tabs, &mut kept.tabs);
                std::mem::swap(&mut self.active, &mut kept.active);
                std::mem::swap(&mut self.view, &mut kept.view);
                std::mem::swap(&mut self.tab_bar, &mut kept.tab_bar);
            }
            self.split = Split::None;
            self.focused_second = false;
            self.after_tab_change();
            self.resize_view();
            self.window.request_redraw();
            return;
        }
        if self.tabs.len() == 1 && self.settings.tab_exit_on_last {
            // The window goes with its last document, through the same exit the
            // Quit row takes: the snapshot and the session are written first, so
            // closing the last tab is never a decision to throw work away.
            nn_shared::host::Host::quit(self);
        }
        if self.tabs.len() == 1 {
            // The blank page that takes the closed document's place is a new
            // tab, so the old one's stamp leaves the order with it.
            self.mru.forget(self.tabs[0].stamp);
            self.tabs[0] = blank_tab(&self.settings, &self.langs);
            self.active = 0;
        } else {
            // The closed document's stamp goes with it, so the order does not
            // grow into a history of documents nothing can show. `order` drops
            // it anyway; this is what keeps the list short in a long session.
            self.mru.forget(self.tabs[self.active].stamp);
            self.tabs.remove(self.active);
            if self.active >= self.tabs.len() {
                self.active = self.tabs.len() - 1;
            }
        }
        self.notify_plugins(Notify::FileClosed);
        self.after_tab_change();
    }

    /// Answers the question box.
    fn answer_confirm(&mut self, index: usize) {
        self.confirm.close();
        if let Some(path) = self.reload_pending.take() {
            // Keep first, Reload second, for the reason the answers are in that
            // order at all: reloading is the answer that loses text.
            let said = if index == 0 {
                self.keep_disk_change(&path);
                nn_shared::host::disk_conflicts(1)
            } else if self.adopt_disk_change(&path) {
                nn_shared::host::disk_reloaded(1)
            } else {
                "The file could not be read again".to_string()
            };
            self.status.set_message(Some(said));
            self.ask_next_reload();
            self.window.request_redraw();
            return;
        }
        if self.pending_update {
            self.pending_update = false;
            if index == 0 {
                // The install runs on its own thread from here: downloading ten
                // megabytes in the event handler would freeze the window for as
                // long as the network takes.
                self.updates.start_install();
                self.show_update_box();
            } else {
                self.update_box = false;
                if let Some(line) = self.updates.status() {
                    self.status.set_message(Some(line));
                }
            }
            self.window.request_redraw();
            return;
        }
        if self.pending_save_all {
            self.pending_save_all = false;
            match nn_shared::host::save_all_answer(index) {
                nn_shared::host::SaveAllAnswer::Save => self.save_all_now(),
                nn_shared::host::SaveAllAnswer::NotNow => {
                    let said = nn_shared::host::save_all_declined().to_string();
                    self.status.set_message(Some(said));
                }
                nn_shared::host::SaveAllAnswer::Always => {
                    // The row that asked becomes the row the answer clears, and
                    // it is written through the dialog's own copy: a value
                    // stored anywhere else would leave the panel drawing a tick
                    // the file no longer has.
                    let mut settings = self.prefs.settings().clone();
                    settings.save_all_confirm = false;
                    self.prefs.set_settings(settings);
                    self.apply_settings();
                    self.save_all_now();
                    let said = nn_shared::host::save_all_stopped_asking().to_string();
                    self.status.set_message(Some(said));
                }
            }
            self.window.request_redraw();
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
                    let said = nn_shared::closeall::needs_name().to_string();
                    self.status.set_message(Some(said));
                }
                nn_shared::closeall::Outcome::Stop => {
                    let said = nn_shared::closeall::cancelled().to_string();
                    self.status.set_message(Some(said));
                }
            }
            self.window.request_redraw();
            return;
        }
        if self.pending_replace.is_some() {
            if index == 0 {
                self.replace_now();
            } else {
                self.pending_replace = None;
                self.status
                    .set_message(Some("Replace in files cancelled".to_string()));
            }
            self.window.request_redraw();
            return;
        }
        match close_answer(index) {
            CloseAnswer::Save => self.save_then_close(),
            CloseAnswer::Discard => self.close_tab_now(),
            CloseAnswer::Stay => {}
        }
        self.window.request_redraw();
    }

    /// Stores the backup directory a prompt was given.
    ///
    /// It is written through the preferences dialog's own settings, because that
    /// is the copy the dialog behind the field is drawing from: a value stored
    /// anywhere else would be a row that changed nothing until the dialog was
    /// reopened.
    fn set_backup_directory(&mut self, typed: &str) {
        let mut settings = self.prefs.settings().clone();
        match nn_shared::prefs::set_backup_dir(&mut settings, typed) {
            Ok(true) => {
                self.prefs.set_settings(settings);
                self.apply_settings();
            }
            Ok(false) => {}
            Err(reason) => {
                self.status.set_message(Some(reason.to_string()));
                self.window.request_redraw();
            }
        }
    }

    /// Stores what the Word Characters row was answered with.
    ///
    /// A refusal is a sentence in the status bar rather than a silently cleaned
    /// field: the manual warns about spaces here, and a reader who typed one
    /// should be told which character was the problem.
    fn set_word_chars(&mut self, typed: &str) {
        let mut settings = self.prefs.settings().clone();
        match nn_shared::prefs::set_word_chars(&mut settings, typed) {
            Ok(true) => {
                self.prefs.set_settings(settings);
                self.apply_settings();
            }
            Ok(false) => {}
            Err(reason) => {
                self.status.set_message(Some(reason.to_string()));
                self.window.request_redraw();
            }
        }
    }

    /// Stores what the Custom Date Time Format row was answered with.
    ///
    /// The rule is the shared one, so the terminal writes the same line for the
    /// same answer and an empty field puts the same default back.
    fn set_datetime_format(&mut self, typed: &str) {
        let mut settings = self.prefs.settings().clone();
        if nn_shared::prefs::set_datetime_format(&mut settings, typed) {
            self.prefs.set_settings(settings);
            self.apply_settings();
        }
    }

    /// Stores what the Session File Extension row was answered with.
    ///
    /// The rule and the refusal are the shared ones, so both front-ends write
    /// the same line and refuse the same answer.
    fn set_session_ext(&mut self, typed: &str) {
        let mut settings = self.prefs.settings().clone();
        match nn_shared::prefs::set_session_ext(&mut settings, typed) {
            Ok(true) => {
                self.prefs.set_settings(settings);
                self.apply_settings();
            }
            Ok(false) => {}
            Err(reason) => {
                self.status.set_message(Some(reason.to_string()));
                self.window.request_redraw();
            }
        }
    }

    /// Stores what the Workspace File Extension row was answered with.
    fn set_workspace_ext(&mut self, typed: &str) {
        let mut settings = self.prefs.settings().clone();
        match nn_shared::prefs::set_workspace_ext(&mut settings, typed) {
            Ok(true) => {
                self.prefs.set_settings(settings);
                self.apply_settings();
            }
            Ok(false) => {}
            Err(reason) => {
                self.status.set_message(Some(reason.to_string()));
                self.window.request_redraw();
            }
        }
    }

    /// Adds what the Language Extensions and Words row was answered with.
    ///
    /// The rule and the file are `nn_shared::userlang`'s, so both front-ends
    /// write the same line into the same file. What is this shell's is the
    /// refresh: a word that was not a keyword a moment ago is one now, and only
    /// a new lexer draws it, so every tab wearing that language is put back on
    /// it through another one -- `set_language` does nothing when the choice has
    /// not changed, and what changed is the words behind it.
    fn set_language_additions(&mut self, typed: &str) {
        let name = self.tab().language_name(&self.langs);
        match nn_shared::userlang::add(&name, typed) {
            Ok(line) => {
                let langs = self.langs.clone();
                for tab in self.all_tabs() {
                    if tab.language_name(&langs) != name {
                        continue;
                    }
                    if let Language::Spec(index) = tab.language {
                        tab.set_language(&langs, Language::BuiltIn);
                        tab.set_language(&langs, Language::Spec(index));
                    }
                }
                self.status.set_message(Some(format!("{name}: {line}")));
                self.window.request_redraw();
            }
            Err(reason) => {
                self.status.set_message(Some(reason));
                self.window.request_redraw();
            }
        }
    }

    /// Stores what the Vertical Edges row was answered with.
    fn set_edge_columns(&mut self, typed: &str) {
        let mut settings = self.prefs.settings().clone();
        if !nn_shared::prefs::set_edge_columns(&mut settings, typed) {
            return;
        }
        self.prefs.set_settings(settings);
        self.apply_settings();
    }

    /// Stores what the Auto-Insert Pairs row was answered with.
    fn set_auto_pairs(&mut self, typed: &str) {
        let mut settings = self.prefs.settings().clone();
        match nn_shared::prefs::set_auto_pairs(&mut settings, typed) {
            Ok(true) => {
                self.prefs.set_settings(settings);
                self.apply_settings();
            }
            Ok(false) => {}
            Err(reason) => {
                self.status.set_message(Some(reason.to_string()));
                self.window.request_redraw();
            }
        }
    }

    /// Saves the document in front, then closes it.
    ///
    /// An untitled buffer has nowhere to be written yet, so the answer is a Save
    /// As prompt with the close remembered: the write happens from the dialog's
    /// callback, which knows nothing about the question that opened it.
    fn save_then_close(&mut self) {
        if self.tab().editor.doc.path().is_none() {
            self.close_after_save = true;
            self.save_as_prompt();
            return;
        }
        self.save_active();
        if self.tab().editor.doc.is_dirty() {
            // The write failed, so the tab stays: closing it now would be the
            // loss the question was asked to prevent.
            let name = self
                .tab()
                .editor
                .doc
                .path()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            self.status
                .set_message(Some(format!("save failed: {name}")));
            return;
        }
        self.close_tab_now();
    }

    /// Saves every tab that has a path, and reports how many were written.
    ///
    /// Untitled tabs are skipped rather than prompted for: a save-all that stops
    /// to ask for a filename is not a save-all.
    /// Saves every named document, asking first when the preference says so.
    ///
    /// The question is the manual's: `Yes` writes, `No` writes nothing this
    /// time and asks again on the next press, `Always Yes` writes and clears the
    /// preference that asked. Off by default, so the command is the one
    /// keystroke it has always been until somebody ticks the row.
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
            self.window.request_redraw();
            return;
        }
        self.save_all_now();
    }

    fn save_all_now(&mut self) {
        let mut saved = 0;
        let mut failed = 0;
        let settings = self.settings.clone();
        // A group is only clean once its file is written, so the groups are
        // collected from the tabs that saved rather than from every tab on
        // screen: a failed write has to keep its pencil.
        let mut written: Vec<u64> = Vec::new();
        for tab in self.all_tabs() {
            if tab.editor.doc.path().is_none() {
                continue;
            }
            match write_tab(tab, &settings) {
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
        self.status
            .set_message(Some(nn_shared::host::saved_files(saved, failed)));
        self.update_title();
    }

    /// Closes every tab for which `keep` returns false.
    ///
    /// Refuses when any tab it would close has unsaved changes, the same way
    /// Close All does and for the same reason: there is no save prompt, so a
    /// bulk close that went ahead would silently drop edits. The message names
    /// the count rather than the files, because the tab strip already shows
    /// which ones are dirty.
    ///
    /// Only the focused pane is touched. A bulk close that reached across a
    /// split would be closing documents the user is not looking at.
    fn close_tabs_where(&mut self, keep: impl Fn(usize) -> bool) {
        // A pinned tab is never doomed, whatever the predicate says. That is the
        // whole promise of pinning: a bulk close cannot take it.
        let doomed: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| !keep(i) && !self.tabs[i].pinned)
            .collect();
        if doomed.is_empty() {
            return;
        }
        let dirty = doomed
            .iter()
            .filter(|&&i| self.tabs[i].editor.doc.is_dirty())
            .count();
        if dirty > 0 {
            self.status
                .set_message(Some(nn_shared::host::unsaved_tabs(dirty)));
            return;
        }
        // One event per doomed tab, before any of them goes: the handler is
        // handed the document in front, so the note it writes is about that one.
        for _ in 0..doomed.len() {
            self.notify_plugins(Notify::FileBeforeClose);
        }
        // Back to front, so the indices of the tabs still to remove stay valid.
        for &index in doomed.iter().rev() {
            if let Some(path) = self.tabs[index].editor.doc.path() {
                let path = path.to_path_buf();
                self.signal_closed(&path);
            }
            self.mru.forget(self.tabs[index].stamp);
            self.tabs.remove(index);
        }
        // The premise the index arithmetic needs -- that the tab in front
        // survived -- is false for `Close All But Pinned` and `Close All
        // Unchanged`: both name tabs they cannot keep, and a single clean
        // unpinned tab is the trivial case of it. What is left is the nearest
        // tab to where the one in front stood, and a pane whose every tab went
        // gets the blank page `close_tab_now` gives it. An index past the end is
        // a panic in `tab()`, and the release profile aborts on a panic.
        match active_after_close(self.active, &doomed, self.tabs.len()) {
            None => {
                self.tabs.push(blank_tab(&self.settings, &self.langs));
                self.active = 0;
            }
            Some(active) => self.active = active,
        }
        self.after_tab_change();
    }

    /// Closes every tab, asking about each one that holds an edit first.
    ///
    /// The manual's own question, once per document in strip order, with `Yes`,
    /// `No`, `Cancel` and `Yes to All`; the sequence is `nn_shared::closeall`'s,
    /// so the terminal asks the same ones. Nothing is written until the last
    /// question has an answer, which is why `Cancel` leaves every file as it was.
    fn close_all(&mut self) {
        // One question per dirty document, in strip order, with the manual's
        // four answers. The sequence is `nn_shared::closeall`'s. A pinned tab is
        // not asked about, because the close leaves it where it is.
        let dirty: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| !tab.pinned && tab.editor.doc.is_dirty())
            .map(|(index, _)| index)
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
        // Escape is `Cancel`: a key pressed to put a box away must not be the one
        // that drops a document's edits.
        self.confirm
            .ask_cancelling(&question, &answers, nn_shared::closeall::ANSWERS.len() - 2);
        self.window.request_redraw();
    }

    /// Writes the documents the reader said `Yes` about, then closes the set.
    fn finish_close_all(&mut self, save: &[usize], discard: &[usize]) {
        for &index in save {
            let tab = &mut self.tabs[index];
            if tab.editor.doc.path().is_some() && tab.editor.doc.save().is_err() {
                let name = tab
                    .editor
                    .doc
                    .path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                self.status
                    .set_message(Some(format!("{name} could not be written")));
                return;
            }
        }
        let _ = discard;
        self.close_all_now();
    }

    /// The document a ghost-type launch writes into, if it asked for one.
    ///
    /// The text is resolved here rather than on the first frame, so a name that
    /// matches no quote -- or a file that cannot be read -- is said on the bar
    /// before anything is typed, and no empty tab is left for it.
    fn start_ghost_tab(&mut self, args: &nn_app::cli::Args) -> Option<usize> {
        let request = args.ghost.as_ref()?;
        let script = match nn_shared::ghost::script(request, args.ghost_speed, ghost_seed()) {
            Ok(script) => script,
            Err(said) => {
                self.status.set_message(Some(said));
                return None;
            }
        };
        let tab = blank_tab(&self.settings, &self.langs);
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.after_tab_change();
        self.ghost = Some(nn_shared::ghost::Typist::new(script));
        self.ghost_at = std::time::Instant::now();
        Some(self.active)
    }

    /// Types a quote in a tab of its own, which is the About box's Easter egg.
    fn type_quote(&mut self, request: &nn_shared::ghost::Request) {
        match nn_shared::ghost::script(request, nn_shared::ghost::Speed::Fast, ghost_seed()) {
            Ok(script) => {
                let tab = blank_tab(&self.settings, &self.langs);
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
                self.after_tab_change();
                self.ghost = Some(nn_shared::ghost::Typist::new(script));
                self.ghost_at = std::time::Instant::now();
            }
            Err(said) => self.status.set_message(Some(said)),
        }
    }

    /// The quote a selection names, when the Easter eggs are allowed.
    ///
    /// One line and nothing else: a selection that wraps a line is a paragraph
    /// being read, not a name being typed.
    fn selected_quote(&mut self) -> Option<nn_shared::ghost::Request> {
        if !self.eggs {
            return None;
        }
        let name = self.tabs.get(self.active)?.editor.selected_text();
        let name = name.trim().to_string();
        if name.is_empty() || name.contains('\n') {
            return None;
        }
        nn_shared::ghost::named(&name)?;
        Some(nn_shared::ghost::Request::Quote(name))
    }

    /// Appends the next stretch of the ghost typing, if one is running.
    ///
    /// The text goes in through the editor rather than through the paste path: a
    /// paste is a macro step and a clipboard event, and a launch that types for
    /// the reader is neither.
    fn type_ghost(&mut self) {
        let Some(mut typist) = self.ghost.take() else {
            return;
        };
        let now = std::time::Instant::now();
        let dt = now
            .saturating_duration_since(self.ghost_at)
            .as_secs_f32()
            .clamp(0.0, 0.25);
        self.ghost_at = now;
        let chunk = typist.advance(dt).to_string();
        let done = typist.done();
        if !chunk.is_empty() {
            // The window's own edit path, which re-lexes from the line the caret
            // was on and refreshes everything an edit can move. Not `edit`: a
            // macro has no business recording what a launch typed.
            self.after_edit(|editor| {
                editor.insert(&chunk);
            });
        }
        if !done {
            self.ghost = Some(typist);
        } else {
            self.window.request_redraw();
        }
    }

    /// The close itself, once no question is left.
    fn close_all_now(&mut self) {
        // Closing everything collapses the split: an empty pane has no tab strip
        // and no document, and every invariant here assumes `tabs` is non-empty.
        self.other = None;
        self.split = Split::None;
        self.focused_second = false;
        // Pinned tabs survive, which is what pinning is for. They are already at
        // the front of the strip, so keeping the prefix keeps their order.
        let kept = self.tabs.iter().take_while(|tab| tab.pinned).count();
        for tab in &self.tabs[kept..] {
            if let Some(path) = tab.editor.doc.path() {
                let path = path.to_path_buf();
                self.signal_closed(&path);
            }
        }
        self.tabs.truncate(kept);
        if self.tabs.is_empty() {
            let tab = blank_tab(&self.settings, &self.langs);
            self.tabs.push(tab);
        }
        self.active = 0;
        self.after_tab_change();
        self.resize_view();
    }

    /// Hands the active tab's file to the desktop's default application.
    ///
    /// Distinct from `open_containing_folder`: this opens the file, not the
    /// folder, which is what a user checking a rendered HTML page wants.
    fn open_in_default_viewer(&mut self) {
        let Some(path) = self.tab().editor.doc.path().map(|p| p.to_path_buf()) else {
            self.status
                .set_message(Some(nn_shared::host::no_file().into()));
            return;
        };
        match nn_app::desktop::open_path(&path) {
            Ok(()) => self
                .status
                .set_message(Some(nn_shared::host::opened(&path))),
            Err(err) => self
                .status
                .set_message(Some(nn_shared::host::cannot_open(&err))),
        }
    }

    /// Opens a terminal in the active tab's directory.
    ///
    /// `shell` names the program to run inside it; `None` means the login shell.
    /// The two menu rows that reach here are Notepad++'s `cmd` and `PowerShell`,
    /// which on this platform are the same terminal with a different program in
    /// it. A missing program is reported rather than silently ignored, because a
    /// terminal that opens and immediately closes looks like a crash.
    fn open_terminal_here(&mut self, shell: Option<&str>) {
        let Some(dir) = self
            .tab()
            .editor
            .doc
            .path()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
        else {
            self.status.set_message(Some("This tab has no folder".into()));
            return;
        };
        match nn_app::desktop::open_terminal(&dir, shell) {
            Ok(()) => self.status.set_message(Some(format!(
                "Opened {} in {}",
                nn_app::desktop::shell_name(shell),
                dir.display()
            ))),
            Err(err) => self
                .status
                .set_message(Some(format!("Cannot open a terminal: {err}"))),
        }
    }

    /// Writes a copy of the active document without moving the tab.
    ///
    /// The tab keeps its own path and its dirty flag: a copy is a copy, and a
    /// user who asked for one did not ask to start editing the new file.
    fn save_copy_as(&mut self, path: &std::path::Path) {
        let text = self.tab().editor.doc.text();
        match std::fs::write(path, text.as_bytes()) {
            Ok(()) => self
                .status
                .set_message(Some(format!("Copied to {}", path.display()))),
            Err(err) => self
                .status
                .set_message(Some(format!("Cannot write {}: {err}", path.display()))),
        }
    }

    /// Renames the active tab's file on disk and follows it.
    ///
    /// A bare name is taken as a sibling of the current file, which is what a
    /// user typing `notes.txt` into a rename box means. A path with a separator
    /// is taken as given, so the file can also be moved.
    fn rename_to(&mut self, path: &std::path::Path) {
        let Some(old) = self.tab().editor.doc.path().map(|p| p.to_path_buf()) else {
            self.status.set_message(Some("This tab has no file".into()));
            return;
        };
        let target = if path.components().count() == 1 {
            old.with_file_name(path)
        } else {
            path.to_path_buf()
        };
        if target == old {
            return;
        }
        if target.exists() {
            self.status
                .set_message(Some(format!("{} already exists", target.display())));
            return;
        }
        match std::fs::rename(&old, &target) {
            Ok(()) => {
                self.tabs[self.active].editor.doc.set_path(&target);
                self.session.push_recent(&target);
                self.sync_recent();
                self.update_title();
                self.status
                    .set_message(Some(format!("Renamed to {}", target.display())));
            }
            Err(err) => self
                .status
                .set_message(Some(format!("Cannot rename: {err}"))),
        }
    }

    /// Moves the active tab's file to the desktop trash and closes the tab.
    ///
    /// The tab is closed rather than left pointing at a file that is no longer
    /// there: a tab whose path does not exist would fail on the next save, and
    /// the user has just said they do not want the file.
    fn move_to_trash(&mut self) {
        let Some(path) = self.tab().editor.doc.path().map(|p| p.to_path_buf()) else {
            self.status.set_message(Some("This tab has no file".into()));
            return;
        };
        if self.tab().editor.doc.is_dirty() {
            self.status
                .set_message(Some("Save or revert the file before deleting it".into()));
            return;
        }
        match nn_app::desktop::trash(&path) {
            Ok(where_to) => {
                self.signal_closed(&path);
                self.close_tab();
                self.status.set_message(Some(format!(
                    "Moved {} to the trash",
                    where_to.display()
                )));
            }
            Err(err) => self
                .status
                .set_message(Some(format!("Cannot move to the trash: {err}"))),
        }
    }

    /// Reads a session file and opens the tabs it names.
    fn load_session(&mut self, path: &std::path::Path) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) => {
                self.status
                    .set_message(Some(format!("Cannot read {}: {err}", path.display())));
                return;
            }
        };
        let session = nn_app::Session::parse(&text);
        let before = self.tabs.len();
        for tab in &session.tabs {
            // A session that names another session would open it and not the
            // tabs it lists, which is recursion rather than a session. Notepad++
            // drops those entries for the same reason.
            if nn_shared::filekind::is_session_file(&self.settings.session_ext, &tab.path) {
                continue;
            }
            self.open_path(&tab.path);
        }
        let opened = self.tabs.len().saturating_sub(before);
        self.status.set_message(Some(format!(
            "Loaded {opened} of {} tab(s) from {}",
            session.tabs.len(),
            path.display()
        )));
    }

    /// Reads `path` as a workspace: its projects become the three slots, and
    /// the first panel shows what it names.
    ///
    /// Notepad++ gives one slot the file's path and reads that slot from it.
    /// This build has no per-slot file, so the file loads as the whole list: the
    /// slots become what the file holds and the panel opens on the first. A file
    /// that names no project is refused rather than emptying what the reader
    /// had, because an empty panel is a state to choose and not one to land in.
    fn load_workspace(&mut self, path: &std::path::Path) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) => {
                self.status
                    .set_message(Some(format!("Cannot read {}: {err}", path.display())));
                return;
            }
        };
        let projects = nn_core::project::Projects::parse(&text);
        if projects.projects.is_empty() {
            self.status
                .set_message(Some(format!("{} names no project", path.display())));
            return;
        }
        let count = projects.projects.len();
        self.projects = projects;
        self.save_projects();
        self.open_project_panel(0);
        self.status.set_message(Some(format!(
            "Loaded {count} project(s) from {}",
            path.display()
        )));
    }

    /// Writes the open tabs to a session file the user names.
    ///
    /// Distinct from `save_session`, which writes the session the editor restores
    /// on the next start. This one is a snapshot the user keeps, so it is written
    /// where they said and the live session is left alone.
    fn write_session_file(&mut self, path: &std::path::Path) {
        let session = self.session_now();
        match std::fs::write(path, session.render()) {
            Ok(()) => self.status.set_message(Some(format!(
                "Saved {} tab(s) to {}",
                session.tabs.len(),
                path.display()
            ))),
            Err(err) => self
                .status
                .set_message(Some(format!("Cannot write {}: {err}", path.display()))),
        }
    }

    /// A panel tree from `roots`, following links when the row says so.
    ///
    /// One function rather than the flag repeated at each of the three places a
    /// tree is built: the Folder as Workspace panel and the ten project panels
    /// are scanned by the same scan and answer the same preference.
    fn panel_tree(&self, roots: &[std::path::PathBuf]) -> Tree {
        Tree::scan(roots).with_follow_symlinks(self.settings.follow_symlinks)
    }

    /// Adopts a directory as the workspace root and shows the panel.
    fn adopt_workspace(&mut self, path: &std::path::Path) {
        if !path.is_dir() {
            self.status
                .set_message(Some(format!("{} is not a folder", path.display())));
            return;
        }
        let tree = self.panel_tree(&[path.to_path_buf()]);
        self.folder.show(tree, "Folder as Workspace");
        // The panel is now showing a plain folder, not a project, so the project
        // it was showing before must not come back on the next refresh.
        self.workspace = None;
        self.resize_view();
        self.status
            .set_message(Some(format!("Workspace: {}", path.display())));
    }

    /// Re-reads the active tab from disk, discarding unsaved changes.
    fn reload(&mut self) {
        let Some(path) = self.tab().editor.doc.path().map(|p| p.to_path_buf()) else {
            self.status
                .set_message(Some("Nothing to reload: this tab has no file".into()));
            return;
        };
        self.notify_plugins(Notify::FileBeforeLoad);
        match Document::from_file(&path) {
            Ok(mut doc) => {
                doc.set_read_only(self.tab().editor.doc.is_read_only());
                self.tabs[self.active] = Tab::new(doc, &self.langs);
                self.after_tab_change();
                self.status
                    .set_message(Some(format!("Reloaded {}", path.display())));
            }
            Err(err) => {
                self.notify_plugins(Notify::FileLoadFailed);
                self.status
                    .set_message(Some(format!("Cannot reload: {err}")))
            }
        }
    }

    /// Copies the active tab's path to the clipboard.
    fn copy_path(&mut self) {
        let Some(path) = self.tab().editor.doc.path().map(|p| p.to_path_buf()) else {
            self.status
                .set_message(Some(nn_shared::host::no_file().into()));
            return;
        };
        self.copy_to_clipboard(path.display().to_string());
        self.status
            .set_message(Some(nn_shared::host::copied(&path)));
    }

    /// Hands the active tab's directory to the desktop's file manager.
    fn open_containing_folder(&mut self) {
        let Some(dir) = self
            .tab()
            .editor
            .doc
            .path()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
        else {
            self.status
                .set_message(Some(nn_shared::host::no_folder().into()));
            return;
        };
        match std::process::Command::new("xdg-open").arg(&dir).spawn() {
            Ok(_) => self
                .status
                .set_message(Some(nn_shared::host::opened(&dir))),
            Err(err) => self
                .status
                .set_message(Some(nn_shared::host::cannot_open_folder(&err))),
        }
    }

    /// Changes the line-ending mode the next save will write.
    fn set_eol(&mut self, eol: EolMode) {
        self.tab_mut().editor.doc.set_eol(eol);
        self.update_title();
    }

    /// Reinterprets the active document's bytes as `encoding`.
    ///
    /// The file is not touched: the same bytes are read again under a different
    /// assumption, which is the only way to recover a file whose encoding was
    /// guessed wrong. A buffer with unsaved edits is not re-read — the edits
    /// would be lost — so the encoding is only recorded for the next save and
    /// the status bar says so rather than pretending the text changed.
    fn reinterpret(&mut self, encoding: Encoding) {
        let message = {
            let tab = &mut self.tabs[self.active];
            if tab.editor.doc.path().is_some() && !tab.editor.doc.is_dirty() {
                match tab.editor.doc.reload_as(encoding) {
                    Ok(()) => {
                        tab.highlighter.highlight_all(&mut tab.editor.doc);
                        tab.folder.apply(&mut tab.editor.doc);
                        nn_shared::host::reinterpreted(encoding)
                    }
                    Err(error) => {
                        nn_shared::host::reinterpret_failed(&error.to_string())
                    }
                }
            } else {
                tab.editor.doc.set_encoding(encoding);
                nn_shared::host::encoding_pending(encoding)
            }
        };
        self.status.set_message(Some(message));
        self.update_title();
        self.window.request_redraw();
    }

    /// Re-encodes the active document's text as `encoding`.
    ///
    /// The text is unchanged and the buffer becomes dirty, so the next save
    /// writes the same characters as different bytes. That is the difference
    /// between this and `reinterpret`, and it is the difference Notepad++ draws
    /// between the two halves of its Encoding menu.
    fn convert_encoding(&mut self, encoding: Encoding) {
        self.tabs[self.active].editor.doc.set_encoding(encoding);
        self.status
            .set_message(Some(nn_shared::host::encoding_converted(encoding)));
        self.update_title();
        self.window.request_redraw();
    }

    /// Opens or closes the document change history panel.
    ///
    /// The rows are rebuilt from the undo stack every time the panel is opened
    /// and after every edit while it is open, so the panel can never show a
    /// history that disagrees with what Ctrl+Z would do.
    fn toggle_change_history(&mut self) {
        if self.history.is_open() {
            self.history.close();
        } else {
            // The rows are built here rather than through `refresh_history`,
            // because that one refuses to run while the panel is closed and
            // `set_rows` is what opens it. Routing the open through it left the
            // panel closable but never openable: the shortcut did nothing.
            self.history.set_rows(self.change_rows());
        }
        self.window.request_redraw();
    }

    /// The active document's undo stack, as rows for the change-history panel.
    fn change_rows(&self) -> Vec<ChangeRow> {
        self.tab()
            .editor
            .history()
            .iter()
            .enumerate()
            .map(|(index, step)| ChangeRow {
                keep: index + 1,
                line: step.line,
                at: step.at,
                what: step.describe(),
            })
            .collect()
    }

    /// Rebuilds the change-history rows from the active document's undo stack.
    fn refresh_history(&mut self) {
        if !self.history.is_open() {
            return;
        }
        let rows = self.change_rows();
        self.history.set_rows(rows);
    }

    /// Opens or closes the floating character grid.
    ///
    /// The panel is a palette rather than a modal: it does not take the keyboard
    /// away from the document, so a character can be picked and then typed
    /// around without closing it. That is the whole reason it floats.
    fn toggle_char_panel(&mut self) {
        self.charset.toggle();
        self.window.request_redraw();
    }

    /// Inserts the character under the pointer, if there is one.
    ///
    /// The panel stays open, because picking one character from a grid is rarely
    /// the whole errand: the box-drawing set is used a row at a time.
    fn insert_hovered_char(&mut self) {
        let Some(c) = self.charset.hovered_char() else {
            return;
        };
        let mut buf = [0u8; 4];
        let text = c.encode_utf8(&mut buf).to_string();
        self.edit(Step::Insert(text.clone()), |editor| editor.insert(&text));
        self.status
            .set_message(Some(format!("Inserted U+{:04X}", c as u32)));
        self.window.request_redraw();
    }

    /// Handles a key while the character grid is open.
    ///
    /// Only the keys the grid itself uses are taken. Everything else falls
    /// through to the document, which is what makes the panel a palette: you can
    /// keep typing with it up.
    fn handle_charset_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) => self.charset.move_hover(-1, 0),
            Key::Named(NamedKey::ArrowRight) => self.charset.move_hover(1, 0),
            Key::Named(NamedKey::ArrowUp) => self.charset.move_hover(0, -1),
            Key::Named(NamedKey::ArrowDown) => self.charset.move_hover(0, 1),
            Key::Named(NamedKey::Enter) => {
                self.insert_hovered_char();
                return true;
            }
            Key::Named(NamedKey::Escape) => {
                self.charset.close();
                self.window.request_redraw();
                return true;
            }
            _ => return false,
        }
        self.window.request_redraw();
        true
    }

    /// Reverts the active document to the state after `keep` undo steps.
    fn revert_to_step(&mut self, keep: usize) {
        let reverted = self.tab_mut().editor.revert_to(keep);
        if reverted == 0 {
            return;
        }
        self.status
            .set_message(Some(format!("Reverted {reverted} change(s)")));
        self.after_edit(|_| {});
        self.refresh_history();
    }

    /// Enters or leaves distraction-free mode.
    ///
    /// The mode is a view of the same window, so nothing is saved, nothing is
    /// closed, and the caret does not move. The only state that changes is the
    /// chrome policy, which the renderer reads on the next frame.
    /// Steps the tab strip to its next arrangement.
    ///
    /// A cycle rather than three menu entries with a tick beside the current one:
    /// the menu has no check marks yet, and a cycle is one command to bind and one
    /// line to persist. The status bar names the arrangement that was picked, so
    /// the cycle is not silent.
    fn cycle_tab_layout(&mut self) {
        let next = self.tab_bar.layout().next();
        self.set_tab_layout(next);
        self.status
            .set_message(Some(format!("Tab bar: {}", next.label())));
    }

    /// Applies a tab strip arrangement to both panes and remembers it.
    ///
    /// Silent, and deliberately so: this is also the path that restores the
    /// arrangement at startup and the one the preferences dialog takes, and a
    /// status message about the tab bar is not news in either case. Announcing it
    /// here put "Tab bar: Single Row" in the status bar of every fresh window.
    /// `cycle_tab_layout` is the caller that says something, because that is the
    /// one the user just asked for.
    fn set_tab_layout(&mut self, layout: TabLayout) {
        self.tab_bar.set_layout(layout);
        if let Some(other) = &mut self.other {
            other.tab_bar.set_layout(layout);
        }
        self.settings.tab_layout = layout;
        self.window.request_redraw();
    }

    /// Opens or closes the playground.
    fn toggle_playground(&mut self) {
        if self.playground.is_active() {
            self.playground.leave();
        } else if self.settings.playground {
            self.open_playground();
        }
        self.window.request_redraw();
    }

    /// Opens the room, on a seed nothing else has used.
    fn open_playground(&mut self) {
        self.playground_visits = self.playground_visits.wrapping_add(1);
        let clock = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_secs())
            .unwrap_or(0);
        let seed = PLAYGROUND_SEED
            ^ clock.rotate_left(17)
            ^ self
                .playground_visits
                .wrapping_mul(0x2545_F491_4F6C_DD1D);
        self.playground.enter(
            seed,
            std::time::Instant::now(),
            &self.gpu.device,
            &self.gpu.queue,
            self.gpu.format(),
            self.renderer.font_system(),
        );
        self.window.request_redraw();
    }

    /// Escape leaves; every other key only says that someone is still here.
    fn handle_playground_key(&mut self, event: &winit::event::KeyEvent) {
        let now = std::time::Instant::now();
        self.playground.activity(now);
        let escape = matches!(
            event.logical_key,
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)
        );
        if escape {
            self.playground.leave();
            self.window.request_redraw();
        }
    }

    /// Runs one frame of the room if one is due, and opens the room when the
    /// window has been idle long enough.
    ///
    /// Called from `about_to_wait`, which is the one place that runs between
    /// batches of events and before the loop sleeps.
    fn tick_playground(&mut self) {
        let now = std::time::Instant::now();
        if self.playground.is_active() {
            if self.playground.tick(now) {
                self.window.request_redraw();
            }
            return;
        }
        if self.screensaver_in(now) == Some(std::time::Duration::ZERO) {
            self.open_playground();
        }
    }

    /// How long until the idle window is long enough to open the playground.
    ///
    /// `None` when the mode is switched off, when the timeout is zero, or while
    /// the room is already open.
    fn screensaver_in(&self, now: std::time::Instant) -> Option<std::time::Duration> {
        if !self.settings.playground
            || self.settings.playground_after == 0
            || self.playground.is_active()
        {
            return None;
        }
        let after = std::time::Duration::from_secs(self.settings.playground_after as u64 * 60);
        Some(after.saturating_sub(self.playground.idle(now)))
    }

    fn toggle_distraction_free(&mut self) {
        self.chrome.toggle();
        self.status.set_message(Some(
            if self.chrome.is_distraction_free() {
                "Distraction Free Mode: move the pointer to the top edge for the menu"
            } else {
                "Normal mode"
            }
            .to_string(),
        ));
        self.window.request_redraw();
    }

    /// Flips the window between windowed and borderless full screen.
    ///
    /// Borderless rather than exclusive: exclusive full screen changes the
    /// display mode, which on a multi-monitor desktop blanks the other screens
    /// and takes a moment to come back. An editor has no use for that.
    fn toggle_full_screen(&mut self) {
        self.full_screen = !self.full_screen;
        let mode = self.full_screen.then_some(Fullscreen::Borderless(None));
        self.window.set_fullscreen(mode);
    }

    /// Flips the active tab's edit guard.
    fn toggle_read_only(&mut self) {
        self.notify_plugins(Notify::ReadOnlyChanged);
        let doc = &mut self.tabs[self.active].editor.doc;
        let next = !doc.is_read_only();
        doc.set_read_only(next);
        self.status.set_message(Some(
            nn_shared::host::read_only_toggled(next).to_string(),
        ));
    }

    /// Highlights every occurrence of the selection, or of the word under the
    /// caret when nothing is selected.
    fn mark_all(&mut self) {
        let editor = &self.tabs[self.active].editor;
        let needle = if editor.selection_len() > 0 {
            editor.selected_text()
        } else {
            editor
                .highlight_word()
                .map(|range| editor.doc.slice(range))
                .unwrap_or_default()
        };
        if needle.is_empty() {
            self.status.set_message(Some("Nothing to mark".into()));
            return;
        }
        let ranges = self.tabs[self.active].editor.find_all(&needle, 20_000);
        let count = ranges.len();
        self.view.set_matches(ranges, None);
        self.status
            .set_message(Some(format!("Marked {count} occurrence(s)")));
    }

    /// Puts the caret on the bracket that balances the one next to it.
    fn goto_brace(&mut self) {
        let editor = &mut self.tabs[self.active].editor;
        let Some((open, close)) = editor.matching_brace() else {
            self.status
                .set_message(Some(nn_shared::host::no_brace().into()));
            return;
        };
        let target = if editor.caret() == open { close } else { open };
        editor.set_caret(target);
        editor.ensure_caret_visible();
        self.refresh_brace();
        self.window.request_redraw();
    }

    /// Writes a column at the caret's column on every line the selection covers.
    fn column_insert(&mut self, column: &nn_core::Column) {
        // The edit is the editor's, so the terminal's Column Editor writes the same
        // text on the same lines: the dialog is a prompt in both shells, and only
        // the prompt is theirs.
        self.after_edit(|ed| {
            ed.insert_column(column);
        });
    }

    /// Writes the numbers the prompt described down the column.
    ///
    /// A line that does not parse is said on the status strip and writes
    /// nothing: half a column of numbers is worse than none, because the user
    /// has to find and undo the half that landed.
    fn column_numbers(&mut self, spec: &str) {
        let numbering = match nn_core::Numbering::parse(spec) {
            Ok(numbering) => numbering,
            Err(why) => {
                self.status.set_message(Some(why));
                self.window.request_redraw();
                return;
            }
        };
        self.after_edit(|ed| {
            ed.insert_column(&nn_core::Column::numbers(&numbering));
        });
    }

    /// Switches to tab `index`.
    fn switch_tab(&mut self, index: usize) {
        if index < self.tabs.len() && index != self.active {
            self.active = index;
            self.after_tab_change();
        }
    }

    /// Moves to the next or previous tab, wrapping.
    fn cycle_tab(&mut self, forward: bool) {
        let n = self.tabs.len();
        if n <= 1 {
            return;
        }
        let next = if forward {
            (self.active + 1) % n
        } else {
            (self.active + n - 1) % n
        };
        self.switch_tab(next);
    }

    /// The window as the accessibility tree sees it.
    ///
    /// Everything is copied out of the widgets here rather than borrowed,
    /// because the tree is built while the adapter holds a mutable borrow of
    /// itself and the widgets are borrowed immutably: one snapshot struct is
    /// what lets both happen at once.
    fn a11y_snapshot(&self) -> nn_app::a11y::Snapshot {
        let editor = &self.tabs[self.active].editor;
        nn_app::a11y::Snapshot {
            title: self.window_title(),
            menus: self.menu.rows(),
            tabs: self
                .tabs
                .iter()
                .enumerate()
                .map(|(index, tab)| nn_app::a11y::TabRow {
                    name: tab.editor.doc.display_name(),
                    selected: index == self.active,
                })
                .collect(),
            // Only what the tree can carry: the whole document here would be a
            // copy of the file on every accessibility update, and `a11y` cuts it
            // to this size a moment later anyway.
            truncated: editor.doc.len_chars() > nn_app::a11y::MAX_TEXT,
            text: editor.doc.text_upto(nn_app::a11y::MAX_TEXT),
            caret_line: editor.caret_line(),
            status: self.status.text(),
            playground: self.playground.is_active().then(|| {
                "Playground. Press Escape to return to the document.".to_string()
            }),
        }
    }

    /// A value that changes whenever the tree would.
    ///
    /// The tree is rebuilt from the whole document, so it must not be rebuilt
    /// every frame: at 120 Hz that is 120 copies of the file per second for a
    /// screen reader that is not even running. The signature is the cheap
    /// question -- has anything the tree shows changed? -- and the document's
    /// own revision counter answers most of it without touching the text.
    fn a11y_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.active.hash(&mut hasher);
        self.tabs.len().hash(&mut hasher);
        let editor = &self.tabs[self.active].editor;
        editor.doc.id().hash(&mut hasher);
        editor.doc.revision().hash(&mut hasher);
        editor.caret_line().hash(&mut hasher);
        self.status.text().hash(&mut hasher);
        self.playground.is_active().hash(&mut hasher);
        // The menu is hashed by a counter rather than by its labels: a language
        // change and a new recent file both alter the tree without touching the
        // document, and the bar bumps this whenever it rewrites its text. Hashing
        // the labels themselves meant cloning the whole tree per batch.
        self.menu.revision().hash(&mut hasher);
        hasher.finish()
    }

    /// Sends the tree if anything it shows has changed.
    fn sync_a11y(&mut self) {
        let signature = self.a11y_signature();
        if self.a11y_signature == Some(signature) {
            return;
        }
        // Nothing is listening. The signature is recorded anyway: it says the
        // tree this batch would have described, and a reader that activates
        // later asks for a fresh one (`InitialTreeRequested` clears it) rather
        // than being handed a stale one.
        if !self.a11y_active {
            self.a11y_signature = Some(signature);
            return;
        }
        let snapshot = self.a11y_snapshot();
        self.a11y.update_if_active(|| nn_app::a11y::tree(&snapshot));
        self.a11y_signature = Some(signature);
    }

    /// Runs a command that came from the accessibility tree.
    fn run_a11y_command(&mut self, command: nn_app::a11y::Command) {
        use nn_app::a11y::Command;
        match command {
            Command::OpenMenu(index) => self.menu.open_menu(index),
            Command::RunItem(menu, item) => {
                // Looked up by position rather than carried in the command: the
                // menu can have been rebuilt between the tree being sent and
                // the click arriving, and a stale action would run the wrong
                // command.
                let action = self
                    .menu
                    .rows()
                    .get(menu)
                    .and_then(|row| row.items.get(item))
                    .map(|row| row.action);
                if let Some(action) = action {
                    self.menu.close();
                    self.run(action);
                }
            }
            Command::SelectTab(index) => {
                if index < self.tabs.len() {
                    self.active = index;
                    self.after_tab_change();
                }
            }
            Command::FocusText => self.window.focus_window(),
        }
        self.window.request_redraw();
    }

    /// Refreshes everything that depends on which tab is active.
    fn after_tab_change(&mut self) {
        self.notify_plugins(Notify::BufferActivated);
        // A composition is text composed against the page that had the keyboard,
        // so the page changing under it takes the overlay away: switching tabs,
        // reloading the file or moving focus to the other pane would otherwise
        // leave half an unfinished syllable drawn over a document nobody is
        // composing into. The input method's next preedit brings its own back.
        self.show_composition(None);
        self.update_title();
        self.sync_palette();
        // A document nobody has pressed a direction row on takes the direction
        // its own first line reads in, and then the view is pointed at it: the
        // tab in front has to be drawn from the right edge before the frame that
        // shows it.
        self.adopt_direction();
        self.sync_direction();
        // A closed bar with retained highlights is still tracking the text, so
        // the test is `is_active` rather than `open`.
        if self.find.is_active() {
            self.refresh_find();
        }
        self.refresh_brace();
        self.refresh_symbols();
        self.window.request_redraw();
        // The buffer in front has changed, which is the one thing a cross-fade
        // is for. The frame on screen is the one before this, so the fade runs
        // from it instead of cutting: `painted` keeps the first frame of a
        // window out of it, where there is nothing behind to blend with.
        if self.settings.animations && self.settings.cross_fade && self.painted {
            self.renderer.begin_fade();
            self.repaint_in(GLIDE_STEP);
        }
    }

    /// The window title, as the window shows it.
    ///
    /// Built here rather than read back from the window: winit's `title()`
    /// returns the attributes the window was created with, not the last string
    /// handed to `set_title`, so on X11 it answers with the empty string. One
    /// function means the title bar and the accessibility tree cannot disagree.
    ///
    /// The suffix is the product name, not the binary name. A title bar is read
    /// by a person looking at a list of windows, and `Neko++` is what the
    /// launcher, the desktop entry and the About row all say; `npp` is what a
    /// shell types, and a shell is not looking at the title bar.
    fn window_title(&self) -> String {
        let doc = &self.tab().editor.doc;
        let marker = if doc.is_dirty() { " *" } else { "" };
        format!("{}{} — Neko++", doc.display_name(), marker)
    }

    /// Reflects the document's name and its dirty state in the window title.
    fn update_title(&mut self) {
        let title = self.window_title();
        self.window.set_title(&title);
        self.sync_tabs();
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.gpu.resize(width, height);
        self.resize_view();
        self.renderer.resize(&self.gpu.queue, width, height);
    }

    fn render(&mut self) {
        // The swap chain is rebuilt here, once per frame, from the size the
        // window has now. A drag delivers several `Resized` events per frame
        // and each rebuild is a driver round trip that does not depend on the
        // size, so doing it per event starved the frames: a one-second drag
        // drew three of them.
        let size = self.window.inner_size();
        if size.width != self.gpu.config.width || size.height != self.gpu.config.height {
            self.resize(size.width, size.height);
        }
        // A glide moves the text this frame is about to draw, so it is
        // advanced before anything reads the viewport. The palette fade is the
        // same rule: the colours are read by every widget below it.
        self.advance_glide();
        self.advance_theme_fade();
        self.track_menu_motion();
        // The cross-fade keeps a copy of every frame, so it is asked for here,
        // every frame, from the two switches that own it: a row turned off takes
        // the copy away with it.
        // The trail is motion and the blend is a look, and either one of them
        // needs the same kept texture: the row that is on is the one that asks.
        let motion_blur = self.settings.visual_effects && self.settings.motion_blur;
        // Glass keeps a frame too, and keeps it always rather than from the
        // moment a dialog opens: the frame a dialog covers is the one from
        // before it opened, and there would be nothing to blur without it.
        let glass = self.settings.visual_effects && self.settings.glass;
        // The page that turns is the frame that was on screen, so a turn needs
        // the kept frame as much as a fade does.
        let turn = self.settings.animations && self.settings.page_turn;
        self.renderer.set_keep_frames(
            (self.settings.animations && self.settings.cross_fade)
                || motion_blur
                || glass
                || turn,
        );
        // A frame of the page left behind while the text glides, and nothing at
        // all once it stops: a still window pays for none of it.
        let trailing = motion_blur && self.glide.is_some();
        self.renderer.set_trail(if trailing { TRAIL } else { 0.0 });
        // The dock is laid out after this point, so a panel that appeared
        // between two frames is seen here, before the frame that shows it.
        self.track_panel_slides();
        self.track_pane_fade();
        // Whether this frame may reflow: the drag holds it back until the
        // window stops moving, which is what keeps a wrapped file of tens of
        // megabytes from walking itself on every step.
        let hold = self
            .wrap_hold_until
            .is_some_and(|at| at > std::time::Instant::now());
        self.view.hold_wrap(hold);
        if let Some(other) = &mut self.other {
            other.view.hold_wrap(hold);
        }
        // A theme row under the highlight is drawn in its own palette before
        // anything else is decided, so the frame is one palette from end to end.
        self.update_theme_preview();
        // The document this frame is drawn for is the one the reader is in, so
        // this is where the order of the two document lists is told. Every path
        // that switches tabs -- a chord, a row of the list, a click on the strip,
        // a close, the session coming back -- ends in a frame, and none of them
        // has to remember this.
        self.mru.touch(self.tabs[self.active].stamp);
        // The drop marker is the pointer's, not the view's: it is handed over
        // here, before anything is drawn, and the other pane never carries one.
        self.view.set_carry_drop(self.drag_drop);
        if let Some(other) = &mut self.other {
            other.view.set_carry_drop(None);
        }
        // The Document List is a panel, not a picture taken when it was opened:
        // this is the frame that keeps its rows the strip the reader has.
        if self.docs.is_open() {
            let rows = self.document_rows();
            self.docs.refresh(rows);
        }
        self.sync_clones();
        self.sync_scroll();
        // The word under the caret lights up its other occurrences, and this is
        // the frame that draws them: asked here rather than from the twenty
        // things that can move a caret, for the reason the scroll is.
        self.refresh_smart();
        // Each pane's direction is the document's, and both are set before the
        // renderer reads a view: a tab switch, a drag into the other pane and the
        // two Edit rows all end in a frame, and none of them can leave a pane
        // drawing the other document's direction.
        self.sync_direction();
        // And the same frame is what tells the platform where the caret is. It is
        // here rather than in the twenty things that can move it for the reason
        // the scroll is: one place cannot fall out of step with itself.
        self.sync_ime();
        // The caret's phase is aged here, before any pane is prepared: this is
        // the frame it is drawn in, and a caret flipped after the quads were
        // built would be a phase behind for the rest of the session.
        self.age_caret();
        // The frame's division of the window between the panels and the text:
        // computed once, drawn by the renderer and read by every hit test until
        // the next one.
        self.update_dock();
        let frame = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            // The surface outlived its configuration -- a resize the driver saw
            // before we did, or a move to another output. Configuring is the
            // whole fix, but the frame is gone, so the redraw has to be asked
            // for again. Without that request the window keeps whatever was last
            // presented until some unrelated event happens to arrive, which is
            // indistinguishable from the window freezing.
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.gpu
                    .surface
                    .configure(&self.gpu.device, &self.gpu.config);
                self.window.request_redraw();
                return;
            }
            // Lost is not the same as outdated: the surface itself is gone, so
            // it has to be recreated before it can be configured. `recover` does
            // both and reports whether it worked.
            wgpu::CurrentSurfaceTexture::Lost => {
                if self.gpu.recover() {
                    self.window.request_redraw();
                } else {
                    self.status
                        .set_message(Some("The window surface was lost".into()));
                }
                return;
            }
            // A timeout means the driver had no image ready. Skipping the frame
            // is correct; skipping it forever is not, so ask again.
            wgpu::CurrentSurfaceTexture::Timeout => {
                self.window.request_redraw();
                return;
            }
            // Occluded must not retry at once: the window is not visible, so a
            // redraw would spin the loop for nothing. Retrying later is not the
            // same thing, and the comment the other arms carry applies here too
            // -- skipping a frame forever is not an option. winit's own redraw
            // on the way back is a promise the surface does not have to keep: on
            // a compositing desktop the answer lags the window, so the frame
            // asked for on the way in can come back occluded as well, and then
            // nothing asks again. The window keeps the frame it had, which is
            // the text without the selection that was on it. One frame shortly
            // after breaks that, and a few at most when the window really is
            // hidden.
            wgpu::CurrentSurfaceTexture::Occluded => {
                self.repaint_in(OCCLUDED_RETRY);
                return;
            }
            // A validation error inside the acquire. Retrying would repeat it,
            // so it is reported once and the frame is dropped.
            wgpu::CurrentSurfaceTexture::Validation => {
                eprintln!("npp: surface acquire failed validation");
                return;
            }
        };
        let target = frame.texture.create_view(&Default::default());
        let active = self.active;
        let width = self.gpu.config.width as f32;
        let height = self.gpu.config.height as f32;
        let split = self.split;
        let ratio = self.ratio;

        // The page each pane is about to draw is the page that gets coloured: a
        // document is not coloured whole when its tab is built, so a frame that
        // scrolled into lines nobody had read is what writes them.
        style_page(&mut self.tabs[active], &mut self.plugins);
        let change_history = self.settings.change_history;
        if let Some(other) = self.other.as_mut() {
            let other_active = other.active;
            style_page(&mut other.tabs[other_active], &mut self.plugins);
        }
        // The change-history bars, read from the undo stacks rather than from the
        // views: the strip is a function of a tab's steps and its save point, and
        // a view that kept its own copy would be a second answer to a question
        // this frame is the only thing that can answer.
        Self::build_change_margin(
            &self.tabs[active].editor,
            self.tabs[active].saved_depth,
            &mut self.view,
            &mut self.margin_key[0],
            self.settings.change_history,
        );
        // What a plugin put on the page: a bar in the margin and a range
        // coloured. Handed over the way the bars are -- from the tab, per
        // frame -- because a mark belongs to the text it was put on.
        self.view
            .set_plugin_marks(self.tabs[active].plugin_marks.clone());
        if let Some(other) = self.other.as_mut() {
            let other_active = other.active;
            Self::build_change_margin(
                &other.tabs[other_active].editor,
                other.tabs[other_active].saved_depth,
                &mut other.view,
                &mut self.margin_key[1],
                change_history,
            );
            other
                .view
                .set_plugin_marks(other.tabs[other_active].plugin_marks.clone());
        }
        // How far the open dropdown has come in, read before the panes borrow
        // the fields it needs.
        let menu_motion = self.menu_motion();
        // Read before the panes are borrowed, because the wash is the one thing
        // this frame needs from the focus and the borrows below are exclusive.
        let pane_washes = self.pane_dims();
        let panel_washes = self.panel_washes();
        let panel_tilt = self.leaning_panel();
        let page_turn = self.page_turn();
        let chrome_alpha = self.settings.chrome_alpha();
        // The blur behind an open overlay is the page from before it opened, and
        // that frame is frozen while anything is open: a second menu opened over
        // the first must not find the first one in it.
        let overlays = self.overlay_glass();
        self.renderer.set_hold_frame(overlays);
        let backdrop_glass = glass && overlays;
        // One `PaneRef` per pane, built from disjoint field borrows so the
        // renderer can hold both at once. The focused pane is the `State`'s own
        // fields; the other is behind `Option`.
        let mut panes = vec![PaneRef {
            editor: &mut self.tabs[active].editor,
            view: &mut self.view,
            tabs: &mut self.tab_bar,
        }];
        if let Some(other) = &mut self.other {
            let other_active = other.active;
            panes.push(PaneRef {
                editor: &mut other.tabs[other_active].editor,
                view: &mut other.view,
                tabs: &mut other.tab_bar,
            });
        }

        self.renderer.render(
            &self.gpu.device,
            &self.gpu.queue,
            &target,
            &frame.texture,
            &mut panes,
            split,
            ratio,
            self.focused_second,
            pane_washes,
            &panel_washes,
            chrome_alpha,
            &mut self.find,
            &mut self.find_dialog,
            &mut self.menu,
            &mut self.toolbar,
            &mut self.prompt,
            &mut self.status,
            &mut self.results,
            &mut self.docs,
            &mut self.history,
            &mut self.charset,
            &mut self.functions,
            &mut self.folder,
            &mut self.plugin_panels,
            &mut self.complete,
            &mut self.param_hint,
            &mut self.tooltip,
            &mut self.context,
            &mut self.peeker,
            &mut self.about,
            &mut self.confirm,
            &mut self.prefs,
            &mut self.plugin_list,
            &mut self.toolbar_list,
            &mut self.hash_dialog,
            &mut self.print,
            &mut self.styles,
            &mut self.udl,
            &mut self.shortcuts,
            &mut self.browser,
            &mut self.playground,
            &self.chrome,
            &self.docked,
            self.ui.line_height,
            self.cursor.1 as f32,
            width,
            height,
            menu_motion,
            // The shadow under a menu and a dialog is one of the visual effects,
            // and its own row decides it: a reader who wants the plain window
            // back has two answers, the master and the row.
            self.settings.visual_effects && self.settings.panel_shadows,
            backdrop_glass,
            panel_tilt,
            page_turn,
        );
        self.gpu.queue.present(frame);
        // A cross-fade is drawn over several frames, so it asks for the next one
        // itself: the switch that started it asked once, and a loop that stopped
        // there would leave the window on the page being faded out.
        // The preferences list dissolving into the one a letter left is the
        // same bargain: the key asked for one frame, and the fade needs the
        // dozen after it.
        if self.renderer.fading()
            || self.panel_sliding()
            || self.pane_fade.is_some()
            || self.prefs.fading()
            || self.view.sfx_active()
        {
            self.repaint_in(GLIDE_STEP);
        }
        if !self.painted {
            // The window the property was written on at startup is not
            // necessarily the one that reaches the screen: creating the surface
            // can replace it, and a property dies with the window it was set on.
            // The first frame is the first moment the window is final, so the
            // answer is given again here -- one round trip, once.
            self.opacity_applied = None;
            self.sync_window_opacity();
        }
        self.painted = true;
        // The document is on screen, so the warnings that were waiting for it
        // can be said: the status bar they write to is the one the first frame
        // has already drawn.
        self.report_after_first_frame();
        // A frame reached the screen, so the window is no longer behind on
        // anything a retry was going to fix. The deadline itself is left alone
        // when the frame set a new one: that is an animation asking for its next
        // frame, not a retry, and dropping it here is what made a glide arrive
        // in two jumps and a cross-fade never start at all.
        self.repaint_tries = 0;
    }

    /// Runs `f`, records it in the macro, then redraws.
    ///
    /// Every keystroke that changes the document goes through here rather than
    /// `after_edit` directly, which is what makes the recorder complete without
    /// a second dispatch table to keep in sync.
    fn edit(&mut self, step: Step, f: impl FnOnce(&mut Editor)) {
        self.recorder.record(step);
        if self.recorder.is_recording() {
            self.status.set_recording(Some(self.recorder.len()));
        }
        self.after_edit(f);
    }

    /// Runs `f`, then redraws and refreshes the title.
    fn after_edit(&mut self, f: impl FnOnce(&mut Editor)) {
        // Before the motion reads it: the flag has to be the answer for the
        // rectangle as it stands now, not as it stood at the last dialog.
        self.apply_virtual_space();
        let tab = &mut self.tabs[self.active];
        let lines_before = tab.editor.doc.len_lines();
        let before = tab.editor.doc.char_to_line(tab.editor.caret());
        f(&mut tab.editor);
        let lines_moved = tab.editor.doc.len_lines() != lines_before;
        // An edit can only change styling from the first line it touched
        // downwards, so re-lex from there and let the highlighter stop as soon
        // as the lexer state converges.
        let after = tab.editor.doc.char_to_line(tab.editor.caret());
        let from = before.min(after);
        if !tab.editor.is_large() {
            tab.highlighter.highlight_from(&mut tab.editor.doc, from);
            // Folding reads the styles the highlighter just wrote, so it runs
            // second.
            tab.folder.apply_from(&mut tab.editor.doc, from);
        }
        tab.editor.ensure_caret_visible();
        // A mirrored document's caret is kept in view by the same rule read from
        // the other edge; the editor's version measures from the left, where a
        // left-to-right document starts.
        self.follow_direction();
        // A closed bar with retained highlights is still tracking the text, so
        // the test is the pattern rather than `open`: an edit shifts what a box
        // points at, and a box the reader kept has to move with the text it
        // marks. Mark All's boxes are not a search -- they were made with a
        // needle the bar never held -- and are left alone.
        if self.find.open || !self.find.query.text().is_empty() {
            // Through the same rule the bar's own typing uses: a document past
            // the large-file gate is not counted per keystroke, because the
            // count is a pass over the whole file and the boxes it would move
            // are boxes the bar has already declined to draw.
            self.refresh_find_typed();
        }
        self.refresh_brace();
        self.refresh_symbols_after(Some((from, before.max(after), lines_moved)));
        self.refresh_history();
        // An open hint follows the caret; a closed one stays closed, so the
        // hint never appears on its own while you are typing prose.
        if self.param_hint.is_open() {
            self.follow_param_hint();
        }
        self.update_title();
        self.window.request_redraw();
    }

    /// Adds one caret above or below the current stack.
    ///
    /// Routed through `after_edit` rather than `edit`: a caret is not a document
    /// change, so there is nothing for the macro recorder to replay, but the
    /// view still has to scroll the new caret into sight and the brace and word
    /// highlights still follow the primary caret.
    fn grow_caret(&mut self, above: bool) {
        let added = if above {
            self.tab_mut().editor.add_caret_above()
        } else {
            self.tab_mut().editor.add_caret_below()
        };
        if added {
            self.after_edit(|_| {});
        }
    }

    /// Takes the outermost caret of the stack away.
    ///
    /// The keyboard's half of the window's `Ctrl+Click` toggle: a press of
    /// `Ctrl+Alt+Shift+Up` or `Down` removes the caret the matching `Add` put
    /// there, and the last one stays because a document with no caret has
    /// nowhere to type. The rule is `nn_shared::carets`'s, so the two front-ends
    /// take the same caret away.
    fn shrink_caret(&mut self, above: bool) {
        if nn_shared::carets::remove_outer(&mut self.tab_mut().editor, above).went() {
            self.after_edit(|_| {});
        }
    }

    /// Recomputes the bracket highlight from each pane's caret.
    ///
    /// Called after anything that can move the caret. The scan is bounded, so
    /// this is cheap enough to run on every keystroke rather than only when the
    /// character under the caret is a bracket.
    ///
    /// Both panes, because a split has two carets and each one points at its own
    /// document's pair. A pane that was only ever told while it had the focus
    /// showed nothing until the reader clicked back into it.
    fn refresh_brace(&mut self) {
        let brace = lit_brace(&self.settings, &self.tabs[self.active].editor);
        self.view.set_brace(brace);
        let Some(other) = &mut self.other else {
            return;
        };
        let brace = lit_brace(&self.settings, &other.tabs[other.active].editor);
        other.view.set_brace(brace);
    }

    /// Recomputes the smart highlight from the caret.
    ///
    /// Notepad++ lights up every other occurrence of the word you are standing
    /// on, under two rules the preferences dialog sets: whether case matters and
    /// whether a match has to be a whole word. Both live in `nn_shared::smart`,
    /// because the terminal draws the same highlight from the same rows. What is
    /// left here is the cache: the scan is one pass over the document, so a
    /// caret move inside the same word must not pay for it.
    ///
    /// Asked once a frame from [`State::render`], which is where the terminal
    /// asks it too. It used to be asked from the handful of places that move the
    /// caret, and a double click -- the gesture this highlight exists for -- was
    /// not one of them: the word was selected and the other occurrences stayed
    /// plain. A frame is the one thing every path ends in, so a path that forgot
    /// can no longer leave a stale answer on screen.
    ///
    /// Both panes, each from its own caret and through its own cache: the two
    /// views stand in two documents, and the word one of them is standing in says
    /// nothing about the other. The terminal asks its two panes the same way.
    fn refresh_smart(&mut self) {
        let find = self.find_rules();
        // The key first, the scan only if it moved. `occurrences` copies the
        // document and walks it, and the cache below is what makes a redraw pay
        // for it once per word rather than once per frame -- which it did not,
        // because the scan ran before the comparison it exists to skip: every
        // keystroke, caret move and mouse wake scanned the whole file.
        let window = smart_window(&mut self.tabs[self.active].editor);
        let key = nn_shared::smart::key_in(
            &self.settings,
            find,
            &self.tabs[self.active].editor,
            window,
        );
        if (self.active, key.clone()) != self.smart_key {
            let ranges = nn_shared::smart::occurrences(&self.tabs[self.active].editor, &key);
            self.smart_key = (self.active, key);
            self.view.set_smart(ranges);
        }
        let Some(other) = &mut self.other else {
            return;
        };
        let window = smart_window(&mut other.tabs[other.active].editor);
        let key = nn_shared::smart::key_in(&self.settings, find, &other.tabs[other.active].editor, window);
        if (other.active, key.clone()) != other.smart_key {
            let ranges = nn_shared::smart::occurrences(&other.tabs[other.active].editor, &key);
            other.smart_key = (other.active, key);
            other.view.set_smart(ranges);
        }
    }

    /// Builds the change-history bars for one pane, when there is a reason to.
    ///
    /// `Margin::of` walks the undo and redo stacks, re-reads every step's own
    /// strings and builds a timeline -- per pane, per frame, whether or not the
    /// strip is drawn and whether or not anything moved since the last frame.
    /// The key is what the answer depends on: the two stack lengths, the save
    /// point, and the document revision, which is what moves when a step's text
    /// grows. Off, the strip is cleared once and then left alone.
    ///
    /// An associated function taking the parts rather than a method on the
    /// window: both panes call it, and one of them is reached through a borrow
    /// of `self.other` that a `&mut self` method could not take.
    fn build_change_margin(
        editor: &Editor,
        saved_depth: usize,
        view: &mut EditorView,
        key: &mut Option<(usize, usize, usize, u64)>,
        on: bool,
    ) {
        if !on {
            if key.take().is_some() {
                view.set_change_margin(nn_shared::changelog::Margin::default());
            }
            return;
        }
        let wanted = (
            editor.history().len(),
            editor.redo_history().len(),
            saved_depth,
            editor.doc.revision(),
        );
        if *key == Some(wanted) {
            return;
        }
        view.set_change_margin(nn_shared::changelog::Margin::of(
            editor.history(),
            editor.redo_history(),
            saved_depth,
        ));
        *key = Some(wanted);
    }

    /// The search bar's own two matching rules, which the third smart-row hands
    /// the highlight when it is on.
    fn find_rules(&self) -> (bool, bool) {
        (
            self.find.options.case_sensitive,
            self.find.options.whole_word,
        )
    }

    /// Rescans the active document for the function list.
    ///
    /// Keyed on the document revision, so a frame that only moved the caret or
    /// scrolled costs nothing. The scan is one pass over the text, but on a
    /// 20k-line file that is still work worth skipping.
    fn refresh_symbols(&mut self) {
        self.refresh_symbols_after(None);
    }

    /// Rebuilds the function list, unless the edit cannot have changed it.
    ///
    /// `edited` is the run of lines a keystroke rewrote, or `None` for a change
    /// that can move anything (a tab switch, a file opened, an undo, a save).
    /// The list is a scan of the whole document -- 50.9 ms of it on a 15 MB file
    /// with 39 500 functions -- and it used to run again on *every* keystroke
    /// while the panel was open, so typing an argument into a call paid it per
    /// letter. What can change a symbol is a line going in or out, or an edit to
    /// a line that already holds one: a declaration is a whole line, and the
    /// Enter that finishes it is the line going in.
    fn refresh_symbols_after(&mut self, edited: Option<(usize, usize, bool)>) {
        if !self.functions.is_open() || self.tab().editor.is_large() {
            return;
        }
        let key = (self.active, self.tab().editor.doc.revision());
        if key == self.symbols_key {
            return;
        }
        if let Some((first, last, lines_moved)) = edited {
            if !lines_moved && !self.symbols_touch(first, last) {
                // Nothing the reader did can have changed the list, and the
                // revision it was built from is left as it is so the next edit
                // that can change it is compared against the scan that ran.
                return;
            }
        }
        self.symbols_key = key;
        let symbols = self.symbols_of_the_tab();
        self.functions.set_symbols(symbols);
    }

    /// Whether any symbol the panel holds sits on a line in `first..=last`.
    ///
    /// The list is in document order, so this is a binary search and not a walk
    /// of thirty-nine thousand entries.
    fn symbols_touch(&self, first: usize, last: usize) -> bool {
        let symbols = self.functions.symbols();
        let at = symbols.partition_point(|symbol| symbol.line < first);
        symbols.get(at).is_some_and(|symbol| symbol.line <= last)
    }

    /// What the function list shows for the document in front.
    ///
    /// The language's own definition file when the `functionList` folder has
    /// one, the compiled scan otherwise -- the rule is
    /// `nn_shared::symbols::scan_with`'s, so the terminal lists the same names
    /// from the same file.
    fn symbols_of_the_tab(&self) -> Vec<nn_core::Symbol> {
        let tab = self.tab();
        nn_shared::symbols::scan_with(
            &self.function_lists,
            &self.langs,
            tab.language,
            &tab.editor.doc.text(),
        )
    }

    /// Opens the popup in `mode`.
    ///
    /// The index is rebuilt on every request rather than cached: a completion is
    /// a keystroke, not a frame, and a cache would have to be invalidated on
    /// every edit.
    fn open_completion_in(&mut self, mode: CompletionMode) {
        // Every mode but path completion copies the document, which a large file
        // cannot afford per keystroke -- unless the Performance page's box says
        // it is worth the pause.
        if mode != CompletionMode::Path
            && self.tab().editor.is_large()
            && !self.settings.allows_in_large(LargeFeature::Complete)
        {
            self.status
                .set_message(Some("Completion is off for large files".into()));
            return;
        }
        self.completion_mode = mode;
        if !self.fill_completion(mode) {
            self.complete.close();
        }
        self.window.request_redraw();
    }

    /// Fills the popup for `mode` and reports whether it found anything.
    ///
    /// One function for all four modes because the differences are only in what
    /// the candidate list is built from; the anchor, the cap and the popup are
    /// the same. That is also what lets `refilter_completion` be a one-liner.
    fn fill_completion(&mut self, mode: CompletionMode) -> bool {
        let caret = self.tab().editor.caret();
        let words = self.settings.words();
        let items = match mode {
            // The words come off the document's own chunks: this is the mode that
            // opens on every keystroke, and it does not build a copy of the text
            // to answer with.
            CompletionMode::Word => {
                // The learned words ride beside the document's own when the
                // preference row is on, which is the shape Notepad++ gives a
                // word list that survives a restart.
                let doc = &self.tab().editor.doc;
                if self.settings.vocabulary {
                    vocabulary_items_of(doc, caret, &words, &self.vocabulary, MAX_CANDIDATES)
                } else {
                    word_items_of(doc, caret, &words, MAX_CANDIDATES)
                }
            }
            CompletionMode::Document => {
                let text = self.tab().editor.doc.text();
                let pool = self.completion_pool();
                let refs: Vec<&str> = pool.iter().map(String::as_str).collect();
                pooled_items(&text, caret, &words, &refs, MAX_CANDIDATES)
            }
            CompletionMode::Function => {
                let text = self.tab().editor.doc.text();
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
                let text = self.tab().editor.doc.text();
                let names = self.api_names();
                api_items(&text, caret, &words, &names, MAX_CANDIDATES)
            }
            CompletionMode::Path => {
                let text = self.tab().editor.doc.text();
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
            return false;
        }
        let (x, y) = self.view.caret_point(&mut self.tabs[self.active].editor);
        let line_height = self.view.line_height();
        self.complete.show(items, (x, y + line_height));
        true
    }

    /// The text of every open document, for document completion.
    ///
    /// Large documents are skipped and the pool stops growing at a few megabytes:
    /// document completion is a convenience, and copying a hundred megabytes of
    /// text on every keystroke would make it a liability.
    fn completion_pool(&self) -> Vec<String> {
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
        texts
    }

    /// Re-filters the open popup after a character was typed.
    /// Fills the open list with the document's words, behind what is already
    /// there, for the `Both` setting of the Auto-Completion status.
    ///
    /// The popup is appended to rather than rebuilt, because the functions were
    /// built against the same prefix and a second `fill_completion` would throw
    /// them away. A word already offered by a declaration is skipped: the same
    /// name twice in one list is a list that looks broken.
    fn append_word_completion(&mut self) {
        let caret = self.tab().editor.caret();
        let words = self.settings.words();
        let mut items = self.complete.items().to_vec();
        let doc = &self.tab().editor.doc;
        let word_rows = if self.settings.vocabulary {
            vocabulary_items_of(doc, caret, &words, &self.vocabulary, MAX_CANDIDATES)
        } else {
            word_items_of(doc, caret, &words, MAX_CANDIDATES)
        };
        for item in word_rows {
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
        let (x, y) = self.view.caret_point(&mut self.tabs[self.active].editor);
        let line_height = self.view.line_height();
        self.complete.show(items, (x, y + line_height));
    }

    fn refilter_completion(&mut self) {
        if !self.complete.is_open() {
            return;
        }
        let mode = self.completion_mode;
        if !self.fill_completion(mode) {
            self.complete.close();
        }
    }

    /// Opens the list by itself, when the Auto-Completion page says the moment
    /// has come.
    ///
    /// The decision is `nn_shared::completion::AutoOptions::opens`, so the
    /// terminal opens its list on the same letter as this one. What is here is
    /// the three facts the rule needs -- the word typed so far, whether the
    /// caret is at the end of it, and whether a large file has said no -- and the
    /// answers the page's other two boxes ask for.
    fn auto_complete(&mut self) {
        let options = self.settings.auto_complete();
        if !options.enabled {
            return;
        }
        // The same refusal the chord gets, without the sentence: this runs on a
        // keystroke, and a message per letter is not a message.
        if self.tab().editor.is_large()
            && !self.settings.allows_in_large(LargeFeature::Complete)
        {
            return;
        }
        let words = self.settings.words();
        let caret = self.tab().editor.caret();
        // Read off the document rather than out of a copy of it: this runs on
        // every keystroke, and the copy was 6.4 ms of a 15 MB file's letter.
        let doc = &self.tab().editor.doc;
        let Some((_, prefix)) = prefix_at(doc, caret, &words) else {
            return;
        };
        let ends_word = ends_word_at(doc, caret, &words);
        if !options.opens(&prefix, ends_word) {
            return;
        }
        // What a list that opens by itself holds: the popup's own row, which
        // Notepad++ calls the Auto-Completion status. Words and functions in one
        // list is the third value, and there a declaration written on the line
        // is worth more than a word repeated from it.
        match self.settings.auto_complete_status {
            nn_shared::settings::AutoStatus::Word => {
                self.open_completion_in(CompletionMode::Word);
            }
            nn_shared::settings::AutoStatus::Function => {
                self.open_completion_in(CompletionMode::Function);
            }
            nn_shared::settings::AutoStatus::Both => {
                self.open_completion_in(CompletionMode::Function);
                if self.complete.len() < MAX_CANDIDATES {
                    self.append_word_completion();
                }
            }
        }
        if options.single && self.complete.len() == 1 {
            self.accept_completion();
        }
    }

    /// Replaces the word before the caret with the highlighted candidate.
    ///
    /// The insertion is not the label: a function row shows its signature but
    /// inserts `name()`, and the caret then steps back between the parentheses so
    /// the first argument can be typed straight away.
    fn accept_completion(&mut self) {
        let Some(item) = self.complete.selected().cloned() else {
            self.complete.close();
            return;
        };
        let caret = self.tab().editor.caret();
        // Path completion reads the text around the caret in bytes; every other
        // mode reads the word before the caret off the document itself.
        let range = match self.completion_mode {
            CompletionMode::Path => {
                let text = self.tab().editor.doc.text();
                let doc = &self.tab().editor.doc;
                path_prefix(&text, caret)
                    .map(|range| doc.byte_to_char(range.start)..doc.byte_to_char(range.end))
            }
            _ => prefix_at(&self.tab().editor.doc, caret, &self.settings.words())
                .map(|(range, _)| range),
        };
        let Some(range) = range else {
            self.complete.close();
            return;
        };
        let (start, end) = (range.start, range.end);
        self.complete.close();
        // Recorded as separate steps so a replayed macro leaves the caret where
        // accepting left it, inside the parentheses.
        self.recorder.record(Step::Insert(item.insert.clone()));
        for _ in 0..item.back {
            self.recorder.record(Step::Move(Motion::CharLeft, false));
        }
        if self.recorder.is_recording() {
            self.status.set_recording(Some(self.recorder.len()));
        }
        self.after_edit(|ed| {
            ed.select_range(start..end);
            ed.insert(&item.insert);
            for _ in 0..item.back {
                ed.move_caret(Motion::CharLeft, false);
            }
        });
    }

    /// Shows the signature of the call the caret is inside, or hides the hint.
    ///
    /// The hint is not shown on every keystroke: it appears when `(` is typed
    /// after a name the document declares, and then follows the caret until the
    /// caret leaves the call. A hint that popped up while you were typing prose
    /// would be noise, and Notepad++'s own "on input" setting exists because of
    /// exactly that.
    fn follow_param_hint(&mut self) {
        // A large file is refused before the document is copied: the hint is a
        // convenience, and reading a hundred megabytes per keystroke is not.
        if self.tab().editor.is_large() {
            self.param_hint.close();
            return;
        }
        // Off the document and out of the cache rather than out of a copy of it:
        // this runs on every keystroke while the hint is open, and the copy was
        // 1.4 ms of a fifteen megabyte file's letter.
        let State {
            tabs,
            active,
            declarations,
            ..
        } = self;
        let editor = &tabs[*active].editor;
        let Some(hint) = nn_shared::hint::hint_in(&editor.doc, editor.caret(), declarations) else {
            self.param_hint.close();
            return;
        };
        let (x, y) = self.view.caret_point(&mut self.tabs[self.active].editor);
        let line_height = self.view.line_height();
        self.param_hint.show(hint, (x, y + line_height));
    }

    /// Shows or hides the function list and reflows the text column.
    /// Opens the preferences dialog on the settings in force.
    fn open_prefs(&mut self) {
        // The two per-language rows are about the language of the document in
        // front, which is the one the reader is looking at.
        let name = self.tab().language_name(&self.langs);
        self.prefs.set_language(Some(&name));
        self.prefs.open(&self.settings);
        self.window.request_redraw();
    }

    /// Applies the dialog's settings, writes them, and redraws.
    ///
    /// Called after every change rather than on close, so the editor updates
    /// live: a font size you cannot see until you dismiss the dialog is a font
    /// size you have to guess at.
    fn apply_settings(&mut self) {
        self.apply_settings_quiet();
        self.settings.save();
        // Whatever was kept for a fade, a trail or the blur behind a dialog is a
        // picture of the page as it was before this change: dropped here, the
        // next frame is drawn from nothing and the new setting is on screen at
        // once, which is what a switch is for.
        self.renderer.forget_frames();
        self.window.request_redraw();
    }

    /// Draws the text and the furniture for a display of density `display`.
    ///
    /// One call rather than two, because a window that moved to another screen
    /// with the text at the old size and the menu bar at the new one is worse
    /// than either answer on its own.
    fn rescale(&mut self, display: f64) {
        let scale = ui_scale(&self.settings, display);
        let settings = self.settings.clone();
        Self::apply_view_settings(
            &mut self.view,
            self.renderer.font_system(),
            &settings,
            scale,
        );
        if let Some(other) = &mut self.other {
            Self::apply_view_settings(
                &mut other.view,
                self.renderer.font_system(),
                &settings,
                scale,
            );
        }
        self.set_ui_scale(scale, self.settings.ui_font_size);
    }

    /// Draws the window furniture at `scale` from now on.
    ///
    /// Every widget shapes its labels when it is made and keeps them, so a new
    /// density is a reshape of each of them rather than a number the renderer
    /// reads at paint time. The toolbar is the exception and needs no telling: it
    /// takes the row height as a parameter and holds no text of its own, and its
    /// icons are rasterised afresh whenever the size they are drawn at changes.
    ///
    /// The document text is not here: it follows the display through
    /// `apply_view_settings`, which the caller has already run by this point.
    fn set_ui_scale(&mut self, scale: f32, ui_font_size: f32) {
        let ui = UiMetrics::at_size(scale, ui_font_size);
        if ui == self.ui {
            return;
        }
        self.ui = ui;
        let metrics = ui.metrics();
        self.menu.set_metrics(metrics);
        self.prompt.set_metrics(metrics);
        self.status.set_metrics(metrics);
        self.results.set_metrics(metrics);
        self.docs.set_metrics(metrics);
        self.history.set_metrics(metrics);
        self.charset.set_metrics(metrics);
        self.functions.set_metrics(metrics);
        self.folder.set_metrics(metrics);
        self.plugin_panels.set_metrics(metrics);
        self.complete.set_metrics(metrics);
        self.param_hint.set_metrics(metrics);
        self.tooltip.set_metrics(metrics);
        self.context.set_metrics(metrics);
        self.peeker.set_metrics(metrics);
        self.about.set_metrics(metrics);
        self.confirm.set_metrics(metrics);
        self.prefs.set_metrics(metrics);
        self.plugin_list.set_metrics(metrics);
        self.toolbar_list.set_metrics(metrics);
        self.hash_dialog.set_metrics(metrics);
        self.print.set_metrics(metrics);
        self.styles.set_metrics(metrics);
        self.udl.set_metrics(metrics);
        self.shortcuts.set_metrics(metrics);
        self.browser.set_metrics(metrics);
        self.find.set_metrics(metrics);
        self.find.set_words(self.settings.words());
        self.find_dialog.set_metrics(metrics);
        self.tab_bar.set_metrics(metrics);
        if let Some(other) = &mut self.other {
            other.tab_bar.set_metrics(metrics);
        }
        // The playground replaces the window, so it is not one of the widgets; but
        // its page is drawn to the editor's line height, and that number moved.
        // Its atlas is rasterised at the size its cells are drawn at, so it is
        // built again here rather than sampled at the wrong size later.
        self.playground.set_scale(
            ui.scale(),
            &self.gpu.device,
            &self.gpu.queue,
            self.renderer.font_system(),
        );
        self.resize_view();
        self.window.request_redraw();
    }

    /// Shows or hides the function list, scanning it when it opens.
    fn set_function_list(&mut self, open: bool) {
        if open == self.functions.is_open() {
            return;
        }
        if open {
            let symbols = self.symbols_of_the_tab();
            self.functions.set_symbols(symbols);
            self.symbols_key = (self.active, self.tab().editor.doc.revision());
        } else {
            self.functions.close();
        }
    }

    /// Re-lays out the view after something changed its geometry.
    fn resize_view(&mut self) {
        let (first, second) = self.pane_rects();
        self.view
            .resize(&mut self.tabs[self.active].editor, first.width, first.height);
        if let (Some(other), Some(rect)) = (&mut self.other, second) {
            let active = other.active;
            other
                .view
                .resize(&mut other.tabs[active].editor, rect.width, rect.height);
        }
    }

    /// Opens or steps the row the preferences dialog is on.
    ///
    /// Enter and Space both: a row that opens a list opens it, a row that steps
    /// steps, and a row that runs something is told to the window.
    fn open_prefs_row(&mut self) {
        if self.prefs.selected().is_action() {
            self.open_prefs_action(self.prefs.selected());
        } else if !self.prefs.open_picker() && self.prefs.adjust(1) {
            self.apply_settings();
        }
    }

    /// Handles a key while the preferences dialog is open.
    ///
    /// Returns whether the key was consumed. Every key is: a modal that let
    /// typing through to the document would be a modal you cannot trust.
    fn handle_prefs_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        // The effects window is over the dialog and takes the keys first, its
        // Escape included: the key that closes a window does not also close the
        // dialog it stands over. Left and Right step a value down and up, and
        // turn a switch over, the way they do in the dialog behind it.
        if self.prefs.sfx_showing() {
            let changed = match &event.logical_key {
                Key::Named(NamedKey::ArrowDown) => {
                    self.prefs.sfx_move(1);
                    false
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.prefs.sfx_move(-1);
                    false
                }
                Key::Named(NamedKey::ArrowLeft) => self.prefs.sfx_step(-1),
                Key::Named(NamedKey::Enter)
                | Key::Named(NamedKey::Space)
                | Key::Named(NamedKey::ArrowRight) => self.prefs.sfx_step(1),
                Key::Named(NamedKey::Escape) => {
                    self.prefs.close_sfx();
                    false
                }
                _ => false,
            };
            if changed {
                self.apply_settings();
            }
            self.window.request_redraw();
            return true;
        }
        // An open list takes the keys first, including Escape, so closing it
        // does not also close the dialog it lives in.
        if self.prefs.picker_open() {
            let changed = match &event.logical_key {
                Key::Named(NamedKey::ArrowDown) => self.prefs.picker_move(1),
                Key::Named(NamedKey::ArrowUp) => self.prefs.picker_move(-1),
                // A list taller than the window is still a list you have to be
                // able to reach the end of, so the paging keys move the
                // highlight rather than the view: the highlight is the view.
                Key::Named(NamedKey::PageDown) => self.prefs.picker_page(1),
                Key::Named(NamedKey::PageUp) => self.prefs.picker_page(-1),
                Key::Named(NamedKey::Home) => self.prefs.picker_home(),
                Key::Named(NamedKey::End) => self.prefs.picker_end(),
                // The highlight is already on screen, so Enter does not need to
                // apply it: it is the key that writes it down. The file is worth
                // rewriting even when the entry is the one the list opened on,
                // because the value in force is only ever as new as the last
                // write.
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::ArrowRight) => {
                    self.prefs.picker_choose();
                    self.apply_settings();
                    false
                }
                // Escape is the undo of a list: the value the list opened on
                // goes back, and the file, untouched by a preview, already
                // holds it.
                Key::Named(NamedKey::Escape) | Key::Named(NamedKey::ArrowLeft) => {
                    self.prefs.close_picker()
                }
                // Typing narrows the list, which is the whole of the search: the
                // list answering by getting shorter is the feedback, and the
                // panel's last line echoes the letters and the count. A held
                // Ctrl or Alt makes the key a shortcut or a dead key rather than
                // a letter of a language's name.
                Key::Character(text)
                    if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                {
                    self.prefs.picker_type(text)
                }
                Key::Named(NamedKey::Backspace) => self.prefs.picker_backspace(),
                _ => false,
            };
            if changed {
                self.apply_settings_quiet();
            }
            self.window.request_redraw();
            return true;
        }
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => self.prefs.move_selection(1),
            Key::Named(NamedKey::ArrowUp) => self.prefs.move_selection(-1),
            // A box shorter than the list is paged rather than walked, the same
            // way the lists inside it are.
            Key::Named(NamedKey::PageDown) => self.prefs.page_selection(1),
            Key::Named(NamedKey::PageUp) => self.prefs.page_selection(-1),
            Key::Named(NamedKey::ArrowLeft) => {
                if self.prefs.adjust(-1) {
                    self.apply_settings();
                }
            }
            Key::Named(NamedKey::ArrowRight) => {
                if self.prefs.adjust(1) {
                    self.apply_settings();
                }
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                self.open_prefs_row();
            }
            // Escape is the way out of a search first and out of the dialog
            // second: having typed four letters, the key that undoes them is the
            // one the hand reaches for.
            Key::Named(NamedKey::Escape) => {
                if !self.prefs.clear_search() {
                    self.prefs.close();
                }
            }
            // A letter narrows the eighty-four rows to the ones whose name holds
            // it. Once something has been typed a space is part of the search --
            // `Font Size` needs one -- and with nothing typed it is still the key
            // that opens the row under the highlight.
            Key::Character(text)
                if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
            {
                if text == " " && self.prefs.search().is_none() {
                    self.open_prefs_row();
                } else {
                    self.prefs.search_type(text);
                }
            }
            Key::Named(NamedKey::Backspace) => {
                self.prefs.search_backspace();
            }
            _ => return true,
        }
        self.window.request_redraw();
        true
    }

    /// Opens whatever the action row the reader pressed stands for.
    ///
    /// The dialog owns the row and the shell owns what it opens: the Shortcut
    /// Mapper is a dialog of its own, and the backup directory is a field, which
    /// this window asks for in the prompt bar.
    fn open_prefs_action(&mut self, row: nn_shared::prefs::Row) {
        match row {
            nn_shared::prefs::Row::Shortcuts => self.open_shortcuts(),
            nn_shared::prefs::Row::BackupDirectory => {
                let start = self.prefs.settings().backup_dir.clone();
                self.prompt.open(PromptKind::BackupDirectory, &start);
            }
            nn_shared::prefs::Row::WordChars => {
                let start = self.prefs.settings().word_chars.clone();
                self.prompt.open(PromptKind::WordCharacters, &start);
            }
            // Seeded from what the editor is doing rather than from the file
            // line, so a line this build cannot read still opens as a list the
            // reader can edit rather than as nothing.
            nn_shared::prefs::Row::AutoPairs => {
                let start = self.prefs.settings().auto_pairs().describe();
                self.prompt.open(PromptKind::AutoPairs, &start);
            }
            // The field as typed rather than as parsed: a word that draws
            // nothing is still the reader's word, and the dialog shows it back.
            nn_shared::prefs::Row::EdgeColumns => {
                let start = self.prefs.settings().edge_columns.clone();
                self.prompt.open(PromptKind::EdgeColumns, &start);
            }
            // Seeded with the extension in force, like the three fields above:
            // the row is an edit, not a retype.
            nn_shared::prefs::Row::SessionExt => {
                let start = self.prefs.settings().session_ext.clone();
                self.prompt.open(PromptKind::SessionExtension, &start);
            }
            nn_shared::prefs::Row::WorkspaceExt => {
                let start = self.prefs.settings().workspace_ext.clone();
                self.prompt.open(PromptKind::WorkspaceExtension, &start);
            }
            // Seeded with the line the language in front already has, so the
            // row is an edit of that line rather than a retype of it.
            nn_shared::prefs::Row::LanguageAdditions => {
                let name = self.tab().language_name(&self.langs);
                let start = nn_shared::userlang::line(&name);
                self.prompt.open(PromptKind::LanguageAdditions, &start);
            }
            // The pattern the customized stamp inserts, seeded with the one in
            // force: the row is an edit, not a retype.
            nn_shared::prefs::Row::DateFormat => {
                let start = self.prefs.settings().datetime_format.clone();
                self.prompt.open(PromptKind::DateTimeFormat, &start);
            }
            // The three keystroke effects, one switch each, in a window of their
            // own: they are one subject, and the dialog's list is a catalogue of
            // ninety.
            nn_shared::prefs::Row::SfxOptions => self.prefs.open_sfx(),
            // The list is seeded from the settings being edited rather than from
            // the bar, so what it shows is the file the panel would write.
            nn_shared::prefs::Row::ToolbarButtons => {
                self.toolbar_list
                    .open(&self.prefs.settings().toolbar_hidden);
            }
            _ => {}
        }
        self.window.request_redraw();
    }

    /// Opens the Style Configurator on the theme in force.
    ///
    /// Seeded from the effective theme rather than the base one, so the dialog
    /// shows the colours the editor is actually drawing with, overrides and all.
    fn open_styles(&mut self) {
        // The document in front's language picks the table to open on, when the
        // set has one: a reader who came in to change Python's keyword colour
        // should not have to walk the panes to find it.
        let language = self.tab().language.name(&self.langs);
        // The size documents are drawn at, so a category naming more than a row
        // holds is reported as clamped rather than silently drawn smaller.
        self.styles.set_document_size(self.view.font_size());
        self.styles
            .open(self.view.theme(), self.stylers.clone(), Some(&language));
        self.window.request_redraw();
    }

    /// Handles a key while the Style Configurator is open.
    ///
    /// Modal, like the preferences dialog: every key is consumed, because a
    /// dialog that let typing through would be editing a document the user
    /// cannot see. Which key means what is the dialog's own answer
    /// (`nn_app::styles::command_for`), so this only carries it out.
    fn handle_styles_key(&mut self, event: &winit::event::KeyEvent, shift: bool) -> bool {
        use nn_app::styles::Command;
        // The family list is a list to read, so while it is open the keys are
        // its own: the arrows move its highlight, typing narrows it, Return
        // writes the face down and Escape puts the rows back. `command_for` is
        // the dialog's vocabulary for the rows, and a list that answered `B` by
        // toggling bold under itself would be two dialogs in one box.
        if self.styles.families_open() {
            match &event.logical_key {
                Key::Named(NamedKey::ArrowDown) => {
                    self.styles.family_move(1);
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.styles.family_move(-1);
                }
                Key::Named(NamedKey::PageDown) => {
                    self.styles.family_page(1);
                }
                Key::Named(NamedKey::PageUp) => {
                    self.styles.family_page(-1);
                }
                Key::Named(NamedKey::Home) => {
                    self.styles.family_home();
                }
                Key::Named(NamedKey::End) => {
                    self.styles.family_end();
                }
                Key::Named(NamedKey::Enter) => {
                    if self.styles.family_choose() {
                        self.after_style_change();
                    }
                }
                Key::Named(NamedKey::Escape) => {
                    self.styles.close_families();
                }
                Key::Character(text)
                    if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                {
                    self.styles.family_type(text);
                }
                Key::Named(NamedKey::Backspace) => {
                    self.styles.family_backspace();
                }
                _ => {}
            }
            self.window.request_redraw();
            return true;
        }
        match nn_app::styles::command_for(&event.logical_key, shift) {
            Command::Up => self.styles.move_selection(-1),
            Command::Down => self.styles.move_selection(1),
            Command::Earlier => {
                if self.styles.adjust(-1) {
                    self.after_style_change();
                }
            }
            Command::Later => {
                if self.styles.adjust(1) {
                    self.after_style_change();
                }
            }
            // The panes: the theme's own colours, then the set's tables.
            Command::PreviousPane => {
                self.styles.step_pane(-1);
            }
            Command::NextPane => {
                self.styles.step_pane(1);
            }
            Command::Toggle(attribute) => {
                if self.styles.toggle_attribute(attribute) {
                    self.after_style_change();
                }
            }
            // The face of the row in front: `F` opens the list of families this
            // machine has -- a hundred names are read, not stepped through
            // blind -- and `S` steps the size. Applied through the same path a
            // colour is, so the table the dialog holds and the palette the text
            // is drawn in stay one answer.
            Command::Family(_) => {
                self.styles.open_families();
            }
            Command::Size(delta) => {
                if self.styles.step_size(delta) {
                    self.after_style_change();
                }
            }
            Command::Close => {
                let changed = self.styles.close();
                if changed {
                    self.save_styles();
                }
            }
            Command::Ignore => return true,
        };
        self.window.request_redraw();
        true
    }

    /// Applies an edit the dialog just made.
    ///
    /// A theme slot goes into the settings file at once, as it always has. A
    /// language's category is applied to both panes and written to the set's
    /// file when the dialog closes: a file write per step would rewrite a
    /// Notepad++ file on every keystroke of a walk through the palette.
    fn after_style_change(&mut self) {
        match self.styles.selected_row() {
            Some(nn_app::styles::Row::Slot(_)) => self.commit_style(),
            Some(nn_app::styles::Row::Category(_)) => {
                self.stylers = self.styles.set().clone();
                self.sync_palette();
            }
            None => {}
        }
    }

    /// Writes the highlighted slot's colour into the settings and applies it.
    ///
    /// Only the slot that changed is recorded, so the file stays a list of
    /// deliberate choices rather than a dump of the whole theme.
    fn commit_style(&mut self) {
        let Some(slot) = self.styles.selected_slot() else {
            // A table's row is not a theme slot: it belongs to `stylers.xml`,
            // and `save_styles` writes that file.
            self.stylers = self.styles.set().clone();
            self.sync_palette();
            return;
        };
        let color = slot.get(&self.styles.theme());
        let mut settings = self.settings.clone();
        nn_app::styles::record(&mut settings.styles, slot, color);
        self.prefs.set_settings(settings);
        self.apply_settings();
    }

    /// Writes the style tables the dialog edited back to their file.
    ///
    /// The path is the one the settings' stem names, and the write is
    /// `Stylers::save`, which renders the model: a file a reader opened without
    /// changing anything has already answered `false` from the dialog and never
    /// reaches here, which is what keeps a `stylers.xml` carrying rows this build
    /// has no slot for out of a rewrite it did not ask for.
    fn save_styles(&mut self) {
        self.notify_plugins(Notify::WordStylesUpdated);
        let Some(path) = nn_shared::styles::path(&self.settings.style_set) else {
            self.status.set_message(Some(
                "No configuration directory to save the styles into".to_string(),
            ));
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let said = match self.styles.set().save(&path) {
            Ok(()) => format!("Style tables saved to {}", path.display()),
            Err(said) => said,
        };
        self.status.set_message(Some(said));
        self.reload_styles();
    }

    /// Handles a key while the shortcut editor is open.
    ///
    /// While capturing, every chord is taken — including the ones the dialog
    /// would otherwise use for navigation. That is the point: `Ctrl+N` has to
    /// be bindable from inside a modal that would normally swallow it.
    fn handle_shortcuts_key(
        &mut self,
        event: &winit::event::KeyEvent,
        ctrl: bool,
        shift: bool,
        alt: bool,
    ) -> bool {
        if self.shortcuts.is_capturing() {
            if matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
                self.shortcuts.cancel_capture();
            } else if let Some(chord) = chord_of(&event.logical_key, ctrl, shift, alt) {
                if self.shortcuts.capture(chord) {
                    self.prefs.set_keymap(self.shortcuts.keymap().clone());
                    self.apply_settings();
                }
            }
            self.window.request_redraw();
            return true;
        }

        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => self.shortcuts.move_selection(1),
            Key::Named(NamedKey::ArrowUp) => self.shortcuts.move_selection(-1),
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::ArrowRight) => {
                self.shortcuts.begin_capture()
            }
            Key::Named(NamedKey::Delete) | Key::Named(NamedKey::Backspace) => {
                if self.shortcuts.unbind_selected() {
                    self.prefs.set_keymap(self.shortcuts.keymap().clone());
                    self.apply_settings();
                }
            }
            Key::Named(NamedKey::Escape) => self.shortcuts.close(),
            _ => return true,
        }
        self.window.request_redraw();
        true
    }

    fn toggle_function_list(&mut self) {
        if self.functions.is_open() {
            self.functions.close();
        } else {
            let symbols = self.symbols_of_the_tab();
            self.functions.set_symbols(symbols);
            self.symbols_key = (self.active, self.tab().editor.doc.revision());
        }
        let width = self.gpu.config.width as f32;
        let height = self.gpu.config.height as f32;
        self.view
            .resize(&mut self.tabs[self.active].editor, width, height);
        self.window.request_redraw();
    }

    /// Puts `text` on the system clipboard and remembers it.
    ///
    /// The history is fed here rather than at each copy site, so every path that
    /// reaches the clipboard — the menu, the context menu, a plugin — is
    /// recoverable. A repeat of the newest entry is dropped, because copying the
    /// same thing twice should not push the thing before it out of reach.
    fn copy_to_clipboard(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.clipboard_history.remember(&text);
        if let Some(clipboard) = &mut self.clipboard {
            if let Err(err) = clipboard.set_text(text) {
                eprintln!("npp: clipboard write failed: {err}");
            }
        }
    }

    /// The language the API folder should be asked about.
    ///
    /// Only a built-in language has a table entry, and those are the ones the
    /// files were written for: a user-defined language brings its words in its
    /// own document, and Plain Text has none by definition.
    fn api_language(&self) -> Option<nn_core::lang::LangSpec> {
        match self.tab().language {
            Language::Spec(index) => nn_core::LANGS.get(index).copied(),
            _ => None,
        }
    }

    /// The names the API file for the document in front carries.
    fn api_names(&self) -> Vec<&str> {
        self.api_language()
            .map(|spec| self.apis.words(&spec))
            .unwrap_or_default()
    }

    /// Counts the words of the document in front and writes the store.
    ///
    /// Called after a save, never before: a write that failed because the path
    /// is read-only must not teach the editor words the reader then loses.
    fn learn_words(&mut self) {
        if !self.settings.vocabulary {
            return;
        }
        // Above the large-file ceiling a save does not re-read the document,
        // for the reason it does not re-lex it there either: a hundred megabytes
        // is eighteen million tokens counted for a store that holds fifty
        // thousand, and the completion the store feeds already offers the words
        // of the document that is open.
        if self.tab().editor.is_large() {
            return;
        }
        let now = nn_core::now_secs().max(0) as u64;
        // Taken out and put back: the store is the thing being written, and the
        // document is read through `self`. The words are counted a rope chunk at
        // a time, so no copy of the document is made on the way.
        let mut vocabulary = std::mem::take(&mut self.vocabulary);
        vocabulary.learn_document(&self.tab().editor.doc, now);
        vocabulary.save();
        self.vocabulary = vocabulary;
    }

    /// Answers `Forget Learned Words`.
    ///
    /// The count is said rather than a bare confirmation, because the row is the
    /// one place a reader can see what the store cost them.
    fn forget_learned_words(&mut self) {
        let had = self.vocabulary.len();
        self.vocabulary.forget();
        self.vocabulary.save();
        let said = match had {
            0 => "no learned words to forget".to_string(),
            1 => "1 learned word forgotten".to_string(),
            count => format!("{count} learned words forgotten"),
        };
        self.status.set_message(Some(said));
    }

    /// `Copy Binary Content` and `Cut Binary Content`.
    ///
    /// The selection goes over in the document's own encoding, which is what
    /// makes a table taken out of a Shift-JIS page arrive as the bytes that page
    /// held. The clipboard this window has carries text, so those bytes travel
    /// only when they are text -- the whole UTF-8 family, and anything ASCII --
    /// and a set whose bytes are not UTF-8 says so on the status bar instead of
    /// being mangled into it. The terminal has no such limit: `OSC 52` carries
    /// bytes, which is why the byte-exact half of this row is documented there.
    fn copy_binary(&mut self, cut: bool) {
        let text = self.copy_source();
        let encoding = self.tab().editor.doc.encoding();
        let bytes = nn_shared::clipboard::binary_bytes(&text, encoding);
        let Ok(text) = String::from_utf8(bytes) else {
            self.status.set_message(Some(
                "this encoding's bytes are not text: the terminal's copy carries them"
                    .to_string(),
            ));
            return;
        };
        self.copy_to_clipboard(text);
        if cut {
            self.after_edit(|ed| {
                ed.delete_all_selections();
            });
        }
    }

    /// `Paste Binary Content`: the clipboard read back through the document's
    /// encoding.
    fn paste_binary(&mut self) {
        let encoded = self
            .clipboard
            .as_mut()
            .and_then(|c| c.get_text().ok())
            .unwrap_or_default();
        if encoded.is_empty() {
            return;
        }
        let encoding = self.tab().editor.doc.encoding();
        let text = nn_shared::clipboard::binary_text(encoded.as_bytes(), encoding);
        self.after_edit(|ed| ed.insert(&text));
    }

    /// `Paste HTML Content`: the clipboard's `text/html`, kept as text.
    ///
    /// Notepad++'s row inserts the markup's source, and this is the same choice
    /// for the same reason: there is no rich text here to paste into. A
    /// clipboard that holds HTML and no text still arrives readable -- a table
    /// brings its structure rather than one run-together line -- and one that
    /// holds neither falls back to the plain paste.
    fn paste_html(&mut self) {
        let html = self.clipboard.as_mut().and_then(|c| c.get().html().ok());
        match html {
            Some(html) if !html.is_empty() => self.after_edit(|ed| ed.insert(&html)),
            _ => {
                let text = self
                    .clipboard
                    .as_mut()
                    .and_then(|c| c.get_text().ok())
                    .unwrap_or_default();
                if !text.is_empty() {
                    self.after_edit(|ed| ed.insert(&text));
                }
            }
        }
    }

    /// The text a copy should take: the selection, or the caret's line.
    fn copy_source(&self) -> String {
        let editor = &self.tab().editor;
        let selected = editor.selected_text();
        if !selected.is_empty() {
            return selected;
        }
        editor.line_with_break(editor.caret_line())
    }

    /// Recomputes matches and hands them to the view for highlighting.
    ///
    /// With "in selection" on, the matches are confined to what is selected
    /// right now. The selection is read here rather than stored in the bar
    /// because it changes as the user drags, and a range remembered from the
    /// click that turned the setting on would search a document that no longer
    /// matches the screen.
    /// Writes the find bar's options into the settings, and to disk, when they
    /// changed.
    ///
    /// This runs on every refresh, which is every keystroke, so it compares
    /// first: four booleans and an enum cost nothing beside the search that just
    /// ran, and a settings file written per keystroke would be a disk write per
    /// letter typed.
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

    /// The bar re-counted after a keystroke, wherever the keystroke landed: not
    /// in a large file.
    ///
    /// The terminal's bar has done this since it was written -- typing in a file
    /// past the ceiling does not count matches, because the count is a pass over
    /// the whole document and one more letter is not worth one; Enter and Find
    /// Next ask for the count outright and pay for it. The window had no such
    /// rule: it re-counted on every letter typed in the bar, and again on every
    /// letter typed in the *document* while the bar held a pattern, which is two
    /// whole-file scans per keystroke on a file of a hundred megabytes.
    fn refresh_find_typed(&mut self) {
        if self.tab().editor.is_large() {
            self.find.defer_count();
            self.view.set_matches(Vec::new(), None);
            return;
        }
        self.refresh_find();
    }

    fn refresh_find(&mut self) {
        let active = self.active;
        let within = if self.find.in_selection {
            let editor = &self.tabs[active].editor;
            let start = editor.selection_start();
            let end = editor.selection_end();
            let (start, end) = (start.min(end), start.max(end));
            if end > start {
                Some(start..end)
            } else {
                None
            }
        } else {
            None
        };
        self.find
            .refresh_within(&self.tabs[active].editor.doc, within);
        self.remember_find_options();
        let matches = self.find.matches.clone();
        let current = self.find.current_match();
        self.view.set_matches(matches, current);
    }

    /// Opens the find bar in incremental mode.
    ///
    /// The caret and the scroll are recorded first, because Escape has to put
    /// them back: a search you abandoned should leave the document where it
    /// found it, not where the last match happened to be.
    /// Lights "In selection" when the bar opens over a block long enough that a
    /// search for it is a search inside it.
    ///
    /// The manual's rule and the manual's number, from the same constant the
    /// terminal's bar reads: more than 1024 characters of selected text, and the
    /// region is what the search gets rather than the pattern.
    fn mark_long_selection(&mut self) {
        if self.find.in_selection {
            return;
        }
        if self.tab().editor.selection_len() > nn_core::search::AUTO_IN_SELECTION {
            self.find.in_selection = true;
        }
    }

    fn open_incremental_search(&mut self) {
        let editor = &self.tab().editor;
        self.incremental_anchor = Some((
            editor.caret(),
            editor.viewport.first_line,
            editor.viewport.top_offset,
        ));
        self.find.open_incremental();
        self.mark_long_selection();
        self.status
            .set_message(Some("Incremental search".to_string()));
        self.refresh_find();
        self.window.request_redraw();
    }

    /// Closes the find bar, honouring the volatile-find setting.
    ///
    /// In incremental mode the caret and the scroll go back to where they were
    /// when the bar opened. In find mode they stay where the search left them,
    /// because there the user chose each match with Enter and closing the bar is
    /// not a cancellation.
    fn close_find(&mut self) {
        let anchor = self.incremental_anchor.take();
        self.find_dialog.end_drag();
        self.find.close(self.settings.volatile_find);
        self.save_find_history();
        if let Some((caret, first_line, top_offset)) = anchor {
            let editor = &mut self.tab_mut().editor;
            editor.set_caret(caret);
            editor.viewport.first_line = first_line;
            editor.viewport.top_offset = top_offset;
        }
        if self.settings.volatile_find {
            self.view.set_matches(Vec::new(), None);
        } else {
            let matches = self.find.matches.clone();
            let current = self.find.current_match();
            self.view.set_matches(matches, current);
        }
        self.results.close();
        self.window.request_redraw();
    }

    /// Selects the first match at or after the incremental anchor.
    ///
    /// The anchor is where the caret was when the bar opened, not where the last
    /// match was. Typing "f", "fo", "foo" has to refine the same search rather
    /// than walk forward through the document, which is what would happen if
    /// each keystroke searched from the previous match.
    fn follow_incremental(&mut self) {
        if !self.find.is_incremental() {
            return;
        }
        let Some((anchor, _, _)) = self.incremental_anchor else {
            return;
        };
        if let Some(range) = self.find.next_from(anchor) {
            self.goto_match(range);
        }
    }

    /// Selects a match and scrolls it into view.
    fn goto_match(&mut self, range: std::ops::Range<usize>) {
        self.tab_mut().editor.select_range(range);
        self.tab_mut().editor.ensure_caret_visible();
        self.window.request_redraw();
    }

    /// Moves to the next or previous match, recording the step on the way.
    ///
    /// Recorded here rather than at each command, because everything that walks
    /// the matches comes through this line: the menu's Find Next, the bar's
    /// button, the Enter that follows a replacement, and the Shift that walks
    /// back. The step keeps the pattern and the options rather than the match it
    /// landed on -- a macro replays against a document its own earlier steps have
    /// edited, so an offset would point at whatever came to stand there -- and a
    /// bar with an empty query records nothing, because a find with nothing to
    /// look for is a step that would do nothing the day it plays too.
    fn step_match(&mut self, backwards: bool) {
        let pattern = self.find.query.text().to_string();
        if !pattern.is_empty() {
            self.recorder.record(Step::Find(Find {
                pattern,
                options: self.find.options,
                wrap: self.find.wrap,
                backwards,
            }));
        }
        let caret = self.tab().editor.caret();
        let hit = if backwards {
            self.find.prev_from(caret)
        } else {
            self.find.next_from(caret)
        };
        if let Some(range) = hit {
            self.goto_match(range);
        }
        self.refresh_find();
    }

    /// Replaces the current match and advances.
    fn replace_current(&mut self) {
        let Some(range) = self.find.current_match() else {
            return;
        };
        let Some(search) = self.find.search() else {
            return;
        };
        let replacement =
            search.expand(&self.tab().editor.doc, range.clone(), self.find.replacement.text());
        self.tab_mut().editor.select_range(range);
        self.after_edit(|ed| ed.insert(&replacement));
        self.refresh_find();
        self.step_match(false);
    }

    /// Replaces every match as one undo group.
    fn replace_all(&mut self) {
        let Some(search) = self.find.search() else {
            return;
        };
        let matches = search.find_all(&self.tab().editor.doc);
        if matches.is_empty() {
            return;
        }
        let template = self.find.replacement.text().to_string();
        // One copy of the document for the whole list rather than one per match.
        let texts = search.expand_all(&self.tab().editor.doc, &matches, &template);
        let edits: Vec<_> = matches.into_iter().zip(texts).collect();
        self.after_edit(|ed| ed.replace_ranges(&edits));
        self.refresh_find();
    }

    /// Handles a key while the find bar is open. Returns true if consumed.
    fn handle_find_key(
        &mut self,
        event: &winit::event::KeyEvent,
        ctrl: bool,
        shift: bool,
        alt: bool,
    ) -> bool {
        let redraw = |state: &Self| state.window.request_redraw();
        // An open history list is a mode of its own: Escape closes it rather
        // than the bar, Enter takes the entry the arrows are on, and the arrows
        // walk the list instead of the caret.
        if let Some(field) = self.find.history_open() {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.find.close_history();
                    redraw(self);
                    return true;
                }
                Key::Named(NamedKey::Enter) => {
                    if let Some(pick) = self.find.history_pick() {
                        self.find.pick_history(field, pick);
                        self.refresh_find();
                    } else {
                        self.find.close_history();
                    }
                    redraw(self);
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.find.move_history(1);
                    redraw(self);
                    return true;
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.find.move_history(-1);
                    redraw(self);
                    return true;
                }
                // The manual's per-entry delete: the box is open, the arrows
                // stand on an entry, and Delete takes it out of the list. The
                // file is written here rather than at the next close, because a
                // delete a restart undoes is not a delete.
                Key::Named(NamedKey::Delete) => {
                    if let Some(pick) = self.find.history_pick() {
                        if let Some(removed) = self.find.remove_history(field, pick) {
                            self.write_find_history();
                            let field = match field {
                                nn_app::findbar::Field::Query => "find",
                                nn_app::findbar::Field::Replacement => "replace",
                            };
                            self.status.set_message(Some(format!(
                                "removed from the {field} history: {removed}"
                            )));
                        }
                    }
                    redraw(self);
                    return true;
                }
                _ => {}
            }
        }
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.close_find();
                redraw(self);
                true
            }
            // Enter acts on what the bar is doing, the way Notepad++ does: in
            // the replacement field it replaces the match under the caret, in
            // the pattern field it walks on. Shift walks the other way, which
            // used to be the only direction there was.
            Key::Named(NamedKey::Enter) => {
                if ctrl {
                    self.replace_all();
                } else if self.find.focus == nn_app::findbar::Field::Replacement {
                    self.replace_current();
                } else if shift {
                    self.step_match(!self.find.up);
                } else {
                    self.step_match(self.find.up);
                }
                redraw(self);
                true
            }
            Key::Named(NamedKey::Tab) => {
                self.find.toggle_focus();
                redraw(self);
                true
            }
            Key::Named(NamedKey::Backspace) => {
                self.find.backspace();
                self.refresh_find();
                redraw(self);
                true
            }
            Key::Named(NamedKey::Delete) => {
                self.find.delete();
                self.refresh_find();
                redraw(self);
                true
            }
            Key::Named(NamedKey::ArrowLeft) => {
                self.find.left();
                redraw(self);
                true
            }
            Key::Named(NamedKey::ArrowRight) => {
                self.find.right();
                redraw(self);
                true
            }
            Key::Named(NamedKey::Home) => {
                self.find.home();
                redraw(self);
                true
            }
            Key::Named(NamedKey::End) => {
                self.find.end();
                redraw(self);
                true
            }
            // Notepad++'s combo boxes drop their history with Alt+Down, and so
            // does this one: the fields have no room for a second meaning for
            // the plain arrows.
            Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp) if alt => {
                self.find.toggle_history(self.find.focus);
                redraw(self);
                true
            }
            // The sheet's own accelerators: `Alt` and the underlined letter of
            // a button or a box. Asked before the menu bar's letters, which is
            // the same trade a dialog makes when it is the window in front --
            // the letters it claims are underlined on screen, and `Escape`
            // gives the bar back. A letter the sheet has no control for falls
            // through, so `Alt+F` still opens File.
            Key::Character(c) if alt && !ctrl && self.find.floating() => {
                let pressed = c
                    .chars()
                    .next()
                    .and_then(|letter| self.find_dialog.accelerator(&self.find, letter));
                match pressed {
                    Some(hit) => {
                        self.apply_dialog_hit(hit);
                        true
                    }
                    None => false,
                }
            }
            // Replace this one and move on, rather than all of them. Only the
            // three chords below are taken: every other control key falls
            // through to the keymap, so `Ctrl+F` still reopens the bar it is
            // already in.
            Key::Character(c) if ctrl && c.to_lowercase() == "r" => {
                self.replace_current();
                redraw(self);
                true
            }
            // Select the field, so the pattern can be typed over instead of
            // deleted character by character. Left to the keymap, this chord
            // selected the document behind the bar.
            Key::Character(c) if ctrl && c.to_lowercase() == "a" => {
                self.find.select_all();
                redraw(self);
                true
            }
            // A pattern is often copied from somewhere else -- a file, a
            // terminal, another editor -- so the paste belongs in the field
            // with the caret rather than in the text behind the bar. The key
            // is consumed even when the clipboard is empty or holds nothing
            // but white space, which is what stops that paste from landing in
            // the document.
            Key::Character(c) if ctrl && c.to_lowercase() == "v" => {
                let pasted = self
                    .clipboard
                    .as_mut()
                    .and_then(|c| c.get_text().ok())
                    .unwrap_or_default();
                let pasted = self.find.insert_paste(&pasted);
                if pasted.inserted {
                    self.refresh_find_typed();
                    self.follow_incremental();
                }
                // What the field could not hold is said out loud: the pattern
                // that runs is not the one that was copied, and a search for the
                // wrong text is worse than one that was refused.
                if pasted.dropped > 0 {
                    self.status
                        .set_message(Some(nn_app::findbar::left_out(pasted.dropped)));
                }
                redraw(self);
                true
            }
            _ => {
                // `Ctrl+H` and friends arrive with the letter as their text, so
                // a handler that trusted `event.text` here typed an `h` into
                // the pattern instead of opening the replace row. Anything
                // carrying a command modifier is the keymap's to answer.
                if !nn_app::findbar::types_text(ctrl, alt) {
                    return false;
                }
                if let Some(text) = &event.text {
                    let printable: String = text.chars().filter(|c| !c.is_control()).collect();
                    if printable.is_empty() {
                        return false;
                    }
                    for c in printable.chars() {
                        self.find.insert_char(c);
                    }
                    self.refresh_find_typed();
                    self.follow_incremental();
                    redraw(self);
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Routes a keystroke to the file browser.
    ///
    /// The dialog has one list, and the `Type:` line turns it into a second one.
    /// So the four keys that walk a list -- Up, Down, Enter, Escape -- answer for
    /// whichever list is showing, and nothing else changes meaning: Escape on the
    /// types goes back to the files rather than closing the dialog.
    fn handle_browser_key(&mut self, event: &winit::event::KeyEvent, ctrl: bool) {
        if self.browser.is_showing_types() {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => self.browser.hide_types(),
                Key::Named(NamedKey::Enter) => self.browser.pick_type(),
                Key::Named(NamedKey::ArrowDown) => self.browser.move_type(1),
                Key::Named(NamedKey::ArrowUp) => self.browser.move_type(-1),
                Key::Named(NamedKey::PageDown) => {
                    let rows = self.browser.visible_rows() as isize;
                    self.browser.move_type(rows);
                }
                Key::Named(NamedKey::PageUp) => {
                    let rows = self.browser.visible_rows() as isize;
                    self.browser.move_type(-rows);
                }
                Key::Named(NamedKey::Home) => self.browser.type_to(false),
                Key::Named(NamedKey::End) => self.browser.type_to(true),
                _ => {}
            }
            self.window.request_redraw();
            return;
        }
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.browser.close(),
            Key::Named(NamedKey::Enter) => {
                let paths = self.browser.enter();
                if !paths.is_empty() {
                    let program = self.browser.job() == nn_app::browser::Job::Program;
                    self.browser.close();
                    if program {
                        // The Run field's `...`: the chosen file becomes the
                        // first word of the line, quoted if it needs to be, and
                        // the arguments already typed stay where they are.
                        let line = self.prompt.text().to_string();
                        let filled = nn_shared::runfield::with_program(&line, &paths[0]);
                        self.prompt.set(&filled);
                    } else {
                        self.open_files(&paths);
                    }
                }
            }
            Key::Named(NamedKey::ArrowDown) => self.browser.move_selection(1),
            Key::Named(NamedKey::ArrowUp) => self.browser.move_selection(-1),
            Key::Named(NamedKey::PageDown) => {
                let rows = self.browser.visible_rows() as isize;
                self.browser.move_selection(rows);
            }
            Key::Named(NamedKey::PageUp) => {
                let rows = self.browser.visible_rows() as isize;
                self.browser.move_selection(-rows);
            }
            // Backspace edits the filter, and goes up a directory once the
            // filter is empty — the idiom every file manager uses.
            Key::Named(NamedKey::Backspace) => {
                if self.browser.filter().is_empty() {
                    self.browser.up();
                } else {
                    self.browser.backspace();
                }
            }
            Key::Named(NamedKey::ArrowLeft) => self.browser.left(),
            Key::Named(NamedKey::ArrowRight) => self.browser.right(),
            Key::Named(NamedKey::Home) => self.browser.home(),
            Key::Named(NamedKey::End) => self.browser.end(),
            Key::Character(c) if ctrl => {
                // One lowercased copy for both keys, so the whole arm costs one
                // allocation whatever was pressed.
                let key = c.to_lowercase();
                if key == "a" {
                    // The keyboard's way into a multiple selection, and the only
                    // one that reaches the rows below the fold.
                    self.browser.mark_all();
                } else if key == "t" {
                    // The `Type:` line without the mouse, and the way to reach a
                    // language a hundred rows down: the list scrolls to the type
                    // in force rather than to its first row.
                    self.browser.show_types();
                } else if key == "v" {
                    let pasted = self
                        .clipboard
                        .as_mut()
                        .and_then(|c| c.get_text().ok())
                        .unwrap_or_default();
                    for ch in pasted.chars().filter(|c| !c.is_control()) {
                        self.browser.insert_char(ch);
                    }
                }
            }
            _ => {
                if let Some(text) = &event.text {
                    for ch in text.chars().filter(|c| !c.is_control()) {
                        self.browser.insert_char(ch);
                    }
                }
            }
        }
        self.window.request_redraw();
    }

    /// Routes a keystroke to the question box.
    ///
    /// Answered from the keyboard because the command that opened it was a
    /// keystroke: a dialog that could only be clicked would make the user leave
    /// the keyboard to finish something they started on it. The first letter of
    /// a label reaches its button, which is the habit an `Alt`-less message box
    /// taught, and the labels are translated, so the letters are read off them.
    fn handle_confirm_key(&mut self, event: &winit::event::KeyEvent, shift: bool) {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                let index = self.confirm.cancel_index();
                self.answer_confirm(index);
            }
            Key::Named(NamedKey::Enter) => {
                let index = self.confirm.chosen();
                self.answer_confirm(index);
            }
            Key::Named(NamedKey::Tab) => {
                self.confirm.move_chosen(if shift { -1 } else { 1 });
                self.window.request_redraw();
            }
            Key::Named(NamedKey::ArrowRight) => {
                self.confirm.move_chosen(1);
                self.window.request_redraw();
            }
            Key::Named(NamedKey::ArrowLeft) => {
                self.confirm.move_chosen(-1);
                self.window.request_redraw();
            }
            Key::Character(typed) => {
                let Some(letter) = typed.chars().next() else {
                    return;
                };
                if let Some(index) = self.confirm.answer_for(letter) {
                    self.answer_confirm(index);
                }
            }
            _ => {}
        }
    }

    /// Routes a keystroke to the path prompt.
    fn handle_prompt_key(&mut self, event: &winit::event::KeyEvent, ctrl: bool) {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                // A Save As opened on the way to a close is that whole close: a
                // cancelled path means the tab stays, so the intent goes with
                // the dialog rather than waiting to close whatever saves next.
                self.close_after_save = false;
                self.prompt.close();
            }
            Key::Named(NamedKey::Enter) => self.submit_prompt(),
            Key::Named(NamedKey::Backspace) => self.prompt.backspace(),
            Key::Named(NamedKey::Delete) => self.prompt.delete(),
            Key::Named(NamedKey::ArrowLeft) => self.prompt.left(),
            Key::Named(NamedKey::ArrowRight) => self.prompt.right(),
            Key::Named(NamedKey::Home) => self.prompt.home(),
            Key::Named(NamedKey::End) => self.prompt.end(),
            // `Tab` completes the macro name the Run field ends on. Every other
            // prompt has nothing to complete, and swallows the key.
            Key::Named(NamedKey::Tab) => {
                if self.prompt.kind() == PromptKind::Run {
                    let done = nn_core::run::completed(self.prompt.text());
                    if let Some(done) = done {
                        self.prompt.set(&done);
                    }
                }
            }
            Key::Character(c) if ctrl => {
                match c.to_lowercase().as_str() {
                    "v" => {
                        let pasted = self
                            .clipboard
                            .as_mut()
                            .and_then(|c| c.get_text().ok())
                            .unwrap_or_default();
                        for ch in pasted.chars().filter(|c| !c.is_control()) {
                            self.prompt.insert_char(ch);
                        }
                    }
                    // The `...` of the Run field, for a keyboard: the same
                    // request the button makes, because a control a mouse can
                    // reach and a keyboard cannot is half a control.
                    "o" if self.prompt.kind() == PromptKind::Run => self.browse_for_program(),
                    _ => {}
                }
            }
            _ => {
                if let Some(text) = &event.text {
                    for ch in text.chars().filter(|c| !c.is_control()) {
                        self.prompt.insert_char(ch);
                    }
                }
            }
        }
        self.window.request_redraw();
    }

    /// Handles a key while the workspace filter has the keyboard.
    ///
    /// Returns whether the key was consumed. Escape clears the filter first and
    /// gives up the keyboard second, so one key press never does both: a user
    /// who typed a filter and wants it gone should not also lose the box.
    fn handle_folder_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                if self.folder.filter().is_empty() {
                    self.folder.blur_filter();
                } else {
                    self.folder.clear_filter();
                }
            }
            Key::Named(NamedKey::Enter) => self.folder.blur_filter(),
            Key::Named(NamedKey::Backspace) => self.folder.backspace_filter(),
            Key::Named(NamedKey::ArrowDown) => self.folder.move_selection(1),
            Key::Named(NamedKey::ArrowUp) => self.folder.move_selection(-1),
            Key::Character(_) | Key::Named(NamedKey::Space) => {
                let Some(text) = &event.text else {
                    return false;
                };
                let printable: String = text.chars().filter(|c| !c.is_control()).collect();
                if printable.is_empty() {
                    return false;
                }
                for c in printable.chars() {
                    self.folder.type_filter(c);
                }
            }
            _ => return false,
        }
        self.window.request_redraw();
        true
    }

    /// Drives the open menu from the keyboard.
    ///
    /// Returns true when the key belonged to the menu. A key the menu has no use
    /// for closes it and returns false, so typing with a menu down starts
    /// editing rather than being swallowed -- which is what Notepad++ does.
    ///
    /// Left and Right do two jobs each, because a menu bar has two levels of
    /// horizontal movement: inside a submenu they walk out and in, and at the
    /// top level they walk along the titles.
    fn handle_menu_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => self.menu.step(1),
            Key::Named(NamedKey::ArrowUp) => self.menu.step(-1),
            Key::Named(NamedKey::ArrowRight) => {
                if !self.menu.open_submenu() {
                    self.menu.cycle_menu(1);
                }
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if !self.menu.back() {
                    self.menu.cycle_menu(-1);
                }
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                if let Some(action) = self.menu.activate() {
                    self.run(action);
                }
            }
            Key::Named(NamedKey::Escape) => {
                if !self.menu.back() {
                    self.menu.close();
                }
            }
            // A modifier on its own is not a key the menu has no use for: it is
            // half of a chord, and the chord is what the reader is spelling.
            // Closing on it is what made `Alt+S` twice land back on the first
            // `S` menu -- the Alt of the second chord shut the first one -- and
            // it is why the pair looked like it re-opened rather than cycled.
            Key::Named(
                NamedKey::Alt
                | NamedKey::AltGraph
                | NamedKey::Control
                | NamedKey::Shift
                | NamedKey::Super
                | NamedKey::CapsLock
                | NamedKey::NumLock
                | NamedKey::ScrollLock,
            ) => {}
            _ => {
                self.menu.close();
                return false;
            }
        }
        self.window.request_redraw();
        true
    }

    fn handle_key(&mut self, event: &winit::event::KeyEvent) {
        // A key that arrives in the same instant as the focus is the key that
        // made the switch, handed back by the window manager once its grab is
        // gone. Taking it for typing edits the document with a keystroke the
        // user aimed at the window manager -- a `Tab` indents over the selection
        // they copied, which reads as their text disappearing.
        if self.switched_in() {
            return;
        }
        // The editor types with the preferences as they stand, not as they were
        // when its tab opened: one struct copy per keystroke is nothing beside
        // the edit it enables, and this is the one place every key goes through.
        self.sync_editor();
        // The playground takes the keyboard before anything else. It is a whole
        // window rather than a layer over one, so a keystroke aimed at the room
        // must not reach the document behind it -- and Escape, which is the only
        // key that does anything, has to be caught here rather than by whatever
        // modal happens to be open underneath.
        if self.playground.is_active() {
            self.handle_playground_key(event);
            return;
        }
        // A message from the last command has been read by now.
        self.status.set_message(None);
        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();

        // A menu bar the Hide Menu Bar row took away comes back on F10 and goes
        // again on the next press. Bare F10 only: with a modifier it is the
        // user's key, and the keymap has first claim on those.
        if self.settings.hide_menu_bar
            && !ctrl
            && !shift
            && !alt
            && matches!(
                event.logical_key,
                Key::Named(NamedKey::F10)
            )
        {
            let pinned = self.chrome.menu_pinned();
            self.chrome.pin_menu(!pinned);
            self.window.request_redraw();
            return;
        }

        // A context menu is modal to the keyboard: any key closes it and does
        // nothing else. That is what every desktop does, and it means Escape
        // needs no special case -- it is just the key people reach for.
        if self.context.is_open() {
            self.context.close();
            self.window.request_redraw();
            return;
        }

        // The print preview covers the window, so it takes the keyboard before
        // anything else: a keystroke must not reach the document behind the
        // sheet.
        if self.print.is_open() {
            self.handle_print_key(event);
            return;
        }

        // The question box is asked before everything else: it is the answer to
        // the command the user just ran, and a keystroke aimed at it must not
        // reach the document behind it -- `S` for Save would otherwise type an
        // `S` into the buffer it is asking about.
        if self.confirm.is_open() {
            self.handle_confirm_key(event, shift);
            return;
        }

        if self.peeker.is_open() {
            self.handle_peeker_key(event);
            return;
        }

        // The About box has one button and no state, so every key dismisses it.
        // Escape and Enter are what people press; swallowing the rest is what
        // stops a keystroke aimed at the dialog from editing the document
        // behind it.
        if self.about.is_open() {
            self.close_about();
            self.window.request_redraw();
            return;
        }

        if self.browser.is_open() {
            self.handle_browser_key(event, ctrl);
            return;
        }

        if self.shortcuts.is_open() {
            self.handle_shortcuts_key(event, ctrl, shift, alt);
            return;
        }

        if self.plugin_list.is_open() {
            self.handle_plugin_list_key(event);
            return;
        }

        // The Generate dialog is modal to the keyboard: what is typed is the
        // text to hash, so no keystroke may reach the document behind it.
        if self.hash_dialog.is_open() {
            self.handle_hash_dialog_key(event, ctrl);
            return;
        }

        // The toolbar customizer is opened from the preferences panel and sits
        // over it, so it is asked first: a key aimed at the list must not step
        // the row behind it.
        if self.toolbar_list.is_open() {
            self.handle_toolbar_list_key(event);
            return;
        }

        if self.prefs.is_open() {
            self.handle_prefs_key(event);
            return;
        }

        if self.styles.is_open() {
            self.handle_styles_key(event, shift);
            return;
        }

        if self.udl.is_open() {
            self.handle_udl_key(event, ctrl);
            return;
        }

        if self.prompt.is_open() {
            self.handle_prompt_key(event, ctrl);
            return;
        }

        if self.complete.is_open() && self.handle_completion_key(event, ctrl) {
            return;
        }

        if self.find.open && self.handle_find_key(event, ctrl, shift, alt) {
            return;
        }

        // The workspace filter takes the keyboard while it has focus, so a
        // letter typed into it filters the tree instead of reaching the text.
        if self.folder.is_filter_focused() && self.handle_folder_key(event) {
            return;
        }

        // The character grid is a palette, so it is asked after every modal and
        // before the document: it takes the arrows and Enter while it is up, and
        // lets everything else through to the text.
        if self.charset.is_open() && self.handle_charset_key(event) {
            return;
        }

        // Alt and a letter opens the menu that starts with it, the way the
        // underlined letters in a menu bar work. This comes before the menu's
        // own key handling so that pressing the same chord twice cycles between
        // two menus that share a letter instead of closing and reopening one.
        // AltGr arrives as Ctrl plus Alt, so the ctrl guard keeps it out.
        if alt && !ctrl && self.menu_height() > 0.0 {
            if let Key::Character(text) = &event.logical_key {
                if let Some(letter) = text.chars().next() {
                    if self.menu.open_by_letter(letter) {
                        self.window.request_redraw();
                        return;
                    }
                }
            }
        }

        // An open menu owns the arrows, Enter and Escape. It is asked before the
        // keymap so that a chord bound to a command cannot fire while a menu is
        // down over the text.
        if self.menu.is_open() && self.handle_menu_key(event) {
            return;
        }

        // Every command the menu can invoke is looked up here rather than
        // matched arm by arm, so a rebinding in the settings file reaches the
        // keyboard and the menu at once.
        let super_held = self.modifiers.super_key();
        for chord in
            chords_to_try(&event.logical_key, &event.physical_key, ctrl, shift, alt, super_held)
                .into_iter()
                .flatten()
        {
            if let Some(action) = self.settings.keymap.lookup(&chord) {
                self.run(action);
                return;
            }
            // A plugin's rows are not `Action`s until the inventory says which
            // one they are: the binding is the plugin's name and the command's,
            // so the pair is resolved here rather than stored as an index that a
            // reload would move.
            if let Some(row) = self.settings.keymap.plugin_at(&chord).cloned() {
                if let Some(action) = self.plugin_action(&row.module, &row.command) {
                    self.run(action);
                }
                return;
            }
        }

        // The hint's overloads, after the keymap so a binding still wins. `Alt`
        // rather than a bare arrow: an arrow is the caret's, and a hint must not
        // take a key away from the text. `Alt+1` through `Alt+9` name a
        // declaration outright, one-based at the keyboard because that is how a
        // person counts a list -- and a number past the last one changes nothing
        // rather than wrapping, since the reader named a signature and got
        // another.
        if alt && self.param_hint.is_open() {
            match &event.logical_key {
                Key::Named(NamedKey::ArrowUp) => {
                    self.param_hint.move_overload(-1);
                    self.window.request_redraw();
                    return;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.param_hint.move_overload(1);
                    self.window.request_redraw();
                    return;
                }
                Key::Character(text) => {
                    if let Some(digit) = text.chars().next().and_then(|ch| ch.to_digit(10)) {
                        if digit >= 1 && self.param_hint.choose_overload(digit as usize - 1) {
                            self.window.request_redraw();
                            return;
                        }
                    }
                }
                _ => {}
            }
        }

        let motion = match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) if ctrl => Some(Motion::WordLeft),
            Key::Named(NamedKey::ArrowRight) if ctrl => Some(Motion::WordRight),
            Key::Named(NamedKey::ArrowLeft) => Some(Motion::CharLeft),
            Key::Named(NamedKey::ArrowRight) => Some(Motion::CharRight),
            Key::Named(NamedKey::ArrowUp) => Some(Motion::LineUp),
            Key::Named(NamedKey::ArrowDown) => Some(Motion::LineDown),
            // Ctrl+Home and Ctrl+End reach the ends of the document, the way
            // Notepad++ does. `Motion::DocStart` and `DocEnd` existed in the
            // core and were exercised by its tests, but nothing on the keyboard
            // produced them, so the two chords did nothing.
            Key::Named(NamedKey::Home) if ctrl => Some(Motion::DocStart),
            Key::Named(NamedKey::End) if ctrl => Some(Motion::DocEnd),
            Key::Named(NamedKey::Home) => Some(Motion::LineStart),
            Key::Named(NamedKey::End) => Some(Motion::LineEnd),
            Key::Named(NamedKey::PageUp) => Some(Motion::PageUp),
            Key::Named(NamedKey::PageDown) => Some(Motion::PageDown),
            _ => None,
        };

        if let Some(motion) = motion {
            // A move that scrolls the view is a move the reader follows with
            // the eye, so with motion on it is one the view glides to: the
            // position before is kept, and the frames carry it to the position
            // the move produced.
            // A page turn is the gesture, not the glide: the view jumps and the
            // page that was there is what moves.
            let turning = self.settings.animations
                && self.settings.page_turn
                && !shift
                && matches!(motion, nn_core::editor::Motion::PageUp | nn_core::editor::Motion::PageDown);
            // A page gesture measures where the view was before and after, so
            // the turn is of the page that actually left and not of a page the
            // key did not ask for: a Page Down with the caret in the middle
            // moves the caret and not the page, and there is nothing to turn.
            let before = if turning {
                Some(self.pane_position(false))
            } else {
                None
            };
            let glide = if self.settings.animations
                && !shift
                && !turning
                && Self::glides_after(motion)
            {
                Some(self.pane_position(false))
            } else {
                None
            };
            if (alt && shift) || (self.column_mode && shift) {
                self.extend_block(motion);
            } else {
                self.block_anchor = None;
                // Moving the caret is the "move" half of Begin/End Select, so the
                // marker has to survive it; only a fresh click clears it.
                self.edit(Step::Move(motion, shift), |ed| ed.move_caret(motion, shift));
            }
            if let Some(before) = before {
                // The page that left is drawn where it was: the view fell by
                // `dy`, so the old text comes back by the same amount as it
                // folds away over the new one.
                // Where the old page has to be drawn to be where it was: the
                // view fell by `after - before`, so the old text comes back by
                // the same amount.
                let dy = self.pane_position(false) - before;
                // A leaf that turns for a single line is not a page turn: below
                // half a page this is a scroll and the glide is what it wants.
                if dy.abs() >= self.view.text_height() * 0.5 {
                    self.page_turn = Some((std::time::Instant::now(), dy));
                    self.window.request_redraw();
                }
            }
            if let Some(before) = glide {
                let after = self.pane_position(false);
                if (after - before).abs() > 0.01 {
                    self.glide_view(before, after);
                }
            }
            return;
        }

        match &event.logical_key {
            // Escape drops the extra carets before it does anything else, which
            // is the way out of a caret stack that went wrong. With one caret
            // there is nothing to drop and the key falls through to nothing.
            Key::Named(NamedKey::Escape) => {
                // A composition is the oldest thing on screen that is not in the
                // document, so Escape takes it first: the input method may keep
                // it, and one that does not is exactly why this exists.
                if self.composition.is_some() {
                    self.show_composition(None);
                } else if self.param_hint.is_open() {
                    self.param_hint.close();
                    self.window.request_redraw();
                } else if self.tab_mut().editor.clear_extra_carets() {
                    self.refresh_brace();
                    self.window.request_redraw();
                }
            }
            Key::Named(NamedKey::Insert) => {
                let on = self.tab_mut().editor.toggle_overwrite();
                self.status.set_message(Some(
                    if on { "Overwrite" } else { "Insert" }.to_string(),
                ));
            }
            Key::Named(NamedKey::Backspace) => self.edit(Step::Backspace, Editor::backspace),
            Key::Named(NamedKey::Delete) => self.edit(Step::Delete, Editor::delete_forward),
            Key::Named(NamedKey::Enter) => {
                let indent = self.tab().editor.auto_indent();
                let text = format!("\n{indent}");
                self.edit(Step::Insert(text.clone()), |ed| ed.insert(&text));
            }
            Key::Named(NamedKey::Tab) => {
                // Notepad++ indents a multi-line selection and inserts a tab
                // otherwise; Shift+Tab always unindents.
                let (first, last) = self.tab().editor.selected_lines();
                if shift || last > first {
                    let width = self.view.tab_width() as usize;
                    if shift {
                        self.line_op(|text| lines::unindent(text, width));
                    } else {
                        self.line_op(lines::indent);
                    }
                } else {
                    let text = self.tab().editor.indent_text();
                    self.edit(Step::Insert(text.clone()), |ed| ed.insert(&text))
                }
            }
            // A control chord that got this far is not text. AltGr arrives as
            // Ctrl+Alt with real text, so only Ctrl alone is swallowed.
            //
            // The guard is on the wildcard rather than on `Key::Character`
            // because a Ctrl chord does not always arrive as a character. On a
            // layout where the digits sit on the shifted level, `Ctrl+Shift+0`
            // reaches winit as a control character, and winit reports the ones
            // that collide with a named key as that key -- `Ctrl+Shift+0` came
            // through as a space and typed one into the document. Every Ctrl
            // chord that means something has already been handled above or
            // found in the keymap, so anything left is noise.
            _ if ctrl && !alt => {}
            _ => {
                if let Some(text) = &event.text {
                    let printable: String = text.chars().filter(|c| !c.is_control()).collect();
                    if !printable.is_empty() {
                        self.type_text(&printable);
                    }
                }
            }
        }
    }

    /// Inserts typed text, closing brackets and quotes as it goes.
    ///
    /// Only a single character is considered for auto-close. A paste or an IME
    /// commit arrives as one `text` event holding many characters, and closing a
    /// bracket in the middle of it would be wrong.
    fn type_text(&mut self, text: &str) {
        // Every keystroke that reaches the document answers with its effect. It
        // is set here rather than in the arms below because every one of them --
        // an insert, an overwrite, a closer stepped over -- is a key that landed.
        self.view.sfx_keystroke();
        let was_completing = self.complete.is_open();
        let mut chars = text.chars();
        let single = match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        };
        let Some(c) = single else {
            self.edit(Step::Insert(text.to_string()), |ed| ed.insert(text));
            return;
        };
        match self.tab().editor.typed(c) {
            Typed::Plain => {
                if self.tab().editor.overwrite() {
                    self.edit(Step::Overwrite(c), |ed| ed.overwrite_char(c));
                } else {
                    self.edit(Step::Insert(text.to_string()), |ed| ed.insert(text));
                }
                // A `>` in markup writes the partner of the tag it closed, as one
                // undo step with the `>` itself and one move back inside the pair.
                if c == '>' {
                    if let Some(tag) = self.closing_tag_now() {
                        let inside = format!("{text}{tag}");
                        self.recorder.record(Step::Insert(inside.clone()));
                        self.recorder.record(Step::Move(Motion::CharLeft, false));
                        if self.recorder.is_recording() {
                            self.status.set_recording(Some(self.recorder.len()));
                        }
                        self.after_edit(|ed| {
                            ed.insert(&tag);
                            ed.move_caret(Motion::CharLeft, false);
                        });
                    }
                }
            }
            Typed::Skip => {
                // The closer is already there: step over it instead of doubling
                // it. Recorded as a move so a replayed macro steps over too.
                self.edit(Step::Move(Motion::CharRight, false), |ed| {
                    ed.move_caret(Motion::CharRight, false)
                });
            }
            Typed::Pair(close) => {
                let pair = format!("{c}{close}");
                // Recorded as two steps so a replayed macro leaves the caret
                // between the pair, exactly where typing left it.
                self.recorder.record(Step::Insert(pair.clone()));
                self.recorder.record(Step::Move(Motion::CharLeft, false));
                if self.recorder.is_recording() {
                    self.status.set_recording(Some(self.recorder.len()));
                }
                self.after_edit(|ed| {
                    ed.insert(&pair);
                    ed.move_caret(Motion::CharLeft, false);
                });
            }
        }
        if was_completing && self.completion_mode.refilters_on(c, &self.settings.words()) {
            self.refilter_completion();
        }
        // The list opens by itself, when the Auto-Completion page says so. Only
        // from a shut list: one that was up has just been refiltered, and a
        // candidate list that lost its last row on this letter should not be
        // reopened on the same letter.
        if !was_completing {
            self.auto_complete();
        }
        // Typing the opening parenthesis of a call is the moment the signature
        // becomes useful, and it is the only moment the hint appears unasked.
        if c == '(' {
            self.follow_param_hint();
        }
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
        let name = self.tab().language_name(&self.langs);
        if !nn_core::tags::closes_tags(Some(&name)) {
            return None;
        }
        nn_core::tags::closing_tag_at(&self.tab().editor.doc, self.tab().editor.caret())
    }

    /// Handles a key while the completion popup is open.
    ///
    /// Returns true when the key was consumed. Anything that is not navigation,
    /// acceptance, dismissal, or a word character closes the popup and falls
    /// through to the editor — so typing `(` after a half-typed word does what
    /// you meant rather than being swallowed.
    fn handle_completion_key(&mut self, event: &winit::event::KeyEvent, ctrl: bool) -> bool {
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => {
                self.complete.move_selection(1);
                self.window.request_redraw();
                true
            }
            Key::Named(NamedKey::ArrowUp) => {
                self.complete.move_selection(-1);
                self.window.request_redraw();
                true
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Tab) => {
                self.accept_completion();
                true
            }
            Key::Named(NamedKey::Escape) => {
                self.complete.close();
                self.window.request_redraw();
                true
            }
            Key::Named(NamedKey::Space) if ctrl => true,
            _ => {
                let word_char = event
                    .text
                    .as_deref()
                    .and_then(|t| t.chars().next())
                    .is_some_and(|c| self.completion_mode.refilters_on(c, &self.settings.words()));
                if word_char {
                    // Leave the popup open: `type_text` sees it was open, inserts
                    // the character, and refilters against the longer prefix.
                    // Closing here would make the popup vanish on the first
                    // keystroke, which is the one thing it must survive.
                    false
                } else {
                    self.complete.close();
                    self.window.request_redraw();
                    false
                }
            }
        }
    }

    fn handle_wheel(&mut self, delta: MouseScrollDelta) {
        let dy = match delta {
            MouseScrollDelta::LineDelta(_, y) => -y * self.view.line_height() * 3.0,
            MouseScrollDelta::PixelDelta(pos) => -pos.y as f32,
        };
        // An open preferences list takes the wheel, the way a dropdown does: the
        // list is the thing under the pointer, and scrolling the document
        // behind it would move text the panel is covering.
        if self.prefs.picker_open() && dy != 0.0 {
            let rows = (-dy / self.view.line_height()).round() as isize;
            // The wheel moves the highlight, and the highlight is a preview, so
            // it changes the theme under the pointer. A wheel that only scrolled
            // would be a wheel the list does not answer to.
            if rows != 0 && self.prefs.picker_move(rows) {
                self.apply_settings_quiet();
            }
            self.window.request_redraw();
            return;
        }
        // Ctrl + wheel zooms, the way every other editor does it. The wheel event
        // carries no modifiers, so read the last reported state.
        if self.modifiers.control_key() && dy != 0.0 {
            self.zoom(if dy < 0.0 { 1 } else { -1 });
            self.window.request_redraw();
            return;
        }
        // The wheel over a panel scrolls that panel and nothing else, wherever
        // the dock has put it. The content rectangle rather than the whole slot:
        // the name strip is not part of the list.
        if let Some(panel) = self.dock_under(self.cursor.0 as f32, self.cursor.1 as f32) {
            let rows = (-dy / self.view.line_height()).round() as isize;
            match panel {
                Panel::Folder => self.folder.scroll_by(rows),
                Panel::FunctionList => self.functions.scroll_by(rows),
                Panel::ChangeHistory => self.history.scroll_by(rows),
                Panel::Results => self.results.scroll_by(rows),
                // The Document List is as tall as the strip it lists, so there
                // is nothing to scroll.
                Panel::DocumentList => {}
                Panel::Plugin(slot) => self.plugin_panels.scroll_by(slot, rows),
            }
            self.window.request_redraw();
            return;
        }
        // The wheel scrolls the pane under the pointer rather than the focused
        // one: having to click a pane before scrolling it would be a step too
        // many, and Notepad++ scrolls without moving the focus.
        if self.other.is_some() {
            let (_, second) = self.pane_rects();
            let at = (self.cursor.0 as f32, self.cursor.1 as f32);
            if second.is_some_and(|rect| rect.contains(at.0, at.1)) {
                self.scroll_with_motion(dy, true);
                return;
            }
        }
        self.scroll_with_motion(dy, false);
    }

    /// Scrolls a pane by `dy` pixels, gliding there when motion is on.
    ///
    /// The one place the wheel touches the document: with motion off it is the
    /// line it always was, and with it on the same call sets a destination and
    /// asks for the frames that reach it.
    fn scroll_with_motion(&mut self, dy: f32, other: bool) {
        let animate = self.settings.animations && self.settings.smooth_scrolling;
        if !animate {
            self.glide = None;
            self.flick = None;
            self.scroll_pane(dy, other);
            self.window.request_redraw();
            return;
        }
        let now = std::time::Instant::now();
        if self.settings.inertia {
            self.flick = Some(nn_shared::glide::Inertia::notch(self.flick, dy, now));
        } else {
            self.flick = None;
        }
        let here = self.pane_position(other);
        // A second notch extends the glide in flight rather than replacing it:
        // the curve carries on from where the text is, towards the further
        // destination, and a fast wheel reads as one movement.
        let base = match &self.glide {
            Some(glide) if glide.other == other => glide.glide.target(),
            _ => here,
        };
        let max = self.pane_max(other);
        let to = (base + dy).clamp(0.0, max);
        let stamp = self.tabs[self.active].stamp;
        match &mut self.glide {
            Some(glide) if glide.other == other => glide.glide.retarget(to),
            _ => {
                self.glide = Some(ScrollGlide {
                    glide: nn_shared::glide::Glide::for_travel(
                        here,
                        to,
                        self.settings.motion,
                        now,
                    ),
                    other,
                    stamp,
                })
            }
        }
        self.window.request_redraw();
        self.repaint_in(GLIDE_STEP);
    }

    /// Moves the pane a glide belongs to to `pos`.
    fn pane_scroll_to(&mut self, pos: f32, other: bool) {
        if other {
            if let Some(pane) = &mut self.other {
                let active = pane.active;
                pane.tabs[active].editor.scroll_to_pixels(pos);
            }
        } else {
            self.tab_mut().editor.scroll_to_pixels(pos);
        }
    }

    /// Where the pane stands now, in pixels from its first line.
    fn pane_position(&mut self, other: bool) -> f32 {
        if other {
            match &mut self.other {
                Some(pane) => {
                    let active = pane.active;
                    pane.tabs[active].editor.position_pixels()
                }
                None => 0.0,
            }
        } else {
            self.tab_mut().editor.position_pixels()
        }
    }

    /// The furthest the pane may stand.
    fn pane_max(&mut self, other: bool) -> f32 {
        if other {
            match &mut self.other {
                Some(pane) => {
                    let active = pane.active;
                    pane.tabs[active].editor.max_pixels()
                }
                None => 0.0,
            }
        } else {
            self.tab_mut().editor.max_pixels()
        }
    }

    /// Scrolls a pane by `dy` pixels and nothing else: a jump, with no glide
    /// and no frame asked for.
    fn scroll_pane(&mut self, dy: f32, other: bool) {
        if other {
            if let Some(pane) = &mut self.other {
                let active = pane.active;
                pane.tabs[active].editor.scroll_pixels(dy);
            }
        } else {
            self.tab_mut().editor.scroll_pixels(dy);
        }
    }

    /// Moves the glide on by one frame, and stops asking when it lands.
    ///
    /// Called from the top of a frame: the position it sets is the one that
    /// frame draws, so the text and the scroll bar cannot disagree.
    fn advance_glide(&mut self) {
        let Some(glide) = &self.glide else {
            return;
        };
        let now = std::time::Instant::now();
        // A tab switch ends the glide: the document that took the old one's
        // place must not be scrolled to the old one's position.
        if glide.stamp != self.tabs[self.active].stamp {
            self.glide = None;
            return;
        }
        let pos = glide.glide.position(now);
        let other = glide.other;
        let done = glide.glide.is_done(now);
        self.pane_scroll_to(pos, other);
        if done {
            self.glide = None;
            // The wheel has stopped, but a flick carries on: the last notch was
            // a moment ago and fast, so the text coasts the rest of the way at
            // a speed that is already slowing down.
            if let (Some(flick), true) = (self.flick, self.settings.inertia) {
                let coast = flick.coast();
                self.flick = None;
                if coast.abs() >= 1.0 {
                    let from = self.pane_position(other);
                    let to = (from + coast).clamp(0.0, self.pane_max(other));
                    if (to - from).abs() >= 1.0 {
                        let stamp = self.tabs[self.active].stamp;
                        self.glide = Some(ScrollGlide {
                            glide: nn_shared::glide::Glide::new_timed(
                                from,
                                to,
                                self.settings.motion,
                                nn_shared::glide::Inertia::COAST,
                                now,
                            ),
                            other,
                            stamp,
                        });
                        self.repaint_in(GLIDE_STEP);
                    }
                }
            }
        } else {
            self.repaint_in(GLIDE_STEP);
        }
    }

    /// Starts a glide from `from` to `to` on the focused pane.
    ///
    /// The caller has already moved the view (a jump, a caret move that
    /// scrolled); this puts it back where it was and lets the frames carry it
    /// to where it now belongs. The caret is where the motion put it either
    /// way, so what the reader sees is the text arriving under it.
    /// Steps the palette cross-fade, and ends it exactly on the new colours.
    fn advance_theme_fade(&mut self) {
        let Some(fade) = &self.theme_fade else {
            return;
        };
        let (palette, done) = fade.step(std::time::Instant::now());
        if done {
            self.theme_fade = None;
            self.paint_theme(palette);
        } else {
            self.paint_theme(palette);
            self.repaint_in(GLIDE_STEP);
        }
    }

    /// Starts the dropdown's opening glide when one opens, and forgets it when
    /// one closes.
    ///
    /// Watched here rather than at every path that opens a menu: a title
    /// clicked, a letter pressed, the keyboard cycling, the pointer sliding from
    /// one title to the next all end in `MenuBar::is_open`, and that is the one
    /// place the answer cannot go stale.
    fn track_menu_motion(&mut self) {
        let open = self.menu.is_open();
        let animate = self.settings.animations && self.settings.smooth_menus;
        if open && !self.menu_seen_open && animate {
            // Chrome has a shorter clock than text: 260 ms of dropdown is a
            // menu that feels stuck, whatever the scroll preset says.
            self.menu_glide = Some(nn_shared::glide::Glide::new_timed(
                0.0,
                1.0,
                self.settings.motion,
                self.settings
                    .motion
                    .duration()
                    .min(std::time::Duration::from_millis(180)),
                std::time::Instant::now(),
            ));
            self.repaint_in(GLIDE_STEP);
        }
        if !open {
            self.menu_glide = None;
        }
        self.menu_seen_open = open;
    }

    /// How far the open dropdown has come in: 0 just opened, 1 settled.
    ///
    /// Hit testing is untouched by this on purpose: a click lands on the row
    /// that will be under the pointer, which is the row the reader aimed at.
    fn menu_motion(&mut self) -> f32 {
        let Some(glide) = &self.menu_glide else {
            return 1.0;
        };
        let now = std::time::Instant::now();
        let at = glide.position(now);
        if glide.is_done(now) {
            self.menu_glide = None;
        } else {
            self.repaint_in(GLIDE_STEP);
        }
        at
    }

    fn glide_view(&mut self, from: f32, to: f32) {
        let now = std::time::Instant::now();
        self.pane_scroll_to(from, false);
        // One line of travel is a flick, not a page: the same curve against a
        // shorter clock, or typing after an arrow feels like the window is
        // catching up with the keyboard.
        let line = self.view.line_height();
        let duration = if (to - from).abs() <= line * 1.5 {
            self.settings.motion.duration().min(std::time::Duration::from_millis(90))
        } else {
            // A page or a jump to the end of the file: the clock grows with the
            // distance, or the eye reads a blur and calls it a jump.
            self.settings.motion.travel_duration(to - from)
        };
        let stamp = self.tabs[self.active].stamp;
        self.glide = Some(ScrollGlide {
            glide: nn_shared::glide::Glide::new_timed(
                from,
                to,
                self.settings.motion,
                duration,
                now,
            ),
            other: false,
            stamp,
        });
        self.window.request_redraw();
        self.repaint_in(GLIDE_STEP);
    }

    /// Whether a caret motion is one the view glides to follow.
    fn glides_after(motion: nn_core::editor::Motion) -> bool {
        use nn_core::editor::Motion as M;
        matches!(
            motion,
            M::LineUp | M::LineDown | M::PageUp | M::PageDown | M::DocStart | M::DocEnd
        )
    }

    /// Ends a glide where it was going.
    ///
    /// Any key or click does this: a caret that arrives where the text is not
    /// is worse than a jump, and the destination is what the reader asked for.
    fn stop_glide(&mut self) {
        self.flick = None;
        if let Some(glide) = self.glide.take() {
            self.pane_scroll_to(glide.glide.target(), glide.other);
        }
    }

    /// Routes a left-button press to the tab strip or the text area.
    /// Does what a press on one of the status bar's labels means.
    ///
    /// The mode is a switch and happens here; the other two open the menu that
    /// holds the rows changing them, so the list the label names is the list the
    /// press shows -- there is no second set of rows to keep in step.
    fn press_status_field(&mut self, field: nn_app::statusbar::Field) {
        use nn_app::statusbar::Field;
        let index = match field {
            Field::Mode => {
                self.tab_mut().editor.toggle_overwrite();
                self.window.request_redraw();
                return;
            }
            // The Encoding menu is the one whose untranslated title says so,
            // which survives a language change.
            Field::Encoding => self.menu.index_of_english("Encoding"),
            // The line endings are rows of a submenu of Edit, so the menu to
            // open is the one that holds them.
            Field::Eol => self.menu.index_holding(Action::EolWindows),
        };
        if let Some(index) = index {
            self.menu.open_menu(index);
        }
        self.window.request_redraw();
    }

    fn click(&mut self, x: f64, y: f64) {
        self.update_dock();
        let line_height = self.ui.line_height;
        let menu_height = self.menu_height();
        // Only the minimap arm below turns this back on.
        self.minimap_drag = false;
        // A press is not always a first press. Counting here, before any widget
        // gets its turn, keeps the count independent of what was hit: the second
        // press on the text has to know it is the second even if the first one
        // closed a menu.
        let now = std::time::Instant::now();
        let repeat = matches!(
            self.last_press,
            Some((px, py, at))
                if now.duration_since(at) <= CLICK_INTERVAL
                    && (x - px).abs() <= CLICK_SLOP
                    && (y - py).abs() <= CLICK_SLOP
        );
        self.click_count = if repeat { (self.click_count + 1).min(3) } else { 1 };
        self.last_press = Some((x, y, now));
        self.unit_drag = None;
        // A press begins a gesture, so whatever the last one was carrying is
        // let go of first: a carry has no release on a window that lost the
        // pointer, and a marker left behind would be a mark nobody could
        // explain.
        self.drag_carry = None;
        self.drag_drop = None;

        // The character grid is drawn above everything else in the overlay pass,
        // so it gets first refusal. A click on a cell inserts and leaves the
        // panel up; a click anywhere else closes it, which is the only way out
        // that does not need the keyboard.
        if self.charset.is_open() {
            match self.charset.cell_at(x as f32, y as f32) {
                Some(byte) => {
                    self.charset.set_hover(Some(byte));
                    self.insert_hovered_char();
                }
                None => {
                    self.charset.close();
                    self.window.request_redraw();
                }
            }
            self.dragging = false;
            return;
        }

        // The About box is a dialog with one button and one link. A click on the
        // link opens the address in the browser and leaves the box up, the way a
        // dialog's link does everywhere else: the browser comes to the front, and
        // the box is still there when the user comes back to it. Any other click
        // dismisses -- on the button because that is what the button says, and
        // anywhere else because that is what people try when they cannot find
        // the button.
        // The question box is drawn over everything, so it takes the click
        // first. A click on a button answers it; a click anywhere else does
        // nothing, because "anywhere else" on a dialog this small is as likely
        // to be a slip of the pointer as a refusal, and Cancel is one button
        // away when a refusal is meant.
        if self.confirm.is_open() {
            if let Some(index) = self.confirm.hit(x as f32, y as f32, line_height) {
                self.answer_confirm(index);
            }
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        if self.about.is_open() {
            if self.about.link_hit(x as f32, y as f32, line_height) {
                self.open_page(nn_app::about::link_url());
            } else {
                self.close_about();
            }
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        // The peeker is a chooser, so a click on a row commits it and a click
        // anywhere else cancels. It is tested before the context menu because
        // the two can never be open at once, and before everything else because
        // it covers the window.
        if self.peeker.is_open() {
            if let Some(index) = self.peeker.item_at(x as f32, y as f32, line_height) {
                self.peeker.set_selected(index);
                self.commit_peeker();
            } else {
                self.peeker.close();
                self.window.request_redraw();
            }
            self.dragging = false;
            return;
        }

        // An open context menu is drawn over everything, so it gets first
        // refusal: a click on a row runs it, and a click anywhere else only
        // closes it.
        if self.context.is_open() {
            let action = self.context.action_at(x as f32, y as f32, line_height);
            self.context.close();
            if let Some(action) = action {
                self.run(action);
            }
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        // The print preview covers the window, so it takes the mouse first.
        if self.print.is_open() {
            self.handle_print_click(x, y);
            self.dragging = false;
            return;
        }

        // The file browser is modal and drawn in the overlay pass, so it gets
        // first refusal over everything.
        if self.browser.is_open() {
            // Ctrl and Shift are how a list names more than one row, so they are
            // read here rather than in the browser: the modifiers are the
            // window's state, and the widget is only told what happened.
            let ctrl = self.modifiers.control_key();
            let shift = self.modifiers.shift_key();
            // The type list covers the file list while it is showing, so it takes
            // the click first: a row there chooses a type, and a click anywhere
            // else puts it away without choosing.
            if self.browser.is_showing_types() {
                if let Some(row) = self.browser.type_row_at(x as f32, y as f32) {
                    self.browser.pick_type_at(row);
                } else {
                    self.browser.hide_types();
                }
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
            // The `Type:` line is the pulldown: clicking it opens the list.
            if self.browser.on_type_line(x as f32, y as f32) {
                self.browser.show_types();
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
            if let Some(row) = self.browser.row_at(x as f32, y as f32) {
                if shift {
                    self.browser.mark_range(row, ctrl);
                } else if ctrl {
                    self.browser.toggle_mark(row);
                } else if row == self.browser.selected_index() {
                    let paths = self.browser.enter();
                    if !paths.is_empty() {
                        self.browser.close();
                        self.open_files(&paths);
                    }
                } else {
                    self.browser.set_selected(row);
                }
            }
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        // The shortcut editor sits on top of the preferences dialog, so it gets
        // first refusal over everything.
        if self.shortcuts.is_open() {
            if let Some(row) = self.shortcuts.row_at(x as f32, y as f32) {
                if row == self.shortcuts.selected_index() && !self.shortcuts.is_capturing() {
                    self.shortcuts.begin_capture();
                } else {
                    self.shortcuts.set_selected(row);
                }
            }
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        // The plugin manager is modal too, and older than the pointer: a click
        // on a row flips it, a click anywhere else closes the list. Closing is
        // safer than ignoring, because a modal with no exit but a key is a trap
        // for anyone who reached for the mouse.
        if self.plugin_list.is_open() {
            let (px, py) = (x as f32, y as f32);
            match self.plugin_list.row_at(px, py) {
                Some(index) => {
                    self.plugin_list.set_selected(index);
                    if let Some((index, enabled)) = self.plugin_list.toggle() {
                        self.set_plugin_enabled(index, enabled);
                    }
                }
                None => {
                    self.plugin_list.close();
                    self.window.request_redraw();
                }
            }
            self.dragging = false;
            return;
        }

        // The Generate dialog is a modal box: a click on its button copies, a
        // click on the box does nothing, and a click outside closes it.
        if self.hash_dialog.is_open() {
            let (px, py) = (x as f32, y as f32);
            if self.hash_dialog.copy_hit(px, py) {
                self.copy_hash_digest();
            } else if !self.hash_dialog.contains(px, py) {
                self.hash_dialog.close();
            }
            self.window.request_redraw();
            self.dragging = false;
            return;
        }

        // The toolbar customizer stands over that panel, so it is offered the
        // click first: a click on a row flips it, a click anywhere else closes
        // the list and leaves the panel underneath it open, which is what the
        // shortcut editor does.
        if self.toolbar_list.is_open() {
            let (px, py) = (x as f32, y as f32);
            match self.toolbar_list.row_at(px, py) {
                Some(index) => {
                    self.toolbar_list.set_selected(index);
                    self.toolbar_list.toggle();
                    self.apply_toolbar_hidden();
                }
                None => self.toolbar_list.close(),
            }
            self.window.request_redraw();
            self.dragging = false;
            return;
        }

        // The preferences dialog is modal and drawn in the overlay pass, so it
        // gets first refusal over everything.
        if self.prefs.is_open() {
            let (px, py) = (x as f32, y as f32);
            // An open list covers part of the dialog, so it is offered the click
            // before the rows are; a click outside it closes it, the way a menu
            // closes on a click elsewhere.
            if self.prefs.picker_open() {
                if let Some(index) = self.prefs.picker_at(px, py) {
                    // A click settles a list the way Enter does, so it writes
                    // the file: the preview is already on screen.
                    if self.prefs.picker_select(index) {
                        self.prefs.picker_choose();
                        self.apply_settings();
                    }
                } else if self.prefs.close_picker() {
                    // Clicking away from a list is the mouse's Escape, so it
                    // puts back the value the list opened on.
                    self.apply_settings_quiet();
                }
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
            if let Some(row) = self.prefs.row_at(px, py) {
                self.prefs.set_selected(row);
                if self.prefs.selected().is_action() {
                    self.open_prefs_action(self.prefs.selected());
                } else if !self.prefs.open_picker() && self.prefs.adjust(1) {
                    self.apply_settings();
                }
            }
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        if self.styles.is_open() {
            // A press in the family list picks the face it landed on: the list
            // is a list of answers, and a press on an answer is the answer.
            if self.styles.families_open() {
                if let Some(index) = self.styles.family_at(x as f32, y as f32) {
                    self.styles.family_select(index);
                    if self.styles.family_choose() {
                        self.after_style_change();
                    }
                }
            } else if let Some(row) = self.styles.row_at(x as f32, y as f32) {
                self.styles.set_selected(row);
            }
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        if self.udl.is_open() {
            self.press_udl(x as f32, y as f32);
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        // The status bar's own labels. The encoding, the line ending and the
        // mode are the three a reader points at to change something, and a
        // press on one opens the menu its label names -- the row that changes
        // what the label says, reached where the label is.
        if self.chrome.shows_status() {
            let top = self.gpu.config.height as f32 - self.status_height();
            if (y as f32) >= top {
                let width = self.gpu.config.width as f32;
                let padding = self.view.padding();
                if let Some(field) = self.status.field_at(x as f32, width, padding) {
                    self.press_status_field(field);
                }
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
        }

        // The Run bar's `...`, asked before anything else for the same reason the
        // bar is modal for the keyboard: it is the only control on a strip that
        // is otherwise a field, and a press on it can only be meant for it.
        if self.prompt.has_browse() {
            let top = menu_height + self.toolbar_height() + self.tab_height();
            if self.prompt.browse_at(
                x as f32,
                y as f32,
                self.gpu.config.width as f32,
                top,
                line_height,
                self.view.padding(),
            ) {
                self.browse_for_program();
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
        }

        // The menu gets first refusal: an open dropdown covers the editor.
        if self.menu.is_open() || (y as f32) < menu_height {
            let width = self.gpu.config.width as f32;
            if let Some(action) = self.menu.click(x as f32, y as f32, line_height, width) {
                self.run(action);
            }
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        // A press on a panel's name or splitter is a gesture about the panel, not
        // about what is inside it: the dock is asked before the panels, so a
        // press on the strip that carries a list does not also land on the
        // list's first row.
        if let Some(drag) = self.dock_chrome_at(x as f32, y as f32) {
            self.begin_dock_drag(drag, x, y);
            return;
        }

        // The workspace panel is a dock like the others, so a click in its
        // rectangle belongs to it and never reaches the text -- on whichever edge
        // the reader has put it.
        if let Some(area) = self.panel_content(Panel::Folder) {
            if area.contains(x as f32, y as f32) {
                if self.folder.filter_at(y as f32, area, line_height) {
                    self.folder.focus_filter();
                } else if let Some(row) = self.folder.row_at(y as f32, area, line_height) {
                    self.folder.select(row);
                    if let Some(path) = self.folder.path_at(row) {
                        if self.folder.is_dir_at(row) {
                            self.folder.tree_mut().toggle(&path);
                        } else {
                            self.open_path(&path);
                        }
                    }
                } else {
                    self.folder.blur_filter();
                }
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
        }

        // The Document List panel is docked over the status bar, so a press in
        // its band belongs to it: the header sorts, a row switches, and nothing
        // else on the panel answers one.
        if let (Some(area), true) = (self.panel_content(Panel::DocumentList), self.docs.is_open()) {
            if area.contains(x as f32, y as f32) {
                let line_height = self.ui.line_height;
                if let Some(column) = self.docs.column_at(x as f32, y as f32, area, line_height) {
                    if self.docs.click_header(column) {
                        self.save_docs_view();
                    }
                } else if let Some(tab) = self.docs.tab_at(y as f32, area, line_height) {
                    self.switch_tab(tab);
                }
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
        }

        // The completion popup is drawn in the overlay pass, above the editor,
        // so it gets the next refusal after the menu.
        if self.complete.is_open() {
            if let Some(index) = self.complete.item_at(x as f32, y as f32, line_height) {
                self.complete.set_selected(index);
                self.accept_completion();
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
        }

        // The floating Search window, when that is the presentation chosen: a
        // press on it belongs to it, and a press anywhere else falls through to
        // the document, because a search is not modal -- Find Next is only
        // useful if you can still edit the text behind the dialog.
        if self.find.open && self.find.floating() {
            if let Some(hit) =
                self.find_dialog
                    .hit_at(&self.find, x as f32, y as f32, line_height)
            {
                match hit {
                    nn_app::finddialog::DialogHit::Title => {
                        self.find_dialog.begin_drag(x as f32, y as f32);
                    }
                    other => self.apply_dialog_hit(other),
                }
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
        }

        if let Some(action) = self.toolbar.click(
            x as f32,
            y as f32,
            menu_height,
            self.gpu.config.width as f32,
            line_height,
        ) {
            self.run(action);
            self.dragging = false;
            self.window.request_redraw();
            return;
        }

        // The find bar is docked above the status bar, so a press in its band
        // belongs to it: a chip flips a setting, a button runs its command, and
        // a press in either field puts the caret there. Nothing used to look at
        // the bar at all, so the settings were drawn but unreachable.
        if self.find.open {
            let top = self.find_bar_top();
            let hit = self.find.hit_at(
                x as f32,
                y as f32,
                self.gpu.config.width as f32,
                top,
                line_height,
                self.view.padding(),
            );
            // The open history list hangs over the document above the bar, so a
            // press in its band belongs to it even though it is outside the
            // bar's own rectangle.
            let in_list = matches!(hit, Some(nn_app::findbar::Hit::HistoryEntry(_)));
            // The band ends at the bar's own bottom: everything below it belongs
            // to the results panel, which sits between the bar and the status
            // bar, and a press there must open its hit instead of doing nothing.
            let bottom =
                top + self
                    .find
                    .height(self.gpu.config.width as f32, line_height, self.view.padding());
            let inside = (y as f32) >= top && (y as f32) < bottom;
            if inside || in_list {
                self.apply_find_hit(hit);
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
            if self.find.history_open().is_some() {
                // A press anywhere else is a decision to leave the list alone.
                self.find.close_history();
            }
        }

        // The divider is grabbed before the panes are: a drag that started on
        // the bar has to keep moving it even when the pointer crosses into a
        // pane, and a click on the bar must not also move the caret.
        if let Some(divider) = self.divider_rect() {
            if divider.contains(x as f32, y as f32) {
                self.divider_drag = true;
                self.dragging = false;
                return;
            }
        }

        // A click anywhere in the unfocused pane focuses it, so the rest of this
        // function can go on assuming that `self.tabs` and `self.view` are the
        // pane under the pointer.
        if self.other.is_some() {
            let (_, second) = self.pane_rects();
            if second.is_some_and(|rect| rect.contains(x as f32, y as f32)) {
                self.focus_other();
            }
        }

        // The arrows live in the strip's trailing edge, over no tab at all, so
        // they come before everything else in the strip.
        if let Some(direction) = self.tab_arrow_at(x, y) {
            if self.tab_bar.scroll_step(direction) {
                self.window.request_redraw();
            }
            self.dragging = false;
            return;
        }

        // The cross and the pin sit inside the active tab, so they are tested
        // before the tab itself: a click on the cross must close the document,
        // not merely reselect it.
        match self.tab_button_at(x, y) {
            Some(TabButton::Close) => {
                self.close_tab();
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
            Some(TabButton::Pin) => {
                self.pin_tab();
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
            None => {}
        }

        // A click on a tab switches to it and stops there: falling through would
        // also move the caret in the document the click just left.
        if let Some(index) = self.tab_at(x, y) {
            // The second press of a double click closes the document the tab
            // names, as Notepad++ does when the preference is on. It goes
            // through the same path the cross and the shortcut take, so a tab
            // that is pinned stays and one with unsaved work is asked about.
            if self.settings.tab_double_click_closes && self.click_count >= 2 {
                self.switch_tab(index);
                self.close_tab();
                self.dragging = false;
                self.window.request_redraw();
                return;
            }
            // Remembered in case this click turns into a drag: a tab released
            // over the other view is moved there, the way Notepad++ does it.
            self.tab_press = Some((index, x, y));
            self.switch_tab(index);
            self.dragging = false;
            return;
        }
        // The band below the toolbar belongs to the strip even when the click
        // missed a tab, so it must not reach the text behind it.
        if (y as f32) < self.strip_band().1 {
            self.dragging = false;
            return;
        }
        if let Some(area) = self.panel_content(Panel::ChangeHistory) {
            if area.contains(x as f32, y as f32) {
                if let Some(index) = self.history.row_at(y as f32, area, line_height) {
                    let keep = self.history.rows()[index].keep;
                    self.revert_to_step(keep);
                }
                self.dragging = false;
                return;
            }
        }
        if let Some(area) = self.panel_content(Panel::Results) {
            if area.contains(x as f32, y as f32) {
                // The rows are a tree: a file's own row is the fold, a line
                // under it is the open, which is what a click on this panel has
                // always meant.
                if let Some(index) = self.results.node_at(y as f32, area, line_height) {
                    self.results.set_current(index);
                    match self.results.node(index).cloned() {
                        Some(nn_shared::results::Node::File { path, .. }) => {
                            self.results.toggle_fold(&path);
                        }
                        Some(nn_shared::results::Node::Hit { hit }) => self.open_hit(hit),
                        None => {}
                    }
                }
                self.dragging = false;
                return;
            }
        }
        if let Some(area) = self.panel_content(Panel::FunctionList) {
            if area.contains(x as f32, y as f32) {
                if let Some(index) = self.functions.symbol_at(y as f32, area, line_height) {
                    self.goto_symbol(index);
                }
                self.dragging = false;
                return;
            }
        }
        // The width, not `is_enabled`: distraction-free mode suppresses the
        // minimap without forgetting the preference, and a suppressed column
        // must not swallow clicks in the margin beside the text.
        if self.view.minimap().width() > 0.0 && x >= self.view.text_right() as f64 {
            self.minimap_drag = true;
            self.minimap_scroll_to(y);
            self.dragging = false;
            return;
        }
        if x >= self.view.bookmark_left() as f64 && x < self.view.fold_left() as f64 {
            let line = self.view.line_at(&mut self.tabs[self.active].editor, y as f32);
            self.tabs[self.active].editor.doc.toggle_bookmark(line);
            self.window.request_redraw();
            return;
        }
        if x >= self.view.fold_left() as f64 && x < self.view.text_left() as f64 {
            let line = self.view.line_at(&mut self.tabs[self.active].editor, y as f32);
            self.tabs[self.active].editor.doc.toggle_fold(line);
            self.window.request_redraw();
            return;
        }
        // The pane's chrome comes off before the editor sees the point: a window
        // y counts the menu bar, the toolbar and the tab strip as if they were
        // text, and the caret would land that far down the document. The x is
        // kept in window pixels because the conversion to a column is the view's:
        // it is read through the shaped row, which is where the glyphs are.
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        // The second press takes the unit under the pointer and the third takes
        // the whole line, which is what a double and a triple click mean
        // everywhere else. Both return here: the caret the selection left at the
        // end of the unit is already where the next keystroke goes, and running
        // the single-click path after it would collapse what was just selected.
        if self.click_count >= 2 {
            let unit = if self.click_count >= 3 {
                ClickUnit::Line
            } else {
                ClickUnit::Word
            };
            let pos = self.char_at_window(x as f32, y as f32);
            let range = match unit {
                ClickUnit::Word => self.tab().editor.word_range_at(pos),
                ClickUnit::Line => Some(self.tab().editor.line_range_at(pos)),
            };
            if let Some(range) = range {
                let (start, end) = (range.start, range.end);
                self.tab_mut().editor.select_range(start..end);
                // Held for the drag that usually follows: a drag out of a word
                // takes whole words, and out of a line whole lines.
                self.unit_drag = Some((unit, (start, end)));
            }
            self.block_anchor = None;
            self.select_anchor = None;
            self.refresh_brace();
            self.window.request_redraw();
            return;
        }
        // Ctrl+click drops another caret instead of moving the one there is, and
        // takes it away again when one already stands there: Notepad++'s gesture
        // is a toggle, which is the only way to undo a caret placed by mistake
        // without dropping all of them. It is also the only way to place carets
        // on lines that are not adjacent.
        if self.modifiers.control_key() {
            let pos = self.char_at_window(x as f32, y as f32);
            self.tab_mut().editor.toggle_caret_at(pos);
            self.block_anchor = None;
            self.refresh_brace();
            self.window.request_redraw();
            return;
        }
        // A press *inside* the selection carries it rather than collapsing it:
        // that is the gesture that moves a block, and a release without moving
        // is still an ordinary click -- it collapses the selection where it
        // stands, which the release path does. A shift press and a rectangle
        // drag are selections being made, not blocks being moved.
        if !shift && !alt && !self.column_mode {
            let pos = self.char_at_window(x as f32, y as f32);
            if let Some(carry) = nn_shared::dragtext::pick(&self.tab().editor, pos) {
                self.drag_carry = Some((carry, (x, y), false));
                self.drag_drop = Some(pos);
                self.block_anchor = None;
                self.select_anchor = None;
                self.window.request_redraw();
                return;
            }
        }
        self.caret_from_window(x as f32, y as f32, shift);
        // Alt+drag is the one-off rectangle; column mode makes every drag one.
        // Both end up in the same anchor, so the drag code needs no second path.
        self.block_anchor = if alt || self.column_mode {
            Some(self.tab().editor.caret_point())
        } else {
            None
        };
        // A click is a new intent, so a half-finished Begin/End Select is dropped
        // rather than silently completed from wherever the click landed.
        self.select_anchor = None;
        self.refresh_brace();
        self.window.request_redraw();
    }

    /// The commands offered by a right-click in the text area.
    fn editor_menu_entries(&self) -> Vec<Entry> {
        let editor = &self.tab().editor;
        let entries = context::editor_entries(
            editor.can_undo(),
            editor.can_redo(),
            !editor.selections.primary().is_empty(),
            editor.doc.len_chars() == 0,
        );
        match &self.context_layout {
            Some(layout) => context::apply_layout(entries, layout),
            None => entries,
        }
    }

    /// The commands offered by a right-click on the results panel.
    ///
    /// The four rows Notepad++'s Find result window has, in its order: copy the
    /// row, copy the list, narrow the list, and put the match on that row in
    /// hand for a replacement. A row that cannot act -- a file's own row has no
    /// match to replace -- is offered greyed rather than missing, because a menu
    /// whose rows move under the pointer is worse than one row that does not
    /// light.
    fn results_menu_entries(&self) -> Vec<Entry> {
        let on_a_line = matches!(
            self.results
                .current()
                .and_then(|index| self.results.node(index)),
            Some(nn_shared::results::Node::Hit { .. })
        );
        let any = !self.results.hits().is_empty();
        vec![
            Entry::labelled("Copy".to_string(), Action::CopyResult, on_a_line),
            Entry::labelled("Copy All".to_string(), Action::CopyAllResults, any),
            Entry::labelled("Find in These Results".to_string(), Action::FindInResults, any),
            Entry::labelled(
                "Replace in This Result".to_string(),
                Action::ReplaceResult,
                on_a_line,
            ),
        ]
    }

    /// The commands offered by a right-click on a tab.
    fn tab_menu_entries(&self) -> Vec<Entry> {
        let tab = self.tab();
        context::tab_entries(
            self.tabs.len(),
            self.active,
            tab.editor.doc.is_read_only(),
            tab.pinned,
            tab.colour,
        )
    }

    /// Opens the document peeker on the current tab.
    ///
    /// Refuses with one document: a list of one is not a choice, and the box
    /// would cover the text for nothing.
    fn open_peeker(&mut self) {
        if self.tabs.len() < 2 {
            return;
        }
        // A pinned tab is marked here as well as in the strip: the chooser is
        // where a user looks for a document they cannot see, and a pin they
        // cannot see is a pin they will try to close.
        // The documents as they were last in front, which is the order of the
        // Document List: a chooser is where a reader looks for the document they
        // just left. The tabs behind the rows are kept, because a row answers
        // with its own number and that number is no longer the tab's.
        let stamps: Vec<u64> = self.tabs.iter().map(|tab| tab.stamp).collect();
        let order = self.mru.order(&stamps);
        let titles: Vec<String> = order
            .iter()
            .map(|&index| {
                let tab = &self.tabs[index];
                if tab.pinned {
                    format!("* {}", tab.title())
                } else {
                    tab.title()
                }
            })
            .collect();
        let selected = order
            .iter()
            .position(|&index| index == self.active)
            .unwrap_or(0);
        self.peeker_tabs = order;
        self.peeker.show(titles, selected);
        self.window.request_redraw();
    }

    /// Switches to the document the peeker has highlighted.
    fn commit_peeker(&mut self) {
        if let Some(index) = self.peeker.selected() {
            self.peeker.close();
            // The row, not the tab: `peeker_tabs` is what says which document
            // the row stood for.
            if let Some(&tab) = self.peeker_tabs.get(index) {
                self.switch_tab(tab);
            }
        }
        self.window.request_redraw();
    }

    /// Handles a key while the document peeker is open.
    ///
    /// `Ctrl+Tab` moves down as well as opening, so holding it walks the list the
    /// way Notepad++ does. Enter commits and anything else cancels: the peeker is
    /// modal to the keyboard, and a chooser that let a keystroke through to the
    /// document behind it would be a trap.
    fn handle_peeker_key(&mut self, event: &winit::event::KeyEvent) {
        let ctrl = self.modifiers.control_key();
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => self.peeker.move_selection(1),
            Key::Named(NamedKey::ArrowUp) => self.peeker.move_selection(-1),
            Key::Named(NamedKey::Tab) if ctrl => self.peeker.move_selection(1),
            Key::Named(NamedKey::Enter) => {
                self.commit_peeker();
                return;
            }
            _ => self.peeker.close(),
        }
        self.window.request_redraw();
    }

    /// Opens the context menu for whatever is under the pointer.
    ///
    /// A right-click while a menu is already open closes it and opens nothing,
    /// which is what every desktop does and gives the user a way out that does
    /// not need the Escape key.
    fn right_click(&mut self, x: f64, y: f64) {
        self.update_dock();
        if self.context.is_open() {
            self.context.close();
            self.window.request_redraw();
            return;
        }
        // A modal owns the window while it is up, so there is nothing to offer
        // a right-click behind it.
        if self.modal_open() {
            return;
        }
        // The bar between two views carries the one command that is about the
        // layout itself, which no other menu can offer: Notepad++ puts the
        // rotation on the splitter's own right-click, and so does this.
        if let Some(divider) = self.divider_rect() {
            if divider.contains(x as f32, y as f32) {
                let entries = context::divider_entries(self.split);
                if !entries.is_empty() {
                    self.context.show(x as f32, y as f32, entries);
                    self.window.request_redraw();
                }
                return;
            }
        }
        // The tab strip is the other part of the chrome with a menu. The pane
        // under the pointer is focused first, exactly as a left click does, so
        // that the strip whose band is checked is the strip the pointer is on.
        if self.other.is_some() {
            let (_, second) = self.pane_rects();
            if second.is_some_and(|rect| rect.contains(x as f32, y as f32)) {
                self.focus_other();
            }
        }
        if let Some(index) = self.tab_at(x, y) {
            // The menu acts on the tab it was opened on, so that tab is made
            // active first. Notepad++ leaves the active tab alone and acts on the
            // one under the pointer; switching is the simpler rule, and the only
            // visible difference is which tab is highlighted.
            self.switch_tab(index);
            let entries = self.tab_menu_entries();
            self.context.show(x as f32, y as f32, entries);
            self.window.request_redraw();
            return;
        }
        if (y as f32) < self.strip_band().1 {
            return;
        }
        // The workspace tree is a file list, and a file list answers a right
        // click with its own menu: the row under the pointer is selected first,
        // so the reader sees what the menu is about, and the rows are the three
        // things a left click cannot do there. Everything else in the panel keeps
        // its left-click behaviour and offers nothing here.
        if let Some(area) = self.panel_content(Panel::Folder) {
            if area.contains(x as f32, y as f32) {
                let line_height = self.view.line_height();
                if let Some(row) = self.folder.row_at(y as f32, area, line_height) {
                    self.folder.select(row);
                }
                let entries = context::folder_entries();
                self.context.show(x as f32, y as f32, entries);
                self.window.request_redraw();
                return;
            }
        }
        // Only the text area has an editing menu. The gutter, the minimap and
        // the panels keep their left-click behaviour and offer nothing here.
        if (x as f32) < self.view.text_left() || (x as f32) >= self.view.text_right() {
            return;
        }
        if let Some(area) = self.panel_content(Panel::Results) {
            // Notepad++'s Find result window offers four rows on a right click,
            // and this is that menu: the row under the pointer is named first so
            // the rows act on the one the menu was opened over.
            let line_height = self.view.line_height();
            if let Some(index) = self.results.node_at(y as f32, area, line_height) {
                self.results.set_current(index);
            }
            let entries = self.results_menu_entries();
            self.context.show(x as f32, y as f32, entries);
            self.window.request_redraw();
            return;
        }
        if self.dock_under(x as f32, y as f32).is_some() {
            return;
        }
        let entries = self.editor_menu_entries();
        self.context.show(x as f32, y as f32, entries);
        self.window.request_redraw();
    }

    /// Answers one call from the API (`npp --call`, or the MCP server behind it).
    ///
    /// The call has been parsed already: what is left is the part that needs the
    /// window -- which tab a path names, what the caret is in it, running a
    /// command the menu could have run. Every failure is an answer rather than a
    /// panic, because the caller is a script that cannot see the screen.
    fn call(&mut self, call: nn_app::api::Call) -> serde_json::Value {
        use nn_app::api;
        // A close-all that is asking holds tab indices from the strip it was
        // opened on. The caller's call arrives between two frames, while the
        // question is up: a command that closes or reorders tabs would renumber
        // them under the question, and the answers would then save or discard a
        // document the reader never saw. The reading calls stay open, because
        // reading cannot move a tab.
        if self.close_all_pending.is_some() && matches!(call, api::Call::Command { .. }) {
            return api::Error {
                code: api::FAILED,
                message: "a close-all question is on screen; answer it first, because the \
                          commands can renumber the tabs it is asking about"
                    .to_string(),
            }
            .value();
        }
        match call {
            api::Call::Help => serde_json::json!({"ok": true, "help": api::help()}),
            api::Call::Status => api::status(
                env!("CARGO_PKG_VERSION"),
                self.tabs.len(),
                self.active,
            ),
            api::Call::DocumentList => {
                let documents: Vec<api::DocumentInfo> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(index, tab)| api::DocumentInfo {
                        path: tab
                            .editor
                            .doc
                            .path()
                            .map(|path| path.to_string_lossy().to_string()),
                        modified: tab.editor.doc.is_dirty(),
                        language: tab.language_name(&self.langs),
                        active: index == self.active,
                    })
                    .collect();
                api::documents(&documents)
            }
            api::Call::DocumentGet { which, range } => {
                let Some(index) = self.api_tab(&which) else {
                    return not_open(&which);
                };
                let tab = &self.tabs[index];
                let text = tab.editor.doc.text();
                let chars = tab.editor.doc.len_chars();
                let selection = selection_of(&tab.editor);
                let text = match range {
                    Some((start, end)) => {
                        if start >= chars {
                            return api::Error {
                                code: api::BAD_REQUEST,
                                message: format!(
                                    "`range` starts at {start} and the document is {chars} characters"
                                ),
                            }
                            .value();
                        }
                        text.chars()
                            .skip(start)
                            .take(end.min(chars) - start)
                            .collect()
                    }
                    None => text,
                };
                api::document(&api::DocumentText {
                    path: tab
                        .editor
                        .doc
                        .path()
                        .map(|path| path.to_string_lossy().to_string()),
                    text,
                    caret: tab.editor.caret(),
                    selection,
                    eol: tab.editor.doc.eol().name(),
                    modified: tab.editor.doc.is_dirty(),
                    chars,
                })
            }
            api::Call::DocumentSet {
                which,
                text,
                range,
            } => {
                let Some(index) = self.api_tab(&which) else {
                    return not_open(&which);
                };
                self.active = index;
                // Both arms replace the whole rope, so both leave a table of
                // default ink behind: the page has to be coloured again from the
                // top, and `highlight_from` cannot do it (see `forget_styling`).
                match range {
                    None => self.after_edit(move |ed| ed.doc.set_text(&text)),
                    Some((start, end)) => {
                        let whole = self.tab().editor.doc.text();
                        let chars = whole.chars().count();
                        if start >= chars || end > chars {
                            return api::Error {
                                code: api::BAD_REQUEST,
                                message: format!(
                                    "`range` {start}..{end} is outside a document of {chars} characters"
                                ),
                            }
                            .value();
                        }
                        let head: String = whole.chars().take(start).collect();
                        let tail: String = whole.chars().skip(end).collect();
                        let replaced = format!("{head}{text}{tail}");
                        self.after_edit(move |ed| ed.doc.set_text(&replaced));
                    }
                }
                self.tabs[index].forget_styling();
                api::done(&[
                    ("path", self.api_path(index)),
                    ("chars", serde_json::json!(self.tabs[index].editor.doc.len_chars())),
                ])
            }
            api::Call::DocumentSave { which } => {
                let Some(index) = self.api_tab(&which) else {
                    return not_open(&which);
                };
                if self.tabs[index].editor.doc.path().is_none() {
                    return api::Error {
                        code: api::FAILED,
                        message: "that document has never been saved, so it has no file to write"
                            .to_string(),
                    }
                    .value();
                }
                self.active = index;
                self.save_active();
                api::done(&[("path", self.api_path(index))])
            }
            api::Call::Command {
                name,
                text,
                range,
                whole,
            } => {
                let Some(action) = nn_app::menu::action_from_name(&name) else {
                    return api::Error {
                        code: api::UNKNOWN_METHOD,
                        message: format!(
                            "no command called {name:?}; the MCP tool `list_commands` names the ones that work on text"
                        ),
                    }
                    .value();
                };
                // A command works on the selection, so picking the block first is
                // all it takes to run one over a whole document.
                if whole {
                    self.after_edit(|ed| ed.select_all());
                } else if let Some((start, end)) = range {
                    let chars = self.tab().editor.doc.len_chars();
                    if start > end || end > chars {
                        return api::Error {
                            code: api::BAD_REQUEST,
                            message: format!(
                                "`range` {start}..{end} is outside a document of {chars} characters"
                            ),
                        }
                        .value();
                    }
                    self.after_edit(|ed| ed.select_range(start..end));
                }
                self.run(action);
                // A command over the whole document replaces every line of it,
                // so nothing the tab had coloured survives -- the same pass
                // `document.set` needs, for the same reason.
                if whole {
                    self.tab_mut().forget_styling();
                }
                let mut fields = vec![("command", serde_json::json!(name))];
                if text {
                    fields.push((
                        "text",
                        serde_json::json!(self.tab().editor.doc.text()),
                    ));
                }
                api::done(&fields)
            }
        }
    }

    /// The tab a call names, or `None` when no tab has that path open.
    ///
    /// The comparison is on the resolved path, so a call that says `notes.txt`
    /// from another working directory still finds the tab that has
    /// `/home/stef/notes.txt` open.
    fn api_tab(&self, which: &nn_app::api::Which) -> Option<usize> {
        match which {
            nn_app::api::Which::Active => Some(self.active),
            nn_app::api::Which::Path(path) => {
                let wanted = nn_app::single::absolute(std::path::Path::new(path));
                self.tabs.iter().position(|tab| {
                    tab.editor
                        .doc
                        .path()
                        .map(|open| nn_app::single::absolute(open) == wanted)
                        .unwrap_or(false)
                })
            }
        }
    }

    /// A tab's path as JSON, `null` for a document that has never been saved.
    fn api_path(&self, index: usize) -> serde_json::Value {
        match self.tabs[index].editor.doc.path() {
            Some(path) => serde_json::json!(path.to_string_lossy()),
            None => serde_json::Value::Null,
        }
    }

    /// Runs a menu command.
    /// Runs a menu command, with the shared table asked first and the window's
    /// own match after it.
    fn run(&mut self, action: Action) {
        // A menu command is part of what a recording keeps, so a macro can reach a
        // row that is not also a keystroke. The six macro rows are refused by the
        // shared rule, and the step carries the name rather than the row so a
        // macro saved today plays in a build whose menu has moved.
        if let Some(step) = nn_shared::host::recorded(action) {
            self.recorder.record(step);
        }
        nn_shared::host::run(action, self);
        self.window.request_redraw();
    }

    /// Switches to the theme row `index` names, and records it.
    ///
    /// The Settings menu is the discoverable half of the theme choice: the
    /// Preferences row opens the same list, which is where you go to browse it,
    /// while this is where you name one you already know.
    ///
    /// A row is either a built-in palette or a `stylers.xml` from the themes
    /// folder, and the two are stored differently, which is why the choice is
    /// not just a `ThemeChoice`: the file goes into `theme_path`, which is the
    /// field the import fills in, and picking a built-in clears it. Clearing is
    /// the half that matters: a file wins over the built-in palette when the
    /// settings are applied, so a user who imported a theme and then named
    /// "Dark" in the menu used to be told nothing while the screen kept the
    /// imported colours.
    fn choose_theme_row(&mut self, index: usize) {
        // The pick is the recorded theme from here, so the preview stops being a
        // separate thing: everything below draws and writes what was chosen.
        self.theme_preview = None;
        let Some(row) = nn_shared::themes::rows().get(index).cloned() else {
            return;
        };
        // A file has to be read before it is recorded: one that will not parse
        // would leave the screen on the palette it was already drawing while
        // the settings named a theme that never appears.
        if let Some(path) = row.path() {
            if let Err(reason) = nn_shared::theme::read_stylers(path) {
                self.status.set_message(Some(reason));
                return;
            }
        }
        let mut settings = self.settings.clone();
        match row.choice() {
            Some(choice) if settings.theme == choice && settings.theme_path.is_none() => return,
            Some(choice) => {
                settings.theme = choice;
                settings.theme_path = None;
            }
            None if settings.theme_path == row.stored_path() => return,
            None => settings.theme_path = row.stored_path(),
        }
        self.prefs.set_settings(settings);
        self.apply_settings();
        self.status
            .set_message(Some(format!("Theme: {}", row.label())));
    }

    /// Switches the interface to the translation the Settings menu names.
    ///
    /// The row carries the position in the Preferences Language list, so the
    /// choice is read from there rather than from a second copy of the names.
    /// An empty file name is English; `apply_settings` reloads the catalogue and
    /// so relabels the whole window, menus included, on the press.
    fn choose_interface_language(&mut self, index: usize) {
        let Some((file, label)) = self.prefs.languages().get(index).cloned() else {
            return;
        };
        let mut settings = self.settings.clone();
        settings.language = if file.is_empty() { None } else { Some(file) };
        if settings.language == self.settings.language {
            return;
        }
        self.prefs.set_settings(settings);
        self.apply_settings();
        let message = format!("Language: {label}");
        self.status.set_message(Some(message));
    }

    /// Draws the theme row under the highlight, without recording it.
    ///
    /// A palette is judged by looking at it, and twenty-one of them read one
    /// menu at a time is not a way to look. The row under the pointer is drawn
    /// as soon as it is reached; leaving it, or closing the menu, puts the theme
    /// the settings name back, and only the pick writes one down. Called from
    /// every frame, and acts only when the row under the highlight changed.
    fn update_theme_preview(&mut self) {
        let target = if self.menu.is_open() {
            match self.menu.hovered_action() {
                Some(Action::Theme(index)) => Some(index),
                _ => None,
            }
        } else {
            None
        };
        if target == self.theme_preview {
            return;
        }
        self.theme_preview = target;
        match target {
            Some(index) => self.preview_theme(index),
            None => self.restore_recorded_theme(),
        }
    }

    /// The theme a row names, drawn without touching the settings.
    ///
    /// The list is built from the themes folder each time, which is a scan of a
    /// handful of files once per row crossed rather than once per pixel, and it
    /// keeps the preview on the same rows the menu was built from.
    fn preview_theme(&mut self, index: usize) {
        let Some(row) = nn_shared::themes::rows().get(index).cloned() else {
            return;
        };
        // Through `apply_theme` rather than straight onto the view: a hover is
        // the one place a palette swap is seen, because a pick has already been
        // previewed by the time it commits. With the fade on, moving down the
        // list walks the window from one palette to the next; with it off, each
        // row lands at once, which is what a reader who turned it off asked for.
        if let Some(choice) = row.choice() {
            let mut settings = self.settings.clone();
            settings.theme = choice;
            settings.theme_path = None;
            self.apply_theme(nn_shared::theme::settings_theme(&settings, self.system_light));
            return;
        }
        if let Some(path) = row.path() {
            // A file that will not parse previews nothing: the pick refuses it
            // with a sentence, and a hover has no business saying anything.
            if let Some(theme) = nn_shared::theme::saved_theme(&path.to_string_lossy()) {
                self.apply_theme(nn_shared::tone::toned(theme, self.settings.tone));
            }
        }
    }

    /// Puts the theme the settings name back on the screen.
    fn restore_recorded_theme(&mut self) {
        self.apply_theme(nn_shared::theme::settings_theme(
            &self.settings,
            self.system_light,
        ));
        self.apply_saved_theme();
    }

    /// Flips between the dark and the light palette.
    ///
    /// The theme lives in the view and every other widget is handed it at draw
    /// time, so one assignment repaints the whole window.
    fn toggle_theme(&mut self) {
        // By brightness rather than by identity, so the toggle still does
        // something sensible when the current theme was imported from a file
        // and is neither of the two built-in ones.
        let next = if self.view.theme().background.luminance() < 128 {
            Theme::LIGHT
        } else {
            Theme::DARK
        };
        // The tone belongs to the window rather than to the palette, so the flip
        // keeps it: the light palette has no dark chrome to tint and comes out
        // plain, and flipping back restores the tone the row names.
        self.view.set_theme(nn_shared::tone::toned(next, self.settings.tone));
        self.window.request_redraw();
    }

    /// Applies a line transform to the selection, if it changes anything.
    ///
    /// These are commands rather than keystrokes, so they are not recorded into
    /// a macro: replaying a sort would sort an already-sorted block.
    /// Extends the selection to the next or previous match of what is selected.
    ///
    /// Notepad++'s "Select and Find Next": the first press selects the word under
    /// the caret, and each press after that grows the selection to the following
    /// occurrence. The selection is what the search uses, so the user never has to
    /// type the needle into the find bar.
    fn select_and_find(&mut self, forward: bool) {
        let editor = &self.tabs[self.active].editor;
        let needle = if editor.selection_len() > 0 {
            editor.selected_text()
        } else {
            editor
                .highlight_word()
                .map(|range| editor.doc.slice(range))
                .unwrap_or_default()
        };
        if needle.is_empty() {
            self.status
                .set_message(Some("Select something to search for".into()));
            return;
        }
        let from = if forward {
            self.tab().editor.selection_end()
        } else {
            self.tab().editor.selection_start()
        };
        let found = nn_core::next_match(&self.tab().editor, &needle, from, forward);
        match found {
            Some(range) => {
                // The selection grows rather than moves: the anchor stays where it
                // was, so the user ends up with everything between the first hit
                // and this one.
                let anchor = self.tab().editor.selection_start();
                let end = range.end.max(anchor);
                self.after_edit(|ed| ed.select_range(anchor..end));
            }
            None => self
                .status
                .set_message(Some(format!("No further match for {needle:?}"))),
        }
    }

    /// Steps through matches without opening or changing the find bar.
    ///
    /// "Volatile" in Notepad++ means the search does not persist: the highlight
    /// is dropped as soon as the caret moves. Here the matches are recomputed from
    /// the selection each time, which is the same promise with less state.
    fn volatile_find(&mut self, forward: bool) {
        let editor = &self.tabs[self.active].editor;
        let needle = if editor.selection_len() > 0 {
            editor.selected_text()
        } else {
            editor
                .highlight_word()
                .map(|range| editor.doc.slice(range))
                .unwrap_or_default()
        };
        if needle.is_empty() {
            self.status
                .set_message(Some("Select something to search for".into()));
            return;
        }
        let from = if forward {
            self.tab().editor.selection_end()
        } else {
            self.tab().editor.selection_start()
        };
        let found = nn_core::next_match(&self.tab().editor, &needle, from, forward);
        match found {
            Some(range) => {
                self.after_edit(|ed| ed.select_range(range));
                self.view.set_matches(Vec::new(), None);
            }
            None => self
                .status
                .set_message(Some(format!("No further match for {needle:?}"))),
        }
    }

    /// Brings the results panel to the front, opening it if it is closed.
    fn search_results_window(&mut self) {
        if !self.results.is_open() {
            self.status
                .set_message(Some("No search results yet".into()));
            return;
        }
        self.status.set_message(Some(format!(
            "{} result(s) in the panel",
            self.results.hits().len()
        )));
        self.window.request_redraw();
    }

    /// Steps through the hits in the results panel.
    fn step_result(&mut self, forward: bool) {
        let hits = self.results.hits().to_vec();
        if hits.is_empty() {
            self.status
                .set_message(Some("No search results yet".into()));
            return;
        }
        let current = self.result_cursor.unwrap_or(if forward {
            usize::MAX
        } else {
            0
        });
        let next = if forward {
            if current == usize::MAX {
                0
            } else {
                (current + 1) % hits.len()
            }
        } else if current == 0 {
            hits.len() - 1
        } else {
            current - 1
        };
        self.result_cursor = Some(next);
        let hit = &hits[next];
        let path = hit.path.clone();
        let line = hit.line;
        self.open_path(&path);
        self.tab_mut().editor.goto_position(line, 0);
        self.tab_mut().editor.ensure_caret_visible();
        self.status
            .set_message(Some(format!("Result {} of {}", next + 1, hits.len())));
    }

    /// Selects everything between the brace next to the caret and its partner.
    fn select_between_braces(&mut self) {
        let editor = &self.tabs[self.active].editor;
        let Some((open, close)) = editor.matching_brace() else {
            self.status
                .set_message(Some(nn_shared::host::no_brace().into()));
            return;
        };
        // Inside the braces, not including them: the command is about the text
        // between, and a selection that carried the delimiters would have to be
        // trimmed by hand before it could be used.
        let range = (open + 1).min(close)..close;
        self.after_edit(|ed| ed.select_range(range));
    }

    /// Marks every occurrence of the selection in the first style.
    ///
    /// Notepad++'s Mark dialog takes a regular expression and a style. This build
    /// has no regex engine, so the dialog is the selection itself and the style is
    /// the first one; the five-style submenus are how a user picks a different
    /// colour.
    fn mark_dialog(&mut self) {
        let editor = &self.tabs[self.active].editor;
        let needle = if editor.selection_len() > 0 {
            editor.selected_text()
        } else {
            editor
                .highlight_word()
                .map(|range| editor.doc.slice(range))
                .unwrap_or_default()
        };
        if needle.is_empty() {
            self.status
                .set_message(Some("Select what to mark first".into()));
            return;
        }
        let count = self.tab_mut().editor.style_all_occurrences(0, true, true);
        self.status
            .set_message(Some(format!("Marked {count} occurrence(s) in style 1")));
    }

    /// Paints every occurrence of the current token in `style`.
    ///
    /// Under the two matching rules the Highlighting page sets, which are the
    /// same two the smart highlight draws with: the page shows them twice, once
    /// under each highlighter, and they mean one thing.
    fn style_all(&mut self, style: usize) {
        let (match_case, whole_word) = nn_shared::smart::rules(&self.settings, self.find_rules());
        let count = self
            .tab_mut()
            .editor
            .style_all_occurrences(style, match_case, whole_word);
        self.status.set_message(Some(format!(
            "{} mark(s) in style {}",
            count,
            style + 1
        )));
    }

    /// Paints just the occurrence the caret is on.
    fn style_one(&mut self, style: usize) {
        let painted = self.tab_mut().editor.style_one_token(style);
        self.status.set_message(Some(if painted {
            format!("Marked in style {}", style + 1)
        } else {
            "Nothing under the caret to mark".to_string()
        }));
    }

    /// Drops the marks in `style`, or in every style.
    fn clear_style(&mut self, style: Option<usize>) {
        match style {
            Some(style) => self.tab_mut().editor.clear_style(style),
            None => self.tab_mut().editor.clear_all_styles(),
        }
        self.window.request_redraw();
    }

    /// Jumps to the next or previous mark.
    ///
    /// `None` means "whichever style has a mark in that direction", which is what
    /// Notepad++'s "Find Mark Style" does: it does not care which colour the mark
    /// is, only that there is one.
    fn jump_mark(&mut self, style: Option<usize>, forward: bool) {
        let jumped = match style {
            Some(style) => self.tab_mut().editor.jump_mark(style, forward),
            None => {
                // Try each style in turn, nearest first, so a document with marks
                // in two colours still walks them in document order.
                let mut best: Option<usize> = None;
                for candidate in 0..nn_core::editor::MARK_STYLES {
                    if self.tab().editor.marks(candidate).is_empty() {
                        continue;
                    }
                    let caret = self.tab().editor.caret();
                    let marks = self.tab().editor.marks(candidate);
                    let hit = if forward {
                        marks.iter().any(|m| m.start > caret)
                    } else {
                        marks.iter().any(|m| m.end < caret)
                    };
                    if hit {
                        best = Some(candidate);
                        break;
                    }
                }
                let style = best.unwrap_or_else(|| {
                    (0..nn_core::editor::MARK_STYLES)
                        .find(|&s| !self.tab().editor.marks(s).is_empty())
                        .unwrap_or(0)
                });
                self.tab_mut().editor.jump_mark(style, forward)
            }
        };
        if !jumped {
            self.status.set_message(Some("No marks to jump to".into()));
        }
    }

    /// Copies the marked text, one mark per line.
    fn copy_styled(&mut self, style: Option<usize>) {
        let text = match style {
            Some(style) => self.tab().editor.styled_text(style),
            None => {
                let mut parts: Vec<String> = Vec::new();
                for style in 0..nn_core::editor::MARK_STYLES {
                    let text = self.tab().editor.styled_text(style);
                    if !text.is_empty() {
                        parts.push(text);
                    }
                }
                parts.join("\n")
            }
        };
        if text.is_empty() {
            self.status.set_message(Some("No marks to copy".into()));
            return;
        }
        let lines = text.lines().count();
        self.copy_to_clipboard(text);
        self.status
            .set_message(Some(format!("Copied {lines} marked line(s)")));
    }

    /// Runs one of the bookmarked-line operations.
    fn bookmark_lines(&mut self, command: Lines) {
        let doc = &self.tabs[self.active].editor.doc;
        let marked = marks::marked(doc);
        if marked.is_empty() && command != Lines::Inverse {
            self.status.set_message(Some(marks::none().into()));
            return;
        }
        match command {
            Lines::Cut | Lines::Copy => {
                let text = marks::text_of(doc, &marked);
                if command == Lines::Cut {
                    self.copy_to_clipboard(text);
                    self.remove_lines(&marked);
                } else {
                    self.copy_to_clipboard(text);
                }
            }
            Lines::Paste => {
                let pasted = self
                    .clipboard
                    .as_mut()
                    .and_then(|c| c.get_text().ok())
                    .unwrap_or_default();
                if pasted.is_empty() {
                    return;
                }
                let edits = marks::paste_edits(doc, &marked, &pasted);
                self.after_edit(|ed| ed.replace_ranges(&edits));
            }
            Lines::Remove => self.remove_lines(&marked),
            Lines::RemoveUnmarked => {
                let drop = marks::others(doc, &marked);
                self.remove_lines(&drop);
            }
            Lines::Inverse => {
                for line in 0..doc.len_lines() {
                    self.tabs[self.active].editor.doc.toggle_bookmark(line);
                }
            }
        }
        self.window.request_redraw();
    }

    /// Steps through the change history, reverting to the row reached.
    ///
    /// The rows are the undo stack, so "go to the next change" is "undo one more
    /// step" and "go to the previous change" is "redo one". Walking the panel
    /// rather than the stack keeps the two in step: the row the user is looking at
    /// is the state they get.
    fn step_change(&mut self, forward: bool) {
        let moved = if forward {
            self.tab_mut().editor.undo()
        } else {
            self.tab_mut().editor.redo()
        };
        if !moved {
            self.status.set_message(Some(
                if forward {
                    "Already at the oldest change"
                } else {
                    "Already at the newest change"
                }
                .to_string(),
            ));
            return;
        }
        let tab = &mut self.tabs[self.active];
        let line = tab.editor.caret_line();
        tab.highlighter.highlight_from(&mut tab.editor.doc, line);
        tab.folder.apply_from(&mut tab.editor.doc, line);
        tab.editor.ensure_caret_visible();
        self.refresh_history();
        self.update_title();
        self.window.request_redraw();
    }

    /// Deletes the given lines, bottom up so the offsets stay valid.
    fn remove_lines(&mut self, lines: &[usize]) {
        let doc = &self.tabs[self.active].editor.doc;
        let edits = marks::removal_edits(doc, lines);
        self.after_edit(|ed| ed.replace_ranges(&edits));
    }

    /// Finds the next character at or after a code point.
    fn find_char_in_range(&mut self, code: u32) {
        let Some(target) = char::from_u32(code) else {
            self.status
                .set_message(Some(format!("{code} is not a character")));
            return;
        };
        let editor = &self.tabs[self.active].editor;
        let text = editor.doc.text();
        let from = editor.selection_end();
        let found = text
            .chars()
            .enumerate()
            .skip(from)
            .find(|(_, c)| *c == target)
            .map(|(index, _)| index);
        match found {
            Some(index) => {
                self.after_edit(|ed| ed.select_range(index..index + 1));
                self.status
                    .set_message(Some(format!("Found {target:?} at {index}")));
            }
            None => self
                .status
                .set_message(Some(format!("No {target:?} after the caret"))),
        }
    }

    /// Hashes the active document and puts the digest on the clipboard.
    ///
    /// The clipboard rather than a dialog: a digest is only ever wanted pasted
    /// somewhere else, so a modal box would be one more click between the user and
    /// the thing they asked for. The status bar carries the confirmation, and the
    /// digest is short enough to read there.
    /// Opens the Generate dialog on `hash`, with the document's digest in it.
    fn open_hash_dialog(&mut self, hash: nn_core::hash::Hash) {
        self.hash_dialog.open(hash);
        self.refresh_hash_dialog();
        self.window.request_redraw();
    }

    /// Recomputes the digest of what the dialog holds and hands it back.
    ///
    /// The empty field is the document, which is why the two are one function:
    /// the rule is the dialog's, and a second copy of it here would drift.
    fn refresh_hash_dialog(&mut self) {
        let hash = self.hash_dialog.hash();
        let digest = if self.hash_dialog.text().is_empty() {
            let text = self.tab().editor.doc.text();
            hash.digest(text.as_bytes())
        } else {
            hash.digest(self.hash_dialog.text().as_bytes())
        };
        self.hash_dialog.set_digest(digest);
    }

    /// Copies the digest the dialog is showing, which is its Copy button.
    fn copy_hash_digest(&mut self) {
        let digest = self.hash_dialog.digest().to_string();
        if digest.is_empty() {
            return;
        }
        self.copy_to_clipboard(digest.clone());
        self.hash_dialog.mark_copied();
        self.status.set_message(Some(format!(
            "{}: {digest}",
            self.hash_dialog.hash().name()
        )));
        self.window.request_redraw();
    }

    /// Handles a key while the Generate dialog is open.
    ///
    /// Every key is consumed, as in every other modal here. The digest is
    /// recomputed after each edit rather than on Enter, because the point of the
    /// manual's two fields is that the second one answers while the first is
    /// typed.
    fn handle_hash_dialog_key(&mut self, event: &winit::event::KeyEvent, ctrl: bool) {
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.hash_dialog.close();
                self.window.request_redraw();
                return;
            }
            Key::Named(NamedKey::Enter) => {
                self.copy_hash_digest();
                return;
            }
            Key::Named(NamedKey::Backspace) => self.hash_dialog.backspace(),
            Key::Named(NamedKey::Delete) => self.hash_dialog.delete(),
            Key::Named(NamedKey::ArrowLeft) => self.hash_dialog.left(),
            Key::Named(NamedKey::ArrowRight) => self.hash_dialog.right(),
            Key::Named(NamedKey::Home) => self.hash_dialog.home(),
            Key::Named(NamedKey::End) => self.hash_dialog.end(),
            Key::Character(c) if ctrl => match c.to_lowercase().as_str() {
                "v" => {
                    let pasted = self
                        .clipboard
                        .as_mut()
                        .and_then(|board| board.get_text().ok())
                        .unwrap_or_default();
                    for ch in pasted.chars().filter(|ch| !ch.is_control()) {
                        self.hash_dialog.insert_char(ch);
                    }
                }
                // Select everything, so a pasted text makes room for a typed one.
                "a" => self.hash_dialog.select_all(),
                _ => return,
            },
            _ => {
                let Some(text) = &event.text else {
                    return;
                };
                for ch in text.chars().filter(|ch| !ch.is_control()) {
                    self.hash_dialog.insert_char(ch);
                }
            }
        }
        self.refresh_hash_dialog();
        self.window.request_redraw();
    }

    /// Hashes the selection, or the whole document when nothing is selected.
    fn hash_selection(&mut self, hash: nn_core::hash::Hash) {
        let editor = &self.tabs[self.active].editor;
        let text = if editor.selection_len() > 0 {
            editor.selected_text()
        } else {
            editor.doc.text()
        };
        let digest = hash.digest(text.as_bytes());
        self.copy_to_clipboard(digest.clone());
        self.status
            .set_message(Some(format!("{}: {digest}", hash.name())));
    }

    /// Hashes a file on disk, read in one go.
    ///
    /// A digest is over the bytes, so the file is read as bytes rather than as
    /// text: a line-ending conversion on the way in would change the answer.
    fn hash_file(&mut self, hash: nn_core::hash::Hash, path: &Path) {
        match std::fs::read(path) {
            Ok(bytes) => {
                let digest = hash.digest(&bytes);
                self.copy_to_clipboard(digest.clone());
                self.status.set_message(Some(format!(
                    "{} of {}: {digest}",
                    hash.name(),
                    path.display()
                )));
            }
            Err(err) => self
                .status
                .set_message(Some(format!("Could not read {}: {err}", path.display()))),
        }
    }

    /// Opens the directory plugins are loaded from.
    fn open_plugins_folder(&mut self) {
        let Some(dir) = nn_app::paths::config_file("plugins") else {
            self.status
                .set_message(Some("No configuration directory".into()));
            return;
        };
        // The directory may not exist yet on a fresh install, and a file manager
        // pointed at a missing path opens nothing at all.
        if let Err(err) = std::fs::create_dir_all(&dir) {
            self.status
                .set_message(Some(format!("Could not create {}: {err}", dir.display())));
            return;
        }
        if let Err(err) = nn_app::desktop::open_path(&dir) {
            self.status
                .set_message(Some(format!("Could not open a file manager: {err}")));
        }
    }

    /// Reads the plugins directory again, without a restart.
    ///
    /// The directory is the list of what is installed, so this is also the way
    /// to pick up a `.wasm` that was copied in by hand. What it does *not* do is
    /// switch anything new on: the plugins that were running stay running and a
    /// file that has just arrived arrives switched off, which is the rule a
    /// first start follows too.
    fn reload_plugins(&mut self) {
        // `-noPlugin` is about the whole run, not about the start of it: a row
        // that read the folder now would enable every plugin the settings name,
        // which is the switch being undone by one click.
        if self.no_plugins {
            self.status
                .set_message(Some("Plugins are off for this run (-noPlugin)".to_string()));
            self.window.request_redraw();
            return;
        }
        let running = self.plugins.names();
        self.plugins = load_plugins();
        let started = self.plugins.enable_saved(&running);
        self.remember_plugins();
        self.sync_plugin_menu();
        if self.plugin_list.is_open() {
            self.plugin_list.set_rows(self.plugin_rows());
        }
        let failures = self.plugins.failures().len();
        let available = self.plugins.available();
        self.remember_plugin_languages();
        self.sync_plugin_panels();
        self.status.set_message(Some(if failures == 0 {
            format!("{started} of {available} plugin(s) enabled")
        } else {
            format!("{started} of {available} plugin(s) enabled, {failures} failed")
        }));
        self.window.request_redraw();
    }

    /// Takes the panels the host says are open as the dock's own.
    ///
    /// A plugin's panel is the plugin's to open and close -- the four host
    /// functions a panel has are add, title, text and close -- so this is asked
    /// at the three moments the answer can change: after a command, which is
    /// when a plugin opens one; after the manager flips a switch, which is when
    /// a plugin that had one goes; and once at startup.
    ///
    /// The dock is redrawn from the new answer rather than from a cached one, so
    /// a panel that has just appeared takes its band before the next frame
    /// reads a rectangle that is not there.
    fn sync_plugin_panels(&mut self) {
        self.plugin_panels.set(&self.plugins.panels());
        self.update_dock();
        self.window.request_redraw();
    }

    /// Opens the plugin manager on what is installed right now.
    fn open_plugin_manager(&mut self) {
        self.plugin_list.open(self.plugin_rows());
        self.window.request_redraw();
    }

    /// The manager's rows, one per installed plugin, in folder order.
    fn plugin_rows(&self) -> Vec<PluginRow> {
        self.plugins
            .inventory()
            .into_iter()
            .map(|entry| PluginRow {
                name: entry.name,
                file: entry.file,
                enabled: entry.enabled,
            })
            .collect()
    }

    /// Switches one plugin on or off and writes the decision down.
    ///
    /// The settings are rewritten from the list of what is actually running,
    /// not edited in place: a plugin whose file was deleted while the editor
    /// was open leaves a name in the file that matches nothing, and this is the
    /// one moment where the truth is in memory.
    fn set_plugin_enabled(&mut self, index: usize, enabled: bool) {
        if enabled {
            match self.plugins.enable(index) {
                Ok(name) => self.status.set_message(Some(format!("Loaded {name}"))),
                Err(error) => self
                    .status
                    .set_message(Some(format!("Cannot load the plugin: {error}"))),
            }
        } else if let Some(name) = self.plugins.disable(index) {
            self.status.set_message(Some(format!("Unloaded {name}")));
        }
        self.remember_plugins();
        self.sync_plugin_menu();
        self.plugin_list.set_rows(self.plugin_rows());
        // A plugin that was switched off takes its panels with it, and one
        // switched on may have opened one before this frame. Its language goes
        // with it too, which is what the row and the registry both read.
        self.remember_plugin_languages();
        self.sync_plugin_panels();
        self.window.request_redraw();
    }

    /// Runs one command of one plugin over the active document.
    ///
    /// The crossing is where the units change: the editor counts characters and
    /// a plugin counts bytes, so the text, the caret and the selection are
    /// converted here, once per command, rather than in every plugin that opens
    /// a document.
    ///
    /// A command that writes comes back as a whole document, and the editor
    /// replaces the buffer with it, which lands in the undo stack as one edit. A
    /// command that fails leaves the document as it was and says why in the
    /// status bar: a plugin is other people's code, and the answer to its
    /// trouble is not a half-applied edit.
    fn run_plugin(&mut self, plugin: usize, command: usize) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let text = tab.editor.doc.text();
        // What a plugin may read besides the document in front: every tab the
        // strip holds, in strip order. Taken once per command rather than kept
        // in step, because the list is a copy of every open document and a
        // frame is not the moment to take one.
        let documents =
            nn_shared::pluginworld::documents(self.tabs.iter().map(|tab| &tab.editor.doc));
        self.plugins.set_documents(documents);
        let context = Context {
            text: &text,
            caret: tab.editor.doc.char_to_byte(tab.editor.caret()),
            selection: (
                tab.editor.doc.char_to_byte(tab.editor.selection_start()),
                tab.editor.doc.char_to_byte(tab.editor.selection_end()),
            ),
            read_only: tab.editor.doc.is_read_only(),
        };
        let outcome = match self.plugins.run(plugin, command, &context) {
            Ok(outcome) => outcome,
            Err(error) => {
                self.status
                    .set_message(Some(format!("Plugin failed: {error}")));
                self.window.request_redraw();
                return;
            }
        };
        for line in &outcome.log {
            println!("[plugin] {line}");
        }
        // The bar's plugin field: a log line is a record that scrolls past, and
        // this is a state the reader can look at while they work. An empty call
        // gives the slot back, which is `Some("")` and not `None`.
        if let Some(status) = &outcome.status {
            self.status.set_plugin(Some(status.clone()));
            self.window.request_redraw();
        }
        if let Some(new) = outcome.text {
            if new != text {
                self.after_edit(|ed| {
                    let len = ed.doc.len_chars();
                    ed.replace_ranges(&[(0..len, new.clone())]);
                });
            }
        }
        // A selection *is* a caret with an anchor, so a command that sets one
        // has said where the user now is and a separate caret would contradict
        // it. `set_caret` alone still works for a command that only moves.
        if let Some((start, end)) = outcome.selection {
            let (start, end) = {
                let doc = &self.tab().editor.doc;
                (doc.byte_to_char(start), doc.byte_to_char(end))
            };
            self.tab_mut().editor.select_range(start..end);
            self.tab_mut().editor.ensure_caret_visible();
        } else if let Some(caret) = outcome.caret {
            let caret = self.tab().editor.doc.byte_to_char(caret);
            self.tab_mut().editor.set_caret(caret);
            self.tab_mut().editor.ensure_caret_visible();
        }
        // What the plugin marked, as the whole of what it has marked: the host
        // has already applied its own clears and its cap, so this replaces the
        // list rather than adding to it -- and an empty list is a plugin that
        // took its marks back, which is why it is not skipped.
        self.tab_mut()
            .plugin_marks
            .set(&outcome.markers, &outcome.indicators);
        // A command is where a plugin opens the panels it wants drawn, so the
        // dock is told what is open before the frame that shows it. The menu is
        // rebuilt here too: the same command may have ticked one of its own rows.
        self.sync_plugin_panels();
        self.sync_plugin_menu();
        // And the editor's own commands it asked for, after the document stopped
        // moving: the host queued the names rather than running them, and running
        // one here is the dispatch a menu row or a chord goes through.
        for name in &outcome.menu {
            match Action::from_menu(name) {
                Some(action) => self.run(action),
                None => eprintln!("npp: the plugin asked for `{name}`, which is not a command"),
            }
        }
        self.window.request_redraw();
    }

    /// Writes the names of the running plugins into the settings and to disk.
    fn remember_plugins(&mut self) {
        self.settings.enabled_plugins = self.plugins.names();
        self.settings.save();
    }

    /// Handles a key while the plugin manager is open.
    ///
    /// Every key is consumed: a modal that let typing through to the document
    /// would be a modal you cannot trust.
    fn handle_plugin_list_key(&mut self, event: &winit::event::KeyEvent) {
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => self.plugin_list.move_selection(1),
            Key::Named(NamedKey::ArrowUp) => self.plugin_list.move_selection(-1),
            Key::Named(NamedKey::PageDown) => self.plugin_list.page(1),
            Key::Named(NamedKey::PageUp) => self.plugin_list.page(-1),
            Key::Named(NamedKey::Home) => self.plugin_list.home(),
            Key::Named(NamedKey::End) => self.plugin_list.end(),
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                if let Some((index, enabled)) = self.plugin_list.toggle() {
                    self.set_plugin_enabled(index, enabled);
                }
            }
            Key::Named(NamedKey::Escape) => self.plugin_list.close(),
            _ => {}
        }
        self.window.request_redraw();
    }

    /// Handles a key while the toolbar customizer is open.
    ///
    /// Every key is consumed, as in the plugin manager: a modal that let typing
    /// through to the document would be a modal you cannot trust. Space and
    /// Enter flip the lit row and the bar follows at once -- a bar that waited
    /// for the dialog to close would be a preview of nothing.
    fn handle_toolbar_list_key(&mut self, event: &winit::event::KeyEvent) {
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => self.toolbar_list.move_selection(1),
            Key::Named(NamedKey::ArrowUp) => self.toolbar_list.move_selection(-1),
            Key::Named(NamedKey::PageDown) => self.toolbar_list.page(1),
            Key::Named(NamedKey::PageUp) => self.toolbar_list.page(-1),
            Key::Named(NamedKey::Home) => self.toolbar_list.home(),
            Key::Named(NamedKey::End) => self.toolbar_list.end(),
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                self.toolbar_list.toggle();
                self.apply_toolbar_hidden();
            }
            Key::Named(NamedKey::Escape) => self.toolbar_list.close(),
            _ => {}
        }
        self.window.request_redraw();
    }

    /// Writes the customizer's set into the settings and the bar, and saves.
    ///
    /// Through the preferences copy, not around it: the panel is the one place
    /// the window reads its settings from, and a value written straight to the
    /// file would come back as whatever the panel last had the next time a row
    /// was stepped.
    fn apply_toolbar_hidden(&mut self) {
        let inert = self.toolbar_list.hidden();
        let mut settings = self.prefs.settings().clone();
        if settings.toolbar_hidden == inert {
            return;
        }
        settings.toolbar_hidden = inert;
        self.prefs.set_settings(settings);
        self.apply_settings();
    }

    /// Stops the recorder, if it is running.
    fn stop_recording(&mut self) {
        if !self.recorder.is_recording() {
            self.status
                .set_message(Some("Not recording".into()));
            return;
        }
        self.recorder.stop();
        self.status.set_recording(None);
        self.status.set_message(Some(format!(
            "Macro recorded, {} steps",
            self.recorder.len()
        )));
    }

    /// Saves the recorded macro as a Run menu entry.
    ///
    /// Notepad++ writes a macro file per macro; this build keeps macros in the
    /// settings beside the Run commands, because a macro here *is* a recorded
    /// keystroke list and the Run list is already the place a saved sequence
    /// lives. The label is the step count, which is the only thing about a
    /// recording that can be named without asking the user to invent a name.
    fn save_macro(&mut self) {
        if self.recorder.is_empty() {
            self.status
                .set_message(Some("Nothing recorded to save".into()));
            return;
        }
        // The steps, not a name: a row that plays nothing is worse than no row,
        // and the row's own label already says which macro it is.
        self.settings.macros.add(self.recorder.steps().to_vec());
        self.settings.save();
        self.sync_macros();
        let count = self.settings.macros.len();
        self.status.set_message(Some(format!(
            "Macro {count} saved to the Macro menu"
        )));
    }

    /// Plays the `index`th saved macro.
    ///
    /// A row can outlive its macro -- the settings file is the user's, and a
    /// hand-edited one can remove a line -- so an index that names nothing says so
    /// rather than doing nothing.
    fn play_saved_macro(&mut self, index: usize) {
        let Some(steps) = self.settings.macros.get(index).map(<[Step]>::to_vec) else {
            self.status
                .set_message(Some("That macro is no longer saved".into()));
            return;
        };
        let saved = Macro::from_steps(steps);
        let played = self.run_macro(&saved);
        self.status.set_message(Some(format!(
            "Macro {} played, {played} steps",
            index + 1
        )));
    }

    /// Plays the macro `which` names, `repeat` times or until it stops.
    ///
    /// "Until it stops" is one iteration that changes neither the document's
    /// length nor the caret -- a macro that moves down a line stops at the last
    /// line, which is the reference's own example -- and `nn_core`'s cap is what
    /// ends a macro that never settles, since a loop with no end is a frozen
    /// window.
    fn run_macro_multiple(&mut self, which: Which, typed: &str) {
        let Some(repeat) = Repeat::parse(typed) else {
            self.status.set_message(Some(
                "Play macro times: a number or `all`".into(),
            ));
            return;
        };
        let macro_ = match which {
            Which::Recording => {
                if self.recorder.is_empty() {
                    self.status
                        .set_message(Some("Nothing recorded to play".into()));
                    return;
                }
                self.recorder.clone()
            }
            Which::Saved(index) => match self.settings.macros.get(index) {
                Some(steps) => Macro::from_steps(steps.to_vec()),
                None => {
                    self.status
                        .set_message(Some("That macro is no longer saved".into()));
                    return;
                }
            },
        };
        let limit = repeat.limit();
        let mut played = 0;
        for _ in 0..limit {
            let before = {
                let tab = &self.tabs[self.active];
                (tab.editor.doc.len_chars(), tab.editor.caret())
            };
            self.run_macro(&macro_);
            played += 1;
            if repeat == Repeat::UntilItStops {
                let tab = &self.tabs[self.active];
                if (tab.editor.doc.len_chars(), tab.editor.caret()) == before {
                    break;
                }
            }
        }
        let name = match which {
            Which::Recording => "Macro".to_string(),
            Which::Saved(index) => format!("Macro {}", index + 1),
        };
        let message = match repeat {
            Repeat::Times(_) => format!("{name} played {played} time(s)"),
            Repeat::UntilItStops if played >= limit => {
                format!("{name} played {played} time(s), until the cap")
            }
            Repeat::UntilItStops => format!("{name} played {played} time(s), until it stopped"),
        };
        self.status.set_message(Some(message));
    }

    /// Records the macro the first prompt named and asks the second question.
    fn choose_macro(&mut self, typed: &str) {
        let Some(which) = Which::parse(typed, self.settings.macros.len()) else {
            self.status.set_message(Some(
                "Play which macro: 0 for the recording, or a saved number".into(),
            ));
            return;
        };
        // Nothing to play is said now rather than after the second question: an
        // answer that would play nothing is worth refusing before another is
        // typed.
        if which == Which::Recording && self.recorder.is_empty() {
            self.status
                .set_message(Some("Nothing recorded to play".into()));
            return;
        }
        self.pending_macro = Some(which);
        self.prompt.open(PromptKind::MacroRepeat, "2");
    }

    /// Shows the open documents as a popup, newest tab last.
    /// Puts the document at `index` in front, if there is one.
    ///
    /// The list of documents is built when the command runs and chosen from
    /// afterwards, so a tab can be closed in between: an index that is no longer
    /// there is not an error, it is a row of a list that has moved on.
    fn focus_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
            self.sync_tabs();
            self.refresh_brace();
        }
    }

    /// Writes the Document List's columns and order down.
    ///
    /// Called on the press that changed one of them rather than when the panel
    /// closes: the panel has no closing press -- it is a toggle -- and a reader
    /// who sorted a list has already said what they meant.
    fn save_docs_view(&mut self) {
        if let Some((columns, sort)) = self.docs.take_edit() {
            self.settings.doc_list_columns = columns;
            self.settings.doc_list_sort = sort;
            self.settings.save();
            self.window.request_redraw();
        }
    }

    /// The strip as the Document List panel reads it: one row per document of
    /// the focused pane, in the strip's own order.
    fn document_rows(&self) -> Vec<nn_shared::doclist::Row> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let doc = &tab.editor.doc;
                nn_shared::doclist::Row {
                    title: tab.title(),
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

    fn windows_list(&mut self) {
        // The documents as they were last in front, the terminal's order and
        // its rule: the first row is the document the reader is in, the second
        // the one they came from. A row carries the tab it stands for, because
        // that order is not the strip's.
        let stamps: Vec<u64> = self.tabs.iter().map(|tab| tab.stamp).collect();
        let order = self.mru.order(&stamps);
        let entries: Vec<Entry> = order
            .into_iter()
            .map(|index| {
                let tab = &self.tabs[index];
                let mut label = tab.title();
                if index == self.active {
                    label.push_str("  (active)");
                }
                Entry::labelled(label, Action::FocusTab(index), true)
            })
            .collect();
        let (x, y) = self.view.caret_point(&mut self.tabs[self.active].editor);
        self.context.show(x, y, entries);
    }

    /// Reorders the tab strip by one of the Window menu's ten keys.
    ///
    /// The active document is tracked by identity rather than by index, because
    /// sorting moves it: keeping the index would silently switch the user to a
    /// different file.
    fn sort_windows(&mut self, sort: WindowSort) {
        let active = self.active;
        // The order is `nn_shared::windoworder`'s, so the strip a reader sorts in
        // the terminal is the strip this window would build from the same ten
        // rows. The borrow of `self.tabs` ends with the block, which is what lets
        // the tabs be taken out below.
        let order = {
            let windows: Vec<nn_shared::windoworder::Window<'_>> = self
                .tabs
                .iter()
                .map(|tab| {
                    let path = tab.editor.doc.path();
                    nn_shared::windoworder::Window {
                        title: tab.title(),
                        path,
                        chars: tab.editor.doc.len_chars(),
                        modified: path.and_then(nn_shared::windoworder::modified_seconds),
                    }
                })
                .collect();
            nn_shared::windoworder::order(sort, &windows)
        };
        // Taken out and put back rather than cloned: a `Tab` owns an editor, a
        // highlighter and a fold tree, and copying all three to reorder a strip
        // would be a lot of work for a list of indices.
        let mut slots: Vec<Option<Tab>> = self.tabs.drain(..).map(Some).collect();
        self.tabs = order
            .iter()
            .filter_map(|&index| slots[index].take())
            .collect();
        self.active = order.iter().position(|&index| index == active).unwrap_or(0);
        self.sync_tabs();
        self.window.request_redraw();
    }

    /// Checks a `shortcuts.xml` and reports what it holds.
    ///
    /// The same reader the import uses, so a file that validates here is a file
    /// the import will accept. Reporting the skipped count is the point: a
    /// shortcut naming a command this build does not have is the one thing that
    /// silently disappears on import.
    fn validate_shortcuts(&mut self, path: &Path) {
        // The count and the sentences are `nn-shared`'s, so the terminal's row
        // answers with the same words: both shells check a file the import will
        // accept, and a second wording would be a second opinion about it.
        let message = match nppshortcuts::check(path) {
            Ok(check) => check.summary(path),
            Err(said) => said,
        };
        self.status.set_message(Some(message));
    }

    /// Takes the colours from a Notepad++ `stylers.xml`.
    ///
    /// The path is remembered rather than the colours, so editing the file and
    /// restarting picks the edit up. A file that cannot be read, or that has no
    /// `GlobalStyles` element, leaves the current theme alone and says so: a
    /// half-parsed theme would be worse than none, because the user would have
    /// no way to tell which colours came from where.
    fn import_theme(&mut self, path: &Path) {
        // The reading, both refusals and the sentence are `nn-shared`'s, so the
        // terminal's row answers with the same words: one file format, one
        // opinion about what is wrong with it.
        let theme = match nn_shared::theme::read_stylers(path) {
            Ok(theme) => theme,
            Err(said) => {
                self.status.set_message(Some(said));
                return;
            }
        };
        self.settings.theme_path = Some(path.display().to_string());
        self.settings.save();
        // The same file is the per-language set as well as the chrome's theme:
        // Notepad++ keeps one `stylers.xml` for both, so importing it installs
        // the tables the Style Configurator edits and not only the flattened
        // nine colours the window is drawn with.
        match nn_shared::styles::install(path, &self.settings.style_set) {
            Ok(set) => self.stylers = set,
            Err(said) => self.status.set_message(Some(said)),
        }
        self.apply_theme(nn_shared::tone::toned(theme, self.settings.tone));
        self.status
            .set_message(Some(nn_shared::theme::imported(path)));
    }

    /// Copies a plugin file into the plugins directory and loads it.
    ///
    /// A copy rather than a reference: the plugins directory is the one place
    /// the editor looks, and a plugin that lived somewhere else would vanish the
    /// next time the user tidied their downloads.
    fn import_plugin(&mut self, path: &Path) {
        let Some(dir) = nn_app::paths::config_file("plugins") else {
            return;
        };
        // The copy is `nn_core::plugin`'s, because the terminal imports the same
        // way and three refusals worded twice would drift.
        let name = match nn_core::plugin::install(path, &dir) {
            Ok(target) => target
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Err(said) => {
                self.status.set_message(Some(said));
                return;
            }
        };
        // Through the reload rather than around it: a plugin that was running
        // before the copy keeps running, which is what this row used to lose.
        self.reload_plugins();
        let commands: usize = self
            .plugins
            .inventory()
            .iter()
            .map(|entry| entry.commands.len())
            .sum();
        self.status
            .set_message(Some(nn_shared::host::imported_plugin(&name, commands)));
    }

    /// Puts a theme into every view and re-syncs the palettes.
    ///
    /// Both panes, because a theme is a property of the window rather than of a
    /// document: leaving the right pane on the old colours would look like a bug
    /// in the split rather than a half-applied theme.
    /// Puts a palette on screen, fading to it when motion is on.
    ///
    /// The fade is the whole window, not a layer over it: every colour the
    /// reader can see moves from the old value to the new one, which is what
    /// makes a swap read as a change of light rather than as a flash.
    fn apply_theme(&mut self, theme: nn_app::theme::Theme) {
        let animate = self.settings.animations && self.settings.theme_fade;
        if !animate || !self.painted || self.view.theme() == theme {
            self.set_theme_now(theme);
            return;
        }
        let from = self.view.theme();
        let now = std::time::Instant::now();
        // A palette is bigger than a dropdown and smaller than a page: it gets
        // its own cap so a slow scroll preset does not make a theme pick molasses.
        self.theme_fade = Some(nn_shared::glide::Fade::new_timed(
            from,
            theme,
            self.settings.motion,
            self.settings
                .motion
                .duration()
                .min(std::time::Duration::from_millis(240)),
            now,
        ));
        self.window.request_redraw();
        self.repaint_in(GLIDE_STEP);
    }

    /// Tells the compositor how much of the desktop shows through.
    ///
    /// Silent on a display server that cannot do it: the row still holds its
    /// value, and a Wayland session simply keeps an opaque window rather than
    /// being told about a property it has never heard of.
    fn sync_window_opacity(&mut self) {
        let percent = if self.settings.visual_effects {
            self.settings.window_opacity
        } else {
            100
        };
        if self.opacity_applied == Some(percent) {
            return;
        }
        self.opacity_applied = Some(percent);
        if let Err(_why) = nn_app::opacity::apply(&self.window, percent) {
            // A session without the property is not an error worth a sentence
            // on every frame; the first failure is remembered by the field
            // above, so this runs once.
        }
    }

    /// Swaps the palette in one frame, and ends any fade in flight.
    fn set_theme_now(&mut self, theme: nn_app::theme::Theme) {
        self.theme_fade = None;
        self.paint_theme(theme);
        self.window.request_redraw();
    }

    /// Puts a palette on both views, leaving the fade alone.
    ///
    /// The step of a cross-fade calls this and not `set_theme_now`: clearing
    /// the fade on every step would end it after the first one, and the window
    /// would sit on the palette it started from.
    fn paint_theme(&mut self, theme: nn_app::theme::Theme) {
        self.view.set_theme(theme);
        if let Some(pane) = &mut self.other {
            pane.view.set_theme(theme);
        }
        self.sync_palette();
    }

    /// Opens a URL in the user's browser, reporting a failure in the status bar.
    fn open_page(&mut self, url: &str) {
        if let Err(err) = nn_app::desktop::open_url(url) {
            self.status
                .set_message(Some(nn_shared::host::cannot_open_browser(&err)));
        }
    }

    /// Prints the command line the process was started with.
    fn command_line_args(&mut self) {
        // Lossily: this report is text for a bug report, and a name that is not
        // text has no other way to be written down.
        let args: Vec<String> = std::env::args_os()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        println!("npp: {} argument(s)", args.len());
        for (index, arg) in args.iter().enumerate() {
            println!("  [{index}] {arg}");
        }
        self.status
            .set_message(Some(format!("{} command line argument(s)", args.len())));
    }

    /// Prints the build and environment details a bug report needs.
    fn debug_info(&mut self) {
        println!("Neko++ debug info");
        println!("  version: {}", nn_app::version::label());
        println!("  target: {}", std::env::consts::ARCH);
        println!("  os: {}", std::env::consts::OS);
        println!("  config: {:?}", nn_app::paths::config_dir());
        println!("  documents: {}", self.tabs.len());
        println!("  plugins: {}", self.plugins.len());
        println!("  languages: {}", self.langs.len());
        println!(
            "  theme: {} ({})",
            self.settings.theme.key(),
            if themes::is_light_of(self.settings.theme, self.system_light) {
                "light"
            } else {
                "dark"
            }
        );
        self.status.set_message(Some("Debug info written to the log".into()));
    }

    /// "Begin/End Select": the first press drops a marker, the second selects.
    ///
    /// The marker is a caret position rather than a selection, so the user can
    /// move around freely between the two presses and still get the range they
    /// meant. A third press starts over, which is how the command stays usable
    /// without a separate "cancel".
    fn begin_end_select(&mut self) {
        let caret = self.tab().editor.caret();
        match self.select_anchor.take() {
            None => {
                self.select_anchor = Some(caret);
                self.status
                    .set_message(Some(nn_shared::host::select_from_here().into()));
            }
            Some(anchor) => {
                let range = anchor.min(caret)..anchor.max(caret);
                self.after_edit(|ed| ed.select_range(range));
            }
        }
    }

    /// "Begin/End Select in Column Mode": the same, but as a rectangle.
    ///
    /// A rectangle needs a line and a column at each end, so the marker is a
    /// `(line, column)` pair rather than a character offset. The column is the
    /// caret's column on its line, which is what the user sees.
    fn begin_end_select_column(&mut self) {
        let editor = &self.tabs[self.active].editor;
        let line = editor.caret_line();
        let column = editor.caret() - editor.doc.line_to_char(line);
        match self.block_anchor.take() {
            None => {
                self.block_anchor = Some((line, column));
                self.status
                    .set_message(Some("Column select from here: move, then run it again".into()));
            }
            Some((from_line, from_col)) => {
                self.block_anchor = Some((from_line, from_col));
                self.status.set_message(Some(format!(
                    "Column block {}:{} to {}:{}",
                    from_line + 1,
                    from_col + 1,
                    line + 1,
                    column + 1
                )));
            }
        }
    }

    /// Inserts a date and time stamp at the caret.
    ///
    /// The two fixed shapes are Notepad++'s own: the short one is the clock, the
    /// long one puts the date after it. The customized one asks for a pattern and
    /// remembers it, because a user who wants a shape wants it every time.
    fn insert_datetime(&mut self, pattern: &str) {
        let stamp = nn_core::datetime::format_local(nn_core::now_secs(), pattern);
        self.after_edit(|ed| ed.insert(&stamp));
    }

    /// Copies the active file's name, or its directory, to the clipboard.
    fn copy_path_part(&mut self, whole_path: bool) {
        let Some(path) = self.tab().editor.doc.path().map(Path::to_path_buf) else {
            self.status
                .set_message(Some(nn_shared::host::no_file().into()));
            return;
        };
        let text = nn_shared::paths::one(&path, whole_path);
        self.status
            .set_message(Some(nn_shared::host::copied_text(&text)));
        self.copy_to_clipboard(text);
    }

    /// Copies every open document's name, or full path, one per line.
    ///
    /// Unsaved buffers are skipped rather than shown as "new 1": the command is
    /// about files, and a name that is not a file would be a lie in a list the
    /// user is about to paste somewhere.
    fn copy_all_paths(&mut self, whole_path: bool) {
        let paths: Vec<&Path> = self
            .tabs
            .iter()
            .filter_map(|tab| tab.editor.doc.path())
            .collect();
        let lines = nn_shared::paths::all(paths, whole_path);
        if lines.is_empty() {
            self.status
                .set_message(Some(nn_shared::host::no_saved_files().into()));
            return;
        }
        let said = nn_shared::host::copied_files(lines.len());
        self.copy_to_clipboard(lines.join("\n"));
        self.status.set_message(Some(said));
    }

    /// Inserts an empty line above or below the caret's line.
    fn insert_blank_line(&mut self, above: bool) {
        let editor = &self.tabs[self.active].editor;
        let line = editor.caret_line();
        let at = if above {
            editor.doc.line_to_char(line)
        } else {
            editor.doc.line_to_char(line) + editor.doc.line_len(line)
        };
        self.after_edit(|ed| {
            ed.select_range(at..at);
            ed.insert("\n");
        });
    }

    /// Opens the selection as a path: a file in a tab, a directory as workspace.
    fn open_selected(&mut self, folder: bool) {
        let text = self.tab().editor.selected_text();
        let text = text.trim();
        if text.is_empty() {
            self.status
                .set_message(Some("Select a path first".into()));
            return;
        }
        let path = PathBuf::from(text);
        if folder {
            if path.is_dir() {
                self.adopt_workspace(&path);
            } else {
                self.status
                    .set_message(Some(format!("Not a folder: {}", path.display())));
            }
            return;
        }
        if path.is_file() {
            self.open_path(&path);
        } else {
            self.status
                .set_message(Some(format!("Not a file: {}", path.display())));
        }
    }

    /// Replaces every selected character with a full block.
    ///
    /// The replacement is one block per character rather than one per selection,
    /// so the redacted text keeps its length and anything that lines up with it
    /// still does. That is the point of redacting in place instead of deleting.
    fn redact_selection(&mut self) {
        let editor = &self.tabs[self.active].editor;
        if editor.selection_len() == 0 {
            self.status
                .set_message(Some("Select what to redact first".into()));
            return;
        }
        let ranges: Vec<std::ops::Range<usize>> = editor
            .selections
            .iter()
            .map(|sel| {
                let (from, to) = (sel.anchor.min(sel.caret), sel.anchor.max(sel.caret));
                from..to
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
        self.after_edit(|ed| ed.replace_ranges(&edits));
    }

    /// Opens the selection, or the word under the caret, in a web search.
    fn search_on_internet(&mut self) {
        let editor = &self.tabs[self.active].editor;
        let needle = if editor.selection_len() > 0 {
            editor.selected_text()
        } else {
            editor
                .highlight_word()
                .map(|range| editor.doc.slice(range))
                .unwrap_or_default()
        };
        let needle = needle.trim();
        if needle.is_empty() {
            self.status
                .set_message(Some("Select a word to search for".into()));
            return;
        }
        let url = self
            .settings
            .search_engine
            .replace("$(CURRENT_WORD)", &percent_encode(needle));
        if let Err(err) = nn_app::desktop::open_url(&url) {
            self.status
                .set_message(Some(nn_shared::host::cannot_open_browser(&err)));
        }
    }

    /// Runs one of the multi-select commands and reports what happened.
    fn multi_select(&mut self, mode: MatchMode, command: MultiCommand) {
        let (match_case, whole_word) = (mode.match_case, mode.whole_word);
        let mut message = String::new();
        self.after_edit(|ed| match command {
            MultiCommand::All => {
                let count = ed.select_all_occurrences(match_case, whole_word);
                message = nn_shared::host::occurrences_selected(count);
            }
            MultiCommand::Next => {
                message = if ed.select_next_occurrence(match_case, whole_word) {
                    nn_shared::host::occurrence_added().to_string()
                } else {
                    nn_shared::host::no_further_occurrence().to_string()
                };
            }
            MultiCommand::Skip => {
                message = if ed.skip_occurrence(match_case, whole_word) {
                    nn_shared::host::occurrence_skipped().to_string()
                } else {
                    nn_shared::host::no_further_occurrence().to_string()
                };
            }
            MultiCommand::Undo => {
                message = if ed.undo_multi_select() {
                    nn_shared::host::caret_dropped().to_string()
                } else {
                    nn_shared::host::one_caret_left().to_string()
                };
            }
        });
        self.status.set_message(Some(message));
    }

    /// Shows the clipboard history as a popup at the caret.
    ///
    /// A popup rather than a dialog: the entries are short, there are few of them,
    /// and picking one should not take the focus away from the text.
    fn show_clipboard_history(&mut self) {
        if self.clipboard_history.is_empty() {
            self.status
                .set_message(Some(nn_shared::host::nothing_copied_yet().into()));
            return;
        }
        let entries: Vec<nn_app::context::Entry> = self
            .clipboard_history
            .entries()
            .iter()
            .enumerate()
            .map(|(index, text)| {
                // One line per row, cut to fit: a multi-line copy would otherwise
                // push the popup off the screen and hide the entries below it. The
                // cut is the terminal's too, from one function.
                nn_app::context::Entry::labelled(
                    nn_shared::clipboard::label(text),
                    Action::PasteClipboard(index),
                    true,
                )
            })
            .collect();
        let (x, y) = self.view.caret_point(&mut self.tabs[self.active].editor);
        self.context.show(x, y, entries);
    }

    /// Sets or clears the read-only flag on one document or on all of them.
    fn set_read_only(&mut self, scope: ReadScope, read_only: bool) {
        match scope {
            ReadScope::Current => {
                self.tabs[self.active].editor.doc.set_read_only(read_only);
            }
            ReadScope::All => {
                for tab in &mut self.tabs {
                    tab.editor.doc.set_read_only(read_only);
                }
            }
        }
        self.status.set_message(Some(
            nn_shared::host::read_only_set(scope, read_only).to_string(),
        ));
    }

    /// Applies a line transform, leaving the caret on the line it was on.
    ///
    /// A text command is about the text, not about the place the reader is
    /// working: the caret after a lowercase should still be on the line that was
    /// lowercased, or the second press of the chord reaches the next one.
    fn line_op(&mut self, f: impl Fn(&str) -> String) {
        self.after_edit(|ed| {
            ed.transform_lines_keeping_caret(f);
        });
    }

    /// Runs `action` if it is one of the text commands `nn_core::ops` owns.
    ///
    /// The options come from the editor, not the command: the tab width is the
    /// configured one, the sort's direction and key are the ones the submenu row
    /// carries, and a shuffling command gets a fresh seed so two presses of the
    /// same key are two different shuffles.
    fn run_text_command(&mut self, action: Action) {
        // The arm that routes here and `Action::TEXT_COMMANDS` are two lists of
        // the same commands, and `menu`'s tests hold that one to the core's
        // table. A row routed here that the list does not name is a row that
        // would be missing from the API.
        debug_assert!(
            action.is_text_command(),
            "{} is routed to the core table but is not a TEXT_COMMAND",
            action.name()
        );
        let name = action.name();
        let options = nn_core::ops::Options {
            width: self.settings.tab_width as usize,
            seed: nn_core::now_secs() as u64,
            sort: match action {
                Action::SortLines(sort) => sort.options(),
                _ => Default::default(),
            },
            ..Default::default()
        };
        // The command runs in `nn-core`, which is where a column block sorts its
        // own fragments rather than the whole lines: the argument the row carries
        // is about the text, and what a rectangle means there is the same in both
        // front-ends.
        self.after_edit(move |ed| {
            ed.text_command(name, &options);
        });
    }

    /// The area the panels and the text divide: the window between the bars and
    /// the status bar.
    ///
    /// The find bar is inside it rather than taking a band of its own, so a
    /// panel on the bottom edge sits under the bar exactly as it always has.
    fn dock_bounds(&self) -> layout::Rect {
        let width = self.gpu.config.width as f32;
        let height = self.gpu.config.height as f32;
        let top = self.menu_height() + self.toolbar_height();
        layout::Rect {
            x: 0.0,
            y: top,
            width,
            height: (height - top - self.status_height()).max(1.0),
        }
    }

    /// Whether `panel` is on screen at all.
    ///
    /// A closed panel takes no slot: the dock divides the window between the
    /// panels that are up, and a panel the reader closed must give its band back
    /// to the text rather than leave a hole. An open panel with nothing in it is
    /// in the same case: a title bar over an empty list is a strip that says
    /// nothing, and Notepad++ shows no Results panel until a search has put a
    /// row in it. The chrome's own answers then only decide which panels may be
    /// up at all, in distraction-free mode.
    fn panel_shown(&self, panel: Panel) -> bool {
        match panel {
            Panel::Results => {
                self.results.is_open()
                    && !self.results.is_empty()
                    && self.chrome.shows_results(!self.results.is_empty())
            }
            Panel::DocumentList => self.docs.height(self.ui.line_height) > 0.0,
            Panel::ChangeHistory => {
                self.history.is_open()
                    && self.chrome.shows_history(!self.history.rows().is_empty())
            }
            Panel::FunctionList => {
                self.chrome.shows_functions()
                    && self.functions.is_open()
                    && !self.functions.symbols().is_empty()
            }
            Panel::Folder => {
                self.chrome.shows_folder()
                    && self.folder.is_open()
                    && !self.folder.tree().rows().is_empty()
            }
            // A plugin's panel has no chrome row of its own: the plugin opened
            // it and the plugin closes it, and until it does it is on screen.
            Panel::Plugin(slot) => {
                self.plugin_panels.is_open(slot) && !self.plugin_panels.lines(slot).is_empty()
            }
        }
    }

    /// The thickness `panel` asks for on its edge.
    ///
    /// Its own natural size until the reader drags a splitter or the View row
    /// moves it: a list is as tall as the rows it holds, and a tree as wide as it
    /// was drawn. Once [`nn_shared::dock::Dock::moved`] says somebody chose, the
    /// settings' number is the thickness and the panel fills it.
    fn panel_wanted(&self, panel: Panel) -> f32 {
        let line_height = self.ui.line_height;
        let natural = match panel {
            Panel::Results => self.results.height(line_height),
            Panel::DocumentList => self.docs.height(line_height),
            Panel::ChangeHistory => self.history.height(line_height),
            Panel::FunctionList => self.functions.width(self.view.char_width()),
            Panel::Folder => self.folder.width(self.view.char_width()),
            // A plugin's panel is as tall as its lines and no taller: a plugin
            // that has one line to say does not take a band from the document.
            Panel::Plugin(slot) => self.plugin_panels.height(slot, line_height),
        };
        if self.settings.dock.moved(panel) {
            self.settings.dock.extent(panel)
        } else {
            natural + layout::TITLE + layout::GRIP
        }
    }

    /// The five panels as the division wants them: each one's edge and thickness.
    fn dock_slots(&self) -> Vec<layout::Slot> {
        Panel::ALL
            .into_iter()
            .filter(|panel| self.panel_shown(*panel))
            .map(|panel| layout::Slot {
                panel,
                edge: self.settings.dock.edge(panel),
                // A panel that has just appeared is a fraction of its thickness
                // and grows into it: the dock is laid out every frame anyway, so
                // the slide is the division, not a second pass.
                wanted: self.panel_wanted(panel) * self.panel_slide(panel),
            })
            .filter(|slot| slot.edge.is_docked())
            .collect()
    }

    /// How far a panel that has just appeared has slid into place, from 0 to 1.
    ///
    /// One for every panel that was already there, which is every panel on every
    /// frame but the two hundred milliseconds after one opens.
    fn panel_slide(&self, panel: Panel) -> f32 {
        let Some(t) = self.panel_progress(panel) else {
            return 1.0;
        };
        // Eased out, so the panel arrives rather than stops: a linear slide
        // reads as a machine moving a rectangle.
        let eased = 1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t);
        self.settings.transition.thickness(eased)
    }

    /// How much page colour is still over a panel that is arriving, from 0 to 1.
    fn panel_wash(&self, panel: Panel) -> f32 {
        let Some(t) = self.panel_progress(panel) else {
            return 0.0;
        };
        let eased = 1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t);
        self.settings.transition.wash(eased)
    }

    /// Whether something is drawn over the document that wants glass behind it.
    ///
    /// Only the surfaces that cover the text: a dock has the page's own gradient
    /// behind it, and blurring a gradient is a gradient.
    ///
    /// The search sheet is deliberately not one of them. A reader finds and
    /// replaces while looking at the text -- the match has to be visible under
    /// the sheet, and so does the line a replace just changed -- so a veil that
    /// blurred it would be a veil over the one thing the search is for.
    fn overlay_glass(&self) -> bool {
        !self.docked.floats.is_empty()
            || self.menu.is_open()
            || self.tooltip.is_open()
            || self.context.is_open()
            || self.complete.is_open()
            || self.param_hint.is_open()
            || self.prefs.is_open()
            || self.about.is_open()
            || self.confirm.is_open()
            || self.peeker.is_open()
            || self.print.is_open()
            || self.styles.is_open()
            || self.udl.is_open()
            || self.shortcuts.is_open()
            || self.browser.is_open()
            || self.plugin_list.is_open()
            || self.toolbar_list.is_open()
            || self.hash_dialog.is_open()
            || self.charset.is_open()
    }

    /// The panel that is leaning this frame, and by how many degrees.
    ///
    /// The one that arrived last, while it is still arriving: the lean is full on
    /// the frame the panel appears and gone by the end of the slide, squared, so
    /// the last few degrees go faster than the first and the panel settles rather
    /// than stops.
    fn leaning_panel(&self) -> Option<(Panel, f32)> {
        if !(self.settings.animations && self.settings.tilted_panels) {
            return None;
        }
        let (panel, start) = self.panel_slides.iter().min_by_key(|(_, start)| *start)?;
        let t = (start.elapsed().as_secs_f32() / PANEL_SLIDE.as_secs_f32()).clamp(0.0, 1.0);
        if t >= 1.0 {
            return None;
        }
        let left = 1.0 - t;
        Some((*panel, PANEL_TILT * left * left))
    }

    /// How far through the page turn this frame is.
    ///
    /// Ends by itself, and asks for the frames it needs while it lasts: a
    /// window nobody is touching pays nothing once the page has landed.
    fn page_turn(&mut self) -> Option<f32> {
        let (start, _) = self.page_turn?;
        let t = (start.elapsed().as_secs_f32() / PAGE_TURN.as_secs_f32()).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.page_turn = None;
            return None;
        }
        self.repaint_in(std::time::Duration::from_millis(8));
        Some(t)
    }

    /// How far a panel's arrival has got, or nothing when it is not arriving.
    fn panel_progress(&self, panel: Panel) -> Option<f32> {
        if !self.settings.animations || !self.settings.panel_slide {
            return None;
        }
        let (_, start) = self.panel_slides.iter().find(|(at, _)| *at == panel)?;
        Some((start.elapsed().as_secs_f32() / PANEL_SLIDE.as_secs_f32()).clamp(0.0, 1.0))
    }

    /// The panels still arriving this frame, with the wash each one needs.
    fn panel_washes(&self) -> Vec<(Panel, f32)> {
        self.panel_slides
            .iter()
            .filter_map(|(panel, _)| {
                let wash = self.panel_wash(*panel);
                // A slide and a cut have no wash at all, and a panel that is not
                // on screen has nothing to draw over.
                (wash > 0.0 && self.panel_shown(*panel)).then_some((*panel, wash))
            })
            .collect()
    }

    /// Whether any panel is still sliding, so the frame that shows it is owed.
    fn panel_sliding(&self) -> bool {
        self.panel_slides
            .iter()
            .any(|(_, start)| start.elapsed() < PANEL_SLIDE)
    }

    /// How much of the page colour is washed over each pane, by position.
    fn pane_dims(&self) -> (f32, f32) {
        self.pane_washes
    }

    /// What the two panes' washes should be on a frame with the focus where it is.
    fn pane_wash_targets(&self) -> (f32, f32) {
        if self.other.is_none() || !self.settings.animations || !self.settings.pane_fade {
            return (0.0, 0.0);
        }
        let dim = PANE_DIM;
        if self.focused_second {
            (dim, 0.0)
        } else {
            (0.0, dim)
        }
    }

    /// Moves the two washes towards where the focus is, and hands them over.
    ///
    /// Watched like the panel slides: the focus has no single setter (a click, a
    /// keystroke, a closed tab and a new split all move it), so the difference
    /// between two frames of the target is what starts the fade. Both panes are
    /// in flight at once -- one washing over, one clearing -- which is what makes
    /// it a handover rather than two separate fades.
    fn track_pane_fade(&mut self) {
        let target = self.pane_wash_targets();
        let moved = match &self.pane_fade {
            Some((_, _, to_first, to_second, _)) => (*to_first, *to_second) != target,
            None => self.pane_washes != target,
        };
        if moved {
            let now = std::time::Instant::now();
            self.pane_fade = Some((
                self.pane_washes.0,
                self.pane_washes.1,
                target.0,
                target.1,
                now,
            ));
        }
        let Some((from_first, from_second, to_first, to_second, start)) = self.pane_fade else {
            return;
        };
        let t = (start.elapsed().as_secs_f32() / PANE_FADE.as_secs_f32()).clamp(0.0, 1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        self.pane_washes = (
            from_first + (to_first - from_first) * eased,
            from_second + (to_second - from_second) * eased,
        );
        if t >= 1.0 {
            self.pane_fade = None;
        }
    }

    /// Notes which panels the frame is about to show, and when one appeared.
    ///
    /// The panel's own state is the answer to whether it is open, so the clock
    /// starts on the frame the answer changes: one comparison per frame, and no
    /// path that opens a panel has to remember to tell the animation.
    fn track_panel_slides(&mut self) {
        let now: Vec<Panel> = Panel::ALL
            .into_iter()
            .filter(|panel| self.panel_shown(*panel))
            .collect();
        let animate = self.settings.animations && self.settings.panel_slide;
        for panel in &now {
            if animate && !self.panels_shown.contains(panel) {
                self.panel_slides.push((*panel, std::time::Instant::now()));
            }
        }
        // A slide is forgotten when the panel goes away or when it is over, so
        // the list is empty on an idle window and the frame costs a comparison.
        self.panel_slides
            .retain(|(panel, start)| now.contains(panel) && start.elapsed() < PANEL_SLIDE);
        self.panels_shown = now;
    }

    /// The panels that float, at the place they were last dropped.
    fn dock_floats(&self) -> Vec<layout::Float> {
        Panel::ALL
            .into_iter()
            .filter(|panel| self.panel_shown(*panel))
            .filter(|panel| !self.settings.dock.is_docked(*panel))
            .map(|panel| layout::Float {
                panel,
                at: self.settings.dock.float_at(panel),
                size: (layout::FLOAT_WIDTH, layout::FLOAT_HEIGHT),
            })
            .collect()
    }

    /// Divides the window between the panels and the text.
    ///
    /// Every hit test reads the answer rather than deriving it, which is what
    /// keeps a press and the pixel under it in agreement: one division per frame
    /// and per press, not one per question.
    fn update_dock(&mut self) {
        let bounds = self.dock_bounds();
        let slots = self.dock_slots();
        let floats = self.dock_floats();
        self.docked = layout::docked(bounds, &slots, &floats);
    }

    /// The rectangle `panel` was given, if it is on screen.
    fn panel_rect(&self, panel: Panel) -> Option<layout::Rect> {
        self.docked.rect(panel)
    }

    /// The part of `panel`'s rectangle its rows are drawn in.
    fn panel_content(&self, panel: Panel) -> Option<layout::Rect> {
        self.docked.content(panel)
    }

    /// The panel whose content is under `(x, y)`, if any.
    ///
    /// Floating panels are asked first: one over the text is in front of it, and
    /// a press that went to the text behind it would be a press the reader did
    /// not make.
    fn dock_under(&self, x: f32, y: f32) -> Option<Panel> {
        self.docked
            .floats
            .iter()
            .chain(self.docked.slots.iter())
            .find(|(panel, _)| {
                self.docked
                    .content(*panel)
                    .is_some_and(|area| area.contains(x, y))
            })
            .map(|(panel, _)| *panel)
    }

    /// The panel chrome under `(x, y)`: its splitter first, then its name.
    ///
    /// The splitter is asked first because it is the thinner of the two and the
    /// one a pointer is aiming at when it comes close to the text.
    fn dock_chrome_at(&self, x: f32, y: f32) -> Option<DockDrag> {
        for panel in Panel::ALL {
            let Some(rect) = self.panel_rect(panel) else {
                continue;
            };
            let Some(edge) = self.docked.edge(panel) else {
                continue;
            };
            if edge.is_docked() && layout::grip_rect(rect, edge).contains(x, y) {
                return Some(DockDrag::Grip(panel));
            }
            if layout::title_rect(rect).contains(x, y) {
                return Some(DockDrag::Title(panel));
            }
        }
        None
    }

    /// Starts a drag on `drag`, remembering the thickness it began at.
    fn begin_dock_drag(&mut self, drag: DockDrag, x: f64, y: f64) {
        let panel = match drag {
            DockDrag::Title(panel) | DockDrag::Grip(panel) => panel,
        };
        self.dock_grab = (self.settings.dock.extent(panel), x, y);
        self.dock_drag = Some(drag);
        self.dragging = false;
        self.window.request_redraw();
    }

    /// Follows a drag on a splitter, which is the only half that moves live.
    ///
    /// A title's gesture is settled when the button comes up -- the panel it
    /// covers on the way is not the panel it ends on -- so this ignores it.
    fn drag_dock(&mut self, x: f64, y: f64) {
        let Some(DockDrag::Grip(panel)) = self.dock_drag else {
            return;
        };
        let (start, from_x, from_y) = self.dock_grab;
        let edge = self.settings.dock.edge(panel);
        let delta = grip_delta(edge, (from_x, from_y), (x, y));
        self.settings.dock.set_extent(panel, start + delta);
        self.window.request_redraw();
    }

    /// Ends a drag: a splitter keeps its thickness, a title lands where it was
    /// let go.
    ///
    /// The settings are written once, here, rather than on every pixel of the
    /// gesture: a drag across the window is a hundred frames, and a hundred
    /// writes of the same file is how a settings file gets truncated by a crash.
    fn drop_dock(&mut self) {
        let Some(drag) = self.dock_drag.take() else {
            return;
        };
        match drag {
            DockDrag::Grip(_) => {}
            DockDrag::Title(panel) => {
                let (x, y) = self.cursor;
                let edge = layout::edge_at(self.dock_bounds(), x as f32, y as f32);
                if edge.is_docked() {
                    self.settings.dock.set_edge(panel, edge);
                } else {
                    self.settings.dock.float(panel, x as f32, y as f32);
                }
                self.status.set_message(Some(format!(
                    "{}: {}",
                    panel.label(),
                    if edge.is_docked() {
                        edge.label()
                    } else {
                        "Floating"
                    }
                )));
            }
        }
        self.settings.save();
        self.update_dock();
        self.window.request_redraw();
    }

    /// Puts the caret on the line a function-list row points at.
    fn goto_symbol(&mut self, index: usize) {
        let Some(symbol) = self.functions.symbols().get(index) else {
            return;
        };
        let line = symbol.line;
        self.tab_mut().editor.goto_position(line, 0);
        self.tab_mut().editor.ensure_caret_visible();
        self.refresh_brace();
        self.window.request_redraw();
    }

    /// The y of the find bar's top edge.
    ///
    /// The same arithmetic the renderer uses, so a press lands on the chip the
    /// pointer is over. The bar is zero tall when it is closed, which puts this
    /// on the status bar's edge and lets the check above skip the whole thing.
    fn find_bar_top(&self) -> f32 {
        let area = self.docked.editor;
        area.y + area.height
            - self.find.height(
                self.gpu.config.width as f32,
                self.ui.line_height,
                self.view.padding(),
            )
    }

    /// Runs whatever a press on the find bar landed on.
    /// Shows one tab of the floating Search window.
    ///
    /// The tabs are not three searches: Replace is the Find tab plus a
    /// replacement row, and Mark is Find with the marking options. So switching
    /// only says whether the replacement row is part of the sheet, and moves
    /// the caret to the field the new tab is about -- the one you opened it to
    /// type in.
    /// Acts on a hit on the floating search window.
    ///
    /// The pointer and the `Alt` accelerators both land here, so a letter and a
    /// click can never mean two different things: the sheet answers what it was
    /// told to answer and the shell does the rest.
    fn apply_dialog_hit(&mut self, hit: nn_app::finddialog::DialogHit) {
        match hit {
            nn_app::finddialog::DialogHit::Find(inner) => self.apply_find_hit(Some(inner)),
            nn_app::finddialog::DialogHit::Tab(tab) => self.show_find_tab(tab),
            nn_app::finddialog::DialogHit::Collapse => self.find_dialog.toggle_collapsed(),
            nn_app::finddialog::DialogHit::Fade(mode) => self.find_dialog.set_fade(mode),
            nn_app::finddialog::DialogHit::Transparency(fraction) => {
                self.find_dialog
                    .set_transparency(fraction * nn_app::finddialog::MAX_TRANSPARENCY);
            }
            // A drag needs the point it started at, which a chord does not have.
            nn_app::finddialog::DialogHit::Title => {}
        }
        self.window.request_redraw();
    }

    fn show_find_tab(&mut self, tab: nn_app::finddialog::Tab) {
        use nn_app::findbar::Field;
        self.find_dialog.set_tab(tab);
        self.find.replace = tab.replaces();
        self.find
            .focus_field(if tab.replaces() {
                Field::Replacement
            } else {
                Field::Query
            });
        self.window.request_redraw();
    }

    fn apply_find_hit(&mut self, hit: Option<nn_app::findbar::Hit>) {
        use nn_app::findbar::{Button, Hit};
        match hit {
            Some(Hit::Chip(chip)) => {
                self.find.activate(chip);
                self.refresh_find();
            }
            Some(Hit::Button(Button::FindNext)) => {
                self.find.remember();
                self.step_match(self.find.up);
            }
            Some(Hit::Button(Button::Count)) => self.count_matches(),
            Some(Hit::Button(Button::FindAll)) => self.find_all_in_document(),
            Some(Hit::Button(Button::FindAllAll)) => self.find_all_in_opened_documents(),
            Some(Hit::Button(Button::Replace)) => self.replace_current(),
            Some(Hit::Button(Button::ReplaceAll)) => self.replace_all(),
            Some(Hit::Button(Button::ReplaceAllAll)) => self.replace_all_in_opened_documents(),
            Some(Hit::Button(Button::MarkAll)) => self.mark_all_matches(),
            Some(Hit::Button(Button::ClearMarks)) => self.clear_marks(),
            Some(Hit::Button(Button::Close)) => self.close_find(),
            Some(Hit::Swap(chip)) => {
                self.find.swap(chip);
                self.refresh_find();
            }
            Some(Hit::Field(field)) => self.find.focus_field(field),
            Some(Hit::HistoryToggle(field)) => self.find.toggle_history(field),
            Some(Hit::HistoryEntry(index)) => {
                if let Some(field) = self.find.history_open() {
                    self.find.pick_history(field, index);
                    self.refresh_find();
                }
            }
            None => {}
        }
        self.window.request_redraw();
    }

    /// Reports how many matches the pattern has, without moving the caret.
    fn count_matches(&mut self) {
        self.refresh_find();
        let count = self.find.matches.len();
        self.status.set_message(Some(match count {
            0 => "No match".to_string(),
            1 => "1 match".to_string(),
            n => format!("{n} matches"),
        }));
    }

    /// One results row per match `search` finds in tab `index`.
    ///
    /// The tab number travels with the row, so the panel can jump to a buffer
    /// that has never been saved, which has no path to open.
    fn hits_in_tab(&self, search: &nn_core::Search, index: usize) -> Vec<nn_core::Hit> {
        nn_shared::results::rows_in(&self.tabs[index].editor.doc, search, index)
    }

    /// Lists every match in the active document, Notepad++'s "Find All in
    /// Current Document".
    fn find_all_in_document(&mut self) {
        self.refresh_find();
        let pattern = self.find.query.text().to_string();
        if pattern.is_empty() {
            return;
        }
        self.find.remember();
        let hits = match self.find.search() {
            Some(search) => self.hits_in_tab(search, self.active),
            None => return,
        };
        let files = if hits.is_empty() { 0 } else { 1 };
        let header = format!(
            "Search \"{pattern}\" ({}, {})",
            hits_noun(hits.len()),
            files_noun(files)
        );
        self.results.set_hits_named(hits, header);
    }

    /// Lists every match in every open document, Notepad++'s "Find All in All
    /// Opened Documents".
    fn find_all_in_opened_documents(&mut self) {
        self.refresh_find();
        let pattern = self.find.query.text().to_string();
        if pattern.is_empty() {
            return;
        }
        self.find.remember();
        let mut hits = Vec::new();
        let mut files = 0usize;
        if let Some(search) = self.find.search() {
            for index in 0..self.tabs.len() {
                let found = self.hits_in_tab(search, index);
                if !found.is_empty() {
                    files += 1;
                }
                hits.extend(found);
            }
        }
        let searched = self.tabs.len();
        let header = format!(
            "Search \"{pattern}\" ({}, {files} of {})",
            hits_noun(hits.len()),
            files_noun(searched)
        );
        self.results.set_hits_named(hits, header);
    }

    /// Replaces every match in every open document.
    ///
    /// Each document gets its own undo group, the way a Replace All on that
    /// document would, and the highlighting is refreshed from the top because
    /// the first replacement can shift every line after it.
    fn replace_all_in_opened_documents(&mut self) {
        let template = self.find.replacement.text().to_string();
        let mut replaced = 0usize;
        let mut files = 0usize;
        if let Some(search) = self.find.search() {
            for tab in &mut self.tabs {
                let matches = search.find_all(&tab.editor.doc);
                if matches.is_empty() {
                    continue;
                }
                let texts = search.expand_all(&tab.editor.doc, &matches, &template);
                let edits: Vec<_> = matches.into_iter().zip(texts).collect();
                replaced += edits.len();
                files += 1;
                tab.editor.replace_ranges(&edits);
                if !tab.editor.is_large() {
                    tab.highlighter.highlight_from(&mut tab.editor.doc, 0);
                    tab.folder.apply_from(&mut tab.editor.doc, 0);
                }
            }
        }
        if replaced == 0 {
            self.status.set_message(Some("No match".to_string()));
            return;
        }
        self.refresh_find();
        self.refresh_brace();
        self.refresh_symbols();
        self.refresh_history();
        self.update_title();
        self.status.set_message(Some(format!(
            "Replaced {replaced} occurrence(s) in {files} file(s)"
        )));
    }

    /// Marks every match of the bar's pattern, Notepad++'s "Mark All".
    ///
    /// The marks are the bar's own matches rather than the word under the caret,
    /// so the Mark tab's pattern box and its options are the ones that decide
    /// what a match is.
    fn mark_all_matches(&mut self) {
        self.refresh_find();
        if self.find.query.text().is_empty() {
            self.status.set_message(Some("Nothing to mark".to_string()));
            return;
        }
        self.find.remember();
        let ranges = self.find.matches.clone();
        let purge = self.find.purge_marks;
        let bookmark_lines = self.find.bookmark_lines;
        if purge {
            // "Purge for each search" drops the marks the previous searches
            // left, whichever style they were made in. Clearing only the bar's
            // own slot would make the option a no-op, because marking replaces
            // that slot anyway.
            self.tab_mut().editor.clear_all_styles();
        }
        let count = self.tab_mut().editor.set_marks(0, ranges.clone());
        if bookmark_lines {
            let doc = &mut self.tab_mut().editor.doc;
            for range in &ranges {
                let line = doc.char_to_line(range.start);
                if !doc.is_bookmarked(line) {
                    doc.toggle_bookmark(line);
                }
            }
        }
        self.status
            .set_message(Some(format!("Marked {count} occurrence(s)")));
    }

    /// Drops the marks a mark left, and the bookmarks with them when the bar is
    /// set to bookmark its lines.
    fn clear_marks(&mut self) {
        self.tab_mut().editor.clear_style(0);
        if self.find.bookmark_lines {
            self.tab_mut().editor.doc.clear_bookmarks();
        }
        self.status.set_message(Some("Marks cleared".to_string()));
    }

    /// The directory a find-in-files search runs over by default.
    ///
    /// The folder holding the active file, because "find in files" means "find
    /// in the files around this one". An unsaved buffer falls back to the
    /// process's working directory.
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

    /// Runs find-in-files and shows the results.
    fn find_in_files(&mut self, typed: &str) {
        let query = parse_query(typed, self.default_search_dir());
        let pattern = query.pattern;
        let directory = query.directory;
        if pattern.is_empty() {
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
            // typed in a tab is a line this search can find.
            .with_reader(self.open_buffers().reader());
        match search.run() {
            Ok(hits) => {
                println!(
                    "npp: {} hits for {:?} in {}",
                    hits.len(),
                    pattern,
                    directory.display()
                );
                self.results.set_hits(hits);
            }
            Err(err) => eprintln!("npp: bad pattern: {err}"),
        }
        self.window.request_redraw();
    }

    /// Copies the result row the panel's last click stood on.
    fn copy_result(&mut self) {
        match self.results.copy_row() {
            Some(text) => {
                self.copy_to_clipboard(text);
                self.status.set_message(Some("result row copied".into()));
            }
            None => self
                .status
                .set_message(Some("click a matched line in the results first".into())),
        }
        self.window.request_redraw();
    }

    /// Copies every row of the results panel, grouped by file.
    fn copy_all_results(&mut self) {
        let text = self.results.copy_all();
        if text.is_empty() {
            self.status
                .set_message(Some("no search results yet".into()));
        } else {
            let count = self.results.hits().len();
            self.copy_to_clipboard(text);
            self.status
                .set_message(Some(format!("{count} results copied")));
        }
        self.window.request_redraw();
    }

    /// Asks for a pattern and keeps only the rows whose line matches it too.
    fn find_in_results(&mut self) {
        if self.results.hits().is_empty() {
            self.status
                .set_message(Some("no search results yet".into()));
            self.window.request_redraw();
            return;
        }
        let start = self.find.query.text().to_string();
        self.prompt.open(PromptKind::FindInResults, &start);
        self.window.request_redraw();
    }

    /// Puts the caret on the row's match, with the replace bar in reach.
    ///
    /// The row is a pointer to a line and a column, and
    /// `nn_shared::results::target` is what turns that back into the match it
    /// came from: replacing the first match of the line would be replacing the
    /// wrong one as soon as a line holds two.
    fn replace_result(&mut self) {
        let Some(index) = self.results.current() else {
            self.status
                .set_message(Some("click a matched line in the results first".into()));
            self.window.request_redraw();
            return;
        };
        let Some(nn_shared::results::Node::Hit { hit }) = self.results.node(index).cloned() else {
            self.status
                .set_message(Some("click a matched line in the results first".into()));
            self.window.request_redraw();
            return;
        };
        self.open_hit(hit);
        let Some(row) = self.results.hits().get(hit).cloned() else {
            return;
        };
        // The range is worked out in a block of its own, because both the bar's
        // matcher and the document are borrowed to ask the question and the
        // answer is what the selection needs.
        let target = match self.find.search() {
            Some(search) => nn_shared::results::target(&self.tab().editor.doc, &row, search),
            None => None,
        };
        match target {
            Some(range) => {
                self.tab_mut().editor.select_range(range);
                self.tab_mut().editor.ensure_caret_visible();
                self.find.open_replace();
                self.status
                    .set_message(Some("replace: the match is selected".into()));
            }
            None => self.status.set_message(Some(
                "the pattern does not match there any more".into(),
            )),
        }
        self.window.request_redraw();
    }

    /// Opens the file a result points at and puts the caret on the line.
    fn open_hit(&mut self, index: usize) {
        let Some(hit) = self.results.hits().get(index).cloned() else {
            return;
        };
        match hit.tab {
            // A hit from "Find All in Current Document" came out of a buffer,
            // which may have no path at all: it names its tab instead.
            Some(tab) if tab < self.tabs.len() => self.switch_tab(tab),
            _ => self.open_path(&hit.path),
        }
        self.tab_mut().editor.goto_position(hit.line, hit.column);
        self.tab_mut().editor.ensure_caret_visible();
        self.window.request_redraw();
    }

    /// The directory the workspace panels start from.
    ///
    /// The active document's directory, because that is the tree the user is
    /// already thinking in. A document that has never been saved has no
    /// directory, so the process's working directory stands in -- which for a
    /// GUI launched from a desktop file is the home directory, a reasonable
    /// place to start browsing.
    fn workspace_root(&self) -> PathBuf {
        self.tab()
            .editor
            .doc
            .path()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Shows or hides the folder-as-workspace panel.
    fn toggle_folder_workspace(&mut self) {
        if self.folder.is_open() && self.workspace.is_none() {
            self.folder.close();
        } else {
            let root = self.workspace_root();
            let tree = self.panel_tree(&[root]);
            self.folder.show(tree, "Folder as Workspace");
            self.workspace = None;
        }
        self.resize_view();
        self.window.request_redraw();
    }

    /// Opens project panel `index`, creating the slot if it is empty.
    ///
    /// A project that has never been used gets the active document's directory
    /// as its first root. An empty panel would be a dead end the user has to
    /// escape from with a menu item they have not found yet; a panel showing
    /// where they already are is a starting point.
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
            self.save_projects();
        }
        self.projects.set_active(index);
        let roots = self.projects.active_roots().to_vec();
        let name = self
            .projects
            .active_project()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("Project {}", index + 1));
        let tree = self.panel_tree(&roots);
        self.folder.show(tree, name);
        self.workspace = Some(index);
        self.resize_view();
        self.window.request_redraw();
    }

    /// Shows project panel `index`, or hides it when it is already showing.
    fn toggle_project_panel(&mut self, index: usize) {
        if self.folder.is_open() && self.workspace == Some(index) {
            self.folder.close();
            self.workspace = None;
            self.resize_view();
            self.window.request_redraw();
            return;
        }
        self.open_project_panel(index);
    }

    /// Re-reads the filesystem behind the workspace panel.
    fn refresh_workspace(&mut self) {
        if !self.folder.is_open() {
            return;
        }
        self.folder.tree_mut().rescan();
        self.window.request_redraw();
    }

    /// Adds a root to the active project.
    ///
    /// The folder the workspace tree is looking at when that panel is up -- the
    /// row that says which folder is on show -- and the document's own directory
    /// when it is not, which is the answer `Folder as Workspace` opens with. The
    /// tree's row is the one the reader pointed at, so it is the one the menu
    /// under the pointer means.
    fn add_project_root(&mut self) {
        let root = match self.folder.is_open() {
            true => self
                .folder
                .tree()
                .rows()
                .first()
                .map(|entry| entry.path.clone())
                .unwrap_or_else(|| self.workspace_root()),
            false => self.workspace_root(),
        };
        if self.projects.projects.is_empty() {
            self.projects.add("Project 1");
        }
        let index = self.projects.active();
        let added = match self.projects.projects.get_mut(index) {
            Some(project) => project.add_root(root),
            None => false,
        };
        if !added {
            self.status
                .set_message(Some("Already in the project".to_string()));
            self.window.request_redraw();
            return;
        }
        self.save_projects();
        self.open_project_panel(index);
    }

    /// Reads `needle => pin in ~/src filters *.rs`, counts, and asks.
    ///
    /// The count is what makes the question worth asking: "Replace 412 in 37
    /// files?" is a decision, and "Replace in files?" is not. Nothing is written
    /// until the box is answered.
    fn count_for_replace(&mut self, typed: &str) {
        let Some((left, replacement)) = split_replacement(typed) else {
            self.status.set_message(Some(
                "Replace in files: type the replacement after `=>`, as in `old => new`"
                    .to_string(),
            ));
            self.window.request_redraw();
            return;
        };
        let query = parse_query(left, self.default_search_dir());
        if query.pattern.is_empty() {
            self.status
                .set_message(Some("Replace in files: type a pattern".to_string()));
            self.window.request_redraw();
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
            Err(err) => {
                self.status
                    .set_message(Some(format!("Replace in files: bad pattern: {err}")));
                self.window.request_redraw();
                return;
            }
        };
        if counted.occurrences == 0 {
            self.status.set_message(Some(format!(
                "Replace in files: nothing to replace in {}",
                query.directory.display()
            )));
            self.window.request_redraw();
            return;
        }
        let question = format!(
            "Replace {} in {}?",
            hits_noun(counted.occurrences),
            files_noun(counted.changed.len())
        );
        let answers = ["Replace", "Cancel"];
        self.pending_replace = Some((search, replacement.to_string(), question.clone(), writes));
        self.confirm.ask(&question, &answers);
        self.window.request_redraw();
    }

    /// The second answer to the question: writes, then says what it wrote.
    fn replace_now(&mut self) {
        let Some((search, replacement, _, writes)) = self.pending_replace.take() else {
            return;
        };
        let directory = search.directory.clone();
        let report = match search.replace_all(&replacement) {
            Ok(report) => report,
            Err(err) => {
                self.status
                    .set_message(Some(format!("Replace in files: bad pattern: {err}")));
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
            "Replaced {} in {} in {}",
            hits_noun(report.occurrences),
            files_noun(report.changed.len()),
            directory.display()
        );
        if applied > 0 {
            message.push_str(&format!(", {applied} unsaved"));
        }
        if !report.skipped.is_empty() {
            message.push_str(&format!(
                ", {} not written",
                files_noun(report.skipped.len())
            ));
        }
        if reloaded > 0 {
            message.push_str(&format!(", {reloaded} reloaded"));
        }
        self.status.set_message(Some(message));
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
    /// away.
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
            if let Ok(doc) = Document::from_file(&path) {
                self.tabs[index].editor = Editor::new(doc);
                reloaded += 1;
            }
        }
        reloaded
    }

    /// Searches every root of every project.
    fn find_in_projects(&mut self, pattern: &str) {
        let roots = self.projects.all_roots();
        if roots.is_empty() {
            self.status
                .set_message(Some("No project folders to search".to_string()));
            self.window.request_redraw();
            return;
        }
        let search = FindInFiles::new(pattern, &roots[0])
            .with_hidden(self.settings.search_hidden)
            .with_depth(usize::from(self.settings.search_depth))
            .with_words(self.settings.words())
            .with_reader(self.open_buffers().reader());
        match search.run_roots(&roots) {
            Ok(hits) => {
                println!(
                    "npp: {} hits for {:?} in {} project folders",
                    hits.len(),
                    pattern,
                    roots.len()
                );
                self.results.set_hits(hits);
            }
            Err(err) => eprintln!("npp: bad pattern: {err}"),
        }
        self.window.request_redraw();
    }

    /// Reads the project file, if there is one.
    fn load_projects(&mut self) {
        // One reader and one writer for the file, shared with the terminal: a
        // project arranged in either shell is the project the other one shows.
        self.projects = nn_core::project::load();
    }

    /// Reads the patterns and replacements used before.
    ///
    /// Kept in its own file rather than in the session: the session is about
    /// which files are open, and a search history that vanished because the
    /// files did would be a history of the wrong thing.
    fn load_find_history(&mut self) {
        let Some(path) = nn_app::paths::config_file("find_history.txt") else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        // One reader for the file, shared with the terminal: the two shells
        // remember one history between them.
        let history = nn_shared::history::History::parse(&text);
        self.find
            .set_history(history.find, history.replace);
    }

    /// Writes the search history, so the next launch remembers it.
    ///
    /// Both fields are remembered first: the bar only files its text away when
    /// a search runs or the bar closes, and quitting with a half-typed pattern
    /// is neither.
    fn save_find_history(&mut self) {
        self.find.remember();
        self.write_find_history();
    }

    /// Writes the history as it stands, without filing what is in the fields.
    ///
    /// The delete path uses this: filing the field's text first would put back
    /// the entry the reader just removed, whenever the two happened to be the
    /// same text.
    fn write_find_history(&self) {
        let Some(path) = nn_app::paths::config_file("find_history.txt") else {
            return;
        };
        let history = nn_shared::history::History {
            find: self.find.history.clone(),
            replace: self.find.replacement_history.clone(),
        };
        nn_app::paths::write(&path, &history.render());
    }

    /// Writes the project file.
    ///
    /// Written on every change rather than on exit: a project list is a
    /// deliberate arrangement, and losing it because the process was killed
    /// would be a surprise.
    fn save_projects(&mut self) {
        nn_core::project::save(&self.projects);
    }

    /// Switches the active tab's language and re-highlights it.
    fn set_language(&mut self, language: Language) {
        // Cloned because `tab_mut` borrows the state the set lives in. A
        // language set is a few hundred words and this runs on a menu click.
        let langs = self.langs.clone();
        self.tab_mut().set_language(&langs, language);
        self.notify_plugins(Notify::LanguageChanged);
        self.sync_palette();
        self.window.request_redraw();
    }

    /// Points each view's palette at the language of the document it shows.
    ///
    /// The theme colours the chrome and the nine built-in styles, and the style
    /// set overrides the nine per language: a table for Python changes a Python
    /// document's keyword colour and leaves a C++ one alone. A user-defined
    /// language brings colours for its own keyword and delimiter slots on top of
    /// that. Two panes can show two languages, so this walks both rather than
    /// assuming the focused one speaks for the window.
    fn sync_palette(&mut self) {
        let theme = self.view.theme();
        // The palette a document is drawn with carries a face per category as
        // well as a colour, and which faces exist is a question for the font
        // database: the one place that has it is the renderer, so the palette is
        // asked to resolve its names on the way to the view.
        let palette = self.palette_for(self.tab().language);
        let palette = palette.with_faces(self.renderer.font_system());
        self.view.set_palette(palette);

        let langs = &self.langs;
        if let Some(pane) = &mut self.other {
            let language = pane
                .tabs
                .get(pane.active)
                .map(|tab| tab.language)
                .unwrap_or(Language::BuiltIn);
            let palette = match (language, language.name(langs)) {
                (Language::Udl(index), label) => {
                    let base = Palette::styled(theme, &self.stylers, &label);
                    match langs.get(index) {
                        Some(udl) => base.with_udl(udl),
                        None => base,
                    }
                }
                (_, label) => Palette::styled(theme, &self.stylers, &label),
            };
            let palette = palette.with_faces(self.renderer.font_system());
            pane.view.set_palette(palette);
        }
    }

    /// The palette one language is drawn in, in this window's theme.
    ///
    /// Split out because the focused pane and the second one ask the same
    /// question, and because a test can ask it of a language the window is not
    /// showing.
    fn palette_for(&self, language: Language) -> Palette {
        let theme = self.view.theme();
        let label = language.name(&self.langs);
        let base = Palette::styled(theme, &self.stylers, &label);
        match language {
            Language::Udl(index) => match self.langs.get(index) {
                Some(udl) => base.with_udl(udl),
                None => base,
            },
            // A plugin's language is a name and a lexer, not a table: the
            // palette is the theme's own, as it is for a built-in one.
            Language::Plain | Language::BuiltIn | Language::Spec(_) | Language::Plugin(_) => base,
        }
    }

    /// Opens the popup context menu's layout file in a tab.
    ///
    /// The file is written from the menu that is showing when it does not exist,
    /// so the first edit starts from what the user already sees. It is re-read
    /// when the tab is saved, which is what makes the edit take effect without a
    /// restart.
    fn edit_context_menu(&mut self) {
        let Some(path) = nn_app::paths::config_file("contextMenu.xml") else {
            return;
        };
        if !path.exists() {
            let entries = self.editor_menu_entries();
            nn_app::paths::write(&path, &context::render_layout(&entries));
        }
        self.open_path(&path);
    }

    /// Re-reads the context menu layout after its file is saved.
    ///
    /// Called from the save path rather than from a watcher: the file is only
    /// ever written by this editor, and a save is the moment it changes.
    fn reload_context_layout(&mut self) {
        let Some(path) = nn_app::paths::config_file("contextMenu.xml") else {
            return;
        };
        self.context_layout = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| context::parse_layout(&text));
    }

    /// Opens the user-defined language file in a tab.
    ///
    /// Notepad++ shows a dialog with a form per language. This shows the file
    /// the dialog would write, which is the same data in the format Notepad++
    /// itself reads: a language defined here can be taken to a Notepad++
    /// installation and one defined there can be brought back. A form would be
    /// a second way to say the same thing, and the one that cannot express
    /// everything the file can.
    ///
    /// The file is created empty-but-valid when it does not exist, so the first
    /// use of the command does not fail on a fresh installation.
    fn open_udl_dialog(&mut self) {
        self.udl.open(&load_langs());
        self.window.request_redraw();
    }

    /// Handles a key while the Define Your Language dialog is open.
    ///
    /// Modal, like the Style Configurator: every key is consumed, because a box
    /// that let a letter through would be editing a document behind it. Which
    /// key means what is `nn_app::udldialog::command_for`'s answer, since the
    /// vocabulary is the dialog's own.
    fn handle_udl_key(&mut self, event: &winit::event::KeyEvent, ctrl: bool) -> bool {
        use nn_app::udldialog::Command;
        match nn_app::udldialog::command_for(&event.logical_key, ctrl) {
            Command::Close => self.close_udl_dialog(),
            command => {
                if let Some(said) = self.udl.command(command) {
                    self.status.set_message(Some(said));
                }
            }
        }
        self.window.request_redraw();
        true
    }

    /// A press inside the Define Your Language dialog: a button, a field or a
    /// row, in that order.
    fn press_udl(&mut self, x: f32, y: f32) {
        if let Some(button) = self.udl.button_at(x, y) {
            let said = self.udl.press(button);
            self.status.set_message(Some(said));
        } else if let Some(field) = self.udl.field_at(x, y) {
            self.udl.set_field(field);
        } else if let Some(row) = self.udl.row_at(x, y) {
            self.udl.set_selected(row);
        }
    }

    /// Closes the dialog, writing the languages when anything changed.
    ///
    /// The write goes through `nn_shared::udlfiles::save_edited`, which puts a
    /// language back where it came from: a language the folder defines stays in
    /// its own document, so the copy that wins at the next launch is the one
    /// just edited, and a folder document whose language was removed goes with
    /// it. `save_langs` would write the whole set into the single document, which
    /// the folder's older copies would then shadow.
    fn close_udl_dialog(&mut self) {
        let Some(set) = self.udl.close() else {
            return;
        };
        let Some(dir) = nn_app::paths::config_app_dir() else {
            self.status.set_message(Some(
                "No configuration directory to save the languages into".to_string(),
            ));
            return;
        };
        let said = match nn_shared::udlfiles::save_edited(&dir, &set) {
            Ok(()) => nn_shared::udlform::written(&dir.join(nn_shared::udlfiles::FILE)),
            Err(problems) => problems.join("; "),
        };
        self.langs = load_langs();
        self.sync_language_menu();
        // A tab showing a language the edit changed has to re-lex, and one whose
        // language went falls back to what its file name says. The step through
        // `BuiltIn` is what forces the second `set_language` to run.
        let langs = self.langs.clone();
        for tab in self.all_tabs() {
            if let Language::Udl(index) = tab.language {
                tab.set_language(&langs, Language::BuiltIn);
                if index < langs.len() {
                    tab.set_language(&langs, Language::Udl(index));
                }
            }
        }
        self.sync_palette();
        self.status.set_message(Some(said));
        self.window.request_redraw();
    }

    /// Opens the directory the user-defined languages live in.
    ///
    /// The file manager rather than a built-in browser: the point of the command
    /// is to drop a file in, and the file manager is where a user does that.
    fn open_udl_folder(&mut self) {
        // The application's own directory rather than the configuration root
        // above it: `userDefineLang.xml` and the `userDefineLangs` folder are
        // both here, and a reader sent one level up would have to know the
        // program's directory name to find either.
        let Some(dir) = nn_app::paths::config_app_dir() else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        if let Err(err) = nn_app::desktop::open_path(&dir) {
            eprintln!("npp: cannot open {}: {err}", dir.display());
        }
    }

    /// Opens the directory the Function List's definitions are read from.
    ///
    /// The gesture `open_udl_folder` makes for languages, for the other folder
    /// a reader fills by hand: `functionList/<language>.xml`, one file per
    /// language, read at start and never written by this program. The folder is
    /// made when it is not there, and what happened is said in the status bar
    /// rather than on stderr, because a row that quietly did nothing reads as a
    /// row that is broken.
    fn open_function_list_folder(&mut self) {
        let message = match nn_shared::symbols::definitions_folder() {
            Ok(dir) => match nn_app::desktop::open_path(&dir) {
                Ok(()) => nn_shared::host::opened(&dir),
                Err(err) => nn_shared::host::cannot_open_folder(&err),
            },
            Err(reason) => reason,
        };
        self.status.set_message(Some(message));
        self.window.request_redraw();
    }

    /// Rebuilds the Language menu from the current set.
    ///
    /// The lines the file held that no language could be made of go with the
    /// names, as greyed rows: the menu is where a reader looks for the language
    /// they edited, so that is where the news that it did not load has to stand.
    fn sync_language_menu(&mut self) {
        let names: Vec<String> = self.langs.names().iter().map(|n| n.to_string()).collect();
        // The languages this build did not compile in: one row per running
        // plugin that exports a lexer, named by the plugin itself.
        let plugins = nn_shared::pluginlang::lexer_plugins(&mut self.plugins);
        self.menu.set_languages(&names, self.langs.problems(), &plugins);
    }

    /// Tells `nn_shared::pluginlang` which plugins are running, by name.
    ///
    /// The one place a plugin language's name comes from: the Language menu row
    /// and the session file's `tab3` line both read it, and a plugin that has
    /// gone leaves `Plugin Language` behind rather than a stale name.
    fn remember_plugin_languages(&mut self) {
        nn_shared::pluginlang::set_names(&self.plugins.names());
    }

    /// Says in the status bar when a script the program translates into has no
    /// font on this machine.
    ///
    /// Chinese and Japanese come from whatever Noto CJK the distribution
    /// installed, and a machine without it draws a page of boxes -- which reads
    /// as a broken file rather than as a missing font. Nothing here may install
    /// a package, so it says what is missing and what would fix it.
    fn report_missing_scripts(&mut self) {
        let missing = nn_app::fonts::missing_scripts(self.renderer.font_system());
        if missing.is_empty() {
            return;
        }
        let names = match missing.as_slice() {
            [one] => (*one).to_string(),
            [one, two] => format!("{one} and {two}"),
            [first, .., last] => format!("{first} and {last} among others"),
            [] => return,
        };
        // The package rather than a guess at one: `fonts-noto-cjk` answers Han
        // and Kana, `fonts-noto-core` answers the rest, and a reader who is told
        // one name can act on it.
        let packages = nn_app::fonts::missing_packages(self.renderer.font_system());
        let aim = match packages.as_slice() {
            [] => String::new(),
            [one] => format!(" -- install {one}"),
            many => format!(" -- install {}", many.join(" ")),
        };
        self.status.set_message(Some(format!(
            "{names}: no font on this machine draws it{aim}"
        )));
    }

    /// Says, once, what the language file held that no language could be made of.
    ///
    /// The greyed rows in the Language menu carry the same sentences, and this
    /// is for the reader who never opens that menu: a language that did not
    /// load is not a thing to find out about weeks later. Only the first is
    /// said, with a count of the rest, because the status line is one line.
    /// Says what needs saying about languages and fonts, once, after the first
    /// frame.
    ///
    /// `report_missing_scripts` walks the whole font system and costs about ten
    /// milliseconds, which is ten milliseconds between the reader and the page.
    /// A warning about a font that is not installed can arrive a frame later,
    /// and arriving late also leaves the `loading` line of the file that is
    /// still coming in alone, which it used to overwrite.
    fn report_after_first_frame(&mut self) {
        if !self.reports_pending {
            return;
        }
        // A file still arriving owns the status line, and the frame after it
        // finishes clears that line before this one could be read: said now,
        // the warning would be wiped by a `loading` message that is itself
        // about to go, which is how the two reports below came to be written
        // and never seen. Waiting costs nothing -- the flag stays set and the
        // next painted frame asks again.
        if !self.loading.is_empty() {
            return;
        }
        self.reports_pending = false;
        self.report_language_problems();
        self.report_missing_scripts();
        self.report_missing_family();
        // Written after the frame that would show them, so the window is asked
        // for one more. Without this the sentence sat in the bar's state and
        // never reached a pixel: the frame the reader was looking at had been
        // drawn before the words existed, and the next keystroke cleared them.
        if self.status.message().is_some() {
            self.window.request_redraw();
        }
    }

    /// Says in the status bar when the face the settings name is not here.
    ///
    /// A settings file carried from another machine may name a face this one has
    /// never had. The document is drawn in `Monospace` -- an editor that refused
    /// to open over a font name would be worse than one in the wrong face -- and
    /// the line says which name was not found, because the reader is the only one
    /// who can install it or choose another.
    fn report_missing_family(&mut self) {
        let Some(name) = self.settings.font_family.clone() else {
            return;
        };
        if nn_app::fonts::family(self.renderer.font_system(), &name).is_some() {
            return;
        }
        self.status.set_message(Some(format!(
            "{name}: no font on this machine has it -- drawn in Monospace instead"
        )));
    }

    fn report_language_problems(&mut self) {
        let Some(first) = self.langs.problems().first().cloned() else {
            return;
        };
        let more = self.langs.problems().len().saturating_sub(1);
        let message = if more == 0 {
            format!("Language: {first}")
        } else {
            format!("Language: {first} (and {more} more)")
        };
        self.status.set_message(Some(message));
    }

    /// The `Action::Plugin` a plugin's own two names stand for today.
    ///
    /// The inventory is asked rather than remembered: a plugin disabled since the
    /// chord was written is a row that is no longer there, and the answer is
    /// `None` rather than a stale index into a list that changed shape.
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

    /// Rewrites the Plugins menu, and the bar's plugin buttons, from the
    /// plugins the editor has now.
    ///
    /// The inventory crosses in its own order, because a submenu's position in
    /// that list is the index `run_plugin` is handed back, and a button's is the
    /// index its `Action::Plugin` names. Everything in it is read-only data --
    /// names, commands, a flag -- so the menu never holds a module, and a plugin
    /// that traps while its own submenu is open cannot leave a row pointing at
    /// something that is not there.
    fn sync_plugin_menu(&mut self) {
        let rows: Vec<PluginMenu> = self
            .plugins
            .inventory()
            .into_iter()
            .map(|plugin| PluginMenu {
                name: plugin.name,
                enabled: plugin.enabled,
                commands: plugin.commands,
                checked: plugin.checked,
            })
            .collect();
        self.menu.set_plugins(&rows);
        // The same list, in the same order, is what puts a button on the bar:
        // an `Action::Plugin` names the plugin by its place in this list, so the
        // two must be handed the same one or a button would run its neighbour's
        // command.
        self.toolbar.set_plugins(&rows);
    }

    /// Opens the go-to-line prompt.
    fn goto_line_prompt(&mut self) {
        self.prompt.open(PromptKind::GotoLine, "");
        self.window.request_redraw();
    }

    /// Starts or stops recording a macro.
    fn toggle_recording(&mut self) {
        if self.recorder.is_recording() {
            self.recorder.stop();
            self.status.set_recording(None);
            println!("npp: macro recorded, {} steps", self.recorder.len());
        } else {
            self.recorder.start();
            self.status.set_recording(Some(0));
        }
        self.window.request_redraw();
    }

    /// Replays the recorded macro against the active tab.
    fn play_macro(&mut self) {
        if self.recorder.is_empty() {
            eprintln!("npp: no macro recorded");
            return;
        }
        let recorded = self.recorder.clone();
        let steps = self.run_macro(&recorded);
        println!("npp: macro played, {steps} steps");
    }

    /// Plays `recorded` against the document in front, and answers how many steps
    /// ran.
    ///
    /// One runner for the recording and for the macros the settings keep, so a
    /// saved macro re-lexes and re-folds exactly what a fresh recording does --
    /// anything else would leave the colours of a saved replay one document
    /// behind.
    fn run_macro(&mut self, recorded: &Macro) -> usize {
        let index = self.active;
        let before = self.tabs[index].editor.caret_line();
        let steps = self.play_recording(recorded);
        // The tab is looked up again rather than held: a recorded command can
        // switch tabs, and the one the recording started in is the one whose
        // colours are stale either way.
        if let Some(tab) = self.tabs.get_mut(index) {
            let from = before.min(tab.editor.caret_line());
            tab.highlighter.highlight_from(&mut tab.editor.doc, from);
            tab.folder.apply_from(&mut tab.editor.doc, from);
            tab.editor.ensure_caret_visible();
        }
        self.update_title();
        self.window.request_redraw();
        steps
    }

    /// Replays `recorded` against the document in front, running a recorded menu
    /// command through this window's own dispatch.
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
            let Step::Command(name) = step else {
                continue;
            };
            ran += self.play_steps(&steps[start..index]);
            // A command this build no longer has is a step that does nothing,
            // which is the rule a pattern that no longer compiles follows: a
            // macro is a sequence of things someone asked for, not a promise that
            // the menu never moves.
            match Action::from_menu(name) {
                Some(action) => {
                    self.run(action);
                    ran += 1;
                }
                None => ran += 1,
            }
            start = index + 1;
        }
        ran += self.play_steps(&steps[start..]);
        ran
    }

    /// Plays `steps` against the document in front, and answers how many ran.
    fn play_steps(&mut self, steps: &[Step]) -> usize {
        if steps.is_empty() {
            return 0;
        }
        let run = Macro::from_steps(steps.to_vec());
        let tab = &mut self.tabs[self.active];
        let ran = run.play(&mut tab.editor);
        tab.editor.ensure_caret_visible();
        ran
    }

    /// Grows a column block by one motion step.
    ///
    /// The anchor is captured on the first step and kept until something else
    /// moves the caret, so the block follows the caret rather than the mouse.
    fn extend_block(&mut self, motion: Motion) {
        let anchor = match self.block_anchor {
            Some(anchor) => anchor,
            None => {
                let anchor = self.tab().editor.caret_point();
                self.block_anchor = Some(anchor);
                anchor
            }
        };
        self.after_edit(|ed| ed.move_caret(motion, false));
        let caret = self.tab().editor.caret_point();
        self.tab_mut().editor.select_block(anchor, caret);
        self.window.request_redraw();
    }

    /// Adds or removes a bookmark on the caret's line.
    fn toggle_bookmark(&mut self) {
        let tab = &mut self.tabs[self.active];
        let line = tab.editor.caret_line();
        tab.editor.doc.toggle_bookmark(line);
        self.window.request_redraw();
    }

    /// Jumps to the next or previous bookmark.
    fn step_bookmark(&mut self, forward: bool) {
        if !self.tab_mut().editor.goto_bookmark(forward) {
            eprintln!("npp: no bookmarks");
        }
        self.window.request_redraw();
    }

    /// Shows or hides the minimap and reflows the text column around it.
    fn toggle_minimap(&mut self) {
        self.view.minimap_mut().toggle();
        let width = self.gpu.config.width as f32;
        let height = self.gpu.config.height as f32;
        self.view
            .resize(&mut self.tabs[self.active].editor, width, height);
        self.window.request_redraw();
    }

    /// Turns word wrap on or off for the document in front, and reflows it.
    ///
    /// The document keeps the choice, so the tab beside it is untouched: prose
    /// wrapped and code not, in one window, which is what Notepad++ does. A
    /// document that has never chosen follows the preferences row, and the
    /// first press records the opposite of what that gives it.
    fn toggle_wrap(&mut self) {
        let default = self.settings.wrap;
        let doc = &mut self.tabs[self.active].editor.doc;
        let now = !doc.wrap().unwrap_or(default);
        doc.set_wrap_choice(Some(now));
        let width = self.gpu.config.width as f32;
        let height = self.gpu.config.height as f32;
        self.view
            .resize(&mut self.tabs[self.active].editor, width, height);
        self.tabs[self.active].editor.ensure_caret_visible();
        self.window.request_redraw();
    }

    /// Asks the user for a file, by whichever dialog this installation uses.
    ///
    /// Both dialogs take several files: the open dialog names a list, and every
    /// path in it becomes a tab. Only Save As is single, because one buffer is
    /// one file.
    ///
    /// The portal is tried first. It is the only dialog that can reach the
    /// user's bookmarks and network shares, and under Flatpak or snap it is the
    /// only one that can reach any file at all -- the application has no
    /// permission to read a path it was not handed.
    ///
    /// The availability check runs here rather than on the dialog's thread
    /// because its answer decides whether a dialog appears at all: a fallback
    /// that arrives a frame later would look like a stutter. It is one round
    /// trip on a local socket, the same order of cost as the directory read the
    /// built-in browser does.
    fn choose_file(&mut self, kind: nn_app::portal::Kind) {
        use nn_app::portal;
        if self.settings.file_dialog == FileDialog::Builtin || !portal::available() {
            self.builtin_chooser(kind);
            return;
        }
        if self.portal_pending {
            return;
        }
        self.portal_pending = true;
        let proxy = self.proxy.clone();
        let parent = portal::parent_id(&self.window);
        let title = match kind {
            portal::Kind::Open => "Open",
            portal::Kind::Save => "Save As",
        };
        let filters = portal_filters(&self.langs);
        // Only a save dialog has a name to suggest, and only a document that
        // already has a path has one worth suggesting.
        let current = match kind {
            portal::Kind::Open => None,
            portal::Kind::Save => Some(
                self.tabs[self.active]
                    .editor
                    .doc
                    .path()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "untitled.txt".to_string()),
            ),
        };
        std::thread::spawn(move || {
            let outcome = portal::choose(kind, title, &filters, current.as_deref(), &parent);
            // A send failure means the window is gone, and there is nothing left
            // to tell.
            let _ = proxy.send_event(UserEvent::Portal { kind, outcome });
        });
        self.window.request_redraw();
    }

    /// The dialog this application draws itself.
    ///
    /// Two shapes, because the two commands have always had two: Open browses,
    /// Save As types a path. Keeping them apart is what makes the fallback a
    /// drop-in -- neither command changes behaviour when the portal is missing.
    fn builtin_chooser(&mut self, kind: nn_app::portal::Kind) {
        match kind {
            nn_app::portal::Kind::Open => self.open_browser(),
            nn_app::portal::Kind::Save => self.save_as_prompt(),
        }
    }

    /// Applies a finished file dialog.
    fn portal_finished(
        &mut self,
        kind: nn_app::portal::Kind,
        outcome: nn_app::portal::Outcome,
    ) {
        use nn_app::portal::Outcome;
        self.portal_pending = false;
        match outcome {
            Outcome::Chosen(paths) => match kind {
                nn_app::portal::Kind::Open => self.open_files(&paths),
                // A save dialog returns one path. More than one would mean the
                // portal misunderstood the request, and writing the same buffer
                // to several files is not something to guess at.
                nn_app::portal::Kind::Save => {
                    if let Some(path) = paths.first() {
                        self.save_as_path(path);
                    }
                }
            },
            // A cancellation is the user's answer, not a failure, and says
            // nothing that needs reporting -- but it is an answer to the
            // question that opened the dialog, so a close waiting on this path
            // waits no longer.
            Outcome::Cancelled => self.close_after_save = false,
            Outcome::Failed(err) => {
                // The portal was there a moment ago and is not now, or refused.
                // Falling back means the command still works; the message says
                // why the dialog looks different.
                self.status
                    .set_message(Some(format!("System dialog unavailable ({err})")));
                self.builtin_chooser(kind);
            }
        }
        self.window.request_redraw();
    }

    /// Opens the file browser where the Default Directory row says to.
    ///
    /// Starting where the current file lives is the guess that is right most
    /// often, and that is what the row asks for by default; the other answer is
    /// the directory the last answered dialog was in. A document that has a
    /// path wins over both, because it is not a guess; with neither, the
    /// browser keeps the directory it was left in.
    fn open_browser(&mut self) {
        let document = self.tabs[self.active].editor.doc.path().map(Path::to_path_buf);
        let start = self
            .session
            .start_directory(&self.settings, document.as_deref())
            .unwrap_or_else(|| self.browser.dir().to_path_buf());
        self.browser.set_types(&self.langs);
        self.browser.open(&start);
        self.window.request_redraw();
    }

    /// Opens the path prompt for writing the active tab.
    ///
    /// A tab that already has a path is written back to it, so the field starts
    /// with that path. An untitled tab has no directory of its own, and the
    /// Default Directory row decides what stands in front of the typed name:
    /// the directory the last answered dialog was in, behind a slash so the
    /// name can be typed straight after it.
    fn save_as_prompt(&mut self) {
        let current = match self.tabs[self.active].editor.doc.path() {
            Some(path) => path.display().to_string(),
            None => self
                .session
                .start_directory(&self.settings, None)
                .map(|dir| format!("{}/", dir.display()))
                .unwrap_or_default(),
        };
        self.prompt.open(PromptKind::SaveAs, &current);
        self.window.request_redraw();
    }

    /// Writes the active buffer to `path` and adopts it as the document's own.
    ///
    /// A Save As over an existing file replaces it, so it backs up the file it
    /// is about to replace rather than the buffer's old path, which is not the
    /// one being overwritten.
    ///
    /// A name that carries no suffix gains the active document's when the Append
    /// Extension row is on, the manual's Save As checkbox. The portal has already
    /// had its chance to add one, and a name that has a suffix is left alone, so
    /// the two dialogs cannot append twice. The terminal reads the same rule from
    /// `nn_shared`, with the same name typed into it.
    fn save_as_path(&mut self, path: &std::path::Path) {
        let named;
        let path = match self.settings.append_extension {
            true => {
                let extension = self.tabs[self.active].language.first_extension(&self.langs);
                let typed = path.display().to_string();
                let appended = with_extension(&typed, extension.as_deref());
                if appended == typed {
                    path
                } else {
                    named = std::path::PathBuf::from(appended);
                    &named
                }
            }
            false => path,
        };
        backup_before_write(path, &self.settings);
        let doc = &mut self.tabs[self.active].editor.doc;
        match doc.save_as(path) {
            Ok(()) => {
                self.session.push_recent(path);
                self.session.remember_directory(path);
                self.sync_recent();
            }
            Err(err) => {
                eprintln!("npp: cannot save {}: {err}", path.display());
                // Said in the window too, for the same reason: a Save As that
                // failed with nothing on screen is a document the reader thinks
                // is on disk.
                let said = format!("{} could not be written: {err}", path.display());
                self.status.set_message(Some(said));
            }
        }
        self.update_title();
        // A close that answered "Save" on an untitled buffer is waiting for
        // this path. The document is on disk now, so the tab can go -- but only
        // if the write actually happened, because a failed Save As has to leave
        // the text where the user can still rescue it.
        if self.close_after_save {
            self.close_after_save = false;
            if !self.tabs[self.active].editor.doc.is_dirty() {
                self.close_tab_now();
            }
        }
    }

    /// Opens the prompt for where to write a `shortcuts.xml`.
    fn export_prompt(&mut self) {
        let default = nn_app::paths::config_file("shortcuts.xml")
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.prompt.open(PromptKind::ExportShortcuts, &default);
        self.window.request_redraw();
    }

    /// Writes the keymap as a `shortcuts.xml` Notepad++ can read.
    ///
    /// The export is partial for the same reason the import is: Notepad++ has
    /// no number for the commands this editor added, so those bindings cannot
    /// be named in its file. The summary says how many were left out rather
    /// than writing a plausible number that would come back as something else.
    fn export_shortcuts(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let keymap = self.settings.keymap.clone();
        let runs = self.settings.runs.clone();
        match nppshortcuts::write_shortcuts(&keymap, &runs, Path::new(path)) {
            Ok(export) => self.status.set_message(Some(export.summary())),
            Err(err) => self
                .status
                .set_message(Some(format!("Cannot write {path}: {err}"))),
        }
        self.window.request_redraw();
    }

    /// Opens the keymap editor, with the saved rows after the fixed ones.
    ///
    /// The two counted lists are passed in as their sizes, because their number
    /// is all the dialog needs: a macro or a command can be given a chord here
    /// now, which is half of what Notepad++'s "Modify Shortcut / Delete Macro"
    /// dialog does -- the other half is the `Delete Macro...` row of that menu.
    fn open_shortcuts(&mut self) {
        let saved = nn_shared::shortcuts::saved_rows(
            self.settings.macros.len(),
            self.settings.runs.len(),
        );
        // The plugin commands come after the saved rows: a plugin's rows are
        // its own words, and a chord given to one is remembered by name.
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
            .open_with(&self.settings.keymap, &saved, &plugins);
        self.window.request_redraw();
    }

    /// Opens the prompt for a Notepad++ configuration directory.
    fn import_prompt(&mut self) {
        self.prompt
            .open(PromptKind::ImportNotepad, &nppconfig::default_dir());
        self.window.request_redraw();
    }

    /// Reads a Notepad++ configuration and applies what this editor can honour.
    ///
    /// The import is partial by design: Notepad++ has commands and settings
    /// with no counterpart here, and the summary says how many were left out
    /// rather than pretending the copy was exact.
    fn import_notepad(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let import = Import::read(Path::new(path));
        let before = self.settings.runs.len();
        let mut settings = self.settings.clone();
        if import.apply(&mut settings, Honoured::EVERYTHING) > 0 {
            self.prefs.set_settings(settings);
            self.apply_settings();
        }
        // A Run command the file brought in is a menu row, and the menu was
        // built when there were fewer of them.
        if self.settings.runs.len() != before {
            self.sync_runs();
        }
        if !import.langs.is_empty() {
            self.take_languages(&import.langs);
        }
        self.status
            .set_message(Some(import.summary(Honoured::EVERYTHING)));
        self.window.request_redraw();
    }

    /// Merges languages a file just brought in, and shows them.
    ///
    /// Merged rather than replaced: a user who has defined a language here and
    /// imports a directory that does not have it should keep it. A language of
    /// the same name is replaced, which is what makes re-importing an edited
    /// language update it rather than leave two entries with one name.
    fn take_languages(&mut self, read: &UdlSet) {
        for udl in read.langs() {
            self.langs.add(udl.clone());
        }
        save_langs(&self.langs);
        self.sync_language_menu();
        // A tab already showing a language that was just redefined has to
        // re-lex, or it keeps the old colours until it is reopened.
        let langs = self.langs.clone();
        for tab in self.all_tabs() {
            if let Language::Udl(index) = tab.language {
                tab.set_language(&langs, Language::BuiltIn);
                tab.set_language(&langs, Language::Udl(index));
            }
        }
        self.sync_palette();
    }

    /// Reads the languages in `path` into the folder the editor loads from.
    ///
    /// The file is left where it is and the languages are copied, because the
    /// folder is read at every launch and a path outside it would be read once.
    fn import_language(&mut self, path: &Path) {
        if path.as_os_str().is_empty() {
            return;
        }
        let Some(dir) = nn_app::paths::config_app_dir() else {
            self.status
                .set_message(Some("No configuration directory".to_string()));
            self.window.request_redraw();
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        let message = match nn_shared::udlfiles::import_one(&dir, path) {
            Ok(read) => {
                let names = read.names().join(", ");
                self.take_languages(&read);
                format!("Imported {names}")
            }
            Err(reason) => reason,
        };
        self.status.set_message(Some(message));
        self.window.request_redraw();
    }

    /// Writes the language in front out as a `userDefineLang.xml` of its own.
    ///
    /// The question is where, not which: a reader picks a language by picking a
    /// tab, which is the same way they pick the colours on screen.
    fn export_language(&mut self, path: &Path) {
        if path.as_os_str().is_empty() {
            return;
        }
        let language = self.tab().language;
        let Language::Udl(index) = language else {
            self.status.set_message(Some(
                "The language in front is not a user-defined one".to_string(),
            ));
            self.window.request_redraw();
            return;
        };
        let Some(name) = self.langs.get(index).map(|udl| udl.name.clone()) else {
            return;
        };
        let message = match nn_shared::udlfiles::export_one(&self.langs, &name, path) {
            Ok(()) => format!("Exported {name} to {}", path.display()),
            Err(reason) => reason,
        };
        self.status.set_message(Some(message));
        self.window.request_redraw();
    }

    /// Writes the theme and its style tables out as a `stylers.xml`.
    ///
    /// The theme is the one on screen and the set is the one the configurator
    /// edits, both taken as they stand rather than re-read from disk: an edit
    /// made a moment ago is what the reader wants the copy to hold.
    fn export_theme(&mut self, path: &Path) {
        if path.as_os_str().is_empty() {
            return;
        }
        let theme = self.view.theme();
        let message = match nn_shared::styles::export(&self.stylers, &theme, path) {
            Ok(()) => nn_shared::theme::exported(path),
            Err(reason) => reason,
        };
        self.status.set_message(Some(message));
        self.window.request_redraw();
    }

    /// Runs the prompt's command with the path it holds.
    fn submit_prompt(&mut self) {
        let kind = self.prompt.kind();
        let typed = self.prompt.text().trim().to_string();
        self.prompt.close();
        if kind == PromptKind::GotoLine {
            if let Ok(line) = typed.parse::<usize>() {
                self.tab_mut().editor.goto_line(line.saturating_sub(1));
            }
            self.window.request_redraw();
            return;
        }
        if kind == PromptKind::SplitLines {
            self.line_op(|text| lines::split(text, &typed));
            return;
        }
        if kind == PromptKind::FindInFiles {
            self.find_in_files(&typed);
            return;
        }
        if kind == PromptKind::ReplaceInFiles {
            self.count_for_replace(&typed);
            return;
        }
        if kind == PromptKind::FindInProjects {
            self.find_in_projects(&typed);
            return;
        }
        if kind == PromptKind::ImportNotepad {
            self.import_notepad(&typed);
            return;
        }
        if kind == PromptKind::ExportShortcuts {
            self.export_shortcuts(&typed);
            return;
        }
        // An empty answer writes nothing: it is not a column whose text is
        // empty, it is a prompt the user closed. A text with a `%d` in it is a
        // numbering with words around it, so this answer is a column either way.
        if kind == PromptKind::ColumnText {
            if !typed.is_empty() {
                self.column_insert(&nn_core::Column::text(&typed));
            }
            return;
        }
        if kind == PromptKind::NumberSpec {
            self.column_numbers(&typed);
            return;
        }
        if kind == PromptKind::Run {
            self.run_command(&typed);
            return;
        }
        // The two text prompts answer with a pattern rather than a path, so they
        // are handled before the path is built.
        if kind == PromptKind::FindInResults {
            // The list is narrowed to the rows whose line matches this pattern
            // too. An empty answer leaves it alone: a filter nobody typed is not
            // a filter.
            let typed = typed.trim();
            if typed.is_empty() {
                return;
            }
            let Some(search) = self.find.matcher_for(typed) else {
                self.status
                    .set_message(Some(format!("{typed:?} is not a pattern")));
                self.window.request_redraw();
                return;
            };
            let left = self.results.narrow(&search);
            self.status.set_message(Some(if left == 0 {
                "no result matches that too".to_string()
            } else {
                nn_shared::results::left_noun(left)
            }));
            self.window.request_redraw();
            return;
        }
        if kind == PromptKind::DateTimeFormat {
            // The row edits the pattern; the menu command inserts it. Answering
            // this prompt used to insert as well, which was the only way to set
            // the pattern -- now that the preference holds it, text arriving in
            // the document on the way out of a settings dialog is a surprise.
            self.set_datetime_format(&typed);
            return;
        }
        if kind == PromptKind::SearchEngine {
            if !typed.is_empty() {
                self.settings.search_engine = typed.clone();
                self.settings.save();
            }
            return;
        }
        if kind == PromptKind::HashFile {
            if let Some(hash) = self.pending_hash.take() {
                if !typed.is_empty() {
                    self.hash_file(hash, Path::new(&typed));
                }
            }
            return;
        }
        if kind == PromptKind::MacroChoice {
            self.choose_macro(typed.trim());
            return;
        }
        if kind == PromptKind::MacroRepeat {
            // The first question was answered with something that named no
            // macro, so there is nothing to count: the prompt closed without it.
            if let Some(which) = self.pending_macro.take() {
                self.run_macro_multiple(which, typed.trim());
            }
            return;
        }
        if kind == PromptKind::FindChar {
            // Decimal or `0x` hex, because a code point is written both ways and
            // refusing one of them would be a puzzle rather than a rule.
            let text = typed.trim();
            let code = if let Some(hex) = text.strip_prefix("0x").or(text.strip_prefix("0X")) {
                u32::from_str_radix(hex, 16).ok()
            } else {
                text.parse::<u32>().ok()
            };
            match code {
                Some(code) => self.find_char_in_range(code),
                None => self
                    .status
                    .set_message(Some(format!("{text:?} is not a character code"))),
            }
            return;
        }
        if kind == PromptKind::BackupDirectory {
            // Before the path handling, because an empty answer here is an
            // answer: it puts the built-in location back.
            self.set_backup_directory(&typed);
            return;
        }
        if kind == PromptKind::SessionExtension {
            // Empty is an answer too: it puts the unticked row back.
            self.set_session_ext(&typed);
            return;
        }
        if kind == PromptKind::WorkspaceExtension {
            // The same, on the other extension.
            self.set_workspace_ext(&typed);
            return;
        }
        if kind == PromptKind::LanguageAdditions {
            self.set_language_additions(&typed);
            return;
        }
        if kind == PromptKind::WordCharacters {
            // Empty is an answer too: it puts the default list back.
            self.set_word_chars(&typed);
            return;
        }
        if kind == PromptKind::AutoPairs {
            // Empty is an answer too here, and a different one: nothing closes.
            self.set_auto_pairs(&typed);
            return;
        }
        if kind == PromptKind::EdgeColumns {
            // And here: an empty field is no vertical edge at all.
            self.set_edge_columns(&typed);
            return;
        }
        if kind == PromptKind::MacroDelete {
            self.delete_macro(&typed);
            return;
        }
        if kind == PromptKind::DeleteRunCommand {
            self.delete_run_command(&typed);
            return;
        }
        if kind == PromptKind::ValidateShortcuts {
            if !typed.is_empty() {
                self.validate_shortcuts(Path::new(&typed));
            }
            return;
        }
        let path = PathBuf::from(&typed);
        if path.as_os_str().is_empty() {
            return;
        }
        match kind {
            PromptKind::Open => self.open_path(&path),
            PromptKind::SaveAs => self.save_as_path(&path),
            PromptKind::SaveCopyAs => self.save_copy_as(&path),
            PromptKind::Rename => self.rename_to(&path),
            PromptKind::LoadSession => self.load_session(&path),
            PromptKind::SaveSession => self.write_session_file(&path),
            PromptKind::OpenFolderAsWorkspace => self.adopt_workspace(&path),
            PromptKind::ImportTheme => self.import_theme(&path),
            PromptKind::ImportPlugin => self.import_plugin(&path),
            PromptKind::ImportLanguage => self.import_language(&path),
            PromptKind::ExportLanguage => self.export_language(&path),
            PromptKind::ExportTheme => self.export_theme(&path),
            PromptKind::GotoLine
            | PromptKind::SplitLines
            | PromptKind::FindInFiles
            | PromptKind::ReplaceInFiles
            | PromptKind::FindInProjects
            | PromptKind::ImportNotepad
            | PromptKind::ExportShortcuts
            | PromptKind::ColumnText
            | PromptKind::NumberSpec
            | PromptKind::DateTimeFormat
            | PromptKind::FindInResults
            | PromptKind::SearchEngine
            | PromptKind::HashFile
            | PromptKind::ValidateShortcuts
            | PromptKind::MacroChoice
            | PromptKind::MacroRepeat
            | PromptKind::MacroDelete
            | PromptKind::DeleteRunCommand
            | PromptKind::FindChar
            | PromptKind::BackupDirectory
            | PromptKind::WordCharacters
            | PromptKind::AutoPairs
            | PromptKind::EdgeColumns
            | PromptKind::SessionExtension
            | PromptKind::WorkspaceExtension
            | PromptKind::LanguageAdditions
            | PromptKind::Run => {}
        }
        self.window.request_redraw();
    }

    /// Writes the active document, if it has a path.
    ///
    /// A document with no path is left alone rather than prompting: this is
    /// called from the Run command, and a modal Save As in the middle of running
    /// a command is a surprise, not a service.
    fn save_active(&mut self) {
        if self.tab().editor.doc.path().is_none() {
            return;
        }
        let settings = self.settings.clone();
        self.notify_plugins(Notify::FileBeforeSave);
        match write_tab(self.tab_mut(), &settings) {
            Ok(()) => {
                self.notify_plugins(Notify::FileSaved);
                if let Some(path) = self.tab().editor.doc.path().map(|p| p.to_path_buf()) {
                    self.session.push_recent(&path);
                    self.sync_recent();
                }
                // The clone is holding the text that was just written, so it is
                // no longer unsaved. A save that cleared one pencil and left the
                // other would say the file differs from itself.
                let group = self.tab().group;
                self.clear_group_dirty(group);
                // What was just written is what the next run may offer back.
                self.learn_words();
            }
            Err(err) => {
                // The status bar as well as the console: a window started from a
                // desktop menu has no console to read, and a save that did
                // nothing is the one failure a reader has to be told about -- the
                // tab keeps its pencil, but only if they look at it.
                eprintln!("npp: save failed: {err}");
                let said = format!("{} could not be written: {err}", self.tab().title());
                self.status.set_message(Some(said));
            }
        }
        // The context menu's layout is one of the files this editor opens for
        // editing, so a save is the moment it may have changed.
        self.reload_context_layout();
        self.update_title();
    }

    /// Opens the browser for the Run field's `...`.
    ///
    /// On the document's folder, because the program a reader browses for is
    /// usually the compiler or the formatter beside the file being worked on;
    /// the folder the editor was started in when the document has no path.
    fn browse_for_program(&mut self) {
        let dir = self.tabs[self.active]
            .editor
            .doc
            .path()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        self.browser.open_program(&dir);
        self.window.request_redraw();
    }

    /// Opens the Run prompt, pre-filled with the last command used.
    ///
    /// Pre-filled rather than empty: a command line is usually re-run with one
    /// argument changed, and retyping the whole thing to change one word is the
    /// kind of friction that stops people using the feature.
    fn open_run_prompt(&mut self) {
        let initial = self
            .settings
            .runs
            .commands()
            .last()
            .map(|command| command.command.clone())
            .unwrap_or_default();
        self.prompt.open(PromptKind::Run, &initial);
        self.window.request_redraw();
    }

    /// The facts a command line can refer to, read from the active tab.
    fn run_context(&self) -> RunContext {
        let editor = &self.tabs[self.active].editor;
        let doc = &editor.doc;
        let caret = editor.caret();
        let line = doc.char_to_line(caret);
        let column = caret - doc.line_to_char(line);
        let word = doc.word_at(caret, &self.settings.words()).unwrap_or_default();
        let line_text = doc.line(line);
        let selection = editor.selected_text();
        let program = std::env::current_exe().unwrap_or_default();
        let directory = program
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        RunContext {
            path: doc.path().map(Path::to_path_buf),
            line: line + 1,
            column: column + 1,
            word,
            line_text,
            selection,
            directory,
            program,
        }
    }

    /// Runs a command typed into the prompt, and remembers it.
    fn run_command(&mut self, command: &str) {
        if command.trim().is_empty() {
            return;
        }
        let mut settings = self.settings.clone();
        settings.runs.add(RunCommand::new(command));
        self.prefs.set_settings(settings);
        self.apply_settings();
        self.run_saved(&RunCommand::new(command));
    }

    /// Asks which saved macro to delete, or says there is none to delete.
    ///
    /// Notepad++'s dialog lists the macros and offers both a shortcut and a
    /// delete. The chord half is the Shortcut Mapper's now -- the saved rows are
    /// on its list, which they were not before -- so this row is the other half.
    fn ask_macro_delete(&mut self) {
        let count = self.settings.macros.len();
        if count == 0 {
            self.status
                .set_message(Some("There is no saved macro to delete".to_string()));
            self.window.request_redraw();
            return;
        }
        self.prompt.open(PromptKind::MacroDelete, "");
        self.window.request_redraw();
    }

    /// Asks which saved run command to delete, or says there is none.
    fn ask_run_delete(&mut self) {
        if self.settings.runs.is_empty() {
            self.status.set_message(Some(
                "There is no saved command to delete".to_string(),
            ));
            self.window.request_redraw();
            return;
        }
        self.prompt.open(PromptKind::DeleteRunCommand, "");
        self.window.request_redraw();
    }

    /// Deletes the saved command `typed` names, counted from one.
    fn delete_run_command(&mut self, typed: &str) {
        let Some(number) = typed.trim().parse::<usize>().ok().filter(|n| *n > 0) else {
            self.status
                .set_message(Some("Type the number of a command".to_string()));
            self.window.request_redraw();
            return;
        };
        let mut settings = self.settings.clone();
        if !settings.runs.remove(number - 1) {
            let said = format!("There is no command {number}");
            self.status.set_message(Some(said));
            self.window.request_redraw();
            return;
        }
        // A chord names its row by number, so it goes with the row and the ones
        // above move down, as they do for a macro.
        settings.keymap.remove_saved_run(number - 1);
        self.prefs.set_settings(settings);
        self.apply_settings();
        self.sync_runs();
        let said = format!("Command {number} deleted");
        self.status.set_message(Some(said));
        self.window.request_redraw();
    }

    /// Deletes the macro `typed` names, counted from one as the menu counts.
    fn delete_macro(&mut self, typed: &str) {
        let Some(number) = typed.trim().parse::<usize>().ok().filter(|n| *n > 0) else {
            self.status
                .set_message(Some("Type the number of a macro".to_string()));
            self.window.request_redraw();
            return;
        };
        let mut settings = self.settings.clone();
        if !settings.macros.remove(number - 1) {
            let said = format!("There is no macro {number}");
            self.status.set_message(Some(said));
            self.window.request_redraw();
            return;
        }
        // The rows are numbered commands, so the chord bound to the number goes
        // with it and the ones above move down: `Macro 2` is now what `Macro 3`
        // was, and a chord left on the old number would play a different macro.
        settings.keymap.remove_saved_macro(number - 1);
        self.prefs.set_settings(settings);
        self.apply_settings();
        self.sync_macros();
        let said = format!("Macro {number} deleted");
        self.status.set_message(Some(said));
        self.window.request_redraw();
    }

    /// Runs a saved command, saving the document first when it asks to.
    fn run_saved(&mut self, command: &RunCommand) {
        if command.save_first {
            self.save_active();
        }
        let expanded = nn_core::run::expand(&command.command, &self.run_context());
        // A command line that is nothing but an address is a place to look at
        // rather than a program to start: the shell would answer `not found`,
        // which is true of the shell and not of what the user asked for.
        if let Some(url) = nn_core::run::url_of(&expanded) {
            let said = match nn_core::run::open_url(url) {
                Ok(_) => format!("Open: {url}"),
                Err(error) => format!("Open failed: {error}"),
            };
            self.status.set_message(Some(said));
            self.window.request_redraw();
            return;
        }
        if let Some(missing) = nn_core::run::missing_program(&expanded) {
            self.status
                .set_message(Some(format!("Run: {missing} does not exist")));
            self.window.request_redraw();
            return;
        }
        // Run in the file's directory, so a relative path in the command means
        // what the user sees in the tab rather than where the editor was started.
        let directory = self.tabs[self.active]
            .editor
            .doc
            .path()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf);
        self.running
            .start(&command.command, &expanded, directory.as_deref());
        self.status.set_message(Some(format!("Run: {expanded}")));
        // A macro this build does not know is left as written, and the command
        // is handed to the shell with a `$(CURRNET_LINE)` still in it. Saying
        // which name it was puts the typo where it can be fixed, and `Tab` in the
        // field is where the right name is.
        if let Some(name) = nn_core::run::unknown(&command.command).first() {
            self.status.set_message(Some(format!(
                "Run: no macro $({name}) -- Tab completes the names"
            )));
        }
        self.window.request_redraw();
    }

    /// Steps the font size by `steps` notches, or resets it when `steps` is 0.
    ///
    /// The row in Preferences and the wheel write the same number: the size the
    /// dialog shows is the size the document keeps, and a zoom survives the
    /// restart that a setting survives. The number is pixels at scale 1, which
    /// is what the row says, so a display that asks for 2 draws it twice as big
    /// without the file recording 30 where the reader typed 15.
    ///
    /// "Synchronize Across Views" keeps its meaning: with it on the other pane
    /// is set to the same size, with it off it keeps the size it had.
    fn zoom(&mut self, steps: i32) {
        let before = self.settings.font_size;
        let next = zoomed(before, steps);
        let scale = ui_scale(&self.settings, self.window.scale_factor());
        let drawn = (next * scale).round();
        let font_system = self.renderer.font_system();
        let moved = (next - before).abs() > f32::EPSILON;
        self.settings.font_size = next;
        self.view.set_font_size(font_system, drawn);
        if self.settings.zoom_sync {
            if let Some(other) = &mut self.other {
                other.view.set_font_size(font_system, drawn);
            }
        }
        if moved {
            self.settings.save();
        }
        self.resize_view();
        self.window.request_redraw();
    }

    /// Copies the focused pane's scroll to the other one, when the user asked
    /// for the two to move together.
    ///
    /// Done once per frame rather than at each of the two dozen places that
    /// scroll: the panes are drawn from the state this writes, so a frame is the
    /// natural granularity, and a scroll that happened for a reason this file has
    /// not thought of yet is still followed.
    fn sync_scroll(&mut self) {
        if !(self.settings.sync_scroll_v || self.settings.sync_scroll_h) {
            return;
        }
        let Some(other) = &mut self.other else {
            return;
        };
        let source = &self.tabs[self.active].editor.viewport;
        let target = &mut other.tabs[other.active].editor.viewport;
        if self.settings.sync_scroll_v {
            target.first_line = source.first_line;
            target.top_offset = source.top_offset;
        }
        if self.settings.sync_scroll_h {
            target.scroll_x = source.scroll_x;
        }
    }

    /// Applies a fold command to the active tab.
    fn fold(&mut self, command: FoldCommand) {
        let tab = &mut self.tabs[self.active];
        let caret = tab.editor.caret();
        let doc = &mut tab.editor.doc;
        match command {
            FoldCommand::Toggle => {
                let line = doc.char_to_line(caret);
                doc.toggle_fold(line);
            }
            FoldCommand::All => doc.fold_all(),
            FoldCommand::None => doc.unfold_all(),
        }
        tab.editor.ensure_caret_visible();
        self.window.request_redraw();
    }

    /// Pins the window above every other one, or lets it fall back.
    fn toggle_always_on_top(&mut self) {
        self.always_on_top = !self.always_on_top;
        self.window.set_window_level(if self.always_on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
        self.status.set_message(Some(
            if self.always_on_top {
                "Always on top"
            } else {
                "Normal stacking"
            }
            .to_string(),
        ));
    }

    /// Notepad++'s Post-It: a window that stays on top and shows nothing but the
    /// text.
    ///
    /// The two halves are the whole point of the mode — a note you keep beside
    /// your work has to stay visible and has to be small — so the row sets both
    /// rather than being a third independent toggle. Pressing it again undoes
    /// both, which is what makes it a mode rather than two switches.
    fn post_it(&mut self) {
        let on = !(self.always_on_top && self.chrome.is_distraction_free());
        self.always_on_top = on;
        self.window.set_window_level(if on {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
        self.chrome
            .set_mode(if on { Mode::DistractionFree } else { Mode::Normal });
        self.status.set_message(Some(
            if on {
                "Post-It: always on top, no chrome"
            } else {
                "Normal mode"
            }
            .to_string(),
        ));
        self.window.request_redraw();
    }

    /// Opens the active document in a browser.
    ///
    /// The four rows differ only in which program they try first. A document
    /// that has never been saved has no URL to hand over, so the row says so
    /// rather than opening an empty page.
    fn view_in_browser(&mut self, kind: BrowserKind) {
        let Some(path) = self.tabs[self.active]
            .editor
            .doc
            .path()
            .map(Path::to_path_buf)
        else {
            self.status
                .set_message(Some("Save the file before viewing it in a browser".into()));
            return;
        };
        let url = nn_app::desktop::file_url(&path);
        match nn_app::desktop::open_url_with(kind.command(), &url) {
            Ok(()) => self
                .status
                .set_message(Some(format!("{}: {url}", kind.label()))),
            Err(error) => self
                .status
                .set_message(Some(nn_shared::host::cannot_open_browser(&error))),
        }
    }

    /// Applies a whole set of marks to both panes.
    ///
    /// `self.view` is the pane in front and `self.other` is the one beside it.
    /// Every row that changes a mark ends in [`set_marks`] with both views, which
    /// is what makes it impossible for the two to disagree: the menu tick is read
    /// from the focused view, so a flag written on one side only is a menu that
    /// describes half the window.
    fn apply_marks(&mut self, marks: Marks) {
        set_marks(
            &mut self.view,
            self.other.as_mut().map(|pane| &mut pane.view),
            marks,
        );
    }

    /// Flips one mark and writes the whole set to both panes.
    ///
    /// The set is read from the view in front and written to both, which is what
    /// keeps a split in one state: the row and the two screens agree after every
    /// press, whatever either half was drawing before.
    fn toggle_mark(&mut self, mark: Mark) {
        toggle_mark(
            &mut self.view,
            self.other.as_mut().map(|pane| &mut pane.view),
            mark,
        );
    }

    /// Turns on every mark the Show Symbol submenu has, in both panes.
    ///
    /// "Show All Characters" is a command rather than a fifth independent flag:
    /// Notepad++ treats it as the conjunction of the five above it, and a sixth
    /// flag would let the menu reach a state where "all" is on and one of the
    /// others is off. `Marks::all` is that conjunction, so the row turns the five
    /// on when any of them is off and turns them all off together.
    fn show_all_chars(&mut self) {
        let marks = Marks::of(&self.view).all_characters();
        self.apply_marks(marks);
        self.status.set_message(Some(
            if marks.all() {
                "Showing all characters"
            } else {
                "Hiding the character marks"
            }
            .to_string(),
        ));
    }

    /// Hands the active document to a second process.
    ///
    /// `move_doc` closes the tab here once the other process has it, which is
    /// the difference between "Move to New Instance" and "Open in New Instance".
    /// The tab is only closed when the spawn succeeded: a failed launch that
    /// also closed the document would lose it.
    fn new_instance(&mut self, move_doc: bool) {
        let Ok(exe) = std::env::current_exe() else {
            self.status
                .set_message(Some("Could not find this program's own path".into()));
            return;
        };
        let mut command = std::process::Command::new(exe);
        command.arg("--new-instance");
        let path = self.tabs[self.active]
            .editor
            .doc
            .path()
            .map(Path::to_path_buf);
        if let Some(path) = &path {
            command.arg(path);
        }
        match command.spawn() {
            Ok(_) => {
                self.status
                    .set_message(Some("Started a second instance".into()));
                if move_doc && path.is_some() {
                    self.close_tab();
                }
            }
            Err(error) => self
                .status
                .set_message(Some(format!("Could not start a second instance: {error}"))),
        }
    }

    /// Moves the active tab to `index`, keeping it active.
    fn move_tab_to(&mut self, index: usize) {
        let index = index.min(self.tabs.len().saturating_sub(1));
        if index == self.active {
            return;
        }
        let tab = self.tabs.remove(self.active);
        self.tabs.insert(index, tab);
        self.active = index;
        self.after_tab_change();
    }

    /// Paints the active tab, or clears its paint.
    ///
    /// The colour arrives already resolved: which menu row paints what is
    /// `TabColour::from_menu_index`'s to say, because the terminal paints tabs
    /// from the same six and a second reading of the same row would be a second
    /// answer to which one is yellow.
    fn paint_tab(&mut self, colour: TabColour) {
        self.tabs[self.active].colour = colour;
        self.after_tab_change();
        self.status.set_message(Some(nn_shared::host::tab_colour(colour)));
    }

    /// Folds the selected lines away.
    ///
    /// Notepad++ hides exactly the lines the selection covers. This build's fold
    /// model is block-based — a fold runs from a header to the end of its block —
    /// so the closest reversible equivalent is to collapse every foldable block
    /// the selection touches. Nothing is deleted, and Unfold All brings it back.
    fn hide_lines(&mut self) {
        let tab = &mut self.tabs[self.active];
        let hidden = tab.editor.hide_selected_lines();
        tab.editor.ensure_caret_visible();
        self.status
            .set_message(Some(nn_shared::host::hidden_blocks(hidden)));
        self.window.request_redraw();
    }

    /// Folds or unfolds every block at the caret line's own depth.
    ///
    /// Notepad++'s "Fold Current Level" is about the level the caret sits at, not
    /// about the caret's own block: it is how you collapse every sibling at once
    /// without counting levels from the top.
    fn fold_current_level(&mut self, fold: bool) {
        let tab = &mut self.tabs[self.active];
        let line = tab.editor.doc.char_to_line(tab.editor.caret());
        let depth = tab.editor.doc.fold_depth(line);
        let count = tab.editor.doc.len_lines();
        let mut changed = 0usize;
        for probe in 0..count {
            if tab.editor.doc.fold_depth(probe) != depth {
                continue;
            }
            if fold {
                if tab.editor.doc.is_foldable(probe) && !tab.editor.doc.is_folded(probe) {
                    tab.editor.doc.fold(probe);
                    changed += 1;
                }
            } else if tab.editor.doc.is_folded(probe) {
                tab.editor.doc.unfold(probe);
                changed += 1;
            }
        }
        tab.editor.ensure_caret_visible();
        self.status
            .set_message(Some(nn_shared::host::folded_at_level(
                fold, changed, depth,
            )));
        self.window.request_redraw();
    }

    /// Folds or unfolds to a depth.
    fn fold_to_level(&mut self, level: u16, fold: bool) {
        let tab = &mut self.tabs[self.active];
        if fold {
            tab.editor.doc.fold_to_level(level);
        } else {
            tab.editor.doc.unfold_to_level(level);
        }
        tab.editor.ensure_caret_visible();
        self.status
            .set_message(Some(nn_shared::host::folded_to_level(fold, level)));
        self.window.request_redraw();
    }

    /// Reports the document's counts.
    ///
    /// Notepad++ puts this in a dialog. A dialog for four numbers is a window to
    /// open and close, so the counts go to the status bar and the log instead —
    /// the same information, one press, no dismissal.
    fn summary(&mut self) {
        let tab = &self.tabs[self.active];
        // The list is `nn-shared`'s, so the terminal shows the same rows for
        // the same document rather than a second count of its own.
        let times = match tab.editor.doc.path() {
            Some(path) => nn_shared::summary::Times::of(path),
            None => nn_shared::summary::Times::default(),
        };
        let rows = nn_shared::summary::details(&tab.editor, times);
        let mut lines = vec![self.tr("Summary"), String::new()];
        for (label, value) in rows {
            let label = self.tr(label);
            lines.push(format!("{label}: {value}"));
        }
        self.about.open_sheet(lines);
        self.window.request_redraw();
    }

    /// Turns tail -f on or off for the active tab.
    ///
    /// The reload itself is the existing disk-change path; the flag only decides
    /// whether a change is applied without asking. That is the whole difference
    /// between a file you are editing and a file you are watching.
    fn toggle_monitoring(&mut self) {
        let tab = &mut self.tabs[self.active];
        tab.monitoring = !tab.monitoring;
        let on = tab.monitoring;
        let title = tab.title();
        self.status
            .set_message(Some(nn_shared::host::monitoring_toggled(&title, on)));
    }

    /// Scrolls the active editor so the minimap row under `y` sits at the top.
    /// `row_at` clamps, so dragging past either end parks the view at that end.
    fn minimap_scroll_to(&mut self, y: f64) {
        let total = self.tabs[self.active].editor.doc.visible_line_count();
        let (top, height) = self.view.minimap_rect(total);
        let row = self.view.minimap().row_at(y as f32, top, height, total);
        let line = self.view.line_height().max(1.0);
        let here = self.pane_position(false);
        let to = row as f32 * line;
        let editor = &mut self.tabs[self.active].editor;
        editor.viewport.first_line = row;
        editor.viewport.top_offset = 0.0;
        // A click on the map is a jump across the whole file, and the picture
        // beside it is the only thing that says where the window went: the same
        // glide as a page turn, over the distance it actually covers. A drag
        // retargets it, so the map tracks the pointer instead of stepping.
        if self.settings.animations && self.settings.minimap {
            let now = std::time::Instant::now();
            let stamp = self.tabs[self.active].stamp;
            let duration = self.settings.motion.duration();
            match &mut self.glide {
                Some(glide) if !glide.other && glide.stamp == stamp => glide.glide.retarget(to),
                _ => {
                    self.glide = Some(ScrollGlide {
                        glide: nn_shared::glide::Glide::new_timed(
                            here,
                            to,
                            self.settings.motion,
                            duration,
                            now,
                        ),
                        other: false,
                        stamp,
                    })
                }
            }
            // The view is put back where it was and carried by the frames: the
            // jump above is what the glide is heading for, not what happens.
            self.pane_scroll_to(here, false);
            self.repaint_in(GLIDE_STEP);
        }
        self.window.request_redraw();
    }

    /// Whether a dialog owns the window.
    ///
    /// A modal covers the toolbar, so nothing behind it can be hovered or
    /// right-clicked. The list is spelled out rather than derived from a flag
    /// because each dialog is opened and closed on its own terms, and a single
    /// "modal" boolean would be one more thing to keep in step with them.
    fn modal_open(&self) -> bool {
        self.browser.is_open()
            || self.about.is_open()
            || self.confirm.is_open()
            || self.prefs.is_open()
            || self.print.is_open()
            || self.styles.is_open()
            || self.udl.is_open()
            || self.shortcuts.is_open()
            || self.charset.is_open()
    }

    /// Whether a toolbar label may be shown at all.
    ///
    /// A dropdown covers the toolbar, and a dialog covers the window, so with
    /// either of them up a label would be naming a button the pointer cannot be
    /// touching: the menu row under the pointer is what a click would hit.
    fn tooltips_allowed(&self) -> bool {
        !self.modal_open() && !self.menu.is_open()
    }

    /// Tells the tooltip what the pointer is over.
    ///
    /// Two controls have a tooltip. The toolbar is asked through `tip_at`
    /// rather than `hover_at` because the two answer different questions:
    /// `hover_at` moves the highlight and is only called once the pointer is
    /// known to be on the bar, while the tooltip has to be told about every
    /// position so that leaving the bar clears the label. A tab is asked the
    /// other way round: the strip has no per-tab label, so the label is the
    /// document's own path, which is the one thing a tab title cannot show --
    /// Notepad++ shows the full path of the tab under the pointer for exactly
    /// that reason.
    fn rest_tooltip(&mut self, x: f32, y: f32) {
        let target = if self.toolbar_height() > 0.0 && self.tooltips_allowed() {
            self.toolbar.tip_at(
                x,
                y,
                self.menu_height(),
                self.gpu.config.width as f32,
                self.ui.line_height,
            )
        } else {
            None
        };
        // The path is built here and borrowed for the call, because the tooltip
        // keeps its own copy of the label: a tooltip that borrowed from the
        // document would have to be rebuilt whenever the document moved.
        let mut path: Option<String> = None;
        if target.is_none() && self.tooltips_allowed() {
            if let Some(index) = self.tab_at(x as f64, y as f64) {
                path = self
                    .tabs
                    .get(index)
                    .and_then(|tab| tab_tip(&tab.editor.doc));
            }
        }
        let target = target
            .as_ref()
            .map(|(label, anchor)| (label.as_str(), *anchor))
            .or_else(|| {
                path.as_deref()
                    .map(|label| (label, (x, y + self.ui.line_height)))
            });
        if self.tooltip.rest(target, std::time::Instant::now()) {
            self.window.request_redraw();
        }
    }

    /// Hides the tooltip, if one is showing.
    ///
    /// Called when the pointer leaves the window, when a button is pressed and
    /// when a key is typed: in all three cases the user has moved on, and a
    /// label that outlives the gesture is a label in the way. The pending label
    /// is dropped as well as the shown one, so a click does not bring the
    /// tooltip straight back -- it waits for the pointer to move again.
    fn hide_tooltip(&mut self) {
        let was_open = self.tooltip.is_open();
        self.tooltip.close();
        if was_open {
            self.window.request_redraw();
        }
    }

    /// Closes the About box, putting the pointer back if it was on the link.
    ///
    /// The cursor is restored here rather than left to the next motion event,
    /// because a box dismissed with Escape while the pointer sits on the link
    /// would otherwise leave a hand cursor over a text editor.
    /// Runs the update check and puts the answer up.
    ///
    /// A press is always a fresh question: an answer that said "up to date"
    /// yesterday says nothing about today, and a failure -- no network, no
    /// downloader installed -- is worth retrying by hand. The one thing a press
    /// does not do is start a second thread: a check already in flight answers
    /// the same question.
    fn start_update_check(&mut self) {
        self.update_box = true;
        if !self.updates.busy() {
            self.updates.start_check();
        }
        self.show_update_box();
        self.window.request_redraw();
    }

    /// Reads whatever the update thread has said since the last frame.
    ///
    /// Called from `UserEvent::Update`, which the thread sends after every
    /// message, and from nothing else: a flow that reports nothing has nothing
    /// to redraw, and a box laid out for every 64 KB would spend more time
    /// shaping the percentage than the download spends receiving the bytes.
    fn pump_updates(&mut self) {
        if !self.updates.pump() {
            return;
        }
        // The status line says what happened even when the box was closed: a
        // download that finished after its dialog was dismissed must not finish
        // silently.
        if let Some(line) = self.updates.status() {
            self.status.set_message(Some(line));
        }
        // The automatic check opens nothing unless it has an install to offer,
        // and offers each version once.
        if !self.update_box && self.updates.question().is_some() && !self.updates.offered() {
            self.update_box = true;
            self.updates.mark_offered();
        }
        if self.update_box {
            self.show_update_box();
        }
        self.window.request_redraw();
    }

    /// Puts the updater's box up, whichever of the two dialogs it is.
    ///
    /// A newer version is a question -- Install, or Later -- and everything else
    /// is a sheet with one Close button: what is being checked, what is
    /// downloading, what failed, what is installed.
    ///
    /// Only one of the two is up at a time. Both are centred boxes and both are
    /// this program's, so leaving the other one showing draws two dialogs through
    /// each other: the check's "Checking the release page..." sat under the
    /// question that replaced it, its title across the sentence and its Close
    /// button across Install.
    fn show_update_box(&mut self) {
        if let Some((question, answers)) = self.updates.question() {
            // Asked once. A pump per event would otherwise re-ask the same
            // question every frame, and asking puts the keyboard back on the
            // first answer -- a reader who had tabbed to `Later` would find it
            // moved at the moment they pressed Enter.
            if !self.pending_update {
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
        let mut lines = vec![self.tr("Check for Updates")];
        lines.push(String::new());
        lines.extend(self.updates.body());
        self.about.open_sheet(lines);
    }

    fn close_about(&mut self) {
        self.about.close();
        // The updater draws in this box, so closing it closes that too.
        self.update_box = false;
        self.pending_update = false;
        if self.link_hover {
            self.link_hover = false;
            self.window.set_cursor(CursorIcon::Default);
        }
    }

    fn handle_cursor(&mut self, x: f64, y: f64) {
        if self.dock_drag.is_some() {
            self.drag_dock(x, y);
            return;
        }
        // The About box's link is the only thing in the window that changes the
        // pointer, and it is asked before the early returns below so that a
        // pointer leaving the link while a drag is in progress still puts the
        // arrow back. Everything else in the window is text, where the default
        // arrow is what the platform gives a window that never asks.
        let over_link = self.about.is_open() && self.about.link_hit(x as f32, y as f32, self.ui.line_height);
        if over_link != self.link_hover {
            self.link_hover = over_link;
            self.window.set_cursor(if over_link {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            });
        }

        // Before anything else, because the toolbar's hit test is a pure
        // function of the pointer position. Asking it here means the dwell timer
        // keeps running on the paths that return early -- a drag in progress, an
        // open completion popup -- and a pointer that leaves the bar clears the
        // label without every one of those paths having to remember to.
        self.rest_tooltip(x as f32, y as f32);

        // A selection the pointer picked up follows it, and nothing else does: a
        // carry that passed over the tab strip must not reorder a tab on its way
        // to a destination in the text.
        if let Some((carry, press, active)) = self.drag_carry.clone() {
            let moved = (x - press.0).abs() + (y - press.1).abs() > DRAG_SLOP;
            if active || moved {
                self.drag_carry = Some((carry, press, true));
                let to = self.char_at_window(x as f32, y as f32);
                if self.drag_drop != Some(to) {
                    self.drag_drop = Some(to);
                    self.window.request_redraw();
                }
            }
            return;
        }

        // A press on the floating Search window's title bar drags the window.
        if self.find_dialog.dragging() {
            self.find_dialog.drag_to(x as f32, y as f32);
            self.window.request_redraw();
            return;
        }

        // A press that landed on a tab is followed here rather than by the
        // caret: dragging a tab must not drag out a selection underneath it.
        if let Some((index, press_x, press_y)) = self.tab_press {
            let moved = (x - press_x).abs() + (y - press_y).abs();
            if self.tab_drag.is_none() && moved > TAB_DRAG_SLOP {
                self.tab_drag = Some(index);
                self.window.request_redraw();
            }
            if self.tab_drag.is_some() {
                self.drag_tab_to(x as f32, y as f32);
            }
            return;
        }

        // The character grid is on top of everything, so it is asked first. The
        // hover is only repainted when it moves to a different cell, because a
        // pointer crossing a cell boundary is the only thing that changes the
        // readout.
        if self.charset.is_open() {
            let hovered = self.charset.cell_at(x as f32, y as f32);
            if hovered != self.charset.hover() {
                self.charset.set_hover(hovered);
                self.window.request_redraw();
            }
            return;
        }

        // Dragging the divider resizes the panes and nothing else.
        if self.divider_drag {
            self.drag_divider(x, y);
            return;
        }
        // Dragging on the minimap scrubs the view, like Notepad++.
        if self.minimap_drag {
            self.minimap_scroll_to(y);
            return;
        }
        if self.complete.is_open() {
            self.complete
                .hover(x as f32, y as f32, self.ui.line_height);
        }
        if self.context.is_open() {
            self.context
                .hover(x as f32, y as f32, self.ui.line_height);
            self.window.request_redraw();
        }
        if self.peeker.is_open() {
            self.peeker
                .hover(x as f32, y as f32, self.ui.line_height);
            self.window.request_redraw();
        }
        // A hidden bar cannot be hovered. Without these guards the menu bar's
        // hit test would still claim the top line of text in distraction-free
        // mode, and the toolbar's would claim the line below it.
        if self.menu_height() > 0.0
            && self.menu.hover_at(
                x as f32,
                y as f32,
                self.ui.line_height,
                self.gpu.config.width as f32,
            )
        {
            self.window.request_redraw();
            return;
        }
        let line_height = self.ui.line_height;
        if self.toolbar_height() > 0.0
            && self.toolbar.hover_at(
                x as f32,
                y as f32,
                self.menu_height(),
                self.gpu.config.width as f32,
                line_height,
            )
        {
            self.window.request_redraw();
            return;
        }
        // The strip highlights the tab under the pointer and, on the active tab,
        // whichever of its two buttons the pointer is over. Leaving the strip
        // has to clear the highlight, or the last tab stays lit.
        if self.tab_height() > 0.0 || self.tab_column() > 0.0 {
            if self.tab_bar.hover_at(x as f32, y as f32, line_height) {
                self.window.request_redraw();
                return;
            }
            self.tab_bar.clear_hover();
        }
        if !self.dragging {
            return;
        }
        // A drag is a selection, not a run of clicks. Every motion extends from
        // the anchor the press left behind, so the text between the press and
        // the pointer stays selected; passing the Shift key here instead
        // collapsed the selection on every motion event, which is why dragging
        // never selected anything.
        //
        // Same conversion as the press, so the selection follows the pointer
        // rather than trailing it by the height of the bar.
        // A drag that began as a double or triple click pulls the selection out
        // by the unit it picked. The anchor keeps the end it started from, so
        // dragging back over it shrinks the same selection rather than starting
        // a second one.
        if let Some((unit, (anchor_start, anchor_end))) = self.unit_drag {
            let pos = self.char_at_window(x as f32, y as f32);
            let under = match unit {
                ClickUnit::Word => self.tab().editor.word_range_at(pos),
                ClickUnit::Line => Some(self.tab().editor.line_range_at(pos)),
            };
            if let Some(range) = under {
                let (start, end) = if range.start < anchor_start {
                    (range.start, anchor_end)
                } else {
                    (anchor_start, range.end.max(anchor_end))
                };
                self.tab_mut().editor.select_range(start..end);
            }
            self.window.request_redraw();
            return;
        }
        self.caret_from_window(x as f32, y as f32, true);
        if let Some(anchor) = self.block_anchor {
            let caret = self.tab().editor.caret_point();
            self.tab_mut().editor.select_block(anchor, caret);
        }
        self.window.request_redraw();
    }

    /// The document position under a point in the window.
    ///
    /// One conversion for the press, the drag, the double click and the caret a
    /// Ctrl+click drops, and it goes through the view because that is where the
    /// shaped rows are. `text_point` used to do this by measuring the distance
    /// from an edge and dividing by the character width, which is the same
    /// answer in a monospace left-to-right row and a wrong one everywhere else.
    ///
    /// The two fields are borrowed separately: the view reads the row it shaped
    /// while the editor is asked which row a line starts on.
    /// Finishes a carry the pointer has let go of.
    ///
    /// A carry that never moved is a click: the selection collapses where the
    /// press landed, exactly as pressing there with nothing carried would. A
    /// carry that moved is dropped, copied when `Ctrl` is held -- Notepad++'s
    /// two answers -- and the text that arrived is what the selection covers
    /// afterwards, so the gesture can be repeated.
    fn drop_carry(&mut self) {
        let Some((carry, press, active)) = self.drag_carry.take() else {
            return;
        };
        let to = self.drag_drop.take().unwrap_or(carry.from.start);
        if !active {
            let shift = self.modifiers.shift_key();
            self.caret_from_window(press.0 as f32, press.1 as f32, shift);
        } else {
            let copy = self.modifiers.control_key();
            let before = self.tab().editor.doc.revision();
            let landed = nn_shared::dragtext::land(&mut self.tabs[self.active].editor, &carry, to, copy);
            if landed.wrote() || self.tab().editor.doc.revision() != before {
                self.refresh_brace();
            }
        }
        self.window.request_redraw();
    }

    fn char_at_window(&mut self, x: f32, y: f32) -> usize {
        let view = &self.view;
        let tab = &mut self.tabs[self.active];
        view.char_at(x, y, &mut tab.editor)
    }

    /// Moves the caret to a point in the window, or extends the selection to it.
    ///
    /// The point is read through the shaped row by [`State::char_at_window`], so
    /// the caret lands on the glyph the pointer is over. Extending keeps the
    /// anchor the selection already had, which is what Shift+click means: the
    /// number that moves is the caret's end.
    fn caret_from_window(&mut self, x: f32, y: f32, extend: bool) {
        // A click is a motion too, and the one that stands in the empty space of
        // a short line: the flag is set before the landing is computed.
        self.apply_virtual_space();
        let pos = self.char_at_window(x, y);
        let tab = &mut self.tabs[self.active];
        if extend {
            let anchor = tab.editor.selections.primary().anchor;
            tab.editor.select_range(anchor.min(pos)..anchor.max(pos));
        } else {
            tab.editor.set_caret(pos);
        }
    }
}

/// What this window does when an input method speaks to it.
///
/// The two methods that write go through the window's own: the composition lives
/// in the view and in the window at once, and the commit is
/// [`State::type_text`], the function a typed character takes, so the selections,
/// the undo groups and the highlighter all see a composed word exactly as they
/// see a typed one. The third asks the two questions the platform has to have
/// answered before it may compose at all.
impl Composer for State {
    fn composing(&self) -> bool {
        self.ime_allowed && self.ime_wanted()
    }

    fn show_composition(&mut self, text: Option<String>) {
        State::show_composition(self, text);
    }

    fn type_committed(&mut self, text: &str) {
        State::type_text(self, text);
    }
}

/// What this window does when a command from the shared table is run.
///
/// The two shells answer these through their own operations rather than in the
/// match, so the shared table stays a table of *what happens* and each program
/// decides *where*: here a file dialog is `portal`, a save is the active tab's.
/// Nothing here draws -- [`State::run`] asks for the redraw itself.
///
/// Where a method here has the same name as one of the window's own, the call goes
/// through the type -- `State::toggle_wrap(self)` -- so that no body in this block
/// reads as a call to itself.
impl nn_shared::host::Host for State {
    fn new_document(&mut self) {
        self.new_tab();
    }

    fn open_document(&mut self) {
        self.choose_file(nn_app::portal::Kind::Open);
    }

    fn save_document(&mut self) {
        self.save_active();
    }

    fn save_document_as(&mut self) {
        self.choose_file(nn_app::portal::Kind::Save);
    }

    fn close_document(&mut self) {
        self.close_tab();
    }

    fn close_all_documents(&mut self) {
        self.close_all();
    }

    fn reload_document(&mut self) {
        self.reload();
    }

    fn next_document(&mut self) {
        self.cycle_tab(true);
    }

    fn previous_document(&mut self) {
        self.cycle_tab(false);
    }

    fn open_recent(&mut self, index: usize) {
        if let Some(path) = self.session.recent.get(index).cloned() {
            self.open_path(&path);
        }
    }

    fn clear_recent(&mut self) {
        self.session.recent.clear();
        self.sync_recent();
    }

    fn restore_recent(&mut self) {
        // The newest entry no pane holds. A row that switched to a tab already in
        // front would be a row that did nothing, and the list is newest first, so
        // the first path that is not open is the file the row is named after.
        let next = self
            .session
            .recent
            .iter()
            .find(|path| !self.panes_hold(path))
            .cloned();
        match next {
            Some(path) => self.open_path(&path),
            None => self
                .status
                .set_message(Some("Every recent file is open".to_string())),
        }
    }

    fn open_all_recent(&mut self) {
        let paths: Vec<std::path::PathBuf> = self
            .session
            .recent
            .iter()
            .filter(|path| !self.panes_hold(path))
            .cloned()
            .collect();
        let count = paths.len();
        for path in paths {
            self.open_path(&path);
        }
        let message = match count {
            0 => "Every recent file is open".to_string(),
            1 => "Opened 1 recent file".to_string(),
            n => format!("Opened {n} recent files"),
        };
        self.status.set_message(Some(message));
    }

    fn toggle_wrap(&mut self) {
        State::toggle_wrap(self);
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
        State::rotate_split(self);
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
        self.goto_brace();
    }

    fn select_between_braces(&mut self) {
        self.select_between_braces();
    }

    fn begin_end_select(&mut self) {
        self.begin_end_select();
    }

    fn open_find(&mut self) {
        self.incremental_anchor = None;
        // A word under the selection is the pattern the reader meant: filling
        // the field is what Notepad++ does, and retyping a word you had already
        // highlighted is the sort of small waste that adds up.
        if let Some(query) = self.tab().editor.selection_query() {
            self.find
                .set_field_text(nn_app::findbar::Field::Query, &query);
        }
        self.find.open_find();
        self.mark_long_selection();
        self.find_dialog.set_tab(nn_app::finddialog::Tab::Find);
        self.refresh_find();
    }

    fn open_replace(&mut self) {
        self.incremental_anchor = None;
        if let Some(query) = self.tab().editor.selection_query() {
            self.find
                .set_field_text(nn_app::findbar::Field::Query, &query);
        }
        self.find.open_replace();
        self.mark_long_selection();
        self.find_dialog.set_tab(nn_app::finddialog::Tab::Replace);
        self.refresh_find();
    }

    fn find_next(&mut self) {
        // `step_match` takes "backwards", which is the opposite of what a reader
        // expects a `true` to mean: this is the pair of names that keeps the two
        // shells' spellings from being confused for one another.
        self.step_match(false);
    }

    fn find_previous(&mut self) {
        self.step_match(true);
    }

    fn find_in_files(&mut self) {
        self.prompt.open(PromptKind::FindInFiles, "");
    }

    fn replace_in_files(&mut self) {
        self.prompt.open(PromptKind::ReplaceInFiles, "");
    }

    fn show_search_results(&mut self) {
        self.search_results_window();
    }

    fn next_result(&mut self) {
        self.step_result(true);
    }

    fn previous_result(&mut self) {
        self.step_result(false);
    }

    fn copy_result(&mut self) {
        State::copy_result(self);
    }

    fn copy_all_results(&mut self) {
        State::copy_all_results(self);
    }

    fn find_in_results(&mut self) {
        State::find_in_results(self);
    }

    fn replace_result(&mut self) {
        State::replace_result(self);
    }

    fn toggle_function_list(&mut self) {
        State::toggle_function_list(self);
    }

    fn toggle_folder_workspace(&mut self) {
        State::toggle_folder_workspace(self);
    }

    fn open_folder_as_workspace(&mut self) {
        self.prompt.open(PromptKind::OpenFolderAsWorkspace, "");
    }

    fn open_completion(&mut self, mode: CompletionMode) {
        self.open_completion_in(mode);
    }

    fn toggle_parameter_hint(&mut self) {
        if self.param_hint.is_open() {
            self.param_hint.close();
        } else {
            self.follow_param_hint();
        }
    }

    fn next_parameter(&mut self) {
        self.param_hint.move_selection(1);
    }

    fn previous_parameter(&mut self) {
        self.param_hint.move_selection(-1);
    }

    fn toggle_recording(&mut self) {
        State::toggle_recording(self);
    }

    fn stop_recording(&mut self) {
        State::stop_recording(self);
    }

    fn play_macro(&mut self) {
        State::play_macro(self);
    }

    fn ask_macro_repeat(&mut self) {
        // Two questions, because the reference's dialog asks two: which macro,
        // then how often. The field opens on `0`, the recording: a person who
        // wants one plays it once from the row above.
        self.pending_macro = None;
        self.prompt.open(PromptKind::MacroChoice, "0");
    }

    fn toggle_bookmark(&mut self) {
        State::toggle_bookmark(self);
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
        State::bookmark_lines(self, command);
    }

    fn open_preferences(&mut self) {
        self.open_prefs();
    }

    fn open_styles(&mut self) {
        State::open_styles(self);
    }

    fn toggle_playground(&mut self) {
        State::toggle_playground(self);
    }

    fn open_plugin_manager(&mut self) {
        State::open_plugin_manager(self);
    }

    fn reload_plugins(&mut self) {
        State::reload_plugins(self);
    }

    fn run_plugin(&mut self, plugin: usize, command: usize) {
        State::run_plugin(self, plugin, command);
    }

    fn undo(&mut self) {
        self.after_edit(|ed| {
            ed.undo();
        });
    }

    fn redo(&mut self) {
        self.after_edit(|ed| {
            ed.redo();
        });
    }

    fn select_all(&mut self) {
        self.after_edit(|ed| ed.select_all());
    }

    fn select_line(&mut self) {
        self.after_edit(|ed| ed.select_line());
    }

    fn duplicate_line(&mut self) {
        self.after_edit(|ed| {
            ed.duplicate_lines();
        });
    }

    fn move_line_up(&mut self) {
        self.after_edit(|ed| {
            ed.move_lines(true);
        });
    }

    fn move_line_down(&mut self) {
        self.after_edit(|ed| {
            ed.move_lines(false);
        });
    }

    fn delete_line(&mut self) {
        self.after_edit(|ed| {
            ed.delete_lines();
        });
    }

    fn go_to_line(&mut self) {
        self.goto_line_prompt();
    }

    fn toggle_read_only(&mut self) {
        State::toggle_read_only(self);
    }

    fn set_read_only(&mut self, scope: ReadScope, read_only: bool) {
        State::set_read_only(self, scope, read_only);
    }

    fn toggle_monitoring(&mut self) {
        State::toggle_monitoring(self);
    }

    fn document_list(&mut self) {
        // The panel, not the caret's list: `View > Document List` opens the
        // docked grid, and `Window > Windows...` keeps the menu at the caret.
        self.docs.set_view(
            self.settings.doc_list_columns.clone(),
            self.settings.doc_list_sort,
        );
        let rows = self.document_rows();
        self.docs.refresh(rows);
        self.docs.toggle();
        if self.docs.is_open() {
            self.results.close();
            self.history.close();
        }
        self.window.request_redraw();
    }

    fn windows_list(&mut self) {
        State::windows_list(self);
    }



    fn focus_document(&mut self, index: usize) {
        State::focus_tab(self, index);
    }

    fn goto_tab(&mut self, at: TabAt) {
        let index = match at {
            TabAt::Index(index) => index,
            TabAt::First => 0,
            TabAt::Last => self.tabs.len().saturating_sub(1),
        };
        self.switch_tab(index);
    }

    fn move_tab(&mut self, to: TabMove) {
        self.notify_plugins(Notify::DocOrderChanged);
        let last = self.tabs.len().saturating_sub(1);
        match to {
            TabMove::Start => self.move_tab_to(0),
            TabMove::End => self.move_tab_to(last),
            TabMove::Forward => {
                if self.active < last {
                    self.move_tab_to(self.active + 1);
                }
            }
            TabMove::Backward => {
                if self.active > 0 {
                    self.move_tab_to(self.active - 1);
                }
            }
        }
    }

    fn colour_tab(&mut self, colour: TabColour) {
        self.paint_tab(colour);
    }

    fn sort_windows(&mut self, sort: WindowSort) {
        State::sort_windows(self, sort);
    }

    fn recent_document(&mut self) {
        self.cycle_tab(false);
    }

    fn fold_all(&mut self) {
        self.fold(FoldCommand::All);
    }

    fn unfold_all(&mut self) {
        self.fold(FoldCommand::None);
    }

    fn toggle_fold(&mut self) {
        self.fold(FoldCommand::Toggle);
    }

    fn fold_current_level(&mut self, fold: bool) {
        State::fold_current_level(self, fold);
    }

    fn fold_to_level(&mut self, level: u16, fold: bool) {
        State::fold_to_level(self, level, fold);
    }

    fn hide_lines(&mut self) {
        State::hide_lines(self);
    }

    fn set_eol(&mut self, eol: EolMode) {
        State::set_eol(self, eol);
    }

    fn reinterpret(&mut self, encoding: Encoding) {
        State::reinterpret(self, encoding);
    }

    fn convert_encoding(&mut self, encoding: Encoding) {
        State::convert_encoding(self, encoding);
    }

    fn save_all(&mut self) {
        State::save_all(self);
    }

    fn pin_tab(&mut self) {
        State::pin_tab(self);
    }

    fn close_tabs(&mut self, keep: KeepTabs) {
        // The two predicates that read a tab are collected first: the closure is
        // handed to a method that borrows the tabs mutably.
        let active = self.active;
        let pinned: Vec<bool> = self.tabs.iter().map(|tab| tab.pinned).collect();
        let dirty: Vec<bool> = self
            .tabs
            .iter()
            .map(|tab| tab.editor.doc.is_dirty())
            .collect();
        State::close_tabs_where(self, |index| match keep {
            KeepTabs::ActiveOnly => index == active,
            KeepTabs::FromActive => index >= active,
            KeepTabs::UpToActive => index <= active,
            KeepTabs::Pinned => pinned.get(index).copied().unwrap_or(false),
            KeepTabs::Dirty => dirty.get(index).copied().unwrap_or(false),
        });
    }

    fn about(&mut self) {
        // The manual's Easter egg: a selection naming one of the quotes types it
        // in a new tab instead of opening the box. `noEasterEggs.xml` turns this
        // half off, and the switches on the command line stay on either way.
        if let Some(request) = self.selected_quote() {
            self.type_quote(&request);
            return;
        }
        self.about.open();
    }

    fn check_for_updates(&mut self) {
        self.start_update_check();
    }


    fn text_command(&mut self, action: Action) {
        self.run_text_command(action);
    }

    fn motion(&mut self, step: nn_shared::motions::Step) {
        // The five rows that move the view are the window's own: the scroll
        // position is the editor's viewport, and the two distances and the
        // centre are the three things a shell still has to do after the shared
        // arithmetic has said what they are.
        let rows = self.tab().editor.viewport.full_line_count();
        match nn_shared::motions::apply(&mut self.tab_mut().editor, step, rows) {
            // The motion has already run, so the edit hook is asked for its
            // second half only: re-lex from the line the change touched.
            nn_shared::motions::Effect::Done => self.after_edit(|_| {}),
            nn_shared::motions::Effect::Nothing => {}
            nn_shared::motions::Effect::Scroll(lines) => {
                self.tab_mut().editor.scroll_lines(lines);
            }
            nn_shared::motions::Effect::Centre => {
                let caret = self.tab().editor.caret_line();
                self.tab_mut().editor.viewport.first_line = nn_shared::motions::centred(rows, caret);
            }
        }
    }

    /// Runs a command the shared table leaves to the window.
    ///
    /// What arrives here is what `nn_shared::host` names and does not answer: the
    /// dialogs, the view's arrangements, the panels, the rows only this program
    /// has. That table is total, so a command added to the enum breaks the build
    /// there rather than landing here unanswered, and the arm at the end of this
    /// match is what lets it stay shorter than the enum without pretending to be
    /// exhaustive a second time.
    fn own(&mut self, action: Action) {
        match action {
            // A View row that moves one panel to the next edge. The dock is a
            // value in the settings file, so the row is a write and a redraw:
            // the frame after it draws the panel where it now lives.
            Action::DockCycle(panel) => {
                self.settings.dock.cycle(panel);
                self.settings.save();
                let edge = self.settings.dock.edge(panel);
                self.status.set_message(Some(format!(
                    "{}: {}",
                    panel.label(),
                    if edge.is_docked() {
                        edge.label()
                    } else {
                        "Floating"
                    }
                )));
                self.update_dock();
                self.window.request_redraw();
            }
            Action::FindInProjects => {
                self.prompt.open(PromptKind::FindInProjects, "");
                self.window.request_redraw();
            }
            Action::SplitLines => {
                // The delimiter is the question this row asks, so it cannot be
                // routed to the table until the user has answered: the prompt's
                // answer handler calls the same `split_lines` the API does.
                self.prompt.open(PromptKind::SplitLines, ",");
                self.window.request_redraw();
            }
            Action::ProjectPanel(index) => self.toggle_project_panel(index),
            Action::AddProjectRoot => self.add_project_root(),
            Action::RefreshFolder => self.refresh_workspace(),
            Action::DocumentPeeker => self.open_peeker(),
            Action::Cut => {
                let text = self.copy_source();
                self.copy_to_clipboard(text);
                self.after_edit(|ed| {
                    ed.delete_all_selections();
                });
            }
            Action::Copy => {
                let text = self.copy_source();
                self.copy_to_clipboard(text);
            }
            Action::Paste => {
                let pasted = self
                    .clipboard
                    .as_mut()
                    .and_then(|c| c.get_text().ok())
                    .unwrap_or_default();
                if !pasted.is_empty() {
                    self.after_edit(|ed| ed.insert(&pasted));
                }
            }
            Action::Delete => self.edit(Step::DeleteSelection, |ed| {
                ed.delete_selection();
            }),
            Action::IncrementalSearch => self.open_incremental_search(),
            Action::ZoomIn => self.zoom(1),
            Action::ZoomOut => self.zoom(-1),
            Action::ZoomReset => self.zoom(0),
            Action::ToggleMinimap => self.toggle_minimap(),
            Action::ToggleToolbar => {
                let mut settings = self.settings.clone();
                settings.toolbar = !settings.toolbar;
                self.prefs.set_settings(settings);
                self.apply_settings();
            }
            Action::Run => self.open_run_prompt(),
            Action::RunSaved(index) => {
                if let Some(command) = self.settings.runs.get(index).cloned() {
                    self.run_saved(&command);
                }
            }
            Action::ToggleTheme => self.toggle_theme(),
            Action::Theme(index) => self.choose_theme_row(index),
            Action::InterfaceLanguage(index) => self.choose_interface_language(index),
            Action::ImportNotepad => self.import_prompt(),
            Action::Language(index) => self.set_language(Language::Udl(index)),
            Action::LanguagePlain => self.set_language(Language::Plain),
            Action::LanguageBuiltIn(index) => self.set_language(Language::Spec(index)),
            Action::LanguagePlugin(slot) => self.set_language(Language::Plugin(slot)),
            // The placeholder row in an empty Plugins menu.
            Action::NoOp => {}
            Action::ShortcutMapper => {
                self.open_shortcuts();
                self.window.request_redraw();
            }
            Action::ImportPlugin => {
                self.prompt.open(PromptKind::ImportPlugin, "");
                self.window.request_redraw();
            }
            Action::ImportTheme => {
                self.prompt.open(PromptKind::ImportTheme, "");
                self.window.request_redraw();
            }
            Action::ImportLanguage => {
                self.prompt.open(PromptKind::ImportLanguage, "");
                self.window.request_redraw();
            }
            Action::ExportLanguage => {
                self.prompt.open(PromptKind::ExportLanguage, "");
                self.window.request_redraw();
            }
            Action::ExportTheme => {
                self.prompt.open(PromptKind::ExportTheme, "");
                self.window.request_redraw();
            }
            Action::EditContextMenu => self.edit_context_menu(),
            Action::DefineLanguage => self.open_udl_dialog(),
            Action::OpenUdlFolder => self.open_udl_folder(),
            Action::OpenFunctionListFolder => self.open_function_list_folder(),
            Action::UdlCollection => {
                nn_app::desktop::open_url("https://github.com/notepad-plus-plus/userDefinedLanguages")
                    .ok();
            }
            Action::ExportShortcuts => self.export_prompt(),
            Action::Print => self.open_print_preview(),
            Action::PrintNow => {
                self.print_now();
            }
            Action::TabColour => self.cycle_tab_colour(),
            Action::CopyPath => self.copy_path(),
            Action::OpenContainingFolder => self.open_containing_folder(),
            Action::OpenInDefaultViewer => self.open_in_default_viewer(),
            Action::SaveCopyAs => {
                let initial = self
                    .tab()
                    .editor
                    .doc
                    .path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.prompt.open(PromptKind::SaveCopyAs, &initial);
                self.window.request_redraw();
            }
            Action::Rename => {
                let initial = self
                    .tab()
                    .editor
                    .doc
                    .path()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.prompt.open(PromptKind::Rename, &initial);
                self.window.request_redraw();
            }
            // The predicate is read off a snapshot rather than off `self`, because
            // `close_tabs_where` needs `self` mutably while it asks.
            Action::MoveToTrash => self.move_to_trash(),
            Action::LoadSession => {
                let initial = nn_app::paths::config_file("session.txt")
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.prompt.open(PromptKind::LoadSession, &initial);
                self.window.request_redraw();
            }
            Action::SaveSession => {
                let initial = nn_app::paths::config_file("session.txt")
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.prompt.open(PromptKind::SaveSession, &initial);
                self.window.request_redraw();
            }
            Action::OpenContainingFolderCmd => self.open_terminal_here(None),
            Action::OpenContainingFolderPowerShell => self.open_terminal_here(Some("pwsh")),
            Action::InsertDateTime => {
                let stamp = nn_core::local_stamp(nn_core::now_secs());
                self.after_edit(|ed| ed.insert(&stamp));
            }
            Action::ColumnEditor => {
                self.prompt.open(PromptKind::ColumnText, "");
                self.window.request_redraw();
            }
            // `1 1 dec 0` is the prompt's own prefill, so the grammar is on
            // screen rather than in a manual: first, step, format, digits.
            Action::InsertNumber => {
                let spec = nn_core::Numbering::default().describe();
                self.prompt.open(PromptKind::NumberSpec, &spec);
                self.window.request_redraw();
            }
            Action::CharPanel => self.toggle_char_panel(),
            Action::AddCaretAbove => self.grow_caret(true),
            Action::AddCaretBelow => self.grow_caret(false),
            Action::RemoveCaretAbove => self.shrink_caret(true),
            Action::RemoveCaretBelow => self.shrink_caret(false),
            Action::FullScreen => self.toggle_full_screen(),
            Action::DistractionFree => self.toggle_distraction_free(),
            Action::ChangeHistory => self.toggle_change_history(),
            Action::TabLayout => self.cycle_tab_layout(),
            Action::BeginEndSelectColumn => self.begin_end_select_column(),
            // The two fixed stamps and the reader's own, from the rows that
            // decide them: the order box is read here rather than in the
            // pattern, because the terminal writes the same two strings.
            Action::InsertDateTimeShort => {
                let pattern = nn_shared::stamp::short(self.settings.datetime_reverse);
                self.insert_datetime(pattern);
            }
            Action::InsertDateTimeLong => {
                let pattern = nn_shared::stamp::long(self.settings.datetime_reverse);
                self.insert_datetime(pattern);
            }
            Action::InsertDateTimeCustom => {
                let pattern = self.settings.datetime_pattern().to_string();
                self.insert_datetime(&pattern);
            }
            Action::CopyFilename => self.copy_path_part(false),
            Action::CopyDirPath => self.copy_path_part(true),
            Action::CopyAllFilenames => self.copy_all_paths(false),
            Action::CopyAllFilePaths => self.copy_all_paths(true),
            Action::InsertBlankAbove => self.insert_blank_line(true),
            Action::InsertBlankBelow => self.insert_blank_line(false),
            Action::OpenSelectedFile => self.open_selected(false),
            Action::OpenSelectedFolder => self.open_selected(true),
            Action::RedactSelection => self.redact_selection(),
            Action::SearchOnInternet => self.search_on_internet(),
            Action::ChangeSearchEngine => {
                let engine = self.settings.search_engine.clone();
                self.prompt.open(PromptKind::SearchEngine, &engine);
            }
            Action::MultiSelectAll(mode) => self.multi_select(mode, MultiCommand::All),
            Action::MultiSelectNext(mode) => self.multi_select(mode, MultiCommand::Next),
            Action::MultiSelectSkip => self.multi_select(
                MatchMode {
                    match_case: true,
                    whole_word: false,
                },
                MultiCommand::Skip,
            ),
            Action::MultiSelectUndo => self.multi_select(
                MatchMode {
                    match_case: true,
                    whole_word: false,
                },
                MultiCommand::Undo,
            ),
            Action::ColumnMode => {
                self.column_mode = !self.column_mode;
                self.status.set_message(Some(
                    if self.column_mode {
                        "Column mode on"
                    } else {
                        "Column mode off"
                    }
                    .to_string(),
                ));
            }
            Action::ClipboardHistory => self.show_clipboard_history(),
            Action::PasteClipboard(index) => {
                if let Some(text) = self.clipboard_history.get(index).map(str::to_string) {
                    self.after_edit(|ed| ed.insert(&text));
                }
            }
            Action::FindAll => self.find_all_in_document(),
            Action::FindAllOpened => self.find_all_in_opened_documents(),
            Action::CopyResult => self.copy_result(),
            Action::CopyAllResults => self.copy_all_results(),
            Action::FindInResults => self.find_in_results(),
            Action::ReplaceResult => self.replace_result(),
            Action::SelectAndFindNext => self.select_and_find(true),
            Action::SelectAndFindPrev => self.select_and_find(false),
            Action::VolatileFindNext => self.volatile_find(true),
            Action::VolatileFindPrev => self.volatile_find(false),
            Action::Mark => self.mark_dialog(),
            Action::ChangeNext => self.step_change(true),
            Action::ChangePrev => self.step_change(false),
            Action::ClearChangeHistory => {
                self.tab_mut().editor.clear_history();
                self.refresh_history();
                self.status
                    .set_message(Some("Change history cleared".into()));
            }
            Action::StyleAll(style) => self.style_all(style),
            Action::StyleOne(style) => self.style_one(style),
            Action::ClearStyle(style) => self.clear_style(Some(style)),
            Action::ClearAllStyles => self.clear_style(None),
            Action::JumpUp(style) => self.jump_mark(style, false),
            Action::JumpDown(style) => self.jump_mark(style, true),
            Action::CopyStyled(style) => self.copy_styled(style),
            Action::FindCharInRange => {
                self.prompt.open(PromptKind::FindChar, "");
            }
            // The manual's Generate dialog: a field to type in and the digest
            // under it, rather than a digest of the whole buffer and nothing to
            // edit. An empty field is still the document, so the press that used
            // to hash the buffer and stop still does.
            Action::HashGenerate(hash) => self.open_hash_dialog(hash),
            Action::HashToClipboard(hash) => self.hash_selection(hash),
            Action::HashFromFile(hash) => {
                self.pending_hash = Some(hash);
                self.prompt.open(PromptKind::HashFile, "");
            }
            Action::OpenPluginsFolder => self.open_plugins_folder(),
            Action::ValidateShortcuts => {
                self.prompt.open(PromptKind::ValidateShortcuts, "");
            }
            Action::SaveMacro => self.save_macro(),
            Action::DeleteMacro => self.ask_macro_delete(),
            Action::DeleteRunCommand => self.ask_run_delete(),
            Action::PlaySavedMacro(index) => self.play_saved_macro(index),
            Action::FocusTab(index) => self.focus_tab(index),
            Action::CommandLineArgs => self.command_line_args(),
            Action::DebugInfo => self.debug_info(),
            // The five page rows ask one table which address they open, because
            // the terminal asks the same table and a second copy of it here
            // would be a second copy to get wrong.
            action @ (Action::HomePage
            | Action::ProjectPage
            | Action::OnlineManual
            | Action::Forum
            | Action::License) => {
                if let Some(url) = nn_shared::links::page_of(action) {
                    self.open_page(url);
                }
            }
            // The five Show Symbol rows. Each one flips its own mark and writes
            // the whole set to both panes, because the tick beside the row is read
            // from the view in front and must describe the window: a split whose
            // two halves disagreed would make the tick a lie about half of it.
            Action::ShowWhitespace => self.toggle_mark(Mark::Whitespace),
            Action::ShowEol => self.toggle_mark(Mark::Eol),
            Action::ShowIndentGuides => self.toggle_mark(Mark::IndentGuides),
            Action::MarkAll => self.mark_all(),
            Action::AlwaysOnTop => self.toggle_always_on_top(),
            Action::PostIt => self.post_it(),
            Action::ViewInBrowser(kind) => self.view_in_browser(kind),
            Action::ShowNonPrinting => self.toggle_mark(Mark::NonPrinting),
            Action::ShowControlChars => self.toggle_mark(Mark::ControlChars),
            Action::ShowAllChars => self.show_all_chars(),
            // Notepad++'s two Text Direction rows. The direction belongs to the
            // document, so these set it rather than toggling the program: a
            // Hebrew file and a Latin one in the same window each keep their own.
            Action::TextDirectionRtl => self.set_direction(TextDirection::Rtl),
            Action::TextDirectionLtr => self.set_direction(TextDirection::Ltr),
            Action::ShowWrapSymbol => {
                let on = !self.view.show_wrap_symbol();
                self.view.set_show_wrap_symbol(on);
            }
            Action::ZoomSync => {
                self.settings.zoom_sync = !self.settings.zoom_sync;
                self.settings.save();
                self.status.set_message(Some(
                    if self.settings.zoom_sync {
                        "Zoom: synchronized across views"
                    } else {
                        "Zoom: this view only"
                    }
                    .to_string(),
                ));
            }
            Action::MoveToNewInstance => self.new_instance(true),
            Action::OpenInNewInstance => self.new_instance(false),
            Action::Summary => self.summary(),
            Action::DocumentMap => self.toggle_minimap(),
            // The two rows sat in the View menu with nothing behind them: the
            // panel was a press that did nothing, which is how they were found
            // -- a screenshot of the menu and a click on the row, and no panel.
            Action::DocumentList => self.document_list(),
            Action::ToggleFunctionList => self.toggle_function_list(),
            Action::SyncScrollV => {
                self.settings.sync_scroll_v = !self.settings.sync_scroll_v;
                self.settings.save();
                self.status.set_message(Some(
                    if self.settings.sync_scroll_v {
                        "Vertical scrolling: synchronized"
                    } else {
                        "Vertical scrolling: independent"
                    }
                    .to_string(),
                ));
            }
            Action::ForgetLearnedWords => self.forget_learned_words(),
            Action::CompletionFromFile => self.open_completion_in(CompletionMode::Api),
            Action::CopyBinary => self.copy_binary(false),
            Action::CutBinary => self.copy_binary(true),
            Action::PasteBinary => self.paste_binary(),
            Action::PasteHtml => self.paste_html(),
            Action::SyncScrollH => {
                self.settings.sync_scroll_h = !self.settings.sync_scroll_h;
                self.settings.save();
                self.status.set_message(Some(
                    if self.settings.sync_scroll_h {
                        "Horizontal scrolling: synchronized"
                    } else {
                        "Horizontal scrolling: independent"
                    }
                    .to_string(),
                ));
            }
            _ => {}
        }
        self.window.request_redraw();
    }

    fn quit(&mut self) {
        // A plugin's last chance to write something down.
        self.notify_plugins(Notify::Shutdown);
        // The snapshot goes first, for the reason a window close takes one:
        // leaving through the menu is not a decision to throw unsaved work away.
        // Without this, an exit made within the autosave interval cost the last
        // few seconds of typing, and a buffer edited and closed quickly was gone
        // for good.
        let kept = self.snapshot_now();
        if !self.may_leave(kept) {
            return;
        }
        // The session is written before the process goes, as it always was: the
        // next start reopens the tabs this one had.
        self.save_session();
        std::process::exit(0);
    }
}

/// What the event loop carries besides window events.
///
/// Four sources: accessibility, the thread a portal file dialog blocks on, the
/// thread that follows the desktop's colour scheme, and the single-instance
/// bus's own thread, which has nothing to say beyond "look at the mailbox".
enum UserEvent {
    A11y(accesskit_winit::Event),
    /// A file or an API call arrived on the bus.
    ///
    /// The queue and the answer to it are read in `about_to_wait`, which only
    /// runs when the loop is awake: an idle window with a clean buffer has no
    /// timer and nothing to draw, so without this the file would open when the
    /// pointer next moved over the window. The variant carries nothing because
    /// the work is already queued; it is the knock, not the delivery.
    Arrived,
    /// The desktop changed its colour scheme.
    Scheme(nn_app::portal::Scheme),
    /// The update thread has something to report.
    ///
    /// It carries nothing because the report is already in the flow's channel:
    /// this is the knock that wakes a loop which is otherwise asleep until the
    /// pointer moves, not the answer itself.
    Update,
    /// A file dialog finished.
    ///
    /// The kind travels with the outcome because the answer alone does not say
    /// what to do with it: a chosen path is opened for `Open` and written to for
    /// `Save`.
    Portal {
        kind: nn_app::portal::Kind,
        outcome: nn_app::portal::Outcome,
    },
    /// One REST request, waiting for the window to answer it.
    ///
    /// The listener runs on its own thread and the editor state lives on this
    /// one, so the request travels in and the answer travels back: the sender is
    /// the connection's end of that conversation, and it outlives the frame
    /// because the HTTP thread is still waiting on it.
    Rest {
        call: nn_app::api::Call,
        answer: std::sync::mpsc::Sender<serde_json::Value>,
    },
}

impl From<accesskit_winit::Event> for UserEvent {
    fn from(event: accesskit_winit::Event) -> Self {
        UserEvent::A11y(event)
    }
}

/// What an answer to a question box asks for.
///
/// The box hands back the index of the button that was pressed, and the words
/// behind those buttons live in [`nn_shared::host::CLOSE_ANSWERS`], so the
/// meaning of each index is spelled out once here rather than matched on
/// wherever an answer arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseAnswer {
    /// Write the document, then close it.
    Save,
    /// Close it without writing.
    Discard,
    /// Leave it open: Cancel, and anything the box cannot name.
    Stay,
}

/// What the `index`th button of the close question asks for.
///
/// The unknown index is [`CloseAnswer::Stay`] on purpose: the box is built from
/// a constant list today, and a future question with fewer buttons must not be
/// able to close a document by falling off the end of this match.
fn close_answer(index: usize) -> CloseAnswer {
    match index {
        0 => CloseAnswer::Save,
        1 => CloseAnswer::Discard,
        _ => CloseAnswer::Stay,
    }
}

/// The winit application.
struct App {
    state: Option<State>,
    args: nn_app::cli::Args,
    /// The installed fonts, being scanned and measured on another thread.
    ///
    /// Started once the process has decided it is going to open a window, and
    /// joined when the renderer is built: the scan and the first shaping are
    /// pure CPU and cost about as much as opening the graphics device, so the
    /// two waits run together rather than one after the other. Measuring the
    /// column width there is what keeps the first shaping off the critical
    /// path.
    fonts: Option<std::thread::JoinHandle<LoadedFonts>>,
    /// Where accessibility events are delivered.
    ///
    /// Held here rather than in `State` because the adapter has to exist before
    /// the window is first shown, which is before `State` is built.
    proxy: EventLoopProxy<UserEvent>,
    /// The bus name this process owns, held here until the window exists.
    ///
    /// `resumed` is where the window is created, and the server has to be
    /// acquired before the event loop starts -- otherwise a second launch in
    /// the gap between `main` and the first frame would find no owner and start
    /// a second editor.
    server: Option<nn_app::single::Server>,
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Neko++")
            .with_inner_size(winit::dpi::LogicalSize::new(1100.0, 750.0))
            // The same kitten the desktop entry and the packages carry, so the
            // taskbar and the launcher agree on what this program is.
            .with_window_icon(nn_app::window_icon())
            // The window class is the desktop's handle on this program: the
            // taskbar icon, the desktop entry's `StartupWMClass` and the window
            // manager's rules all match on it. Left to the toolkit it is the
            // name the binary was invoked by, so a launcher symlink called `nn`
            // would arrive as a second, icon-less application. Pinned here so
            // every name the binary answers to is one window class.
            .with_name("npp", "npp")
            // The accessibility adapter refuses to attach to a window that is
            // already visible, so the window is created hidden and shown once
            // the adapter exists. The gap is one call wide and nothing is drawn
            // in it.
            .with_visible(false);
        // A launcher that opens a file -- a right click in the file manager, a
        // desktop entry, `xdg-open` -- hands the process a startup token in the
        // environment. Attaching it is what tells the window manager the launch
        // was the user's doing: without it the new window is not given the
        // focus until it is clicked, and the launcher keeps its spinner running
        // until the startup notification times out. Both of those are the
        // "slow and no cursor" a right click used to feel like.
        let token = event_loop.read_token_from_env();
        // Unset before anything here can spawn a child: an inherited token makes
        // the child ask for the focus its parent already took.
        winit::platform::startup_notify::reset_activation_token_env();
        let attrs = match token {
            Some(token) => attrs.with_activation_token(token),
            None => attrs,
        };
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        // The GPU is opened here rather than inside `State::new` so a machine
        // with no usable adapter gets a message and an exit code instead of a
        // panic from the middle of a constructor.
        let gpu = match Gpu::new(window.clone(), self.args.software) {
            Ok(gpu) => gpu,
            Err(err) => {
                eprintln!("npp: {err}");
                std::process::exit(1);
            }
        };
        let a11y = accesskit_winit::Adapter::with_event_loop_proxy(
            event_loop,
            &window,
            self.proxy.clone(),
        );
        window.set_visible(true);
        let fonts = self.fonts.take();
        let mut state = State::new(window, gpu, a11y, self.proxy.clone(), &self.args, fonts);
        state.server = self.server.take();
        state.apply_args(&self.args);
        // Where the translations came from, said once, before the first frame:
        // the one place a missing language can be explained.
        state.report_localizations();
        // The automatic check: once a day, and only by a copy that can install
        // what it finds. It runs while the window is already usable -- the
        // answer arrives as an event -- because a start-up that waited for the
        // network would be a start-up that hangs when the network does.
        if state.updates.may_check() {
            state.updates.start_check();
        }
        // `-quickPrint`, and the `/p` a notepad replacement hands over, prints
        // the document in front and leaves. A failure keeps the window open with
        // the sentence in the status bar: exiting on it would throw away the only
        // thing that says why nothing came out of the printer.
        if self.args.quick_print && state.print_now() {
            // Through the trait, because `quit` is the host's row rather than a
            // method of the window's own: one exit path for a menu click, a
            // window close and a print.
            nn_shared::host::Host::quit(&mut state);
        }
        state.window.request_redraw();
        self.state = Some(state);
    }

    /// Handles an event from another thread.
    ///
    /// Accessibility is the only source. The three cases are the whole protocol:
    /// a screen reader attaching, a screen reader asking for something to be
    /// done, and a screen reader detaching.
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        let event = match event {
            UserEvent::Portal { kind, outcome } => {
                state.portal_finished(kind, outcome);
                return;
            }
            UserEvent::Update => {
                state.pump_updates();
                return;
            }
            UserEvent::Scheme(scheme) => {
                state.scheme_changed(scheme);
                return;
            }
            UserEvent::Rest { call, answer } => {
                // The same `call` the bus and MCP reach, answered on the thread
                // that owns the documents, and a repaint because a `PUT` may
                // have replaced the text the frame is holding.
                let value = state.call(call);
                state.window.request_redraw();
                let _ = answer.send(value);
                return;
            }
            // The queue is emptied in `about_to_wait`, which the loop reaches
            // after this handler returns: the knock has done its work.
            UserEvent::Arrived => return,
            UserEvent::A11y(event) => event,
        };
        match event.window_event {
            accesskit_winit::WindowEvent::InitialTreeRequested => {
                // The adapter has no tree yet, so the signature check would
                // suppress the very update that is being asked for.
                state.a11y_active = true;
                state.a11y_signature = None;
                state.sync_a11y();
            }
            accesskit_winit::WindowEvent::ActionRequested(request) => {
                let snapshot = state.a11y_snapshot();
                if let Some(command) = nn_app::a11y::command(request.target_node, &snapshot) {
                    state.run_a11y_command(command);
                }
            }
            accesskit_winit::WindowEvent::AccessibilityDeactivated => {
                // The next activation asks for a fresh tree, and the signature
                // from before the screen reader went away says nothing about
                // whether the document has changed since.
                state.a11y_active = false;
                state.a11y_signature = None;
            }
        }
    }

    /// Wakes for whichever timer is due, and sleeps otherwise.
    ///
    /// Two things want a timer: the open files, which are checked once a second,
    /// and the unsaved buffers, which are snapshotted every few seconds. The loop
    /// sleeps until the earlier of the two.
    ///
    /// `ControlFlow::Wait` when neither is wanted: an untitled clean buffer has
    /// nothing on disk to watch and nothing to save, and an idle window should
    /// stay asleep rather than wake to do nothing.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        // The tree is pushed here rather than from the render path: a screen
        // reader reads when the window is idle, and `about_to_wait` is the one
        // place that runs after every batch of events and before the loop
        // sleeps.
        state.sync_a11y();
        // A second launch queues its request on the bus; the queue is drained
        // here rather than from a thread because opening a document touches the
        // tab strip, the language list and the window title. Arriving is what
        // wakes the loop -- `UserEvent::Arrived` -- because this method only runs
        // when the loop is awake, and an idle window with a clean buffer has no
        // timer and nothing to draw.
        // The server is moved out for the length of the drain because answering a
        // call needs `&mut state` and `server` is a field of it: taking it out is
        // cheaper than splitting the borrow into four helpers, and it goes back
        // before the frame ends.
        if let Some(server) = state.server.take() {
            for pending in server.take_calls() {
                let answer = answer_to(state, &pending.json);
                server.answer(pending.id, answer);
            }
            for request in server.take() {
                state.open_request(&request);
            }
            state.server = Some(server);
        }
        state.poll_disk();
        state.poll_loads();
        state.poll_runs();
        // A menu opened from the keyboard can leave a label standing over the
        // bar its dropdown now covers; the pointer has not moved, so nothing else
        // would clear it.
        if !state.tooltips_allowed() {
            state.hide_tooltip();
        }
        // The tooltip's delay is served here rather than from a thread: the
        // event loop has just woken for it, and opening a label is a repaint.
        if state.tooltip.tick(std::time::Instant::now()) {
            state.window.request_redraw();
        }
        if state.autosave_in() == Some(std::time::Duration::ZERO) {
            state.snapshot_tick();
        }
        // Whatever the writer thread finished since the last frame: a set that
        // was written is the one the next tick is compared against, and one that
        // failed is said out loud.
        state.poll_snapshot();
        // The room's own frame timer, and the idle one that opens it.
        state.tick_playground();
        // Ghost typing's frame, on the same clock and only while a script is
        // still arriving.
        if state.ghost.is_some() {
            state.type_ghost();
        }
        state.repaint_due();
        if state
            .wrap_hold_until
            .is_some_and(|at| at <= std::time::Instant::now())
        {
            state.wrap_hold_until = None;
            state.window.request_redraw();
        }
        // A caret whose half period is up needs the frame that turns it over.
        // The deadline alone wakes the loop to do nothing, turn after turn:
        // the phase only moves in `age_caret`, which only a frame runs, so a
        // window with the focus and a blinking caret sat at a hundred per cent
        // of a core and left the caret standing still. Asked for here, next to
        // the repaint the same reasoning already covers.
        if state.blink_in(std::time::Instant::now()) == Some(std::time::Duration::ZERO) {
            state.window.request_redraw();
        }
        match state.next_wake() {
            Some(wait) => event_loop.set_control_flow(ControlFlow::WaitUntil(
                std::time::Instant::now() + wait,
            )),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(state) = self.state.as_mut() else {
            return;
        };

        // The adapter sees every event before the editor does: it tracks focus
        // and size itself, and a screen reader that is told about a resize late
        // reads the old geometry.
        {
            let State { a11y, window, .. } = state;
            a11y.process_event(window, &event);
        }

        match event {
            WindowEvent::CloseRequested => {
                // A plugin's last chance to write something down. The menu's Exit
                // sent this and the window's own button did not, so a plugin that
                // keeps a file was left mid-write on one path out of two.
                state.notify_plugins(Notify::Shutdown);
                // Before the session, so a close with unsaved work leaves a
                // snapshot behind. Closing is not a decision to throw the work
                // away, and the next launch offers it back -- which is why a close
                // that could not write that snapshot is refused once, in words,
                // rather than taken silently: on a full disk the window used to
                // vanish with the work it was meant to keep.
                let kept = state.snapshot_now();
                state.save_session();
                if !state.may_leave(kept) {
                    return;
                }
                state.save_find_history();
                event_loop.exit();
            }
            // A resize is a request for a frame, not a frame: a drag sends one
            // per motion step, and each one used to rebuild the swap chain
            // before anything was drawn. The size is taken once, at the top of
            // the frame the request asks for, so the sizes in between -- which
            // were never on screen -- cost nothing.
            WindowEvent::Resized(_) => {
                // A wrapped document renumbers its rows on every width, and
                // that is a walk of the whole file: held while the drag is
                // still moving, released once it stops. A glide in flight
                // lands first, so the rewrap maps the line it was heading for.
                state.stop_glide();
                state.hold_wrap(WRAP_SETTLE);
                state.window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                // The window has moved to a display of another density, or the
                // desktop's scaling changed under it. The factor comes from the
                // event rather than from the window, because the event is what
                // says it changed; a settings file that names a scale keeps
                // naming it, because that is what insisting means.
                state.rescale(scale_factor);
            }
            // The window is drawn on demand, so nothing is presented between
            // events: a window that comes back to the front, or regains the
            // focus, is showing whatever frame the compositor still holds, and
            // after a driver round-trip that can be an older one -- text
            // without the selection that was on it, or no text at all. One
            // frame on the way in is the fix and costs nothing when the focus
            // did not move.
            // A window on its way to the back does not get the button release
            // that ends a drag: the compositor takes the focus and the release
            // goes with it, or the pointer leaves for the other window first. A
            // drag that outlives its button then acts on the next motion, and
            // after an `Alt+Tab` the next motion is the first thing the pointer
            // does coming back -- a text drag collapses the selection to the
            // pointer, which reads as the selection disappearing, and a tab drag
            // moves a tab nobody is holding. Ending them here keeps the editor's
            // selection, and a click starts a new drag.
            WindowEvent::Focused(false) => {
                state.find_dialog.set_window_focused(false);
                state.focus_at = None;
                state.dragging = false;
                state.minimap_drag = false;
                state.unit_drag = None;
                state.divider_drag = false;
                state.tab_press = None;
                state.tab_drag = None;
                state.find_dialog.end_drag();
            }
            WindowEvent::Focused(true) => {
                state.find_dialog.set_window_focused(true);
                // Only a focus gain arms the leaked-key guard. An occlusion
                // report says nothing about the keyboard, and a window that is
                // uncovered while someone is typing must not lose a keystroke.
                state.focus_at = Some(std::time::Instant::now());
                // The blink starts again from a drawn caret: a window that
                // comes back to the front with its caret in the hidden half
                // looks like a window with no caret at all.
                state.wake_caret();
                state.window.request_redraw();
            }
            WindowEvent::Occluded(false) => {
                state.window.request_redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                state.modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    // The reader is typing, so the view lands now: a caret
                    // that arrives where the text is not is a bug report.
                    state.stop_glide();
                    state.playground.activity(std::time::Instant::now());
                    state.hide_tooltip();
                    // A keystroke shows the caret, whatever half of its blink
                    // the clock was in.
                    state.wake_caret();
                    state.handle_key(&event);
                }
            }
            WindowEvent::MouseInput {
                state: pressed,
                button,
                ..
            } => {
                if pressed == ElementState::Pressed {
                    state.stop_glide();
                    state.hide_tooltip();
                    // A click moves the caret, so it shows it too.
                    state.wake_caret();
                }
                if state.playground.is_active() {
                    // Nothing in the room is clickable: a press is a sign of
                    // life and nothing else, and a right click must not open the
                    // editor's context menu over a kitten.
                    state.playground.activity(std::time::Instant::now());
                } else if button == MouseButton::Right {
                    if pressed == ElementState::Pressed {
                        state.right_click(state.cursor.0, state.cursor.1);
                    }
                } else if button == MouseButton::Middle {
                    // Notepad++'s middle click on a tab closes it, and only on
                    // a tab: the empty part of the strip is a place to drop a
                    // tab, not a place to close one.
                    if pressed == ElementState::Pressed {
                        let (x, y) = (state.cursor.0, state.cursor.1);
                        // The strip of the *other* pane is not asked: `tab_at`
                        // reads the focused pane's bar, so a middle click over
                        // the tab beside it would close a tab of the wrong
                        // document. Closing there is a press that focuses the
                        // pane first, which is what a left click does.
                        let elsewhere = state
                            .pane_rects()
                            .1
                            .is_some_and(|rect| rect.contains(x as f32, y as f32));
                        if !elsewhere {
                            if let Some(index) = state.tab_at(x, y) {
                                state.switch_tab(index);
                                state.close_tab();
                                state.window.request_redraw();
                            }
                        }
                    }
                } else if button == MouseButton::Left {
                    state.dragging = pressed == ElementState::Pressed;
                    if state.dragging {
                        state.click(state.cursor.0, state.cursor.1);
                    } else {
                        state.minimap_drag = false;
                        state.unit_drag = None;
                        state.drop_carry();
                        state.find_dialog.end_drag();
                        state.drop_tab();
                        state.divider_drag = false;
                        state.drop_dock();
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let was = state.cursor;
                state.cursor = (position.x, position.y);
                if state.playground.is_active() {
                    // The room takes the pointer in normalised device
                    // coordinates, because that is what a ray through the
                    // camera is made of; turning pixels into that is the window's
                    // job, and this is the window.
                    let width = state.gpu.config.width.max(1) as f64;
                    let height = state.gpu.config.height.max(1) as f64;
                    let ndc = [
                        (position.x / width * 2.0 - 1.0) as f32,
                        (1.0 - position.y / height * 2.0) as f32,
                    ];
                    state
                        .playground
                        .pointer(Some(ndc), std::time::Instant::now());
                    return;
                }
                state.playground.activity(std::time::Instant::now());
                // In distraction-free mode the menu bar appears when the pointer
                // reaches the top edge, which changes the layout. Crossing that
                // boundary has to repaint even though nothing else about the
                // frame changed, so the crossing is detected here rather than
                // left to whichever widget happens to notice.
                if state.chrome.is_distraction_free() {
                    let line_height = state.ui.line_height;
                    let before = state.chrome.shows_menu(was.1 as f32, line_height);
                    let after = state.chrome.shows_menu(position.y as f32, line_height);
                    if before != after {
                        state.window.request_redraw();
                    }
                }
                state.handle_cursor(position.x, position.y);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                state.hide_tooltip();
                if state.playground.is_active() {
                    state.playground.activity(std::time::Instant::now());
                } else {
                    state.handle_wheel(delta);
                }
            }
            // The pointer leaving the window is the one case the hit test cannot
            // see: no further move arrives, so the label would stay up over a
            // window the user is no longer pointing at. The link's cursor has
            // the same problem, and the same fix.
            WindowEvent::CursorLeft { .. } => {
                state
                    .playground
                    .pointer(None, std::time::Instant::now());
                state.hide_tooltip();
                if state.link_hover {
                    state.link_hover = false;
                    state.window.set_cursor(CursorIcon::Default);
                }
            }
            // A file dragged onto the window opens in a new tab, which is what
            // every editor does and what the plan's "drag-drop" line means.
            WindowEvent::DroppedFile(path) => {
                state.open_path(&path);
                state.window.request_redraw();
            }
            // An input method's four events. The composition is drawn as an
            // overlay at the caret and never inserted; the commit goes through
            // `type_text`, which is the path a typed character takes.
            WindowEvent::Ime(ime) => state.handle_ime(&ime),
            WindowEvent::RedrawRequested => state.render(),
            _ => {}
        }
    }
}

/// Appends one diagnostic line when `NPP_TRACE` names a file.
///
/// Temporary: it exists to see what the editor thinks while a window is in the
/// background, a state no test can reach.
fn main() {
    // Before anything reads a settings file, and before `--help` and `--version`
    // return, so a user who only ever runs `npp --version` still gets their
    // configuration moved. It is a directory rename, so it costs one syscall on
    // every run after the first.
    nn_app::paths::migrate();
    // Through the `OsString`s rather than `env::args()`, which panics on a name
    // that is not UTF-8 -- and a panic here is a silent death before a window
    // exists, so a Latin-1 file double-clicked in a file manager did nothing.
    let (words, unnamed) = nn_app::cli::process_args();
    let args = match nn_app::cli::parse(words) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("npp: {err}");
            eprint!("{}", nn_app::cli::usage());
            std::process::exit(2);
        }
    };
    if let Some(said) = &unnamed {
        eprintln!("npp: {said}");
    }
    if args.help {
        print!("{}", nn_app::cli::usage());
        return;
    }
    if args.version {
        println!("{}", nn_app::version::label());
        return;
    }
    // Before the GPU is opened, because the question is about fonts and a
    // machine whose drivers are the problem still gets its answer.
    if args.check_fonts {
        let mut font_system = nn_app::fonts::font_system();
        print!("{}", nn_app::fonts::report(&mut font_system));
        return;
    }
    // A call is not a launch. It needs the window that is already running, it
    // prints the answer, and it exits: no GPU, no fonts, no event loop, because
    // the process that carries the question is not the one that answers it.
    if let Some(json) = args.call.as_deref() {
        std::process::exit(call_and_print(json));
    }
    // The font scan and the column measurement are pure CPU and take about a
    // hundred milliseconds, which is longer than the graphics device takes to
    // open: started here, at the top of a launch, they are finished before the
    // first frame is built and the reader never waits for them. Started after
    // the instance bus they were the last thing between the reader and the page.
    // Nothing below this line can see `--version`, `--help` or `--call`, which
    // have already returned.
    let fonts = std::thread::Builder::new()
        .name("npp-fonts".to_string())
        .spawn(load_fonts)
        .ok();
    // The `Multi-Instance` row is read here rather than when the window is
    // built, because the answer decides whether a window is built at all. It is
    // a file read and a parse of a few hundred lines, which is cheaper than the
    // bus call it stands in front of.
    let launch_settings = nn_shared::settings::Settings::load();
    let launch = nn_shared::instance::Launch {
        force_new: args.opens_its_own_window(),
        // By extension rather than by content: this is the same comparison the
        // opener makes when it decides a file is a session, so the two cannot
        // disagree about the file the reader named.
        opens_session: args.files.iter().any(|path| {
            nn_shared::filekind::is_session_file(&launch_settings.session_ext, path)
        }),
    };
    let multi = launch_settings.multi_instance;
    // Hand the files to a running editor and exit. The waiter is registered
    // before the request is sent, so a document that closes immediately cannot
    // slip past a `--wait` caller.
    if nn_shared::instance::decide(multi, launch) == nn_shared::instance::Decision::HandOver {
        if let Some(client) = nn_app::single::Client::connect() {
            if client.is_running() {
                let mut waiter = if args.wait { client.waiter().ok() } else { None };
                let request = request_for(&args);
                if client.send(&request).is_ok() {
                    // Say what happened. A launch that hands over and exits is
                    // indistinguishable from a launch that did nothing: a reader
                    // who has just built a new binary sees the window that was
                    // already there and concludes the build never happened.
                    if args.call.is_none() {
                        eprintln!(
                            "npp: handed to the editor already open, which is the \
                             binary it was started from; -n starts this one"
                        );
                    }
                    // The launch is over as far as this process is concerned, and
                    // no window is going to be created to say so. Until it is
                    // said the desktop keeps its spinner turning over work that
                    // is already done, which is what makes the file manager feel
                    // slow. See `nn_app::startup`.
                    nn_app::startup::complete();
                    if let Some(waiter) = waiter.as_mut() {
                        for path in &request.paths {
                            let _ = waiter.wait_for(path);
                        }
                    }
                    return;
                }
                // The name had an owner but the call failed, which means the
                // owner is not us -- an older build, or a process that died
                // between the two calls. Falling through to a standalone
                // window is better than refusing to start.
                eprintln!("npp: could not hand off to the running editor");
            }
        }
    }
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .expect("create event loop");
    let proxy = event_loop.create_proxy();
    // The server is taken after the loop is built, because the wake-up it hands
    // to the bus's thread is this loop's proxy: a message arriving has to reach
    // the thread that owns the documents, and nothing else can carry it there.
    let knock = event_loop.create_proxy();
    let server = nn_app::single::Server::acquire(move || {
        let _ = knock.send_event(UserEvent::Arrived);
    });

    // Wait, not Poll: we redraw when something changes, and vsync paces us.
    event_loop.set_control_flow(ControlFlow::Wait);
    // The REST listener, when this launch asked for one. It is started here
    // rather than from `State::new` because it has to outlive the window: a
    // request that arrives while the frame is being drawn waits in the queue
    // instead of being refused.
    let settings = nn_app::settings::Settings::load();
    // The API's configuration file, when there is one: what a harness or a user
    // writes once instead of wrapping the command line. A file that exists and
    // does not load stops the launch rather than starting something other than
    // what it says -- a typo in `token` must not become a listener without one.
    let api_file = match nn_app::api_config::load() {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("npp: {error}");
            std::process::exit(1);
        }
    };
    if let Some(loaded) = &api_file {
        if let Some(warning) = &loaded.warning {
            eprintln!("npp: {warning}");
        }
        if let Some(ignored) = &loaded.ignored {
            eprintln!(
                "npp: {} is there and ignored; {} is the file in use",
                nn_app::api_config::describe(ignored),
                nn_app::api_config::describe(&loaded.path)
            );
        }
    }
    let api = nn_app::api_config::resolve(
        api_file.as_ref().map(|loaded| &loaded.config),
        args.rest,
        args.rest_port,
        &settings,
        std::env::var("NPP_REST_TOKEN").ok(),
    );
    if api.enabled {
        let port = api.port;
        let dispatch_proxy = proxy.clone();
        let dispatch = move |call| {
            let (sender, answer) = std::sync::mpsc::channel();
            dispatch_proxy
                .send_event(UserEvent::Rest { call, answer: sender })
                .ok()?;
            answer.recv_timeout(nn_app::rest::ANSWER_TIMEOUT).ok()
        };
        let from = api_file
            .as_ref()
            .map(|loaded| format!(", {}", nn_app::api_config::describe(&loaded.path)))
            .unwrap_or_default();
        match nn_app::rest::serve(port, api.policy.clone(), dispatch) {
            Ok(address) => {
                eprintln!("npp: REST on http://{address}/ (loopback only{from})")
            }
            Err(error) if args.rest => {
                // Asked for on the command line, so a silent fallback would be
                // the editor pretending to have done something it did not.
                eprintln!("npp: cannot serve REST on 127.0.0.1:{port}: {error}");
                std::process::exit(1);
            }
            Err(error) => eprintln!("npp: REST not started: {error}"),
        }
    }
    let mut app = App {
        state: None,
        args,
        fonts,
        proxy,
        server,
    };
    event_loop.run_app(&mut app).expect("run event loop");
}

/// The font system, and the width the editor will draw its columns at.
///
/// The two are produced together because the width is the price of the font
/// system's first shaping, and the thread that scans the fonts is otherwise
/// idle for as long as the graphics device takes to open.
type LoadedFonts = (cosmic_text::FontSystem, f32);

/// The density the window furniture is drawn at.
///
/// The settings file can insist, and does when it holds a number: some desktops
/// report a scale of one on a panel where fifteen-pixel labels are the complaint.
/// Zero, the default, means ask the display, which is the only answer that keeps
/// following the window as it moves between screens.
fn ui_scale(settings: &Settings, display: f64) -> f32 {
    if settings.ui_scale > 0.0 {
        settings.ui_scale
    } else {
        display as f32
    }
}

/// The font size a zoom step from `size` lands on, in pixels at scale 1.
///
/// The same arithmetic the `Font Size` row does, because it is the same number:
/// a wheel and a row that rounded differently would drift apart by a pixel a
/// click. `steps` of zero is `Restore Default Zoom`, which is the default the
/// settings start from rather than a fifteen written here.
fn zoomed(size: f32, steps: i32) -> f32 {
    if steps == 0 {
        return nn_shared::settings::DEFAULT_FONT_SIZE;
    }
    (size + steps as f32).clamp(
        nn_shared::settings::MIN_FONT_SIZE,
        nn_shared::settings::MAX_FONT_SIZE,
    )
}

/// Scans the fonts and measures the editor font.
fn load_fonts() -> LoadedFonts {
    let mut font_system = nn_app::fonts::font_system();
    let width = nn_app::view::measure_editor_char_width(&mut font_system);
    (font_system, width)
}

/// Parses and answers one API call.
///
/// A request that is not JSON, or is JSON of the wrong shape, is answered with an
/// error object rather than no answer at all: a caller polls for an answer and
/// would otherwise wait out its whole timeout to be told nothing.
/// Colours the page `tab` is about to draw, and a margin under it.
///
/// The window's half of the rule the terminal follows: pages, not files. The
/// margin is what makes a scroll of one line cost one line rather than a
/// screenful, and the range is remembered on the tab so a frame that did not
/// move costs a comparison.
fn style_page(tab: &mut Tab, plugins: &mut nn_core::plugin::Plugins) {
    const MARGIN: usize = 80;
    // The plugin half first: a tab wearing a plugin's language writes nothing
    // below, and what it owes is the page this frame is about to draw.
    tab.colour_plugin(plugins);
    let total = tab.editor.doc.len_lines();
    let visible = tab.editor.viewport.visible_lines(total);
    let top = visible.start;
    let end = visible.end.saturating_add(MARGIN).min(total);
    if end <= top {
        return;
    }
    let (styled_from, styled_to) = (tab.styled_from, tab.styled_to);
    let inside = top >= styled_from && top <= styled_to;
    if inside && end <= styled_to {
        return;
    }
    // A page that moved down a line is written from the end of what is there,
    // not from its own top: otherwise every line of a scroll would re-lex the
    // screenful under it.
    let from = if inside { styled_to } else { top };
    tab.style_lines(from, end);
    if inside && styled_from < top {
        tab.styled_from = styled_from;
    }
}

/// The file's own name, or its whole path when it has no name.
fn file_title(path: &Path) -> String {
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
        file_title(opening.path()),
        read as f64 / MB,
        total as f64 / MB
    )
}

fn answer_to(state: &mut State, json: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(request) => match nn_app::api::parse(&request) {
            Ok(call) => state.call(call).to_string(),
            Err(error) => error.value().to_string(),
        },
        Err(error) => nn_app::api::Error {
            code: nn_app::api::BAD_REQUEST,
            message: format!("a call must be JSON: {error}"),
        }
        .value()
        .to_string(),
    }
}

/// The answer to a call that names a document no tab has open.
fn not_open(which: &nn_app::api::Which) -> serde_json::Value {
    let message = match which {
        nn_app::api::Which::Active => "there is no active document".to_string(),
        nn_app::api::Which::Path(path) => {
            format!("no tab has {path} open; `document.list` shows what is open")
        }
    };
    nn_app::api::Error {
        code: nn_app::api::UNKNOWN_DOCUMENT,
        message,
    }
    .value()
}

/// The editor's selection as a pair of character offsets, if it has one.
fn selection_of(editor: &Editor) -> Option<(usize, usize)> {
    if editor.selection_len() == 0 {
        None
    } else {
        Some((editor.selection_start(), editor.selection_end()))
    }
}

/// Sends one API call to the running editor and prints the answer.
///
/// Returns the exit status: 0 when the window answered, 1 when it did not, and 2
/// when the question itself was malformed. A refused call is a failure of the
/// script that asked, and a script that ignores an exit status deserves what it
/// gets.
fn call_and_print(json: &str) -> i32 {
    // Parsed here before it travels: a misspelling that reached the window would
    // come back as an error object a second later, and the caller would have to
    // read it to find out that nothing had happened at all.
    let request: serde_json::Value = match serde_json::from_str(json) {
        Ok(request) => request,
        Err(error) => {
            eprintln!("npp: --call is not JSON: {error}");
            return 2;
        }
    };
    if let Err(error) = nn_app::api::parse(&request) {
        println!("{}", error.value());
        eprintln!("npp: {}", error.message);
        return 2;
    }
    let Some(client) = nn_app::single::Client::connect() else {
        return no_instance();
    };
    if !client.is_running() {
        return no_instance();
    }
    match client.call(json) {
        Ok(answer) => {
            println!("{answer}");
            0
        }
        Err(error) => {
            println!(
                "{}",
                nn_app::api::Error {
                    code: nn_app::api::FAILED,
                    message: error.to_string(),
                }
                .value()
            );
            eprintln!("npp: {error}");
            1
        }
    }
}

/// What a call prints when no editor is running.
///
/// The code is the MCP server's to reuse: `no_instance` is the one answer a
/// caller can act on, because the fix is to start the editor rather than to
/// correct the request.
fn no_instance() -> i32 {
    println!(
        "{}",
        nn_app::api::Error {
            code: "no_instance",
            message: "no Neko++ window is running to answer; start `npp` first".to_string(),
        }
        .value()
    );
    eprintln!("npp: no Neko++ window is running to answer");
    1
}

/// The bus request a launch turns into.
///
/// Paths are made absolute here, in the process that still knows its own
/// working directory. Standard input has no path to send, so a `-` launch is
/// never handed off -- it reads the pipe itself.
fn request_for(args: &nn_app::cli::Args) -> nn_app::single::Request {
    let paths = args
        .files
        .iter()
        .map(|path| nn_app::single::absolute(path).to_string_lossy().to_string())
        .collect();
    let mut request = nn_app::single::Request::new(paths);
    if let Some(line) = args.line {
        request.line = line as u32;
    }
    if let Some(column) = args.column {
        request.column = column as u32;
    }
    if args.wait {
        request.wait = true;
    }
    request
}

/// Whether the document at `index` of the open list is one the setting asks
/// about, where `front` is the index of the tab in front.
///
/// The list walks the focused pane first, so `front` is `State::active` and the
/// other pane's documents sit behind it whatever their count.
fn polls_disk(mode: nn_shared::settings::FileStatus, index: usize, front: usize) -> bool {
    match mode {
        nn_shared::settings::FileStatus::Off => false,
        nn_shared::settings::FileStatus::Current => index == front,
        nn_shared::settings::FileStatus::All => true,
    }
}

/// How much a splitter drag adds to a panel's thickness.
///
/// A splitter is on the side of the panel the text is on, so dragging it away
/// from the text makes the panel thicker: towards the top for a bottom dock,
/// towards the right for a left one. `from` and `to` are the pointer, and the
/// answer is in pixels rather than in rows because a drag is a pixel gesture.
/// The characters the screen shows, with a screen either side.
///
/// What the smart highlight searches: the ranges it answers with are only ever
/// asked about for the rows the renderer draws, and the pass over the whole
/// document was 9.9 ms of a ten millisecond keystroke on a fifteen megabyte
/// file. The first visible line comes from the scroll position -- no row map,
/// because a frame that has not drawn yet has none.
fn smart_window(editor: &mut Editor) -> std::ops::Range<usize> {
    let total = editor.doc.visible_line_count();
    let first = editor
        .viewport
        .y_to_line(editor.viewport.position_pixels(), total);
    let rows = editor.viewport.visible_line_count();
    nn_shared::smart::window(&mut editor.doc, first, rows)
}

fn grip_delta(edge: Edge, from: (f64, f64), to: (f64, f64)) -> f32 {
    let delta = match edge {
        Edge::Bottom => from.1 - to.1,
        Edge::Top => to.1 - from.1,
        Edge::Left => to.0 - from.0,
        Edge::Right => from.0 - to.0,
        // A floating panel has no splitter: its box is a size, not a dock.
        Edge::Float => 0.0,
    };
    delta as f32
}

/// What a tab's tooltip says: the document's path, or nothing.
///
/// A buffer with no file has no path to show, and its tab title is already the
/// whole of what it has to say; an entry with no label would still open a
/// tooltip, one line of nothing over the strip.
fn tab_tip(doc: &nn_core::Document) -> Option<String> {
    doc.path().map(|path| path.display().to_string())
}

#[cfg(test)]
mod pages {
    use super::*;

    /// The wheel and the row are one number: a step is a pixel, the ends are
    /// the row's ends, and `Restore Default Zoom` is the default the settings
    /// start from rather than a number typed twice.
    #[test]
    fn a_zoom_step_is_one_pixel_between_the_row_s_ends() {
        assert_eq!(zoomed(15.0, 1), 16.0);
        assert_eq!(zoomed(15.0, -1), 14.0);
        assert_eq!(zoomed(15.0, 5), 20.0);
        assert_eq!(
            zoomed(nn_shared::settings::MAX_FONT_SIZE, 1),
            nn_shared::settings::MAX_FONT_SIZE
        );
        assert_eq!(
            zoomed(nn_shared::settings::MIN_FONT_SIZE, -1),
            nn_shared::settings::MIN_FONT_SIZE
        );
        assert_eq!(zoomed(22.0, 0), nn_shared::settings::DEFAULT_FONT_SIZE);
        assert_eq!(
            zoomed(nn_shared::settings::DEFAULT_FONT_SIZE, 0),
            Settings::default().font_size,
            "a reset lands somewhere other than the size a fresh install draws at"
        );
    }

    /// A file long enough that colouring it whole is the thing being avoided.
    fn source(lines: usize) -> String {
        let mut text = String::new();
        for line in 0..lines {
            text.push_str(&format!("fn f{line}() {{}}\n"));
        }
        text
    }

    #[test]
    fn a_splitter_drag_grows_a_panel_away_from_the_text() {
        // A bottom dock grows upwards, so a pointer that moved up 40 pixels adds
        // 40 to its height; the same move on a top dock takes them away.
        assert_eq!(grip_delta(Edge::Bottom, (0.0, 400.0), (0.0, 360.0)), 40.0);
        assert_eq!(grip_delta(Edge::Bottom, (0.0, 400.0), (0.0, 420.0)), -20.0);
        assert_eq!(grip_delta(Edge::Top, (0.0, 100.0), (0.0, 140.0)), 40.0);
        // A left dock grows to the right; a right dock grows to the left.
        assert_eq!(grip_delta(Edge::Left, (240.0, 0.0), (300.0, 0.0)), 60.0);
        assert_eq!(grip_delta(Edge::Right, (900.0, 0.0), (860.0, 0.0)), 40.0);
        // Only the axis the splitter runs on counts: a drag that wanders along
        // the splitter changes nothing.
        assert_eq!(grip_delta(Edge::Bottom, (0.0, 400.0), (250.0, 400.0)), 0.0);
        // And a floating panel has no splitter to drag.
        assert_eq!(grip_delta(Edge::Float, (0.0, 0.0), (100.0, 100.0)), 0.0);
    }

    /// A bulk close that dooms the tab in front, or every tab, leaves an index
    /// the rest of the window can use.
    ///
    /// `Close All But Pinned` on a single clean unpinned tab dooms it, and the
    /// old arithmetic kept `active = 0` over an empty strip: `tab()` indexed
    /// nothing, and the release profile aborts on a panic, so the window went
    /// with every unsaved document in it.
    #[test]
    fn a_bulk_close_leaves_the_window_a_tab_that_exists() {
        use crate::active_after_close;
        // Every tab gone.
        assert_eq!(active_after_close(0, &[0], 0), None);
        // The last tab doomed while it was in front: the one before it.
        assert_eq!(active_after_close(2, &[2], 2), Some(1));
        // Two doomed before it: it moved down by two.
        assert_eq!(active_after_close(2, &[0, 1], 1), Some(0));
        // The tab in front survived and nothing before it went.
        assert_eq!(active_after_close(1, &[2], 2), Some(1));
        // A doomed index past the end cannot push the answer past the strip.
        assert_eq!(active_after_close(0, &[0, 1, 2], 1), Some(0));
    }

    #[test]
    fn a_tab_s_tooltip_is_its_path_and_a_new_buffer_has_none() {
        // The strip shows a file name; the tooltip is the one place the folder
        // is said, which is why Notepad++ shows it and why this asks the
        // document rather than the title.
        let mut doc = Document::from_text("x\n");
        assert_eq!(tab_tip(&doc), None);
        doc.set_path(std::path::Path::new("/tmp/notes/todo.txt"));
        assert_eq!(tab_tip(&doc).as_deref(), Some("/tmp/notes/todo.txt"));
    }

    #[test]
    fn a_tab_colours_its_first_page_and_no_more() {
        use nn_core::lexer::style::KEYWORD;
        let mut tab = Tab::new(Document::from_text(&source(5_000)), &UdlSet::new());
        // The page the tab was built with is coloured; the far end of the file
        // is not, which is what keeps a 13 MB file from freezing the frame it
        // was opened in.
        assert_eq!(tab.editor.doc.line_styles(0)[0], KEYWORD);
        assert_eq!(tab.editor.doc.line_styles(4_000)[0], 0);
        // A frame that shows those lines is what colours them.
        tab.editor.viewport.height = 480.0;
        tab.editor.viewport.line_height = 20.0;
        tab.editor.viewport.first_line = 4_000;
        style_page(&mut tab, &mut nn_core::plugin::Plugins::default());
        assert_eq!(tab.editor.doc.line_styles(4_000)[0], KEYWORD);
    }

    #[test]
    fn a_page_replaced_through_the_api_is_coloured_again() {
        use nn_core::lexer::style::KEYWORD;
        let mut plugins = nn_core::plugin::Plugins::default();
        let mut tab = Tab::new(Document::from_text(&source(500)), &UdlSet::new());
        tab.editor.viewport.height = 480.0;
        tab.editor.viewport.line_height = 20.0;
        // What `document.set` and a command over the whole document both leave
        // behind: a fresh rope and a table of default ink, while the tab's own
        // record still claims the page was drawn.
        tab.editor.doc.set_text(&source(500));
        style_page(&mut tab, &mut plugins);
        assert_eq!(
            tab.editor.doc.line_styles(0)[0],
            0,
            "the frame believed a page that the replacement had wiped"
        );
        // With the record reset, the same frame colours the lines it can see,
        // and the far end of the file is still left alone.
        tab.forget_styling();
        style_page(&mut tab, &mut plugins);
        assert_eq!(tab.editor.doc.line_styles(0)[0], KEYWORD);
        assert_eq!(tab.editor.doc.line_styles(400)[0], 0);
    }

    #[test]
    fn a_command_that_asks_about_the_whole_file_gets_the_whole_file() {
        use nn_core::lexer::style::KEYWORD;
        let mut tab = Tab::new(Document::from_text(&source(5_000)), &UdlSet::new());
        tab.style_all();
        assert_eq!(tab.editor.doc.line_styles(4_000)[0], KEYWORD);
    }
}

#[cfg(test)]
mod dark_mode {
    use super::*;
    use nn_shared::tone::{toned, Tone};

    /// The tone is applied where every path into the views meets: the theme the
    /// settings name, the tint over its chrome, and the hand-edited slots on top.
    #[test]
    fn the_tone_row_tints_the_window_s_chrome_and_never_its_page() {
        let mut view = EditorView::with_char_width(Theme::DARK, 8.0);
        let mut fonts = cosmic_text::FontSystem::new();
        let mut settings = Settings {
            theme: nn_shared::theme::ThemeChoice::Dark,
            ..Settings::default()
        };
        // The palette is the caller's to set now, as it is in the window: the
        // view settings move everything but the colours, so that a swap can
        // cross-fade.
        let palette = nn_shared::theme::settings_theme(&settings, None);
        view.set_theme(palette);
        State::apply_view_settings(&mut view, &mut fonts, &settings, 1.0);
        let plain = view.theme();
        // Black, the default, lays no tint.
        assert_eq!(plain, Theme::DARK);
        settings.tone = Tone::Olive;
        view.set_theme(nn_shared::theme::settings_theme(&settings, None));
        State::apply_view_settings(&mut view, &mut fonts, &settings, 1.0);
        assert_eq!(
            view.theme().menu_background,
            toned(Theme::DARK, Tone::Olive).menu_background
        );
        assert_ne!(view.theme().menu_background, plain.menu_background);
        // The furniture moved and the page did not.
        assert_eq!(view.theme().background, plain.background);
        assert_eq!(view.theme().foreground, plain.foreground);
        assert_eq!(view.theme().gutter_background, plain.gutter_background);
        // A light palette is left whole: the tones are part of Dark Mode.
        settings.theme = nn_shared::theme::ThemeChoice::Light;
        view.set_theme(nn_shared::theme::settings_theme(&settings, None));
        State::apply_view_settings(&mut view, &mut fonts, &settings, 1.0);
        assert_eq!(view.theme(), Theme::LIGHT);
    }
}

#[cfg(test)]
mod disk_poll {
    use super::*;

    /// The three scopes the preferences row offers, over a strip of three
    /// documents with the second one in front.
    #[test]
    fn the_mode_decides_which_documents_are_asked_about() {
        use nn_shared::settings::FileStatus;
        let asked = |mode| (0..3).filter(|&i| polls_disk(mode, i, 1)).collect::<Vec<_>>();
        assert_eq!(asked(FileStatus::Off), Vec::<usize>::new());
        assert_eq!(asked(FileStatus::Current), vec![1]);
        assert_eq!(asked(FileStatus::All), vec![0, 1, 2]);
    }
}

#[cfg(test)]
mod key_audit {
    use super::*;
    use winit::keyboard::{Key, NamedKey};

    /// The logical key a window reports for `chord`, or `None` for a name no
    /// keyboard has.
    ///
    /// Shift is part of the character a key produces rather than of the key, so
    /// the letter is upper-cased here: `Ctrl+Shift+S` arrives as `S` beside a set
    /// `ctrl`, and a test that handed over a lower-case `s` would be testing a
    /// key no layout sends. Punctuation keeps the character it has, because
    /// `Chord::from_char` drops shift for it.
    fn reported(chord: Chord) -> Option<Key> {
        Some(match chord.key {
            KeyName::Char(c) => {
                let c = if chord.shift {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                Key::Character(c.to_string().into())
            }
            KeyName::Function(1) => Key::Named(NamedKey::F1),
            KeyName::Function(2) => Key::Named(NamedKey::F2),
            KeyName::Function(3) => Key::Named(NamedKey::F3),
            KeyName::Function(4) => Key::Named(NamedKey::F4),
            KeyName::Function(5) => Key::Named(NamedKey::F5),
            KeyName::Function(6) => Key::Named(NamedKey::F6),
            KeyName::Function(7) => Key::Named(NamedKey::F7),
            KeyName::Function(8) => Key::Named(NamedKey::F8),
            KeyName::Function(9) => Key::Named(NamedKey::F9),
            KeyName::Function(10) => Key::Named(NamedKey::F10),
            KeyName::Function(11) => Key::Named(NamedKey::F11),
            KeyName::Function(12) => Key::Named(NamedKey::F12),
            KeyName::Function(_) => return None,
            KeyName::Space => Key::Named(NamedKey::Space),
            KeyName::Tab => Key::Named(NamedKey::Tab),
            KeyName::Enter => Key::Named(NamedKey::Enter),
            KeyName::Escape => Key::Named(NamedKey::Escape),
            KeyName::Backspace => Key::Named(NamedKey::Backspace),
            KeyName::Delete => Key::Named(NamedKey::Delete),
            KeyName::Up => Key::Named(NamedKey::ArrowUp),
            KeyName::Down => Key::Named(NamedKey::ArrowDown),
            KeyName::Left => Key::Named(NamedKey::ArrowLeft),
            KeyName::Right => Key::Named(NamedKey::ArrowRight),
            KeyName::Home => Key::Named(NamedKey::Home),
            KeyName::End => Key::Named(NamedKey::End),
            KeyName::PageUp => Key::Named(NamedKey::PageUp),
            KeyName::PageDown => Key::Named(NamedKey::PageDown),
        })
    }

    /// Every binding the window ships, pressed as the platform would press it.
    ///
    /// The terminal has the same audit and cannot share this half of it: what it
    /// reads is bytes, and what the window reads is a key event, so the promise
    /// that a chord arrives as itself has two proofs. This is the one that would
    /// have caught `Ctrl+H` being read as a Backspace.
    #[test]
    fn every_default_chord_arrives_in_the_window_as_itself() {
        let keymap = Keymap::default();
        assert!(!keymap.bindings().is_empty(), "the window ships no chords");
        for (chord, action) in keymap.bindings() {
            let key = reported(*chord).unwrap_or_else(|| {
                panic!("{action:?} holds {}, which no keyboard reports", chord.render())
            });
            assert_eq!(
                chord_of(&key, chord.ctrl, chord.shift, chord.alt),
                Some(*chord),
                "{action:?} holds {}, which the window reads as something else",
                chord.render()
            );
        }
    }

    /// A chord is the same chord whichever case the character arrives in, which
    /// is what makes the audit above independent of the layout.
    #[test]
    fn a_letter_reaches_the_keymap_in_either_case() {
        let lower = chord_of(&Key::Character("s".into()), true, true, false);
        let upper = chord_of(&Key::Character("S".into()), true, true, false);
        assert_eq!(lower, upper, "the case of the character changed the chord");
        assert!(lower.is_some(), "`Ctrl+Shift+S` was read as nothing");
    }

    /// A Hebrew layout types `ד` where the cap says S, and the shortcut still
    /// has to be `Ctrl+S`: the board's position is the second thing tried.
    #[test]
    fn a_hebrew_keyboard_still_reaches_the_latin_shortcut() {
        let chosen = chords_to_try(
            &Key::Character("ד".into()),
            &winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyS),
            true,
            false,
            false,
            false,
        );
        // The layout's own chord first, which binds nothing on this keymap...
        let typed = chosen[0].expect("the typed character is a chord of its own");
        assert_eq!(typed.key, KeyName::Char('ד'));
        assert!(Keymap::default().lookup(&typed).is_none(), "the keymap binds ד");
        // ...and then the cap: `Ctrl+S`, which does.
        let placed = chosen[1].expect("the position on the board was not read");
        assert_eq!(
            placed,
            Chord::from_char('s', true, false, false),
            "the fallback was not Ctrl+S"
        );
        assert_eq!(
            Keymap::default().lookup(&placed),
            Some(Action::Save),
            "Ctrl+S at that position does not save"
        );
    }

    /// Dvorak puts `o` where QWERTY puts `s`, and the O the reader sees wins:
    /// the logical key is asked first, so the fallback never overrides it.
    #[test]
    fn a_dvorak_o_keeps_the_binding_it_has() {
        let chosen = chords_to_try(
            &Key::Character("o".into()),
            &winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyS),
            true,
            false,
            false,
            false,
        );
        let typed = chosen[0].expect("the typed character is a chord of its own");
        assert_eq!(typed, Chord::from_char('o', true, false, false));
        assert_eq!(
            Keymap::default().lookup(&typed),
            Some(Action::Open),
            "Ctrl+O at that position does not open"
        );
        // The position is only a second guess, and a guess never wins.
        let placed = chosen[1].expect("the position is still read");
        assert_ne!(placed, typed, "the fallback repeated the logical chord");
    }

    /// Without a modifier there is no fallback at all, or a Hebrew keyboard
    /// would type Latin letters into a Hebrew document.
    #[test]
    fn a_plain_press_never_falls_back_to_the_board() {
        let chosen = chords_to_try(
            &Key::Character("ד".into()),
            &winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyS),
            false,
            false,
            false,
            false,
        );
        assert_eq!(chosen[0], Some(Chord::from_char('ד', false, false, false)));
        assert_eq!(chosen[1], None, "a plain press fell back to the board");
        // Super is a modifier like the others: a chord on it may fall back.
        let with_super = chords_to_try(
            &Key::Character("ד".into()),
            &winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyS),
            false,
            false,
            false,
            true,
        );
        assert!(with_super[1].is_some(), "Super was not counted as a modifier");
    }
}

#[cfg(test)]
mod close_question {
    use super::*;

    /// The three answers the close question asks in are read back as what they
    /// mean, so a pressed button cannot save when it said discard.
    #[test]
    fn the_answers_mean_save_discard_and_stay() {
        let answers = nn_shared::host::CLOSE_ANSWERS;
        assert_eq!(answers.len(), 3);
        assert_eq!(close_answer(0), CloseAnswer::Save);
        assert_eq!(close_answer(1), CloseAnswer::Discard);
        // Cancel, and any index a shorter question could not have named.
        assert_eq!(close_answer(2), CloseAnswer::Stay);
        assert_eq!(close_answer(9), CloseAnswer::Stay);
    }

    /// The answer a stray Enter gives is the one that keeps the work, and the
    /// one Escape gives is the way out -- never the destructive one.
    #[test]
    fn enter_never_lands_on_discard() {
        assert_eq!(close_answer(0), CloseAnswer::Save);
        let escape = nn_shared::host::CLOSE_ANSWERS.len() - 1;
        assert_eq!(close_answer(escape), CloseAnswer::Stay);
    }

    /// The question names the file, and the `%s` of the English sentence is
    /// where the name goes whatever the language puts around it.
    #[test]
    fn the_question_carries_the_document_name() {
        let question = nn_shared::host::SAVE_CHANGES.replacen("%s", "notes.txt", 1);
        assert_eq!(question, "Save changes to notes.txt?");
        // An untitled buffer is asked about without a name at all.
        assert!(!nn_shared::host::SAVE_NEW_FILE.contains("%s"));
    }
}

#[cfg(test)]
mod input_method {
    use super::*;

    /// A composer that keeps what it was shown and types a commit the way the
    /// window types one.
    ///
    /// `type_committed` makes the same call [`State::type_text`] makes for
    /// anything longer than a single character -- one `Editor::insert`, one undo
    /// step -- because that is the claim under test: a commit is *typed*, and not
    /// poked into the buffer behind the undo stack. A `State` needs a GPU and an
    /// event loop, and these sentences need neither.
    struct Recorder<'a> {
        editor: &'a mut Editor,
        /// What the window would have answered for "may this compose".
        composing: bool,
        /// The composition last shown, as the overlay would have drawn it.
        shown: Option<String>,
        /// Every string the input method committed, in order.
        commits: Vec<String>,
    }

    impl<'a> Recorder<'a> {
        fn new(editor: &'a mut Editor) -> Self {
            Self {
                editor,
                composing: true,
                shown: None,
                commits: Vec::new(),
            }
        }
    }

    impl Composer for Recorder<'_> {
        fn composing(&self) -> bool {
            self.composing
        }

        fn show_composition(&mut self, text: Option<String>) {
            self.shown = text;
        }

        fn type_committed(&mut self, text: &str) {
            self.commits.push(text.to_string());
            self.editor.insert(text);
        }
    }

    #[test]
    fn a_commit_reaches_the_document_through_the_typing_path() {
        // A composed word arrives whole and goes where a typed character goes.
        // That is what puts it on the undo stack, marks the document dirty and
        // lets the highlighter see it; a write straight into the buffer would do
        // none of the three, and a reader would find the file dirty with no
        // keystroke to undo.
        let mut editor = Editor::new(Document::from_text("ab\n"));
        editor.set_caret(2);
        let mut recorder = Recorder::new(&mut editor);
        play_ime(&mut recorder, &Ime::Commit("日本語".to_string()));
        assert_eq!(recorder.commits, vec!["日本語".to_string()], "typed twice");
        assert_eq!(recorder.editor.doc.text(), "ab日本語\n");
        assert!(recorder.editor.doc.is_dirty(), "a commit left it clean");
        // One step for the whole word, so undo takes the composed word back
        // rather than one syllable of it.
        assert!(recorder.editor.undo());
        assert_eq!(recorder.editor.doc.text(), "ab\n");
    }

    #[test]
    fn a_preedit_is_shown_and_never_enters_the_text() {
        // The syllables an input method is still deciding are drawn under the
        // caret and nowhere else: no insert, no undo step, no dirty flag. This is
        // what lets a reader type にほん, look at it, and change their mind.
        let mut editor = Editor::new(Document::from_text("ab\n"));
        editor.set_caret(2);
        let mut recorder = Recorder::new(&mut editor);
        play_ime(&mut recorder, &Ime::Preedit("にほ".to_string(), Some((2, 2))));
        assert_eq!(recorder.shown.as_deref(), Some("にほ"), "the preedit was not shown");
        assert!(recorder.commits.is_empty(), "a preedit was typed");
        assert_eq!(recorder.editor.doc.text(), "ab\n", "a preedit reached the document");
        assert!(!recorder.editor.doc.is_dirty(), "a preedit marked it dirty");
        // An empty preedit is the platform clearing its composition, which is
        // the same thing as having none.
        play_ime(&mut recorder, &Ime::Preedit(String::new(), None));
        assert_eq!(recorder.shown, None);
    }

    #[test]
    fn a_commit_takes_the_composition_away() {
        // The overlay is the text that is not written yet. Once it is written it
        // has to go, or the same word is on screen twice -- which is what a
        // composition left behind would look like.
        let mut editor = Editor::new(Document::from_text("\n"));
        let mut recorder = Recorder::new(&mut editor);
        play_ime(&mut recorder, &Ime::Preedit("に".to_string(), Some((1, 1))));
        play_ime(&mut recorder, &Ime::Commit("日本".to_string()));
        assert_eq!(recorder.shown, None, "the composition outlived its commit");
        assert_eq!(recorder.editor.doc.text(), "日本\n");
    }

    #[test]
    fn losing_the_input_method_takes_the_composition_with_it() {
        // Disabling is what a window that took the keyboard, a lost focus or a
        // turned-off preference all look like from here, and none of them may
        // leave a ghost line over a document nobody is composing into.
        let mut editor = Editor::new(Document::from_text("ab\n"));
        let mut recorder = Recorder::new(&mut editor);
        play_ime(&mut recorder, &Ime::Preedit("にほ".to_string(), Some((2, 2))));
        play_ime(&mut recorder, &Ime::Disabled);
        assert_eq!(recorder.shown, None, "a composition outlived the input method");
        assert_eq!(recorder.editor.doc.text(), "ab\n");
    }

    #[test]
    fn the_preference_off_keeps_the_input_method_disallowed() {
        // Two answers have to agree. The preference is a reader turning the
        // composition window off for the whole program; the other is whether the
        // text has the keyboard, because a dialog's own field is not a place to
        // compose into the document behind it.
        assert!(ime_available(true, true));
        assert!(!ime_available(false, true), "the switch off still composed");
        assert!(!ime_available(true, false), "a dialog composed into the document");
        assert!(!ime_available(false, false));
        // And a window that may not compose types nothing, whatever arrives.
        let mut editor = Editor::new(Document::from_text("ab\n"));
        let mut recorder = Recorder::new(&mut editor);
        recorder.composing = false;
        play_ime(&mut recorder, &Ime::Preedit("に".to_string(), Some((1, 1))));
        play_ime(&mut recorder, &Ime::Commit("日本".to_string()));
        assert_eq!(recorder.shown, None, "a disallowed composition was shown");
        assert!(recorder.commits.is_empty(), "a disallowed commit was typed");
        assert_eq!(recorder.editor.doc.text(), "ab\n");
    }

    #[test]
    fn the_candidate_window_lands_under_the_caret() {
        // The platform puts the list of candidates under the rectangle it is
        // given, and in a corner of the screen when nobody says anything. So the
        // rectangle has to be the caret's own cell, and has to move when the
        // caret does -- a column across, a scroll the other way, a line down.
        let mut editor = Editor::new(Document::from_text("日本語\nsecond\nthird\n"));
        let mut view = EditorView::with_char_width(Theme::DARK, 8.0);
        view.set_text_height(420.0);
        view.resize(&mut editor, 800.0, 420.0);
        editor.set_caret(0);
        let start = caret_area(&view, &mut editor);
        assert_eq!(start.2, view.char_width(), "the area is not one cell wide");
        assert_eq!(start.3, view.line_height(), "the area is not one row tall");

        editor.set_caret(2);
        let moved = caret_area(&view, &mut editor);
        assert_eq!(
            moved.0 - start.0,
            2.0 * view.char_width(),
            "the area did not follow the column"
        );
        assert_eq!(moved.1, start.1, "the area left its row");

        // Scrolling moves the cell on screen without moving the caret.
        editor.viewport.scroll_x = 16.0;
        let scrolled = caret_area(&view, &mut editor);
        assert!(
            (scrolled.0 - (moved.0 - 16.0)).abs() < 0.5,
            "the area did not follow the scroll"
        );

        // And a caret on another line is another row down.
        editor.viewport.scroll_x = 0.0;
        editor.set_caret(editor.doc.line_to_char(1));
        let row = caret_area(&view, &mut editor);
        assert_eq!(row.1 - start.1, view.line_height(), "the area stayed on its row");
    }
}

#[cfg(test)]
mod text_direction {
    use super::*;

    /// The direction a docment reads in lives beside the tab, not in the window
    /// and not in `nn_core::Document`: a Hebrew file and a Latin one in the same
    /// window each keep their own, so the flag cannot be the window's.
    #[test]
    fn the_direction_belongs_to_the_tab_and_not_to_the_window() {
        let mut hebrew = Tab::new(Document::from_text("שלום עולם\n"), &UdlSet::new());
        let latin = Tab::new(Document::from_text("hello\n"), &UdlSet::new());
        assert_eq!(latin.direction, TextDirection::Ltr, "a new document is not left to right");
        hebrew.direction = TextDirection::Rtl;
        assert!(hebrew.direction.is_rtl());
        assert!(!latin.direction.is_rtl(), "one tab's choice reached another");
        // A clone is another view of the same document, so it carries the choice
        // -- `clone_to_other` copies the field, and a Hebrew file cloned into the
        // second pane must not come out mirrored on one side only.
        let mut cloned = Tab::new(hebrew.editor.doc.clone(), &UdlSet::new());
        cloned.direction = hebrew.direction;
        assert_eq!(cloned.direction, hebrew.direction);
    }

    #[test]
    fn a_mirrored_line_scrolls_the_other_way() {
        // The caret is drawn `column` cells in from the right edge, so a mirrored
        // document has to move only once the column is a whole pane past the
        // start -- and then in the opposite direction from a left-to-right line,
        // which is the visible half of what the two Edit rows do.
        let (across, char_width) = (400.0, 8.0);
        assert_eq!(mirrored_scroll(0, char_width, across), 0.0);
        // The last column that still fits needs no scroll, and the one past it
        // does: fifty cells fit in four hundred pixels, and the fiftieth cell is
        // where the pane ends.
        let fits = (across / char_width) as usize - 1;
        assert_eq!(mirrored_scroll(fits, char_width, across), 0.0);
        assert!(mirrored_scroll(fits + 1, char_width, across) > 0.0);
        // Whatever the column, the caret has to land inside the pane. This is the
        // same reflection the view draws with, so a mismatch here is a caret
        // drawn off the edge of a mirrored document.
        for column in [0, 1, fits, fits + 1, 90, 200, 4_000] {
            let scroll = mirrored_scroll(column, char_width, across);
            let drawn = across - (column as f32 * char_width - scroll);
            assert!(
                (0.0..=across).contains(&drawn),
                "column {column} drew the caret at {drawn}, outside 0..{across}"
            );
        }
    }
}

#[cfg(test)]
mod display_marks {
    use super::*;

    /// A view with a measured width and no geometry to speak of: the marks are
    /// flags on the view, so a view that has never drawn a row is enough.
    fn view() -> EditorView {
        EditorView::with_char_width(Theme::DARK, 8.0)
    }

    /// Three of the five on, so a helper that wrote only one of them would show.
    fn mixed() -> Marks {
        Marks {
            whitespace: true,
            eol: false,
            indent_guides: true,
            non_printing: true,
            control_chars: false,
        }
    }

    #[test]
    fn a_mark_set_on_the_window_reaches_both_panes() {
        // Notepad++ writes each of the five rows onto both views
        // (`NppCommands.cpp:2578-2579`), because a window whose halves disagree
        // about the same document would tick a row over a pane that is not
        // drawing what the row says.
        let mut first = view();
        let mut second = view();
        set_marks(&mut first, Some(&mut second), mixed());
        for one in [&first, &second] {
            assert_eq!(Marks::of(one), mixed(), "one pane kept the old marks");
        }
    }

    /// The two halves of a split, both carrying `marks`, as the rows leave them.
    fn split(marks: Marks) -> (EditorView, EditorView) {
        let mut first = view();
        let mut second = view();
        set_marks(&mut first, Some(&mut second), marks);
        (first, second)
    }

    #[test]
    fn each_of_the_five_toggles_on_both_panes() {
        // The entry's first case. One press of a Show Symbol row flips its own
        // mark and leaves the other four alone, and the pane beside the one that
        // was pressed shows the same set afterwards -- which is the whole point
        // of writing both views (`NppCommands.cpp:2578-2579`).
        let before = mixed();
        for mark in Mark::EVERY {
            let (mut first, mut second) = split(before);
            let wanted = before.toggled(mark);
            assert_ne!(wanted, before, "pressing {mark:?} changed nothing to assert");
            toggle_mark(&mut first, Some(&mut second), mark);
            assert_eq!(
                Marks::of(&first),
                wanted,
                "the front pane after pressing {mark:?}"
            );
            assert_eq!(
                Marks::of(&second),
                wanted,
                "the other pane after pressing {mark:?}"
            );
            assert_eq!(
                mark.is_on(Marks::of(&second)),
                !mark.is_on(before),
                "{mark:?} did not flip in the other pane"
            );
        }
    }

    #[test]
    fn a_pane_opened_beside_another_shows_what_it_shows() {
        // A view is built with every mark off, so a split inherits them from the
        // pane it was made from. Without this, a window with Show Whitespace on
        // would open a blank-looking second half while the row stayed ticked.
        let mut front = view();
        set_marks(&mut front, None, mixed());
        let mut opened = view();
        assert_eq!(
            Marks::of(&opened),
            Marks::every(false),
            "a fresh view already had marks to inherit"
        );
        inherit_marks(&front, &mut opened);
        assert_eq!(
            Marks::of(&opened),
            mixed(),
            "the new pane did not agree with the one it was opened beside"
        );
    }

    #[test]
    fn closing_the_second_pane_keeps_the_first_s_marks() {
        // The entry's second case. `unsplit` drops the other pane and keeps the
        // focused one, and the marks live on the views rather than in a copy the
        // window would have to restore, so nothing is written on the way out.
        let (mut front, second) = split(mixed());
        drop(second);
        assert_eq!(Marks::of(&front), mixed(), "the surviving pane lost its marks");
        // The next press starts from that state and leaves the other four where
        // they were, so an unsplit window is not reset by its first row.
        toggle_mark(&mut front, None, Mark::Eol);
        assert_eq!(Marks::of(&front), mixed().toggled(Mark::Eol));
    }

    #[test]
    fn show_all_characters_turns_five_on_in_both_panes_and_off_again() {
        // The entry's third case. From a mixed set the row turns the five on in
        // both halves; from all-on it turns them off again, because "all" is the
        // conjunction and not a sixth flag that could stay ticked over nothing.
        let (mut first, mut second) = split(mixed());
        let on = Marks::of(&first).all_characters();
        assert!(on.all());
        set_marks(&mut first, Some(&mut second), on);
        for (side, one) in [("front", &first), ("other", &second)] {
            assert_eq!(Marks::of(one), Marks::every(true), "{side} pane after Show All");
        }
        let off = Marks::of(&first).all_characters();
        assert!(!off.all());
        set_marks(&mut first, Some(&mut second), off);
        for (side, one) in [("front", &first), ("other", &second)] {
            assert_eq!(Marks::of(one), Marks::every(false), "{side} pane after Show All again");
        }
    }

    #[test]
    fn an_unsplit_window_sets_the_one_view_it_has() {
        // The other pane is `None` on every single-pane window, which is most of
        // them: the helper must not need a second view to do its work.
        let mut only = view();
        set_marks(&mut only, None, Marks::every(true));
        assert_eq!(Marks::of(&only), Marks::every(true));
        set_marks(&mut only, None, Marks::every(false));
        assert_eq!(Marks::of(&only), Marks::every(false));
    }

    #[test]
    fn show_all_characters_is_the_conjunction_of_the_five() {
        // Not a sixth flag: "Show All Characters" is what the five say between
        // them, which is why turning one off turns the row off with it. A sixth
        // flag would let the menu reach a state where "all" is ticked over a mark
        // that is off.
        assert!(Marks::every(true).all());
        assert!(!Marks::every(false).all());
        let one_off = [
            Marks { whitespace: false, ..Marks::every(true) },
            Marks { eol: false, ..Marks::every(true) },
            Marks { indent_guides: false, ..Marks::every(true) },
            Marks { non_printing: false, ..Marks::every(true) },
            Marks { control_chars: false, ..Marks::every(true) },
        ];
        for marks in one_off {
            assert!(!marks.all(), "one mark off still read as all on");
        }
    }

    #[test]
    fn the_marks_are_read_back_from_the_view_they_were_written_to() {
        // The tick beside a row is read from the view in front, so the write and
        // the read have to agree: a helper that set four of the five would leave
        // a row whose own flag never changed.
        let mut one = view();
        write_marks(&mut one, mixed());
        let read = Marks::of(&one);
        assert_eq!(read, mixed());
        assert!(!read.all());
        // "Show All" then reads back as on, which is what the next press of the
        // row looks at.
        write_marks(&mut one, Marks::every(true));
        assert!(Marks::of(&one).all());
    }
}
