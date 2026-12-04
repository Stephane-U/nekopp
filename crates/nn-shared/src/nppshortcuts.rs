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

//! A Notepad++ `shortcuts.xml`, read and written.
//!
//! Both front-ends offer the same two rows -- write the keymap as a file
//! Notepad++ can read, and check a file before importing it -- so the file's
//! shape and the command numbers live here rather than in either shell. What is
//! left to a shell is the prompt that asks for a path and the line it says
//! afterwards.
//!
//! Two of the file's four sections are filled here: `<InternalCommands>`, which
//! is the keymap, and `<UserDefinedCommands>`, which is the Run menu. Both are
//! written in the spelling the Notepad++ source uses -- `Preferences.cpp`'s
//! `insertCmd` and `insertUserCmd` -- because a file that is nearly the right
//! shape is a file that imports as nothing, without a word to say so.
//!
//! The reader is a scanner rather than a parser, for the reason the import is:
//! this subset is a handful of elements with quoted attributes, and a crate of
//! its own for that would be a dependency to keep current. Nothing here fails on
//! bad input -- an entry it cannot make sense of is counted as a shortcut this
//! build does not have, which is the one thing a reader needs told before
//! importing.

use std::path::Path;

use nn_core::run::{RunCommand, RunList};
use nn_core::xml::{attribute, elements, unescape, Element};

use crate::action::Action;
use crate::keymap::{Chord, KeyName, Keymap};

/// What an export produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    /// The `shortcuts.xml` text.
    pub text: String,
    /// How many bindings were written.
    pub written: usize,
    /// How many were left out because Notepad++ has no number for them.
    pub skipped: usize,
    /// How many saved Run commands were written.
    pub commands: usize,
}

impl Export {
    /// A one-line description of what was written, for the status bar.
    pub fn summary(&self) -> String {
        let mut out = format!("Exported {}", counted(self.written, "shortcut"));
        if self.commands > 0 {
            out.push_str(&format!(" and {}", counted(self.commands, "command")));
        }
        if self.skipped > 0 {
            out.push_str(&format!(" ({} skipped)", self.skipped));
        }
        out
    }
}

/// `count` followed by `word`, pluralised when it is not one.
fn counted(count: usize, word: &str) -> String {
    if count == 1 {
        format!("{count} {word}")
    } else {
        format!("{count} {word}s")
    }
}

/// Renders `keymap` and `runs` as a `shortcuts.xml` Notepad++ can read.
///
/// The file is the same shape Notepad++ writes. `<InternalCommands>` holds one
/// `<Shortcut>` per binding, with the three modifier attributes spelled
/// `yes`/`no` and the key as a decimal virtual-key code, and
/// `<UserDefinedCommands>` holds one `<Command>` per saved Run command -- its
/// chord on the element, its command line as the element's text, and the command
/// line again as the name, because that is what this editor's Run menu labels
/// the row with.
///
/// Two things are left out, and both are counted rather than guessed at. A
/// command Notepad++ has no number for -- anything this editor added, such as
/// the split commands or the character panel -- cannot be named in the file. A
/// key with no virtual-key code, such as `=`, cannot be written as a number.
/// Writing a plausible-looking number for either would export a binding that
/// does something else when it came back.
///
/// The rows are sorted by command number so the file is stable: rebinding a
/// command moves its row rather than appending a second one, and two exports of
/// the same keymap are byte-identical. `<Macros>` stays empty: a recorded macro
/// here is a list of this editor's own edits, and Notepad++'s is a list of
/// Scintilla messages, so writing ours there would be inventing steps it would
/// then run.
pub fn render_shortcuts(keymap: &Keymap, runs: &RunList) -> Export {
    let mut rows: Vec<(u32, Chord)> = Vec::new();
    let mut skipped = 0;
    for (chord, action) in keymap.bindings() {
        match (command_id(*action), chord.key.to_vk()) {
            (Some(id), Some(_)) => rows.push((id, *chord)),
            _ => skipped += 1,
        }
    }
    rows.sort_by_key(|(id, _)| *id);

    let mut text = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>\n");
    text.push_str("<NotepadPlus>\n");
    text.push_str("    <InternalCommands>\n");
    for (id, chord) in &rows {
        // `to_vk` was checked above, so the unwrap cannot fire.
        let key = chord.key.to_vk().unwrap_or(0);
        text.push_str(&format!(
            "        <Shortcut id=\"{id}\" Ctrl=\"{}\" Alt=\"{}\" Shift=\"{}\" Key=\"{key}\" />\n",
            yes_no(chord.ctrl),
            yes_no(chord.alt),
            yes_no(chord.shift),
        ));
    }
    text.push_str("    </InternalCommands>\n");
    text.push_str("    <Macros>\n    </Macros>\n");
    text.push_str("    <UserDefinedCommands>\n");
    for (index, command) in runs.commands().iter().enumerate() {
        let chord = keymap.chord_of(Action::RunSaved(index));
        // A command with no chord keeps `Key="0"`, which is what Notepad++'s own
        // dialog writes for one and what its reader takes as "no shortcut".
        let key = chord.and_then(|chord| chord.key.to_vk()).unwrap_or(0);
        let (ctrl, alt, shift) = match chord {
            Some(chord) => (
                yes_no(chord.ctrl),
                yes_no(chord.alt),
                yes_no(chord.shift),
            ),
            None => ("no", "no", "no"),
        };
        let line = escape(&command.command);
        text.push_str(&format!(
            "        <Command name=\"{line}\" Ctrl=\"{ctrl}\" Alt=\"{alt}\" Shift=\"{shift}\" Key=\"{key}\">{line}</Command>\n",
        ));
    }
    text.push_str("    </UserDefinedCommands>\n");
    // A plugin's rows are not menu command numbers, so they cannot go in
    // `<InternalCommands>`. Notepad++ keeps them here: one `<PluginCmd>` per
    // binding, the command's own name on the element and `<module>::<command>` as
    // its text, which is the pair the plugin host knows a row by.
    text.push_str("    <PluginCommands>\n");
    for row in keymap.plugin_bindings() {
        let key = row.chord.key.to_vk().unwrap_or(0);
        text.push_str(&format!(
            "        <PluginCmd name=\"{}\" Ctrl=\"{}\" Alt=\"{}\" Shift=\"{}\" Key=\"{key}\">{}::{}</PluginCmd>\n",
            escape(&row.command),
            yes_no(row.chord.ctrl),
            yes_no(row.chord.alt),
            yes_no(row.chord.shift),
            escape(&row.module),
            escape(&row.command),
        ));
    }
    text.push_str("    </PluginCommands>\n");
    text.push_str("</NotepadPlus>\n");

    Export {
        text,
        written: rows.len(),
        skipped,
        commands: runs.len(),
    }
}

/// Writes `keymap` and `runs` to `path` as a `shortcuts.xml`, creating the
/// directory.
pub fn write_shortcuts(
    keymap: &Keymap,
    runs: &RunList,
    path: &Path,
) -> std::io::Result<Export> {
    let export = render_shortcuts(keymap, runs);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(path, &export.text)?;
    Ok(export)
}

/// `text` with the four characters that would end an attribute or start an
/// entity replaced, and nothing else.
///
/// `nn_core::xml`'s version escapes the apostrophe too, which is right for a
/// file whose values may be single-quoted and wrong here: every attribute in
/// this file is double-quoted, and a shell one-liner is full of apostrophes, so
/// escaping them would fill the file with `&apos;` that Notepad++ shows as
/// itself in a menu.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

/// The chord a `ScintKey` element describes.
fn chord_of(element: &Element) -> Option<Chord> {
    let code = attribute(element, "Key")?.parse::<u32>().ok()?;
    Some(Chord {
        ctrl: yes(element, "Ctrl"),
        shift: yes(element, "Shift"),
        alt: yes(element, "Alt"),
        key: KeyName::from_vk(code)?,
    })
}

/// Whether a `yes`/`no` attribute is set.
fn yes(element: &Element, name: &str) -> bool {
    attribute(element, name).is_some_and(|value| value.eq_ignore_ascii_case("yes"))
}

/// `yes` or `no`, the way Notepad++ spells a boolean attribute.
fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

/// The Notepad++ command numbers this editor can honour, paired with the
/// command each names.
///
/// The numbers mirror `menuCmdID.h` in the Notepad++ source. Only the ranges
/// this editor can honour are listed -- File, Edit, Search, Macro and Settings.
/// The View, Format and Language ranges are left out rather than guessed at: a
/// wrong number would silently bind a chord to the wrong command, which is
/// worse than not importing it.
///
/// One table rather than two `match` arms, because the import and the export
/// have to agree. Two arms would drift the first time a command was added to
/// one of them, and the symptom -- a shortcut that survives an export but not
/// the import back -- is invisible until someone tries it.
const COMMANDS: &[(u32, Action)] = &[
    // File
    (41001, Action::New),
    (41002, Action::Open),
    (41003, Action::CloseTab),
    (41005, Action::Save),
    (41007, Action::SaveAs),
    (41012, Action::Exit),
    // Edit
    (42001, Action::Undo),
    (42002, Action::Redo),
    (42003, Action::Cut),
    (42004, Action::Copy),
    (42005, Action::Paste),
    (42007, Action::SelectAll),
    // Search
    (43001, Action::Find),
    (43002, Action::FindNext),
    (43003, Action::FindPrev),
    (43004, Action::Replace),
    (43005, Action::GotoLine),
    (43006, Action::FindInFiles),
    // Macro
    (47001, Action::ToggleRecording),
    (47003, Action::PlayMacro),
    // Settings
    (49001, Action::Preferences),
];

/// The command a Notepad++ `menuCmdID` names, for the commands this editor has.
fn command_of(id: u32) -> Option<Action> {
    COMMANDS
        .iter()
        .find(|(number, _)| *number == id)
        .map(|(_, action)| *action)
}

/// The `menuCmdID` that names `action`, for the commands Notepad++ has.
fn command_id(action: Action) -> Option<u32> {
    COMMANDS
        .iter()
        .find(|(_, named)| *named == action)
        .map(|(number, _)| *number)
}

/// The bindings a `shortcuts.xml` text names, and how many it names that this
/// build does not have.
///
/// The count is the point of reading the file at all: a shortcut naming a
/// command this build has no number for is the one thing that would disappear
/// without a word.
///
/// Two spellings are read. Notepad++ names a menu command `<Shortcut id="...">`
/// under `<InternalCommands>`, and a Scintilla message `<ScintKey
/// menuCmdID="...">` under `<ScintillaKeys>`; the first is what its own files
/// carry and the second is what this editor's export wrote until it was fixed,
/// so a file from either is still read.
pub fn shortcuts_in(text: &str) -> (Vec<(Action, Chord)>, usize) {
    let mut bindings = Vec::new();
    let mut skipped = 0;
    for (tag, id_attribute) in [("Shortcut", "id"), ("ScintKey", "menuCmdID")] {
        for element in elements(text, tag) {
            let Some(chord) = chord_of(&element) else {
                continue;
            };
            let action = attribute(&element, id_attribute)
                .and_then(|id| id.parse::<u32>().ok())
                .and_then(command_of);
            match action {
                Some(action) => bindings.push((action, chord)),
                None => skipped += 1,
            }
        }
    }
    (bindings, skipped)
}

/// The saved Run commands a `shortcuts.xml` names, with the chord each one
/// carries.
///
/// A `<Command>` is one row of Notepad++'s Run menu: the element's text is the
/// command line and the attributes are the chord. The `name` attribute is read
/// past rather than kept, because this editor labels a saved command with the
/// command itself -- a name would be a second thing to invent and keep in sync
/// -- and the command line is the half that cannot be recovered from anything
/// else.
///
/// `save_first` comes back on, which is this editor's default. Notepad++ keeps
/// no such flag in this file, so there is nothing to read it from, and running a
/// stale file is the failure worth avoiding.
pub fn commands_in(text: &str) -> Vec<(RunCommand, Option<Chord>)> {
    let mut out = Vec::new();
    for element in elements(text, "Command") {
        let body = unescape(element.body);
        let command = body.trim();
        if command.is_empty() {
            continue;
        }
        out.push((RunCommand::new(command), chord_of(&element)));
    }
    out
}

/// The plugin bindings a `shortcuts.xml` names, with the chord each one carries.
///
/// The element's text is `module::command`, which is what Notepad++ writes and
/// what its own reader takes apart again. A row whose text has no `::`, or whose
/// chord has no virtual-key code, is skipped rather than guessed: a binding put
/// on the wrong command runs the wrong thing.
pub fn plugin_commands_in(text: &str) -> Vec<(String, String, Chord)> {
    let mut out = Vec::new();
    for element in elements(text, "PluginCmd") {
        let Some(chord) = chord_of(&element) else {
            continue;
        };
        let body = unescape(element.body);
        let Some((module, command)) = body.trim().split_once("::") else {
            continue;
        };
        let (module, command) = (module.trim(), command.trim());
        if module.is_empty() || command.is_empty() {
            continue;
        }
        out.push((module.to_string(), command.to_string(), chord));
    }
    out
}

/// What checking a `shortcuts.xml` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Check {
    /// How many bindings the file names that this build has.
    pub bindings: usize,
    /// How many saved Run commands the file names.
    pub commands: usize,
    /// How many it names that this build does not have.
    pub skipped: usize,
}

impl Check {
    /// A one-line description of the file, for a status line.
    ///
    /// The sentences are here rather than in each shell, because the two
    /// front-ends run the same row and a reader who has used both should not
    /// have to notice the words differ.
    pub fn summary(&self, path: &Path) -> String {
        if self.bindings == 0 && self.skipped == 0 && self.commands == 0 {
            return format!("{}: no shortcuts found", path.display());
        }
        let mut said = format!(
            "{}: {} shortcut(s), {} not recognised",
            path.display(),
            self.bindings,
            self.skipped
        );
        if self.commands > 0 {
            said.push_str(&format!(", {} run command(s)", self.commands));
        }
        said
    }
}

/// Checks the `shortcuts.xml` at `path`, reporting what it holds.
///
/// A file that is not there is the one thing worth refusing rather than
/// counting, so it comes back as the sentence a reader needs.
pub fn check(path: &Path) -> Result<Check, String> {
    if !path.is_file() {
        return Err(format!("No such file: {}", path.display()));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
    let (bindings, skipped) = shortcuts_in(&text);
    Ok(Check {
        bindings: bindings.len(),
        commands: commands_in(&text).len(),
        skipped,
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    const SHORTCUTS: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<NotepadPlus>
    <InternalCommands>
        <ScintillaKeys>
            <ScintKey ScintID="0" menuCmdID="41005" Ctrl="yes" Alt="no" Shift="no" Key="83" />
            <ScintKey ScintID="0" menuCmdID="43001" Ctrl="yes" Alt="no" Shift="no" Key="70" />
            <ScintKey ScintID="0" menuCmdID="99999" Ctrl="yes" Alt="no" Shift="no" Key="70" />
            <ScintKey ScintID="0" menuCmdID="41002" Ctrl="yes" Alt="yes" Shift="no" Key="79" />
        </ScintillaKeys>
    </InternalCommands>
</NotepadPlus>
"#;

    fn chord(text: &str) -> Chord {
        Chord::parse(text).expect("chord parses")
    }

    #[test]
    fn a_shortcut_becomes_a_chord() {
        let (bindings, _) = shortcuts_in(SHORTCUTS);
        assert_eq!(bindings[0], (Action::Save, chord("Ctrl+S")));
        assert_eq!(bindings[1], (Action::Find, chord("Ctrl+F")));
    }

    #[test]
    fn alt_is_read_as_well_as_ctrl() {
        let (bindings, _) = shortcuts_in(SHORTCUTS);
        assert_eq!(bindings[2], (Action::Open, chord("Ctrl+Alt+O")));
    }

    #[test]
    fn a_command_this_build_does_not_have_is_counted_not_bound() {
        let (bindings, skipped) = shortcuts_in(SHORTCUTS);
        assert_eq!(skipped, 1);
        assert_eq!(bindings.len(), 3);
    }

    #[test]
    fn a_key_outside_the_known_codes_is_skipped() {
        let (bindings, skipped) = shortcuts_in(
            r#"<ScintKey menuCmdID="41005" Ctrl="yes" Alt="no" Shift="no" Key="255" />"#,
        );
        assert!(bindings.is_empty());
        assert_eq!(skipped, 0);
    }

    #[test]
    fn every_command_in_the_table_is_bindable() {
        for id in 41000..50000 {
            if let Some(action) = command_of(id) {
                assert!(
                    Action::BINDABLE.contains(&action),
                    "{id} maps to {} which the shortcut editor does not offer",
                    action.name()
                );
            }
        }
    }

    #[test]
    fn no_two_command_ids_name_the_same_command() {
        let mut seen: Vec<Action> = Vec::new();
        for id in 41000..50000 {
            if let Some(action) = command_of(id) {
                assert!(!seen.contains(&action), "{} twice", action.name());
                seen.push(action);
            }
        }
    }

    #[test]
    fn every_command_number_reads_back_as_the_command_it_names() {
        for (id, action) in COMMANDS {
            assert_eq!(command_of(*id), Some(*action));
            assert_eq!(command_id(*action), Some(*id));
        }
    }

    fn keymap_with_save() -> Keymap {
        let mut keymap = Keymap::default();
        keymap.set(Action::Save, chord("Ctrl+Shift+S"));
        keymap
    }

    #[test]
    fn an_export_names_the_commands_notepad_plus_knows() {
        let export = render_shortcuts(&keymap_with_save(), &RunList::default());
        // Notepad++ reads `<InternalCommands><Shortcut id="...">`; a `ScintKey`
        // element there is a Scintilla message and is skipped in silence, which
        // is what this export used to write.
        assert!(export.text.contains(
            r#"<Shortcut id="41005" Ctrl="yes" Alt="no" Shift="yes" Key="83" />"#
        ));
        assert!(!export.text.contains("ScintKey"), "{}", export.text);
        assert!(export.text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>\n"));
        assert!(export.text.contains("<InternalCommands>"));
        assert!(export.text.ends_with("</NotepadPlus>\n"));
    }

    #[test]
    fn a_saved_run_command_is_exported_with_its_chord_and_its_line() {
        let mut runs = RunList::default();
        runs.add(RunCommand::new("cargo build --release"));
        runs.add(RunCommand::new("printf '%s' \"$(FILE_NAME)\""));
        let mut keymap = Keymap::default();
        keymap.set(Action::RunSaved(1), chord("Ctrl+Alt+7"));
        let export = render_shortcuts(&keymap, &runs);
        assert_eq!(export.commands, 2);
        // The chord sits on the command's own element, `Key="0"` means none, and
        // the body is the command line with the four characters that would end
        // an attribute escaped -- the apostrophes left alone.
        assert!(export.text.contains(concat!(
            r#"<Command name="cargo build --release" Ctrl="no" Alt="no" Shift="no" Key="0">"#,
            "cargo build --release</Command>",
        )), "{}", export.text);
        assert!(export.text.contains(concat!(
            r#"<Command name="printf '%s' &quot;$(FILE_NAME)&quot;" Ctrl="yes" Alt="yes" Shift="no" Key="55">"#,
            "printf '%s' &quot;$(FILE_NAME)&quot;</Command>",
        )), "{}", export.text);
        assert!(export.summary().contains("2 commands"), "{}", export.summary());
    }

    #[test]
    fn an_exported_run_command_reads_back_as_the_same_row() {
        let mut runs = RunList::default();
        runs.add(RunCommand::new("sed -i 's/a<b>/&amp;/g' $(FULL_CURRENT_PATH)"));
        let mut keymap = Keymap::default();
        keymap.set(Action::RunSaved(0), chord("Ctrl+Alt+8"));
        let export = render_shortcuts(&keymap, &runs);
        let read = commands_in(&export.text);
        assert_eq!(read.len(), 1);
        let (command, read_chord) = read[0].clone();
        // The line comes back byte for byte, entities and all, and the chord
        // comes back as the one that was bound.
        assert_eq!(command.command, runs.commands()[0].command);
        assert_eq!(read_chord, Some(chord("Ctrl+Alt+8")));
    }

    #[test]
    fn a_plugin_chord_is_written_into_plugin_commands_and_reads_back() {
        let mut keymap = Keymap::default();
        keymap.set_plugin("ConTeXt", "Show outline", chord("Ctrl+Alt+P"));
        keymap.set_plugin("NppExport", "Copy RTF", chord("Ctrl+Alt+R"));
        let export = render_shortcuts(&keymap, &RunList::default());
        // The element's text is `module::command`, which is the pair a plugin
        // host knows a row by; the name attribute is the row's own label.
        assert!(export.text.contains(concat!(
            r#"<PluginCmd name="Show outline" Ctrl="yes" Alt="yes" Shift="no" Key="80">"#,
            "ConTeXt::Show outline</PluginCmd>",
        )), "{}", export.text);
        let read = plugin_commands_in(&export.text);
        assert_eq!(read.len(), 2);
        assert_eq!(
            read[0],
            (
                "ConTeXt".to_string(),
                "Show outline".to_string(),
                chord("Ctrl+Alt+P")
            )
        );
        assert_eq!(
            read[1],
            (
                "NppExport".to_string(),
                "Copy RTF".to_string(),
                chord("Ctrl+Alt+R")
            )
        );
    }

    #[test]
    fn a_plugin_row_without_a_name_or_a_chord_is_skipped() {
        let text = concat!(
            "<NotepadPlus><PluginCommands>\n",
            r#"<PluginCmd name="A" Ctrl="yes" Alt="no" Shift="no" Key="0">Mod::Cmd</PluginCmd>"#,
            "\n",
            r#"<PluginCmd name="B" Ctrl="yes" Alt="no" Shift="no" Key="80">NoSeparator</PluginCmd>"#,
            "\n",
            r#"<PluginCmd name="C" Ctrl="yes" Alt="no" Shift="no" Key="81">::Cmd</PluginCmd>"#,
            "\n",
            "</PluginCommands></NotepadPlus>",
        );
        // No virtual-key code, no `::`, or an empty half: each would put a
        // binding on the wrong command, so none of them is guessed.
        assert!(plugin_commands_in(text).is_empty());
    }

    #[test]
    fn a_command_with_no_chord_reads_back_without_one() {
        let mut runs = RunList::default();
        runs.add(RunCommand::new("make"));
        let export = render_shortcuts(&Keymap::default(), &runs);
        let read = commands_in(&export.text);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].1, None);
    }

    #[test]
    fn a_notepad_plus_command_file_brings_its_rows_in() {
        let text = concat!(
            "<NotepadPlus><UserDefinedCommands>\n",
            r#"<Command name="Get PHP help" Ctrl="no" Alt="yes" Shift="yes" Key="112">http://www.php.net/$(CURRENT_WORD)</Command>"#,
            "\n",
            r#"<Command name="empty" Ctrl="no" Alt="no" Shift="no" Key="0">  </Command>"#,
            "\n",
            "</UserDefinedCommands></NotepadPlus>",
        );
        let read = commands_in(text);
        // The blank one is not a row: it would be a menu item that runs nothing.
        assert_eq!(read.len(), 1);
        assert_eq!(
            read[0].0.command,
            "http://www.php.net/$(CURRENT_WORD)"
        );
        assert_eq!(read[0].1, Some(chord("Alt+Shift+F1")));
        // A command read from a file saves first, because the file has no such
        // flag and a stale file is the failure worth avoiding.
        assert!(read[0].0.save_first);
    }

    #[test]
    fn an_export_counts_the_commands_notepad_plus_cannot_name() {
        // The split commands and the character panel are this editor's own;
        // Notepad++ has no number for them, so they cannot be written.
        let keymap = Keymap::default();
        let export = render_shortcuts(&keymap, &RunList::default());
        assert_eq!(export.written + export.skipped, keymap.bindings().len());
        assert!(export.skipped > 0);
        assert!(!export.text.contains("SplitVertical"));
    }

    #[test]
    fn an_export_round_trips_through_the_reader() {
        // The property that matters: what is written reads back as the same
        // bindings. Anything else is a file that looks right and is not.
        let mut keymap = Keymap::default();
        keymap.set(Action::Save, chord("Ctrl+Shift+S"));
        keymap.set(Action::Find, chord("Ctrl+Alt+F"));
        let export = render_shortcuts(&keymap, &RunList::default());

        let (bindings, _) = shortcuts_in(&export.text);
        assert_eq!(bindings.len(), export.written);
        for (action, chord) in &bindings {
            assert_eq!(keymap.lookup(chord), Some(*action), "for {}", action.name());
        }
    }

    #[test]
    fn an_export_is_sorted_by_command_number() {
        let keymap = Keymap::default();
        let export = render_shortcuts(&keymap, &RunList::default());
        let ids: Vec<u32> = export
            .text
            .lines()
            .filter(|line| line.trim_start().starts_with("<Shortcut id=\""))
            .filter_map(|line| line.split("id=\"").nth(1))
            .filter_map(|rest| rest.split('"').next())
            .filter_map(|id| id.parse().ok())
            .collect();
        assert_eq!(ids.len(), export.written);
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
    }

    #[test]
    fn two_exports_of_the_same_keymap_are_identical() {
        let keymap = Keymap::default();
        let runs = RunList::default();
        assert_eq!(
            render_shortcuts(&keymap, &runs),
            render_shortcuts(&keymap, &runs)
        );
    }

    #[test]
    fn an_export_summary_says_what_was_written() {
        let export = Export {
            text: String::new(),
            written: 1,
            skipped: 0,
            commands: 0,
        };
        assert_eq!(export.summary(), "Exported 1 shortcut");
        let export = Export {
            text: String::new(),
            written: 4,
            skipped: 2,
            commands: 0,
        };
        assert_eq!(export.summary(), "Exported 4 shortcuts (2 skipped)");
        // A file with a Run menu in it says so, and counts it in the same
        // sentence rather than a second one.
        let export = Export {
            text: String::new(),
            written: 4,
            skipped: 2,
            commands: 1,
        };
        assert_eq!(
            export.summary(),
            "Exported 4 shortcuts and 1 command (2 skipped)"
        );
    }

    #[test]
    fn an_export_writes_the_file_and_creates_its_directory() {
        let dir = std::env::temp_dir().join(format!(
            "npp-export-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let path = dir.join("nested").join("shortcuts.xml");
        let export = write_shortcuts(&Keymap::default(), &RunList::default(), &path).expect("writes");
        let text = std::fs::read_to_string(&path).expect("reads back");
        assert_eq!(text, export.text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checking_a_file_counts_what_it_names_and_what_it_does_not() {
        let dir = std::env::temp_dir().join(format!(
            "npp-check-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("shortcuts.xml");
        std::fs::write(&path, SHORTCUTS).expect("writes");
        let checked = check(&path).expect("a file that is there");
        assert_eq!(
            checked,
            Check {
                bindings: 3,
                commands: 0,
                skipped: 1
            }
        );
        // The sentence names the file, the count and the ones this build cannot
        // honour, which is what the row exists to say.
        let said = checked.summary(&path);
        assert!(said.ends_with(": 3 shortcut(s), 1 not recognised"), "{said}");
        assert!(said.starts_with(&path.display().to_string()), "{said}");
        // A file with nothing this build knows says so rather than counting zero
        // of zero.
        let empty = dir.join("empty.xml");
        std::fs::write(&empty, "<NotepadPlus></NotepadPlus>").expect("writes");
        let checked = check(&empty).expect("a file that is there");
        assert!(checked.summary(&empty).ends_with(": no shortcuts found"));
        // A file that holds only Run commands is a file worth checking, so its
        // sentence names them instead of saying there is nothing in it.
        let with_commands = dir.join("commands.xml");
        std::fs::write(
            &with_commands,
            concat!(
                "<NotepadPlus><UserDefinedCommands>",
                r#"<Command name="make" Ctrl="no" Alt="no" Shift="no" Key="0">make</Command>"#,
                "</UserDefinedCommands></NotepadPlus>",
            ),
        )
        .expect("writes");
        let checked = check(&with_commands).expect("a file that is there");
        assert_eq!(checked.commands, 1);
        assert!(
            checked
                .summary(&with_commands)
                .ends_with(": 0 shortcut(s), 0 not recognised, 1 run command(s)"),
            "{}",
            checked.summary(&with_commands)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checking_a_file_that_is_not_there_says_which() {
        let said = check(Path::new("/nonexistent/shortcuts.xml")).expect_err("no file");
        assert_eq!(said, "No such file: /nonexistent/shortcuts.xml");
    }
}
