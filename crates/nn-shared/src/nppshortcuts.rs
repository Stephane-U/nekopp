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
//! The reader is a scanner rather than a parser, for the reason the import is:
//! this subset is a handful of `<ScintKey>` elements with quoted attributes, and
//! a crate of its own for that would be a dependency to keep current. Nothing
//! here fails on bad input -- an entry it cannot make sense of is counted as a
//! shortcut this build does not have, which is the one thing a reader needs
//! told before importing.

use std::path::Path;

use nn_core::xml::{attribute, elements, Element};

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
}

impl Export {
    /// A one-line description of what was written, for the status bar.
    pub fn summary(&self) -> String {
        let mut out = format!(
            "Exported {} shortcut{}",
            self.written,
            if self.written == 1 { "" } else { "s" }
        );
        if self.skipped > 0 {
            out.push_str(&format!(" ({} skipped)", self.skipped));
        }
        out
    }
}

/// Renders `keymap` as a `shortcuts.xml` Notepad++ can read.
///
/// The file is the same shape Notepad++ writes: one `<ScintKey>` per binding
/// inside `<InternalCommands>`, with the three modifier attributes spelled
/// `yes`/`no` and the key as a decimal virtual-key code. `ScintID` is zero
/// throughout because every binding here is a menu command rather than a
/// Scintilla message.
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
/// the same keymap are byte-identical.
pub fn render_shortcuts(keymap: &Keymap) -> Export {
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
            "        <ScintKey ScintID=\"0\" menuCmdID=\"{id}\" Ctrl=\"{}\" Alt=\"{}\" Shift=\"{}\" Key=\"{key}\" />\n",
            yes_no(chord.ctrl),
            yes_no(chord.alt),
            yes_no(chord.shift),
        ));
    }
    text.push_str("    </InternalCommands>\n");
    // Notepad++ reads these three sections unconditionally. Writing them empty
    // keeps the file structurally what it expects, so an export does not look
    // like a truncated file to it.
    text.push_str("    <Macros>\n    </Macros>\n");
    text.push_str("    <UserDefinedCommands>\n    </UserDefinedCommands>\n");
    text.push_str("    <PluginCommands>\n    </PluginCommands>\n");
    text.push_str("</NotepadPlus>\n");

    Export {
        text,
        written: rows.len(),
        skipped,
    }
}

/// Writes `keymap` to `path` as a `shortcuts.xml`, creating the directory.
pub fn write_shortcuts(keymap: &Keymap, path: &Path) -> std::io::Result<Export> {
    let export = render_shortcuts(keymap);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(path, &export.text)?;
    Ok(export)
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
pub fn shortcuts_in(text: &str) -> (Vec<(Action, Chord)>, usize) {
    let mut bindings = Vec::new();
    let mut skipped = 0;
    for element in elements(text, "ScintKey") {
        let Some(chord) = chord_of(&element) else {
            continue;
        };
        let action = attribute(&element, "menuCmdID")
            .and_then(|id| id.parse::<u32>().ok())
            .and_then(command_of);
        match action {
            Some(action) => bindings.push((action, chord)),
            None => skipped += 1,
        }
    }
    (bindings, skipped)
}

/// What checking a `shortcuts.xml` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Check {
    /// How many bindings the file names that this build has.
    pub bindings: usize,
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
        if self.bindings == 0 && self.skipped == 0 {
            return format!("{}: no shortcuts found", path.display());
        }
        format!(
            "{}: {} shortcut(s), {} not recognised",
            path.display(),
            self.bindings,
            self.skipped
        )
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

    #[test]
    fn an_export_names_the_commands_notepad_plus_knows() {
        let mut keymap = Keymap::default();
        keymap.set(Action::Save, chord("Ctrl+Shift+S"));
        let export = render_shortcuts(&keymap);
        assert!(export.text.contains(
            r#"<ScintKey ScintID="0" menuCmdID="41005" Ctrl="yes" Alt="no" Shift="yes" Key="83" />"#
        ));
        assert!(export.text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\" ?>\n"));
        assert!(export.text.contains("<InternalCommands>"));
        assert!(export.text.ends_with("</NotepadPlus>\n"));
    }

    #[test]
    fn an_export_counts_the_commands_notepad_plus_cannot_name() {
        // The split commands and the character panel are this editor's own;
        // Notepad++ has no number for them, so they cannot be written.
        let keymap = Keymap::default();
        let export = render_shortcuts(&keymap);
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
        let export = render_shortcuts(&keymap);

        let (bindings, _) = shortcuts_in(&export.text);
        assert_eq!(bindings.len(), export.written);
        for (action, chord) in &bindings {
            assert_eq!(keymap.lookup(chord), Some(*action), "for {}", action.name());
        }
    }

    #[test]
    fn an_export_is_sorted_by_command_number() {
        let keymap = Keymap::default();
        let export = render_shortcuts(&keymap);
        let ids: Vec<u32> = export
            .text
            .lines()
            .filter_map(|line| line.split("menuCmdID=\"").nth(1))
            .filter_map(|rest| rest.split('"').next())
            .filter_map(|id| id.parse().ok())
            .collect();
        assert_eq!(ids.len(), export.written);
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
    }

    #[test]
    fn two_exports_of_the_same_keymap_are_identical() {
        let keymap = Keymap::default();
        assert_eq!(render_shortcuts(&keymap), render_shortcuts(&keymap));
    }

    #[test]
    fn an_export_summary_says_what_was_written() {
        let export = Export {
            text: String::new(),
            written: 1,
            skipped: 0,
        };
        assert_eq!(export.summary(), "Exported 1 shortcut");
        let export = Export {
            text: String::new(),
            written: 4,
            skipped: 2,
        };
        assert_eq!(export.summary(), "Exported 4 shortcuts (2 skipped)");
    }

    #[test]
    fn an_export_writes_the_file_and_creates_its_directory() {
        let dir = std::env::temp_dir().join(format!(
            "npp-export-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let path = dir.join("nested").join("shortcuts.xml");
        let export = write_shortcuts(&Keymap::default(), &path).expect("writes");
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
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checking_a_file_that_is_not_there_says_which() {
        let said = check(Path::new("/nonexistent/shortcuts.xml")).expect_err("no file");
        assert_eq!(said, "No such file: /nonexistent/shortcuts.xml");
    }
}
