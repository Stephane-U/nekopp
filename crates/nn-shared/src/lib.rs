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

//! What both front-ends decide, as opposed to how either one draws it.
//!
//! Neko++ has two front-ends: `nn-app`, which renders with a GPU into a window,
//! and `nn-tui`, which renders into a grid of characters. They are not two
//! editors. They are one editor drawn twice, and the rule that keeps it that
//! way is the one the reference states in its "The Terminal" chapter: any
//! feature added to the windowed version is converted to the terminal version
//! where it is possible.
//!
//! A rule like that survives on structure, not on discipline. A second list of
//! actions, a second `match` that runs them, a second answer to what
//! "enabled" means -- each of those would drift at the first new command, and
//! the drift would be invisible until someone compared the two programs. So the
//! decisions live here, in one place, and each front-end keeps only the part it
//! is actually alone in: shaping glyphs and submitting draw calls on one side,
//! writing escape sequences into a cell grid on the other.
//!
//! Nothing in this crate opens a window, reads the terminal or measures a font.
//! Its one dependency is `nn-core`, and only because some commands carry an
//! engine-defined payload -- an `Encoding` to re-read a file's bytes as, a
//! `Hash` to compute -- and a payload spelled twice would be a second thing to
//! keep in step.
//!
//! The extraction is in progress, one pass at a time, with every pass required
//! to leave the windowed program's pictures byte-identical:
//!
//! * [`action`] -- the command vocabulary: every command the menus offer, the
//!   name it is written as in the settings file, and the lists the keymap and
//!   the text-command table agree with.
//! * [`browse`] -- the file browser: what a folder lists and in what order,
//!   which rows are marked, and what Enter does with them.
//! * [`menu`] -- the menus as a tree of rows: one builder per dropdown, each row
//!   carrying its label, its shortcut column and the command it runs, and
//!   [`menu::mnemonics`] reading the letter that presses it out of that label.
//! * [`keymap`] -- the chords: the default bindings, the parser for a `key` line
//!   in the settings file, and the lookup both front-ends read before they do
//!   anything else with a keypress.
//! * [`theme`] -- the themes: the fifty choices with their labels and keys, the
//!   forty-nine colours each resolves to, and the sixteen of those a user may
//!   override by hand.
//! * [`styles`] -- the per-language style tables: where the set's file lives,
//!   how it is read, and what installing a chosen `stylers.xml` does.
//! * [`prefs`] -- the twenty-five rows of the preferences dialog, in order, with
//!   what each is called and whether it switches, steps or opens a dialog.
//! * [`settings`] -- the settings file: the struct, its defaults, the parser and
//!   the writer, plus the values a row can hold -- the tab strip's three
//!   arrangements, the two file dialogs, the window scale.
//! * [`completion`] -- the completion list's decisions: the four modes, what a
//!   row inserts, the cursor and its scroll, and the builders that turn a
//!   prefix into rows.
//! * [`hint`] -- the parameter hint: the signature of the call the caret is
//!   inside, which argument is lit, and the stepping that walks them.
//! * [`color`] -- the colour type itself: three bytes and their brightness, with
//!   the conversion to linear values left to the front-end with a shader.
//! * [`i18n`] -- the translations: the bundled catalogues, the parser for a
//!   localization file, and the language list a dialog offers.
//! * [`results`] -- what a list of search hits says about itself: how a row is
//!   written, where it is cut, and how many results in how many files.
//! * [`summary`] -- the one sentence the Summary command writes: how many
//!   lines, words and characters, and what the selection covers.
//! * [`windoworder`] -- the order the Window menu's ten sort rows put the open
//!   documents in, from the four facts about a document a sort key reads.
//! * [`marks`] -- the six rows that work on the lines carrying a bookmark: which
//!   lines they are, what taking one out leaves behind, and how a paste lands.
//! * [`carets`] -- the outer caret of a multi-caret set: which one a removal
//!   takes away, that the last one never goes, and how many are left.
//! * [`motions`] -- the motions Scintilla's command list carries and this build
//!   did not: a paragraph, a word part, a transposed line, a form feed, and the
//!   five that move the view rather than the caret.
//! * [`closeall`] -- the question a bulk close asks, one document at a time:
//!   the four answers, the queue they are given to, and what each one writes.
//! * [`completion`] -- the completion list: which words are offered for a
//!   prefix, what accepting a row inserts, and how the cursor wraps.
//! * [`links`] -- the Help menu's five addresses, and which row opens which: a
//!   string nothing can check by looking at it, so a test has to.
//! * [`paths`] -- what the four "copy a path" rows hand over: a name or a path,
//!   for one document or for every open one, one per line.
//! * [`clipboard`] -- the ten-entry history: what counts as a new entry, and the
//!   one line each entry is drawn as.
//! * [`shortcuts`] -- the shortcut editor's rows, its cursor, and the rule that
//!   binds a chord, from the two columns of text the dialog shows.
//! * [`nppshortcuts`] -- a Notepad++ `shortcuts.xml`: the command numbers the
//!   editor can honour, the file it writes back, and the check that says how
//!   many of a file's entries this build has.
//! * [`snapshot`] -- the unsaved buffers, written beside the settings while the
//!   editor runs: the manifest, the per-buffer files, and how long until the
//!   next one is due.
//! * [`doclist`] -- the Document List panel: the columns a row can show, the
//!   order a header click puts them in, and the grid both front-ends draw.
//! * [`mru`] -- the order the open documents were last in front, which is what
//!   the Document List shows: a stamp per tab, and the list of indices the
//!   order puts them in.
//! * [`language`] -- which lexer highlights a document: the four answers, the
//!   order they are tried in, the name each menu shows, and the way back from
//!   that name, which is what a session file carries.
//! * [`smart`] -- what smart highlighting lights up: the word under the caret
//!   (or the selection), the two matching rules the preferences rows set, and
//!   the cap that keeps a one-letter word from painting the document.
//! * [`instance`] -- whether a launch hands its files to a window that is up:
//!   the `Multi-Instance` row's three answers, `-n` overruling all of them, and
//!   the launch that opens a session counting as a sitting of its own.
//! * [`stamp`] -- the two fixed stamps `Edit > Insert > Date Time` writes, in
//!   whichever order the `Reverse Date Time Order` row asks for.
//! * [`runfield`] -- what the Run field's `...` writes: the chosen program, in
//!   front of the arguments, quoted the way `sh` reads a path with a space in
//!   it.
//! * [`tone`] -- the dark mode's tones: the seven hints of colour a dark chrome
//!   can wear, and the tint they lay over a theme's furniture.
//! * [`update`] -- the program's own update: the release feed read into a
//!   version and a digest, the comparison with the running build, the bytes
//!   checked against the digest, and the swap that puts them in place of the
//!   AppImage they arrived to replace.
//!
//! The one dispatcher comes next; it is still in `nn-app` while the shape of what
//! the terminal needs is being learned from the terminal.

pub mod about;
pub mod action;
pub mod backup;
pub mod browse;
pub mod buffers;
pub mod carets;
pub mod catalogue;
pub mod cli;
pub mod closeall;
pub mod changelog;
pub mod clipboard;
pub mod color;
pub mod completion;
pub mod context;
pub mod desktop;
pub mod disk;
pub mod dock;
pub mod dragtext;
pub mod doclist;
pub mod filekind;
pub mod filetype;
pub mod findpaste;
pub mod fold;
pub mod glide;
pub mod group;
pub mod hint;
pub mod history;
pub mod host;
pub mod i18n;
pub mod instance;
pub mod keymap;
pub mod language;
pub mod links;
pub mod prefs;
pub mod results;
pub mod saveas;
pub mod session;
pub mod snapshot;
pub mod settings;
pub mod smart;
pub mod shortcuts;
pub mod stamp;
pub mod styles;
pub mod summary;
pub mod symbols;
pub mod menu;
pub mod nppconfig;
pub mod nppshortcuts;
pub mod paths;
pub mod ghost;
pub mod runfield;
pub mod runlog;
pub mod tabcolour;
pub mod version;
pub mod vocabulary;
pub mod tabs;
pub mod theme;
pub mod themes;
pub mod tone;
pub mod udlfiles;
pub mod userlang;
pub mod udlform;
pub mod marks;
pub mod motions;
pub mod mru;
pub mod pluginpanels;
pub mod pluginlang;
pub mod pluginmarks;
pub mod pluginworld;
pub mod windoworder;
pub mod update;
pub mod workspace;

/// The lock the tests that move `XDG_CONFIG_HOME` share: one variable, one
/// lock, whichever module the test is in.
#[cfg(test)]
pub(crate) mod test_env;
