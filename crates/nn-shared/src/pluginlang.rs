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

//! A plugin's lexer, as a language a document can wear.
//!
//! A plugin that exports `npp_lex` colours a line and keeps a state byte, which
//! is exactly what [`nn_core::Lexer`] is; what it is not is *ownable*. The
//! handle `Plugins::lexer(index)` answers borrows the running plugin, so it
//! lives for one pass over a document and cannot be put in the `Highlighter` a
//! tab keeps. So this module holds the two halves that make it a language:
//!
//! 1. **The walk.** [`highlight_lines`], [`highlight_from`] and
//!    [`highlight_all`] are the three passes `Highlighter` makes, done over a
//!    plugin's lexer while the borrow is alive. The state bytes are the
//!    document's, as they are for every other lexer, so a range can be coloured
//!    without colouring the file.
//!
//! 2. **The name.** `Language::Plugin(n)` says *which* plugin, by its place in
//!    the inventory, and an inventory index is not a thing a session file can
//!    hold: a plugin installed tomorrow moves the ones after it.
//!    [`set_names`] is the list both shells refresh whenever the inventory
//!    changes, so a language's name is read and written the way the UDL ones
//!    already are -- `Language::name` answers the plugin's own `npp_name` and
//!    `Language::by_name` reads it back.
//!
//! The list is process-wide because the question is: `Language` is a `Copy`
//! value that travels through menus, sessions and both shells, and a parameter
//! on its four answers would be a parameter on fifty call sites. What it mirrors
//! is the inventory, and the shells refresh it at the three moments the
//! inventory can change -- startup, a reload, and a switch in the manager.

use std::sync::RwLock;

use nn_core::plugin::Plugins;
use nn_core::{Document, LexState, Lexer};

/// The name a plugin language answers to when the plugin behind it has gone.
///
/// The wording the removed-user-defined-language row uses, because it is the
/// same situation: something the session named is no longer installed.
pub const REMOVED_NAME: &str = "Plugin Language";

/// The running plugins' names, in inventory order.
static NAMES: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// Says which plugins are running, in the order the inventory lists them.
///
/// Called by both shells when the inventory changes: at startup once the saved
/// plugins are switched on, after a reload of the plugins folder, and after the
/// manager flips a switch.
pub fn set_names(names: &[String]) {
    if let Ok(mut behind) = NAMES.write() {
        behind.clear();
        behind.extend_from_slice(names);
    }
}

/// The running plugins' names, in inventory order.
pub fn names() -> Vec<String> {
    NAMES.read().map(|names| names.clone()).unwrap_or_default()
}

/// The name of the plugin in inventory slot `index`, and `None` for a slot the
/// inventory no longer has.
pub fn name_of(index: usize) -> Option<String> {
    NAMES.read().ok()?.get(index).cloned()
}

/// The inventory slot a plugin called `name` sits in, and `None` when no
/// running plugin answers to it.
pub fn index_of(name: &str) -> Option<usize> {
    NAMES
        .read()
        .ok()?
        .iter()
        .position(|here| here.as_str() == name)
}

/// The running plugins that bring a lexer of their own, as `(slot, name)`.
///
/// Asked when the Language menu is built, which is the one moment the question
/// costs a call per plugin: a plugin with no `npp_lex` is not a language, and a
/// row for it would offer a document a colouring nothing would ever give it.
pub fn lexer_plugins(plugins: &mut Plugins) -> Vec<(usize, String)> {
    let names = plugins.inventory();
    let mut found = Vec::new();
    for (slot, row) in names.iter().enumerate() {
        if plugins.lexer(slot).is_some() {
            found.push((slot, row.name.clone()));
        }
    }
    found
}

/// Colours `count` lines of `doc` from `from` with plugin `index`'s lexer.
///
/// The plugin's own state byte is written back per line, exactly as a built-in
/// lexer's is, so a page coloured after a page is read from the state the line
/// above left. A slot with no running plugin, or one whose module has no lexer,
/// leaves the document alone: the lines keep the styles they had.
pub fn highlight_lines(plugins: &mut Plugins, index: usize, doc: &mut Document, from: usize, count: usize) {
    let total = doc.len_lines();
    if total == 0 || count == 0 {
        return;
    }
    let Some(mut lexer) = plugins.lexer(index) else {
        return;
    };
    let mut line = from.min(total - 1);
    let end = line.saturating_add(count).min(total);
    let mut state = LexState::from_u8(doc.lex_state(line));
    while line < end {
        doc.set_lex_state(line, state.to_u8());
        let text = doc.line(line);
        let (styles, next) = lexer.lex_line(&text, state);
        doc.set_line_styles(line, &styles);
        state = next;
        line += 1;
    }
    if line < total {
        doc.set_lex_state(line, state.to_u8());
    }
}

/// Colours `doc` from `from` down, stopping at the first line whose state and
/// styles come out as they already were.
///
/// The core's rule, and the reason an edit costs one line rather than a page: a
/// line that ends in the state it began in cannot change what follows it.
pub fn highlight_from(plugins: &mut Plugins, index: usize, doc: &mut Document, from: usize) {
    let total = doc.len_lines();
    if total == 0 {
        return;
    }
    let Some(mut lexer) = plugins.lexer(index) else {
        return;
    };
    let mut line = from.min(total - 1);
    let mut state = LexState::from_u8(doc.lex_state(line));
    while line < total {
        let text = doc.line(line);
        let (styles, next) = lexer.lex_line(&text, state);
        let same = doc.line_styles(line) == styles.as_slice() && doc.lex_state(line) == state.to_u8();
        doc.set_lex_state(line, state.to_u8());
        doc.set_line_styles(line, &styles);
        line += 1;
        if same {
            // The line after this one already starts in the state this one ends
            // in, so nothing under it can have changed.
            break;
        }
        state = next;
    }
    if line < total {
        doc.set_lex_state(line, state.to_u8());
    }
}

/// Colours the whole document with plugin `index`'s lexer.
pub fn highlight_all(plugins: &mut Plugins, index: usize, doc: &mut Document) {
    let total = doc.len_lines();
    highlight_lines(plugins, index, doc, 0, total);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The registry is process-wide, so every test here puts its own names in
    /// and takes them out again: `cargo test` runs these on several threads.
    fn with_names<R>(list: &[&str], inside: impl FnOnce() -> R) -> R {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let guard = LOCK.lock().unwrap_or_else(|held| held.into_inner());
        let saved = names();
        set_names(&list.iter().map(|name| name.to_string()).collect::<Vec<_>>());
        let answer = inside();
        set_names(&saved);
        drop(guard);
        answer
    }

    #[test]
    fn the_registry_is_the_inventory_by_name() {
        with_names(&["JSON", "XML", "Align"], || {
            assert_eq!(names(), vec!["JSON", "XML", "Align"]);
            assert_eq!(name_of(1).as_deref(), Some("XML"));
            assert_eq!(index_of("Align"), Some(2));
            // A name nobody answers to, and a slot past the end.
            assert_eq!(index_of("Markdown"), None);
            assert_eq!(name_of(3), None);
        });
    }

    #[test]
    fn a_language_is_named_by_its_plugin_and_read_back_the_same_way() {
        // Names no built-in language claims: a plugin called `XML` loses to the
        // built-in one, which is the rule a user-defined language already
        // follows.
        with_names(&["Minify", "Lint"], || {
            let language = crate::language::Language::Plugin(1);
            let langs = nn_core::UdlSet::new();
            assert_eq!(language.name(&langs), "Lint");
            assert_eq!(
                crate::language::Language::by_name(&langs, "Lint"),
                Some(language)
            );
            // A plugin that has gone leaves the language with a name that says
            // so, and a name that reads back to nothing.
            set_names(&["Minify".to_string()]);
            assert_eq!(language.name(&langs), REMOVED_NAME);
            assert_eq!(crate::language::Language::by_name(&langs, REMOVED_NAME), None);
        });
    }

    #[test]
    fn a_plugin_language_colours_nothing_when_the_plugin_is_not_running() {
        // No plugins at all: the walk returns without touching the document,
        // which is what keeps a session that named a removed plugin openable.
        let mut plugins = Plugins::default();
        let mut doc = Document::from_text("fn main() {}\n");
        let before = doc.line_styles(0).to_vec();
        highlight_all(&mut plugins, 0, &mut doc);
        highlight_lines(&mut plugins, 0, &mut doc, 0, 1);
        highlight_from(&mut plugins, 3, &mut doc, 0);
        assert_eq!(doc.line_styles(0), before.as_slice());
    }
}
