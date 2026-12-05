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

//! Macro recording.
//!
//! Notepad++ records keystrokes and replays them. This records the *editor calls*
//! those keystrokes produce, which is the same thing with the ambiguity removed:
//! a recorded `Insert("a")` means "insert an a at every caret", not "press the
//! key labelled A", so a macro recorded on a US layout replays correctly on an
//! AZERTY one.
//!
//! Replay goes through the same `Editor` methods the keyboard does, so a macro
//! cannot do anything a person could not, and it inherits every guarantee those
//! methods make — undo grouping, caret clamping, selection normalisation.
//!
//! Not every menu row is one of those calls. `Search > Find` opens a box the
//! keyboard cannot type into a recording, `View > Dock Panels` moves a band, and
//! `Macro > Play` is a row a recording must not re-enter. Those are kept as
//! [`Step::Command`], a name rather than a number, and replaying one is the
//! front-end's to do: [`Macro::play_with`] takes the callback that runs it, and
//! [`Macro::play`] -- which has none -- leaves such a step alone.

use crate::editor::{Editor, Motion};
use crate::search::{Search, SearchMode, SearchOptions};

/// The most times a recording is played, for "Run a Macro Multiple Times".
///
/// A cap rather than a warning: a macro that types a character and is played a
/// million times would freeze a front-end with no way to stop it, and a number
/// that large is a typo rather than an intention. It lives here rather than in
/// either front-end because both ask the same question and the same answer
/// keeps a macro recorded in one from freezing the other.
pub const MAX_REPEAT: usize = 1000;

/// How many times a macro is played, as the count prompt answers it.
///
/// Two answers and not one: a number is a number of times, and the words for
/// "as many as it takes" are the other thing the reference's dialog offers --
/// run the macro again and again until the document stops changing, which is how
/// a person moves a block to the end of a file without counting lines first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    /// That many times, between one and [`MAX_REPEAT`].
    Times(usize),
    /// Until an iteration changes nothing, and at most [`MAX_REPEAT`] times, so
    /// a macro that never settles still ends.
    UntilItStops,
}

impl Repeat {
    /// What an answer to the count prompt means, or `None` when it is neither.
    ///
    /// The words are the ones a person types: `all`, `until`, `end` and `*`. A
    /// number is clamped rather than refused -- a prompt is typed by hand, and a
    /// thousand-and-one is a typo, not a plan -- and nought is refused, because
    /// playing a macro nought times is a press that did nothing and said it had.
    pub fn parse(text: &str) -> Option<Repeat> {
        let text = text.trim();
        match text.to_ascii_lowercase().as_str() {
            "all" | "until" | "end" | "*" => return Some(Repeat::UntilItStops),
            _ => {}
        }
        text.parse::<usize>()
            .ok()
            .filter(|&times| times > 0)
            .map(|times| Repeat::Times(times.min(MAX_REPEAT)))
    }

    /// The most iterations to run, whatever happens.
    pub fn limit(self) -> usize {
        match self {
            Repeat::Times(times) => times,
            Repeat::UntilItStops => MAX_REPEAT,
        }
    }
}

/// Which macro an answer to the "which one" prompt names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// The recording in memory: the macro just made.
    Recording,
    /// The `index`th saved macro, counted from zero because
    /// [`SavedMacros::get`] takes an index; the prompt counts from one.
    Saved(usize),
}

impl Which {
    /// What an answer to "which macro" means, or `None` when it names none.
    ///
    /// `0` and an empty answer are the recording, because that is the macro a
    /// user has just made and the one the old command played; `1` upwards are
    /// the saved ones, counted from one because a menu row says `Macro 1`. A
    /// number past the last one is refused rather than rounded, and so is a
    /// word: the two front-ends word that refusal the same way because they both
    /// ask this function first.
    pub fn parse(text: &str, saved: usize) -> Option<Which> {
        let text = text.trim();
        if text.is_empty() {
            return Some(Which::Recording);
        }
        let number = text.parse::<usize>().ok()?;
        match number {
            0 => Some(Which::Recording),
            number if number <= saved => Some(Which::Saved(number - 1)),
            _ => None,
        }
    }
}

/// A find, as a recording keeps it: what to look for, and how.
///
/// The pattern is a value rather than a borrow of the search box because the
/// box is gone by the time a macro plays; and it is stored uncompiled, because
/// a pattern that no longer compiles -- an `Extended` reading of a text that
/// gained a stray backslash, say -- is a step that does nothing rather than a
/// macro that fails to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Find {
    /// The pattern as it was typed.
    pub pattern: String,
    /// Case, whole word, how the pattern is read, and `.` across lines.
    pub options: SearchOptions,
    /// Whether the search wraps at the ends of the document.
    ///
    /// Recorded because the two search boxes have the option and a macro that
    /// jumped to the top of the document after finding nothing at the bottom
    /// would be doing what the recording was told not to.
    pub wrap: bool,
    /// Whether this is Find Previous rather than Find Next.
    pub backwards: bool,
}

/// One recorded editor call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Insert this text at every caret.
    Insert(String),
    /// Replace the character under the caret with this one.
    ///
    /// Distinct from `Insert` because overwrite mode is a mode: a macro
    /// recorded while it was on has to replay the same way, or the recording
    /// is a lie about what happened.
    Overwrite(char),
    /// Delete the character before the caret.
    Backspace,
    /// Delete the character after the caret.
    Delete,
    /// Delete every selection.
    DeleteSelection,
    /// Move the caret, optionally extending the selection.
    Move(Motion, bool),
    /// Select the next or previous match of a pattern, as Find Next does.
    ///
    /// The pattern is kept rather than the range it landed on: a macro plays
    /// against a document its own earlier steps have moved text about, so an
    /// offset recorded at the time would point at whatever came to stand there.
    Find(Find),
    /// Select the whole document.
    SelectAll,
    /// Undo one step.
    Undo,
    /// Redo one step.
    Redo,
    /// A menu command, by the name the menu's own vocabulary gives it.
    ///
    /// The name is the front-end's, not this crate's: `nn_shared::action`'s
    /// `Action::name` writes `save`, `select_all`, `play_saved_macro_1`, and
    /// `from_name` reads them back. Core carries the string and never
    /// interprets it, because a macro recorded today has to replay in a build
    /// whose action list has grown, and a number would be a promise about that
    /// list rather than a name for a row.
    ///
    /// Replaying one is the front-end's work -- see [`Macro::play_with`] -- so a
    /// caller that replays through [`Macro::play`] gets every other step and
    /// this one does nothing.
    Command(String),
}

impl Step {
    /// The token this step is written as in a settings file.
    ///
    /// One token per step, so a macro is one line: `insert:hi;move:line-end:0`.
    /// A token never contains a semicolon or a line break of its own -- the text
    /// of an `Insert` is escaped -- because the settings file is read a line at a
    /// time and a recording can type both.
    pub fn token(&self) -> String {
        match self {
            Step::Insert(text) => format!("insert:{}", escape(text)),
            Step::Overwrite(c) => format!("overwrite:{}", escape(&c.to_string())),
            Step::Backspace => "backspace".to_string(),
            Step::Delete => "delete".to_string(),
            Step::DeleteSelection => "delete-selection".to_string(),
            Step::Move(motion, extend) => {
                format!("move:{}:{}", motion_token(*motion), u8::from(*extend))
            }
            Step::SelectAll => "select-all".to_string(),
            Step::Undo => "undo".to_string(),
            Step::Redo => "redo".to_string(),
            // `command:<name>`, with the name escaped like any other text a
            // token carries. A name is a bare word in practice -- `save`,
            // `play_saved_macro_3` -- and the escape is there for the day one is
            // not.
            Step::Command(name) => format!("command:{}", escape(name)),
            Step::Find(find) => {
                // `find:<flags>:<pattern>`, with the flags in one fixed order so
                // that two recordings of the same search are the same token and
                // a saved macro list does not grow rows that differ by spelling.
                let mut flags = String::from(if find.backwards { "b" } else { "f" });
                if find.options.case_sensitive {
                    flags.push('c');
                }
                if find.options.whole_word {
                    flags.push('w');
                }
                if find.options.dot_matches_newline {
                    flags.push('n');
                }
                match find.options.mode {
                    SearchMode::Normal => {}
                    SearchMode::Extended => flags.push('x'),
                    SearchMode::Regex => flags.push('e'),
                }
                if !find.wrap {
                    flags.push('o');
                }
                format!("find:{flags}:{}", escape(&find.pattern))
            }
        }
    }

    /// The step a token stands for, or `None` when it names nothing here.
    ///
    /// A token this build does not know is dropped rather than guessed at: a
    /// settings file written by a newer release should lose the steps this one
    /// cannot replay, not replay them as something else.
    pub fn from_token(token: &str) -> Option<Step> {
        match token {
            "backspace" => return Some(Step::Backspace),
            "delete" => return Some(Step::Delete),
            "delete-selection" => return Some(Step::DeleteSelection),
            "select-all" => return Some(Step::SelectAll),
            "undo" => return Some(Step::Undo),
            "redo" => return Some(Step::Redo),
            _ => {}
        }
        let (kind, rest) = token.split_once(':')?;
        match kind {
            "insert" => Some(Step::Insert(unescape(rest))),
            // A name is kept as written rather than matched against a list: the
            // list is the front-end's, and a recording that dropped the row of a
            // command this build has not got would lose it for a newer one.
            "command" => Some(Step::Command(unescape(rest))),
            "overwrite" => {
                let text = unescape(rest);
                let mut chars = text.chars();
                let c = chars.next()?;
                // A second character would mean the token was written wrong, and
                // an overwrite of two characters is not a step this editor has.
                chars.next().is_none().then_some(Step::Overwrite(c))
            }
            "move" => {
                let (motion, extend) = rest.rsplit_once(':')?;
                let motion = motion_from(motion)?;
                let extend = match extend {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                };
                Some(Step::Move(motion, extend))
            }
            "find" => {
                let (flags, pattern) = rest.split_once(':')?;
                let mut direction = None;
                let mut options = SearchOptions::default();
                let mut wrap = true;
                for flag in flags.chars() {
                    match flag {
                        // A direction has to be said once, and one of the two:
                        // a step that goes nowhere is a token written wrong.
                        'f' if direction.is_none() => direction = Some(false),
                        'b' if direction.is_none() => direction = Some(true),
                        'c' => options.case_sensitive = true,
                        'w' => options.whole_word = true,
                        'n' => options.dot_matches_newline = true,
                        'o' => wrap = false,
                        // One reading of the pattern at a time, so a token with
                        // two is refused rather than replayed as whichever came
                        // first in the enum.
                        'x' if options.mode == SearchMode::Normal => {
                            options.mode = SearchMode::Extended;
                        }
                        'e' if options.mode == SearchMode::Normal => {
                            options.mode = SearchMode::Regex;
                        }
                        _ => return None,
                    }
                }
                Some(Step::Find(Find {
                    pattern: unescape(pattern),
                    options,
                    wrap,
                    backwards: direction?,
                }))
            }
            _ => None,
        }
    }
}

/// The token for a motion, which is the key name the API already uses.
fn motion_token(motion: Motion) -> &'static str {
    match motion {
        Motion::CharLeft => "char-left",
        Motion::CharRight => "char-right",
        Motion::LineUp => "line-up",
        Motion::LineDown => "line-down",
        Motion::WordLeft => "word-left",
        Motion::WordRight => "word-right",
        Motion::LineStart => "line-start",
        Motion::LineEnd => "line-end",
        Motion::DocStart => "doc-start",
        Motion::DocEnd => "doc-end",
        Motion::PageUp => "page-up",
        Motion::PageDown => "page-down",
    }
}

/// The motion a token names, or `None`.
fn motion_from(token: &str) -> Option<Motion> {
    let motion = match token {
        "char-left" => Motion::CharLeft,
        "char-right" => Motion::CharRight,
        "line-up" => Motion::LineUp,
        "line-down" => Motion::LineDown,
        "word-left" => Motion::WordLeft,
        "word-right" => Motion::WordRight,
        "line-start" => Motion::LineStart,
        "line-end" => Motion::LineEnd,
        "doc-start" => Motion::DocStart,
        "doc-end" => Motion::DocEnd,
        "page-up" => Motion::PageUp,
        "page-down" => Motion::PageDown,
        _ => return None,
    };
    Some(motion)
}

/// `text` with the four characters a token cannot carry written as escapes.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

/// The reverse of [`escape`].
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            // A trailing backslash is what a hand-edited file can leave behind;
            // keeping it is kinder than dropping the character it was meant to
            // stand for.
            None => out.push('\\'),
        }
    }
    out
}

/// A recorded sequence of steps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Macro {
    steps: Vec<Step>,
    recording: bool,
}

impl Macro {
    /// An empty, idle macro.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a recording is in progress.
    pub fn is_recording(&self) -> bool {
        self.recording
    }

    /// Starts recording, discarding whatever was recorded before.
    ///
    /// Notepad++ replaces the macro on every recording, and so does this: a
    /// recorder that silently appended would be impossible to reason about.
    pub fn start(&mut self) {
        self.steps.clear();
        self.recording = true;
    }

    /// Stops recording, keeping the steps.
    pub fn stop(&mut self) {
        self.recording = false;
    }

    /// Records `step` if a recording is in progress.
    pub fn record(&mut self, step: Step) {
        if self.recording {
            self.steps.push(step);
        }
    }

    /// The recorded steps.
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// How many steps are recorded.
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Whether nothing is recorded.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Replays every step against `editor`.
    ///
    /// Returns how many steps ran. A macro that is still recording is not
    /// replayed: playing it back into itself would never terminate.
    ///
    /// A [`Step::Command`] does nothing here, because running one is the
    /// front-end's job: [`Macro::play_with`] is the version that has a callback
    /// for it, and this is the one every other step already used.
    pub fn play(&self, editor: &mut Editor) -> usize {
        self.play_with(editor, &mut |_, _| {})
    }

    /// Replays every step, running a menu command through `run`.
    ///
    /// `run` is handed the command's name and the editor, and answers nothing:
    /// a command this build does not know is a step that does nothing, which is
    /// the rule a pattern that no longer compiles already follows. The two
    /// arguments are the shell's to interpret -- this crate has no idea what
    /// `save` means -- and a front-end that dispatches its own menu actions is
    /// the whole of the implementation.
    ///
    /// The callback is `&mut` because a command does something: it opens a
    /// dialog, moves a panel, closes a tab. A recording that plays one must see
    /// the effect, which means the closure cannot be shared.
    pub fn play_with(
        &self,
        editor: &mut Editor,
        run: &mut dyn FnMut(&str, &mut Editor),
    ) -> usize {
        if self.recording {
            return 0;
        }
        for step in &self.steps {
            match step {
                Step::Insert(text) => editor.insert(text),
                Step::Overwrite(c) => editor.overwrite_char(*c),
                Step::Backspace => editor.backspace(),
                Step::Delete => editor.delete_forward(),
                Step::DeleteSelection => {
                    editor.delete_all_selections();
                }
                Step::Move(motion, extend) => editor.move_caret(*motion, *extend),
                Step::Find(find) => replay_find(editor, find),
                Step::SelectAll => editor.select_all(),
                Step::Undo => {
                    editor.undo();
                }
                Step::Redo => {
                    editor.redo();
                }
                Step::Command(name) => run(name, editor),
            }
        }
        self.steps.len()
    }
}

/// Selects the next or previous match of `find`, the way Find Next does.
///
/// The list of matches is built at replay time from the document as it stands,
/// and the walk starts from the selection, which is the rule every Find Next in
/// this program follows: the first hit at or after the selection going forward,
/// the last one that ends at or before it going back, and the far end of the
/// document when that falls off -- unless the recording said it does not wrap.
///
/// A pattern that no longer compiles, and one that matches nothing, leave the
/// selection alone. A macro is a sequence of edits someone asked for; failing to
/// find the next hit is a step that does nothing, not a reason to stop halfway
/// through the rest of the recording.
fn replay_find(editor: &mut Editor, find: &Find) {
    if find.pattern.is_empty() {
        return;
    }
    let Ok(search) = Search::new(&find.pattern, find.options) else {
        return;
    };
    let hits = search.find_all(&editor.doc);
    if hits.is_empty() {
        return;
    }
    let stepped = if find.backwards {
        let from = editor.selection_start();
        hits.iter().rposition(|hit| hit.end <= from)
    } else {
        let from = editor.selection_end();
        hits.iter().position(|hit| hit.start >= from)
    };
    let index = match stepped {
        Some(index) => index,
        None if find.wrap && find.backwards => hits.len() - 1,
        None if find.wrap => 0,
        None => return,
    };
    if let Some(hit) = hits.get(index) {
        editor.select_range(hit.clone());
    }
}

/// A recording as a value to keep: the steps, stopped and ready to play.
impl Macro {
    /// A macro made of `steps`, with no recording in progress.
    pub fn from_steps(steps: Vec<Step>) -> Self {
        Macro {
            steps,
            recording: false,
        }
    }
}

/// The macros a user saved, in the order they saved them.
///
/// A saved macro is its steps and nothing else. There is no name: a recording
/// happens to the document in front of the user, and the only thing the menu can
/// honestly say about it afterwards is which one it is and how much it does. The
/// menu is therefore positional, like the recent file list, and saving the same
/// recording twice replaces it rather than adding a second identical row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedMacros {
    macros: Vec<Vec<Step>>,
}

impl SavedMacros {
    /// How many are saved.
    pub fn len(&self) -> usize {
        self.macros.len()
    }

    /// Whether none are saved.
    pub fn is_empty(&self) -> bool {
        self.macros.is_empty()
    }

    /// The steps of the `index`th saved macro.
    pub fn get(&self, index: usize) -> Option<&[Step]> {
        self.macros.get(index).map(Vec::as_slice)
    }

    /// The rows the Macro menu shows, in order.
    pub fn labels(&self) -> Vec<String> {
        self.macros
            .iter()
            .enumerate()
            .map(|(index, steps)| {
                let count = steps.len();
                let noun = if count == 1 { "step" } else { "steps" };
                format!("Macro {} ({count} {noun})", index + 1)
            })
            .collect()
    }

    /// Adds `steps`, replacing an identical macro so the menu cannot grow
    /// duplicates of the same recording.
    pub fn add(&mut self, steps: Vec<Step>) {
        if steps.is_empty() {
            return;
        }
        self.macros.retain(|saved| *saved != steps);
        self.macros.push(steps);
    }

    /// Removes the `index`th saved macro, and says whether one went.
    ///
    /// The rows after it move down, which is what the menu shows: a reader who
    /// deletes `Macro 2` of three expects the third to become the second, not to
    /// leave a hole where a row used to be.
    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.macros.len() {
            return false;
        }
        self.macros.remove(index);
        true
    }

    /// Reads a `macro` line of a settings file.
    ///
    /// The value is the steps' tokens separated by `;`, with a `;` inside an
    /// inserted text written as `\;`. A token this build does not know is
    /// dropped, and a line whose tokens all name nothing adds no row.
    pub fn parse_line(&mut self, value: &str) {
        let steps: Vec<Step> = split_tokens(value)
            .into_iter()
            .filter_map(Step::from_token)
            .collect();
        if steps.is_empty() {
            return;
        }
        self.macros.push(steps);
    }

    /// Renders the `macro` lines for a settings file.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for steps in &self.macros {
            out.push_str("macro ");
            for (index, step) in steps.iter().enumerate() {
                if index > 0 {
                    out.push(';');
                }
                out.push_str(&step.token());
            }
            out.push('\n');
        }
        out
    }
}

/// `text` split at the semicolons that are not escaped ones.
fn split_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            ';' => {
                tokens.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    tokens.push(&text[start..]);
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;

    fn editor(text: &str) -> Editor {
        Editor::new(Document::from_text(text))
    }

    #[test]
    fn the_two_answers_to_the_count_prompt_are_a_number_and_as_many_as_it_takes() {
        assert_eq!(Repeat::parse(" 3 "), Some(Repeat::Times(3)));
        assert_eq!(Repeat::parse("1"), Some(Repeat::Times(1)));
        // A count is clamped rather than refused: a prompt is typed by hand.
        assert_eq!(Repeat::parse("1001"), Some(Repeat::Times(MAX_REPEAT)));
        assert_eq!(Repeat::parse("99999999999999999999"), None, "not a number");
        // Nought is refused: playing a macro nought times is a press that did
        // nothing while saying it had.
        assert_eq!(Repeat::parse("0"), None);
        assert_eq!(Repeat::parse("-2"), None);
        assert_eq!(Repeat::parse("many"), None);
        // The words for "as many as it takes", in the spellings a person types.
        for word in ["all", "ALL", "until", "end", "*", " all "] {
            assert_eq!(Repeat::parse(word), Some(Repeat::UntilItStops), "{word}");
        }
        // And the cap is what a loop runs to, whichever answer it came from.
        assert_eq!(Repeat::Times(3).limit(), 3);
        assert_eq!(Repeat::UntilItStops.limit(), MAX_REPEAT);
    }

    #[test]
    fn choosing_which_macro_counts_from_one_and_the_recording_is_nought() {
        // The recording is nought or nothing at all: it is what the old command
        // played, so an answer that says nothing keeps working.
        assert_eq!(Which::parse("0", 3), Some(Which::Recording));
        assert_eq!(Which::parse("", 3), Some(Which::Recording));
        assert_eq!(Which::parse("  ", 0), Some(Which::Recording));
        // The saved ones are counted from one, because the menu says Macro 1.
        assert_eq!(Which::parse("1", 3), Some(Which::Saved(0)));
        assert_eq!(Which::parse("3", 3), Some(Which::Saved(2)));
        // Past the last one is refused, and so is a word: rounding would play a
        // macro the user did not name.
        assert_eq!(Which::parse("4", 3), None);
        assert_eq!(Which::parse("2", 0), None);
        assert_eq!(Which::parse("macro", 3), None);
    }

    #[test]
    fn nothing_is_recorded_while_idle() {
        let mut m = Macro::new();
        m.record(Step::Insert("a".into()));
        assert!(m.is_empty());
    }

    #[test]
    fn recording_collects_steps() {
        let mut m = Macro::new();
        m.start();
        m.record(Step::Insert("a".into()));
        m.record(Step::Backspace);
        m.stop();
        assert_eq!(m.len(), 2);
        assert!(!m.is_recording());
    }

    #[test]
    fn starting_again_discards_the_old_macro() {
        let mut m = Macro::new();
        m.start();
        m.record(Step::Insert("a".into()));
        m.start();
        assert!(m.is_empty());
    }

    #[test]
    fn replay_reproduces_the_typing() {
        let mut m = Macro::new();
        m.start();
        m.record(Step::Insert("ab".into()));
        m.record(Step::Move(Motion::LineEnd, false));
        m.record(Step::Insert("!".into()));
        m.stop();

        let mut ed = editor("xy");
        assert_eq!(m.play(&mut ed), 3);
        assert_eq!(ed.doc.text(), "abxy!");
    }

    #[test]
    fn replay_is_repeatable() {
        let mut m = Macro::new();
        m.start();
        m.record(Step::Insert("z".into()));
        m.stop();

        let mut ed = editor("");
        m.play(&mut ed);
        m.play(&mut ed);
        assert_eq!(ed.doc.text(), "zz");
    }

    #[test]
    fn a_recording_macro_does_not_play() {
        let mut m = Macro::new();
        m.start();
        m.record(Step::Insert("a".into()));
        let mut ed = editor("");
        assert_eq!(m.play(&mut ed), 0);
        assert_eq!(ed.doc.text(), "");
    }

    #[test]
    fn every_step_reads_back_from_its_token() {
        let steps = [
            Step::Insert("hi".into()),
            Step::Overwrite('x'),
            Step::Backspace,
            Step::Delete,
            Step::DeleteSelection,
            Step::Move(Motion::LineEnd, false),
            Step::Move(Motion::WordLeft, true),
            Step::Find(Find {
                pattern: "needle".into(),
                options: SearchOptions::default(),
                wrap: true,
                backwards: false,
            }),
            Step::Find(Find {
                pattern: "a;b\\c".into(),
                options: SearchOptions {
                    case_sensitive: true,
                    whole_word: true,
                    mode: SearchMode::Regex,
                    dot_matches_newline: true,
                },
                wrap: false,
                backwards: true,
            }),
            Step::Find(Find {
                pattern: "tab\there".into(),
                options: SearchOptions {
                    mode: SearchMode::Extended,
                    ..SearchOptions::default()
                },
                wrap: true,
                backwards: true,
            }),
            Step::SelectAll,
            Step::Undo,
            Step::Redo,
            Step::Command("save".into()),
        ];
        for step in steps {
            let token = step.token();
            assert_eq!(Step::from_token(&token), Some(step), "{token}");
        }
        // A token nothing here knows is dropped rather than guessed at.
        assert_eq!(Step::from_token("frobnicate:1"), None);
        assert_eq!(Step::from_token("move:sideways:0"), None);
        assert_eq!(Step::from_token("move:line-end:2"), None);
        // An overwrite is one character; two would be a token written wrong.
        assert_eq!(Step::from_token("overwrite:ab"), None);
    }

    #[test]
    fn a_find_token_says_where_how_and_what_in_that_order() {
        // The flags are written in one fixed order, so the same search recorded
        // twice is the same token and the saved list gains no near-duplicate.
        let find = Find {
            pattern: "a;b".into(),
            options: SearchOptions {
                case_sensitive: true,
                whole_word: true,
                mode: SearchMode::Regex,
                dot_matches_newline: true,
            },
            wrap: false,
            backwards: true,
        };
        assert_eq!(Step::Find(find.clone()).token(), "find:bcwneo:a\\;b");
        // Nothing on but the direction: the shortest token a Find Next writes.
        let plain = Find {
            pattern: "x".into(),
            options: SearchOptions::default(),
            wrap: true,
            backwards: false,
        };
        assert_eq!(Step::Find(plain).token(), "find:f:x");
        // A token written wrong is refused rather than replayed as something
        // else: a step with no direction, one with both, and two readings of
        // the pattern at once.
        for bad in [
            "find::x",       // no direction
            "find:fb:x",     // both
            "find:xe:x",     // two modes
            "find:xe:x",     // and again, from the other order
            "find:z:x",      // a flag nothing here uses
            "find:f",        // no pattern at all, not even an empty one
            "find:bfbc:x",   // a direction repeated
        ] {
            assert_eq!(Step::from_token(bad), None, "{bad}");
        }
        // An empty pattern is a find that finds nothing, which is what the
        // shells refuse to record; reading one back is still not an error.
        assert!(Step::from_token("find:f:").is_some());
    }

    #[test]
    fn a_find_step_selects_the_next_match_and_wraps_unless_told_not_to() {
        let text = "one two one\ntwo";
        let at_match = |pattern: &str, backwards: bool, wrap: bool, from: usize| {
            let m = Macro::from_steps(vec![Step::Find(Find {
                pattern: pattern.into(),
                options: SearchOptions::default(),
                wrap,
                backwards,
            })]);
            let mut ed = editor(text);
            ed.select_range(from..from);
            m.play(&mut ed);
            (ed.selection_start(), ed.selection_end())
        };
        // Forward from the start: the first `one`, at the top of the document.
        assert_eq!(at_match("one", false, true, 0), (0, 3));
        // From inside the first hit the next one is the second: a step walks,
        // it does not keep selecting what is already selected.
        assert_eq!(at_match("one", false, true, 1), (8, 11));
        // Past the last hit it comes back to the top, which is what Find Next
        // does -- and stays put when the recording said it does not wrap.
        assert_eq!(at_match("one", false, true, text.len()), (0, 3));
        assert_eq!(at_match("one", false, false, text.len()), (15, 15));
        // Backwards, from the end: the last hit, then the one before it.
        assert_eq!(at_match("one", true, true, text.len()), (8, 11));
        assert_eq!(at_match("one", true, true, 9), (0, 3));
        // And from before the first hit it wraps to the last.
        assert_eq!(at_match("one", true, true, 0), (8, 11));
        assert_eq!(at_match("one", true, false, 0), (0, 0));
    }

    #[test]
    fn a_find_step_that_matches_nothing_leaves_the_selection_alone() {
        // A macro plays on: a pattern that no longer matches is a step that does
        // nothing, not a reason to stop halfway through the recording.
        for pattern in ["absent", "(unclosed", ""] {
            let m = Macro::from_steps(vec![
                Step::Find(Find {
                    pattern: pattern.into(),
                    options: SearchOptions {
                        mode: SearchMode::Regex,
                        ..SearchOptions::default()
                    },
                    wrap: true,
                    backwards: false,
                }),
                Step::Insert("!".into()),
            ]);
            let mut ed = editor("abc");
            ed.select_range(1..1);
            assert_eq!(m.play(&mut ed), 2, "{pattern}");
            assert_eq!(ed.doc.text(), "a!bc", "{pattern}");
        }
    }

    #[test]
    fn a_token_carries_the_text_a_recording_typed() {
        // A recording can type the three characters a line-oriented file cannot
        // hold, and it can type the separator itself.
        let typed = "a;b\\c\nd\te";
        let token = Step::Insert(typed.to_string()).token();
        assert!(!token.contains('\n'), "{token}");
        assert_eq!(Step::from_token(&token), Some(Step::Insert(typed.to_string())));
        // Which is what makes a whole macro one readable settings line.
        let mut saved = SavedMacros::default();
        saved.add(vec![Step::Insert(typed.to_string()), Step::Backspace]);
        let rendered = saved.render();
        assert_eq!(rendered.lines().count(), 1, "{rendered}");
        let mut read_back = SavedMacros::default();
        read_back.parse_line(rendered.trim_start_matches("macro ").trim_end());
        assert_eq!(read_back, saved);
        // Two steps, and the text arrived whole.
        assert_eq!(read_back.len(), 1);
        assert_eq!(read_back.get(0), Some(saved.get(0).unwrap()));
    }

    #[test]
    fn a_saved_macro_is_labelled_by_where_it_stands() {
        let mut saved = SavedMacros::default();
        assert!(saved.is_empty());
        saved.add(vec![Step::Insert("a".into())]);
        saved.add(vec![Step::Insert("b".into()), Step::Backspace]);
        assert_eq!(saved.len(), 2);
        assert_eq!(
            saved.labels(),
            vec![
                "Macro 1 (1 step)".to_string(),
                "Macro 2 (2 steps)".to_string(),
            ]
        );
        // Saving the same recording again replaces it rather than adding a
        // second identical row, and a record with no steps is not a macro.
        saved.add(vec![Step::Insert("a".into())]);
        assert_eq!(saved.len(), 2);
        saved.add(Vec::new());
        assert_eq!(saved.len(), 2);
        assert_eq!(saved.get(2), None);
    }

    #[test]
    fn a_deleted_macro_closes_the_gap_and_the_rest_move_down() {
        let mut saved = SavedMacros::default();
        saved.add(vec![Step::Insert("a".into())]);
        saved.add(vec![Step::Insert("b".into())]);
        saved.add(vec![Step::Insert("c".into())]);
        assert!(saved.remove(1));
        assert_eq!(saved.len(), 2);
        // What was `Macro 3` is `Macro 2` now, which is the row the menu draws.
        assert_eq!(saved.get(1), Some(&[Step::Insert("c".into())][..]));
        assert_eq!(
            saved.labels(),
            vec!["Macro 1 (1 step)".to_string(), "Macro 2 (1 step)".to_string()]
        );
        // An index that was never there removes nothing rather than the last one.
        assert!(!saved.remove(2));
        assert_eq!(saved.len(), 2);
    }

    #[test]
    fn a_line_of_unknown_tokens_adds_no_macro() {
        let mut saved = SavedMacros::default();
        saved.parse_line("frobnicate:1;nonsense");
        assert!(saved.is_empty());
        // And one that names something is kept, with the rest dropped.
        saved.parse_line("insert:a;nonsense");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved.get(0), Some(&[Step::Insert("a".into())][..]));
    }

    #[test]
    fn a_macro_made_of_steps_plays_like_a_recording() {
        let made = Macro::from_steps(vec![
            Step::Insert("ab".into()),
            Step::Move(Motion::LineEnd, false),
            Step::Insert("!".into()),
        ]);
        assert!(!made.is_recording());
        let mut ed = editor("xy");
        assert_eq!(made.play(&mut ed), 3);
        assert_eq!(ed.doc.text(), "abxy!");
    }

    #[test]
    fn a_menu_command_is_a_step_and_survives_the_settings_file() {
        let step = Step::Command("play_saved_macro_3".to_string());
        assert_eq!(step.token(), "command:play_saved_macro_3");
        assert_eq!(Step::from_token(&step.token()), Some(step.clone()));
        // A row this build has no command for is still a step: the list is the
        // front-end's, and a newer build may have the row.
        assert_eq!(
            Step::from_token("command:view_zoom_in"),
            Some(Step::Command("view_zoom_in".to_string()))
        );
        // A name carrying a semicolon -- which no action has, and which the
        // escape exists for -- comes back whole, so a macro stays one line.
        let odd = Step::Command("a;b\\c".to_string());
        assert_eq!(odd.token(), "command:a\\;b\\\\c");
        assert_eq!(Step::from_token(&odd.token()), Some(odd));

        // And it survives a saved macro's own round trip through the file.
        let mut saved = SavedMacros::default();
        saved.add(vec![
            Step::Insert("x".into()),
            Step::Command("save".to_string()),
        ]);
        let mut read = SavedMacros::default();
        for line in saved.render().lines() {
            let value = line.strip_prefix("macro ").expect("a macro line");
            read.parse_line(value);
        }
        assert_eq!(read, saved);
    }

    #[test]
    fn a_menu_command_runs_through_the_callback_and_nowhere_else() {
        let made = Macro::from_steps(vec![
            Step::Insert("a".into()),
            Step::Command("save".to_string()),
            Step::Insert("b".into()),
        ]);
        // The plain replay types both letters and leaves the command alone,
        // because core has no idea what `save` means.
        let mut ed = editor("");
        assert_eq!(made.play(&mut ed), 3);
        assert_eq!(ed.doc.text(), "ab");

        // With a callback, the command runs where the recording put it: between
        // the two letters, which is the order the macro remembers.
        let mut ran: Vec<String> = Vec::new();
        let mut editor_in_between = String::new();
        let mut run = |name: &str, ed: &mut Editor| {
            ran.push(name.to_string());
            editor_in_between = ed.doc.text();
        };
        let mut ed = editor("");
        assert_eq!(made.play_with(&mut ed, &mut run), 3);
        assert_eq!(ran, ["save"]);
        assert_eq!(editor_in_between, "a", "the command ran between the edits");
        assert_eq!(ed.doc.text(), "ab");
    }

    #[test]
    fn replay_undoes_as_one_step_per_recorded_edit() {
        let mut m = Macro::new();
        m.start();
        m.record(Step::Insert("a".into()));
        m.record(Step::Insert("b".into()));
        m.stop();

        let mut ed = editor("");
        m.play(&mut ed);
        assert_eq!(ed.doc.text(), "ab");
        ed.undo();
        assert_eq!(ed.doc.text(), "");
    }
}
