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

//! The settings file: what the editor remembers between runs, and the values a
//! setting can hold.
//!
//! One line-oriented text file, shared by both front-ends. Not two files, and not
//! one file per front-end: a user who opens the same document in the window and in
//! a terminal has one set of preferences and expects it to be the same in both. A
//! theme, a tab width, a word-wrap switch -- these are facts about how the editor
//! behaves, not about which one is drawing it.
//!
//! What is *not* here is the drawing. The window keeps the font metrics and the
//! glyph buffers; the terminal keeps its cell grid. Everything in this module is a
//! value a line of text can carry, which is why the tab strip's three arrangements
//! live here too even though only one of the two front-ends draws a strip.
//!
//! The format is the same line-oriented one the session uses: a keyword, a space,
//! and the value. A settings file is small and read once at startup, so a real
//! parser would be a dependency bought for nothing -- and this crate has
//! deliberately stayed free of them.
//!
//! Unknown keywords are skipped rather than rejected, so a file written by a newer
//! version still loads the settings this one understands.

use nn_core::backup::BackupMode;
use nn_core::paths;
use nn_core::recorder::SavedMacros;
use nn_core::run::RunList;
use nn_core::{AutoPairs, Encoding, EolMode, WordChars};
use nn_core::search::SearchMode;

use crate::color::Rgb;
use crate::completion::AutoOptions;
use crate::keymap::Keymap;
use crate::dock::Dock;
use crate::doclist::{Column, Sort};
use crate::theme::Slot;
use crate::tone::Tone;

/// The port the listener takes when no other was asked for.
pub const DEFAULT_PORT: u16 = 8085;

/// The longest tab label the Tab Label Length row can ask for.
///
/// Sixty-four is past the point where a title says anything a strip can show
/// beside four or five neighbours, and it keeps the field a two-digit number.
pub const MAX_TAB_LABEL: usize = 64;

/// The most rows the Recent Files Count row can ask for.
///
/// Thirty is Notepad++'s ceiling for the same field, and it is also the cap the
/// session file keeps, so a list read from a file written by a build with a
/// larger number is trimmed rather than shown in part.
pub const MAX_RECENT_ROWS: usize = 30;

/// How the strip arranges its tabs.
///
/// The three arrangements Notepad++ offers under Settings > Preferences >
/// General > Tab Bar. Persisted by key, so the names are stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabLayout {
    /// One row across the top, clipped at the right edge.
    #[default]
    Horizontal,
    /// As many rows as the tabs need, up to three rows, then clipped.
    MultiLine,
    /// A column down the left edge of the pane.
    Vertical,
}

impl TabLayout {
    /// Every arrangement, in the order the menu cycles them.
    pub const ALL: [TabLayout; 3] = [
        TabLayout::Horizontal,
        TabLayout::MultiLine,
        TabLayout::Vertical,
    ];

    /// The keyword written to the settings file.
    pub fn key(self) -> &'static str {
        match self {
            TabLayout::Horizontal => "horizontal",
            TabLayout::MultiLine => "multiline",
            TabLayout::Vertical => "vertical",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|layout| layout.key() == text)
    }

    /// The label shown in the menu.
    pub fn label(self) -> &'static str {
        match self {
            TabLayout::Horizontal => "Single Row",
            TabLayout::MultiLine => "Multi-line",
            TabLayout::Vertical => "Vertical",
        }
    }

    /// The next arrangement, wrapping. What the menu entry does when picked.
    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|l| *l == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }

    /// Whether the strip runs down the side rather than across the top.
    pub fn is_vertical(self) -> bool {
        self == TabLayout::Vertical
    }
}

/// The size the document is drawn at when nothing says otherwise.
///
/// Named rather than repeated: the Preferences row, the default and
/// `Restore Default Zoom` all mean this number, and three fifteens in three
/// files are how they end up disagreeing.
pub const DEFAULT_FONT_SIZE: f32 = 15.0;

/// The fontconfig alias: the family the document is drawn in when the settings
/// name none.
///
/// Spelled the same in every language, because it is not a word -- it is the
/// name fontconfig answers to, and a translated one would ask for a font that
/// does not exist.
pub const MONOSPACE: &str = "Monospace";

/// The smallest and largest font size the preferences dialog offers.
pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 40.0;

/// The smallest and largest interface size the dialog offers.
///
/// Ten is where a menu still fits its longest label in the seventy centiwide
/// pixels a hundred-line window has; twenty-four is the largest that leaves the
/// document a third of the screen on a 1366-pixel laptop.
pub const MIN_UI_FONT_SIZE: f32 = 10.0;

pub const MAX_UI_FONT_SIZE: f32 = 24.0;

/// The interface size the window is drawn at when nothing says otherwise.
pub const DEFAULT_UI_FONT_SIZE: f32 = 15.0;
/// The window scales the preferences dialog steps through.
///
/// Zero is not a scale: it means "follow the display", which is the default and
/// the only answer that keeps following the window as it moves between screens.
/// The rest are multipliers for the screens where the desktop reports a density
/// of one on a panel dense enough that fifteen-pixel labels are the complaint.
///
/// A short list rather than a number, because the row is stepped with the arrow
/// keys and a size you have to type into a text field is not a preference
/// anybody changes twice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiScale(pub f32);

impl UiScale {
    /// What the row offers, in the order it steps through them.
    pub const ALL: [UiScale; 4] =
        [UiScale(0.0), UiScale(1.5), UiScale(1.75), UiScale(2.0)];

    /// The multiplier as the dialog writes it: `1.5`, `1.75`, `2`.
    pub fn label(self) -> String {
        format!("{}", self.0)
    }
}

/// The smallest and largest window scale `ui_scale` accepts.
///
/// A half and four times the furniture: below the first the labels stop being
/// legible, and above the second the bars take more of the window than the
/// document does.
pub const MIN_UI_SCALE: f32 = 0.5;
pub const MAX_UI_SCALE: f32 = 4.0;
/// The tab widths the preferences dialog offers.
pub const MIN_TAB_WIDTH: u16 = 1;
pub const MAX_TAB_WIDTH: u16 = 16;
/// The autosave intervals the preferences dialog offers, in seconds.
///
/// Zero is off. The upper bound is five minutes: past that the interval is
/// longer than most editing sessions and the feature stops being a safety net.
pub const MIN_AUTOSAVE: u32 = 0;
pub const MAX_AUTOSAVE: u32 = 300;
/// How many verbose backups to keep per file.
pub const MIN_BACKUP_KEEP: usize = 1;
pub const MAX_BACKUP_KEEP: usize = 100;
/// The longest idle time that opens the playground by itself, in minutes.
///
/// An hour. Past that the machine has almost certainly been left alone and a
/// screensaver that starts an hour late is a screensaver that never starts.
pub const MIN_PLAYGROUND_MINUTES: u32 = 0;
pub const MAX_PLAYGROUND_MINUTES: u32 = 60;

/// Which file dialog Open and Save As use.
///
/// The portal is the default because it is the only dialog that can reach a
/// user's bookmarks, their network shares, and -- under Flatpak or snap -- any
/// file at all. The built-in browser stays available because the portal is a
/// separate service that is not always running, and because a dialog drawn by
/// the application is the only one that works over a bare X connection with no
/// session bus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileDialog {
    /// Ask `org.freedesktop.portal.FileChooser`, falling back to the built-in
    /// browser when no portal answers.
    #[default]
    Portal,
    /// Always use the built-in browser.
    Builtin,
}

impl FileDialog {
    /// Every choice, in the order the preferences dialog cycles them.
    pub const ALL: [FileDialog; 2] = [FileDialog::Portal, FileDialog::Builtin];

    /// The keyword written to the settings file.
    pub fn key(self) -> &'static str {
        match self {
            FileDialog::Portal => "portal",
            FileDialog::Builtin => "builtin",
        }
    }

    /// The label shown in the preferences dialog.
    pub fn label(self) -> &'static str {
        match self {
            FileDialog::Portal => "System dialog",
            FileDialog::Builtin => "Built-in browser",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == text)
    }

    /// The next choice, wrapping. What a switch row does when stepped.
    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|mode| *mode == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

/// Where the Open and Save As dialogs start.
///
/// The reference's Default Directory page, which names exactly these two: the
/// directory of the document in front, or the one the last dialog was answered
/// in. Both dialogs ask the same question, so the answer is one setting, and
/// [`crate::session::Session::start_directory`] is where it is turned into a
/// path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DefaultDirectory {
    /// The directory of the document in front.
    #[default]
    FollowDocument,
    /// The last directory a dialog was answered in, whatever the document says.
    LastUsed,
}

impl DefaultDirectory {
    /// Every choice, in the order the preferences dialog cycles them.
    pub const ALL: [DefaultDirectory; 2] =
        [DefaultDirectory::FollowDocument, DefaultDirectory::LastUsed];

    /// The keyword written to the settings file.
    pub fn key(self) -> &'static str {
        match self {
            DefaultDirectory::FollowDocument => "document",
            DefaultDirectory::LastUsed => "last",
        }
    }

    /// The label shown in the preferences dialog.
    pub fn label(self) -> &'static str {
        match self {
            DefaultDirectory::FollowDocument => "Follow the document",
            DefaultDirectory::LastUsed => "Last used",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == text)
    }

    /// The next choice, wrapping.
    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|mode| *mode == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

/// What the Enter key puts at the start of the next line.
///
/// Defined in `nn_core`, because the editor is what puts it there and the
/// settings are read on the way in; re-exported here so a caller reading a
/// setting has one import for all of them.
pub use nn_core::editor::AutoIndent;

/// What the Tab key types.
///
/// Notepad++ calls the pair `Indent Using`, and the two choices are a literal
/// tab character or as many spaces as the next tab stop needs. The setting is
/// about what is typed from now on, never about what is already in the file:
/// converting existing tabs is `Edit > Blank Operations`, and doing it silently
/// while a setting changes would rewrite a document the user did not open to
/// edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IndentUsing {
    /// Spaces, up to the next tab stop.
    #[default]
    Space,
    /// The tab character itself.
    Tab,
}

impl IndentUsing {
    /// Every choice, in the order the preferences dialog steps them.
    pub const ALL: [IndentUsing; 2] = [IndentUsing::Space, IndentUsing::Tab];

    /// The keyword written to the settings file.
    pub fn key(self) -> &'static str {
        match self {
            IndentUsing::Space => "space",
            IndentUsing::Tab => "tab",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|using| using.key() == text)
    }

    /// The label shown in the preferences dialog, which is the manual's.
    pub fn label(self) -> &'static str {
        match self {
            IndentUsing::Space => "Space characters",
            IndentUsing::Tab => "Tab character",
        }
    }
}

// The themes a document can be drawn in moved to `nn-shared` in the
// hundred-and-thirteenth pass: which themes exist, what they are called and
// the keyword each is stored as are decisions both front-ends have to make
// the same way, and the terminal has to offer the same fifty. What stays here
// is the colours, which only a screen can use.
pub use crate::theme::ThemeChoice;

// What is left of this choice's own behaviour is the colours, and the colours
// are the catalogue's: `themes::palette_of` reads them.
/// The smallest and largest depths the preferences dialog offers.
///
/// One level below the root is a shallow search -- a folder of files and the
/// folders under it -- and 64 is past any tree a reader browses by hand. Zero is
/// not offered: a walk that cannot leave the root is not a search of a tree, and
/// the menu row that asks for one would look broken.
pub const MIN_SEARCH_DEPTH: u8 = 1;
pub const MAX_SEARCH_DEPTH: u8 = 64;

/// The smallest large-file ceiling the Performance row offers, in megabytes.
///
/// One, because a reader who ticks the switch and leaves the field alone gets
/// the default, and a reader who empties it gets the smallest number that still
/// means "a file bigger than this". Zero would mean every document, which is
/// the switch turned off said the other way round.
pub const MIN_LARGE_MB: u32 = 1;

/// The largest: four gigabytes of text.
///
/// Past it the number stops describing a file a person opens in an editor, and
/// a ceiling nobody can reach is the switch turned off with extra steps.
pub const MAX_LARGE_MB: u32 = 4096;

/// The fewest characters the Auto-Completion page lets a word be before the list
/// opens by itself.
///
/// One, because zero would mean the list opens on an empty word -- which is the
/// switch turned off said the other way round, and the field is a number.
pub const MIN_AUTO_COMPLETE: usize = 1;

/// The most: a list that waits for a word this long never opens.
pub const MAX_AUTO_COMPLETE: usize = 32;

/// How the line the caret stands on is marked.
///
/// Notepad++'s Editing 1 page: nothing at all, the line's background, or a
/// rectangle around the line. The band is the default and the one that was here
/// before the row existed -- the line under the caret was always shaded, and a
/// settings file written by an older build reads back as this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CurrentLine {
    /// No indicator at all: the caret says where the caret is, and the line it
    /// stands on looks like every other line.
    None,
    /// The line's background, in the theme's current-line colour. The default,
    /// and what this build did before the row existed.
    #[default]
    Highlight,
    /// A rectangle around the line, in that same colour: the window's shape for
    /// a reader who wants the line marked without a band behind the text.
    Frame,
}

impl CurrentLine {
    /// Every value, in the order the dialog steps through them.
    pub const ALL: [CurrentLine; 3] =
        [CurrentLine::None, CurrentLine::Highlight, CurrentLine::Frame];

    /// The word the settings file holds.
    pub fn key(self) -> &'static str {
        match self {
            CurrentLine::None => "none",
            CurrentLine::Highlight => "highlight",
            CurrentLine::Frame => "frame",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == text)
    }

    /// The label the preferences dialog shows, which is the manual's.
    pub fn label(self) -> &'static str {
        match self {
            CurrentLine::None => "None",
            CurrentLine::Highlight => "Highlight Background",
            CurrentLine::Frame => "Frame",
        }
    }
}

/// Where the caret may stand, Notepad++'s Editing 1 page.
///
/// The manual offers three answers, and the middle one is why this is not a
/// switch: virtual space can be had for a rectangle only. `Disabled` is what
/// this build did before the row existed -- the caret stops at the last
/// character -- and Notepad++'s own default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VirtualSpace {
    /// The caret never stands past the end of a line.
    #[default]
    Disabled,
    /// Only while a rectangular block is being drawn: a column selection past
    /// the end of a short line is what virtual space is for, and a reader who
    /// wants the caret to stop at the text everywhere else still gets that.
    Rectangular,
    /// Always.
    Enabled,
}

impl VirtualSpace {
    /// Every value, in the order the dialog steps through them.
    pub const ALL: [VirtualSpace; 3] = [
        VirtualSpace::Disabled,
        VirtualSpace::Rectangular,
        VirtualSpace::Enabled,
    ];

    /// The word the settings file holds.
    pub fn key(self) -> &'static str {
        match self {
            VirtualSpace::Disabled => "disabled",
            VirtualSpace::Rectangular => "rectangular",
            VirtualSpace::Enabled => "enabled",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.key() == text)
    }

    /// The label the preferences dialog shows, which is the manual's.
    pub fn label(self) -> &'static str {
        match self {
            VirtualSpace::Disabled => "Disable",
            VirtualSpace::Rectangular => "Rectangular Selection Only",
            VirtualSpace::Enabled => "Enable",
        }
    }

    /// Whether the caret may stand past the end of its line right now.
    ///
    /// `rectangle` is the shell's answer to whether a block is being drawn,
    /// which is a fact about the tab and not about the setting: the middle
    /// value is the only one that reads it.
    pub fn allows(self, rectangle: bool) -> bool {
        match self {
            VirtualSpace::Disabled => false,
            VirtualSpace::Rectangular => rectangle,
            VirtualSpace::Enabled => true,
        }
    }
}

/// The blink period the preferences row starts on, in milliseconds.
///
/// Scintilla's default, and the period Windows itself blinks at: half of it
/// with the caret drawn, half without.
pub const DEFAULT_BLINK_MS: u32 = 500;

/// The fastest and slowest the blink row goes.
///
/// Zero is the steady caret, which the manual's slider cannot say but a reader
/// who dislikes a blinking caret needs. Two seconds for the other end: past it
/// the caret is off so long that the window looks unfocused.
pub const MIN_BLINK_MS: u32 = 0;
pub const MAX_BLINK_MS: u32 = 2000;

/// How much one press of the blink row moves, in milliseconds.
///
/// A hundred, and the default is a multiple of it, so no press ever lands
/// between the steady caret and the fastest one that is still a blink: fifty
/// milliseconds a phase would be a caret that flickers rather than blinks, and
/// forty frames a second spent on the thing.
pub const BLINK_STEP_MS: u32 = 100;

/// The thinnest and thickest the current-line frame goes, in pixels.
///
/// The manual's Width slider without its zero: a frame of no thickness is the
/// indicator turned off, which is the row above's `None`.
pub const MIN_FRAME_WIDTH: u16 = 1;
pub const MAX_FRAME_WIDTH: u16 = 5;

/// How the caret is drawn, as the manual's pulldown lists it.
///
/// The first three are bars of one, two and three pixels; `None` is the
/// pulldown's zero, a caret the reader cannot see; the last two fill a
/// character cell, the one before the caret and the one after it. Two pixels is
/// the default because that is what this build drew before the row existed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaretStyle {
    /// A bar one pixel wide.
    Bar1,
    /// A bar two pixels wide: what this build always drew.
    #[default]
    Bar2,
    /// A bar three pixels wide.
    Bar3,
    /// Nothing at all.
    None,
    /// A filled cell over the character before the caret.
    Block,
    /// A filled cell over the character after the caret.
    BlockAfter,
}

impl CaretStyle {
    /// Every value, in the order the manual's pulldown lists them.
    pub const ALL: [CaretStyle; 6] = [
        CaretStyle::Bar1,
        CaretStyle::Bar2,
        CaretStyle::Bar3,
        CaretStyle::None,
        CaretStyle::Block,
        CaretStyle::BlockAfter,
    ];

    /// The word the settings file holds.
    pub fn key(self) -> &'static str {
        match self {
            CaretStyle::Bar1 => "bar1",
            CaretStyle::Bar2 => "bar2",
            CaretStyle::Bar3 => "bar3",
            CaretStyle::None => "none",
            CaretStyle::Block => "block",
            CaretStyle::BlockAfter => "block-after",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.key() == text)
    }

    /// The label the preferences dialog shows.
    pub fn label(self) -> &'static str {
        match self {
            CaretStyle::Bar1 => "1 px",
            CaretStyle::Bar2 => "2 px",
            CaretStyle::Bar3 => "3 px",
            CaretStyle::None => "None",
            CaretStyle::Block => "Block",
            CaretStyle::BlockAfter => "Block After",
        }
    }

    /// Whether the caret fills a character cell instead of drawing a bar.
    pub fn is_block(self) -> bool {
        matches!(self, CaretStyle::Block | CaretStyle::BlockAfter)
    }

    /// How wide the bar is in pixels, or `None` for the shapes that are not a
    /// bar: a block is as wide as the character under it, which only a view
    /// that has measured the font can say, and `None` draws nothing.
    pub fn bar_width(self) -> Option<f32> {
        match self {
            CaretStyle::Bar1 => Some(1.0),
            CaretStyle::Bar2 => Some(2.0),
            CaretStyle::Bar3 => Some(3.0),
            _ => None,
        }
    }

}

/// How many editors a launch may share.
///
/// The manual's Multi-Instance page, less its Panel State boxes: this build does
/// not carry panel state in the session at all, so there is nothing for those
/// boxes to make an exception of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MultiInstance {
    /// One editor: a second launch hands its files over and exits.
    ///
    /// The default, and what this build did before the row existed.
    #[default]
    Mono,
    /// Every launch opens a window of its own, whatever is already running.
    Always,
    /// A launch that opens a session opens a window of its own; anything else
    /// hands over.
    ///
    /// The manual's `Open session in a new instance`, whose point is that a
    /// session is a whole sitting rather than a file, so adopting it into
    /// whatever is on screen would mix two sittings.
    Session,
}

impl MultiInstance {
    /// Every value, in the order the dialog steps through them.
    pub const ALL: [MultiInstance; 3] = [
        MultiInstance::Mono,
        MultiInstance::Always,
        MultiInstance::Session,
    ];

    /// The word the settings file holds.
    pub fn key(self) -> &'static str {
        match self {
            MultiInstance::Mono => "mono",
            MultiInstance::Always => "always",
            MultiInstance::Session => "session",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == text)
    }

    /// The label the preferences dialog shows.
    ///
    /// The manual's first radio button is `Default (mono-instance)`, and the
    /// bracket stays: it is the part that says what the value means. The other
    /// two are shortened from the manual's sentences to what fits beside the
    /// label column.
    pub fn label(self) -> &'static str {
        match self {
            MultiInstance::Mono => "Mono-Instance",
            MultiInstance::Always => "Always",
            MultiInstance::Session => "Session",
        }
    }
}

/// Which open documents are watched for a change on disk.
///
/// A poll, not a watch: one `stat` per document per second costs microseconds
/// and holds no descriptor open, which is the trade the disk check already
/// made. This only decides how many documents it is asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileStatus {
    /// Check nothing. The buffer is what the reader edits, and the file is read
    /// again only when it is opened.
    Off,
    /// Check the document in front.
    Current,
    /// Check every open document, which is what this build did before the
    /// choice existed.
    #[default]
    All,
}

impl FileStatus {
    /// Every value, in the order the dialog steps through them.
    pub const ALL: [FileStatus; 3] = [FileStatus::Off, FileStatus::Current, FileStatus::All];

    /// The word the settings file holds.
    pub fn key(self) -> &'static str {
        match self {
            FileStatus::Off => "off",
            FileStatus::Current => "current",
            FileStatus::All => "all",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == text)
    }

    /// The label the preferences dialog shows.
    pub fn label(self) -> &'static str {
        match self {
            FileStatus::Off => "Disable",
            FileStatus::Current => "This document",
            FileStatus::All => "All documents",
        }
    }
}

/// What the list that opens by itself offers, Notepad++'s `_autocStatus`.
///
/// Three values rather than its four: it also has a "none", and here that is
/// the [`Settings::auto_complete`] switch, which says whether the list opens at
/// all. Two settings for one answer is a settings file that can contradict
/// itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoStatus {
    /// Words from the document and from the learned vocabulary.
    ///
    /// The default, because that is what this build offered before the choice
    /// existed: a list of the words already in the buffer.
    #[default]
    Word,
    /// Function names, from the document's declarations and the `.api` file.
    Function,
    /// Both, functions first: a call is usually what is being typed.
    Both,
}

impl AutoStatus {
    /// Every value, in the order the dialog steps through them.
    pub const ALL: [AutoStatus; 3] = [
        AutoStatus::Word,
        AutoStatus::Function,
        AutoStatus::Both,
    ];

    /// The word the settings file holds.
    pub fn key(self) -> &'static str {
        match self {
            AutoStatus::Word => "word",
            AutoStatus::Function => "function",
            AutoStatus::Both => "both",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.key() == text)
    }

    /// The label the preferences dialog shows.
    pub fn label(self) -> &'static str {
        match self {
            AutoStatus::Word => "Words",
            AutoStatus::Function => "Functions",
            AutoStatus::Both => "Words and functions",
        }
    }

    /// Whether words are offered.
    pub fn offers_words(self) -> bool {
        matches!(self, AutoStatus::Word | AutoStatus::Both)
    }

    /// Whether functions are offered.
    pub fn offers_functions(self) -> bool {
        matches!(self, AutoStatus::Function | AutoStatus::Both)
    }
}

/// The indentation one language asks for, where it differs from the default.
///
/// The two settings that differ by language are the two Notepad++ keeps per
/// language in `langs.xml`: how wide a tab stop is, and whether Tab types
/// spaces. Auto-indent and Backspace-unindents stay global, because they are
/// about the keystroke rather than about the language's house style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IndentOverride {
    /// This language's tab width, or `None` to use the default's.
    pub tab_width: Option<u16>,
    /// What Tab types here, or `None` to use the default's.
    pub indent_using: Option<IndentUsing>,
}

impl IndentOverride {
    /// Whether this language asks for nothing the default does not already do.
    pub fn is_default(&self) -> bool {
        self.tab_width.is_none() && self.indent_using.is_none()
    }
}

/// Everything the user can change that survives a restart.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Which palette to draw with.
    pub theme: ThemeChoice,
    /// The columns the Document List panel shows, in the order it shows them.
    ///
    /// The manual's header menu: `Name` is always there, `Ext.` and `Path` are
    /// the two a reader turns on. Kept as a list rather than as switches so the
    /// columns can be drawn left to right in the order they are written down.
    pub doc_list_columns: Vec<Column>,
    /// The column the Document List is sorted by, and which way round.
    ///
    /// Remembered because the manual's panel remembers it: a reader who sorted
    /// by path is working through a folder, and being put back on `Name` at the
    /// next start would undo the arrangement they made.
    pub doc_list_sort: Sort,
    /// The hint of colour the dark chrome wears, which is the Dark Mode row's
    /// Tones. It lays its tint over a dark theme and leaves a light one alone,
    /// so a reader who follows the desktop gets the tint in the evening and the
    /// plain page at noon.
    pub tone: Tone,
    /// Which `stylers.xml` the per-language style tables come from.
    ///
    /// A stem, not a path: `stylers` is `<config>/npp/stylers.xml`, which is
    /// where Notepad++ keeps the set it calls by the same name, and where the
    /// Style Configurator saves the one in force. The colours themselves are the
    /// file's -- changing one is editing it, not writing a line here -- and this
    /// line only says which file the two front-ends read.
    pub style_set: String,
    /// The editor font size in pixels.
    pub font_size: f32,
    /// The family the document is drawn in, when it is not `Monospace`.
    ///
    /// A name as fontconfig spells it, kept from the `Font Family` row. `None`
    /// is the fontconfig alias, which is what the editor used before the row
    /// existed; a name this machine does not have is kept in the file and drawn
    /// as `Monospace` for the session, so a settings file carried between two
    /// machines is not rewritten by the one that has fewer fonts.
    pub font_family: Option<String>,
    /// Whether the document is shaped with its face's ligatures.
    ///
    /// Off, which is what the editor drew before the row existed: `->` is two
    /// characters and two glyphs. On, the shaper is asked for `liga`, `clig` and
    /// `calt`, and a programming face draws the arrow it was drawn to draw. A
    /// face with no ligatures is unaffected either way.
    pub ligatures: bool,
    /// How big the window furniture is drawn, in pixels at scale 1.
    ///
    /// The menu bar, the toolbar, the tab strip, the status bar and the panels
    /// are shaped at this size, and the line height follows it by the document's
    /// four-thirds. Separate from `font_size` because the two are separate
    /// questions: a reader who wants 22-pixel text on a laptop may still want a
    /// menu bar that leaves the page room.
    pub ui_font_size: f32,
    /// How big the window furniture is drawn: the menu bar, the toolbar, the tab
    /// strip, the status bar and the panels.
    ///
    /// Zero, the default, means "follow the display": a 4K monitor whose desktop
    /// reports a scale of 2 gets furniture twice the size. A number is an
    /// override, for the screens where the desktop reports 1 on a dense panel and
    /// the labels come out too small to read. A setting rather than a menu command
    /// because it is a fact about the screen, and it should be there again next
    /// launch.
    pub ui_scale: f32,
    /// How many columns a tab occupies.
    pub tab_width: u16,
    /// What the Tab key types: spaces up to the next stop, or a tab.
    pub indent_using: IndentUsing,
    /// Whether Backspace over a line's leading indentation goes back a stop.
    ///
    /// Off by default, because it is off in Notepad++ and because a Backspace
    /// that removes four characters where one was expected is a surprise the
    /// first time it happens on text that only looked like indentation.
    pub backspace_unindents: bool,
    /// What Enter puts at the start of the next line.
    pub auto_indent: AutoIndent,
    /// Per-language tab width and Tab key, keyed by the language's name.
    ///
    /// Sparse and sorted on the way out, like `styles`: a language with no entry
    /// indents the way the four rows above say, which is what every document did
    /// before the per-language rows existed.
    pub indent_overrides: Vec<(String, IndentOverride)>,
    /// Whether long lines wrap.
    pub wrap: bool,
    /// How the line the caret stands on is marked: nothing, a band, or a
    /// rectangle around it.
    ///
    /// The band by default, which is what both front-ends drew before the row
    /// existed. `None` is the row's own name for "no indicator", and a reader who
    /// wants it is looking at a split view where two bands are one too many.
    pub current_line: CurrentLine,
    /// How the caret itself is drawn: a bar of one to three pixels, a filled
    /// character cell, or nothing.
    ///
    /// Two pixels by default, which is what this build drew before the row
    /// existed; the manual's own default is the one-pixel bar, and a reader who
    /// wants that has the row.
    pub caret: CaretStyle,
    /// The blink period in milliseconds, or zero for a caret that never blinks.
    ///
    /// Read through [`Settings::caret_blink`], which is the half of it the
    /// window draws with.
    pub caret_blink_ms: u32,
    /// The thickness of the current-line frame in pixels, when the row above
    /// says the line is marked with a frame.
    pub frame_width: u16,
    /// Whether the view may scroll a page past the last line.
    ///
    /// Off, which is what this build did before the row existed and what a
    /// reader expects of a document that ends: the last line stops at the
    /// bottom edge. Notepad++ ships it on; the choice is the reader's here
    /// because a window that scrolls past its text needs a reason to.
    pub scroll_beyond: bool,
    /// Whether the caret may stand past the end of its line: never, only while a
    /// rectangle is being drawn, or always.
    ///
    /// Off by default, which is what this build did before the row existed.
    pub virtual_space: VirtualSpace,
    /// Where the vertical edges stand, as the reader typed them.
    ///
    /// The manual's Multiple Vertical Edges box: zero or more character columns,
    /// separated by whitespace, and an empty box is no edge at all. Read through
    /// [`Settings::edges`], which is the only place a column becomes a number.
    pub edge_columns: String,
    /// Whether an edge is drawn as a shaded background rather than as a line.
    ///
    /// The manual's Background mode box: the text to the right of each edge is
    /// tinted instead of ruled.
    pub edge_background: bool,
    /// Where each panel is kept: which edge, how thick, and where a floating one
    /// was left.
    ///
    /// Notepad++ moves its panels by dragging their title bars and remembers the
    /// result; so does this, and the file holds only what was moved.
    pub dock: Dock,
    /// Whether a line that differs from the file as it was loaded is marked in a
    /// column beside the text.
    ///
    /// The manual's Change History box on the Margins/Border/Edge page, on by
    /// default as it is there. The column is four pixels wide and says the one
    /// thing no other part of the window says: which lines are not the file's.
    pub change_history: bool,
    /// Which open documents are checked for a change on disk.
    ///
    /// Every open document by default, which is what this build did before the
    /// choice existed: a build that rewrites a header while it is open in a tab
    /// behind the one being edited is the case the poll is for.
    pub file_status: FileStatus,
    /// Whether a change on disk is adopted without asking.
    ///
    /// On, which is what this build did before the question existed: a clean
    /// buffer was reloaded and a dirty one was flagged. Off, every change is
    /// asked about in both front-ends, which is the manual's `Update silently`
    /// left unchecked -- the reader decides which of the two texts is the one
    /// they meant, because two writers of one file is exactly the case where
    /// neither answer can be guessed.
    pub update_silently: bool,
    /// Whether find-in-files walks into folders whose name starts with a dot.
    ///
    /// Off, so a tree's `.git` and `.cache` stay out of a search. A source tree
    /// that keeps its code under a dotted folder is the case the switch is for.
    pub search_hidden: bool,
    /// How many folders deep find-in-files walks.
    pub search_depth: u8,
    /// Whether a large document stops being highlighted and folded.
    ///
    /// On by default, which is what this build did before the switch existed:
    /// syntax highlighting and fold computation are both O(file), and on a file
    /// being scrolled through rather than read they are the difference between a
    /// document that opens and one that appears to hang.
    pub large_file: bool,
    /// The ceiling that decision is made at, in megabytes.
    ///
    /// Sixteen by default, which is the constant this build had before the row
    /// existed rather than the manual's two hundred: sixteen million characters
    /// is where highlighting already costs several seconds on the machines this
    /// editor is used on, and a reader who has the memory to spend can say so
    /// here. Read through [`Settings::large_file_limit`].
    pub large_mb: u32,
    /// Whether a document over the ceiling still completes words.
    ///
    /// The manual's `Allow Auto-completion`, and off by default because that is
    /// what this build did before the box existed: completing a word walks the
    /// document for candidates, which is the pass the ceiling is there to avoid.
    pub large_allow_complete: bool,
    /// Whether a document over the ceiling still lights the word under the
    /// caret.
    ///
    /// The manual's `Allow Smart Highlighting`, and off by default for the same
    /// reason as the box above: lighting every occurrence of a word is one pass
    /// over the document per frame, and that is the cost the ceiling exists to
    /// avoid. It is also the one of the three a reader with memory to spare is
    /// most likely to want back.
    pub large_allow_smart: bool,
    /// Whether a document over the ceiling still pairs the brace at the caret.
    ///
    /// On by default, and the manual's `Allow Brace Match`. The scan runs from
    /// the caret to its partner, so it is short unless the partner is far away.
    pub large_allow_brace: bool,
    /// Whether the completion list opens by itself while a word is typed.
    ///
    /// The manual's `Enable auto-completion`, and off by default. That is not
    /// what Notepad++ does, and it is deliberate: a list that appears on the
    /// third letter of every word is the first thing people turn off in the
    /// other editor, and this build has only ever opened it on a command. A
    /// reader who wants the other behaviour has the page.
    pub auto_complete: bool,
    /// How many characters of the word have to be typed before it opens.
    ///
    /// Three by default: two letters match half a document, and the list that
    /// arrives then is noise rather than a choice.
    pub auto_complete_chars: usize,
    /// Whether it opens with the caret inside a word rather than at its end.
    pub auto_complete_middle: bool,
    /// Whether a word that starts with a digit is left alone.
    ///
    /// On by default, which is the manual's setting: `123` is a number.
    pub auto_complete_ignore_numbers: bool,
    /// Whether a list with one candidate is taken without being shown.
    pub auto_complete_single: bool,
    /// What the list that opens by itself offers.
    pub auto_complete_status: AutoStatus,
    /// Whether function completion reads the `.api` file for the language.
    ///
    /// On, which is what Notepad++ does and the reason the files ship: a name
    /// the buffer has never held is the whole value of the file. Off, the list
    /// is the document's own declarations, as before.
    pub api_file: bool,
    /// Whether word completion also offers the words learned from this
    /// machine's saved documents.
    ///
    /// On. The store is local to the machine and never leaves it, and a
    /// vocabulary a writer cannot see is the thing nobody turns on.
    pub vocabulary: bool,
    /// Whether the desktop's input method may compose text in the document.
    ///
    /// On, because a Japanese, Chinese or Korean keyboard that cannot compose
    /// in the window types nothing at all. Off is for a reader whose input
    /// method grabs a key they meant for the editor.
    pub ime: bool,
    /// Whether typing `>` in an HTML or an XML document writes the closing tag.
    ///
    /// On, which is the manual's default for the two markup languages and the
    /// reason the switch exists at all: it is off for every other language
    /// whatever this says, because a `Vec<T>` is not a tag.
    pub auto_close_tags: bool,
    /// Whether a reload scrolls to the end of the document.
    ///
    /// Off by default. On, the tail of a log that another program is appending
    /// to stays at its newest line without the reader pressing anything.
    pub scroll_after_reload: bool,
    /// Whether the minimap is shown.
    pub minimap: bool,
    /// Whether anything in the window moves on its own: the master switch.
    ///
    /// Off by default, so an existing settings file keeps the window it had.
    /// On, the rows under it decide which effects are wanted; off, the window
    /// behaves as if motion had never been added, whatever those rows hold.
    pub animations: bool,
    /// Whether the wheel glides to where it is going instead of jumping.
    ///
    /// A child of `animations`: it holds its value while the master is off, so
    /// turning the master back on does not have to be set up again.
    pub smooth_scrolling: bool,
    /// The curve and duration every glide uses.
    pub motion: crate::glide::Motion,
    /// Whether a flick of the wheel coasts on after the last notch.
    ///
    /// Off by default: a trackpad already sends momentum of its own, and two
    /// momenta together make the page run away. A mouse wheel has none.
    pub inertia: bool,
    /// Whether a dropdown slides and fades into place instead of appearing.
    pub smooth_menus: bool,
    /// Whether a palette swap fades from the old colours to the new ones.
    pub theme_fade: bool,
    /// Whether a change of buffer cross-fades instead of cutting.
    ///
    /// The frame on screen is kept in a texture of its own and blended out over
    /// the new one, so switching tabs reads as a change of page rather than as a
    /// jump. The only row in the batch that costs a copy a frame; see
    /// `nn_app::renderer`.
    pub cross_fade: bool,
    /// Whether a panel that appears slides up into place.
    ///
    /// The dock is laid out every frame anyway, so the slide is the panel's
    /// thickness growing from nothing to what it was: no pass, no texture, and
    /// the text inside is clipped by the rectangle as it grows.
    pub panel_slide: bool,
    /// Whether the pane without the caret is washed towards the page colour.
    ///
    /// The wash fades in over 120 ms when the focus moves, so the two panes hand
    /// it over rather than one snapping on as the other snaps off.
    pub pane_fade: bool,
    /// How a panel that appears arrives: none, a fade, a slide or a zoom.
    ///
    /// Its own row rather than four switches: it is one choice, and the slide is
    /// what the row means when nobody has said otherwise.
    pub transition: crate::glide::Transition,
    /// How opaque the chrome is: the menu bar, the dropdowns, the tooltips, the
    /// docks and the status bar, in per cent.
    ///
    /// Never below 85: a menu is a thing you read, and a menu you can read the
    /// document through is a menu that has stopped being one.
    pub chrome_opacity: u8,
    /// Whether Page Up and Page Down turn the page in three dimensions.
    ///
    /// A child of `animations`: the view jumps to the new page and the page that
    /// was there folds away over it, which is a gesture and not a scroll.
    pub page_turn: bool,
    /// Whether a panel leans back as it arrives and settles flat.
    ///
    /// A child of `animations`, because it is motion and it happens inside the
    /// panel slide: with the slide off the panel is simply there, and there is
    /// nothing to lean out of.
    pub tilted_panels: bool,
    /// Whether the window behind a dialog, a dropdown or a floating panel is
    /// blurred and drawn under it: glass.
    ///
    /// On by default, and it costs a kept frame plus two quarter-res passes only
    /// while something is open over the document.
    pub glass: bool,
    /// Whether a document that is gliding leaves a frame of itself behind.
    ///
    /// The cheapest motion blur there is: the texture the cross-fade already
    /// keeps, laid over the new frame at a fifth while the text moves, and
    /// cleared the frame it stops.
    pub motion_blur: bool,
    /// The second master: everything the GPU draws that does not move.
    ///
    /// Off by default, like `animations`, and with its own children.
    pub visual_effects: bool,
    /// How much of the desktop shows through the window, in per cent.
    ///
    /// 100 is opaque. The compositor does the blending, so this costs nothing
    /// per frame; see `nn_app::opacity`.
    pub window_opacity: u8,
    /// Whether the menus, the tooltips and the dialogs cast a shadow.
    pub panel_shadows: bool,
    /// Whether the page behind the text is a gradient with a vignette.
    pub backdrop: bool,
    /// Whether the page carries a grain of noise, one speckle per pixel.
    pub grain: bool,
    /// Whether the caret and the selection edge glow.
    pub caret_glow: bool,
    /// Whether the page is drawn as a tube: scanlines between the lines of text.
    pub crt: bool,
    /// The third master: the little effects that answer a keystroke. Off by
    /// default, and the three rows under it are only on offer while it is on.
    ///
    /// A master of its own rather than a child of `visual_effects`: these are
    /// not a page that looks a certain way, they are a reaction to typing, and a
    /// reader who wants a still, plain page should not have to give up the
    /// shadows to get one.
    pub sfx: bool,
    /// A ring spreading out from the caret, like a drop in water.
    pub sfx_ripple: bool,
    /// A handful of sparks thrown off the keystroke.
    pub sfx_sparks: bool,
    /// A flame over the caret that gutters and goes out.
    pub sfx_wick: bool,
    /// Whether the toolbar is shown.
    pub toolbar: bool,
    /// The labels of the toolbar's buttons the reader has hidden, in the
    /// English the catalogue is keyed by.
    ///
    /// A list rather than one row per button, because a bar has thirty-two of
    /// them and a settings dialog cannot: the Toolbar Buttons dialog is where
    /// they are flipped, and this is what it writes. Empty by default, which is
    /// the bar Notepad++ ships. A label the bar no longer has is kept as it is
    /// written rather than dropped on the way in -- a button a later pass
    /// renames would otherwise come back without a word.
    pub toolbar_hidden: Vec<String>,
    /// Whether the menu bar is hidden. F10 brings it back for the session.
    pub hide_menu_bar: bool,
    /// Whether the two buttons at the right end of the menu bar are drawn.
    ///
    /// On, which is what Notepad++ ships. Off, the bar is a list of menus and
    /// nothing else, which is what a reader who reaches it with the keyboard
    /// wants of it.
    pub menu_buttons: bool,
    /// Whether the status bar is hidden.
    pub hide_status_bar: bool,
    /// Whether the function list is shown.
    pub function_list: bool,
    /// Whether closing the find bar drops its highlights.
    ///
    /// On by default, which is what Notepad++ does: a search you have finished
    /// with should not leave the document speckled. Turning it off keeps the
    /// highlights after the bar closes, which is what you want when the point of
    /// the search was to see every occurrence at once.
    pub volatile_find: bool,
    /// Whether the search opens as Notepad++'s floating window instead of the
    /// bar docked along the bottom.
    ///
    /// Off by default, because the bar was here first and it reserves no space
    /// the text could have used. On, the same search is drawn as a sheet with
    /// tabs -- the presentation Notepad++ ships.
    pub find_floating: bool,
    /// Whether the find bar tells case apart, kept across a restart.
    ///
    /// The four find options are stored for the reason a search box keeps its
    /// history: a reader who works in a case-sensitive codebase turns this on
    /// once, and a program that forgets it every morning is a program that asks
    /// the same question every morning.
    pub find_case: bool,
    /// Whether the find bar matches whole words only.
    pub find_word: bool,
    /// How the find bar reads its pattern.
    pub find_mode: SearchMode,
    /// Whether a search wrapping past the end of the document continues at the
    /// start. On by default, as in Notepad++.
    pub find_wrap: bool,
    /// Whether the word under the caret lights up every other occurrence of
    /// itself.
    ///
    /// On by default, which is what both front-ends did before the switch
    /// existed: the highlight is the one that tells a reader where a name is
    /// used without them asking a search for it, and a reader who finds it
    /// noisy turns it off here rather than learning to live with it.
    pub smart_highlight: bool,
    /// Whether smart highlighting tells `Foo` from `foo`.
    ///
    /// On by default, which is what this build did before the rows existed: a
    /// name in a program is case-sensitive, and lighting up the wrong one is
    /// more confusing than lighting up nothing.
    pub smart_case: bool,
    /// Whether smart highlighting lights up every occurrence, or only the
    /// whole words.
    ///
    /// Whole words by default, which is what this build did before the row
    /// existed: `foo` lighting up inside `foobar` is noise, and the Style menu's
    /// `Style All Occurrences of Token` would paint half a word in a colour the
    /// reader asked for a word.
    pub smart_word: bool,
    /// Whether the search bar's own two boxes decide the two rules above.
    ///
    /// Off by default, the manual's unchecked `Use Find dialog settings`: the
    /// pair of rows is the answer unless the reader says otherwise, and a
    /// highlight that changed shape when a search was opened would be a
    /// highlight nobody could predict.
    pub smart_follow_find: bool,
    /// The line ending a new document starts with.
    ///
    /// `LF` rather than the platform's, because the editor runs on Linux, on a
    /// terminal over SSH, and on the files people keep in git: a document that
    /// began `CRLF` on this machine would be the odd one in every diff. The row
    /// in Preferences exists for the reader who wants otherwise.
    pub new_eol: EolMode,
    /// The encoding a new document starts with.
    pub new_encoding: Encoding,
    /// The language a new document starts with, by name, or `None` for the
    /// built-in lexer.
    pub new_language: Option<String>,
    /// Whether the playground can be opened, from the keyboard and by idling.
    ///
    /// On by default. It is a shortcut and a screensaver, not a mode the window
    /// enters on its own, so there is nothing to be surprised by.
    pub playground: bool,
    /// How many minutes of no input open the playground by itself.
    ///
    /// Zero -- never -- by default: a screen that turns into a room while
    /// someone is reading it is a screen that has taken the document away.
    pub playground_after: u32,
    /// Which chord runs which command.
    pub keymap: Keymap,
    /// Colours the user changed in the Style Configurator.
    ///
    /// Sparse: only the slots that differ from the theme's own palette are
    /// stored, so switching between light and dark keeps the user's edits on top
    /// of whichever base they picked. Sorted by slot so the file is stable.
    pub styles: Vec<(Slot, Rgb)>,
    /// The commands saved in the Run menu.
    pub runs: RunList,
    /// The macros the user saved, played from the Macro menu.
    ///
    /// Saved with their steps, not as a name: a row that says "Macro 1" and does
    /// nothing when it is chosen is worse than no row at all.
    pub macros: SavedMacros,
    /// How the tab strip arranges its tabs.
    pub tab_layout: TabLayout,
    /// Whether a double click on a tab closes its document.
    ///
    /// Off by default, which is the manual's unchecked box and what this build
    /// did before: a strip where a stray second click closes a buffer is a
    /// strip that loses work.
    pub tab_double_click_closes: bool,
    /// Whether closing the last tab closes the editor rather than leaving a
    /// blank page behind.
    ///
    /// Off by default, again the manual's: with the box unchecked Notepad++
    /// "instead has one new file open", which is what both front-ends do.
    pub tab_exit_on_last: bool,
    /// How many characters a tab label may take, zero for no limit.
    ///
    /// The manual's Max. tab label length field, which arrived in v8.8.8.
    pub tab_label_length: usize,
    /// What to do with a file's previous contents when it is saved over.
    pub backup_mode: BackupMode,
    /// Where backups go, when the Custom Backup Directory row is set.
    ///
    /// Empty is the built-in answer: a simple copy beside its file, a verbose one
    /// in the editor's own directory. A path here has to be absolute to be used;
    /// `nn_core::backup::custom_dir` is what decides, and it keeps the text as
    /// typed so a `~` stays readable in this file.
    pub backup_dir: String,
    /// How many verbose backups to keep per file before the oldest is deleted.
    pub backup_keep: usize,
    /// Characters the reader added to the default word-character list.
    ///
    /// Empty is Notepad++'s `Use default Word character list as it is`: an
    /// alphanumeric character or an underscore, and nothing else. A character
    /// here joins them, which changes what a double click takes, where a `Ctrl`
    /// arrow stops, which occurrences Smart Highlighting lights up, what a
    /// whole-word search calls a word, and where completion starts. Read through
    /// [`Settings::words`], never directly, so the one rule stays in one place.
    pub word_chars: String,
    /// Which brackets and quotes close themselves as they are typed, as one
    /// line: the pairs themselves, spaced.
    ///
    /// Empty closes nothing at all, which is what Notepad++ calls an unticked
    /// box; the file's line is written from [`AutoPairs::describe`], so it reads
    /// `() [] {} "" ''`. Read through [`Settings::auto_pairs`], never directly,
    /// so the one reading of that line stays in one place.
    pub auto_pairs: String,
    /// The paper the print preview starts on, as a `Paper` key.
    pub print_paper: String,
    /// The margin preset the print setup uses: `narrow`, `normal` or `wide`.
    ///
    /// A key rather than four numbers, because the preview's control bar steps
    /// through three preset margins: the manual's field takes millimetres per
    /// edge, and a dialog with no text field has no way to take them.
    pub print_margins: String,
    /// Whether the print preview starts in landscape.
    pub print_landscape: bool,
    /// Whether the print preview starts with a line-number gutter.
    pub print_line_numbers: bool,
    /// The print header template, with tabs written as `\t`.
    pub print_header: String,
    /// The print footer template, with tabs written as `\t`.
    pub print_footer: String,
    /// The localization file to load, as a name inside the `localization`
    /// directory. `None` is English.
    ///
    /// A file name rather than a path: the directory is ours, and a stored
    /// absolute path would break the moment the config moves.
    pub language: Option<String>,
    /// The plugins the user switched on, by the name each module gives itself.
    ///
    /// Empty by default, and that is the point: a file in the plugins folder is
    /// *installed*, not *running*. Dropping a `.wasm` in adds a row to the
    /// manager and nothing else, and the editor does not execute code the user
    /// has not asked for. A name here that matches no file is ignored, and is
    /// dropped the next time the manager writes the list back.
    pub enabled_plugins: Vec<String>,
    /// Which file dialog Open and Save As use.
    pub file_dialog: FileDialog,
    /// Whether Save As writes the extension of the document's type.
    ///
    /// Off by default, which is the manual's unchecked box: a name typed without
    /// a suffix is written without one, and a user who wants `.cpp` appended says
    /// so once. On, a Save As of `main` in a C++ document writes `main.cpp` --
    /// the first extension the language claims -- and a name that already
    /// carries one is still written as typed.
    pub append_extension: bool,
    /// Where Open and Save As start.
    ///
    /// Following the document by default, which is what this build did before
    /// the choice existed and the answer that is right most often: the file being
    /// worked on is usually the file next to it.
    pub default_directory: DefaultDirectory,
    /// How many recent files the File menu lists, at most.
    ///
    /// Ten by default, which is what this build showed before the row existed
    /// and what the manual's field starts at. The list itself is kept up to
    /// [`MAX_RECENT_ROWS`] entries, so raising this shows files that were
    /// already remembered rather than starting the history again.
    pub recent_count: usize,
    /// Whether Save All asks before it writes every open file.
    ///
    /// Off by default, which is what this build did before the row existed:
    /// Save All without a question is the answer most people give it. On, the
    /// command asks, and the answer `Always Yes` turns this off again -- the
    /// manual's own checkbox behaviour, so the box that starts a prompt is the
    /// box the prompt can clear.
    pub save_all_confirm: bool,
    /// Whether the workspace panels follow symbolic links.
    ///
    /// Off by default, which is both what this build did before the row existed
    /// and what the manual asks for: a link can lead to a directory that leads
    /// back to itself, and the cap on entries is the only thing between a reader
    /// and a scan that never ends. Ticked, a link to a directory is walked like
    /// the directory it names, once -- a directory the scan already visited is
    /// listed and not entered again.
    pub follow_symlinks: bool,
    /// Whether a launch opens a blank page beside whatever it restored.
    ///
    /// Off by default, which is what this build did before the row existed: the
    /// session's tabs come back and nothing else. On, one untitled buffer joins
    /// them -- Notepad++'s `Always open a new document in addition at startup` --
    /// and it is the one in front unless the command line named a file, because
    /// a launch that names a file asked to see that file.
    pub new_document_at_startup: bool,
    /// The extension whose files are loaded as sessions rather than shown.
    ///
    /// Empty by default, which is Notepad++'s default too and the only
    /// behaviour this build had before the row existed: every file is a
    /// document. Set, a file named with this extension is read as a session and
    /// the tabs it lists are opened, which is the manual's `Session file ext.`
    /// and the reason a saved session can be handed to the editor like any other
    /// file. Compared through [`crate::filekind::is_session_file`], never by
    /// hand, so the dot and the case stay in one place.
    pub session_ext: String,
    /// The extension whose files are loaded as workspaces rather than shown.
    ///
    /// The same shape and the same default as [`Settings::session_ext`], and
    /// the same reason: empty is off, so a build nobody has configured opens
    /// every file as a document. Set, a file named with this extension fills
    /// the three project slots and opens the first panel instead of showing its
    /// bytes -- the manual's `Workspace file ext.`. Compared through
    /// [`crate::filekind::is_workspace_file`], never by hand.
    pub workspace_ext: String,
    /// How many editors a launch may share.
    ///
    /// [`MultiInstance::Mono`] by default, which is Notepad++'s own default and
    /// what this build did before the row existed: the second launch hands its
    /// files to the window that is up and exits. The two other values are the
    /// manual's, and the decision they make is
    /// [`crate::instance::decide`]'s rather than either shell's, because the
    /// question -- hand these files over, or open a window of my own -- is the
    /// same one in both.
    pub multi_instance: MultiInstance,
    /// Whether the recent files stand in a submenu of their own.
    ///
    /// Off by default, which is what this build did before: the rows sit
    /// directly in the File menu, under a separator. On, they and the three
    /// rows about the list move into a `Recent Files` submenu, which is the
    /// manual's In Submenu checkbox.
    pub recent_submenu: bool,
    /// How often to snapshot unsaved buffers, in seconds. Zero is off.
    ///
    /// On by default, unlike `backup_mode`. The two differ in who they disturb:
    /// a backup writes into the user's own directory, which is why it is opt-in,
    /// while a snapshot writes only into ours and is the difference between a
    /// crash costing an hour of work and costing nothing.
    pub autosave_seconds: u32,
    /// Whether a session entry whose file is not there becomes a placeholder.
    ///
    /// Off by default, which is what this build did before the switch existed: a
    /// path the session names and the disk does not have is dropped. On, the tab
    /// comes back empty and read-only, so a network drive that is not mounted
    /// this morning does not lose the row from the session, and a save cannot
    /// write an empty file over the one that is merely unreachable. Reloading it
    /// once the file is back is `Reload from Disk`.
    pub remember_inaccessible: bool,
    /// The `strftime` pattern "Date Time (customized)" inserts.
    ///
    /// Remembered because the whole point of the customized variant is that the
    /// user has a shape they keep wanting, and the preferences row that edits it
    /// is the manual's `Customize insert Date Time` field. Empty is the pattern
    /// below it, so a file written before the row existed still inserts a date.
    pub datetime_format: String,
    /// Whether the two fixed stamps put the date before the time.
    ///
    /// Off by default, which is what this build always did: the short stamp is
    /// the clock and the long one is the clock and then the date. On, both are
    /// the manual's `Reverse default date time order` -- date first, then the
    /// time -- and [`crate::stamp`] is the one place that decides which.
    pub datetime_reverse: bool,
    /// The URL template "Search on Internet" opens, with `$(CURRENT_WORD)` in it.
    ///
    /// A template rather than a fixed engine because Notepad++ lets the user pick
    /// one, and the choice is a preference, not a per-search decision.
    pub search_engine: String,
    /// Whether a zoom change applies to both panes.
    ///
    /// Off by default, which is Notepad++'s default: two panes usually hold two
    /// different files, and making one bigger should not shrink the other.
    pub zoom_sync: bool,
    /// Whether the two panes scroll together vertically.
    pub sync_scroll_v: bool,
    /// Whether the two panes scroll horizontally together.
    pub sync_scroll_h: bool,
    /// The `stylers.xml` the theme was imported from, if one was.
    ///
    /// A path rather than the colours themselves: the file is the user's, and
    /// re-reading it on start means an edit to it takes effect without a second
    /// import. A path that no longer exists falls back to the built-in pair
    /// rather than failing to start.
    pub theme_path: Option<String>,
    /// Whether the REST listener starts with the window.
    ///
    /// Off by default, and the default is the feature: a listener that starts on
    /// its own is a service the user did not ask for and cannot see. `--rest`
    /// turns it on for one launch; this key turns it on for every launch, which
    /// is what a harness or a script on the same machine wants.
    pub rest_enabled: bool,
    /// The port the REST listener takes when `--rest` names none.
    pub rest_port: u16,
}

/// A feature the Performance page has a box for, in a document over the
/// ceiling.
///
/// The manual's `Allow ...` rows are about the same decision -- what a large
/// file is still worth doing by default -- so they are one question here with
/// three answers, and [`Settings::allows_in_large`] is the one place the three
/// flags are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LargeFeature {
    /// Completing the word being typed.
    Complete,
    /// Lighting every occurrence of the word under the caret.
    Smart,
    /// Pointing at the brace that matches the one at the caret.
    Brace,
}

impl Settings {
    /// The ceiling, in characters, above which a document is in large-file mode.
    ///
    /// `usize::MAX` when the reader has turned the restriction off, which is the
    /// switch said as one number: no document is ever above it. The two are one
    /// answer rather than two flags the front-ends would have to combine
    /// themselves, and the one place they are combined is here.
    pub fn large_file_limit(&self) -> usize {
        if self.large_file {
            self.large_mb as usize * 1024 * 1024
        } else {
            usize::MAX
        }
    }

    /// Whether the only differences are the two rows the compositor answers.
    ///
    /// The dialog applies every press through the whole settings path -- fonts,
    /// palette, layout, and a write to disk -- and that is the right cost for a
    /// font or a theme. It is the wrong cost for two fields that end up as one
    /// 32-bit property on the window: holding the key through ten steps would
    /// pay ten re-shapes of a document, which on a large file is a visible
    /// stutter per press. So the two window rows are named here, and the
    /// front-end that reads this answers them with the property alone.
    pub fn differs_only_in_window_effects(&self, other: &Settings) -> bool {
        if self == other {
            return false;
        }
        let mut probe = self.clone();
        probe.visual_effects = other.visual_effects;
        probe.window_opacity = other.window_opacity;
        probe == *other
    }

    /// Whether `feature` may run in a document over the ceiling.
    ///
    /// One question with three answers rather than three flags each front-end
    /// combines for itself: the two shells ask this and nothing else, so a box
    /// ticked in the dialog means the same thing in both.
    pub fn allows_in_large(&self, feature: LargeFeature) -> bool {
        match feature {
            LargeFeature::Complete => self.large_allow_complete,
            LargeFeature::Smart => self.large_allow_smart,
            LargeFeature::Brace => self.large_allow_brace,
        }
    }

    /// When the completion list opens on its own, as the Auto-Completion page
    /// answers it.
    pub fn auto_complete(&self) -> AutoOptions {
        AutoOptions {
            enabled: self.auto_complete,
            chars: self.auto_complete_chars,
            middle: self.auto_complete_middle,
            ignore_numbers: self.auto_complete_ignore_numbers,
            single: self.auto_complete_single,
        }
    }

    /// How long the caret is drawn before it is hidden again, or `None` for a
    /// caret that never blinks.
    ///
    /// Half the period, because a period is one turn over of the whole: the
    /// manual's slider says how fast the caret goes, and the two halves are the
    /// drawn one and the missing one. `Settings` rather than `CaretStyle`
    /// because the answer is the pair -- a hidden caret has nothing to blink,
    /// and a period of zero is the steady caret the slider cannot say.
    pub fn caret_blink(&self) -> Option<std::time::Duration> {
        if self.caret == CaretStyle::None || self.caret_blink_ms == 0 {
            return None;
        }
        Some(std::time::Duration::from_millis(
            u64::from(self.caret_blink_ms / 2),
        ))
    }

    /// The characters a word may be made of, as the Delimiter page holds them.
    ///
    /// Built rather than stored: the list is two tables and this is a file
    /// line, so the file keeps what the reader typed and this answers the
    /// question the four callers ask. Cheap enough to build per settings change
    /// and not per character.
    pub fn words(&self) -> WordChars {
        WordChars::new(&self.word_chars)
    }

    /// The pairs a document closes as it is typed.
    ///
    /// The line is parsed here, once per settings change, and a line that does
    /// not parse -- a settings file edited by hand, or written by a build that
    /// allowed something this one does not -- gives the built-in five rather
    /// than leaving the editor with no pairs at all.
    pub fn auto_pairs(&self) -> AutoPairs {
        AutoPairs::parse(&self.auto_pairs).unwrap_or_default()
    }

    /// The columns the vertical edges stand at, left to right.
    ///
    /// The manual's box takes zero or more numbers: one number is one edge after
    /// that character column, several are an edge at each, and a word that is not
    /// a number is dropped rather than guessed at -- the field is kept as it was
    /// typed, and the reader sees their own word in it whether or not it counts.
    /// Zero is not a column either, so it goes with them: an edge in front of the
    /// first character would be a border.
    pub fn edges(&self) -> Vec<usize> {
        parse_edges(&self.edge_columns)
    }

    /// The pattern the customized stamp inserts, with the default standing in
    /// for an empty field.
    ///
    /// A borrow rather than a copy: the caller hands it straight to
    /// `nn_core::datetime::format_local`, which reads it.
    pub fn datetime_pattern(&self) -> &str {
        if self.datetime_format.is_empty() {
            DEFAULT_DATETIME_FORMAT
        } else {
            &self.datetime_format
        }
    }

    /// The indentation `language` asks for, and the default when it asks for
    /// nothing.
    ///
    /// The name is the one the language menus show, which is also the word a
    /// `langs.xml` entry carries; `None` -- an untitled buffer, or a document
    /// whose language is not a named one -- gets the default.
    pub fn indentation(&self, language: Option<&str>) -> (u16, IndentUsing) {
        let over = self.indent_override(language);
        (
            over.tab_width.unwrap_or(self.tab_width),
            over.indent_using.unwrap_or(self.indent_using),
        )
    }

    /// What `language` overrides, or an empty override when it overrides nothing.
    pub fn indent_override(&self, language: Option<&str>) -> IndentOverride {
        let Some(name) = language else {
            return IndentOverride::default();
        };
        self.indent_overrides
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, over)| *over)
            .unwrap_or_default()
    }

    /// Records what `language` overrides, dropping the entry when it asks for
    /// nothing: a row stepped back to `Same as default` should leave no trace in
    /// the file.
    pub fn set_indent_override(&mut self, language: &str, over: IndentOverride) {
        self.indent_overrides.retain(|(held, _)| held != language);
        if over.is_default() {
            return;
        }
        // Kept in order rather than pushed and sorted on the way out, so the list
        // in memory is the list in the file and a round trip compares equal.
        let at = self
            .indent_overrides
            .iter()
            .position(|(held, _)| held.as_str() > language)
            .unwrap_or(self.indent_overrides.len());
        self.indent_overrides
            .insert(at, (language.to_string(), over));
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            style_set: crate::styles::DEFAULT_STEM.to_string(),
            doc_list_columns: vec![Column::Name],
            doc_list_sort: Sort::default(),
            tone: Tone::Black,
            font_size: DEFAULT_FONT_SIZE,
            font_family: None,
            ligatures: false,
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            ui_scale: 0.0,
            tab_width: 4,
            indent_using: IndentUsing::Space,
            backspace_unindents: false,
            auto_indent: AutoIndent::Advanced,
            indent_overrides: Vec::new(),
            wrap: false,
            current_line: CurrentLine::Highlight,
            caret: CaretStyle::Bar2,
            caret_blink_ms: DEFAULT_BLINK_MS,
            frame_width: MIN_FRAME_WIDTH,
            scroll_beyond: false,
            virtual_space: VirtualSpace::Disabled,
            edge_columns: String::new(),
            edge_background: false,
            change_history: true,
            dock: Dock::default(),
            file_status: FileStatus::All,
            update_silently: true,
            search_hidden: false,
            search_depth: 24,
            large_file: true,
            large_mb: 16,
            large_allow_complete: false,
            large_allow_smart: false,
            large_allow_brace: true,
            auto_complete: false,
            auto_complete_chars: 3,
            auto_complete_middle: false,
            auto_complete_ignore_numbers: true,
            auto_complete_single: false,
            auto_complete_status: AutoStatus::Word,
            api_file: true,
            vocabulary: true,
            ime: true,
            auto_close_tags: true,
            scroll_after_reload: false,
            minimap: true,
            animations: false,
            smooth_scrolling: true,
            motion: crate::glide::Motion::Gentle,
            inertia: false,
            smooth_menus: true,
            theme_fade: true,
            cross_fade: true,
            panel_slide: true,
            pane_fade: true,
            transition: crate::glide::Transition::Slide,
            chrome_opacity: 100,
            page_turn: true,
            tilted_panels: true,
            glass: true,
            motion_blur: true,
            visual_effects: false,
            window_opacity: 100,
            panel_shadows: true,
            backdrop: true,
            grain: true,
            caret_glow: true,
            crt: false,
            sfx: false,
            sfx_ripple: true,
            sfx_sparks: true,
            sfx_wick: true,
            toolbar: true,
            toolbar_hidden: Vec::new(),
            hide_menu_bar: false,
            menu_buttons: true,
            hide_status_bar: false,
            function_list: false,
            volatile_find: true,
            new_eol: EolMode::Lf,
            new_encoding: Encoding::Utf8,
            new_language: None,
            find_case: false,
            find_word: false,
            find_mode: SearchMode::Normal,
            find_wrap: true,
            find_floating: false,
            smart_highlight: true,
            smart_case: true,
            smart_word: true,
            smart_follow_find: false,
            playground: true,
            playground_after: 0,
            keymap: Keymap::default(),
            styles: Vec::new(),
            runs: RunList::default(),
            macros: SavedMacros::default(),
            tab_layout: TabLayout::Horizontal,
            tab_double_click_closes: false,
            tab_exit_on_last: false,
            tab_label_length: 0,
            backup_mode: BackupMode::None,
            backup_dir: String::new(),
            backup_keep: 10,
            word_chars: String::new(),
            auto_pairs: AutoPairs::default().describe(),
            autosave_seconds: 7,
            remember_inaccessible: false,
            datetime_format: DEFAULT_DATETIME_FORMAT.to_string(),
            datetime_reverse: false,
            search_engine: DEFAULT_SEARCH_ENGINE.to_string(),
            zoom_sync: false,
            sync_scroll_v: false,
            sync_scroll_h: false,
            theme_path: None,
            rest_enabled: false,
            rest_port: DEFAULT_PORT,
            file_dialog: FileDialog::Portal,
            append_extension: false,
            default_directory: DefaultDirectory::FollowDocument,
            recent_count: 10,
            save_all_confirm: false,
            follow_symlinks: false,
            new_document_at_startup: false,
            session_ext: String::new(),
            workspace_ext: String::new(),
            multi_instance: MultiInstance::Mono,
            recent_submenu: false,
            print_paper: "a4".to_string(),
            print_margins: "normal".to_string(),
            print_landscape: false,
            print_line_numbers: false,
            print_header: String::new(),
            print_footer: "$(PAGE)".to_string(),
            language: None,
            enabled_plugins: Vec::new(),
        }
    }
}

impl Settings {
    /// What the chrome's colours are multiplied by, given the two rows.
    ///
    /// One is the whole answer for a reader who left the row alone, and it is
    /// also the answer for a reader who turned the effects master off.
    pub fn chrome_alpha(&self) -> f32 {
        if !self.visual_effects {
            return 1.0;
        }
        f32::from(self.chrome_opacity.clamp(85, 100)) / 100.0
    }

    /// The file the settings are stored in.
    pub fn path() -> Option<std::path::PathBuf> {
        paths::config_file("settings.txt")
    }

    /// Reads the settings, or the defaults when there are none.
    pub fn load() -> Settings {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Writes the settings.
    pub fn save(&self) {
        if let Some(path) = Self::path() {
            paths::write(&path, &self.render());
        }
    }

    /// Parses the on-disk format.
    pub fn parse(text: &str) -> Settings {
        let mut settings = Settings::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((keyword, value)) = line.split_once(' ') else {
                continue;
            };
            let value = value.trim();
            match keyword {
                "theme" => {
                    settings.theme = ThemeChoice::from_key(value).unwrap_or_default()
                }
                "tone" => settings.tone = Tone::from_key(value).unwrap_or_default(),
                "style_set" => {
                    // A blank line is a typo rather than a wish for a nameless
                    // file: the default is what a file with no `.xml` reads as.
                    settings.style_set = crate::styles::stem_or_default(value).to_string();
                }
                "doc_list_columns" => {
                    // Read as a list of keywords, in the order written; a word
                    // that is not one of ours is skipped rather than dropping
                    // the whole line, and an empty list is no list at all --
                    // `Name` is the column a list cannot do without.
                    let columns: Vec<Column> = value
                        .split_whitespace()
                        .filter_map(Column::from_key)
                        .collect();
                    if !columns.is_empty() {
                        settings.doc_list_columns = columns;
                    }
                }
                "doc_list_sort" => {
                    if let Some(sort) = Sort::from_key(value) {
                        settings.doc_list_sort = sort;
                    }
                }
                "font_size" => {
                    // `is_finite` before the clamp: `"NaN".parse::<f32>()` is
                    // `Ok`, `f32::clamp` propagates it, and every layout computed
                    // from the size goes NaN until the row is hand-edited --
                    // while `apply` writes the NaN back out on the way.
                    if let Some(size) = value.parse::<f32>().ok().filter(|size| size.is_finite()) {
                        settings.font_size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
                    }
                }
                "font_family" => {
                    settings.font_family = if value == "-" {
                        None
                    } else {
                        Some(value.to_string())
                    }
                }
                "ligatures" => settings.ligatures = value == "on",
                "ui_font_size" => {
                    if let Some(size) = value.parse::<f32>().ok().filter(|size| size.is_finite()) {
                        settings.ui_font_size = size.clamp(MIN_UI_FONT_SIZE, MAX_UI_FONT_SIZE);
                    }
                }
                "ui_scale" => {
                    if let Ok(scale) = value.parse::<f32>() {
                        // Zero is the word "follow the display" spelled as a
                        // number; anything under it is a typo rather than a wish
                        // to shrink the chrome to nothing.
                        settings.ui_scale = if scale > 0.0 {
                            scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE)
                        } else {
                            0.0
                        };
                    }
                }
                "tab_width" => {
                    if let Ok(width) = value.parse::<u16>() {
                        settings.tab_width = width.clamp(MIN_TAB_WIDTH, MAX_TAB_WIDTH);
                    }
                }
                "indent_using" => {
                    settings.indent_using = IndentUsing::from_key(value).unwrap_or_default()
                }
                "backspace_unindents" => settings.backspace_unindents = value == "on",
                "auto_indent" => {
                    settings.auto_indent = AutoIndent::from_key(value).unwrap_or_default()
                }
                "indent" => {
                    // `indent <language> <width|-> <space|tab|->`, split from the
                    // right: a language name may hold spaces -- `MS-DOS Style`,
                    // `Fortran (free form)`, and every user-defined one is free
                    // text -- while the width and the choice never do. Reading
                    // the second token as the width dropped the override for
                    // every such language, and the next save removed the line.
                    let mut parts = value.rsplitn(3, ' ');
                    if let (Some(using), Some(width), Some(language)) =
                        (parts.next(), parts.next(), parts.next())
                    {
                        let tab_width = width.parse::<u16>().ok().filter(|width| {
                            (MIN_TAB_WIDTH..=MAX_TAB_WIDTH).contains(width)
                        });
                        let indent_using = IndentUsing::from_key(using);
                        settings.set_indent_override(
                            language,
                            IndentOverride {
                                tab_width,
                                indent_using,
                            },
                        );
                    }
                }
                "wrap" => settings.wrap = value == "on",
                "current_line" => {
                    settings.current_line = CurrentLine::from_key(value).unwrap_or_default()
                }
                "caret" => {
                    settings.caret = CaretStyle::from_key(value).unwrap_or_default()
                }
                "caret_blink" => {
                    if let Ok(period) = value.parse::<u32>() {
                        settings.caret_blink_ms =
                            period.clamp(MIN_BLINK_MS, MAX_BLINK_MS);
                    }
                }
                "frame_width" => {
                    if let Ok(width) = value.parse::<u16>() {
                        settings.frame_width =
                            width.clamp(MIN_FRAME_WIDTH, MAX_FRAME_WIDTH);
                    }
                }
                "scroll_beyond" => settings.scroll_beyond = value == "on",
                "virtual_space" => {
                    settings.virtual_space = VirtualSpace::from_key(value).unwrap_or_default()
                }
                "edge_columns" => settings.edge_columns = value.to_string(),
                "edge_background" => settings.edge_background = value == "on",
                "change_history" => settings.change_history = value == "on",
                "dock" => settings.dock.read_dock_line(value),
                "float" => settings.dock.read_float_line(value),
                "file_status" => {
                    settings.file_status = FileStatus::from_key(value).unwrap_or_default()
                }
                "update_silently" => settings.update_silently = value == "on",
                "search_hidden" => settings.search_hidden = value == "on",
                "auto_close_tags" => settings.auto_close_tags = value == "on",
                "large_file" => settings.large_file = value == "on",
                "large_allow_complete" => {
                    settings.large_allow_complete = value == "on";
                }
                "large_allow_smart" => settings.large_allow_smart = value == "on",
                "large_allow_brace" => settings.large_allow_brace = value == "on",
                "auto_complete" => settings.auto_complete = value == "on",
                "auto_complete_middle" => settings.auto_complete_middle = value == "on",
                "auto_complete_single" => settings.auto_complete_single = value == "on",
                "auto_complete_status" => {
                    settings.auto_complete_status =
                        AutoStatus::from_key(value).unwrap_or_default()
                }
                "api_file" => settings.api_file = value == "on",
                "vocabulary" => settings.vocabulary = value == "on",
                "ime" => settings.ime = value == "on",
                "auto_complete_ignore_numbers" => {
                    settings.auto_complete_ignore_numbers = value == "on";
                }
                "auto_complete_chars" => {
                    if let Ok(count) = value.parse::<usize>() {
                        settings.auto_complete_chars =
                            count.clamp(MIN_AUTO_COMPLETE, MAX_AUTO_COMPLETE);
                    }
                }
                "large_mb" => {
                    if let Ok(megabytes) = value.parse::<u32>() {
                        settings.large_mb = megabytes.clamp(MIN_LARGE_MB, MAX_LARGE_MB);
                    }
                }
                "search_depth" => {
                    if let Ok(depth) = value.parse::<u8>() {
                        settings.search_depth = depth.clamp(MIN_SEARCH_DEPTH, MAX_SEARCH_DEPTH);
                    }
                }
                "scroll_after_reload" => settings.scroll_after_reload = value == "on",
                "toolbar_hidden" => settings.toolbar_hidden.push(value.to_string()),
                "minimap" => settings.minimap = value == "on",
                "animations" => settings.animations = value == "on",
                "smooth_scrolling" => settings.smooth_scrolling = value == "on",
                "motion" => settings.motion = crate::glide::Motion::parse(value),
                "inertia" => settings.inertia = value == "on",
                "smooth_menus" => settings.smooth_menus = value == "on",
                "theme_fade" => settings.theme_fade = value == "on",
                "cross_fade" => settings.cross_fade = value == "on",
                "panel_slide" => settings.panel_slide = value == "on",
                "pane_fade" => settings.pane_fade = value == "on",
                "transition" => settings.transition = crate::glide::Transition::parse(value),
                "page_turn" => settings.page_turn = value == "on",
                "tilted_panels" => settings.tilted_panels = value == "on",
                "glass" => settings.glass = value == "on",
                "motion_blur" => settings.motion_blur = value == "on",
                "chrome_opacity" => {
                    settings.chrome_opacity = value.parse::<u8>().unwrap_or(100).min(100)
                }
                "visual_effects" => settings.visual_effects = value == "on",
                "panel_shadows" => settings.panel_shadows = value == "on",
                "backdrop" => settings.backdrop = value == "on",
                "grain" => settings.grain = value == "on",
                "caret_glow" => settings.caret_glow = value == "on",
                "crt" => settings.crt = value == "on",
                "sfx" => settings.sfx = value == "on",
                "sfx_ripple" => settings.sfx_ripple = value == "on",
                "sfx_sparks" => settings.sfx_sparks = value == "on",
                "sfx_wick" => settings.sfx_wick = value == "on",
                "window_opacity" => {
                    settings.window_opacity = value.parse::<u8>().unwrap_or(100).min(100)
                }
                "toolbar" => settings.toolbar = value == "on",
                "hide_menu_bar" => settings.hide_menu_bar = value == "on",
                "menu_buttons" => settings.menu_buttons = value == "on",
                "hide_status_bar" => settings.hide_status_bar = value == "on",
                "function_list" => settings.function_list = value == "on",
                "volatile_find" => settings.volatile_find = value == "on",
                "new_eol" => settings.new_eol = EolMode::from_key(value).unwrap_or_default(),
                "new_encoding" => {
                    settings.new_encoding = Encoding::from_key(value).unwrap_or_default()
                }
                "new_language" => {
                    settings.new_language = if value == "-" {
                        None
                    } else {
                        Some(value.to_string())
                    }
                }
                "find_case" => settings.find_case = value == "on",
                "find_word" => settings.find_word = value == "on",
                "find_mode" => {
                    settings.find_mode = SearchMode::from_key(value).unwrap_or_default()
                }
                "find_wrap" => settings.find_wrap = value == "on",
                "find_floating" => settings.find_floating = value == "on",
                "smart_highlight" => settings.smart_highlight = value == "on",
                "smart_case" => settings.smart_case = value == "on",
                "smart_word" => settings.smart_word = value == "on",
                "smart_follow_find" => settings.smart_follow_find = value == "on",
                "playground" => settings.playground = value == "on",
                "playground_after" => {
                    if let Ok(minutes) = value.parse::<u32>() {
                        settings.playground_after = minutes.min(MAX_PLAYGROUND_MINUTES);
                    }
                }
                "style" => {
                    // `style <slot> #RRGGBB`.
                    if let Some((slot, color)) = value.split_once(' ') {
                        if let (Some(slot), Some(color)) =
                            (Slot::from_key(slot.trim()), parse_hex(color.trim()))
                        {
                            crate::theme::record(&mut settings.styles, slot, color);
                        }
                    }
                }
                "run" => settings.runs.parse_line(value),
                "macro" => settings.macros.parse_line(value),
                "tab_layout" => {
                    settings.tab_layout = TabLayout::from_key(value).unwrap_or_default()
                }
                "backup" => {
                    settings.backup_mode = BackupMode::from_key(value).unwrap_or(BackupMode::None);
                }
                "backup_dir" => settings.backup_dir = value.to_string(),
                "word_chars" => settings.word_chars = value.to_string(),
                // Kept as written even when it does not parse, so a hand-edited
                // file is not silently rewritten: `auto_pairs` falls back.
                "auto_pairs" => settings.auto_pairs = value.to_string(),
                "backup_keep" => {
                    if let Ok(keep) = value.parse::<usize>() {
                        settings.backup_keep = keep.clamp(MIN_BACKUP_KEEP, MAX_BACKUP_KEEP);
                    }
                }
                "print_paper" => settings.print_paper = value.to_string(),
                "print_margins" => settings.print_margins = value.to_string(),
                "print_landscape" => settings.print_landscape = value == "on",
                "print_line_numbers" => settings.print_line_numbers = value == "on",
                "print_header" => settings.print_header = unescape_tabs(value),
                "print_footer" => settings.print_footer = unescape_tabs(value),
                "language" => {
                    // `language none` is how the file spells "back to English".
                    settings.language = if value.is_empty() || value == "none" {
                        None
                    } else {
                        Some(value.to_string())
                    };
                }
                "plugin" => {
                    // One line per plugin, because a name is a phrase with
                    // spaces in it and a single line of them would need a
                    // separator no plugin name is allowed to contain. The rule
                    // for what a line means lives in the plugin host: the MCP
                    // server reads the same lines without this parser.
                    if let Some(name) = nn_core::plugin::enabled_line(line) {
                        if !settings.enabled_plugins.iter().any(|n| n == name) {
                            settings.enabled_plugins.push(name.to_string());
                        }
                    }
                }
                "file_dialog" => {
                    settings.file_dialog = FileDialog::from_key(value).unwrap_or_default()
                }
                "append_extension" => settings.append_extension = value == "on",
                "default_directory" => {
                    settings.default_directory =
                        DefaultDirectory::from_key(value).unwrap_or_default()
                }
                "rest" => settings.rest_enabled = value == "on",
                "rest_port" => {
                    // Zero is not a port a client can reach, so it is refused
                    // rather than stored: a listener on port 0 picks one the
                    // user would then have to look up in the log.
                    if let Ok(port) = value.parse::<u16>() {
                        if port > 0 {
                            settings.rest_port = port;
                        }
                    }
                }
                "multi_instance" => {
                    settings.multi_instance = MultiInstance::from_key(value).unwrap_or_default()
                }
                "datetime_format" => settings.datetime_format = value.to_string(),
                "datetime_reverse" => settings.datetime_reverse = value == "on",
                "search_engine" => settings.search_engine = value.to_string(),
                "zoom_sync" => settings.zoom_sync = value == "on",
                "sync_scroll_v" => settings.sync_scroll_v = value == "on",
                "sync_scroll_h" => settings.sync_scroll_h = value == "on",
                "theme_path" => {
                    settings.theme_path = if value == "none" {
                        None
                    } else {
                        Some(value.to_string())
                    };
                }
                "autosave" => {
                    if let Ok(seconds) = value.parse::<u32>() {
                        settings.autosave_seconds = seconds.clamp(MIN_AUTOSAVE, MAX_AUTOSAVE);
                    }
                }
                "remember_inaccessible" => settings.remember_inaccessible = value == "on",
                "recent_count" => {
                    if let Ok(count) = value.parse::<usize>() {
                        settings.recent_count = count.clamp(1, MAX_RECENT_ROWS);
                    }
                }
                "recent_submenu" => settings.recent_submenu = value == "on",
                "save_all_confirm" => settings.save_all_confirm = value == "on",
                "follow_symlinks" => settings.follow_symlinks = value == "on",
                "session_ext" => settings.session_ext = value.trim().to_string(),
                "workspace_ext" => settings.workspace_ext = value.trim().to_string(),
                "new_document_at_startup" => {
                    settings.new_document_at_startup = value == "on"
                }
                "tab_double_click_closes" => {
                    settings.tab_double_click_closes = value == "on"
                }
                "tab_exit_on_last" => settings.tab_exit_on_last = value == "on",
                "tab_label_length" => {
                    if let Ok(count) = value.parse::<usize>() {
                        settings.tab_label_length = count.min(MAX_TAB_LABEL);
                    }
                }
                "key" => {
                    // `key <action> <chord>`: the value holds both halves.
                    if let Some((action, chord)) = value.split_once(' ') {
                        settings.keymap.parse_line(
                            action.trim(),
                            chord.trim(),
                            crate::menu::action_from_name,
                        );
                    }
                }
                // `plugin_key <module> <command> <chord>`: a plugin command has
                // no `Action` of its own, so its two names are the binding's
                // identity and the keymap reads the line itself. Not spelled
                // `plugin`, which already means "this plugin is enabled".
                "plugin_key" => {
                    settings.keymap.parse_plugin_line(value);
                }
                _ => {}
            }
        }
        settings
    }

    /// Renders the on-disk format.
    pub fn render(&self) -> String {
        let on_off = |value: bool| if value { "on" } else { "off" };
        let mut out = String::from("# Neko++ settings\n");
        out.push_str(&format!("theme {}\n", self.theme.key()));
        out.push_str(&format!(
            "style_set {}\n",
            crate::styles::stem_or_default(&self.style_set)
        ));
        out.push_str(&format!("tone {}\n", self.tone.key()));
        let columns: Vec<&str> = self
            .doc_list_columns
            .iter()
            .map(|column| column.key())
            .collect();
        out.push_str(&format!("doc_list_columns {}\n", columns.join(" ")));
        out.push_str(&format!("doc_list_sort {}\n", self.doc_list_sort.key()));
        out.push_str(&format!("font_size {}\n", self.font_size));
        out.push_str(&format!(
            "font_family {}\n",
            self.font_family.as_deref().unwrap_or("-")
        ));
        out.push_str(&format!("ui_font_size {}\n", self.ui_font_size));
        out.push_str(&format!("ligatures {}\n", on_off(self.ligatures)));
        out.push_str(&format!("ui_scale {}\n", self.ui_scale));
        out.push_str(&format!("tab_width {}\n", self.tab_width));
        out.push_str(&format!("indent_using {}\n", self.indent_using.key()));
        out.push_str(&format!(
            "backspace_unindents {}\n",
            if self.backspace_unindents { "on" } else { "off" }
        ));
        out.push_str(&format!("auto_indent {}\n", self.auto_indent.key()));
        // Sorted by language so the file is stable, and written only where a
        // language asks for something the default does not.
        let mut overrides = self.indent_overrides.clone();
        overrides.sort_by(|a, b| a.0.cmp(&b.0));
        for (language, over) in &overrides {
            if over.is_default() {
                continue;
            }
            let width = over
                .tab_width
                .map(|width| width.to_string())
                .unwrap_or_else(|| "-".to_string());
            let using = over
                .indent_using
                .map(|using| using.key())
                .unwrap_or("-");
            out.push_str(&format!("indent {language} {width} {using}\n"));
        }
        out.push_str(&format!("wrap {}\n", on_off(self.wrap)));
        out.push_str(&format!("current_line {}\n", self.current_line.key()));
        out.push_str(&format!("caret {}\n", self.caret.key()));
        out.push_str(&format!("caret_blink {}\n", self.caret_blink_ms));
        out.push_str(&format!("frame_width {}\n", self.frame_width));
        out.push_str(&format!("scroll_beyond {}\n", on_off(self.scroll_beyond)));
        out.push_str(&format!("virtual_space {}\n", self.virtual_space.key()));
        out.push_str(&format!("file_status {}\n", self.file_status.key()));
        out.push_str(&format!(
            "update_silently {}\n",
            on_off(self.update_silently)
        ));
        out.push_str(&format!("search_hidden {}\n", on_off(self.search_hidden)));
        out.push_str(&format!("search_depth {}\n", self.search_depth));
        out.push_str(&format!("large_file {}\n", on_off(self.large_file)));
        out.push_str(&format!("large_mb {}\n", self.large_mb));
        out.push_str(&format!(
            "large_allow_complete {}\n",
            on_off(self.large_allow_complete)
        ));
        out.push_str(&format!(
            "large_allow_smart {}\n",
            on_off(self.large_allow_smart)
        ));
        out.push_str(&format!(
            "large_allow_brace {}\n",
            on_off(self.large_allow_brace)
        ));
        out.push_str(&format!("auto_complete {}\n", on_off(self.auto_complete)));
        out.push_str(&format!(
            "auto_complete_chars {}\n",
            self.auto_complete_chars
        ));
        out.push_str(&format!(
            "auto_complete_middle {}\n",
            on_off(self.auto_complete_middle)
        ));
        out.push_str(&format!(
            "auto_complete_ignore_numbers {}\n",
            on_off(self.auto_complete_ignore_numbers)
        ));
        out.push_str(&format!(
            "auto_complete_single {}\n",
            on_off(self.auto_complete_single)
        ));
        out.push_str(&format!(
            "auto_complete_status {}\n",
            self.auto_complete_status.key()
        ));
        out.push_str(&format!("api_file {}\n", on_off(self.api_file)));
        out.push_str(&format!("vocabulary {}\n", on_off(self.vocabulary)));
        out.push_str(&format!("ime {}\n", on_off(self.ime)));
        out.push_str(&format!(
            "auto_close_tags {}\n",
            on_off(self.auto_close_tags)
        ));
        out.push_str(&format!(
            "scroll_after_reload {}\n",
            on_off(self.scroll_after_reload)
        ));
        out.push_str(&format!("minimap {}\n", on_off(self.minimap)));
        out.push_str(&format!("animations {}\n", on_off(self.animations)));
        out.push_str(&format!(
            "smooth_scrolling {}\n",
            on_off(self.smooth_scrolling)
        ));
        out.push_str(&format!("motion {}\n", self.motion.label()));
        out.push_str(&format!("inertia {}\n", on_off(self.inertia)));
        out.push_str(&format!("smooth_menus {}\n", on_off(self.smooth_menus)));
        out.push_str(&format!("theme_fade {}\n", on_off(self.theme_fade)));
        out.push_str(&format!("cross_fade {}\n", on_off(self.cross_fade)));
        out.push_str(&format!("panel_slide {}\n", on_off(self.panel_slide)));
        out.push_str(&format!("pane_fade {}\n", on_off(self.pane_fade)));
        out.push_str(&format!("transition {}\n", self.transition.label()));
        out.push_str(&format!("chrome_opacity {}\n", self.chrome_opacity));
        out.push_str(&format!("page_turn {}\n", on_off(self.page_turn)));
        out.push_str(&format!("tilted_panels {}\n", on_off(self.tilted_panels)));
        out.push_str(&format!("glass {}\n", on_off(self.glass)));
        out.push_str(&format!("motion_blur {}\n", on_off(self.motion_blur)));
        out.push_str(&format!(
            "visual_effects {}\n",
            on_off(self.visual_effects)
        ));
        out.push_str(&format!("window_opacity {}\n", self.window_opacity));
        out.push_str(&format!("panel_shadows {}\n", on_off(self.panel_shadows)));
        out.push_str(&format!("backdrop {}\n", on_off(self.backdrop)));
        out.push_str(&format!("grain {}\n", on_off(self.grain)));
        out.push_str(&format!("caret_glow {}\n", on_off(self.caret_glow)));
        out.push_str(&format!("crt {}\n", on_off(self.crt)));
        out.push_str(&format!("sfx {}\n", on_off(self.sfx)));
        out.push_str(&format!("sfx_ripple {}\n", on_off(self.sfx_ripple)));
        out.push_str(&format!("sfx_sparks {}\n", on_off(self.sfx_sparks)));
        out.push_str(&format!("sfx_wick {}\n", on_off(self.sfx_wick)));
        // One line per hidden button, sorted and deduplicated, so the file is
        // stable however the dialog was worked: a reader who hides the same
        // button twice by hand gets one line rather than two.
        let mut hidden = self.toolbar_hidden.clone();
        hidden.sort();
        hidden.dedup();
        for label in &hidden {
            if !label.is_empty() {
                out.push_str(&format!("toolbar_hidden {label}\n"));
            }
        }
        out.push_str(&format!("function_list {}\n", on_off(self.function_list)));
        out.push_str(&format!("volatile_find {}\n", on_off(self.volatile_find)));
        out.push_str(&format!("new_eol {}\n", self.new_eol.key()));
        out.push_str(&format!("new_encoding {}\n", self.new_encoding.key()));
        out.push_str(&format!(
            "new_language {}\n",
            self.new_language.as_deref().unwrap_or("-")
        ));
        out.push_str(&format!("find_case {}\n", on_off(self.find_case)));
        out.push_str(&format!("find_word {}\n", on_off(self.find_word)));
        out.push_str(&format!("find_mode {}\n", self.find_mode.key()));
        out.push_str(&format!("find_wrap {}\n", on_off(self.find_wrap)));
        out.push_str(&format!("find_floating {}\n", on_off(self.find_floating)));
        out.push_str(&format!(
            "smart_highlight {}\n",
            on_off(self.smart_highlight)
        ));
        out.push_str(&format!("smart_case {}\n", on_off(self.smart_case)));
        out.push_str(&format!("smart_word {}\n", on_off(self.smart_word)));
        out.push_str(&format!(
            "smart_follow_find {}\n",
            on_off(self.smart_follow_find)
        ));
        out.push_str(&format!("playground {}\n", on_off(self.playground)));
        out.push_str(&format!("playground_after {}\n", self.playground_after));
        out.push_str(&format!("toolbar {}\n", on_off(self.toolbar)));
        out.push_str(&format!(
            "hide_menu_bar {}\n",
            on_off(self.hide_menu_bar)
        ));
        out.push_str(&format!("menu_buttons {}\n", on_off(self.menu_buttons)));
        out.push_str(&format!(
            "hide_status_bar {}\n",
            on_off(self.hide_status_bar)
        ));
        // Sorted here rather than trusted from the caller: the file is a
        // canonical record, and a stable order makes it diffable.
        let mut styles = self.styles.clone();
        styles.sort_by_key(|(slot, _)| Slot::ALL.iter().position(|x| x == slot).unwrap_or(0));
        for (slot, color) in &styles {
            out.push_str(&format!(
                "style {} #{:02X}{:02X}{:02X}\n",
                slot.key(),
                color.0,
                color.1,
                color.2
            ));
        }
        out.push_str(&format!("tab_layout {}\n", self.tab_layout.key()));
        out.push_str(&format!(
            "tab_double_click_closes {}\n",
            on_off(self.tab_double_click_closes)
        ));
        out.push_str(&format!(
            "tab_exit_on_last {}\n",
            on_off(self.tab_exit_on_last)
        ));
        out.push_str(&format!("tab_label_length {}\n", self.tab_label_length));
        out.push_str(&format!("backup {}\n", self.backup_mode.key()));
        if !self.backup_dir.is_empty() {
            out.push_str(&format!("backup_dir {}\n", self.backup_dir));
        }
        out.push_str(&format!("backup_keep {}\n", self.backup_keep));
        if !self.word_chars.is_empty() {
            out.push_str(&format!("word_chars {}\n", self.word_chars));
        }
        if self.auto_pairs != AutoPairs::default().describe() {
            out.push_str(&format!("auto_pairs {}\n", self.auto_pairs));
        }
        out.push_str(&format!("autosave {}\n", self.autosave_seconds));
        if !self.edge_columns.is_empty() {
            out.push_str(&format!("edge_columns {}\n", self.edge_columns));
        }
        if self.edge_background {
            out.push_str("edge_background on\n");
        }
        if !self.change_history {
            out.push_str("change_history off\n");
        }
        out.push_str(&self.dock.render());
        out.push_str(&format!(
            "remember_inaccessible {}\n",
            on_off(self.remember_inaccessible)
        ));
        out.push_str(&format!("file_dialog {}\n", self.file_dialog.key()));
        out.push_str(&format!(
            "append_extension {}\n",
            on_off(self.append_extension)
        ));
        out.push_str(&format!(
            "default_directory {}\n",
            self.default_directory.key()
        ));
        out.push_str(&format!("recent_count {}\n", self.recent_count));
        out.push_str(&format!(
            "recent_submenu {}\n",
            on_off(self.recent_submenu)
        ));
        out.push_str(&format!(
            "save_all_confirm {}\n",
            on_off(self.save_all_confirm)
        ));
        out.push_str(&format!(
            "follow_symlinks {}\n",
            on_off(self.follow_symlinks)
        ));
        out.push_str(&format!(
            "new_document_at_startup {}\n",
            on_off(self.new_document_at_startup)
        ));
        out.push_str(&format!("session_ext {}\n", self.session_ext));
        out.push_str(&format!("workspace_ext {}\n", self.workspace_ext));
        out.push_str(&format!("print_paper {}\n", self.print_paper));
        out.push_str(&format!("print_margins {}\n", self.print_margins));
        out.push_str(&format!(
            "print_landscape {}\n",
            on_off(self.print_landscape)
        ));
        out.push_str(&format!(
            "print_line_numbers {}\n",
            on_off(self.print_line_numbers)
        ));
        out.push_str(&format!(
            "print_header {}\n",
            escape_tabs(&self.print_header)
        ));
        out.push_str(&format!(
            "print_footer {}\n",
            escape_tabs(&self.print_footer)
        ));
        out.push_str(&format!(
            "language {}\n",
            self.language.as_deref().unwrap_or("none")
        ));
        for name in &self.enabled_plugins {
            out.push_str(&format!("plugin {name}\n"));
        }
        out.push_str(&format!(
            "multi_instance {}\n",
            self.multi_instance.key()
        ));
        out.push_str(&format!("datetime_format {}\n", self.datetime_format));
        out.push_str(&format!(
            "datetime_reverse {}\n",
            on_off(self.datetime_reverse)
        ));
        out.push_str(&format!("search_engine {}\n", self.search_engine));
        out.push_str(&format!(
            "zoom_sync {}\n",
            if self.zoom_sync { "on" } else { "off" }
        ));
        out.push_str(&format!(
            "sync_scroll_v {}\n",
            if self.sync_scroll_v { "on" } else { "off" }
        ));
        out.push_str(&format!(
            "sync_scroll_h {}\n",
            if self.sync_scroll_h { "on" } else { "off" }
        ));
        out.push_str(&format!(
            "theme_path {}\n",
            self.theme_path.as_deref().unwrap_or("none")
        ));
        out.push_str(&format!("rest {}\n", on_off(self.rest_enabled)));
        out.push_str(&format!("rest_port {}\n", self.rest_port));
        out.push_str(&self.runs.render());
        out.push_str(&self.macros.render());
        out.push_str(&self.keymap.render());
        out
    }
}

/// The search engine "Search on Internet" starts with.
///
/// DuckDuckGo rather than Google: it answers a plain GET with no cookie wall and
/// no consent interstitial, so the browser lands on results instead of a dialog.
pub const DEFAULT_SEARCH_ENGINE: &str = "https://duckduckgo.com/?q=$(CURRENT_WORD)";

/// The pattern "Date Time (customized)" inserts when the row holds nothing.
///
/// The date, a space, the clock: what this build inserted before the pattern was
/// a preference at all. An empty field falls back here rather than inserting
/// nothing, because a command that puts no text in a document looks broken.
pub const DEFAULT_DATETIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// Writes a tab as the two characters `\t`.
///
/// The settings file is line-based, so a literal tab in a header template would
/// be invisible and a trailing one would be trimmed away on the next read. The
/// escape keeps the three zones of a header distinguishable.
fn escape_tabs(text: &str) -> String {
    text.replace('\t', "\\t")
}

/// Reads `\t` back as a tab.
fn unescape_tabs(text: &str) -> String {
    text.replace("\\t", "\t")
}

/// The columns a vertical-edge box names, in order and without repeats.
///
/// Shared by the two front-ends and by the preferences row, so a number typed
/// once means one column everywhere. Sorting is what makes the field's order the
/// reader's rather than the edge pass's: `120 80` and `80 120` draw the same two
/// lines, because lines have no order.
pub fn parse_edges(spec: &str) -> Vec<usize> {
    let mut columns: Vec<usize> = spec
        .split_whitespace()
        .filter_map(|word| word.parse::<usize>().ok())
        .filter(|column| *column > 0)
        .collect();
    columns.sort_unstable();
    columns.dedup();
    columns
}

/// Reads `#RRGGBB`, with or without the hash.
fn parse_hex(text: &str) -> Option<Rgb> {
    let text = text.strip_prefix('#').unwrap_or(text);
    if text.len() != 6 || !text.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(&text[at..at + 2], 16).ok();
    Some(Rgb(channel(0)?, channel(2)?, channel(4)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::document::LARGE_FILE_CHARS;
    use crate::catalogue::{is_light_of, palette_of, theme_of};

    /// A language whose name holds a space keeps its indent override.
    ///
    /// The line is `indent <language> <width|-> <space|tab|->` and the parser
    /// read the second token as the width, so `indent MS-DOS Style 4 -` was
    /// stored as a language called `MS-DOS` with a width of `Style`: the
    /// override was dropped, and the next save removed the line.
    /// A font size that is not a number is not laid out with.
    ///
    /// `"NaN".parse::<f32>()` is `Ok`, `f32::clamp` propagates it, and every
    /// width and height computed from the size goes NaN until the row is
    /// hand-edited -- while a save writes the NaN back. The same value arrives
    /// from a hand-edited `settings.txt` and from an imported `config.xml`.
    #[test]
    fn a_font_size_that_is_not_a_number_is_ignored() {
        let settings = Settings::parse("font_size NaN\nui_font_size NaN\n");
        assert_eq!(settings.font_size, Settings::default().font_size);
        assert_eq!(settings.ui_font_size, Settings::default().ui_font_size);
        // An infinity is refused the same way, and a plain number still lands.
        let settings = Settings::parse("font_size inf\n");
        assert_eq!(settings.font_size, Settings::default().font_size);
        let settings = Settings::parse("font_size 20\n");
        assert_eq!(settings.font_size, 20.0);
    }

    #[test]
    fn an_indent_override_survives_a_name_with_a_space() {
        use crate::settings::{IndentOverride, IndentUsing};
        let mut settings = Settings::default();
        settings.set_indent_override(
            "MS-DOS Style",
            IndentOverride {
                tab_width: Some(4),
                indent_using: Some(IndentUsing::Tab),
            },
        );
        let text = settings.render();
        assert!(
            text.contains("indent MS-DOS Style 4 tab\n"),
            "the line is not what was written: {text}"
        );
        let read = Settings::parse(&text);
        let kept = read.indent_override(Some("MS-DOS Style"));
        assert_eq!(kept, settings.indent_override(Some("MS-DOS Style")));
        assert_eq!(kept.tab_width, Some(4));
        assert_eq!(kept.indent_using, Some(IndentUsing::Tab));
        // A single-word name is unaffected, which is every built-in but a few.
        let mut settings = Settings::default();
        settings.set_indent_override(
            "Python",
            IndentOverride {
                tab_width: Some(2),
                indent_using: None,
            },
        );
        let read = Settings::parse(&settings.render());
        assert_eq!(read.indent_override(Some("Python")).tab_width, Some(2));
    }

    #[test]
    fn only_the_two_window_rows_are_answered_by_the_compositor_alone() {
        // The preferences dialog applies a press through the whole settings
        // path; this says when it may skip that and write one window property.
        let base = Settings::default();
        let mut opacity = base.clone();
        opacity.window_opacity = 85;
        assert!(base.differs_only_in_window_effects(&opacity));
        let mut effects = base.clone();
        effects.visual_effects = true;
        assert!(base.differs_only_in_window_effects(&effects));
        // A font is a re-shape and a theme is a palette, so both take the long
        // path even when a window row moved in the same press.
        let mut font = base.clone();
        font.font_size = 18.0;
        assert!(!base.differs_only_in_window_effects(&font));
        let mut both = opacity.clone();
        both.font_size = 18.0;
        assert!(!opacity.differs_only_in_window_effects(&both));
        // Nothing changed is not a change.
        assert!(!base.differs_only_in_window_effects(&base.clone()));
    }

    #[test]
    fn the_defaults_round_trip() {
        let settings = Settings::default();
        assert_eq!(Settings::parse(&settings.render()), settings);
    }

    #[test]
    fn the_motion_settings_survive_the_file() {
        // Default is off, and off has to mean off in the file too: a build that
        // turned motion on for someone who never asked would be the shape of
        // bug this row exists to avoid.
        let settings = Settings::default();
        assert!(!settings.animations);
        assert!(settings.smooth_scrolling);
        assert_eq!(settings.motion, crate::glide::Motion::Gentle);
        assert!(!settings.inertia, "inertia was on for someone who never asked");

        let mut changed = Settings::default();
        changed.animations = true;
        changed.smooth_scrolling = false;
        changed.motion = crate::glide::Motion::Spring;
        changed.inertia = true;
        changed.smooth_menus = false;
        changed.theme_fade = false;
        changed.cross_fade = false;
        changed.panel_slide = false;
        changed.pane_fade = false;
        changed.transition = crate::glide::Transition::Zoom;
        changed.chrome_opacity = 90;
        changed.page_turn = false;
        changed.tilted_panels = false;
        changed.glass = false;
        changed.motion_blur = false;
        let text = changed.render();
        assert!(text.contains("animations on"), "{text}");
        assert!(text.contains("smooth_scrolling off"), "{text}");
        assert!(text.contains("motion Spring"), "{text}");
        assert!(text.contains("inertia on"), "{text}");
        assert!(text.contains("smooth_menus off"), "{text}");
        assert!(text.contains("theme_fade off"), "{text}");
        assert!(text.contains("cross_fade off"), "{text}");
        assert!(text.contains("panel_slide off"), "{text}");
        assert!(text.contains("pane_fade off"), "{text}");
        assert!(text.contains("transition Zoom"), "{text}");
        assert!(text.contains("chrome_opacity 90"), "{text}");
        assert!(text.contains("page_turn off"), "{text}");
        assert!(text.contains("tilted_panels off"), "{text}");
        assert!(text.contains("glass off"), "{text}");
        assert!(text.contains("motion_blur off"), "{text}");
        assert!(text.contains("visual_effects off"), "{text}");
        assert!(text.contains("window_opacity 100"), "{text}");
        assert!(text.contains("panel_shadows on"), "{text}");
        assert!(text.contains("backdrop on"), "{text}");
        assert!(text.contains("grain on"), "{text}");
        assert!(text.contains("caret_glow on"), "{text}");
        assert!(text.contains("crt off"), "{text}");
        assert!(text.contains("sfx off"), "{text}");
        assert!(text.contains("sfx_ripple on"), "{text}");
        assert_eq!(Settings::parse(&text), changed);

        // A name nobody knows falls back to the default rather than making the
        // whole file unreadable.
        let odd = text.replace("motion Spring", "motion wobble");
        assert_eq!(
            Settings::parse(&odd).motion,
            crate::glide::Motion::Gentle,
            "an unknown curve did not fall back"
        );
        // And the rest of the file still reads.
        assert!(Settings::parse(&odd).animations);
    }

    #[test]
    fn a_language_can_override_the_tab_width_and_the_tab_key() {
        let mut settings = Settings::default();
        // With nothing recorded, every language answers with the default.
        assert_eq!(
            settings.indentation(Some("Rust")),
            (settings.tab_width, settings.indent_using)
        );
        assert_eq!(
            settings.indentation(None),
            (settings.tab_width, settings.indent_using)
        );
        settings.set_indent_override(
            "Rust",
            IndentOverride {
                tab_width: Some(2),
                indent_using: Some(IndentUsing::Space),
            },
        );
        settings.set_indent_override(
            "Makefile",
            IndentOverride {
                tab_width: None,
                indent_using: Some(IndentUsing::Tab),
            },
        );
        // A language overrides only what it names, and the rest stays default.
        assert_eq!(
            settings.indentation(Some("Rust")),
            (2, IndentUsing::Space)
        );
        assert_eq!(
            settings.indentation(Some("Makefile")),
            (settings.tab_width, IndentUsing::Tab)
        );
        assert_eq!(
            settings.indentation(Some("Python")),
            (settings.tab_width, settings.indent_using)
        );
        // Both lines survive a write and a read, sorted by language so the file
        // is a stable record.
        let text = settings.render();
        assert!(
            text.contains("indent Makefile - tab\n"),
            "the Makefile line is missing: {text}"
        );
        assert!(
            text.contains("indent Rust 2 space\n"),
            "the Rust line is missing: {text}"
        );
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("indent ")).collect();
        assert_eq!(lines, ["indent Makefile - tab", "indent Rust 2 space"]);
        assert_eq!(Settings::parse(&text), settings);
        // Stepping a language back to the default leaves no line behind.
        settings.set_indent_override("Rust", IndentOverride::default());
        assert!(!settings.render().contains("indent Rust"));
    }

    #[test]
    fn a_width_outside_the_range_is_not_read_back() {
        // The file is a record of a dialog, and the dialog clamps; a hand-edited
        // width outside the range falls back to the default rather than making
        // Tab type something the menu cannot show.
        let settings = Settings::parse("indent Rust 99 space\n");
        assert!(settings.indent_override(Some("Rust")).tab_width.is_none());
        assert_eq!(
            settings.indent_override(Some("Rust")).indent_using,
            Some(IndentUsing::Space)
        );
    }

    #[test]
    fn every_setting_round_trips() {
        let settings = Settings {
            theme: ThemeChoice::Light,
            font_size: 22.0,
            tab_width: 8,
            wrap: true,
            current_line: CurrentLine::Frame,
            caret: CaretStyle::BlockAfter,
            caret_blink_ms: 800,
            frame_width: 3,
            scroll_beyond: true,
            file_status: FileStatus::Current,
            update_silently: false,
            search_hidden: true,
            search_depth: 5,
            auto_close_tags: false,
            scroll_after_reload: true,
            minimap: false,
            toolbar: false,
            toolbar_hidden: vec!["Find".to_string(), "Print".to_string()],
            hide_menu_bar: true,
            hide_status_bar: true,
            menu_buttons: false,
            function_list: true,
            volatile_find: false,
            append_extension: true,
            default_directory: DefaultDirectory::LastUsed,
            recent_count: 20,
            recent_submenu: true,
            find_floating: false,
            smart_highlight: false,
            smart_case: false,
            smart_word: false,
            smart_follow_find: true,
            playground: false,
            playground_after: 7,
            backup_mode: BackupMode::Verbose,
            backup_dir: "/home/me/bk".to_string(),
            backup_keep: 4,
            word_chars: ".-".to_string(),
            large_file: false,
            large_mb: 200,
            autosave_seconds: 30,
            remember_inaccessible: true,
            tab_layout: TabLayout::MultiLine,
            tab_double_click_closes: true,
            tab_exit_on_last: true,
            tab_label_length: 12,
            auto_complete_status: AutoStatus::Both,
            multi_instance: MultiInstance::Session,
            datetime_reverse: true,
            api_file: false,
            vocabulary: false,
            ime: false,
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&settings.render()), settings);
    }

    #[test]
    fn the_multi_instance_row_is_written_as_a_keyword_and_read_back() {
        // Three values and no switch reads them, so the file carries the word:
        // `session` survives a build that adds a fourth.
        let mut settings = Settings::default();
        assert_eq!(settings.multi_instance, MultiInstance::Mono);
        for mode in MultiInstance::ALL {
            settings.multi_instance = mode;
            let text = settings.render();
            assert!(
                text.contains(&format!("\nmulti_instance {}\n", mode.key())),
                "{text}"
            );
            assert_eq!(Settings::parse(&text).multi_instance, mode);
        }
        // A word from another build, or a typo, is the answer this build gave
        // before the row existed: hand the files to the window that is up.
        let odd = Settings::parse("multi_instance sideways\n");
        assert_eq!(odd.multi_instance, MultiInstance::Mono);
    }

    #[test]
    fn the_virtual_space_row_is_written_as_a_keyword_and_read_back() {
        // Three values and no switch reads them, so the file carries the word:
        // `rectangular` survives a build that adds a fourth.
        let mut settings = Settings::default();
        assert_eq!(settings.virtual_space, VirtualSpace::Disabled);
        for value in VirtualSpace::ALL {
            settings.virtual_space = value;
            let text = settings.render();
            assert!(
                text.contains(&format!("\nvirtual_space {}\n", value.key())),
                "{text}"
            );
            assert_eq!(Settings::parse(&text).virtual_space, value);
        }
        // A word from another build, or a typo, is the answer this build gave
        // before the row existed: the caret stops at the last character.
        assert_eq!(
            Settings::parse("virtual_space sideways\n").virtual_space,
            VirtualSpace::Disabled
        );
        // The middle value is the one that reads whether a rectangle is being
        // drawn; the two ends ignore it.
        assert!(!VirtualSpace::Disabled.allows(true));
        assert!(VirtualSpace::Rectangular.allows(true));
        assert!(!VirtualSpace::Rectangular.allows(false));
        assert!(VirtualSpace::Enabled.allows(false));
    }

    #[test]
    fn the_two_date_rows_survive_the_file() {
        let mut settings = Settings::default();
        // The date after the clock unless the row says otherwise, and the
        // pattern this build has always inserted when the cached one is empty.
        assert!(!settings.datetime_reverse);
        assert_eq!(settings.datetime_format, "%Y-%m-%d %H:%M:%S");
        settings.datetime_reverse = true;
        settings.datetime_format = "%A %e %b".to_string();
        let text = settings.render();
        assert!(text.contains("\ndatetime_reverse on\n"), "{text}");
        assert!(
            text.contains("\ndatetime_format %A %e %b\n"),
            "{text}"
        );
        let read = Settings::parse(&text);
        assert!(read.datetime_reverse);
        assert_eq!(read.datetime_format, "%A %e %b");
        // The box unticked is a word too, so a file written by hand can say so.
        assert!(!Settings::parse("datetime_reverse off\n").datetime_reverse);
    }

    #[test]
    fn the_popup_status_is_written_as_a_keyword_and_read_back() {
        // Three values and no switch reads them, so the file carries the word
        // rather than an index: `both` survives a build that adds a fourth.
        let mut settings = Settings::default();
        assert_eq!(settings.auto_complete_status, AutoStatus::Word);
        for status in AutoStatus::ALL {
            settings.auto_complete_status = status;
            let text = settings.render();
            assert!(
                text.contains(&format!("\nauto_complete_status {}\n", status.key())),
                "{text}"
            );
            assert_eq!(Settings::parse(&text).auto_complete_status, status);
        }
        // A word from another build, or a typo, is the list this build already
        // showed: words.
        let odd = Settings::parse("auto_complete_status sideways\n");
        assert_eq!(odd.auto_complete_status, AutoStatus::Word);
        // And the two booleans beside it are written as switches.
        let off = Settings {
            api_file: false,
            vocabulary: false,
            ime: false,
            ..Settings::default()
        };
        let text = off.render();
        assert!(text.contains("\napi_file off\n"), "{text}");
        assert!(text.contains("\nvocabulary off\n"), "{text}");
        assert!(text.contains("\nime off\n"), "{text}");
        assert!(!Settings::parse(&text).api_file);
    }

    #[test]
    fn the_current_line_setting_reads_and_writes_the_manual_s_words() {
        let mut settings = Settings::default();
        assert_eq!(settings.current_line, CurrentLine::Highlight);
        settings.current_line = CurrentLine::Frame;
        let text = settings.render();
        assert!(text.contains("\ncurrent_line frame\n"), "{text}");
        assert_eq!(Settings::parse(&text).current_line, CurrentLine::Frame);
        // A word from another build, or a typo, is the band: a settings file that
        // says nothing this build knows must not leave the caret's line unmarked.
        let odd = Settings::parse("current_line sideways\n");
        assert_eq!(odd.current_line, CurrentLine::Highlight);
    }

    #[test]
    fn the_caret_settings_read_and_write_what_the_manual_lists() {
        let mut settings = Settings::default();
        // The shapes the manual's pulldown holds, in its order, and every one of
        // them survives the file.
        assert_eq!(settings.caret, CaretStyle::Bar2);
        for style in CaretStyle::ALL {
            settings.caret = style;
            let text = settings.render();
            assert!(
                text.contains(&format!("\ncaret {}\n", style.key())),
                "{text}"
            );
            assert_eq!(Settings::parse(&text).caret, style);
        }
        // The period, the thickness, and what the file says about a number it
        // cannot read: the default.
        settings.caret_blink_ms = 900;
        settings.frame_width = 4;
        let text = settings.render();
        assert!(text.contains("\ncaret_blink 900\n"), "{text}");
        assert!(text.contains("\nframe_width 4\n"), "{text}");
        assert_eq!(Settings::parse(&text).caret_blink_ms, 900);
        assert_eq!(Settings::parse(&text).frame_width, 4);
        assert_eq!(Settings::parse("caret_blink x\n").caret_blink_ms, DEFAULT_BLINK_MS);
        assert_eq!(Settings::parse("frame_width x\n").frame_width, MIN_FRAME_WIDTH);
        // A word this build does not know is the caret it drew before the row
        // existed, and a period past the slider's end is the end.
        assert_eq!(Settings::parse("caret sideways\n").caret, CaretStyle::Bar2);
        assert_eq!(Settings::parse("caret_blink 99999\n").caret_blink_ms, MAX_BLINK_MS);
    }

    #[test]
    fn a_hidden_caret_and_a_steady_one_do_not_blink() {
        let mut settings = Settings::default();
        // The default is half a second a phase, which is Scintilla's period and
        // the one Windows blinks at.
        assert_eq!(
            settings.caret_blink(),
            Some(std::time::Duration::from_millis(250))
        );
        // Zero is the steady caret the manual's slider cannot say.
        settings.caret_blink_ms = 0;
        assert_eq!(settings.caret_blink(), None);
        // A caret nobody can see has nothing to blink, whatever the period says.
        settings.caret_blink_ms = 500;
        settings.caret = CaretStyle::None;
        assert_eq!(settings.caret_blink(), None);
    }

    #[test]
    fn the_tab_label_length_is_clamped_at_the_row_s_maximum() {
        // A file written by hand, or by a version that had a longer limit, reads
        // back as the longest label this build can ask for.
        assert_eq!(
            Settings::parse("tab_label_length 999\n").tab_label_length,
            MAX_TAB_LABEL,
        );
        assert_eq!(
            Settings::parse("tab_label_length 0\n").tab_label_length,
            0,
        );
    }

    #[test]
    fn the_indentation_settings_round_trip_by_name() {
        let settings = Settings {
            tab_width: 2,
            indent_using: IndentUsing::Tab,
            backspace_unindents: true,
            auto_indent: AutoIndent::Basic,
            ..Settings::default()
        };
        let text = settings.render();
        assert!(text.contains("indent_using tab\n"), "{text}");
        assert!(text.contains("backspace_unindents on\n"), "{text}");
        assert!(text.contains("auto_indent basic\n"), "{text}");
        assert_eq!(Settings::parse(&text), settings);
        // A word that names no mode falls back to the default rather than
        // failing the whole file: one bad line does not lose the rest.
        let odd = Settings::parse("indent_using middle\nauto_indent always\n");
        assert_eq!(odd.indent_using, IndentUsing::Space);
        assert_eq!(odd.auto_indent, AutoIndent::Advanced);
    }

    #[test]
    fn the_rest_listener_is_off_until_it_is_asked_for() {
        assert!(!Settings::default().rest_enabled);
        assert_eq!(Settings::default().rest_port, DEFAULT_PORT);
        let settings = Settings {
            rest_enabled: true,
            rest_port: 9000,
            ..Settings::default()
        };
        let text = settings.render();
        assert!(text.contains("rest on\n"));
        assert!(text.contains("rest_port 9000\n"));
        let parsed = Settings::parse(&text);
        assert!(parsed.rest_enabled);
        assert_eq!(parsed.rest_port, 9000);
    }

    #[test]
    fn a_rest_port_of_zero_is_not_stored() {
        // 0 means "any port" to the kernel, which is not something the user can
        // type into a client, so it is refused rather than remembered.
        let parsed = Settings::parse("rest_port 0\n");
        assert_eq!(parsed.rest_port, DEFAULT_PORT);
        let parsed = Settings::parse("rest_port not-a-port\n");
        assert_eq!(parsed.rest_port, DEFAULT_PORT);
    }

    #[test]
    fn the_switched_on_plugins_round_trip() {
        let settings = Settings {
            enabled_plugins: vec!["JSON".to_string(), "Half Width".to_string()],
            ..Settings::default()
        };
        let text = settings.render();
        assert!(text.contains("plugin JSON\n"));
        assert!(text.contains("plugin Half Width\n"));
        assert_eq!(Settings::parse(&text).enabled_plugins, settings.enabled_plugins);
    }

    #[test]
    fn no_plugin_is_switched_on_by_default() {
        // Installing a plugin is dropping a file in; running it is a decision
        // the user makes in the manager.
        assert!(Settings::default().enabled_plugins.is_empty());
    }

    #[test]
    fn a_repeated_plugin_line_is_kept_once() {
        let settings = Settings::parse("plugin JSON\nplugin JSON\nplugin  XML  \n");
        assert_eq!(
            settings.enabled_plugins,
            vec!["JSON".to_string(), "XML".to_string()]
        );
        let blank = Settings::parse("plugin\nplugin   \n");
        assert!(blank.enabled_plugins.is_empty());
    }

    #[test]
    fn volatile_find_is_on_by_default() {
        assert!(Settings::default().volatile_find);
    }

    #[test]
    fn volatile_find_is_written_as_a_switch() {
        let mut settings = Settings::default();
        assert!(settings.render().contains("\nvolatile_find on\n"));
        settings.volatile_find = false;
        assert!(settings.render().contains("\nvolatile_find off\n"));
    }

    #[test]
    fn backup_and_autosave_are_written_as_keywords() {
        let settings = Settings {
            backup_mode: BackupMode::Simple,
            backup_keep: 3,
            autosave_seconds: 15,
            ..Settings::default()
        };
        let text = settings.render();
        assert!(text.contains("\nbackup simple\n"), "{text}");
        assert!(text.contains("\nbackup_keep 3\n"), "{text}");
        assert!(text.contains("\nautosave 15\n"), "{text}");
    }

    #[test]
    fn a_backup_directory_is_written_only_when_one_is_set() {
        // A blank field is the built-in location, and a line saying so would be a
        // line every settings file carried for nothing.
        let settings = Settings::default();
        assert!(settings.backup_dir.is_empty());
        assert!(!settings.render().contains("backup_dir"), "{}", settings.render());
        let set = Settings {
            backup_dir: "/home/me/bk".to_string(),
            ..Settings::default()
        };
        assert!(set.render().contains("\nbackup_dir /home/me/bk\n"));
        assert_eq!(Settings::parse(&set.render()), set);
        // A `~` is kept as typed: it is the reader's word for a directory, and
        // the expansion is the resolver's business.
        let tilde = Settings::parse("backup_dir ~/bk\n");
        assert_eq!(tilde.backup_dir, "~/bk");
    }

    #[test]
    fn the_auto_completion_page_round_trips() {
        let defaults = Settings::default().auto_complete();
        assert_eq!(
            defaults,
            AutoOptions {
                enabled: false,
                chars: 3,
                middle: false,
                ignore_numbers: true,
                single: false,
            }
        );
        let read = Settings::parse(concat!(
            "auto_complete on\n",
            "auto_complete_chars 5\n",
            "auto_complete_middle on\n",
            "auto_complete_ignore_numbers off\n",
            "auto_complete_single on\n",
        ));
        let options = read.auto_complete();
        assert_eq!(
            options,
            AutoOptions {
                enabled: true,
                chars: 5,
                middle: true,
                ignore_numbers: false,
                single: true,
            }
        );
        // A number outside the range is brought back into it rather than taken,
        // and a line that is not a number leaves the default alone.
        assert_eq!(
            Settings::parse("auto_complete_chars 0\n").auto_complete_chars,
            MIN_AUTO_COMPLETE
        );
        assert_eq!(
            Settings::parse("auto_complete_chars 999\n").auto_complete_chars,
            MAX_AUTO_COMPLETE
        );
        assert_eq!(
            Settings::parse("auto_complete_chars nine\n").auto_complete_chars,
            3
        );
        // And what is written reads back as the same five answers.
        let text = read.render();
        assert!(text.contains("\nauto_complete on\n"), "{text}");
        assert!(text.contains("\nauto_complete_chars 5\n"), "{text}");
        assert_eq!(Settings::parse(&text).auto_complete(), options);
    }

    #[test]
    fn word_characters_are_written_only_when_some_are_added() {
        // Empty is the manual's `Use default Word character list as it is`, and
        // a line saying so would be a line every settings file carried for
        // nothing.
        let settings = Settings::default();
        assert!(settings.word_chars.is_empty());
        assert!(!settings.render().contains("word_chars"), "{}", settings.render());
        assert!(settings.words().is_word('a'));
        assert!(!settings.words().is_word('.'));
        let added = Settings {
            word_chars: ".-".to_string(),
            ..Settings::default()
        };
        assert!(added.render().contains("\nword_chars .-\n"));
        assert_eq!(Settings::parse(&added.render()), added);
        // And what the four callers ask of it.
        assert!(added.words().is_word('.'));
        assert!(added.words().is_word('-'));
        assert!(added.words().is_word('a'), "the default list is still there");
    }

    #[test]
    fn auto_pairs_are_written_only_when_they_are_not_the_built_in_ones() {
        let settings = Settings::default();
        assert!(!settings.render().contains("auto_pairs"), "{}", settings.render());
        assert_eq!(settings.auto_pairs(), AutoPairs::default());
        // A document that turns `{}` off and adds `<>` writes both.
        let changed = Settings {
            auto_pairs: AutoPairs::parse("() [] \"\" '' `` <>")
                .expect("a pair list")
                .describe(),
            ..Settings::default()
        };
        assert!(
            changed.render().contains("\nauto_pairs () [] \"\" '' `` <>\n"),
            "{}",
            changed.render()
        );
        assert_eq!(Settings::parse(&changed.render()), changed);
        assert_eq!(changed.auto_pairs().close_for('<'), Some('>'));
        assert_eq!(changed.auto_pairs().close_for('{'), None);
        // Nothing on at all is written as an empty line, which is what an
        // unticked box means here, and a line that does not parse falls back to
        // the built-in five rather than to no pairs at all.
        let none = Settings {
            auto_pairs: String::new(),
            ..Settings::default()
        };
        assert!(none.render().contains("\nauto_pairs \n"), "{}", none.render());
        assert!(none.auto_pairs().is_empty());
        let broken = Settings {
            auto_pairs: "() nope".to_string(),
            ..Settings::default()
        };
        assert_eq!(broken.auto_pairs(), AutoPairs::default());
    }

    #[test]
    fn the_three_allow_rows_are_one_question_and_survive_the_file() {
        let defaults = Settings::default();
        // What this build did before the boxes existed: completion refused in a
        // large file, the other two still running.
        assert!(!defaults.allows_in_large(LargeFeature::Complete));
        assert!(!defaults.allows_in_large(LargeFeature::Smart));
        assert!(defaults.allows_in_large(LargeFeature::Brace));
        let text = defaults.render();
        assert!(text.contains("large_allow_complete off"), "{text}");
        assert!(text.contains("large_allow_smart off"), "{text}");
        assert!(text.contains("large_allow_brace on"), "{text}");
        assert_eq!(Settings::parse(&text), defaults);
        let read = Settings::parse(concat!(
            "large_allow_complete on\n",
            "large_allow_smart off\n",
            "large_allow_brace off\n",
        ));
        assert!(read.allows_in_large(LargeFeature::Complete));
        assert!(!read.allows_in_large(LargeFeature::Smart));
        assert!(!read.allows_in_large(LargeFeature::Brace));
        assert!(!read.allows_in_large(LargeFeature::Brace));
        // A value that is not `on` is off, as every switch in this file reads.
        let odd = Settings::parse("large_allow_smart maybe\n");
        assert!(!odd.allows_in_large(LargeFeature::Smart));
    }

    #[test]
    fn the_vertical_edges_are_the_numbers_the_box_holds() {
        assert!(Settings::default().edges().is_empty());
        assert!(!Settings::default().edge_background);
        let one = Settings {
            edge_columns: "80".to_string(),
            ..Settings::default()
        };
        assert_eq!(one.edges(), vec![80]);
        // Several, in the order the lines are drawn rather than the order they
        // were typed, and a column named twice is one line.
        let many = Settings {
            edge_columns: " 120  80 120 ".to_string(),
            ..Settings::default()
        };
        assert_eq!(many.edges(), vec![80, 120]);
        // A word that is not a column, and the column in front of the text, are
        // both dropped -- the field keeps what was typed either way.
        let mixed = Settings {
            edge_columns: "80 eighty 0 -5 120".to_string(),
            ..Settings::default()
        };
        assert_eq!(mixed.edges(), vec![80, 120]);
        assert_eq!(mixed.edge_columns, "80 eighty 0 -5 120");
        // And both are written only when they are not the built-in answer.
        assert!(!Settings::default().render().contains("edge_"));
        let ruled = Settings {
            edge_columns: "80 120".to_string(),
            edge_background: true,
            ..Settings::default()
        };
        assert!(ruled.render().contains("\nedge_columns 80 120\n"), "{}", ruled.render());
        assert!(ruled.render().contains("\nedge_background on\n"), "{}", ruled.render());
        assert_eq!(Settings::parse(&ruled.render()), ruled);
        // The one number the manual calls the single edge is the same field.
        assert_eq!(crate::settings::parse_edges("100"), vec![100]);
        assert!(crate::settings::parse_edges("   ").is_empty());
    }

    #[test]
    fn a_moved_panel_is_written_and_read_back() {
        let mut settings = Settings::default();
        // A fresh file says nothing about the panels.
        assert!(!settings.render().contains("dock "));
        settings.dock.set_edge(crate::dock::Panel::FunctionList, crate::dock::Edge::Left);
        settings.dock.set_extent(crate::dock::Panel::FunctionList, 300.0);
        settings.dock.float(crate::dock::Panel::Results, 90.0, 40.0);
        let written = settings.render();
        assert!(written.contains("\ndock function_list left 300\n"), "{written}");
        assert!(written.contains("\ndock results float 168\n"), "{written}");
        assert!(written.contains("\nfloat results 90 40\n"), "{written}");
        let read = Settings::parse(&written);
        assert_eq!(read.dock, settings.dock);
    }

    #[test]
    fn the_change_history_column_is_on_unless_it_is_turned_off() {
        // On, as the manual's box is: the column costs four pixels and says
        // something no other part of the window says.
        assert!(Settings::default().change_history);
        // The file already has a `change_history` line of another kind -- the
        // chord that opens the panel -- so the switch is looked for by its whole
        // line, not by its name.
        let rendered = Settings::default().render();
        assert!(!rendered.contains("\nchange_history "), "{rendered}");
        let off = Settings::parse("change_history off\n");
        assert!(!off.change_history);
        // Written only when it is not the built-in answer, and read back as the
        // same settings.
        assert_eq!(off.render().matches("\nchange_history off\n").count(), 1);
        assert_eq!(Settings::parse(&off.render()), off);
        assert!(Settings::parse("change_history on\n").change_history);
        // A word that is not `on` is off, as every switch in this file reads.
        assert!(!Settings::parse("change_history maybe\n").change_history);
    }

    #[test]
    fn the_large_file_ceiling_is_one_number_from_two_fields() {
        // The switch on and the size in megabytes is the constant this build had
        // before the row existed.
        let settings = Settings::default();
        assert!(settings.large_file);
        assert_eq!(settings.large_mb, 16);
        assert_eq!(settings.large_file_limit(), LARGE_FILE_CHARS);
        // A size of its own is that many megabytes of characters.
        let bigger = Settings {
            large_mb: 200,
            ..Settings::default()
        };
        assert_eq!(bigger.large_file_limit(), 200 * 1024 * 1024);
        // And the switch off is a ceiling nothing can reach, which is the whole
        // of what "no restriction" means here.
        let off = Settings {
            large_file: false,
            ..Settings::default()
        };
        assert_eq!(off.large_file_limit(), usize::MAX);
        // A hand-edited number outside the range is clamped rather than refused,
        // so a file written by a build with a wider range still loads.
        assert_eq!(Settings::parse("large_mb 0\n").large_file_limit(), MIN_LARGE_MB as usize * 1024 * 1024);
        assert_eq!(Settings::parse("large_mb 99999\n").large_mb, MAX_LARGE_MB);
    }

    #[test]
    fn the_file_dialog_is_the_portal_by_default() {
        assert_eq!(Settings::default().file_dialog, FileDialog::Portal);
        assert!(Settings::default()
            .render()
            .contains("\nfile_dialog portal\n"));
    }

    #[test]
    fn the_file_dialog_can_be_forced_to_the_built_in_browser() {
        let settings = Settings {
            file_dialog: FileDialog::Builtin,
            ..Settings::default()
        };
        assert!(settings.render().contains("\nfile_dialog builtin\n"));
        assert_eq!(Settings::parse(&settings.render()), settings);
    }

    #[test]
    fn an_unknown_file_dialog_falls_back_to_the_portal() {
        // The portal is the choice that degrades: when it is missing we fall
        // back to the built-in browser anyway, so an unreadable keyword cannot
        // leave the user with no dialog at all.
        assert_eq!(
            Settings::parse("file_dialog telepathy\n").file_dialog,
            FileDialog::Portal
        );
    }

    #[test]
    fn the_file_dialog_cycles_through_every_choice() {
        let mut mode = FileDialog::Portal;
        for _ in 0..FileDialog::ALL.len() {
            mode = mode.next();
        }
        assert_eq!(mode, FileDialog::Portal);
        assert_eq!(FileDialog::Portal.next(), FileDialog::Builtin);
    }

    #[test]
    fn an_unknown_backup_mode_falls_back_to_writing_nothing() {
        // A mode this version does not know must not become a mode that copies
        // files somewhere unexpected.
        assert_eq!(
            Settings::parse("backup sometimes\n").backup_mode,
            BackupMode::None
        );
    }

    #[test]
    fn an_autosave_interval_outside_the_range_is_clamped() {
        assert_eq!(Settings::parse("autosave 100000\n").autosave_seconds, MAX_AUTOSAVE);
        assert_eq!(Settings::parse("autosave 0\n").autosave_seconds, 0);
        assert_eq!(Settings::parse("autosave soon\n").autosave_seconds, 7);
    }

    #[test]
    fn a_backup_keep_outside_the_range_is_clamped() {
        assert_eq!(Settings::parse("backup_keep 0\n").backup_keep, MIN_BACKUP_KEEP);
        assert_eq!(Settings::parse("backup_keep 9999\n").backup_keep, MAX_BACKUP_KEEP);
        assert_eq!(Settings::parse("backup_keep many\n").backup_keep, 10);
    }

    #[test]
    fn a_recent_count_outside_the_range_is_clamped() {
        assert_eq!(Settings::parse("recent_count 0\n").recent_count, 1);
        assert_eq!(
            Settings::parse("recent_count 9999\n").recent_count,
            MAX_RECENT_ROWS
        );
        assert_eq!(Settings::parse("recent_count lots\n").recent_count, 10);
        assert_eq!(Settings::default().recent_count, 10);
        // The submenu is off by default, which is where the rows stand today.
        assert!(!Settings::default().recent_submenu);
        assert!(Settings::parse("recent_submenu on\n").recent_submenu);
    }

    #[test]
    fn save_all_asks_only_when_the_row_is_ticked() {
        // Off by default: Save All has always written without a question here,
        // and the row exists for the reader who wants one asked.
        assert!(!Settings::default().save_all_confirm);
        let asked = Settings::parse("save_all_confirm on\n");
        assert!(asked.save_all_confirm);
        // The answer `Always Yes` writes the off value, which is the same word
        // the dialog writes when the box is cleared.
        assert!(!Settings::parse("save_all_confirm off\n").save_all_confirm);
        let round = Settings::parse(&asked.render());
        assert!(round.save_all_confirm);
    }

    #[test]
    fn symlinks_are_followed_only_when_the_row_is_ticked() {
        // Off by default, which is the manual's own default and the only cheap
        // answer: following a link is a stat per link, and a loop is a scan
        // that stops at the entry cap instead of at the end of the tree.
        assert!(!Settings::default().follow_symlinks);
        let following = Settings::parse("follow_symlinks on\n");
        assert!(following.follow_symlinks);
        assert!(!Settings::parse("follow_symlinks off\n").follow_symlinks);
        // A file that predates the row reads as a tree that does not follow.
        assert!(!Settings::parse("recent_count 5\n").follow_symlinks);
        let round = Settings::parse(&following.render());
        assert!(round.follow_symlinks);
    }

    #[test]
    fn a_blank_page_at_startup_is_asked_for() {
        // Off by default: a launch puts back what it left, and nothing else.
        assert!(!Settings::default().new_document_at_startup);
        let asked = Settings::parse("new_document_at_startup on\n");
        assert!(asked.new_document_at_startup);
        assert!(!Settings::parse("new_document_at_startup off\n").new_document_at_startup);
        let round = Settings::parse(&asked.render());
        assert!(round.new_document_at_startup);
    }

    #[test]
    fn autosave_is_on_by_default_and_backup_is_not() {
        let settings = Settings::default();
        assert_eq!(settings.autosave_seconds, 7);
        assert_eq!(settings.backup_mode, BackupMode::None);
    }

    #[test]
    fn the_print_setup_round_trips_through_the_file() {
        let settings = Settings {
            print_paper: "letter".to_string(),
            print_margins: "wide".to_string(),
            print_landscape: true,
            print_line_numbers: true,
            print_header: "$(FILE_NAME)".to_string(),
            print_footer: "$(PAGE)/$(NB_PAGES)".to_string(),
            ..Settings::default()
        };
        let text = settings.render();
        let read = Settings::parse(&text);
        assert_eq!(read.print_paper, "letter");
        assert_eq!(read.print_margins, "wide");
        assert!(read.print_landscape);
        assert!(read.print_line_numbers);
        assert_eq!(read.print_header, "$(FILE_NAME)");
        assert_eq!(read.print_footer, "$(PAGE)/$(NB_PAGES)");
    }

    #[test]
    fn a_tab_in_a_header_survives_the_file() {
        // The file is line-based, so a literal tab would be trimmed away and
        // the three zones of the header would collapse into one.
        let settings = Settings {
            print_header: "left\tcentre\tright".to_string(),
            ..Settings::default()
        };
        let text = settings.render();
        assert!(text.contains("print_header left\\tcentre\\tright"), "{text}");
        assert_eq!(Settings::parse(&text).print_header, "left\tcentre\tright");
    }

    #[test]
    fn the_print_defaults_are_a4_portrait_with_a_page_number() {
        let settings = Settings::default();
        assert_eq!(settings.print_paper, "a4");
        assert!(!settings.print_landscape);
        assert!(!settings.print_line_numbers);
        assert!(settings.print_header.is_empty());
        assert_eq!(settings.print_footer, "$(PAGE)");
    }

    #[test]
    fn a_language_round_trips_through_the_file() {
        let settings = Settings {
            language: Some("french.xml".to_string()),
            ..Settings::default()
        };
        let text = settings.render();
        assert!(text.contains("\nlanguage french.xml\n"), "{text}");
        assert_eq!(Settings::parse(&text).language.as_deref(), Some("french.xml"));
    }

    #[test]
    fn english_is_written_as_none_and_read_back_as_none() {
        let text = Settings::default().render();
        assert!(text.contains("\nlanguage none\n"), "{text}");
        assert_eq!(Settings::parse(&text).language, None);
        assert_eq!(Settings::parse("language none\n").language, None);
    }

    #[test]
    fn a_tab_layout_round_trips_through_the_file() {
        let settings = Settings {
            tab_layout: TabLayout::Vertical,
            ..Settings::default()
        };
        let text = settings.render();
        assert!(text.contains("\ntab_layout vertical\n"), "{text}");
        assert_eq!(Settings::parse(&text).tab_layout, TabLayout::Vertical);
    }

    #[test]
    fn an_unknown_tab_layout_falls_back_to_a_single_row() {
        assert_eq!(
            Settings::parse("tab_layout diagonal\n").tab_layout,
            TabLayout::Horizontal
        );
    }

    #[test]
    fn a_style_override_round_trips() {
        let settings = Settings {
            styles: vec![
                (Slot::Keyword, Rgb::new(0x56, 0x9C, 0xD6)),
                (Slot::Background, Rgb::new(0x1E, 0x1E, 0x1E)),
            ],
            ..Settings::default()
        };
        let text = settings.render();
        assert!(text.contains("\nstyle keyword #569CD6\n"), "{text}");
        assert_eq!(Settings::parse(&text).styles, settings.styles);
    }

    #[test]
    fn a_style_line_without_a_hash_is_read() {
        let settings = Settings::parse("style caret FF0000\n");
        assert_eq!(settings.styles, vec![(Slot::Caret, Rgb::new(255, 0, 0))]);
    }

    #[test]
    fn a_malformed_style_line_is_skipped() {
        for line in [
            "style\n",
            "style nosuchslot #FFFFFF\n",
            "style keyword #FFFF\n",
            "style keyword #GGGGGG\n",
            "style keyword\n",
        ] {
            assert!(Settings::parse(line).styles.is_empty(), "{line:?}");
        }
    }

    #[test]
    fn a_repeated_style_line_keeps_the_last() {
        let settings = Settings::parse("style caret #111111\nstyle caret #222222\n");
        assert_eq!(settings.styles, vec![(Slot::Caret, Rgb::new(0x22, 0x22, 0x22))]);
    }

    #[test]
    fn style_lines_are_written_in_dialog_order() {
        let settings = Settings {
            styles: vec![
                (Slot::Caret, Rgb::new(1, 1, 1)),
                (Slot::Keyword, Rgb::new(2, 2, 2)),
            ],
            ..Settings::default()
        };
        let text = settings.render();
        let keyword = text.find("style keyword").unwrap();
        let caret = text.find("style caret").unwrap();
        assert!(keyword < caret, "the file should follow the dialog's order");
    }

    #[test]
    fn a_run_line_round_trips() {
        let mut settings = Settings::default();
        settings.macros.parse_line("insert:hi;backspace");
        settings
            .macros
            .parse_line("insert:a\\;b;move:line-end:0;insert:!");
        settings.runs.parse_line("cargo build --release");
        settings.runs.parse_line("!make -j8");
        let text = settings.render();
        assert!(text.contains("\nrun cargo build --release\n"), "{text}");
        assert!(text.contains("\nrun !make -j8\n"), "{text}");
        assert_eq!(Settings::parse(&text).runs, settings.runs);
        // The saved macros come back with their steps, escaping and all: a `;`
        // typed by the recording has to survive the round trip.
        let read_back = Settings::parse(&text);
        assert_eq!(read_back.macros, settings.macros);
        assert_eq!(read_back.macros.len(), 2);
        assert!(text.contains("macro insert:a\\;b"), "{text}");
    }

    #[test]
    fn the_find_options_round_trip() {
        let mut settings = Settings::default();
        // A fresh file: case off, whole word off, plain reading, wrap on.
        assert!(!settings.find_case && !settings.find_word && settings.find_wrap);
        assert_eq!(settings.find_mode, SearchMode::Normal);
        settings.find_case = true;
        settings.find_word = true;
        settings.find_mode = SearchMode::Regex;
        settings.find_wrap = false;
        let text = settings.render();
        assert!(text.contains("\nfind_case on\n"), "{text}");
        assert!(text.contains("\nfind_mode regex\n"), "{text}");
        assert!(text.contains("\nfind_wrap off\n"), "{text}");
        let read_back = Settings::parse(&text);
        assert!(read_back.find_case);
        assert!(read_back.find_word);
        assert_eq!(read_back.find_mode, SearchMode::Regex);
        assert!(!read_back.find_wrap);
        // A mode the file does not name falls back to the plain reading rather
        // than to a guess.
        assert_eq!(
            Settings::parse("find_mode wildcard\n").find_mode,
            SearchMode::Normal
        );
        assert_eq!(
            Settings::parse("find_mode EXTENDED\n").find_mode,
            SearchMode::Extended
        );
    }

    #[test]
    fn the_new_document_preferences_round_trip() {
        let mut settings = Settings::default();
        // A fresh file writes Unix line endings, UTF-8, and no language: what a
        // document gets when nobody asked for anything else.
        assert_eq!(settings.new_eol, EolMode::Lf);
        assert_eq!(settings.new_encoding, Encoding::Utf8);
        assert_eq!(settings.new_language, None);
        settings.new_eol = EolMode::CrLf;
        settings.new_encoding = Encoding::CodePage(nn_core::codepage::CodePage::Iso8859_15);
        settings.new_language = Some("Rust".to_string());
        let text = settings.render();
        assert!(text.contains("\nnew_eol crlf\n"), "{text}");
        assert!(text.contains("\nnew_encoding iso885915\n"), "{text}");
        assert!(text.contains("\nnew_language Rust\n"), "{text}");
        let read_back = Settings::parse(&text);
        assert_eq!(read_back.new_eol, EolMode::CrLf);
        assert_eq!(
            read_back.new_encoding,
            Encoding::CodePage(nn_core::codepage::CodePage::Iso8859_15)
        );
        assert_eq!(read_back.new_language.as_deref(), Some("Rust"));
        // `-` is how the file says "no language", which is not a language name.
        assert_eq!(Settings::parse("new_language -\n").new_language, None);
    }

    #[test]
    fn a_run_line_keeps_its_spaces() {
        let settings = Settings::parse("run gcc -o $(NAME_PART) $(FULL_CURRENT_PATH)\n");
        assert_eq!(
            settings.runs.commands()[0].command,
            "gcc -o $(NAME_PART) $(FULL_CURRENT_PATH)"
        );
    }

    #[test]
    fn an_empty_run_line_is_skipped() {
        assert!(Settings::parse("run\n").runs.is_empty());
        assert!(Settings::parse("run    \n").runs.is_empty());
    }

    #[test]
    fn the_keymap_round_trips() {
        let settings = Settings::default();
        assert_eq!(Settings::parse(&settings.render()).keymap, settings.keymap);
    }

    #[test]
    fn the_file_lists_every_binding() {
        let text = Settings::default().render();
        assert!(text.starts_with("# Neko++ settings\n"));
        assert!(text.contains("\nkey save Ctrl+S\n"));
        assert!(text.contains("\nkey preferences Ctrl+,\n"));
        assert!(text.contains("\nkey unfold_all Ctrl+Alt+Shift+F\n"));
    }

    #[test]
    fn a_key_line_rebinds() {
        let settings = Settings::parse("key save F5\n");
        let chord = crate::keymap::Chord::parse("F5").unwrap();
        assert_eq!(settings.keymap.lookup(&chord), Some(crate::action::Action::Save));
        let old = crate::keymap::Chord::parse("Ctrl+S").unwrap();
        assert_eq!(settings.keymap.lookup(&old), None);
    }

    #[test]
    fn a_key_line_for_an_unknown_command_is_skipped() {
        let settings = Settings::parse("key teleport F5\n");
        assert_eq!(settings.keymap, Settings::default().keymap);
    }

    #[test]
    fn a_key_line_without_a_chord_is_skipped() {
        let settings = Settings::parse("key save\n");
        assert_eq!(settings.keymap, Settings::default().keymap);
    }

    #[test]
    fn an_empty_file_gives_the_defaults() {
        assert_eq!(Settings::parse(""), Settings::default());
    }

    #[test]
    fn comments_and_blank_lines_are_skipped() {
        let text = "# a comment\n\n   \ntheme light\n";
        assert_eq!(Settings::parse(text).theme, ThemeChoice::Light);
    }

    #[test]
    fn an_unknown_keyword_is_ignored() {
        let text = "theme light\nfuture_setting 3\n";
        let settings = Settings::parse(text);
        assert_eq!(settings.theme, ThemeChoice::Light);
        assert_eq!(settings.font_size, Settings::default().font_size);
    }

    #[test]
    fn the_style_set_is_one_stem_that_round_trips() {
        let mut settings = Settings::default();
        assert_eq!(settings.style_set, crate::styles::DEFAULT_STEM);
        settings.style_set = "stylers_dark".to_string();
        let text = settings.render();
        assert!(text.contains("style_set stylers_dark\n"), "{text}");
        assert_eq!(Settings::parse(&text).style_set, "stylers_dark");
        // A line with nothing on it is the default rather than a nameless file,
        // and an old file with no line at all reads the same way.
        assert_eq!(
            Settings::parse("style_set \n").style_set,
            crate::styles::DEFAULT_STEM
        );
        assert_eq!(
            Settings::parse("theme light\n").style_set,
            crate::styles::DEFAULT_STEM
        );
    }

    #[test]
    fn every_theme_keyword_round_trips() {
        for choice in ThemeChoice::ALL {
            let text = format!("theme {}\n", choice.key());
            assert_eq!(Settings::parse(&text).theme, choice);
        }
    }

    #[test]
    fn every_choice_resolves_to_a_theme() {
        for choice in ThemeChoice::ALL {
            let theme = theme_of(choice, None);
            assert_eq!(theme.background, theme_of(choice, None).background);
            // A named theme is its palette's background; the three built-ins
            // are the two hand-written palettes.
            match palette_of(choice) {
                Some(palette) => assert_eq!(theme.background, palette.background),
                None => assert!(
                    theme.background == crate::theme::Theme::DARK.background
                        || theme.background == crate::theme::Theme::LIGHT.background
                ),
            }
            assert_eq!(
                is_light_of(choice, None),
                theme.background.luminance() >= 128,
                "{}",
                choice.label()
            );
        }
        // `System` is the only choice whose answer depends on the desktop.
        assert!(!is_light_of(ThemeChoice::System, Some(false)));
        assert!(is_light_of(ThemeChoice::System, Some(true)));
        assert!(is_light_of(ThemeChoice::Light, Some(false)));
        assert!(!is_light_of(ThemeChoice::Dark, Some(true)));
    }

    #[test]
    fn a_settings_file_from_before_the_third_choice_still_means_what_it_said() {
        // The file used to hold only `light` and `dark`. Both are still
        // keywords, so an upgrade does not silently move a user who chose one.
        assert_eq!(Settings::parse("theme light").theme, ThemeChoice::Light);
        assert_eq!(Settings::parse("theme dark").theme, ThemeChoice::Dark);
    }

    #[test]
    fn an_unknown_theme_falls_back_to_following_the_desktop() {
        assert_eq!(
            Settings::parse("theme sepia").theme,
            ThemeChoice::System
        );
    }

    #[test]
    fn the_default_theme_follows_the_desktop() {
        assert_eq!(Settings::default().theme, ThemeChoice::System);
    }

    #[test]
    fn every_tone_keyword_round_trips() {
        for tone in Tone::ALL {
            let text = format!("tone {}\n", tone.key());
            assert_eq!(Settings::parse(&text).tone, tone);
            // And it is written back as the same word, so a restart keeps it.
            let mut settings = Settings::default();
            settings.tone = tone;
            assert!(settings.render().contains(&format!("tone {}\n", tone.key())));
            assert_eq!(Settings::parse(&settings.render()).tone, tone);
        }
    }

    #[test]
    fn the_document_list_s_columns_and_order_round_trip() {
        let mut settings = Settings::default();
        // One column to start with, by name from the top: the strip's own order.
        assert_eq!(settings.doc_list_columns, vec![Column::Name]);
        assert_eq!(settings.doc_list_sort, Sort::default());
        settings.doc_list_columns = vec![Column::Name, Column::Path, Column::Lines];
        settings.doc_list_sort = Sort {
            column: Column::Lines,
            ascending: false,
        };
        let text = settings.render();
        assert!(text.contains("doc_list_columns name path lines\n"), "{text}");
        assert!(text.contains("doc_list_sort -lines\n"), "{text}");
        let read = Settings::parse(&text);
        assert_eq!(read.doc_list_columns, settings.doc_list_columns);
        assert_eq!(read.doc_list_sort, settings.doc_list_sort);
        // A word this build does not know is skipped, and a line with nothing
        // left in it leaves the column every list needs.
        let read = Settings::parse("doc_list_columns path size lines\n");
        assert_eq!(read.doc_list_columns, vec![Column::Path, Column::Lines]);
        assert_eq!(
            Settings::parse("doc_list_columns size\n").doc_list_columns,
            vec![Column::Name]
        );
        assert_eq!(
            Settings::parse("doc_list_sort -upside\n").doc_list_sort,
            Sort::default()
        );
    }

    #[test]
    fn a_file_from_before_the_tone_row_opens_black() {
        // The row is new; a settings file without the line has no opinion about
        // it, and Black is the chrome the editor has always drawn.
        assert_eq!(Settings::default().tone, Tone::Black);
        assert_eq!(Settings::parse("theme dark\n").tone, Tone::Black);
        // A keyword that is not one of the eight is a typo, not a new tone.
        assert_eq!(Settings::parse("tone mauve\n").tone, Tone::Black);
    }

    #[test]
    fn a_system_choice_uses_what_the_desktop_said() {
        assert!(is_light_of(ThemeChoice::System, Some(true)));
        assert!(!is_light_of(ThemeChoice::System, Some(false)));
    }

    #[test]
    fn a_system_choice_with_no_answer_is_dark() {
        // No portal, no session bus, or a desktop with no preference: the
        // editor opens exactly as it did before this setting existed.
        assert!(!is_light_of(ThemeChoice::System, None));
    }

    #[test]
    fn an_explicit_choice_ignores_the_desktop() {
        assert!(is_light_of(ThemeChoice::Light, Some(false)));
        assert!(!is_light_of(ThemeChoice::Dark, Some(true)));
    }

    #[test]
    fn the_theme_row_steps_through_every_choice_and_wraps() {
        assert_eq!(ThemeChoice::System.next(), ThemeChoice::Light);
        assert_eq!(ThemeChoice::Light.next(), ThemeChoice::Dark);
        assert_eq!(ThemeChoice::Dark.next(), ThemeChoice::AyuDark);
        assert_eq!(ThemeChoice::System.previous(), ThemeChoice::Zenburn);
        assert_eq!(ThemeChoice::Zenburn.previous(), ThemeChoice::VitesseDark);
        // One lap of `next` returns to the start, so the row can reach every
        // theme in the catalogue and cannot get stuck on the last one.
        let mut choice = ThemeChoice::System;
        for _ in 0..ThemeChoice::ALL.len() {
            choice = choice.next();
        }
        assert_eq!(choice, ThemeChoice::System);
    }

    #[test]
    fn a_malformed_value_keeps_the_default() {
        let text = "font_size wide\ntab_width -3\n";
        let settings = Settings::parse(text);
        assert_eq!(settings.font_size, Settings::default().font_size);
        assert_eq!(settings.tab_width, Settings::default().tab_width);
    }

    #[test]
    fn an_out_of_range_font_size_is_clamped() {
        assert_eq!(Settings::parse("font_size 400").font_size, MAX_FONT_SIZE);
        assert_eq!(Settings::parse("font_size 1").font_size, MIN_FONT_SIZE);
    }

    #[test]
    fn a_window_scale_is_clamped_and_zero_means_follow_the_display() {
        assert_eq!(Settings::parse("ui_scale 9").ui_scale, MAX_UI_SCALE);
        assert_eq!(Settings::parse("ui_scale 0.1").ui_scale, MIN_UI_SCALE);
        assert_eq!(Settings::parse("ui_scale 1.5").ui_scale, 1.5);
        // The default, and what a hand-edited nought turns back into: ask the
        // display rather than scale the furniture to nothing.
        assert_eq!(Settings::default().ui_scale, 0.0);
        assert_eq!(Settings::parse("ui_scale 0").ui_scale, 0.0);
        assert_eq!(Settings::parse("ui_scale -3").ui_scale, 0.0);
        assert_eq!(Settings::parse("ui_scale wide").ui_scale, 0.0);
    }

    #[test]
    fn a_window_scale_round_trips() {
        let settings = Settings {
            ui_scale: 2.0,
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&settings.render()).ui_scale, 2.0);
    }

    #[test]
    fn an_out_of_range_tab_width_is_clamped() {
        assert_eq!(Settings::parse("tab_width 99").tab_width, MAX_TAB_WIDTH);
        assert_eq!(Settings::parse("tab_width 0").tab_width, MIN_TAB_WIDTH);
    }

    #[test]
    fn a_line_without_a_value_is_skipped() {
        assert_eq!(Settings::parse("theme\n"), Settings::default());
    }

    #[test]
    fn a_fractional_font_size_survives() {
        assert_eq!(Settings::parse("font_size 15.5").font_size, 15.5);
    }

    #[test]
    fn the_interface_size_round_trips_and_is_clamped_to_the_row_s_ends() {
        assert_eq!(
            Settings::parse("ui_font_size 20").ui_font_size,
            20.0,
            "the interface size is not read"
        );
        assert_eq!(Settings::parse("ui_font_size 400").ui_font_size, MAX_UI_FONT_SIZE);
        assert_eq!(Settings::parse("ui_font_size 1").ui_font_size, MIN_UI_FONT_SIZE);
        assert_eq!(Settings::default().ui_font_size, DEFAULT_UI_FONT_SIZE);
        assert!(Settings::default().render().contains("ui_font_size 15\n"));
        // And it is a number of its own: the document's size moves without it.
        let mut settings = Settings::default();
        settings.font_size = 22.0;
        assert_eq!(settings.ui_font_size, DEFAULT_UI_FONT_SIZE);
    }

    #[test]
    fn a_font_family_round_trips_and_a_dash_is_no_family() {
        let named = Settings::parse("font_family DejaVu Sans Mono");
        assert_eq!(named.font_family.as_deref(), Some("DejaVu Sans Mono"));
        let text = named.render();
        assert!(
            text.contains("font_family DejaVu Sans Mono\n"),
            "the family is not written: {text}"
        );
        // A name with a space survives the trip, which a line split on spaces
        // would not have done.
        assert_eq!(Settings::parse(&text).font_family, named.font_family);
        // The alias is the absence of a name, and `-` is how a file spells it.
        assert_eq!(Settings::parse("font_family -").font_family, None);
        assert_eq!(Settings::default().font_family, None);
        assert!(Settings::default().render().contains("font_family -\n"));
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn every_layout_round_trips_through_its_key() {
        for layout in TabLayout::ALL {
            assert_eq!(TabLayout::from_key(layout.key()), Some(layout));
        }
        assert_eq!(TabLayout::from_key("diagonal"), None);
    }

    #[test]
    fn stepping_a_layout_wraps_back_to_the_first() {
        assert_eq!(TabLayout::Horizontal.next(), TabLayout::MultiLine);
        assert_eq!(TabLayout::Vertical.next(), TabLayout::Horizontal);
    }

    #[test]
    fn every_layout_has_a_distinct_label() {
        let mut seen = Vec::new();
        for layout in TabLayout::ALL {
            assert!(!layout.label().is_empty());
            assert!(!seen.contains(&layout.label()), "{layout:?} repeats");
            seen.push(layout.label());
        }
    }

    #[test]
    fn only_the_vertical_layout_is_vertical() {
        assert!(TabLayout::Vertical.is_vertical());
        assert!(!TabLayout::Horizontal.is_vertical());
        assert!(!TabLayout::MultiLine.is_vertical());
    }
}
