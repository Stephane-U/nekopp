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

//! An audit of the shortcuts, one test per promise.
//!
//! A chord can fail in five places and only one of them is visible: the keymap
//! can bind something no key produces, the parser can read the byte as another
//! key (`Ctrl+H` was read as a Backspace for months), the lookup can land on a
//! different command, the menu can print a chord that does not fire, and the
//! command can turn out to be one this shell has not got. Each of those is a
//! test here, and every one of them reads the real keymap, the real parser and
//! the real menu tree: a stub would only prove the stub works.
//!
//! The three lists below are the decisions this shell makes about its terminal,
//! written down where a test can hold them: which chords a terminal has no byte
//! for at all, which commands answer with a sentence instead of an edit, and
//! which commands a test must not press because they touch the outside world. A
//! chord that moves between those lists is a deliberate act, not a drift.

use nn_core::document::Document;
use nn_shared::action::Action;
use nn_shared::keymap::{Chord, KeyName, Keymap};

use crate::app::App;
use crate::keys::{parse, Erase, Key};
use crate::menus::Menus;
use crate::screen::Grid;
use crate::shortcuts::{chord_of, deliverable};

/// The chords a terminal has no byte for.
///
/// Twenty-seven of the window's seventy-six, and the reason the menu's shortcut
/// column is filled from the keymap rather than from the table: a chord here is
/// blank on the row, because a key that cannot arrive is a promise that cannot
/// be kept. `Ctrl+Shift` and a letter is one byte on the wire, as `Ctrl` alone
/// is; so is `Ctrl` and a digit or a punctuation key, because a control byte
/// only exists for the letters and the six that share their row. An arrow is the
/// exception: its sequence has a field for the modifier, which is why the two
/// caret chords are not in this list and the two that take a caret back are not
/// either.
const UNREACHABLE: &[&str] = &[
    "Ctrl+Shift+S",
    "Ctrl+Shift+Q",
    "Ctrl+Shift+F",
    "Ctrl+Shift+R",
    "Ctrl+Shift+P",
    "Ctrl+Shift+U",
    "Ctrl+Shift+M",
    "Ctrl+Shift+L",
    "Ctrl+Shift+W",
    "Ctrl+Shift+Up",
    "Ctrl+Shift+Down",
    "Ctrl+Shift+Space",
    "Ctrl+Alt+Shift+Space",
    "Ctrl+,",
    "Ctrl++",
    "Ctrl+-",
    "Ctrl+0",
    "Ctrl+[",
    "Ctrl+]",
    "Ctrl+Tab",
    "Ctrl+Alt+Shift+F",
    "Ctrl+Alt+Shift+P",
    "Ctrl+Alt+Shift+V",
    "Ctrl+Alt+Shift+H",
    "Ctrl+Alt+Shift+U",
    "Ctrl+Alt+Shift+Right",
    "Ctrl+Alt+Shift+Left",
];

/// The chords a terminal can send whose command it has not converted yet.
///
/// Every other sendable chord runs its command, and the test below proves it by
/// pressing it. This one is the debt: pressing it says what it is and that the
/// conversion is still to come, which is honest and is not what a reader
/// pressing a key expects. The list is here so the debt cannot grow quietly --
/// a new binding that lands on the sentence fails the audit -- and so the day
/// it is converted, the test says so.
///
/// `Ctrl+Alt+B` is the tab layout, and both other layouts are a strip with more
/// than one row: the striped one this shell draws is the horizontal layout, and
/// wrapping the strip is a frame's work rather than a command's. It is a
/// conversion to write, not a key to doubt. The change history left this list
/// when the panel was ported; the stack it reads was always in the core.
const LATER: &[&str] = &["Ctrl+Alt+B"];

/// The commands a test must not press.
///
/// Every one of them either starts a program, asks the desktop to open
/// something, writes to the file system or ends the process: an audit that ran
/// them would be an audit that ran a command. What is left is the great majority
/// of the tree, and a command landing in this list is the sort of thing a reader
/// should be asked about.
const OUTSIDE: &[Action] = &[
    Action::Exit,
    Action::Run,
    Action::Print,
    Action::PrintNow,
    Action::OpenContainingFolder,
    Action::OpenContainingFolderCmd,
    Action::OpenContainingFolderPowerShell,
    Action::OpenInDefaultViewer,
    Action::OpenInNewInstance,
    Action::MoveToNewInstance,
    Action::MoveToTrash,
    Action::OnlineManual,
    Action::SearchOnInternet,
    Action::Save,
    Action::SaveAs,
    Action::SaveAll,
    Action::SaveCopyAs,
    Action::SaveSession,
];

/// The bytes a terminal writes for `chord`, or `None` when it has none.
///
/// This is the other half of [`deliverable`]: one says whether the chord has a
/// byte string, the other produces one, and a test compares them so the two
/// cannot drift apart either.
fn sent(chord: Chord) -> Option<Vec<u8>> {
    let carries_shift = matches!(chord.key, KeyName::Function(_) | KeyName::Up | KeyName::Down);
    if chord.shift && !carries_shift {
        return None;
    }
    match chord.key {
        KeyName::Char(ch) if ch.is_ascii_alphabetic() => {
            let control = ch as u8 - b'a' + 1;
            match (chord.ctrl, chord.alt) {
                (true, false) => Some(vec![control]),
                (false, true) => Some(vec![0x1b, ch as u8]),
                (true, true) => Some(vec![0x1b, control]),
                _ => None,
            }
        }
        KeyName::Space => match (chord.ctrl, chord.alt) {
            (true, false) => Some(vec![0x00]),
            (true, true) => Some(vec![0x1b, 0x00]),
            _ => None,
        },
        KeyName::PageUp | KeyName::PageDown => match (chord.ctrl, chord.alt) {
            (true, false) => {
                let number = if chord.key == KeyName::PageUp { 5 } else { 6 };
                Some(format!("\x1b[{number};5~").into_bytes())
            }
            _ => None,
        },
        // The arrows, whose modifier is a number after the `1`: `5` for `Ctrl`
        // alone, which is the paragraph pair, `7` for `Ctrl` and `Alt` and `8`
        // with `Shift` on top, which is the pair that grows the carets and the
        // pair that takes them back.
        KeyName::Up | KeyName::Down => {
            let modifier = match (chord.ctrl, chord.shift, chord.alt) {
                (true, false, false) => 5,
                (true, false, true) => 7,
                (true, true, true) => 8,
                _ => return None,
            };
            let arrow = if chord.key == KeyName::Up { 'A' } else { 'B' };
            Some(format!("\x1b[1;{modifier}{arrow}").into_bytes())
        }
        // The two sideways arrows a terminal carries a modifier on: the word
        // part pair, which is `Ctrl+Alt` and nothing else.
        KeyName::Left | KeyName::Right => {
            if !chord.ctrl || !chord.alt || chord.shift {
                return None;
            }
            let arrow = if chord.key == KeyName::Left { 'D' } else { 'C' };
            Some(format!("\x1b[1;7{arrow}").into_bytes())
        }
        KeyName::Function(number) => {
            // The twelve a terminal has a number for, and the two spellings of
            // the first four.
            let code = match number {
                1 => 11,
                2 => 12,
                3 => 13,
                4 => 14,
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => return None,
            };
            let modifier = match (chord.ctrl, chord.shift, chord.alt) {
                (false, false, false) => "",
                (false, true, false) => ";2",
                (true, false, false) => ";5",
                _ => return None,
            };
            Some(format!("\x1b[{code}{modifier}~").into_bytes())
        }
        _ => None,
    }
}

/// The keymap exactly as a fresh installation has it.
fn keymap() -> Keymap {
    Keymap::default()
}

/// An app with nothing in it and the default settings, for pressing a command.
fn app() -> App {
    let mut app = App::with_document(Document::from_text("one two three\n"));
    app.use_default_settings();
    app
}

/// Everything the screen says, as one string.
fn screen(app: &mut App) -> String {
    let mut grid = Grid::new(120, 30);
    app.draw(&mut grid);
    (0..grid.height())
        .map(|row| (0..grid.width()).map(|c| grid.get(row, c).ch).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn every_default_chord_is_one_the_terminal_can_send_or_listed_as_one_it_cannot() {
    let mut unreachable = Vec::new();
    for (chord, action) in keymap().bindings() {
        let sendable = sent(*chord).is_some();
        assert_eq!(
            sendable,
            deliverable(chord, Erase::CtrlH),
            "`{}` for {action:?} disagrees with itself about whether a terminal \\
             can send it",
            chord.render()
        );
        if !sendable {
            unreachable.push(chord.render());
        }
    }
    unreachable.sort();
    let mut listed = UNREACHABLE.to_vec();
    listed.sort();
    assert_eq!(
        unreachable, listed,
        "the chords no terminal can send have changed: a chord added here needs \\
         the menu to leave its column empty, and one taken away needs the row to \\
         print it"
    );
}

#[test]
fn every_chord_a_terminal_can_send_arrives_as_itself() {
    for (chord, action) in keymap().bindings() {
        let Some(bytes) = sent(*chord) else {
            continue;
        };
        let (key, used) = parse(&bytes, Erase::CtrlH).unwrap_or_else(|| {
            panic!("`{}` for {action:?} is not a key: {bytes:02x?}", chord.render())
        });
        assert_eq!(used, bytes.len(), "`{}` read short", chord.render());
        let arrived = chord_of(key).unwrap_or_else(|| {
            panic!("`{}` for {action:?} arrived as {key:?}, which is no chord", chord.render())
        });
        assert_eq!(
            arrived,
            *chord,
            "`{}` for {action:?} arrived as `{}`",
            chord.render(),
            arrived.render()
        );
        assert_eq!(
            keymap().lookup(&arrived),
            Some(*action),
            "`{}` does not run {action:?}",
            chord.render()
        );
    }
}

#[test]
fn the_two_spellings_of_the_first_four_function_keys_agree() {
    // A terminal sends `F1` through `F4` as `ESC O P` on one setting and as
    // `ESC [ 11 ~` on another, and both have to land on the same command.
    for (number, letter) in [(1, b'P'), (2, b'Q'), (3, b'R'), (4, b'S')] {
        let bytes = [0x1b, b'O', letter];
        let (key, used) = parse(&bytes, Erase::CtrlH).expect("a key");
        assert_eq!(used, 3);
        assert_eq!(key, Key::Function(number));
        assert_eq!(
            keymap().lookup(&chord_of(key).expect("a chord")),
            keymap().lookup(&chord_of(Key::Function(number)).expect("a chord"))
        );
    }
}

#[test]
fn every_chord_runs_exactly_one_command_and_every_command_has_one_chord() {
    let keymap = keymap();
    let mut seen = Vec::new();
    for (chord, action) in keymap.bindings() {
        assert!(
            !seen.contains(&chord.render()),
            "`{}` is bound twice",
            chord.render()
        );
        seen.push(chord.render());
        assert_eq!(
            keymap.display(*action),
            chord.render(),
            "{action:?} does not print the chord it is bound to"
        );
    }
    // A command with two chords would lose one on the way through a settings
    // file, which names each command once.
    let mut actions: Vec<Action> = keymap.bindings().iter().map(|(_, a)| *a).collect();
    let before = actions.len();
    actions.sort_by_key(|action| action.name());
    actions.dedup();
    assert_eq!(actions.len(), before, "a command holds two chords");
}

#[test]
fn a_written_keymap_reads_back_as_the_one_that_was_written() {
    let keymap = keymap();
    let mut read = Keymap::default();
    for line in keymap.render().lines() {
        let parts: Vec<&str> = line.split(' ').collect();
        assert_eq!(parts.len(), 3, "`{line}` is not a `key` line");
        let action = Action::from_name(parts[1]).unwrap_or_else(|| panic!("{}", parts[1]));
        assert!(
            read.parse_line(parts[1], parts[2], Action::from_name),
            "`{line}` does not read back"
        );
        assert_eq!(
            keymap.display(action),
            parts[2],
            "{action:?} was written as `{}` and reads as `{}`",
            parts[2],
            keymap.display(action)
        );
    }
    assert_eq!(read.bindings().len(), keymap.bindings().len());
}

#[test]
fn the_menu_prints_a_chord_exactly_where_that_key_exists() {
    let keymap = keymap();
    let mut printed = 0;
    for menu in Menus::new(&keymap, &[], false, &[], &[], &[], &[], &[], Erase::CtrlH).tree() {
        check_rows(&keymap, &menu.items, &mut printed);
    }
    // Every row that has a chord a terminal can send prints it, and the count is
    // the tree's own answer rather than a number to keep in step by hand.
    let expected = offered_actions()
        .iter()
        .filter(|action| {
            let chord = keymap
                .bindings()
                .iter()
                .find(|(_, bound)| bound == *action)
                .map(|(chord, _)| *chord);
            chord.is_some_and(|chord| deliverable(&chord, Erase::CtrlH))
        })
        .count();
    assert_eq!(printed, expected, "the menu prints {printed} of {expected} chords");
}

/// Walks one dropdown, and every submenu under it.
fn check_rows(keymap: &Keymap, items: &[nn_shared::menu::Item], printed: &mut usize) {
    for item in items {
        if !item.children.is_empty() {
            check_rows(keymap, &item.children, printed);
            assert!(
                item.shortcut.is_empty(),
                "a submenu prints a chord: {}",
                item.label
            );
            continue;
        }
        if item.separator {
            continue;
        }
        let expected = keymap.display(item.action);
        if item.shortcut.is_empty() {
            assert!(
                expected.is_empty() || !deliverable(&keymap_chord(keymap, item.action), Erase::CtrlH),
                "{} has the chord `{expected}` and the row leaves it out",
                item.label
            );
            continue;
        }
        *printed += 1;
        assert_eq!(item.shortcut, expected, "{} prints the wrong chord", item.label);
        let chord = Chord::parse(&item.shortcut)
            .unwrap_or_else(|| panic!("{} prints `{}`", item.label, item.shortcut));
        assert_eq!(
            keymap.lookup(&chord),
            Some(item.action),
            "{} prints `{}`, which runs something else",
            item.label,
            item.shortcut
        );
    }
}

/// The chord a command holds, which the row must be printing.
fn keymap_chord(keymap: &Keymap, action: Action) -> Chord {
    keymap
        .bindings()
        .iter()
        .find(|(_, bound)| *bound == action)
        .map(|(chord, _)| *chord)
        .expect("a bound command")
}

#[test]
fn every_command_a_terminal_cannot_reach_by_chord_says_how_to_run_it() {
    let offered = offered_actions();
    let reason = |action: Action| crate::refusal::why(action).is_some();
    for (chord, action) in keymap().bindings() {
        if sent(*chord).is_some() || OUTSIDE.contains(action) {
            continue;
        }
        // One of three: a row runs it, the terminal says in a sentence of its
        // own why it never will, or the row is one of the pressed-by-hand cases
        // above. What none of them may be is a command quietly out of reach --
        // a chord the terminal cannot send and nothing else that names it.
        assert!(
            offered.contains(action) || reason(*action),
            "{action:?} holds a chord a terminal cannot send, and has neither a \
             menu row to run it nor a sentence that refuses it"
        );
    }
}

#[test]
fn every_command_a_terminal_can_reach_by_chord_answers_it() {
    // Every command a chord can reach is pressed here, and some of them write
    // the settings file: the lock is what keeps another test's file from being
    // truncated under it, and the folder is this test's own so the one on the
    // machine is never touched.
    let _guard = crate::SETTINGS_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let previous = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::temp_dir().join(format!("npp-tui-audit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("a folder");
    std::env::set_var("XDG_CONFIG_HOME", &home);
    let outside = OUTSIDE;
    let mut unanswered = Vec::new();
    for (chord, action) in keymap().bindings() {
        if sent(*chord).is_none() || outside.contains(action) {
            continue;
        }
        let mut app = app();
        // The chord goes in as bytes, through the same two functions the loop
        // calls, so this test cannot pass on a key a terminal never sends.
        let bytes = sent(*chord).expect("a sendable chord");
        let (key, _) = parse(&bytes, Erase::CtrlH).expect("a key");
        let arrived = chord_of(key).expect("a chord");
        app.probe(keymap().lookup(&arrived).expect("a command"));
        let drawn = screen(&mut app);
        if drawn.contains("not in the terminal yet") {
            unanswered.push(chord.render());
        }
    }
    unanswered.sort();
    let mut listed: Vec<String> = LATER.iter().map(|text| text.to_string()).collect();
    listed.sort();
    assert_eq!(
        unanswered, listed,
        "the chords whose command is still to come have changed: one added here is \
         a key that says `not yet`, and one taken away needs this list shortened"
    );
    let _ = std::fs::remove_dir_all(&home);
    match previous {
        Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
        None => std::env::remove_var("XDG_CONFIG_HOME"),
    }
}

/// Every command the menu tree offers, at any depth.
fn offered_actions() -> Vec<Action> {
    fn walk(items: &[nn_shared::menu::Item], into: &mut Vec<Action>) {
        for item in items {
            if item.children.is_empty() {
                if !item.separator {
                    into.push(item.action);
                }
            } else {
                walk(&item.children, into);
            }
        }
    }
    let mut out = Vec::new();
    for menu in Menus::new(&keymap(), &[], false, &[], &[], &[], &[], &[], Erase::CtrlH).tree() {
        walk(&menu.items, &mut out);
    }
    out
}
