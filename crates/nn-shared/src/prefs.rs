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

//! The rows of the preferences dialog.
//!
//! The dialog is the same dialog in both front-ends: the same fifty-one
//! settings in the same order, because a user who has learned where Tab Width
//! sits should find it there whichever one they opened. So the order, the
//! labels and -- the part that matters more -- which rows are switches, which
//! step through a value and which open another dialog are decisions made once,
//! here.
//!
//! What a row *holds* is not here. That is the settings themselves, which are
//! still the window's while the shape of what the terminal needs is being
//! learned from the terminal.

/// How many rows the dialog has.
pub const ROWS: usize = 111;

/// The settings the dialog edits, in row order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Theme,
    /// The hint of colour a dark chrome wears: the manual's Dark Mode Tones.
    /// Never a switch, because none of the eight is the off position of another
    /// and Black is a tone, not the absence of one.
    Tone,
    FontSize,
    /// The face the document is drawn in, by name: every face this machine has,
    /// the monospaced ones first, narrowed by what is typed into the list.
    ///
    /// A list rather than a number, and a name rather than an index: a font is
    /// called something.
    FontFamily,
    /// Whether the shaper draws a face's ligatures.
    Ligatures,
    /// The size the window furniture is drawn at: the menu bar, the toolbar, the
    /// tab strip, the status bar and the panels.
    UiFontSize,
    UiScale,
    TabWidth,
    /// What the Tab key types: spaces up to the next stop, or a tab.
    IndentUsing,
    /// Whether Backspace over leading indentation goes back a whole stop.
    BackspaceUnindents,
    /// What Enter puts at the start of the next line.
    AutoIndent,
    /// The tab width the document in front's language asks for.
    LanguageTabWidth,
    /// What Tab types in the document in front's language.
    LanguageIndentUsing,
    /// The extensions and words the user added to the document in front's
    /// language: a field rather than a value to step, because a suffix and a
    /// keyword are typed.
    LanguageAdditions,
    /// Whether the caret's line is marked with a band, a rectangle, or not at
    /// all.
    CurrentLine,
    /// The caret's own shape: a bar of one, two or three pixels, a filled cell,
    /// or nothing.
    CaretStyle,
    /// How fast the caret blinks, or that it does not blink at all.
    CaretBlink,
    /// How thick the current-line frame is, in pixels.
    FrameWidth,
    /// Whether the view may scroll a page past the last line.
    ScrollBeyond,
    /// Whether the caret may stand past the end of its line: never, only while a
    /// rectangle is being drawn, or always. Three values, none of them another's
    /// off position, so it steps rather than toggles.
    VirtualSpace,
    /// The character columns the vertical edges stand at.
    EdgeColumns,
    /// Whether an edge shades the text beside it instead of ruling it.
    EdgeBackground,
    /// Whether a line that differs from the file as it was loaded is marked in a
    /// column beside the text.
    ChangeHistory,
    Wrap,
    /// Which open documents are checked for a change on disk.
    FileStatus,
    /// Whether a change on disk is adopted without asking.
    UpdateSilently,
    /// Whether a reload scrolls to the end of the document.
    ScrollAfterReload,
    /// Whether a `>` typed in HTML or XML writes the closing tag.
    AutoCloseTags,
    /// Whether find-in-files walks into a folder whose name starts with a dot.
    SearchHiddenFolders,
    /// How many folders deep find-in-files walks.
    SearchDepth,
    Minimap,
    Toolbar,
    /// The dialog that hides individual buttons of that bar.
    ToolbarButtons,
    /// Whether the menu bar is hidden; F10 brings it back for the session.
    HideMenuBar,
    /// Whether the buttons at the right end of the menu bar are drawn.
    MenuButtons,
    /// Whether the status bar is hidden.
    HideStatusBar,
    FunctionList,
    /// Whether a tab is drawn in one row, in several, or down the side.
    TabLayout,
    /// Whether a double click on a tab closes the document it names.
    TabDoubleClickCloses,
    /// Whether closing the last tab closes the window.
    TabExitOnLast,
    /// How many characters of a title a tab draws, `0` for all of them.
    TabLabelLength,
    VolatileFind,
    FloatingSearch,
    /// Whether the word under the caret lights up its other occurrences.
    SmartHighlighting,
    /// Whether that highlight tells `Foo` from `foo`.
    SmartMatchCase,
    /// Whether it lights up `foo` inside `foobar`.
    SmartWholeWord,
    /// Whether the search bar's own two boxes decide the two rows above.
    SmartFollowsFind,
    Playground,
    PlaygroundAfter,
    Backup,
    /// Where the backups go, when they do not go beside the file.
    BackupDirectory,
    /// The characters added to the default word-character list.
    WordChars,
    /// Which brackets and quotes close themselves as they are typed.
    AutoPairs,
    Autosave,
    /// Whether a session entry whose file is not there comes back as a
    /// placeholder.
    RememberInaccessible,
    FileDialog,
    /// Whether Save As writes the extension of the document's type.
    AppendExtension,
    /// Where Open and Save As start.
    DefaultDirectory,
    /// How many recent files the File menu lists.
    RecentCount,
    /// Whether they stand in a submenu of it.
    RecentSubmenu,
    /// Whether Save All asks before it writes every open file.
    SaveAllConfirm,
    /// Whether the workspace panels follow a link into the directory it names.
    FollowSymlinks,
    /// Whether a launch opens a blank page beside what it restored.
    NewDocumentAtStartup,
    /// The extension whose files are loaded as sessions rather than shown.
    SessionExt,
    /// The extension whose files are loaded as workspaces rather than shown.
    WorkspaceExt,
    /// How many editors a launch may share.
    MultiInstance,
    /// Whether the two fixed stamps put the date before the time.
    DateReverse,
    /// The pattern the customized stamp inserts.
    DateFormat,
    /// Whether a large document stops being highlighted and folded.
    LargeFile,
    /// The size above which that happens, in megabytes.
    LargeFileSize,
    /// Whether such a document still completes the word being typed.
    AllowComplete,
    /// Whether it still lights every occurrence of the word under the caret.
    AllowSmart,
    /// Whether it still pairs the brace at the caret.
    AllowBrace,
    /// Whether the completion list opens by itself while a word is typed.
    AutoComplete,
    /// How many characters of the word have to be typed first.
    AutoCompleteChars,
    /// Whether it opens with the caret inside a word.
    AutoCompleteMiddle,
    /// Whether a word that starts with a digit is left alone.
    AutoCompleteNumbers,
    /// Whether a list with one candidate is taken without being shown.
    AutoCompleteSingle,
    /// What the list that opens by itself offers: words, functions, or both.
    ///
    /// Notepad++'s `_autocStatus`, less its fourth value: it also has a "none",
    /// which is what this dialog's [`Row::AutoComplete`] switch says here, and
    /// two rows for one answer would be a row that contradicts another.
    AutoCompleteStatus,
    /// Whether function completion also reads the `.api` file for the language.
    ApiFile,
    /// Whether the words this machine has been taught are offered too.
    Vocabulary,
    /// Whether the input method of the desktop may compose text in the document.
    Ime,
    /// What a new document is written with, and in.
    NewEol,
    NewEncoding,
    NewLanguage,
    Language,
    Shortcuts,
    /// The master switch for everything that moves on its own. Off by default,
    /// and the two rows under it are only on offer while it is on. At the end
    /// of the list, so every row above keeps the place a key or a test knows.
    Animations,
    /// Whether the wheel glides to its destination. A child of the master.
    SmoothScrolling,
    /// The curve every glide follows: Gentle, Snappy, Spring or Linear.
    Motion,
    /// Whether a flick of the wheel coasts on after the last notch. A child of
    /// the master, and off by default.
    Inertia,
    /// Whether a dropdown slides and fades into place instead of appearing.
    Menus,
    /// Whether a palette swap fades from the old colours to the new ones.
    ThemeFade,
    /// Whether a change of buffer blends the old frame out over the new one.
    CrossFade,
    /// Whether a panel that appears slides into place instead of being there.
    PanelSlide,
    /// Whether the pane without the caret is washed towards the page colour.
    PaneFade,
    /// How a panel that appears arrives.
    Transition,
    /// How opaque the menu bar, the dropdowns, the docks and the status bar are.
    ChromeOpacity,
    /// Whether Page Up and Page Down turn the page in three dimensions.
    PageTurn,
    /// Whether a panel leans back as it arrives.
    TiltedPanels,
    /// Whether the window behind a dialog or a dropdown is blurred.
    Glass,
    /// Whether a document that is gliding leaves a frame of itself behind.
    MotionBlur,
    /// The second master: everything drawn that does not move.
    VisualEffects,
    /// How much of the desktop shows through the window, in per cent.
    WindowOpacity,
    /// Shadows under the menus and the dialogs: the first of the effects that
    /// need a pass of their own, and the cheapest of them.
    PanelShadows,
    /// A gradient and a vignette behind the page instead of one flat colour.
    Backdrop,
    /// Scanlines over the page, the cheapest way to give it a surface.
    Grain,
    /// A light around the caret and the edge of the selection.
    CaretGlow,
    /// Whether the page is drawn as a tube, scanlines and all.
    Crt,
    /// The third master: the effects that answer a keystroke. Off by default.
    Sfx,
    /// The window where those effects are chosen, one switch each.
    ///
    /// A window rather than three more rows in this list: the list is already a
    /// hundred rows long, and the effect a reader wants to turn off is one of
    /// four that are all about the same thing. The three below are its rows, not
    /// this dialog's -- they are labelled and switched by the same functions and
    /// are deliberately absent from [`Row::ALL`].
    SfxOptions,
    /// A ring spreading out from the caret, like a drop in water.
    SfxRipple,
    /// A handful of sparks thrown off the keystroke.
    SfxSparks,
    /// A flame over the caret that gutters and goes out.
    SfxWick,
}

impl Row {
    /// Every row, top to bottom.
    pub const ALL: [Row; ROWS] = [
        Row::Theme,
        Row::Tone,
        Row::FontSize,
        Row::FontFamily,
        Row::Ligatures,
        Row::UiFontSize,
        Row::UiScale,
        Row::TabWidth,
        Row::IndentUsing,
        Row::BackspaceUnindents,
        Row::AutoIndent,
        Row::LanguageTabWidth,
        Row::LanguageIndentUsing,
        Row::LanguageAdditions,
        Row::CurrentLine,
        Row::CaretStyle,
        Row::CaretBlink,
        Row::FrameWidth,
        Row::ScrollBeyond,
        Row::VirtualSpace,
        Row::EdgeColumns,
        Row::EdgeBackground,
        Row::ChangeHistory,
        Row::Wrap,
        Row::FileStatus,
        Row::UpdateSilently,
        Row::ScrollAfterReload,
        Row::AutoCloseTags,
        Row::SearchHiddenFolders,
        Row::SearchDepth,
        Row::Minimap,
        Row::Toolbar,
        Row::ToolbarButtons,
        Row::HideMenuBar,
        Row::MenuButtons,
        Row::HideStatusBar,
        Row::FunctionList,
        Row::TabLayout,
        Row::TabDoubleClickCloses,
        Row::TabExitOnLast,
        Row::TabLabelLength,
        Row::VolatileFind,
        Row::FloatingSearch,
        Row::SmartHighlighting,
        Row::SmartMatchCase,
        Row::SmartWholeWord,
        Row::SmartFollowsFind,
        Row::Playground,
        Row::PlaygroundAfter,
        Row::Backup,
        Row::BackupDirectory,
        Row::WordChars,
        Row::AutoPairs,
        Row::Autosave,
        Row::RememberInaccessible,
        Row::FileDialog,
        Row::AppendExtension,
        Row::DefaultDirectory,
        Row::RecentCount,
        Row::RecentSubmenu,
        Row::SaveAllConfirm,
        Row::FollowSymlinks,
        Row::NewDocumentAtStartup,
        Row::SessionExt,
        Row::WorkspaceExt,
        Row::MultiInstance,
        Row::DateReverse,
        Row::DateFormat,
        Row::LargeFile,
        Row::LargeFileSize,
        Row::AllowComplete,
        Row::AllowSmart,
        Row::AllowBrace,
        Row::AutoComplete,
        Row::AutoCompleteChars,
        Row::AutoCompleteMiddle,
        Row::AutoCompleteNumbers,
        Row::AutoCompleteSingle,
        Row::AutoCompleteStatus,
        Row::ApiFile,
        Row::Vocabulary,
        Row::Ime,
        Row::NewEol,
        Row::NewEncoding,
        Row::NewLanguage,
        Row::Language,
        Row::Shortcuts,
        Row::Animations,
        Row::SmoothScrolling,
        Row::Motion,
        Row::Inertia,
        Row::Menus,
        Row::ThemeFade,
        Row::CrossFade,
        Row::PanelSlide,
        Row::PaneFade,
        Row::Transition,
        Row::VisualEffects,
        Row::WindowOpacity,
        Row::PanelShadows,
        Row::Backdrop,
        Row::Grain,
        Row::CaretGlow,
        Row::Crt,
        Row::ChromeOpacity,
        Row::PageTurn,
        Row::TiltedPanels,
        Row::Glass,
        Row::MotionBlur,
        Row::Sfx,
        Row::SfxOptions,
    ];

    /// The label drawn on the left.
    pub fn label(self) -> &'static str {
        match self {
            Row::Theme => "Theme",
            // The manual's own name for the row, prefixed like the
            // `Auto-Complete:` ones: this list has no headings, so a row that
            // belongs to Dark Mode says so in its label.
            Row::Tone => "Dark Mode Tone",
            Row::FontSize => "Font Size",
            // Beside the size, because the two are one question -- how the text
            // is set -- and the row below says which of them it is.
            Row::FontFamily => "Font Family",
            // Prefixed like the two that name a document, because the list has
            // no headings: a reader who read only `Font Size` would take this
            // one for a second spelling of it.
            Row::Ligatures => "Ligatures",
            Row::UiFontSize => "Interface Font Size",
            Row::UiScale => "Window Scale",
            Row::TabWidth => "Tab Width",
            // The manual's three rows, in the order its Indentation page lists
            // them: the width, what a Tab types, what a Backspace takes back,
            // and what Enter puts on the next line.
            Row::IndentUsing => "Indent Using",
            Row::BackspaceUnindents => "Backspace Unindents",
            Row::AutoIndent => "Auto-Indent",
            // The manual's per-language half of the Indentation page: the two
            // rows that belong to a language rather than to the program.
            Row::LanguageTabWidth => "Language Tab Width",
            Row::LanguageIndentUsing => "Language Indent Using",
            // The row writes two things, and the label names both: a reader who
            // read only "Extensions" would not find where a word goes.
            Row::LanguageAdditions => "Language Extensions and Words",
            // The manual's Editing 1 heading, on the row that carries it: the
            // page calls the control Current Line Indicator and offers None,
            // Highlight Background and Frame.
            Row::CurrentLine => "Current Line Indicator",
            // The manual's Caret Settings: one pulldown that picks the shape and
            // the width together, one slider for the blink, and the Width slider
            // above it for the frame.
            Row::CaretStyle => "Caret Width",
            Row::CaretBlink => "Blink Rate",
            Row::FrameWidth => "Frame Width",
            // The manual's `Enable scrolling beyond last line`, on the same
            // page as the three above it.
            Row::ScrollBeyond => "Scroll Beyond Last Line",
            // The manual's `Virtual Space`, immediately under the row above it on
            // the Editing 1 page.
            Row::VirtualSpace => "Virtual Space",
            // The manual's Margins/Border/Edge page, whose one box takes zero or
            // more columns: the page calls it Multiple Vertical Edges, and the
            // row says what it holds rather than how many there may be.
            Row::EdgeColumns => "Vertical Edges",
            // The page's Background mode box, beside it.
            Row::EdgeBackground => "Edge Background",
            // The page's Change History box, which Notepad++ added in 8.4.6
            // beside the other two rather than on a page of its own.
            Row::ChangeHistory => "Change History",
            // The default, not the state: each document keeps its own answer,
            // so the row says what it decides rather than what is on screen.
            Row::Wrap => "Word Wrap: New Documents",
            // The manual's name for the pair, kept short enough for the dialog:
            // the label says what is checked, and the values say how much.
            Row::FileStatus => "File Status Check",
            // The manual's name for the switch that turns the question off: a
            // tick box under the pulldown that says what the check does.
            Row::UpdateSilently => "Update Silently",
            Row::ScrollAfterReload => "Scroll After Reload",
            Row::AutoCloseTags => "Auto-Close Tags",
            // The two rows a search of a tree is tuned with. Prefixed like the
            // New Document rows, and for the same reason: the label is the
            // only heading this one list has.
            Row::SearchHiddenFolders => "Search Hidden Folders",
            Row::SearchDepth => "Search Depth",
            Row::Minimap => "Minimap",
            // The master, then its two children. The children carry the
            // prefix so that a search for "Smooth" finds them and a search for
            // the master finds the group.
            Row::Animations => "Animations",
            Row::SmoothScrolling => "Smooth Scrolling",
            Row::Motion => "Motion",
            Row::Inertia => "Inertia",
            Row::Menus => "Smooth Menus",
            Row::ThemeFade => "Theme Fade",
            Row::CrossFade => "Buffer Cross-Fade",
            Row::PanelSlide => "Panel Slide",
            Row::PaneFade => "Pane Focus Fade",
            Row::Transition => "Panel Transition",
            Row::VisualEffects => "Visual Effects",
            Row::WindowOpacity => "Window Opacity",
            Row::PanelShadows => "Panel Shadows",
            Row::Backdrop => "Backdrop",
            Row::Grain => "Grain",
            Row::CaretGlow => "Caret Glow",
            Row::Crt => "CRT Scanlines",
            Row::Sfx => "Keystroke FX",
            Row::SfxOptions => "Effects...",
            Row::SfxRipple => "Ripple",
            Row::SfxSparks => "Sparks",
            Row::SfxWick => "Wick",
            Row::ChromeOpacity => "Chrome Opacity",
            Row::PageTurn => "Page Turn",
            Row::TiltedPanels => "Tilted Panels",
            Row::Glass => "Backdrop Blur",
            Row::MotionBlur => "Scroll Motion Blur",
            Row::Toolbar => "Toolbar",
            // The manual's Customize Toolbar, on the row under the switch that
            // shows the bar: one row for the bar, one for what is on it.
            Row::ToolbarButtons => "Toolbar Buttons",
            Row::HideMenuBar => "Hide Menu Bar",
            Row::MenuButtons => "Menu Bar Buttons",
            Row::HideStatusBar => "Hide Status Bar",
            Row::FunctionList => "Function List",
            Row::TabLayout => "Tab Bar",
            Row::TabDoubleClickCloses => "Tab Double Click Closes",
            Row::TabExitOnLast => "Tab Exit On Last",
            Row::TabLabelLength => "Tab Label Length",
            Row::VolatileFind => "Volatile Find",
            Row::FloatingSearch => "Floating Search",
            // The manual's Highlighting page, in its order and under its own
            // name for the feature: one switch for the highlighter, then the
            // two matching rules and the row that hands them to the find bar.
            // Four labels rather than a heading, for the reason the New
            // Document rows give: this list has no headings.
            Row::SmartHighlighting => "Smart Highlighting",
            Row::SmartMatchCase => "Smart Match Case",
            Row::SmartWholeWord => "Smart Whole Word",
            Row::SmartFollowsFind => "Smart Follows Find Bar",
            Row::Playground => "Playground",
            Row::PlaygroundAfter => "Playground After",
            Row::Backup => "Backup on Save",
            // The manual's name for the field under the mode, kept short enough
            // for the dialog.
            Row::BackupDirectory => "Custom Backup Directory",
            // The manual's Delimiter page calls the field Word character list
            // and its two boxes one choice: the default list as it is, or this
            // one. The row is the field, and empty is the default.
            Row::WordChars => "Word Characters",
            // The manual's Auto-Insert page, whose five boxes this row's field
            // holds in one line: the pairs themselves, spaced.
            Row::AutoPairs => "Auto-Insert Pairs",
            Row::Autosave => "Autosave",
            Row::RememberInaccessible => "Remember Inaccessible Files",
            Row::FileDialog => "File Dialog",
            // The Save As row that belongs beside it: both answer what a name
            // typed into a dialog becomes.
            Row::AppendExtension => "Append Extension",
            Row::DefaultDirectory => "Default Directory",
            // The two rows the manual's Recent Files History page is about,
            // beside the two about names: the File menu's list is the other
            // place a dialog-looking row belongs.
            Row::RecentCount => "Recent Files Count",
            Row::RecentSubmenu => "Recent Files in Submenu",
            // The manual's MISC page: the box the Save All command consults,
            // and the one its `Always Yes` answer clears. The page calls it
            // `Enable Save All confirm dialog`, shortened here like the other
            // labels that would push the value column of every row right.
            Row::SaveAllConfirm => "Ask Before Save All",
            // The manual's MISC page again, and its own sentence: the box
            // decides whether the workspace panel follows a link, and it is
            // cleared because following one costs a stat and can lead back.
            Row::FollowSymlinks => "Allow Loading Symlinks",
            // The same page's `Always open a new document in addition at
            // startup`, said in four words: the row is a switch and the value
            // beside it says whether a blank page comes up.
            Row::NewDocumentAtStartup => "Blank Page At Startup",
            // The manual's own words for the field, with `ext.` spelled out:
            // the dialog's value column has room for the long form, and an
            // abbreviation is the one thing a settings row cannot explain.
            Row::SessionExt => "Session File Extension",
            // The manual's next field, spelled out for the same reason.
            Row::WorkspaceExt => "Workspace File Extension",
            // The Multi-Instance and Date page's two halves, prefixed the way
            // the New Document rows are: this list has no headings, so the three
            // rows that belong to one page say so in their labels.
            Row::MultiInstance => "Multi-Instance",
            Row::DateReverse => "Reverse Date Time Order",
            Row::DateFormat => "Custom Date Time Format",
            // The manual's Performance page, whose two controls are the switch
            // and the size that triggers it. Prefixed rather than given a page
            // heading, for the reason the New Document rows give: this list has
            // no headings.
            Row::LargeFile => "Large File Restriction",
            Row::LargeFileSize => "Large File Size",
            Row::AllowComplete => "Allow Auto-completion",
            Row::AllowSmart => "Allow Smart Highlighting",
            Row::AllowBrace => "Allow Brace Match",
            // The manual's Auto-Completion page, under its own names. Prefixed
            // like the three `New Document` rows below, since this list has no
            // headings to put them under.
            Row::AutoComplete => "Auto-Complete",
            Row::AutoCompleteChars => "Auto-Complete: Characters",
            Row::AutoCompleteMiddle => "Auto-Complete: Inside Words",
            Row::AutoCompleteNumbers => "Auto-Complete: Skip Numbers",
            Row::AutoCompleteSingle => "Auto-Complete: Insert One",
            // The fourth `Auto-Complete` row, and the two that say where its
            // answers come from: a language's `.api` file, and the words this
            // machine has learned. All three keep the prefix.
            Row::AutoCompleteStatus => "Auto-Complete: List Offers",
            Row::ApiFile => "Auto-Complete: From API File",
            Row::Vocabulary => "Auto-Complete: Learned Words",
            // Not prefixed, because it is not about completion: it is how a
            // keyboard that composes a character out of several keystrokes --
            // Japanese, Chinese, Korean -- gets its text into the document.
            Row::Ime => "IME Input",
            // Prefixed rather than given a page of their own: this dialog is one
            // list, and three rows that belong together say so in their labels
            // instead of in a heading the list does not have.
            Row::NewEol => "New Document: EOL",
            Row::NewEncoding => "New Document: Encoding",
            Row::NewLanguage => "New Document: Language",
            Row::Language => "Language",
            Row::Shortcuts => "Shortcuts",
        }
    }

    /// Whether this row is one of the ones `Animations` has to be on for.
    ///
    /// The dialog keeps these out of the list it offers while the master is
    /// off, so the submenu appears when it is turned on rather than sitting
    /// greyed under a switch that does nothing. Their values are still read
    /// and written: turning the master back on brings them back as they were.
    pub fn needs_animations(self) -> bool {
        matches!(
            self,
            Row::SmoothScrolling
                | Row::Motion
                | Row::Inertia
                | Row::Menus
                | Row::ThemeFade
                | Row::CrossFade
                | Row::PanelSlide
                | Row::PaneFade
                | Row::Transition
                | Row::PageTurn
                | Row::TiltedPanels
        )
    }

    /// Whether this row is one of the ones `Visual Effects` has to be on for.
    ///
    /// The same rule as `needs_animations`: absent from the list while the
    /// master is off, kept in the file either way.
    pub fn needs_visual_effects(self) -> bool {
        matches!(
            self,
            Row::WindowOpacity
                | Row::PanelShadows
                | Row::Backdrop
                | Row::Grain
                | Row::CaretGlow
                | Row::Crt
                | Row::ChromeOpacity
                | Row::Glass
                | Row::MotionBlur
        )
    }

    /// Whether this row is one of the ones the keystroke master has to be on
    /// for. The same rule again: absent while the master is off, kept in the
    /// settings file either way.
    pub fn needs_sfx(self) -> bool {
        matches!(self, Row::SfxOptions)
    }

    /// The rows of the keystroke window, top to bottom.
    pub const SFX: [Row; 3] = [Row::SfxRipple, Row::SfxSparks, Row::SfxWick];

    /// Whether the row is one of the effects a master switches on.
    ///
    /// These are the rows the Effects window lists: everything either master
    /// has to be on for, plus the three keystroke effects, which are on their
    /// own master and have no sub-rows of their own.
    pub fn is_effect(self) -> bool {
        self.needs_animations()
            || self.needs_visual_effects()
            || matches!(self, Row::SfxRipple | Row::SfxSparks | Row::SfxWick)
    }

    /// The Effects window, top to bottom: every effect row, one master's group
    /// after another, and the list's order kept inside a group.
    pub fn effects() -> Vec<Row> {
        let mut rows: Vec<Row> = Row::ALL
            .iter()
            .copied()
            .filter(|row| row.is_effect())
            .collect();
        // By master rather than by list position: the list puts two of the
        // animation rows after the visual ones, and a group broken in two by a
        // row that belongs to the group before it is a group nobody can read.
        // The sort is stable, so the list's own order stands inside a group.
        rows.sort_by_key(|row| {
            if row.needs_animations() {
                0
            } else if row.needs_visual_effects() {
                1
            } else {
                2
            }
        });
        // The keystroke three are not in `ALL` -- they are rows of the window
        // beside this list, not of the list -- so they are appended by hand.
        rows.extend(Row::SFX);
        rows
    }

    /// Whether the row is a switch rather than a number.
    ///
    /// The theme is not one: it has fifty values, and a switch would have to
    /// pretend that "follow the desktop" is the off position.
    pub fn is_switch(self) -> bool {
        matches!(
            self,
            Row::Ligatures
                | Row::BackspaceUnindents
                | Row::Wrap
                | Row::UpdateSilently
                | Row::ScrollAfterReload
                | Row::AutoCloseTags
                | Row::SearchHiddenFolders
                | Row::Minimap
                | Row::Animations
                | Row::SmoothScrolling
                | Row::Inertia
                | Row::Menus
                | Row::ThemeFade
                | Row::CrossFade
                | Row::PanelSlide
                | Row::PaneFade
                | Row::VisualEffects
                | Row::PanelShadows
                | Row::Backdrop
                | Row::Grain
                | Row::CaretGlow
                | Row::PageTurn
                | Row::TiltedPanels
                | Row::Glass
                | Row::MotionBlur
                | Row::Toolbar
                | Row::HideMenuBar
                | Row::MenuButtons
                | Row::HideStatusBar
                | Row::FunctionList
                | Row::TabDoubleClickCloses
                | Row::TabExitOnLast
                | Row::VolatileFind
                | Row::FloatingSearch
                | Row::SmartHighlighting
                | Row::SmartMatchCase
                | Row::SmartWholeWord
                | Row::SmartFollowsFind
                | Row::Playground
                | Row::Backup
                | Row::RememberInaccessible
                | Row::FileDialog
                | Row::AppendExtension
                | Row::RecentSubmenu
                | Row::SaveAllConfirm
                | Row::FollowSymlinks
                | Row::NewDocumentAtStartup
                | Row::DateReverse
                | Row::LargeFile
                | Row::AllowComplete
                | Row::AllowSmart
                | Row::AllowBrace
                | Row::AutoComplete
                | Row::AutoCompleteMiddle
                | Row::AutoCompleteNumbers
                | Row::AutoCompleteSingle
                | Row::ApiFile
                | Row::Vocabulary
                | Row::Ime
                | Row::ScrollBeyond
                | Row::EdgeBackground
                | Row::ChangeHistory
        )
    }

    /// Whether the row opens another dialog rather than holding a value.
    ///
    /// An action row has nothing to step through, so Left and Right do nothing
    /// on it and Enter is the only way in.
    pub fn is_action(self) -> bool {
        matches!(
            self,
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
        )
    }

    /// Whether the row opens a list, rather than stepping through its values.
    ///
    /// The two rows that do are the two with more values than a user can hold in
    /// their head: fifty themes and however many languages are installed.
    /// Stepping through fifty values to find Tokyo Night is a dialog you cannot
    /// use, and the same row with a list is a dialog you can.
    pub fn opens_picker(self) -> bool {
        matches!(
            self,
            Row::Theme
                | Row::Language
                | Row::FontFamily
                | Row::NewEol
                | Row::NewEncoding
                | Row::NewLanguage
        )
    }
}

// ---- the two questions a row answers ---------------------------------------

/// What a row shows on its right-hand side.
///
/// Shared because the two dialogs are one dialog: a terminal that wrote `x1.5`
/// where the window writes `x1.5x` would be a second editor with a typo in it.
/// The translation is passed in rather than looked up, because the catalogue of
/// words belongs to the front-end -- and it is asked for the *word* (`On`,
/// `Never`), not for the finished line, so `12 min` keeps its unit instead of
/// going through a dictionary as one string.
pub fn value_of(
    settings: &Settings,
    row: Row,
    languages: &[(String, String)],
    tr: &dyn Fn(&str) -> String,
) -> String {
    value_of_for(settings, row, languages, None, tr)
}

/// What a row shows, with the document in front's language in hand.
///
/// The two per-language rows are a language's answer, not the program's, so the
/// dialog has to say which language it is asking about. `None` -- an untitled
/// buffer, or a language with no override -- reads as `Same as default`, which is
/// also what those rows show in a dialog opened without a document.
pub fn value_of_for(
    settings: &Settings,
    row: Row,
    languages: &[(String, String)],
    language: Option<&str>,
    tr: &dyn Fn(&str) -> String,
) -> String {
    let on_off = |value: bool| tr(if value { "On" } else { "Off" });
    match row {
        // A file theme wins over the palette, so the row reports the file: a
        // dialog that said "Dark" while the screen was drawing an imported set
        // of colours would be the one line in it that lies.
        Row::Theme => {
            let shown = crate::themes::label_of(settings.theme_path.as_deref())
                .unwrap_or_else(|| settings.theme.label().to_string());
            tr(&shown).to_string()
        }
        // The eight tones, by the manual's names. A label rather than a
        // keyword, and translated: `Black` is a word in the dialog, not a
        // token in a file.
        Row::Tone => tr(settings.tone.label()).to_string(),
        Row::FontSize => format!("{}", settings.font_size),
        // The family's own name, never translated: `Monospace` is the alias
        // fontconfig answers to, and a face is called what it is called.
        Row::FontFamily => settings
            .font_family
            .clone()
            .unwrap_or_else(|| crate::settings::MONOSPACE.to_string()),
        Row::Ligatures => on_off(settings.ligatures),
        Row::UiFontSize => format!("{}", settings.ui_font_size),
        Row::UiScale => {
            if settings.ui_scale <= 0.0 {
                tr("Follow the display")
            } else {
                format!("x{}", UiScale(settings.ui_scale).label())
            }
        }
        Row::TabWidth => format!("{}", settings.tab_width),
        Row::IndentUsing => tr(settings.indent_using.label()).to_string(),
        Row::BackspaceUnindents => on_off(settings.backspace_unindents),
        Row::AutoIndent => tr(settings.auto_indent.label()).to_string(),
        Row::LanguageTabWidth => {
            match settings.indent_override(language).tab_width {
                Some(width) => format!("{width}"),
                None => tr("Same as default"),
            }
        }
        Row::LanguageIndentUsing => {
            match settings.indent_override(language).indent_using {
                Some(using) => tr(using.label()).to_string(),
                None => tr("Same as default"),
            }
        }
        // What the user's own file gave the language in front, in that file's
        // words, so the row and the file spell the same thing. `None` is a
        // dialog opened without a document: the row is about one language and
        // there is no language for it to be about.
        Row::LanguageAdditions => match language {
            None => tr("No document").to_string(),
            Some(name) => {
                let line = crate::userlang::line(name);
                if line.is_empty() {
                    tr("None").to_string()
                } else {
                    line
                }
            }
        },
        Row::CurrentLine => tr(settings.current_line.label()).to_string(),
        Row::CaretStyle => tr(settings.caret.label()).to_string(),
        // Nought is not a period of no milliseconds, it is the caret held still:
        // the row says which of the two it is rather than showing a number the
        // reader has to know how to read.
        Row::CaretBlink => {
            if settings.caret_blink_ms == 0 {
                tr("Steady").to_string()
            } else {
                format!("{} ms", settings.caret_blink_ms)
            }
        }
        Row::FrameWidth => format!("{} px", settings.frame_width),
        Row::ScrollBeyond => on_off(settings.scroll_beyond),
        Row::VirtualSpace => tr(settings.virtual_space.label()).to_string(),
        Row::EdgeColumns => {
            let columns = settings.edges();
            if columns.is_empty() {
                tr("Off").to_string()
            } else {
                columns
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<String>>()
                    .join(" ")
            }
        }
        Row::EdgeBackground => on_off(settings.edge_background),
        Row::ChangeHistory => on_off(settings.change_history),
        Row::Wrap => on_off(settings.wrap),
        Row::FileStatus => tr(settings.file_status.label()).to_string(),
        Row::UpdateSilently => on_off(settings.update_silently),
        Row::ScrollAfterReload => on_off(settings.scroll_after_reload),
        Row::AutoCloseTags => on_off(settings.auto_close_tags),
        Row::SearchHiddenFolders => on_off(settings.search_hidden),
        Row::SearchDepth => format!("{}", settings.search_depth),
        Row::Minimap => on_off(settings.minimap),
        Row::Animations => on_off(settings.animations),
        Row::SmoothScrolling => on_off(settings.smooth_scrolling),
        Row::Motion => tr(settings.motion.label()).to_string(),
        Row::Inertia => on_off(settings.inertia),
        Row::Menus => on_off(settings.smooth_menus),
        Row::ThemeFade => on_off(settings.theme_fade),
        Row::CrossFade => on_off(settings.cross_fade),
        Row::PanelSlide => on_off(settings.panel_slide),
        Row::PaneFade => on_off(settings.pane_fade),
        Row::Transition => settings.transition.label().to_string(),
        Row::ChromeOpacity => format!("{} %", settings.chrome_opacity),
        Row::PageTurn => on_off(settings.page_turn),
        Row::TiltedPanels => on_off(settings.tilted_panels),
        Row::Glass => on_off(settings.glass),
        Row::MotionBlur => on_off(settings.motion_blur),
        Row::VisualEffects => on_off(settings.visual_effects),
        Row::WindowOpacity => format!("{} %", settings.window_opacity),
        Row::PanelShadows => on_off(settings.panel_shadows),
        Row::Backdrop => on_off(settings.backdrop),
        Row::Grain => on_off(settings.grain),
        Row::CaretGlow => on_off(settings.caret_glow),
        Row::Crt => on_off(settings.crt),
        Row::Sfx => on_off(settings.sfx),
        Row::SfxOptions => tr("Edit...").to_string(),
        Row::SfxRipple => on_off(settings.sfx_ripple),
        Row::SfxSparks => on_off(settings.sfx_sparks),
        Row::SfxWick => on_off(settings.sfx_wick),
        Row::Toolbar => on_off(settings.toolbar),
        // How many buttons are hidden, because the row is a way into a list
        // rather than a value: "Edit..." says nothing about what was edited
        // last time, and this row is the only place that count is written. A
        // number followed by one word rather than a sentence, so a language
        // that counts in another way still reads.
        Row::ToolbarButtons => match settings.toolbar_hidden.len() {
            0 => tr("Edit...").to_string(),
            count => format!("{count} {}", tr("hidden")),
        },
        Row::HideMenuBar => on_off(settings.hide_menu_bar),
        Row::MenuButtons => on_off(settings.menu_buttons),
        Row::HideStatusBar => on_off(settings.hide_status_bar),
        Row::FunctionList => on_off(settings.function_list),
        Row::TabLayout => tr(settings.tab_layout.label()),
        Row::TabDoubleClickCloses => on_off(settings.tab_double_click_closes),
        Row::TabExitOnLast => on_off(settings.tab_exit_on_last),
        Row::TabLabelLength => {
            if settings.tab_label_length == 0 {
                tr("No limit")
            } else {
                format!("{}", settings.tab_label_length)
            }
        }
        Row::VolatileFind => on_off(settings.volatile_find),
        Row::FloatingSearch => on_off(settings.find_floating),
        Row::SmartHighlighting => on_off(settings.smart_highlight),
        Row::SmartMatchCase => on_off(settings.smart_case),
        Row::SmartWholeWord => on_off(settings.smart_word),
        Row::SmartFollowsFind => on_off(settings.smart_follow_find),
        Row::Playground => on_off(settings.playground),
        Row::PlaygroundAfter => {
            if settings.playground_after == 0 {
                tr("Never")
            } else {
                format!("{} min", settings.playground_after)
            }
        }
        Row::Backup => tr(settings.backup_mode.label()).to_string(),
        Row::BackupDirectory => {
            if settings.backup_dir.is_empty() {
                tr("Off")
            } else {
                settings.backup_dir.clone()
            }
        }
        Row::WordChars => {
            if settings.word_chars.is_empty() {
                tr("Default")
            } else {
                settings.word_chars.clone()
            }
        }
        Row::AutoPairs => {
            let pairs = settings.auto_pairs();
            if pairs.is_default() {
                tr("Default")
            } else if pairs.is_empty() {
                tr("Off")
            } else {
                pairs.summary()
            }
        }
        Row::Autosave => {
            if settings.autosave_seconds == 0 {
                tr("Off")
            } else {
                format!("{} s", settings.autosave_seconds)
            }
        }
        Row::Language => languages
            .iter()
            .find(|(file, _)| {
                file.as_str() == settings.language.as_deref().unwrap_or("")
            })
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| "English".to_string()),
        Row::FileDialog => tr(settings.file_dialog.label()).to_string(),
        Row::RememberInaccessible => on_off(settings.remember_inaccessible),
        Row::AppendExtension => on_off(settings.append_extension),
        Row::DefaultDirectory => tr(settings.default_directory.label()).to_string(),
        Row::RecentCount => format!("{}", settings.recent_count),
        Row::RecentSubmenu => on_off(settings.recent_submenu),
        Row::SaveAllConfirm => on_off(settings.save_all_confirm),
        Row::FollowSymlinks => on_off(settings.follow_symlinks),
        Row::NewDocumentAtStartup => on_off(settings.new_document_at_startup),
        // Empty is the box unticked: no extension is a session, and every file
        // opens as a document.
        Row::SessionExt => {
            if settings.session_ext.is_empty() {
                tr("Off")
            } else {
                settings.session_ext.clone()
            }
        }
        Row::WorkspaceExt => {
            if settings.workspace_ext.is_empty() {
                tr("Off")
            } else {
                settings.workspace_ext.clone()
            }
        }
        Row::MultiInstance => tr(settings.multi_instance.label()).to_string(),
        Row::DateReverse => on_off(settings.datetime_reverse),
        // The pattern as typed rather than as formatted: `%Y-%m-%d` is what the
        // row holds, and an empty one falls back to the pattern this build
        // started with rather than to nothing.
        Row::DateFormat => {
            if settings.datetime_format.is_empty() {
                tr("Default")
            } else {
                settings.datetime_format.clone()
            }
        }
        Row::LargeFile => on_off(settings.large_file),
        Row::LargeFileSize => format!("{} MB", settings.large_mb),
        Row::AllowComplete => on_off(settings.large_allow_complete),
        Row::AllowSmart => on_off(settings.large_allow_smart),
        Row::AllowBrace => on_off(settings.large_allow_brace),
        Row::AutoComplete => on_off(settings.auto_complete),
        Row::AutoCompleteChars => format!("{}", settings.auto_complete_chars),
        Row::AutoCompleteMiddle => on_off(settings.auto_complete_middle),
        Row::AutoCompleteNumbers => on_off(settings.auto_complete_ignore_numbers),
        Row::AutoCompleteSingle => on_off(settings.auto_complete_single),
        Row::AutoCompleteStatus => {
            let label = settings.auto_complete_status.label();
            tr(label).to_string()
        }
        Row::ApiFile => on_off(settings.api_file),
        Row::Vocabulary => on_off(settings.vocabulary),
        Row::Ime => on_off(settings.ime),
        Row::NewEol => tr(settings.new_eol.label()).to_string(),
        Row::NewEncoding => settings.new_encoding.name().to_string(),
        Row::NewLanguage => match settings.new_language.as_deref() {
            Some(name) => name.to_string(),
            None => tr("None (Normal Text)").to_string(),
        },
        Row::Shortcuts => tr("Edit..."),
    }
}

/// Steps a row, and says whether that changed anything.
///
/// Every number here has a floor and a ceiling and five of them also have a
/// step: five seconds for the autosave, one minute for the playground, one for
/// the tab width. They are in this function rather than in each dialog so that a
/// terminal's arrow key and a window's arrow key land on the same values -- the
/// bounds are what a settings file is written against, and two copies of them
/// would mean two settings files that disagree.
pub fn adjust(
    settings: &mut Settings,
    row: Row,
    delta: i32,
    languages: &[(String, String)],
) -> bool {
    adjust_for(settings, row, delta, languages, None)
}

/// Steps a row, with the document in front's language in hand.
///
/// The per-language rows step through `Same as default` and then the values, and
/// stepping past either end of the list stops there: a language that has been
/// put back on the default is one press away from a width of its own again, and
/// wrapping would take two.
pub fn adjust_for(
    settings: &mut Settings,
    row: Row,
    delta: i32,
    languages: &[(String, String)],
    language: Option<&str>,
) -> bool {
    let before = settings.clone();
    match row {
        // Fifty values, so it steps rather than toggles. Stepping is a way of
        // naming a built-in palette, so it puts a file theme down for the same
        // reason the picker does: the file would otherwise stay on screen and
        // the row would look like it did nothing.
        Row::Theme => {
            settings.theme = if delta >= 0 {
                settings.theme.next()
            } else {
                settings.theme.previous()
            };
            settings.theme_path = None;
        }
        // Eight values with no off position among them, so it steps and stops at
        // each end rather than wrapping: a reader stepping down from Black wants
        // Red, not a ring that turns Black again after Customized.
        Row::Tone => {
            let all = crate::tone::Tone::ALL;
            let at = all
                .iter()
                .position(|tone| *tone == settings.tone)
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.tone = all[next];
        }
        Row::FontSize => {
            let size = settings.font_size + delta as f32;
            settings.font_size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        }
        Row::UiFontSize => {
            let size = settings.ui_font_size + delta as f32;
            settings.ui_font_size = size.clamp(MIN_UI_FONT_SIZE, MAX_UI_FONT_SIZE);
        }
        Row::Ligatures => settings.ligatures = !settings.ligatures,
        Row::UiScale => {
            // A short list of choices rather than a number: "follow the
            // display" has no numeric form, and the point of the row is to
            // reach a readable size in one or two presses.
            let all = UiScale::ALL;
            let at = all
                .iter()
                .position(|choice| *choice == UiScale(settings.ui_scale))
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.ui_scale = all[next].0;
        }
        Row::TabWidth => {
            let width = settings.tab_width as i32 + delta;
            settings.tab_width =
                width.clamp(MIN_TAB_WIDTH as i32, MAX_TAB_WIDTH as i32) as u16;
        }
        // Two and three values that both dialogs name, so they step rather than
        // switch: `Off` for `Tab character` would be a lie about what the key does.
        Row::IndentUsing => {
            let all = crate::settings::IndentUsing::ALL;
            let at = all
                .iter()
                .position(|using| *using == settings.indent_using)
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.indent_using = all[next];
        }
        Row::BackspaceUnindents => settings.backspace_unindents = !settings.backspace_unindents,
        Row::AutoIndent => {
            let all = crate::settings::AutoIndent::ALL;
            let at = all
                .iter()
                .position(|mode| *mode == settings.auto_indent)
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.auto_indent = all[next];
        }
        // Typed rather than stepped: the row opens a field and has nothing of
        // its own to change.
        Row::LanguageAdditions => {}
        // Nothing to change without a language to change it for.
        Row::LanguageTabWidth => {
            if let Some(language) = language {
                let mut over = settings.indent_override(Some(language));
                // The list is `default`, then the widths, in one step order: a
                // `None` is one press below the narrowest stop.
                let all = std::iter::once(None)
                    .chain((MIN_TAB_WIDTH..=MAX_TAB_WIDTH).map(Some))
                    .collect::<Vec<Option<u16>>>();
                let at = all
                    .iter()
                    .position(|width| *width == over.tab_width)
                    .unwrap_or(0) as i32;
                let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
                over.tab_width = all[next];
                settings.set_indent_override(language, over);
            }
        }
        Row::LanguageIndentUsing => {
            if let Some(language) = language {
                let mut over = settings.indent_override(Some(language));
                let all = [
                    None,
                    Some(crate::settings::IndentUsing::Space),
                    Some(crate::settings::IndentUsing::Tab),
                ];
                let at = all
                    .iter()
                    .position(|using| *using == over.indent_using)
                    .unwrap_or(0) as i32;
                let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
                over.indent_using = all[next];
                settings.set_indent_override(language, over);
            }
        }
        // Three values and none of them is the off position of another, so it
        // steps rather than toggles.
        Row::CurrentLine => {
            let all = crate::settings::CurrentLine::ALL;
            let at = all
                .iter()
                .position(|mode| *mode == settings.current_line)
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.current_line = all[next];
        }
        Row::CaretStyle => {
            let all = crate::settings::CaretStyle::ALL;
            let at = all
                .iter()
                .position(|style| *style == settings.caret)
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.caret = all[next];
        }
        // A hundred milliseconds a press, which is what makes the slider go
        // from a steady caret to the slowest blink and back in two presses.
        Row::CaretBlink => {
            let period = settings.caret_blink_ms as i32 + delta * BLINK_STEP_MS as i32;
            settings.caret_blink_ms =
                period.clamp(MIN_BLINK_MS as i32, MAX_BLINK_MS as i32) as u32;
        }
        Row::FrameWidth => {
            let width = settings.frame_width as i32 + delta;
            settings.frame_width = width.clamp(MIN_FRAME_WIDTH as i32, MAX_FRAME_WIDTH as i32) as u16;
        }
        Row::ScrollBeyond => settings.scroll_beyond = !settings.scroll_beyond,
        // The manual's three answers, and the middle one is why this is not a
        // switch: a value of its own, not the absence of another.
        Row::VirtualSpace => {
            let all = crate::settings::VirtualSpace::ALL;
            let at = all
                .iter()
                .position(|value| *value == settings.virtual_space)
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.virtual_space = all[next];
        }
        // A list of columns, opened as a field like the other three.
        Row::EdgeColumns => {}
        Row::EdgeBackground => settings.edge_background = !settings.edge_background,
        Row::ChangeHistory => settings.change_history = !settings.change_history,
        Row::Wrap => settings.wrap = !settings.wrap,
        // Three values, and none of them is an off position of the others, so
        // it steps rather than toggles -- `Disable` on a switch would read as
        // the off state of a feature that is really a choice of scope.
        Row::FileStatus => {
            let all = crate::settings::FileStatus::ALL;
            let at = all
                .iter()
                .position(|mode| *mode == settings.file_status)
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.file_status = all[next];
        }
        Row::UpdateSilently => settings.update_silently = !settings.update_silently,
        Row::ScrollAfterReload => settings.scroll_after_reload = !settings.scroll_after_reload,
        Row::AutoCloseTags => settings.auto_close_tags = !settings.auto_close_tags,
        Row::SearchHiddenFolders => settings.search_hidden = !settings.search_hidden,
        Row::SearchDepth => {
            // One folder a press, and never below one: a walk that cannot
            // leave the root is not a search of a tree.
            let depth = i32::from(settings.search_depth) + delta;
            settings.search_depth =
                depth.clamp(i32::from(MIN_SEARCH_DEPTH), i32::from(MAX_SEARCH_DEPTH)) as u8;
        }
        Row::Minimap => settings.minimap = !settings.minimap,
        Row::Animations => settings.animations = !settings.animations,
        Row::SmoothScrolling => settings.smooth_scrolling = !settings.smooth_scrolling,
        Row::Inertia => settings.inertia = !settings.inertia,
        Row::Menus => settings.smooth_menus = !settings.smooth_menus,
        Row::ThemeFade => settings.theme_fade = !settings.theme_fade,
        Row::CrossFade => settings.cross_fade = !settings.cross_fade,
        Row::PanelSlide => settings.panel_slide = !settings.panel_slide,
        Row::PaneFade => settings.pane_fade = !settings.pane_fade,
        Row::VisualEffects => settings.visual_effects = !settings.visual_effects,
        Row::PanelShadows => settings.panel_shadows = !settings.panel_shadows,
        Row::Backdrop => settings.backdrop = !settings.backdrop,
        Row::Grain => settings.grain = !settings.grain,
        Row::CaretGlow => settings.caret_glow = !settings.caret_glow,
        Row::Crt => settings.crt = !settings.crt,
        Row::Sfx => settings.sfx = !settings.sfx,
        Row::SfxRipple => settings.sfx_ripple = !settings.sfx_ripple,
        Row::SfxSparks => settings.sfx_sparks = !settings.sfx_sparks,
        Row::SfxWick => settings.sfx_wick = !settings.sfx_wick,
        // Five steps at a time through the range that is still usable: below
        // about half the text stops reading, whatever the palette.
        Row::WindowOpacity => {
            let at = i32::from(settings.window_opacity);
            let next = at + delta * 5;
            settings.window_opacity = if next < 50 {
                100
            } else if next > 100 {
                50
            } else {
                next as u8
            };
        }
        // A choice of four, not a switch: none of them is another's off
        // position, and the row steps through them like the caret's shape.
        // The same lap as the window's opacity, a shorter scale: the chrome
        // stops at 85, because a menu you can read the document through has
        // stopped being a menu.
        Row::PageTurn => settings.page_turn = !settings.page_turn,
        Row::TiltedPanels => settings.tilted_panels = !settings.tilted_panels,
        Row::Glass => settings.glass = !settings.glass,
        Row::MotionBlur => settings.motion_blur = !settings.motion_blur,
        Row::ChromeOpacity => {
            let next = i32::from(settings.chrome_opacity) + delta * 5;
            settings.chrome_opacity = if next < 85 {
                100
            } else if next > 100 {
                85
            } else {
                next as u8
            };
        }
        Row::Transition => {
            let all = crate::glide::Transition::ALL;
            let at = all
                .iter()
                .position(|transition| *transition == settings.transition)
                .unwrap_or(0) as i32;
            let next = (at + delta).rem_euclid(all.len() as i32) as usize;
            settings.transition = all[next];
        }
        Row::Motion => {
            let all = crate::glide::Motion::ALL;
            let at = all
                .iter()
                .position(|motion| *motion == settings.motion)
                .unwrap_or(0) as i32;
            let next = (at + delta).rem_euclid(all.len() as i32) as usize;
            settings.motion = all[next];
        }
        Row::Toolbar => settings.toolbar = !settings.toolbar,
        Row::HideMenuBar => settings.hide_menu_bar = !settings.hide_menu_bar,
        Row::MenuButtons => settings.menu_buttons = !settings.menu_buttons,
        Row::HideStatusBar => settings.hide_status_bar = !settings.hide_status_bar,
        Row::FunctionList => settings.function_list = !settings.function_list,
        Row::TabLayout => settings.tab_layout = settings.tab_layout.next(),
        Row::TabDoubleClickCloses => {
            settings.tab_double_click_closes = !settings.tab_double_click_closes;
        }
        Row::TabExitOnLast => settings.tab_exit_on_last = !settings.tab_exit_on_last,
        Row::TabLabelLength => {
            let length = settings.tab_label_length as i32 + delta;
            settings.tab_label_length = length.clamp(0, MAX_TAB_LABEL as i32) as usize;
        }
        Row::VolatileFind => settings.volatile_find = !settings.volatile_find,
        Row::FloatingSearch => settings.find_floating = !settings.find_floating,
        Row::SmartHighlighting => settings.smart_highlight = !settings.smart_highlight,
        Row::SmartMatchCase => settings.smart_case = !settings.smart_case,
        Row::SmartWholeWord => settings.smart_word = !settings.smart_word,
        Row::SmartFollowsFind => settings.smart_follow_find = !settings.smart_follow_find,
        Row::Playground => settings.playground = !settings.playground,
        Row::PlaygroundAfter => {
            // One minute a press: an idle time is not something anyone
            // tunes in five-second steps.
            let minutes = settings.playground_after as i32 + delta;
            settings.playground_after = minutes
                .clamp(MIN_PLAYGROUND_MINUTES as i32, MAX_PLAYGROUND_MINUTES as i32)
                as u32;
        }
        // A path, not a value to step: the row opens a field instead.
        Row::BackupDirectory => {}
        // A list of characters, for the same reason.
        Row::WordChars => {}
        // And a list of pairs, for the third time.
        Row::AutoPairs => {}
        // Three values rather than two, so it steps rather than toggles.
        Row::Backup => {
            settings.backup_mode = if delta >= 0 {
                settings.backup_mode.next()
            } else {
                settings.backup_mode.previous()
            };
        }
        Row::Autosave => {
            // Five-second steps: one second at a time would take sixty
            // presses to reach a minute, and nobody wants a one-second
            // autosave anyway.
            let seconds = settings.autosave_seconds as i32 + delta * 5;
            settings.autosave_seconds =
                seconds.clamp(MIN_AUTOSAVE as i32, MAX_AUTOSAVE as i32) as u32;
        }
        // Two values, but a switch would read as on/off and neither choice
        // is the off one: both dialogs work.
        Row::FileDialog => {
            settings.file_dialog = if delta >= 0 {
                settings.file_dialog.next()
            } else {
                let all = FileDialog::ALL;
                let at = all
                    .iter()
                    .position(|mode| *mode == settings.file_dialog)
                    .unwrap_or(0);
                all[(at + all.len() - 1) % all.len()]
            };
        }
        Row::RememberInaccessible => {
            settings.remember_inaccessible = !settings.remember_inaccessible
        }
        Row::AppendExtension => settings.append_extension = !settings.append_extension,
        // Two values, and neither is the off one: both places to start work.
        Row::DefaultDirectory => settings.default_directory = settings.default_directory.next(),
        // One at a time, clamped at both ends: the field is a count a user
        // arrives at by knowing roughly how many files they keep, and a step of
        // five would jump straight past it.
        Row::RecentCount => {
            let count = settings.recent_count as i32 + delta;
            settings.recent_count = count.clamp(1, crate::settings::MAX_RECENT_ROWS as i32) as usize;
        }
        Row::RecentSubmenu => settings.recent_submenu = !settings.recent_submenu,
        Row::SaveAllConfirm => settings.save_all_confirm = !settings.save_all_confirm,
        Row::FollowSymlinks => settings.follow_symlinks = !settings.follow_symlinks,
        Row::NewDocumentAtStartup => {
            settings.new_document_at_startup = !settings.new_document_at_startup
        }
        // An extension, not a value to step: the row opens a field instead.
        Row::SessionExt => {}
        Row::WorkspaceExt => {}
        // Three values and none of them is the off position of another, so it
        // steps rather than toggles -- `Never` on a switch would read as the off
        // state of a choice whose first value is the default.
        Row::MultiInstance => {
            let all = crate::settings::MultiInstance::ALL;
            let at = all
                .iter()
                .position(|mode| *mode == settings.multi_instance)
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.multi_instance = all[next];
        }
        Row::DateReverse => settings.datetime_reverse = !settings.datetime_reverse,
        // A pattern is typed rather than stepped, so the row opens the prompt
        // and has nothing of its own to change.
        Row::DateFormat => {}
        Row::LargeFile => settings.large_file = !settings.large_file,
        // One megabyte a press, clamped at both ends: the field is a size a
        // reader knows roughly, and a step of ten would jump past the file they
        // are trying to stop the editor from highlighting.
        Row::LargeFileSize => {
            let size = settings.large_mb as i32 + delta;
            settings.large_mb =
                size.clamp(MIN_LARGE_MB as i32, MAX_LARGE_MB as i32) as u32;
        }
        // The manual's three `Allow ...` boxes under the size: what a document
        // over the ceiling is still worth doing. Switches, so `delta` is not
        // read -- every press flips, as on every other switch.
        Row::AllowComplete => {
            settings.large_allow_complete = !settings.large_allow_complete
        }
        Row::AllowSmart => settings.large_allow_smart = !settings.large_allow_smart,
        Row::AllowBrace => settings.large_allow_brace = !settings.large_allow_brace,
        // The manual's Auto-Completion page: four boxes and one number, stepped
        // the way every other switch and number in this list is.
        Row::AutoComplete => settings.auto_complete = !settings.auto_complete,
        Row::AutoCompleteChars => {
            let count = settings.auto_complete_chars as i32 + delta;
            settings.auto_complete_chars =
                count.clamp(MIN_AUTO_COMPLETE as i32, MAX_AUTO_COMPLETE as i32) as usize;
        }
        Row::AutoCompleteMiddle => {
            settings.auto_complete_middle = !settings.auto_complete_middle
        }
        Row::AutoCompleteNumbers => {
            settings.auto_complete_ignore_numbers = !settings.auto_complete_ignore_numbers
        }
        Row::AutoCompleteSingle => {
            settings.auto_complete_single = !settings.auto_complete_single
        }
        // Three values, so it steps: the switch above says whether the list
        // opens at all, and this one says what is in it when it does.
        Row::AutoCompleteStatus => {
            let all = crate::settings::AutoStatus::ALL;
            let at = all
                .iter()
                .position(|status| *status == settings.auto_complete_status)
                .unwrap_or(0) as i32;
            let next = (at + delta).clamp(0, all.len() as i32 - 1) as usize;
            settings.auto_complete_status = all[next];
        }
        Row::ApiFile => settings.api_file = !settings.api_file,
        Row::Vocabulary => settings.vocabulary = !settings.vocabulary,
        Row::Ime => settings.ime = !settings.ime,
        Row::Language => {
            // Clamped, not wrapped: a language list is short and a wrap
            // from the last entry back to English reads as a mistake.
            let current = languages
                .iter()
                .position(|(file, _)| {
                    file.as_str() == settings.language.as_deref().unwrap_or("")
                })
                .unwrap_or(0) as i32;
            let last = languages.len() as i32 - 1;
            let next = (current + delta).clamp(0, last) as usize;
            let file = languages[next].0.clone();
            settings.language = if file.is_empty() { None } else { Some(file) };
        }
        // Nothing to step through: the row opens a list or a dialog instead.
        Row::NewEol | Row::NewEncoding | Row::NewLanguage | Row::FontFamily => {}
        // The three that open something -- a list, a window, a dialog -- hold no
        // value of their own, so stepping them changes nothing.
        Row::Shortcuts | Row::ToolbarButtons | Row::SfxOptions => {}
    }
    *settings != before
}

/// Stores what was typed into the Custom Backup Directory row.
///
/// The field is kept as typed rather than as resolved, so a `~` stays readable
/// in the settings file; `nn_core::backup::custom_dir` is what turns it into a
/// directory, and it is the same call the save itself makes. Returns whether
/// anything changed, or the sentence to say when the path cannot be used.
pub fn set_backup_dir(settings: &mut Settings, typed: &str) -> Result<bool, &'static str> {
    let text = typed.trim();
    nn_core::backup::custom_dir(text)?;
    let before = settings.backup_dir.clone();
    settings.backup_dir = text.to_string();
    Ok(settings.backup_dir != before)
}

/// The sentence said when a space is typed into the Word Characters row.
///
/// The manual's own warning, said as one line rather than as a paragraph: a
/// space is already a unit a double click takes whole, and a word character that
/// a whole-word search could not step over would make `foo bar` one word.
pub const NO_SPACE: &str = "a space cannot be a word character";

/// Stores what was typed into the Word Characters row.
///
/// Kept as typed, with the spaces refused rather than dropped silently: a reader
/// who typed `, -` meant something by it, and a field that quietly wrote `, -` as
/// `,-` would be a field they had to check. Everything else is the list it looks
/// like -- `word_chars` is the whole addition, not an append.
pub fn set_word_chars(settings: &mut Settings, typed: &str) -> Result<bool, &'static str> {
    if typed.chars().any(char::is_whitespace) {
        return Err(NO_SPACE);
    }
    let before = settings.word_chars.clone();
    settings.word_chars = typed.to_string();
    Ok(settings.word_chars != before)
}

/// Stores what was typed into the Vertical Edges row.
///
/// Kept as typed rather than as parsed, which is what the manual's box does: a
/// reader who typed `80 eighty` sees their word again the next time they open
/// the field, and `Settings::edges` is the one place that decides it draws
/// nothing. Returns whether anything changed.
pub fn set_edge_columns(settings: &mut Settings, typed: &str) -> bool {
    let before = settings.edge_columns.clone();
    settings.edge_columns = typed.trim().to_string();
    settings.edge_columns != before
}

/// Stores what was typed into the Auto-Insert Pairs row.
///
/// The line is the pairs themselves, spaced, and it is written back in the one
/// form the row shows: `() [] {}` is one answer however it was spaced, so a
/// reader who typed `[]  ()` gets the same list as `() []`. A pair that cannot
/// be held is refused with the sentence that says why, rather than quietly
/// dropped -- the three of them are the field's own length, letters, and the
/// three-custom limit.
pub fn set_auto_pairs(settings: &mut Settings, typed: &str) -> Result<bool, &'static str> {
    let pairs = nn_core::AutoPairs::parse(typed)?;
    let before = settings.auto_pairs.clone();
    settings.auto_pairs = pairs.describe();
    Ok(settings.auto_pairs != before)
}

/// Why a Session File Extension answer is refused when it is not one.
pub const NOT_AN_EXTENSION: &str = "an extension has no dot, space or separator";

/// Stores what was typed into the Session File Extension row.
///
/// Trimmed and stripped of the dot the manual tells a reader not to type, so
/// `nps`, ` .nps ` and `NPS` all come back as the same setting and the file
/// carries the same one line. A space, a dot or a separator inside the answer is
/// refused with the sentence that says why rather than stored: an extension is
/// one segment of a name, and a field that accepted `nps old` would match
/// nothing and look like it had worked. Empty is an answer -- it puts the
/// unticked row back, where every file is a document.
pub fn set_session_ext(settings: &mut Settings, typed: &str) -> Result<bool, &'static str> {
    set_extension(&mut settings.session_ext, typed)
}

/// Stores what was typed into the Workspace File Extension row.
///
/// The same rule as [`set_session_ext`], on the other setting: the two rows are
/// read by the same comparison and write the same shape of line, so a reader
/// who has learned one has learned both.
pub fn set_workspace_ext(settings: &mut Settings, typed: &str) -> Result<bool, &'static str> {
    set_extension(&mut settings.workspace_ext, typed)
}

/// Stores what was typed into the Custom Date Time Format row.
///
/// Nothing is refused: a `strftime` reader copies what it does not know through
/// unchanged, so a typo shows up in the stamp the reader is about to insert,
/// where they can see it, rather than in a refusal they cannot act on. The text
/// is trimmed -- a pattern is a pattern, and a trailing space is invisible in the
/// field -- and an empty one goes back to
/// [`crate::settings::DEFAULT_DATETIME_FORMAT`], which is the shape
/// [`crate::settings::Settings::datetime_pattern`] inserts for it.
pub fn set_datetime_format(settings: &mut Settings, typed: &str) -> bool {
    let typed = typed.trim();
    let before = settings.datetime_format.clone();
    settings.datetime_format = if typed.is_empty() {
        crate::settings::DEFAULT_DATETIME_FORMAT.to_string()
    } else {
        typed.to_string()
    };
    settings.datetime_format != before
}

/// The one rule both extension rows are answered with.
fn set_extension(field: &mut String, typed: &str) -> Result<bool, &'static str> {
    let typed = typed.trim();
    let typed = typed.strip_prefix('.').unwrap_or(typed);
    if typed.contains(|ch: char| ch.is_whitespace() || ch == '.' || ch == '/' || ch == '\\') {
        return Err(NOT_AN_EXTENSION);
    }
    let before = field.clone();
    *field = typed.to_string();
    Ok(*field != before)
}

// ---- the three new-document lists -----------------------------------------

/// Every encoding the New Document row offers.
///
/// The four the Encoding menu keeps at the top of the file list, then the 41
/// code pages the Character sets submenu holds, in the same order: a settings
/// file written by one list and read by the other has to agree about what an
/// index means.
pub fn encodings() -> Vec<Encoding> {
    let mut all = vec![
        Encoding::Utf8,
        Encoding::Utf8Bom,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
    ];
    all.extend(CodePage::ALL.into_iter().map(Encoding::CodePage));
    all
}

/// The languages the New Document row offers: plain first, then the table.
///
/// Built-in languages only. A user-defined language is a file on disk that the
/// preferences dialog does not read, and a list that changed length when a
/// language file was dropped in a folder would be a list whose saved index
/// means something else tomorrow -- which is why the row stores a name.
pub fn languages() -> Vec<&'static str> {
    std::iter::once("None (Normal Text)")
        .chain(nn_core::LANGS.iter().map(|spec| spec.name))
        .collect()
}

/// The rows whose label holds `search`, in the list's own order.
///
/// Both spellings are matched: the English label and the one the reader's
/// language draws. A reader whose dialog says `Langue` types `langue`, and one
/// whose dialog says `Language` types `language`, and they are looking at the
/// same row -- a search that answered only one of them would be a search that
/// stopped working when the language changed.
///
/// An empty search is the whole list rather than none of it, so the caller can
/// pass a freshly opened dialog's empty string straight in.
///
/// `offers` is the words a row is about rather than the word it is called: the
/// face the `Font Family` row would let you pick, the translations behind
/// `Language`, the number a row stands at. A reader hunting for Swahili types
/// Swahili, and a search that answered only the row's own name would hide the
/// one row that has it -- the value in force is `English`, which is the wrong
/// word to match. It is deliberately not every entry of every list: `GraphQL`
/// lives in the document-language list, and a search for `gra` that answered
/// with that row as well as the `Grain` switch would be a search that stopped
/// narrowing.
pub fn rows_matching(
    search: &str,
    translated: impl Fn(Row) -> String,
    offers: impl Fn(Row) -> String,
) -> Vec<Row> {
    let needle = search.trim().to_lowercase();
    if needle.is_empty() {
        return Row::ALL.to_vec();
    }
    Row::ALL
        .iter()
        .copied()
        .filter(|row| {
            row.label().to_lowercase().contains(&needle)
                || translated(*row).to_lowercase().contains(&needle)
                || offers(*row).to_lowercase().contains(&needle)
        })
        .collect()
}

/// The values a row that opens a list offers, top to bottom.
///
/// Empty for a row that opens no list. The order is the contract between this
/// function and [`choose`], and a test walks every index of every row to keep
/// the two in step.
pub fn choices(row: Row) -> Vec<String> {
    match row {
        Row::NewEol => EolMode::ALL
            .iter()
            .map(|mode| mode.label().to_string())
            .collect(),
        Row::NewEncoding => encodings()
            .iter()
            .map(|encoding| encoding.name().to_string())
            .collect(),
        Row::NewLanguage => languages().iter().map(|name| name.to_string()).collect(),
        _ => Vec::new(),
    }
}

/// Which of [`choices`] the settings hold, for a row that opens a list.
pub fn choice_of(settings: &Settings, row: Row) -> usize {
    match row {
        Row::NewEol => EolMode::ALL
            .iter()
            .position(|mode| *mode == settings.new_eol)
            .unwrap_or(0),
        Row::NewEncoding => encodings()
            .iter()
            .position(|encoding| *encoding == settings.new_encoding)
            .unwrap_or(0),
        Row::NewLanguage => settings
            .new_language
            .as_deref()
            .and_then(|name| languages().iter().position(|one| *one == name))
            .unwrap_or(0),
        _ => 0,
    }
}

/// An empty document as the three New Document rows describe it.
///
/// Both front-ends open every blank page through this -- the one at startup, New,
/// and the tab that takes the place of the last one closed -- so the three
/// settings hold for all of them and not only for the one New makes.
///
/// The two setters dirty a document, because changing the line endings of a file
/// an editor already holds is an edit. A document being created is not edited by
/// the preferences it is created with, so it starts clean: a brand new tab marked
/// `*` would be a lie about unsaved work.
pub fn new_document(settings: &Settings) -> Document {
    let mut doc = Document::new();
    doc.set_eol(settings.new_eol);
    doc.set_encoding(settings.new_encoding);
    doc.mark_clean();
    doc
}

/// Puts entry `index` of [`choices`] in force. Returns whether it changed.
pub fn choose(settings: &mut Settings, row: Row, index: usize) -> bool {
    let before = settings.clone();
    match row {
        Row::NewEol => match EolMode::ALL.get(index) {
            Some(mode) => settings.new_eol = *mode,
            None => return false,
        },
        Row::NewEncoding => match encodings().get(index) {
            Some(encoding) => settings.new_encoding = *encoding,
            None => return false,
        },
        Row::NewLanguage => match languages().get(index) {
            Some(name) if *name == "None (Normal Text)" => settings.new_language = None,
            Some(name) => settings.new_language = Some((*name).to_string()),
            None => return false,
        },
        _ => return false,
    }
    *settings != before
}

use nn_core::codepage::CodePage;
use nn_core::{Document, Encoding, EolMode};

use crate::settings::{FileDialog, Settings, UiScale, BLINK_STEP_MS, MAX_AUTOSAVE,
    MAX_AUTO_COMPLETE, MAX_BLINK_MS, MAX_FONT_SIZE, MAX_FRAME_WIDTH, MAX_LARGE_MB,
    MAX_PLAYGROUND_MINUTES, MAX_SEARCH_DEPTH, MAX_TAB_LABEL, MAX_TAB_WIDTH,
    MAX_UI_FONT_SIZE, MIN_AUTOSAVE, MIN_AUTO_COMPLETE, MIN_BLINK_MS, MIN_FONT_SIZE,
    MIN_FRAME_WIDTH, MIN_LARGE_MB,
    MIN_PLAYGROUND_MINUTES, MIN_SEARCH_DEPTH, MIN_TAB_WIDTH, MIN_UI_FONT_SIZE};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_appears_once() {
        assert_eq!(Row::ALL.len(), ROWS);
        for (at, row) in Row::ALL.iter().enumerate() {
            assert!(
                !Row::ALL[..at].contains(row),
                "{row:?} is in the list twice",
            );
        }
    }

    #[test]
    fn the_tone_row_sits_beside_the_theme_and_steps_through_the_eight_tones() {
        // The two rows are one choice -- Notepad++'s Dark Mode -- so the theme
        // is first and the tone is the next line down.
        assert_eq!(Row::ALL[0], Row::Theme);
        assert_eq!(Row::ALL[1], Row::Tone);
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert!(
            !Row::Tone.is_switch(),
            "a switch would say Black is the off state of Red"
        );
        assert!(!Row::Tone.is_action());
        assert!(
            !Row::Tone.opens_picker(),
            "eight values is a list a reader can hold in their head"
        );
        assert_eq!(
            value_of(&settings, Row::Tone, &languages, &identity),
            "Black"
        );
        // Down the list, stopping at the hand-picked one.
        for tone in crate::tone::Tone::ALL.into_iter().skip(1) {
            assert!(adjust(&mut settings, Row::Tone, 1, &[]));
            assert_eq!(settings.tone, tone);
        }
        assert!(
            !adjust(&mut settings, Row::Tone, 1, &[]),
            "clamped at the last tone"
        );
        assert_eq!(
            value_of(&settings, Row::Tone, &languages, &identity),
            "Customized"
        );
        // And back up, stopping at Black.
        for _ in 0..(crate::tone::Tone::ALL.len() - 1) {
            assert!(adjust(&mut settings, Row::Tone, -1, &[]));
        }
        assert!(!adjust(&mut settings, Row::Tone, -1, &[]));
        assert_eq!(settings.tone, crate::tone::Tone::Black);
    }

    #[test]
    fn the_multi_instance_row_steps_through_the_manual_s_three_modes() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert!(
            !Row::MultiInstance.is_switch(),
            "a switch would say `Always` is the off state of the default"
        );
        assert_eq!(
            value_of(&settings, Row::MultiInstance, &languages, &identity),
            "Mono-Instance"
        );
        assert!(adjust(&mut settings, Row::MultiInstance, 1, &[]));
        assert_eq!(settings.multi_instance, crate::settings::MultiInstance::Always);
        assert!(adjust(&mut settings, Row::MultiInstance, 1, &[]));
        assert_eq!(
            settings.multi_instance,
            crate::settings::MultiInstance::Session
        );
        assert!(!adjust(&mut settings, Row::MultiInstance, 1, &[]));
        assert_eq!(
            value_of(&settings, Row::MultiInstance, &languages, &identity),
            "Session"
        );
        // Back up, clamped at the top this time.
        for _ in 0..2 {
            assert!(adjust(&mut settings, Row::MultiInstance, -1, &[]));
        }
        assert_eq!(settings.multi_instance, crate::settings::MultiInstance::Mono);
        assert!(!adjust(&mut settings, Row::MultiInstance, -1, &[]));
    }

    #[test]
    fn the_two_date_rows_are_a_switch_and_a_field() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The order box flips, and each press changes the file.
        assert!(Row::DateReverse.is_switch());
        assert_eq!(
            value_of(&settings, Row::DateReverse, &languages, &identity),
            "Off"
        );
        assert!(adjust(&mut settings, Row::DateReverse, 1, &[]));
        assert!(settings.datetime_reverse);
        assert_eq!(
            value_of(&settings, Row::DateReverse, &languages, &identity),
            "On"
        );
        assert!(adjust(&mut settings, Row::DateReverse, -1, &[]));
        assert!(!settings.datetime_reverse);

        // The pattern is typed, not stepped: the row opens the prompt, so it is
        // an action and an arrow changes nothing.
        assert!(Row::DateFormat.is_action());
        assert!(!Row::DateFormat.is_switch());
        let before = settings.datetime_format.clone();
        assert!(!adjust(&mut settings, Row::DateFormat, 1, &[]));
        assert!(!adjust(&mut settings, Row::DateFormat, -1, &[]));
        assert_eq!(settings.datetime_format, before);
        assert_eq!(
            value_of(&settings, Row::DateFormat, &languages, &identity),
            "%Y-%m-%d %H:%M:%S",
            "the pattern in force is the value"
        );
        settings.datetime_format = String::new();
        assert_eq!(
            value_of(&settings, Row::DateFormat, &languages, &identity),
            "Default",
            "an empty field says what the build inserts instead of nothing"
        );
    }

    #[test]
    fn the_virtual_space_row_steps_through_the_manual_s_three_answers() {
        let mut settings = Settings::default();
        assert!(!Row::VirtualSpace.is_switch(), "Rectangular is not off");
        assert!(!Row::VirtualSpace.is_action(), "the row steps, it does not ask");
        // The default reads as what this build did before the row existed.
        assert_eq!(
            value_of(&settings, Row::VirtualSpace, &[], &identity),
            "Disable"
        );
        assert!(adjust(&mut settings, Row::VirtualSpace, 1, &[]));
        assert_eq!(settings.virtual_space, crate::settings::VirtualSpace::Rectangular);
        assert_eq!(
            value_of(&settings, Row::VirtualSpace, &[], &identity),
            "Rectangular Selection Only"
        );
        assert!(adjust(&mut settings, Row::VirtualSpace, 1, &[]));
        assert_eq!(settings.virtual_space, crate::settings::VirtualSpace::Enabled);
        assert_eq!(
            value_of(&settings, Row::VirtualSpace, &[], &identity),
            "Enable"
        );
        // Past the last value an arrow does nothing, and back down the list walks
        // the same three.
        assert!(!adjust(&mut settings, Row::VirtualSpace, 1, &[]));
        assert_eq!(settings.virtual_space, crate::settings::VirtualSpace::Enabled);
        assert!(adjust(&mut settings, Row::VirtualSpace, -1, &[]));
        assert_eq!(
            settings.virtual_space,
            crate::settings::VirtualSpace::Rectangular
        );
    }

    #[test]
    fn the_current_line_row_steps_through_the_manual_s_three_values() {
        let mut settings = Settings::default();
        assert!(!Row::CurrentLine.is_switch(), "a switch would say None is off");
        // The default reads as the band this build has always drawn.
        assert_eq!(
            value_of(&settings, Row::CurrentLine, &[], &identity),
            "Highlight Background"
        );
        // Down to None and back up past the band to the frame, clamped at both
        // ends: three values, not a wrap.
        assert!(adjust(&mut settings, Row::CurrentLine, -1, &[]));
        assert_eq!(settings.current_line, crate::settings::CurrentLine::None);
        assert!(!adjust(&mut settings, Row::CurrentLine, -1, &[]));
        assert!(adjust(&mut settings, Row::CurrentLine, 1, &[]));
        assert!(adjust(&mut settings, Row::CurrentLine, 1, &[]));
        assert_eq!(settings.current_line, crate::settings::CurrentLine::Frame);
        assert!(!adjust(&mut settings, Row::CurrentLine, 1, &[]));
    }

    #[test]
    fn the_caret_rows_step_through_what_the_manual_offers() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The shape row is a choice, not a switch: `None` on a switch would read
        // as the off state of a feature that is really one of six answers.
        assert!(!Row::CaretStyle.is_switch());
        assert_eq!(
            value_of(&settings, Row::CaretStyle, &languages, &identity),
            "2 px"
        );
        assert!(adjust(&mut settings, Row::CaretStyle, -1, &[]));
        assert_eq!(settings.caret, crate::settings::CaretStyle::Bar1);
        assert!(!adjust(&mut settings, Row::CaretStyle, -1, &[]));
        for _ in 0..5 {
            assert!(adjust(&mut settings, Row::CaretStyle, 1, &[]));
        }
        assert_eq!(settings.caret, crate::settings::CaretStyle::BlockAfter);
        assert_eq!(
            value_of(&settings, Row::CaretStyle, &languages, &identity),
            "Block After"
        );
        assert!(!adjust(&mut settings, Row::CaretStyle, 1, &[]));

        // The blink row says `Steady` at zero and a number everywhere else, and
        // it walks in the step the constant names.
        assert_eq!(
            value_of(&settings, Row::CaretBlink, &languages, &identity),
            "500 ms"
        );
        assert!(adjust(&mut settings, Row::CaretBlink, -1, &[]));
        assert_eq!(settings.caret_blink_ms, 500 - BLINK_STEP_MS);
        while settings.caret_blink_ms > 0 {
            assert!(adjust(&mut settings, Row::CaretBlink, -1, &[]));
        }
        assert_eq!(
            value_of(&settings, Row::CaretBlink, &languages, &identity),
            "Steady"
        );
        assert!(!adjust(&mut settings, Row::CaretBlink, -1, &[]));
        settings.caret_blink_ms = MAX_BLINK_MS;
        assert!(!adjust(&mut settings, Row::CaretBlink, 1, &[]));

        // The frame's thickness, clamped at both ends.
        assert_eq!(
            value_of(&settings, Row::FrameWidth, &languages, &identity),
            "1 px"
        );
        assert!(!Row::FrameWidth.is_switch());
        assert!(!adjust(&mut settings, Row::FrameWidth, -1, &[]));
        settings.frame_width = MAX_FRAME_WIDTH;
        assert!(!adjust(&mut settings, Row::FrameWidth, 1, &[]));

        // The scroll row is a switch, off, which is what this build did before
        // it existed.
        assert!(Row::ScrollBeyond.is_switch());
        assert_eq!(
            value_of(&settings, Row::ScrollBeyond, &languages, &identity),
            "Off"
        );
        assert!(adjust(&mut settings, Row::ScrollBeyond, 1, &[]));
        assert_eq!(
            value_of(&settings, Row::ScrollBeyond, &languages, &identity),
            "On"
        );
    }

    #[test]
    fn no_two_rows_are_called_the_same_thing() {
        // The label is how a user finds a setting, and two rows reading alike
        // would be two rows to try before you found the one you wanted.
        for (at, row) in Row::ALL.iter().enumerate() {
            assert!(!row.label().is_empty(), "{row:?} has no label");
            assert!(
                !Row::ALL[..at].iter().any(|other| other.label() == row.label()),
                "{row:?} shares its label with an earlier row",
            );
        }
    }

    /// A translator that does nothing: what the terminal passes.
    fn identity(text: &str) -> String {
        text.to_string()
    }

    #[test]
    fn a_value_reads_the_same_in_both_front_ends() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert_eq!(
            value_of(&settings, Row::FontSize, &languages, &identity),
            format!("{}", settings.font_size),
        );
        assert_eq!(value_of(&settings, Row::Wrap, &languages, &identity), "Off");
        settings.wrap = true;
        assert_eq!(value_of(&settings, Row::Wrap, &languages, &identity), "On");
        // The units stay outside the translated word.
        settings.autosave_seconds = 30;
        assert_eq!(
            value_of(&settings, Row::Autosave, &languages, &identity),
            "30 s",
        );
        // And a translation is asked for the word, not the finished line.
        let shouted = |text: &str| text.to_uppercase();
        assert_eq!(value_of(&settings, Row::Wrap, &languages, &shouted), "ON");
        assert_eq!(
            value_of(&settings, Row::Autosave, &languages, &shouted),
            "30 s",
        );
    }

    #[test]
    fn the_file_status_row_steps_through_three_modes() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The build checked every open document before the row existed, and a
        // settings file with no line for it keeps that.
        assert_eq!(settings.file_status, crate::settings::FileStatus::All);
        assert_eq!(
            value_of(&settings, Row::FileStatus, &languages, &identity),
            "All documents",
        );
        assert!(adjust(&mut settings, Row::FileStatus, -1, &languages));
        assert_eq!(settings.file_status, crate::settings::FileStatus::Current);
        assert_eq!(
            value_of(&settings, Row::FileStatus, &languages, &identity),
            "This document",
        );
        assert!(adjust(&mut settings, Row::FileStatus, -1, &languages));
        assert_eq!(settings.file_status, crate::settings::FileStatus::Off);
        assert_eq!(
            value_of(&settings, Row::FileStatus, &languages, &identity),
            "Disable",
        );
        // Clamped, not wrapped: `All documents` from `Disable` is one press
        // away, and a wrap would take two.
        assert!(!adjust(&mut settings, Row::FileStatus, -1, &languages));
        assert!(adjust(&mut settings, Row::FileStatus, 1, &languages));
        assert_eq!(settings.file_status, crate::settings::FileStatus::Current);
    }

    #[test]
    fn the_two_language_rows_step_through_the_override_and_back() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        let name = Some("Rust");
        // A row with no language to change answers with the default and steps
        // nowhere: the dialog can be opened on an untitled buffer.
        assert_eq!(
            value_of_for(&settings, Row::LanguageTabWidth, &languages, None, &identity),
            "Same as default",
        );
        assert!(!adjust_for(
            &mut settings,
            Row::LanguageTabWidth,
            1,
            &languages,
            None
        ));
        assert!(settings.indent_overrides.is_empty());

        // One press off the default is the narrowest stop, and the rest follow.
        assert!(adjust_for(
            &mut settings,
            Row::LanguageTabWidth,
            1,
            &languages,
            name
        ));
        assert_eq!(
            value_of_for(
                &settings,
                Row::LanguageTabWidth,
                &languages,
                name,
                &identity
            ),
            format!("{}", crate::settings::MIN_TAB_WIDTH),
        );
        assert!(adjust_for(
            &mut settings,
            Row::LanguageTabWidth,
            1,
            &languages,
            name
        ));
        assert_eq!(
            value_of_for(
                &settings,
                Row::LanguageTabWidth,
                &languages,
                name,
                &identity
            ),
            format!("{}", crate::settings::MIN_TAB_WIDTH + 1),
        );
        // Back down to nothing, which is a language that indents like the rest.
        assert!(adjust_for(
            &mut settings,
            Row::LanguageTabWidth,
            -1,
            &languages,
            name
        ));
        assert!(adjust_for(
            &mut settings,
            Row::LanguageTabWidth,
            -1,
            &languages,
            name
        ));
        assert_eq!(
            value_of_for(
                &settings,
                Row::LanguageTabWidth,
                &languages,
                name,
                &identity
            ),
            "Same as default",
        );
        assert!(settings.indent_overrides.is_empty());

        // The Tab key row is three values: default, spaces, a tab.
        assert_eq!(
            value_of_for(
                &settings,
                Row::LanguageIndentUsing,
                &languages,
                name,
                &identity
            ),
            "Same as default",
        );
        assert!(adjust_for(
            &mut settings,
            Row::LanguageIndentUsing,
            1,
            &languages,
            name
        ));
        assert_eq!(
            value_of_for(
                &settings,
                Row::LanguageIndentUsing,
                &languages,
                name,
                &identity
            ),
            "Space characters",
        );
        assert!(adjust_for(
            &mut settings,
            Row::LanguageIndentUsing,
            1,
            &languages,
            name
        ));
        assert_eq!(
            value_of_for(
                &settings,
                Row::LanguageIndentUsing,
                &languages,
                name,
                &identity
            ),
            "Tab character",
        );
        // Clamped at the top, and the width row's value is untouched by it.
        assert!(!adjust_for(
            &mut settings,
            Row::LanguageIndentUsing,
            1,
            &languages,
            name
        ));
        assert_eq!(
            value_of_for(
                &settings,
                Row::LanguageTabWidth,
                &languages,
                name,
                &identity
            ),
            "Same as default",
        );
        // Both rows write the same override, so setting one keeps the other.
        assert!(adjust_for(
            &mut settings,
            Row::LanguageTabWidth,
            1,
            &languages,
            name
        ));
        let over = settings.indent_override(name);
        assert!(over.tab_width.is_some());
        assert_eq!(
            over.indent_using,
            Some(crate::settings::IndentUsing::Tab)
        );
    }

    #[test]
    fn the_scroll_after_reload_row_is_a_switch() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert!(!settings.scroll_after_reload);
        assert_eq!(
            value_of(&settings, Row::ScrollAfterReload, &languages, &identity),
            "Off",
        );
        assert!(adjust(&mut settings, Row::ScrollAfterReload, 1, &languages));
        assert!(settings.scroll_after_reload);
        assert_eq!(
            value_of(&settings, Row::ScrollAfterReload, &languages, &identity),
            "On",
        );
        // The direction is ignored, which is what a switch row is.
        assert!(adjust(&mut settings, Row::ScrollAfterReload, -1, &languages));
        assert!(!settings.scroll_after_reload);
    }

    #[test]
    fn the_three_allow_rows_follow_the_size_and_are_switches() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The manual's order under the size it is about: the three boxes come
        // after the ceiling they qualify.
        let at = Row::ALL
            .iter()
            .position(|row| *row == Row::LargeFileSize)
            .expect("the size row");
        assert_eq!(Row::ALL[at + 1], Row::AllowComplete);
        assert_eq!(Row::ALL[at + 2], Row::AllowSmart);
        assert_eq!(Row::ALL[at + 3], Row::AllowBrace);
        // Three switches, and each one flips whichever way it is stepped, which
        // is what a box is.
        for row in [Row::AllowComplete, Row::AllowSmart, Row::AllowBrace] {
            assert!(row.is_switch(), "{row:?}");
            assert!(!row.is_action(), "{row:?}");
        }
        assert_eq!(Row::AllowComplete.label(), "Allow Auto-completion");
        assert_eq!(Row::AllowSmart.label(), "Allow Smart Highlighting");
        assert_eq!(Row::AllowBrace.label(), "Allow Brace Match");
        // The file's own defaults, said on the rows: completion was refused in a
        // large file before the box existed and the other two ran.
        assert_eq!(
            value_of(&settings, Row::AllowComplete, &languages, &identity),
            "Off"
        );
        assert_eq!(
            value_of(&settings, Row::AllowSmart, &languages, &identity),
            "Off"
        );
        assert!(adjust(&mut settings, Row::AllowComplete, 1, &languages));
        assert!(settings.large_allow_complete);
        assert!(adjust(&mut settings, Row::AllowSmart, 0, &languages));
        assert!(settings.large_allow_smart);
        assert!(adjust(&mut settings, Row::AllowBrace, -1, &languages));
        assert!(!settings.large_allow_brace);
        assert_eq!(
            value_of(&settings, Row::AllowComplete, &languages, &identity),
            "On"
        );
    }

    #[test]
    fn the_auto_completion_rows_are_four_switches_and_a_number() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The manual's page, in its order: the switch, then the number, then the
        // three boxes under it.
        for row in [
            Row::AutoComplete,
            Row::AutoCompleteMiddle,
            Row::AutoCompleteNumbers,
            Row::AutoCompleteSingle,
        ] {
            assert!(row.is_switch(), "{row:?} is not a switch");
        }
        assert!(!Row::AutoCompleteChars.is_switch());
        assert!(adjust(&mut settings, Row::AutoComplete, 1, &languages));
        assert!(settings.auto_complete);
        // The number has a floor of one and a ceiling nothing can pass, and it
        // steps rather than wraps.
        assert!(adjust(&mut settings, Row::AutoCompleteChars, -9, &languages));
        assert_eq!(settings.auto_complete_chars, MIN_AUTO_COMPLETE);
        assert!(adjust(&mut settings, Row::AutoCompleteChars, 999, &languages));
        assert_eq!(settings.auto_complete_chars, MAX_AUTO_COMPLETE);
        assert!(adjust(&mut settings, Row::AutoCompleteSingle, 1, &languages));
        assert!(settings.auto_complete_single);
        assert_eq!(
            value_of(&settings, Row::AutoComplete, &languages, &identity),
            "On"
        );
        assert_eq!(
            value_of(&settings, Row::AutoCompleteSingle, &languages, &identity),
            "On"
        );
    }

    #[test]
    fn the_two_performance_rows_are_a_switch_and_a_size() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The switch, then the size it triggers: the manual's own order on its
        // Performance page.
        assert!(Row::LargeFile.is_switch());
        assert!(!Row::LargeFileSize.is_switch());
        assert_eq!(value_of(&settings, Row::LargeFile, &languages, &identity), "On");
        assert_eq!(value_of(&settings, Row::LargeFileSize, &languages, &identity), "16 MB");
        let at = Row::ALL
            .iter()
            .position(|row| *row == Row::LargeFile)
            .expect("the switch");
        assert_eq!(Row::ALL[at + 1], Row::LargeFileSize);
        // One megabyte a press, clamped at both ends rather than wrapping.
        assert!(adjust(&mut settings, Row::LargeFileSize, 1, &languages));
        assert_eq!(settings.large_mb, 17);
        settings.large_mb = MAX_LARGE_MB;
        assert!(!adjust(&mut settings, Row::LargeFileSize, 1, &languages));
        assert_eq!(settings.large_mb, MAX_LARGE_MB);
        settings.large_mb = MIN_LARGE_MB;
        assert!(!adjust(&mut settings, Row::LargeFileSize, -1, &languages));
        assert_eq!(settings.large_mb, MIN_LARGE_MB);
        // And the switch itself, which is what the size is for.
        assert!(adjust(&mut settings, Row::LargeFile, 1, &languages));
        assert!(!settings.large_file);
        assert_eq!(
            value_of(&settings, Row::LargeFile, &languages, &identity),
            "Off"
        );
    }

    #[test]
    fn the_two_edge_rows_are_a_field_and_a_switch() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert!(Row::EdgeColumns.is_action());
        assert!(!Row::EdgeColumns.is_switch());
        assert!(Row::EdgeBackground.is_switch());
        // Empty is no edge at all, which is what the manual's empty box means.
        assert_eq!(value_of(&settings, Row::EdgeColumns, &languages, &identity), "Off");
        assert_eq!(value_of(&settings, Row::EdgeBackground, &languages, &identity), "Off");
        // The field is kept as typed and the row reads the columns it holds.
        assert!(set_edge_columns(&mut settings, " 80  120 "));
        assert_eq!(settings.edge_columns, "80  120");
        assert_eq!(
            value_of(&settings, Row::EdgeColumns, &languages, &identity),
            "80 120"
        );
        // A word that is not a column is still in the field, and the row says
        // what it draws rather than what was typed.
        assert!(set_edge_columns(&mut settings, "80 eighty"));
        assert_eq!(settings.edge_columns, "80 eighty");
        assert_eq!(value_of(&settings, Row::EdgeColumns, &languages, &identity), "80");
        // The same answer twice is not a change, spacing and all: the field
        // keeps what the reader typed rather than a canonical form.
        assert!(!set_edge_columns(&mut settings, "80 eighty"));
        // The switch steps, and the two stand one after the other.
        assert!(adjust(&mut settings, Row::EdgeBackground, 1, &languages));
        assert!(settings.edge_background);
        assert_eq!(
            value_of(&settings, Row::EdgeBackground, &languages, &identity),
            "On"
        );
        let at = Row::ALL
            .iter()
            .position(|row| *row == Row::ScrollBeyond)
            .expect("the scroll row");
        // The manual's Virtual Space stands between the scroll row and the
        // Margins page, where the Editing 1 page puts it.
        assert_eq!(Row::ALL[at + 1], Row::VirtualSpace);
        assert_eq!(Row::ALL[at + 2], Row::EdgeColumns);
        assert_eq!(Row::ALL[at + 3], Row::EdgeBackground);
    }

    #[test]
    fn the_auto_insert_row_holds_the_pairs_or_says_default() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // A field like the two above it: the pairs are typed, not stepped.
        assert!(Row::AutoPairs.is_action());
        assert!(!Row::AutoPairs.is_switch());
        assert!(!Row::AutoPairs.opens_picker());
        assert_eq!(value_of(&settings, Row::AutoPairs, &languages, &identity), "Default");
        // It stands after the word characters, both being about what typing
        // does rather than what a command does.
        let at = Row::ALL
            .iter()
            .position(|row| *row == Row::WordChars)
            .expect("the word characters row");
        assert_eq!(Row::ALL[at + 1], Row::AutoPairs);
        // A pair list is stored in the one form the field shows, whatever the
        // spacing it was typed with.
        assert_eq!(set_auto_pairs(&mut settings, "[]  ()  <>"), Ok(true));
        assert_eq!(settings.auto_pairs, "() [] <>");
        assert_eq!(value_of(&settings, Row::AutoPairs, &languages, &identity), "2 of 5 + 1");
        assert_eq!(settings.auto_pairs().close_for('{'), None);
        // The same answer twice is not a change.
        assert_eq!(set_auto_pairs(&mut settings, "() [] <>"), Ok(false));
        // A pair that is not two characters, a pair of letters and a fourth
        // custom pair are refused by the sentence that says why.
        assert_eq!(set_auto_pairs(&mut settings, "("), Err(nn_core::pairs::PAIR_LENGTH));
        assert_eq!(set_auto_pairs(&mut settings, "ab"), Err(nn_core::pairs::PAIR_LETTER));
        assert_eq!(
            set_auto_pairs(&mut settings, "() <> «» ‹› ||"),
            Err(nn_core::pairs::PAIR_FULL)
        );
        // Nothing at all is an answer: an empty field closes nothing.
        assert_eq!(set_auto_pairs(&mut settings, ""), Ok(true));
        assert!(settings.auto_pairs.is_empty());
        assert_eq!(value_of(&settings, Row::AutoPairs, &languages, &identity), "Off");
    }

    #[test]
    fn the_word_characters_row_holds_the_addition_or_says_default() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // A field, like the backup directory: it opens a prompt rather than
        // stepping through values.
        assert!(Row::WordChars.is_action());
        assert!(!Row::WordChars.is_switch());
        assert!(!Row::WordChars.opens_picker());
        assert_eq!(value_of(&settings, Row::WordChars, &languages, &identity), "Default");
        // It stands among the rows the manual's Delimiter page is about, after
        // the backup ones and before the autosave, which is where the dialog's
        // one list puts a field that is not a path.
        let at = Row::ALL
            .iter()
            .position(|row| *row == Row::BackupDirectory)
            .expect("the backup directory row");
        assert_eq!(Row::ALL[at + 1], Row::WordChars);
        // Characters are stored as typed, and the row then reads them.
        assert_eq!(set_word_chars(&mut settings, ".-"), Ok(true));
        assert_eq!(settings.word_chars, ".-");
        assert_eq!(value_of(&settings, Row::WordChars, &languages, &identity), ".-");
        // Which is what the four callers see through the settings.
        assert!(settings.words().is_word('.'));
        // The same answer twice is not a change, and an empty one puts the
        // default list back.
        assert_eq!(set_word_chars(&mut settings, ".-"), Ok(false));
        assert_eq!(set_word_chars(&mut settings, ""), Ok(true));
        assert!(!settings.words().is_word('.'));
        // A space is refused rather than quietly dropped: the manual warns about
        // it, and a field that wrote something other than what was typed is a
        // field the reader has to check.
        assert_eq!(set_word_chars(&mut settings, ", -"), Err(NO_SPACE));
        assert_eq!(settings.word_chars, "");
    }

    #[test]
    fn the_session_extension_row_holds_one_extension_or_says_off() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // A field, not a switch and not a value to step, and it says `Off` until
        // it holds something: an empty row is the manual's unticked checkbox.
        assert!(Row::SessionExt.is_action());
        assert!(!Row::SessionExt.is_switch());
        assert!(!Row::SessionExt.opens_picker());
        assert_eq!(Row::SessionExt.label(), "Session File Extension");
        assert_eq!(
            value_of(&settings, Row::SessionExt, &languages, &identity),
            "Off",
        );
        assert!(!adjust(&mut settings, Row::SessionExt, 1, &languages));
        assert!(settings.session_ext.is_empty());
        // The dot is optional and the case does not matter: one extension, one
        // line in the file, whatever the reader typed.
        assert_eq!(set_session_ext(&mut settings, " NPS "), Ok(true));
        assert_eq!(settings.session_ext, "NPS");
        assert_eq!(
            value_of(&settings, Row::SessionExt, &languages, &identity),
            "NPS",
        );
        assert_eq!(set_session_ext(&mut settings, ".NPS"), Ok(false));
        // Which is the one rule the open path asks, through the session module.
        assert!(crate::filekind::is_session_file(
            &settings.session_ext,
            std::path::Path::new("/tmp/work.nps")
        ));
        // Anything with a space, a dot or a separator in it is refused rather
        // than stored, because a field holding one would match nothing.
        assert_eq!(set_session_ext(&mut settings, "nps old"), Err(NOT_AN_EXTENSION));
        assert_eq!(set_session_ext(&mut settings, "a.b"), Err(NOT_AN_EXTENSION));
        assert_eq!(set_session_ext(&mut settings, "a/b"), Err(NOT_AN_EXTENSION));
        assert_eq!(settings.session_ext, "NPS");
        // Empty puts the row back to `Off`, and the file writes the empty line.
        assert_eq!(set_session_ext(&mut settings, "  "), Ok(true));
        assert_eq!(
            value_of(&settings, Row::SessionExt, &languages, &identity),
            "Off",
        );
        assert!(settings.render().contains("\nsession_ext \n"), "{}", settings.render());
        // A value that is there survives the file, and the row stands where the
        // manual's page puts it: after the blank-page box and before Performance.
        settings.session_ext = "nps".to_string();
        assert_eq!(Settings::parse(&settings.render()).session_ext, "nps");
        let rows = Row::ALL;
        let at = rows
            .iter()
            .position(|row| *row == Row::NewDocumentAtStartup)
            .expect("the blank-page row");
        assert_eq!(rows[at + 1], Row::SessionExt);
        assert_eq!(rows[at + 2], Row::WorkspaceExt);
        // The Multi-Instance and Date page's three rows stand between the two
        // extensions and the Performance page, which is where the manual puts
        // them: the multi-instance choice, the order box and the format field.
        assert_eq!(rows[at + 3], Row::MultiInstance);
        assert_eq!(rows[at + 4], Row::DateReverse);
        assert_eq!(rows[at + 5], Row::DateFormat);
        assert_eq!(rows[at + 6], Row::LargeFile);
    }

    #[test]
    fn the_workspace_extension_row_is_the_session_one_on_the_other_setting() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The manual's second field on the same page, with the same shape.
        assert!(Row::WorkspaceExt.is_action());
        assert!(!Row::WorkspaceExt.is_switch());
        assert!(!Row::WorkspaceExt.opens_picker());
        assert_eq!(Row::WorkspaceExt.label(), "Workspace File Extension");
        assert_eq!(
            value_of(&settings, Row::WorkspaceExt, &languages, &identity),
            "Off",
        );
        assert!(!adjust(&mut settings, Row::WorkspaceExt, 1, &languages));
        // The dash of `npp-ws` is part of one extension, not a separator the
        // rule splits on, so a file named `w.npp-ws` is the one it names.
        assert_eq!(set_workspace_ext(&mut settings, " .npp-ws "), Ok(true));
        assert_eq!(settings.workspace_ext, "npp-ws");
        assert!(crate::filekind::is_workspace_file(
            &settings.workspace_ext,
            std::path::Path::new("/tmp/w.npp-ws")
        ));
        // The two rows hold two settings, which is what keeps a session
        // extension from opening the project panel.
        assert!(settings.session_ext.is_empty());
        assert_eq!(
            set_workspace_ext(&mut settings, "npp ws"),
            Err(NOT_AN_EXTENSION)
        );
        assert_eq!(set_workspace_ext(&mut settings, ""), Ok(true));
        assert_eq!(
            value_of(&settings, Row::WorkspaceExt, &languages, &identity),
            "Off",
        );
        // The two lines are written side by side, in the order the rows stand.
        settings.session_ext = "nps".to_string();
        settings.workspace_ext = "npp-ws".to_string();
        let text = settings.render();
        let session_at = text.find("session_ext nps\n").expect("the session line");
        let workspace_at = text.find("workspace_ext npp-ws\n").expect("the workspace line");
        assert!(session_at < workspace_at, "{text}");
        let read = Settings::parse(&text);
        assert_eq!(read.session_ext, "nps");
        assert_eq!(read.workspace_ext, "npp-ws");
    }

    #[test]
    fn the_backup_directory_row_holds_a_path_or_says_off() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The row is a field, not a value to step: it opens a prompt.
        assert!(Row::BackupDirectory.is_action());
        assert!(!Row::BackupDirectory.is_switch());
        assert!(!Row::BackupDirectory.opens_picker());
        assert_eq!(
            value_of(&settings, Row::BackupDirectory, &languages, &identity),
            "Off",
        );
        // It stands under the mode it belongs to, which is the order the manual's
        // page takes them in.
        let at = Row::ALL
            .iter()
            .position(|row| *row == Row::Backup)
            .expect("the Backup on Save row");
        assert_eq!(Row::ALL[at + 1], Row::BackupDirectory);
        // A path is stored as typed, and it is what the row then reads.
        assert_eq!(
            set_backup_dir(&mut settings, "  /home/me/bk "),
            Ok(true)
        );
        assert_eq!(settings.backup_dir, "/home/me/bk");
        assert_eq!(
            value_of(&settings, Row::BackupDirectory, &languages, &identity),
            "/home/me/bk",
        );
        // The same answer twice is not a change.
        assert_eq!(set_backup_dir(&mut settings, "/home/me/bk"), Ok(false));
        // An empty answer puts the built-in location back.
        assert_eq!(set_backup_dir(&mut settings, "  "), Ok(true));
        assert!(settings.backup_dir.is_empty());
        // A relative path is refused with the sentence, and nothing is stored.
        assert_eq!(set_backup_dir(&mut settings, "bk"), Err(nn_core::backup::RELATIVE));
        assert!(settings.backup_dir.is_empty());
        // Dropping it on the dialog's Left and Right does nothing at all.
        assert!(!adjust(&mut settings, Row::BackupDirectory, 1, &languages));
    }

    #[test]
    fn the_update_silently_row_is_a_switch_beside_the_file_status_one() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // On, which is what the poll did before the switch existed: a settings
        // file with no line for it keeps the build's own answer.
        assert!(settings.update_silently);
        assert_eq!(
            value_of(&settings, Row::UpdateSilently, &languages, &identity),
            "On",
        );
        // The three rows the poll is asked about stand together, in the order
        // the poll reads them: which files, whether to ask, where to scroll.
        let at = Row::ALL
            .iter()
            .position(|row| *row == Row::FileStatus)
            .expect("the File Status Check row");
        assert_eq!(Row::ALL[at + 1], Row::UpdateSilently);
        assert_eq!(Row::ALL[at + 2], Row::ScrollAfterReload);
        assert!(Row::UpdateSilently.is_switch());
        // A switch ignores the direction, which is what makes it one.
        assert!(adjust(&mut settings, Row::UpdateSilently, -1, &languages));
        assert!(!settings.update_silently);
        assert_eq!(
            value_of(&settings, Row::UpdateSilently, &languages, &identity),
            "Off",
        );
    }

    #[test]
    fn the_hide_rows_take_a_bar_each_and_are_off_by_default() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert_eq!(
            value_of(&settings, Row::HideMenuBar, &languages, &identity),
            "Off",
        );
        assert!(adjust(&mut settings, Row::HideMenuBar, 1, &languages));
        assert!(settings.hide_menu_bar);
        assert_eq!(
            value_of(&settings, Row::HideMenuBar, &languages, &identity),
            "On",
        );
        // The other bar is its own row: hiding one leaves the other alone.
        assert!(!settings.hide_status_bar);
        assert!(adjust(&mut settings, Row::HideStatusBar, 1, &languages));
        assert!(settings.hide_status_bar);
        assert!(adjust(&mut settings, Row::HideMenuBar, 1, &languages));
        assert!(!settings.hide_menu_bar);
        assert!(settings.hide_status_bar);
    }

    #[test]
    fn the_tab_rows_step_the_arrangement_the_switches_and_the_length() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert_eq!(settings.tab_layout, crate::settings::TabLayout::Horizontal);
        assert_eq!(
            value_of(&settings, Row::TabLayout, &languages, &identity),
            "Single Row",
        );
        assert!(adjust(&mut settings, Row::TabLayout, 1, &languages));
        assert_eq!(settings.tab_layout, crate::settings::TabLayout::MultiLine);
        // Two boxes, each its own switch.
        assert!(!settings.tab_double_click_closes);
        assert!(adjust(&mut settings, Row::TabDoubleClickCloses, 1, &languages));
        assert!(settings.tab_double_click_closes);
        assert!(!settings.tab_exit_on_last);
        assert!(adjust(&mut settings, Row::TabExitOnLast, -1, &languages));
        assert!(settings.tab_exit_on_last);
        // The length starts unlimited, and zero is what it says.
        assert_eq!(
            value_of(&settings, Row::TabLabelLength, &languages, &identity),
            "No limit",
        );
        assert!(adjust(&mut settings, Row::TabLabelLength, 1, &languages));
        assert_eq!(settings.tab_label_length, 1);
        assert_eq!(
            value_of(&settings, Row::TabLabelLength, &languages, &identity),
            "1",
        );
        // Stepping back to zero is allowed, and past it is not.
        assert!(adjust(&mut settings, Row::TabLabelLength, -1, &languages));
        assert_eq!(settings.tab_label_length, 0);
        assert!(!adjust(&mut settings, Row::TabLabelLength, -1, &languages));
        assert_eq!(settings.tab_label_length, 0);
    }

    #[test]
    fn the_recent_rows_set_the_count_and_the_submenu() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert_eq!(
            value_of(&settings, Row::RecentCount, &languages, &identity),
            "10",
        );
        assert!(adjust(&mut settings, Row::RecentCount, 1, &languages));
        assert_eq!(settings.recent_count, 11);
        assert_eq!(
            value_of(&settings, Row::RecentCount, &languages, &identity),
            "11",
        );
        // Clamped at both ends, because a count of zero rows is a list that is
        // off and the menu has no row for that.
        settings.recent_count = super::super::settings::MAX_RECENT_ROWS;
        assert!(!adjust(&mut settings, Row::RecentCount, 1, &languages));
        assert_eq!(settings.recent_count, super::super::settings::MAX_RECENT_ROWS);
        settings.recent_count = 1;
        assert!(!adjust(&mut settings, Row::RecentCount, -1, &languages));
        assert_eq!(settings.recent_count, 1);
        // The other row is a switch, which ignores the direction.
        assert!(Row::RecentSubmenu.is_switch());
        assert_eq!(
            value_of(&settings, Row::RecentSubmenu, &languages, &identity),
            "Off",
        );
        assert!(adjust(&mut settings, Row::RecentSubmenu, -1, &languages));
        assert!(settings.recent_submenu);
        assert_eq!(
            value_of(&settings, Row::RecentSubmenu, &languages, &identity),
            "On",
        );
    }

    #[test]
    fn the_startup_row_is_a_switch_beside_the_symlink_one() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        let rows = Row::ALL;
        let at = rows
            .iter()
            .position(|row| *row == Row::NewDocumentAtStartup)
            .expect("the row is in the list");
        assert_eq!(rows[at - 1], Row::FollowSymlinks);
        assert_eq!(rows[at + 1], Row::SessionExt);
        assert_eq!(rows[at + 2], Row::WorkspaceExt);
        assert_eq!(rows[at + 3], Row::MultiInstance);
        assert_eq!(rows[at + 6], Row::LargeFile);
        assert!(Row::NewDocumentAtStartup.is_switch());
        assert_eq!(Row::NewDocumentAtStartup.label(), "Blank Page At Startup");
        assert_eq!(
            value_of(&settings, Row::NewDocumentAtStartup, &languages, &identity),
            "Off",
        );
        assert!(adjust(&mut settings, Row::NewDocumentAtStartup, 1, &languages));
        assert!(settings.new_document_at_startup);
        assert_eq!(
            value_of(&settings, Row::NewDocumentAtStartup, &languages, &identity),
            "On",
        );
        assert!(adjust(&mut settings, Row::NewDocumentAtStartup, -1, &languages));
        assert!(!settings.new_document_at_startup);
    }

    #[test]
    fn the_symlink_row_is_a_switch_beside_the_save_all_one() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The manual's next box on the same page, and the same shape: a switch,
        // cleared, in the place the page's own order puts it.
        let rows = Row::ALL;
        let at = rows
            .iter()
            .position(|row| *row == Row::FollowSymlinks)
            .expect("the row is in the list");
        assert_eq!(rows[at - 1], Row::SaveAllConfirm);
        // The page's third box is between it and the Performance rows.
        assert_eq!(rows[at + 1], Row::NewDocumentAtStartup);
        assert!(Row::FollowSymlinks.is_switch());
        assert_eq!(Row::FollowSymlinks.label(), "Allow Loading Symlinks");
        assert_eq!(
            value_of(&settings, Row::FollowSymlinks, &languages, &identity),
            "Off",
        );
        assert!(adjust(&mut settings, Row::FollowSymlinks, 1, &languages));
        assert!(settings.follow_symlinks);
        assert_eq!(
            value_of(&settings, Row::FollowSymlinks, &languages, &identity),
            "On",
        );
        assert!(adjust(&mut settings, Row::FollowSymlinks, -1, &languages));
        assert!(!settings.follow_symlinks);
    }

    #[test]
    fn the_save_all_row_is_a_switch_beside_the_recent_files() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        // The manual's MISC page, placed where the recent-files rows end
        // because that is the last dialog-looking block before Performance.
        let rows = Row::ALL;
        let at = rows
            .iter()
            .position(|row| *row == Row::SaveAllConfirm)
            .expect("the row is in the list");
        assert_eq!(rows[at - 1], Row::RecentSubmenu);
        // The next box on the same page follows it, then the one after that,
        // and the Performance rows come after all three.
        assert_eq!(rows[at + 1], Row::FollowSymlinks);
        assert!(Row::SaveAllConfirm.is_switch());
        assert_eq!(Row::SaveAllConfirm.label(), "Ask Before Save All");
        assert_eq!(
            value_of(&settings, Row::SaveAllConfirm, &languages, &identity),
            "Off",
        );
        assert!(adjust(&mut settings, Row::SaveAllConfirm, 1, &languages));
        assert!(settings.save_all_confirm);
        assert_eq!(
            value_of(&settings, Row::SaveAllConfirm, &languages, &identity),
            "On",
        );
        // A switch flips whichever way it is stepped.
        assert!(adjust(&mut settings, Row::SaveAllConfirm, -1, &languages));
        assert!(!settings.save_all_confirm);
    }

    #[test]
    fn the_search_rows_set_the_switch_and_the_depth() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert!(!settings.search_hidden);
        assert_eq!(
            value_of(&settings, Row::SearchHiddenFolders, &languages, &identity),
            "Off",
        );
        assert!(adjust(
            &mut settings,
            Row::SearchHiddenFolders,
            1,
            &languages
        ));
        assert!(settings.search_hidden);
        // The depth is a number a press steps by one, and it stops at both
        // ends rather than wrapping around to the other.
        assert_eq!(
            value_of(&settings, Row::SearchDepth, &languages, &identity),
            "24",
        );
        assert!(adjust(&mut settings, Row::SearchDepth, 1, &languages));
        assert_eq!(settings.search_depth, 25);
        for _ in 0..100 {
            adjust(&mut settings, Row::SearchDepth, 1, &languages);
        }
        assert_eq!(settings.search_depth, crate::settings::MAX_SEARCH_DEPTH);
        for _ in 0..100 {
            adjust(&mut settings, Row::SearchDepth, -1, &languages);
        }
        assert_eq!(settings.search_depth, crate::settings::MIN_SEARCH_DEPTH);
    }

    #[test]
    fn stepping_stops_at_the_bounds_whichever_end_it_starts_from() {
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        settings.tab_width = super::super::settings::MIN_TAB_WIDTH;
        assert!(!adjust(&mut settings, Row::TabWidth, -1, &languages));
        assert_eq!(settings.tab_width, super::super::settings::MIN_TAB_WIDTH);
        settings.tab_width = super::super::settings::MAX_TAB_WIDTH;
        assert!(!adjust(&mut settings, Row::TabWidth, 1, &languages));
        assert_eq!(settings.tab_width, super::super::settings::MAX_TAB_WIDTH);
        // A switch ignores the direction and reports the change.
        let before = settings.wrap;
        assert!(adjust(&mut settings, Row::Wrap, 1, &languages));
        assert_eq!(settings.wrap, !before);
        // An action row has nothing to step through.
        assert!(!adjust(&mut settings, Row::Shortcuts, 1, &languages));
    }

    #[test]
    fn every_list_offers_the_value_it_writes() {
        // The three New Document rows are the ones whose list is built here, so
        // the label a dialog shows and the value the settings hold after that
        // entry is picked have to be the same word. A walk of every index is the
        // only way to catch an off-by-one that happens to be right at the top.
        for row in [Row::NewEol, Row::NewEncoding, Row::NewLanguage] {
            let list = choices(row);
            assert!(list.len() > 1, "{row:?} offers nothing to pick");
            // Where the list opens on a fresh file, which is the entry in force
            // and not necessarily the first one: the line-ending list starts with
            // Windows and a new document is written with Unix.
            let in_force = choice_of(&Settings::default(), row);
            for (index, label) in list.iter().enumerate() {
                let mut settings = Settings::default();
                // Picking the entry already in force is not a change.
                assert_eq!(
                    choose(&mut settings, row, index),
                    index != in_force,
                    "{row:?} at {index}",
                );
                assert_eq!(
                    &value_of(&settings, row, &[], &identity),
                    label,
                    "{row:?} at {index}",
                );
                assert_eq!(choice_of(&settings, row), index, "{row:?} at {index}");
            }
            // An index past the end changes nothing at all.
            let mut settings = Settings::default();
            assert!(!choose(&mut settings, row, list.len()), "{row:?}");
            assert_eq!(settings, Settings::default(), "{row:?}");
        }
    }

    #[test]
    fn a_new_document_is_written_the_way_the_rows_say() {
        let settings = Settings {
            new_eol: EolMode::CrLf,
            new_encoding: Encoding::Utf8Bom,
            ..Settings::default()
        };
        let doc = new_document(&settings);
        assert_eq!(doc.eol(), EolMode::CrLf);
        assert_eq!(doc.encoding(), Encoding::Utf8Bom);
        // Creating a document with preferences is not editing it: a new tab with
        // an asterisk on it would claim unsaved work that does not exist.
        assert!(!doc.is_dirty());
        // And the defaults are what a fresh settings file means.
        let plain = new_document(&Settings::default());
        assert_eq!(plain.eol(), EolMode::Lf);
        assert_eq!(plain.encoding(), Encoding::Utf8);
    }

    #[test]
    fn the_language_additions_row_is_a_field_for_the_language_in_front() {
        // The layer it reads is process-wide, and another test installs one.
        let _serial = crate::userlang::serial();
        // It writes to the user's own file rather than to the settings, so it
        // has nothing to step: Enter opens the field, and Left and Right do
        // nothing, which is what an action row is.
        assert!(Row::LanguageAdditions.is_action());
        assert!(!Row::LanguageAdditions.is_switch());
        assert!(!Row::LanguageAdditions.opens_picker());
        let mut settings = Settings::default();
        let languages = vec![(String::new(), "English".to_string())];
        assert!(!adjust_for(
            &mut settings,
            Row::LanguageAdditions,
            1,
            &languages,
            Some("Python")
        ));
        assert_eq!(settings, Settings::default());
        // A dialog opened on no document has no language to add to, and a
        // language the file has not been given anything for says so.
        assert_eq!(
            value_of(&settings, Row::LanguageAdditions, &languages, &identity),
            "No document"
        );
        assert_eq!(
            value_of_for(
                &settings,
                Row::LanguageAdditions,
                &languages,
                Some("Python"),
                &identity
            ),
            "None"
        );
        // And what the file gave the language is what the row shows, in the
        // file's own words.
        let python = nn_core::lang_by_name("Python").expect("Python");
        let mut layer = nn_core::lang::UserLangs::default();
        layer.add_extension(python, "mylang");
        layer.add_word(python, "async");
        nn_core::lang::set_user_langs(layer);
        assert_eq!(
            value_of_for(
                &settings,
                Row::LanguageAdditions,
                &languages,
                Some("Python"),
                &identity
            ),
            "ext mylang word async"
        );
        nn_core::lang::clear_user_langs();
    }

    #[test]
    fn the_search_matches_the_translated_label_as_well_as_the_english() {
        // A reader whose dialog says `Thème` types what their screen shows; the
        // English word is not what they are looking at.
        let french = |row: Row| match row {
            Row::Theme => "Thème".to_string(),
            other => other.label().to_string(),
        };
        let none = |_: Row| String::new();
        assert_eq!(rows_matching("thème", french, none), vec![Row::Theme]);
        // And the English spelling finds it in the same dialog, so a reader who
        // swapped language mid-search is not left with an empty list. `Theme
        // Fade` answers to the same word, which is the right answer: both rows
        // are about the palette.
        let found = rows_matching("theme", french, none);
        assert!(found.contains(&Row::Theme), "{found:?}");
        assert!(found.contains(&Row::ThemeFade), "{found:?}");
        // Fewer letters, more rows; nothing typed, all of them.
        assert!(rows_matching("fo", french, none).len() > 1);
        assert_eq!(rows_matching("   ", french, none), Row::ALL.to_vec());
        assert!(rows_matching("zzzz", french, none).is_empty());
    }

    #[test]
    fn the_search_reaches_the_values_a_row_offers() {
        // The report that started this: `swa` in the search box answered
        // nothing and took the Language row away, because the row's label says
        // `Language` and the value in force said `English`. The translations it
        // *offers* are the words the reader has in mind.
        let labels = |row: Row| row.label().to_string();
        let offers = |row: Row| match row {
            Row::Language => "English Swahili Kiswahili French".to_string(),
            Row::FontFamily => "Monospace DejaVu Sans Mono".to_string(),
            _ => String::new(),
        };
        assert_eq!(rows_matching("swahili", labels, offers), vec![Row::Language]);
        assert_eq!(
            rows_matching("mono", labels, offers),
            vec![Row::FontFamily],
            "the face the row would let you pick"
        );
        // And a word no row holds is still nothing, so the filter still filters.
        assert!(rows_matching("zzzz", labels, offers).is_empty());
    }

    #[test]
    fn the_cross_fade_row_sits_under_animations_and_toggles_the_setting() {
        // The frame blend is motion, so it follows the master the motion rows
        // follow rather than the effects one: a reader who turns animations off
        // is asking for cuts, and this is a cut.
        assert!(Row::CrossFade.needs_animations());
        assert!(!Row::CrossFade.needs_visual_effects());
        assert!(Row::CrossFade.is_switch());
        assert_eq!(Row::CrossFade.label(), "Buffer Cross-Fade");
        let mut settings = Settings::default();
        assert!(settings.cross_fade, "the row is on once the master is");
        assert_eq!(value_of(&settings, Row::CrossFade, &[], &identity), "On");
        assert!(adjust(&mut settings, Row::CrossFade, 1, &[]));
        assert!(!settings.cross_fade);
        assert_eq!(value_of(&settings, Row::CrossFade, &[], &identity), "Off");
        // The master being off is what keeps the row out of the list; its value
        // is still written to the file, so turning animations back on brings it
        // back as it was.
        let text = settings.render();
        assert!(text.contains("cross_fade off"), "{text}");
        assert!(!Settings::parse(&text).cross_fade);
    }

    #[test]
    fn the_panel_slide_row_sits_under_animations_and_toggles_the_setting() {
        // The dock arriving is motion like any other, so it follows the same
        // master: a reader who turned animations off asked for the panel to be
        // there, not to be seen arriving.
        assert!(Row::PanelSlide.needs_animations());
        assert!(Row::PanelSlide.is_switch());
        assert_eq!(Row::PanelSlide.label(), "Panel Slide");
        let mut settings = Settings::default();
        assert!(settings.panel_slide);
        assert_eq!(value_of(&settings, Row::PanelSlide, &[], &identity), "On");
        assert!(adjust(&mut settings, Row::PanelSlide, 1, &[]));
        assert!(!settings.panel_slide);
        assert!(settings.render().contains("panel_slide off"));
    }

    #[test]
    fn the_pane_fade_row_sits_under_animations_and_toggles_the_setting() {
        // The wash is motion: a reader who turned animations off gets the two
        // panes as they were before it existed, both plain.
        assert!(Row::PaneFade.needs_animations());
        assert!(Row::PaneFade.is_switch());
        assert_eq!(Row::PaneFade.label(), "Pane Focus Fade");
        let mut settings = Settings::default();
        assert!(settings.pane_fade);
        assert_eq!(value_of(&settings, Row::PaneFade, &[], &identity), "On");
        assert!(adjust(&mut settings, Row::PaneFade, 1, &[]));
        assert!(!settings.pane_fade);
        assert!(settings.render().contains("pane_fade off"));
    }

    #[test]
    fn the_transition_row_steps_through_four_presets_and_wraps() {
        // A choice of four, not a switch: `None` is not the off position of
        // `Slide`, it is a transition with nothing to watch.
        assert!(Row::Transition.needs_animations());
        assert!(!Row::Transition.is_switch());
        assert_eq!(Row::Transition.label(), "Panel Transition");
        let mut settings = Settings::default();
        assert_eq!(settings.transition, crate::glide::Transition::Slide);
        assert_eq!(
            value_of(&settings, Row::Transition, &[], &identity),
            crate::glide::Transition::Slide.label()
        );
        // One press forward, three presses back round to the start.
        assert!(adjust(&mut settings, Row::Transition, 1, &[]));
        assert_eq!(settings.transition, crate::glide::Transition::Zoom);
        assert!(adjust(&mut settings, Row::Transition, 1, &[]));
        assert_eq!(settings.transition, crate::glide::Transition::None);
        assert!(settings.render().contains("transition None"));
        assert!(adjust(&mut settings, Row::Transition, -1, &[]));
        assert_eq!(settings.transition, crate::glide::Transition::Zoom);
    }

    #[test]
    fn the_chrome_opacity_row_steps_by_five_and_stops_at_eighty_five() {
        // The short scale: the window can go to half, the chrome cannot, because
        // a menu is a thing you read.
        assert!(Row::ChromeOpacity.needs_visual_effects());
        assert!(!Row::ChromeOpacity.is_switch());
        assert_eq!(Row::ChromeOpacity.label(), "Chrome Opacity");
        let mut settings = Settings::default();
        assert_eq!(settings.chrome_opacity, 100);
        assert_eq!(settings.chrome_alpha(), 1.0);
        assert_eq!(value_of(&settings, Row::ChromeOpacity, &[], &identity), "100 %");
        assert!(adjust(&mut settings, Row::ChromeOpacity, 1, &[]));
        assert_eq!(settings.chrome_opacity, 85);
        assert_eq!(value_of(&settings, Row::ChromeOpacity, &[], &identity), "85 %");
        // The floor is a lap, not a wall: down from 85 is back to opaque.
        assert!(adjust(&mut settings, Row::ChromeOpacity, -1, &[]));
        assert_eq!(settings.chrome_opacity, 100);
        assert!(adjust(&mut settings, Row::ChromeOpacity, 1, &[]));
        assert_eq!(settings.chrome_opacity, 85);
        // The master is what decides whether it is applied at all.
        assert_eq!(settings.chrome_alpha(), 1.0);
        settings.visual_effects = true;
        assert!((settings.chrome_alpha() - 0.85).abs() < f32::EPSILON);
        assert!(settings.render().contains("chrome_opacity 85"));
    }

    #[test]
    fn the_motion_blur_row_is_a_child_of_the_effects_master() {
        // Under the effects master rather than the motion one: it is a look, and
        // it does nothing at all when the document is still.
        assert!(Row::MotionBlur.needs_visual_effects());
        assert!(Row::MotionBlur.is_switch());
        assert_eq!(Row::MotionBlur.label(), "Scroll Motion Blur");
        let mut settings = Settings::default();
        assert!(settings.motion_blur);
        assert_eq!(value_of(&settings, Row::MotionBlur, &[], &identity), "On");
        assert!(adjust(&mut settings, Row::MotionBlur, 1, &[]));
        assert!(!settings.motion_blur);
        assert!(settings.render().contains("motion_blur off"));
    }

    #[test]
    fn the_opacity_row_steps_by_five_and_wraps_at_the_bottom() {
        // The whole offered range is the text's last readable fifth of the
        // scale, so the step is five and the ends are a lap rather than a wall:
        // nobody wants to hold a key down fifty times to get back to opaque.
        let mut settings = Settings::default();
        assert!(Row::VisualEffects.is_switch());
        assert!(!settings.visual_effects, "the effect is asked for, not given");
        assert!(!Row::WindowOpacity.is_switch());
        assert_eq!(settings.window_opacity, 100);
        assert_eq!(
            value_of(&settings, Row::WindowOpacity, &[], &identity),
            "100 %"
        );
        assert!(adjust(&mut settings, Row::WindowOpacity, -1, &[]));
        assert_eq!(settings.window_opacity, 95);
        assert_eq!(
            value_of(&settings, Row::WindowOpacity, &[], &identity),
            "95 %"
        );
        for _ in 0..8 {
            assert!(adjust(&mut settings, Row::WindowOpacity, -1, &[]));
        }
        assert_eq!(settings.window_opacity, 55);
        assert!(adjust(&mut settings, Row::WindowOpacity, -1, &[]));
        assert_eq!(settings.window_opacity, 50);
        // The floor is a lap: one more press is opaque again, which is how the
        // row is put back without counting the steps.
        assert!(adjust(&mut settings, Row::WindowOpacity, -1, &[]));
        assert_eq!(settings.window_opacity, 100);
        assert!(adjust(&mut settings, Row::WindowOpacity, 1, &[]));
        assert_eq!(settings.window_opacity, 50);
    }

    #[test]
    fn a_row_is_a_switch_or_a_step_or_an_action_but_only_one() {
        // The dialog reads these three to decide what Left and Right and Enter
        // do, so a row that answered yes to two of them would be a key pressed
        // to no effect.
        for row in Row::ALL {
            assert!(!(row.is_switch() && row.is_action()), "{row:?}");
            assert!(!(row.is_switch() && row.opens_picker()), "{row:?}");
            assert!(!(row.is_action() && row.opens_picker()), "{row:?}");
        }
    }
}
