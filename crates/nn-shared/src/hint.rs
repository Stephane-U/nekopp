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

//! What a parameter hint decides, on either front-end.
//!
//! The window draws the signature as a line of shaped glyphs floating under the
//! caret, and the terminal draws it as a bordered row of cells; both say the same
//! thing. Which call the caret is inside, what that call declares, where a
//! signature starts and ends, which of several declarations is shown, and which
//! argument the highlight is on are one set of decisions, and they live here so a
//! fix to the comma rule cannot land in one front-end and be forgotten in the
//! other.
//!
//! The engine does the reading: `nn_core::call_at` finds the call the caret is
//! inside, `declarations_of` finds every declaration of the name, and `arg_range`
//! splits a parameter list on the commas that are not inside brackets. What is
//! here is the composition -- the signatures to show, one of them chosen, one
//! range to light -- and the two steppings: the highlight along the arguments,
//! and the choice along the overloads.
//!
//! Overloads are the reason the choice is state rather than an argument. A name
//! declared three times has three signatures and nothing in the text says which
//! one is being called, so the hint shows the first and lets the reader walk the
//! list with Up and Down -- and `Alt+1`, `Alt+2`, `Alt+3` jump straight to a
//! declaration, which is the same chord the reference puts on its hints.

use std::ops::Range;

use nn_core::{arg_range, call_at, declarations_of, declarations_with_lines, Document};

/// The signatures of the call the caret is inside, and the argument lit in the
/// one being shown.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Hint {
    /// Every signature the document declares for the name, in document order:
    /// `name(param: Type)`, as written rather than as typed.
    pub signatures: Vec<String>,
    /// Which of them is shown.
    pub chosen: usize,
    /// Which argument of it is lit. `None` when the caret is past the last
    /// argument of the signature shown, or when that signature has none.
    pub argument: Option<usize>,
}

impl Hint {
    /// The signature shown, or `""` when there is nothing to show.
    pub fn signature(&self) -> &str {
        self.signatures
            .get(self.chosen)
            .map_or("", String::as_str)
    }

    /// What the box says: the signature shown, and which of how many it is.
    ///
    /// The count trails the signature rather than standing in front of it, so the
    /// lit argument keeps the same offsets it has in the signature alone -- both
    /// front-ends slice the drawn string by the range `active` gives, and a
    /// heading would have moved every one of them.
    pub fn label(&self) -> String {
        let signature = self.signature();
        match self.signatures.len() {
            0 | 1 => signature.to_string(),
            count => format!("{signature}  ({}/{count})", self.chosen + 1),
        }
    }

    /// Whether the hint is on screen.
    pub fn is_open(&self) -> bool {
        !self.signature().is_empty()
    }

    /// Whether the name is declared more than once.
    pub fn many(&self) -> bool {
        self.signatures.len() > 1
    }

    /// The argument lit, as a byte range inside [`Hint::signature`].
    ///
    /// Derived rather than stored, so the range always describes the signature
    /// shown: choosing another overload re-places the highlight instead of
    /// leaving it on a byte range that meant something in the one before.
    pub fn active(&self) -> Option<Range<usize>> {
        let signature = self.signature();
        let open = signature.find('(')?;
        let range = arg_range(self.parameters(), self.argument?)?;
        Some(open + 1 + range.start..open + 1 + range.end)
    }

    /// The text between the parentheses of the signature shown.
    fn parameters(&self) -> &str {
        let signature = self.signature();
        match (signature.find('('), signature.rfind(')')) {
            (Some(open), Some(close)) if close > open => &signature[open + 1..close],
            _ => "",
        }
    }

    /// How many arguments the signature shown has.
    fn arguments(&self) -> usize {
        let params = self.parameters();
        if params.trim().is_empty() {
            return 0;
        }
        let mut count = 0;
        while arg_range(params, count).is_some() {
            count += 1;
        }
        count
    }

    /// Moves the highlight `delta` arguments along, wrapping at both ends.
    ///
    /// The boundaries are recovered from the signature rather than stored, so a
    /// hint that was stepped away from the caret and then re-shown starts again
    /// from what the document says. A signature with no arguments has nothing to
    /// step through, and a highlight that has not been placed starts from the
    /// first argument, which is what makes the first press mean "the next one".
    ///
    /// The argument the caret is in can be past the end of the signature shown --
    /// three arguments typed, a one-argument declaration -- and then there is
    /// nothing lit. Stepping from there comes back in from the top when it goes
    /// forward and from the bottom when it goes back, so a press always lands on
    /// an argument the signature has.
    pub fn step(&mut self, delta: isize) {
        if delta == 0 {
            return;
        }
        let count = self.arguments() as isize;
        if count == 0 {
            self.argument = None;
            return;
        }
        let current = match self.argument {
            // Never placed: the first argument, which one step forward turns into
            // the second.
            None => 0,
            Some(at) if (at as isize) < count => at as isize,
            Some(_) if delta > 0 => -1,
            Some(_) => count,
        };
        self.argument = Some((current + delta).rem_euclid(count) as usize);
    }

    /// Shows the overload `delta` along, wrapping at both ends.
    ///
    /// A name declared once has nothing to step through, and stepping past either
    /// end comes back round: three overloads and three presses of Down is the
    /// same hint it started as.
    pub fn overload(&mut self, delta: isize) {
        let count = self.signatures.len();
        if delta == 0 || count < 2 {
            return;
        }
        self.chosen = (self.chosen as isize + delta).rem_euclid(count as isize) as usize;
    }

    /// Shows the `index`th overload, zero-based. Returns whether it exists.
    ///
    /// The index is zero-based here and one-based at the keyboard: `Alt+1` means
    /// the first declaration, because that is how a person counts a list.
    pub fn choose(&mut self, index: usize) -> bool {
        if index >= self.signatures.len() {
            return false;
        }
        self.chosen = index;
        true
    }
}

/// The signatures a document declares for one name, kept between keystrokes.
///
/// Asking a document for them costs a copy of it and a search -- 1.4 ms and
/// 0.3 ms on fifteen megabytes -- and a hint that is open is asked on every
/// keystroke. The answer only changes when a declaration line does, so this holds
/// it and answers the question the cheap way: the document's line count, and the
/// ink of each line the signatures came from. An edit moves the ink of every line
/// it wrote and changes the count of a document whose lines moved, which is every
/// way a declaration of the name can change or appear.
///
/// The one case it cannot see is a declaration typed onto a line that held none
/// and that the document already had: the line's ink moves, but it is not one of
/// the lines the signatures came from, so the list is one edit stale until the
/// call changes. That is a hint, and a wrong hint for one keystroke while a
/// declaration is being written inside a call is not worth a copy per keystroke.
#[derive(Default)]
pub struct Declarations {
    /// The document the answer belongs to: two tabs can call the same name.
    id: Option<u64>,
    /// The name the answer was found for.
    name: String,
    /// The signatures, `name(params)` as they read.
    signatures: Vec<String>,
    /// The line each of them was found on, with that line's ink at the time.
    read_from: Vec<(usize, u32)>,
    /// How many lines the document had.
    lines: usize,
}

impl Declarations {
    /// The signatures `doc` declares for `name`, from the cache when it holds.
    fn signatures(&mut self, doc: &Document, name: &str) -> &[String] {
        if self.id == Some(doc.id()) && self.name == name && self.holds(doc) {
            return &self.signatures;
        }
        let found = declarations_with_lines(&doc.text(), name);
        self.id = Some(doc.id());
        self.name = name.to_string();
        self.signatures = found
            .iter()
            .map(|(_, params)| format!("{name}({params})"))
            .collect();
        self.read_from = found
            .iter()
            .map(|(line, _)| (*line, doc.line_ink(*line)))
            .collect();
        self.lines = doc.len_lines();
        &self.signatures
    }

    /// Whether the document still says what it said when the answer was read.
    fn holds(&self, doc: &Document) -> bool {
        doc.len_lines() == self.lines
            && self
                .read_from
                .iter()
                .all(|(line, ink)| doc.line_ink(*line) == *ink)
    }
}

/// The hint for the call the caret is inside, or `None` when there is nothing to
/// say.
///
/// [`hint_at`] is the same question asked of the whole document as text; this is
/// the one the two front-ends ask, because it does not copy the document: the
/// call is found on the few kilobytes before the caret, and the signatures come
/// from `memo` whenever the document still declares them.
pub fn hint_in(doc: &Document, caret: usize, memo: &mut Declarations) -> Option<Hint> {
    let call = call_before(doc, caret)?;
    let signatures = memo.signatures(doc, &call.name).to_vec();
    if signatures.is_empty() {
        return None;
    }
    Some(Hint {
        signatures,
        chosen: 0,
        argument: Some(call.arg),
    })
}

/// The widths of the window the call is looked for in, narrowest first.
///
/// Eight kilobytes is a screenful a hundred times over: a call whose parenthesis
/// is further back than that has an argument list nobody reads, and the wider
/// windows are only tried when the narrow one reached the document's start
/// instead of a statement boundary -- a caret in the middle of a long paragraph
/// of prose, where there is no call to find and the answer must still be exact.
const WINDOWS: [usize; 3] = [8 * 1024, 64 * 1024, 1024 * 1024];

/// The call the caret is inside, found on the text before it.
fn call_before(doc: &Document, caret: usize) -> Option<nn_core::Call> {
    for width in WINDOWS {
        let start = caret.saturating_sub(width);
        let window = doc.slice(start..caret.min(doc.len_chars()));
        let answer = call_at(&window, window.len());
        if answer.is_some() || start == 0 {
            return answer;
        }
    }
    // A call whose parenthesis is more than a megabyte before the caret is not
    // answered: the argument list it would describe is not one anybody reads.
    None
}

/// The hint for the call `caret` is inside, or `None` when there is nothing to
/// say.
///
/// `None` covers both cases the hint has to stay quiet for: a caret that is not
/// inside a call at all, and a call to something the document does not declare,
/// where a signature would be a guess.
pub fn hint_at(text: &str, caret: usize) -> Option<Hint> {
    let call = call_at(text, caret)?;
    let signatures: Vec<String> = declarations_of(text, &call.name)
        .into_iter()
        .map(|params| format!("{}({params})", call.name))
        .collect();
    if signatures.is_empty() {
        return None;
    }
    // The argument the caret is in is remembered even when the declaration shown
    // has no such argument: choosing another overload then lights it, which is
    // the whole reason a reader steps through them.
    Some(Hint {
        signatures,
        chosen: 0,
        argument: Some(call.arg),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_document_answers_the_same_hint_the_text_does() {
        // The two entry points are one rule: what the reader sees must not
        // depend on which one the front-end happened to call.
        let text = concat!(
            "fn save(path: &Path, force: bool) {}\n",
            "save(\"a\", t",
        );
        let doc = Document::from_text(text);
        let from_text = hint_at(text, text.len()).expect("a call to a declared name");
        let mut memo = Declarations::default();
        let from_doc = hint_in(&doc, doc.len_chars(), &mut memo).expect("the same call");
        assert_eq!(from_doc, from_text);
        // Nothing to say outside a call, either way.
        assert!(hint_in(&doc, 2, &mut memo).is_none());
        assert!(hint_at(text, 2).is_none());
    }

    #[test]
    fn a_keystroke_in_the_arguments_reuses_the_answer_and_a_declaration_does_not() {
        let mut doc = Document::from_text("fn save(path: &Path) {}\nsave(\"a\"\n");
        let mut memo = Declarations::default();
        let hint = hint_in(&doc, doc.len_chars(), &mut memo).expect("a declared call");
        assert_eq!(hint.signature(), "save(path: &Path)");
        // Typing inside the argument list: the signature is the one already
        // found, and the caret's argument follows.
        doc.insert(doc.len_chars(), "b");
        let again = hint_in(&doc, doc.len_chars(), &mut memo).expect("still a call");
        assert_eq!(again.signature(), "save(path: &Path)");
        assert_eq!(again.argument, Some(0));
        // A new parameter in the declaration is read again: the line the
        // signature came from moved its ink.
        let at = doc.text().find("path").expect("the parameter");
        doc.insert(at, "second: u8, ");
        let changed = hint_in(&doc, doc.len_chars(), &mut memo).expect("still declared");
        assert_eq!(changed.signature(), "save(second: u8, path: &Path)");
        // A line going in above the declaration moves every line number, which
        // the cache sees as a different document and reads again.
        doc.insert(0, "// a new first line\n");
        let shifted = hint_in(&doc, doc.len_chars(), &mut memo).expect("still declared");
        assert_eq!(shifted.signature(), "save(second: u8, path: &Path)");
    }

    #[test]
    fn a_call_is_found_by_the_text_before_the_caret_and_a_long_argument_list_too() {
        // The call is looked for in a window before the caret, not in a copy of
        // the document: an argument list longer than the narrowest window is
        // still answered, because the window grows while it reaches the start of
        // the document instead of a statement boundary.
        let mut text = String::from("fn wide(a: u8) {}\nwide(\n");
        for _ in 0..20_000 {
            text.push_str("    1,\n");
        }
        let doc = Document::from_text(&text);
        let mut memo = Declarations::default();
        let hint = hint_in(&doc, doc.len_chars() - 1, &mut memo).expect("a call with a long list");
        assert_eq!(hint.signature(), "wide(a: u8)");
    }

    /// One signature, no overloads, no highlight yet.
    fn one(signature: &str) -> Hint {
        Hint {
            signatures: vec![signature.to_string()],
            chosen: 0,
            argument: None,
        }
    }

    #[test]
    fn a_call_under_the_caret_gives_the_signature_the_document_declares() {
        let text = concat!(
            "fn save(path: &Path, force: bool) {}\n",
            "save(\"a\", t",
        );
        let hint = hint_at(text, text.len()).expect("a call to a declared name");
        assert_eq!(hint.signature(), "save(path: &Path, force: bool)");
        // The caret is in the second argument, so the second is what is lit: the
        // highlight is measured inside the signature, and the argument is trimmed
        // of the space after the comma.
        assert_eq!(
            hint.active(),
            Some("save(".len() + 13.."save(".len() + 24)
        );
    }

    #[test]
    fn a_name_the_document_does_not_declare_says_nothing() {
        let text = "nothing_declared(1, 2";
        assert!(hint_at(text, text.len()).is_none());
        // And a caret outside any call says nothing either.
        let text = "fn save(a: u8) {}\nlet x = 1;\n";
        assert!(hint_at(text, text.len()).is_none());
    }

    #[test]
    fn every_declaration_is_offered_and_the_first_is_shown() {
        let text = concat!(
            "fn insert(a: u8) {}\n",
            "fn insert(a: u8, b: u8) {}\n",
            "insert(1, ",
        );
        let mut hint = hint_at(text, text.len()).expect("a declared name");
        assert_eq!(hint.signatures.len(), 2);
        assert!(hint.many());
        assert_eq!(hint.signature(), "insert(a: u8)");
        assert_eq!(hint.label(), "insert(a: u8)  (1/2)");
        // Down shows the next one and wraps; the highlight stays on the second
        // argument when the signature it moves to has one.
        // The caret is in the second argument, which this declaration does not
        // have: nothing is lit rather than the wrong thing.
        assert_eq!(hint.active(), None);
        hint.overload(1);
        assert_eq!(hint.signature(), "insert(a: u8, b: u8)");
        assert_eq!(hint.label(), "insert(a: u8, b: u8)  (2/2)");
        // The argument the caret is in is lit again, now that a declaration has
        // one there: choosing an overload re-places the highlight rather than
        // leaving it on a byte range from the signature before.
        let at = hint.signature().find("b: u8").expect("the second argument");
        assert_eq!(hint.active(), Some(at..at + "b: u8".len()));
        hint.overload(1);
        assert_eq!(hint.chosen, 0);
        // Up goes the other way, and a jump lands straight on a declaration: the
        // key is one-based, the index is zero-based.
        hint.overload(-1);
        assert_eq!(hint.chosen, 1);
        assert!(hint.choose(0));
        assert_eq!(hint.chosen, 0);
        assert!(!hint.choose(2), "there is no third overload");
        // A hint with one signature has nothing to step through, and its label
        // carries no count.
        let mut single = hint_at("fn one(a: u8) {}\none(", 22).expect("a declared name");
        single.overload(1);
        assert_eq!(single.chosen, 0);
        assert_eq!(single.label(), "one(a: u8)");
        assert!(!single.many());
    }

    #[test]
    fn a_shorter_overload_lights_nothing_rather_than_the_wrong_argument() {
        let text = "fn go(a: u8, b: u8) {}\nfn go(a: u8) {}\ngo(1, 2";
        let mut hint = hint_at(text, text.len()).expect("a declared name");
        assert_eq!(hint.argument, Some(1));
        hint.overload(1);
        assert_eq!(hint.signature(), "go(a: u8)");
        // The caret's second argument does not exist here, so the highlight goes
        // quiet; it does not slide onto the first argument, which would tell the
        // reader their caret is somewhere it is not.
        assert_eq!(hint.argument, Some(1));
        assert_eq!(hint.active(), None);
        // Stepping from there starts at the first argument, as it does from a
        // highlight that was never placed.
        hint.step(1);
        assert_eq!(hint.argument, Some(0));
        assert_eq!(hint.active(), Some("go(".len().."go(".len() + 5));
    }

    #[test]
    fn the_highlight_walks_the_arguments_and_wraps() {
        let mut hint = one("foo(a, b, c)");
        hint.argument = Some(0);
        hint.step(1);
        assert_eq!(hint.active(), Some(7..8));
        hint.step(1);
        assert_eq!(hint.active(), Some(10..11));
        // Wraps at the end, and back again at the start.
        hint.step(1);
        assert_eq!(hint.active(), Some(4..5));
        hint.step(-1);
        assert_eq!(hint.active(), Some(10..11));
        // A highlight that was never placed starts from the first argument, so one
        // press means the second.
        let mut unplaced = one("foo(a, b)");
        unplaced.step(1);
        assert_eq!(unplaced.active(), Some(7..8));
    }

    #[test]
    fn a_nested_comma_does_not_split_an_argument() {
        let mut hint = one("g(f(x, y), z)");
        hint.argument = Some(0);
        hint.step(1);
        assert_eq!(hint.active(), Some(11..12));
    }

    #[test]
    fn a_signature_with_no_arguments_has_nothing_to_step_through() {
        let mut empty = one("now()");
        empty.step(1);
        assert_eq!(empty.active(), None);
        // A hint that was never shown is the same nothing.
        let mut none = Hint::default();
        none.step(-1);
        assert_eq!(none.active(), None);
        assert!(!none.is_open());
        assert_eq!(none.label(), "");
    }
}
