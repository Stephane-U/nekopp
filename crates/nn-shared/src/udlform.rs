// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, version 3.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
// FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for
// more details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! The Define Your Language dialog's list.
//!
//! Notepad++'s dialog is a dropdown of the languages an installation has, four
//! buttons beside it -- `Create New...`, `Save as...`, `Rename`, `Remove` -- and
//! an `Ext.:` field. This module is that half of it: the rows, the four
//! operations and the sentences they answer with. What a shell adds is the
//! drawing, and what this form edits is a language's name and its extensions;
//! its keywords, its colours and its folding words stay in the definition file,
//! which is the reference's Styler row rather than this one.
//!
//! The rules are here rather than in each shell because two shells offering
//! different answers to "may two languages share a name" would be two dialects
//! of one format. A name is required, two languages may not hold the same one
//! in any case, and the extensions are one line of text split into the list the
//! file writes.
//!
//! The form works on a copy. A language that came from the folder and one that
//! came from the single document are held alike, because which file a language
//! lives in is a question about disk and is [`crate::udlfiles`]'s to answer
//! when the box closes, not something a row has to carry.
//!
//! A line of XML that could not be read is listed after the languages and
//! cannot be picked: the menu greys it, and so does the list, because `Remove`
//! aimed at a line of broken XML is a question about a file name rather than
//! about a language.

use std::path::Path;

use nn_core::udl::{Udl, UdlSet};

/// The dialog's title, and the name both shells give it.
pub const TITLE: &str = "Define Your Language";

/// The label of the name field.
pub const NAME_LABEL: &str = "Name:";

/// The label of the extensions field, as the manual spells it.
pub const EXT_LABEL: &str = "Ext.:";

/// The four buttons, in the order the manual lists them.
pub const BUTTONS: [&str; 4] = ["Create", "Save as", "Rename", "Remove"];

/// What an operation says when the list has no language to work on.
pub const NO_LANGUAGE: &str = "there is no language in front";

/// Which of the two fields the typing goes to.
///
/// Both shells have the same pair in the same order and `Tab` walks them
/// forwards, so the vocabulary is here rather than twice: a cell grid has one
/// `Tab` and no `Shift+Tab` to walk back with, and that is the one difference the
/// terminal's field order has to live with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// The language's name.
    Name,
    /// The extensions it claims.
    Extensions,
}

impl Field {
    /// The other one, for `Tab`.
    pub fn next(self) -> Field {
        match self {
            Field::Name => Field::Extensions,
            Field::Extensions => Field::Name,
        }
    }

    /// The label drawn beside it.
    pub fn label(self) -> &'static str {
        match self {
            Field::Name => NAME_LABEL,
            Field::Extensions => EXT_LABEL,
        }
    }
}

/// One row of the list.
///
/// A language's extensions are joined into the one line the row draws, because
/// the list is a column of names and a second column of extensions written one
/// per line would make a language with three extensions look like three rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The name, or the sentence saying what could not be read.
    pub name: String,
    /// The extensions, space separated; empty for a row that cannot be picked.
    pub extensions: String,
    /// Whether the row stands for a language rather than for a broken line.
    pub claimed: bool,
}

/// The list and the five operations the dialog offers.
#[derive(Debug, Clone, Default)]
pub struct Form {
    /// The languages, in the order the file holds them.
    langs: Vec<Udl>,
    /// What could not be read as a language, one sentence each.
    problems: Vec<String>,
    /// Which language is in front.
    selected: usize,
    /// Whether anything has been changed since the form was made.
    changed: bool,
}

impl Form {
    /// Copies `set` into a form.
    pub fn new(set: &UdlSet) -> Self {
        Self {
            langs: set.langs().to_vec(),
            problems: set.problems().to_vec(),
            selected: 0,
            changed: false,
        }
    }

    /// The rows: the languages, then what could not be read.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .langs
            .iter()
            .map(|udl| Row {
                name: udl.name.clone(),
                extensions: udl.extensions.join(" "),
                claimed: true,
            })
            .collect();
        rows.extend(self.problems.iter().map(|problem| Row {
            name: problem.clone(),
            extensions: String::new(),
            claimed: false,
        }));
        rows
    }

    /// How many rows there are, languages and problems together.
    pub fn len(&self) -> usize {
        self.langs.len() + self.problems.len()
    }

    /// Whether the list is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many languages there are, which is the number a pick can land on.
    pub fn languages(&self) -> usize {
        self.langs.len()
    }

    /// The languages, in file order.
    pub fn langs(&self) -> &[Udl] {
        &self.langs
    }

    /// What could not be read, one sentence each.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Which row is in front.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Highlights `index`, when it names a language.
    ///
    /// A problem's row is not a language: it has no name to rename and nothing
    /// to remove, so a click on it leaves the highlight where it was.
    pub fn select(&mut self, index: usize) {
        if index < self.langs.len() {
            self.selected = index;
        }
    }

    /// Moves the highlight by `delta`, clamping at both ends.
    ///
    /// The ends are the languages' rather than the problems': `Down` that
    /// walked into a greyed row would leave every operation refusing.
    pub fn move_by(&mut self, delta: isize) {
        let last = self.langs.len().saturating_sub(1) as isize;
        self.selected = (self.selected as isize + delta).clamp(0, last.max(0)) as usize;
    }

    /// The language in front, if the list has one.
    pub fn selected_lang(&self) -> Option<&Udl> {
        self.langs.get(self.selected)
    }

    /// The name in the field: the language in front's, or empty.
    pub fn name(&self) -> &str {
        self.selected_lang().map(|udl| udl.name.as_str()).unwrap_or("")
    }

    /// The extensions line: the language in front's, space separated.
    pub fn extensions(&self) -> String {
        self.selected_lang()
            .map(|udl| udl.extensions.join(" "))
            .unwrap_or_default()
    }

    /// Whether the form has been changed since it was made.
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// Writes the two fields into the language in front.
    ///
    /// This is the `Rename` button and the `Enter` key: a name and an extensions
    /// list are the two things this form edits, so one gesture applies both
    /// rather than a rename that leaves the extension behind.
    pub fn apply(&mut self, name: &str, extensions: &str) -> Result<(), String> {
        let index = self.selected;
        let Some(udl) = self.langs.get(index) else {
            return Err(NO_LANGUAGE.to_string());
        };
        let name = check_name(&self.langs, name, Some(index))?;
        let extensions = normalise_extensions(extensions);
        let mut edited = udl.clone();
        if edited.name == name && edited.extensions == extensions {
            return Ok(());
        }
        edited.name = name;
        edited.extensions = extensions;
        self.langs[index] = edited;
        self.changed = true;
        Ok(())
    }

    /// Adds a language from the two fields and lights it.
    ///
    /// The new language is text and nothing else: a name and the extensions it
    /// claims, with every other question the format asks left at its default.
    /// A definition of its own -- keywords, colours, folding words -- is what
    /// the definition file is for, which is why `Create` makes a row rather
    /// than a language with a body.
    pub fn create(&mut self, name: &str, extensions: &str) -> Result<usize, String> {
        let name = check_name(&self.langs, name, None)?;
        let udl = Udl {
            name,
            extensions: normalise_extensions(extensions),
            ..Udl::default()
        };
        self.langs.push(udl);
        self.selected = self.langs.len() - 1;
        self.changed = true;
        Ok(self.selected)
    }

    /// Copies the language in front under the fields' name, and lights the copy.
    ///
    /// A copy rather than an empty language, because that is what the manual's
    /// `Save as` is for: a second language like this one, which a reader then
    /// edits. The extensions come from the field rather than from the original,
    /// since a copy claiming the same files as its original would be shadowed by
    /// it in the Language menu.
    pub fn save_as(&mut self, name: &str, extensions: &str) -> Result<usize, String> {
        let Some(original) = self.selected_lang().cloned() else {
            return Err(NO_LANGUAGE.to_string());
        };
        let name = check_name(&self.langs, name, None)?;
        let mut copy = original;
        copy.name = name;
        copy.extensions = normalise_extensions(extensions);
        self.langs.push(copy);
        self.selected = self.langs.len() - 1;
        self.changed = true;
        Ok(self.selected)
    }

    /// Removes the language in front, answering its name.
    pub fn remove(&mut self) -> Result<String, String> {
        if self.selected >= self.langs.len() {
            return Err(NO_LANGUAGE.to_string());
        }
        let gone = self.langs.remove(self.selected);
        if self.selected >= self.langs.len() {
            self.selected = self.langs.len().saturating_sub(1);
        }
        self.changed = true;
        Ok(gone.name)
    }

    /// The set the form holds, for writing back.
    ///
    /// The problems are not in it: they were never languages, and the document
    /// `UdlSet::render` writes has no place for a note about a line it could not
    /// read. A reader who opens the box and closes it without an edit writes
    /// nothing at all, which is what keeps a broken file from turning into an
    /// empty one the first time somebody looks at it.
    pub fn to_set(&self) -> UdlSet {
        let mut set = UdlSet::new();
        for udl in &self.langs {
            set.add(udl.clone());
        }
        set
    }
}

/// `name` trimmed and checked against `langs`, `allow` naming the language
/// being renamed so its own name is not a clash.
fn check_name(langs: &[Udl], name: &str, allow: Option<usize>) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A language needs a name.".to_string());
    }
    let clash = langs
        .iter()
        .enumerate()
        .any(|(index, udl)| Some(index) != allow && udl.name.eq_ignore_ascii_case(name));
    if clash {
        return Err(format!("There is already a language called `{name}`."));
    }
    Ok(name.to_string())
}

/// The extensions line as the format writes it: lowercased, without the dot,
/// split on spaces and commas, and without duplicates.
///
/// The dot is accepted because that is how a reader writes an extension in a
/// sentence (`.log`) while the file wants `log`; a `*` is accepted for the same
/// reason, since `*.log` is the other way people write one.
pub fn normalise_extensions(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split(|ch: char| ch.is_whitespace() || ch == ',' || ch == ';') {
        let word = word.trim_start_matches(['.', '*']).to_ascii_lowercase();
        if word.is_empty() || out.contains(&word) {
            continue;
        }
        out.push(word);
    }
    out
}

/// What `Create` says.
pub fn created(name: &str) -> String {
    format!("Language `{name}` created")
}

/// What `Save as` says.
pub fn saved_as(name: &str) -> String {
    format!("Saved as `{name}`")
}

/// What `Rename` says. The old name is part of it because the list has already
/// moved on by the time the sentence is read.
pub fn renamed(old: &str, new: &str) -> String {
    if old == new {
        format!("`{new}` is unchanged")
    } else {
        format!("Renamed `{old}` to `{new}`")
    }
}

/// What `Remove` says.
pub fn removed(name: &str) -> String {
    format!("Language `{name}` removed")
}

/// What closing a changed form says.
pub fn written(path: &Path) -> String {
    format!("User-defined languages written to {}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A set of two languages, and one line of XML that could not be read.
    fn sample() -> UdlSet {
        UdlSet::parse(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" ?>
<NotepadPlus>
    <UserLang name=\"Logfile\" ext=\"log txt\" udlVersion=\"2.1\">
        <Settings>
            <Global caseIgnored=\"no\" allowFoldOfComments=\"no\" foldCompact=\"yes\" forcePureLC=\"0\" decimalSeparator=\"0\" />
        </Settings>
        <KeywordLists>
            <Keywords name=\"Keywords1\">ERROR WARN</Keywords>
        </KeywordLists>
        <Styles>
            <WordsStyle name=\"KEYWORDS1\" fgColor=\"1F7199\" fontStyle=\"1\" />
        </Styles>
    </UserLang>
    <UserLang name=\"Notes\" ext=\"note\" udlVersion=\"2.1\">
        <Settings>
            <Global caseIgnored=\"yes\" allowFoldOfComments=\"no\" foldCompact=\"yes\" forcePureLC=\"0\" decimalSeparator=\"0\" />
        </Settings>
    </UserLang>
    <UserLang ext=\"orphan\" udlVersion=\"2.1\">
    </UserLang>
</NotepadPlus>
",
        )
    }

    #[test]
    fn the_rows_are_the_languages_then_what_could_not_be_read() {
        let form = Form::new(&sample());
        let rows = form.rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "Logfile");
        assert_eq!(rows[0].extensions, "log txt");
        assert!(rows[0].claimed);
        assert_eq!(rows[1].name, "Notes");
        assert!(rows[1].claimed);
        assert!(!rows[2].claimed, "the nameless line is a greyed row");
        assert_eq!(rows[2].extensions, "");
        assert_eq!(form.languages(), 2);
        assert_eq!(form.len(), 3);
    }

    #[test]
    fn a_greyed_row_cannot_be_picked_or_walked_into() {
        let mut form = Form::new(&sample());
        form.select(2);
        assert_eq!(form.selected(), 0, "a problem is not a language");
        form.select(1);
        form.move_by(1);
        assert_eq!(form.selected(), 1, "the last language is the last row");
        form.move_by(-5);
        assert_eq!(form.selected(), 0);
        assert_eq!(form.name(), "Logfile");
    }

    #[test]
    fn a_new_language_takes_its_name_and_extensions() {
        let mut form = Form::new(&sample());
        let index = form.create("Server log", ".svlog, svlog").unwrap();
        assert_eq!(index, 2);
        assert_eq!(form.selected(), 2);
        let made = form.selected_lang().unwrap();
        assert_eq!(made.name, "Server log");
        assert_eq!(made.extensions, vec!["svlog".to_string()]);
        assert!(form.changed());
    }

    #[test]
    fn a_new_language_needs_a_name() {
        let mut form = Form::new(&sample());
        assert_eq!(
            form.create("   ", "log").unwrap_err(),
            "A language needs a name."
        );
        assert_eq!(form.languages(), 2, "nothing was added");
        assert!(!form.changed());
    }

    #[test]
    fn two_languages_may_not_share_a_name_in_any_case() {
        let mut form = Form::new(&sample());
        assert_eq!(
            form.create("logFILE", "lg").unwrap_err(),
            "There is already a language called `logFILE`."
        );
        form.select(0);
        assert_eq!(
            form.save_as("Notes", "nt").unwrap_err(),
            "There is already a language called `Notes`."
        );
        assert_eq!(form.languages(), 2);
    }

    #[test]
    fn renaming_a_language_to_its_own_name_is_allowed_and_changes_nothing() {
        let mut form = Form::new(&sample());
        form.apply("Logfile", "log txt").unwrap();
        assert!(!form.changed(), "the same two fields are no edit");
        form.apply("Logfile two", "lg").unwrap();
        assert!(form.changed());
        assert_eq!(form.name(), "Logfile two");
        assert_eq!(form.extensions(), "lg");
    }

    #[test]
    fn a_rename_leaves_the_rest_of_the_definition_alone() {
        let mut form = Form::new(&sample());
        form.apply("Server log", "log").unwrap();
        let lang = form.selected_lang().unwrap();
        assert_eq!(lang.keywords[0][0].parts, vec!["ERROR".to_string()]);
        assert_eq!(lang.colour(nn_core::udl::slot::KEYWORD1).unwrap().r, 0x1f);
        assert!(lang.case_sensitive, "the definition's own answer is kept");
        assert_eq!(lang.extensions, vec!["log".to_string()]);
    }

    #[test]
    fn save_as_copies_the_definition_under_the_other_name() {
        let mut form = Form::new(&sample());
        let index = form.save_as("Logfile copy", "lg").unwrap();
        assert_eq!(index, 2);
        let copy = form.selected_lang().unwrap();
        assert_eq!(copy.name, "Logfile copy");
        assert_eq!(copy.keywords[0][0].parts, vec!["ERROR".to_string()]);
        assert_eq!(form.langs()[0].name, "Logfile", "the original stays");
    }

    #[test]
    fn remove_takes_the_language_in_front_and_leaves_the_rest() {
        let mut form = Form::new(&sample());
        form.select(1);
        assert_eq!(form.remove().unwrap(), "Notes");
        assert_eq!(form.languages(), 1);
        assert_eq!(form.selected(), 0);
        assert!(form.changed());
        assert_eq!(form.remove().unwrap(), "Logfile");
        assert_eq!(
            form.remove().unwrap_err(),
            "there is no language in front"
        );
    }

    #[test]
    fn extensions_are_lowercased_split_and_deduped() {
        assert_eq!(
            normalise_extensions("TXT, .log  txt; *.md"),
            vec!["txt".to_string(), "log".to_string(), "md".to_string()]
        );
        assert!(normalise_extensions("  ").is_empty());
    }

    #[test]
    fn the_set_it_hands_back_holds_every_language() {
        let mut form = Form::new(&sample());
        form.create("Server log", "svlog").unwrap();
        let set = form.to_set();
        assert_eq!(set.len(), 3);
        assert!(set.problems().is_empty(), "a problem was never a language");
        let text = set.render();
        assert!(text.contains("name=\"Server log\""));
        assert_eq!(UdlSet::parse(&text).len(), 3);
    }

    #[test]
    fn the_sentences_name_the_language() {
        assert_eq!(created("Notes"), "Language `Notes` created");
        assert_eq!(saved_as("Notes"), "Saved as `Notes`");
        assert_eq!(renamed("Notes", "Diary"), "Renamed `Notes` to `Diary`");
        assert_eq!(renamed("Notes", "Notes"), "`Notes` is unchanged");
        assert_eq!(removed("Notes"), "Language `Notes` removed");
        assert_eq!(
            written(Path::new("/tmp/userDefineLang.xml")),
            "User-defined languages written to /tmp/userDefineLang.xml"
        );
    }
}
