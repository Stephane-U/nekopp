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

//! The Document List panel: the open documents as a list with columns, and the
//! order a header click puts them in.
//!
//! Notepad++'s panel is a list of the open documents with a header row that
//! sorts: a click on `Name` sorts by name, another click turns it round, and the
//! right click on the header chooses which columns are shown at all. The
//! `Window > Windows...` dialog is the same list in a grid, which is why the two
//! are one thing here: what a row says, what a click on a header does, and how
//! two rows are ordered are answers neither front-end should be able to give
//! differently.
//!
//! Three pieces. [`Column`] is what a row can show and what a header click can
//! sort by; [`Sort`] is which one is in force and which way round; [`Doc`] is one
//! document's facts, which the shell reads from its strip. `widths` and `row`
//! are the layout: a column is as wide as its widest cell, so both front-ends
//! draw the same grid, and `column_at` turns a click back into the column it
//! landed on -- a header that sorts by one column and looks like another would
//! be the panel lying about itself.

use std::path::Path;

/// Something a document row can show, and a header click can sort by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Column {
    /// The file's name, extension and all.
    Name,
    /// Just the extension, for a reader sorting two kinds of file apart.
    Extension,
    /// The folder the file is in; empty for a buffer that has never been saved.
    Path,
    /// The language the document is highlighted in.
    Type,
    /// How many lines it has.
    Lines,
    /// When the file was last written, or `-` for a buffer with no file.
    Modified,
}

impl Column {
    /// Every column, in the order the dialog offers them.
    pub const ALL: [Column; 6] = [
        Column::Name,
        Column::Extension,
        Column::Path,
        Column::Type,
        Column::Lines,
        Column::Modified,
    ];

    /// The word the settings file holds.
    pub fn key(self) -> &'static str {
        match self {
            Column::Name => "name",
            Column::Extension => "ext",
            Column::Path => "path",
            Column::Type => "type",
            Column::Lines => "lines",
            Column::Modified => "modified",
        }
    }

    /// The label the header draws.
    pub fn label(self) -> &'static str {
        match self {
            Column::Name => "Name",
            Column::Extension => "Ext.",
            Column::Path => "Path",
            Column::Type => "Type",
            Column::Lines => "Lines",
            Column::Modified => "Modified",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|column| column.key() == text)
    }
}

/// Which column the list is sorted by, and which way round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: Column,
    pub ascending: bool,
}

impl Default for Sort {
    /// By name, ascending: the strip's own order is the one a reader expects
    /// before they have clicked anything.
    fn default() -> Self {
        Sort {
            column: Column::Name,
            ascending: true,
        }
    }
}

impl Sort {
    /// What a click on `column`'s header does.
    ///
    /// The manual's rule: the same column turns the order round, a different one
    /// sorts by it from the top. It is one function because a second rule --
    /// "clicking a new column keeps the direction" -- is the one that makes a
    /// header feel broken.
    pub fn click(self, column: Column) -> Sort {
        if column == self.column {
            Sort {
                column,
                ascending: !self.ascending,
            }
        } else {
            Sort {
                column,
                ascending: true,
            }
        }
    }

    /// The word the settings file holds: `name`, or `-name` for the reverse.
    pub fn key(self) -> String {
        match self.ascending {
            true => self.column.key().to_string(),
            false => format!("-{}", self.column.key()),
        }
    }

    /// Reads that word back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        let (ascending, word) = match text.strip_prefix('-') {
            Some(rest) => (false, rest),
            None => (true, text),
        };
        Some(Sort {
            column: Column::from_key(word)?,
            ascending,
        })
    }

    /// The header's own label for the column in force: the arrow the reader looks
    /// for to know which way round the list is.
    pub fn arrow(self) -> &'static str {
        if self.ascending {
            "\u{25b2}"
        } else {
            "\u{25bc}"
        }
    }
}

/// One document, as the list and the grid draw it.
///
/// Borrowed fields rather than owned strings, because a panel that redraws on
/// every frame would otherwise copy every title on every frame to answer a
/// question that changed nothing.
pub struct Doc<'a> {
    /// The title: the file's name, or `new N` for a buffer with no path.
    pub title: &'a str,
    pub path: Option<&'a Path>,
    /// The language's name, which is the `Type` column.
    pub language: &'a str,
    /// How many lines the document holds.
    pub lines: usize,
    /// When the file was last written, in seconds since the epoch.
    pub modified: Option<u64>,
    /// Whether this is the document in front, which the name column marks.
    pub active: bool,
}

impl Doc<'_> {
    /// The name column's text: the title, with a mark for the document in front.
    pub fn name(&self) -> String {
        if self.active {
            format!("{} *", self.title)
        } else {
            self.title.to_string()
        }
    }

    /// Just the extension of the file's name, without the dot; empty for a name
    /// with none, and for a buffer that has never been saved.
    pub fn extension(&self) -> String {
        if self.path.is_none() {
            return String::new();
        }
        Path::new(self.title)
            .extension()
            .map(|ext| ext.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The folder the file is in, or empty when there is no file.
    pub fn folder(&self) -> String {
        self.path
            .and_then(Path::parent)
            .map(|dir| dir.display().to_string())
            .unwrap_or_default()
    }

    /// When the file was last written, said the way a list says it: the date and
    /// the time to the minute, or `-`.
    pub fn when(&self) -> String {
        match self.modified {
            Some(seconds) => stamp(seconds),
            None => "-".to_string(),
        }
    }
}

/// A stamp as a file listing spells it: `2026-12-04 18:20`, in UTC.
///
/// Deliberately not the localized stamp the editor inserts: a column of dates is
/// read down, not read out, and one width for every row is what makes it a
/// column. UTC rather than the local zone because a sort has to agree with what
/// is shown, and the local zone needs a second table of offsets that the settings
/// file does not carry.
fn stamp(seconds: u64) -> String {
    let days = seconds / 86_400;
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rest / 3600,
        (rest % 3600) / 60
    )
}

/// The date a day count from 1970 stands for, by Howard Hinnant's civil
/// arithmetic, which is exact for every year this list can show.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// One document as a panel holds it.
///
/// Owned rather than borrowed, because a panel lives across frames: a list of
/// names that pointed into the tab strip would have to be rebuilt on every
/// keystroke, which is the cost this type exists to avoid. `tab` is the shell's
/// own index, so a row answers with the document it stands for rather than with
/// its own number -- the two differ as soon as the list is sorted.
pub struct Row {
    pub title: String,
    pub path: Option<std::path::PathBuf>,
    pub language: String,
    pub lines: usize,
    pub modified: Option<u64>,
    pub tab: usize,
    pub active: bool,
}

impl Row {
    /// This row as the shared model reads a document.
    pub fn doc(&self) -> Doc<'_> {
        Doc {
            title: &self.title,
            path: self.path.as_deref(),
            language: &self.language,
            lines: self.lines,
            modified: self.modified,
            active: self.active,
        }
    }
}

/// The text of one cell, by column.
pub fn cell(doc: &Doc, column: Column) -> String {
    match column {
        Column::Name => doc.name(),
        Column::Extension => doc.extension(),
        Column::Path => doc.folder(),
        Column::Type => doc.language.to_string(),
        Column::Lines => doc.lines.to_string(),
        Column::Modified => doc.when(),
    }
}

/// The width of each column: its label or its widest cell, whichever is wider.
///
/// Capped, because a path can be a hundred characters and a column that wide
/// would push every other one off the screen. The cap is the caller's, in
/// characters, because only the shell knows how wide its panel is.
pub fn widths(docs: &[Doc], columns: &[Column], cap: usize) -> Vec<usize> {
    columns
        .iter()
        .map(|column| {
            let widest = docs
                .iter()
                .map(|doc| cell(doc, *column).chars().count())
                .chain(std::iter::once(column.label().chars().count() + 2))
                .max()
                .unwrap_or(0);
            widest.min(cap.max(3))
        })
        .collect()
}

/// One row of the grid, cut to `columns` characters.
pub fn row(doc: &Doc, columns: &[Column], widths: &[usize], columns_wide: usize) -> String {
    let mut out = String::new();
    for (at, column) in columns.iter().enumerate() {
        let width = widths.get(at).copied().unwrap_or(0);
        let mut text = cell(doc, *column);
        if text.chars().count() > width {
            text = text.chars().take(width.saturating_sub(1)).collect();
            text.push('\u{2026}');
        }
        if !out.is_empty() {
            out.push_str("  ");
        }
        out.push_str(&text);
        if at + 1 < columns.len() {
            let pad = width.saturating_sub(text.chars().count());
            out.push_str(&" ".repeat(pad));
        }
    }
    out.chars().take(columns_wide).collect()
}

/// The header line: the column labels, with the arrow on the one in force.
pub fn header(columns: &[Column], widths: &[usize], sort: Sort) -> String {
    let mut out = String::new();
    for (at, column) in columns.iter().enumerate() {
        let width = widths.get(at).copied().unwrap_or(0);
        let label = if *column == sort.column {
            format!("{} {}", column.label(), sort.arrow())
        } else {
            column.label().to_string()
        };
        if !out.is_empty() {
            out.push_str("  ");
        }
        out.push_str(&label);
        if at + 1 < columns.len() {
            let pad = width.saturating_sub(label.chars().count());
            out.push_str(&" ".repeat(pad));
        }
    }
    out
}

/// The column a click at character `at` along the header landed on.
///
/// The same spacings `header` writes, so a click on `Path` sorts by path rather
/// than by whatever a second copy of the arithmetic would have thought was there.
pub fn column_at(columns: &[Column], widths: &[usize], at: usize) -> Option<Column> {
    let mut left = 0;
    for (index, column) in columns.iter().enumerate() {
        let width = widths.get(index).copied().unwrap_or(0);
        if at >= left && at < left + width {
            return Some(*column);
        }
        left += width + 2;
    }
    None
}

/// The rows the list shows, in the order `sort` puts them.
///
/// A stable sort over the strip's own order, so two documents that tie on the
/// sorted column keep the order the user opened them in rather than swapping
/// places every time the frame is drawn. Names compare without case, because a
/// reader looking for `README` does not want it after `notes` for its capital;
/// the `Modified` column is oldest first ascending, which is the direction a date
/// has.
pub fn order(sort: Sort, docs: &[Doc]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..docs.len()).collect();
    order.sort_by(|a, b| {
        let (left, right) = (&docs[*a], &docs[*b]);
        let ordering = match sort.column {
            Column::Name => left.title.to_lowercase().cmp(&right.title.to_lowercase()),
            Column::Extension => left.extension().cmp(&right.extension()),
            Column::Path => left.folder().cmp(&right.folder()),
            Column::Type => left.language.cmp(right.language),
            Column::Lines => left.lines.cmp(&right.lines),
            Column::Modified => left.modified.cmp(&right.modified),
        };
        match sort.ascending {
            true => ordering,
            false => ordering.reverse(),
        }
    });
    order
}

/// The next row whose name starts with `letter`, after `from`, wrapping.
///
/// The manual's type-to-find: a letter jumps to the next document that starts
/// with it, and pressing the same letter again goes on to the next one, which is
/// what walking from the row after the cursor does. A letter nothing starts with
/// leaves the cursor where it is rather than moving it somewhere arbitrary.
pub fn jump(names: &[String], letter: char, from: usize) -> Option<usize> {
    if names.is_empty() {
        return None;
    }
    let letter = letter.to_lowercase().next()?;
    let start = (from + 1) % names.len();
    for step in 0..names.len() {
        let index = (start + step) % names.len();
        let first = names[index].chars().next()?.to_lowercase().next()?;
        if first == letter {
            return Some(index);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry<'a>(title: &'a str, path: Option<&'a Path>, language: &'a str) -> Doc<'a> {
        Doc {
            title,
            path,
            language,
            lines: 10,
            modified: None,
            active: false,
        }
    }

    fn held(path: &Path) -> PathBuf {
        path.to_path_buf()
    }

    #[test]
    fn every_column_has_a_key_and_a_label_and_no_two_share_one() {
        let mut keys: Vec<&str> = Vec::new();
        let mut labels: Vec<&str> = Vec::new();
        for column in Column::ALL {
            assert!(!keys.contains(&column.key()), "{} twice", column.key());
            assert!(!labels.contains(&column.label()), "{} twice", column.label());
            keys.push(column.key());
            labels.push(column.label());
            assert_eq!(Column::from_key(column.key()), Some(column));
        }
        assert_eq!(Column::from_key("size"), None);
    }

    #[test]
    fn a_click_sorts_by_a_new_column_and_turns_the_one_in_force_round() {
        let sort = Sort::default();
        assert_eq!(sort.column, Column::Name);
        assert!(sort.ascending);
        let by_path = sort.click(Column::Path);
        assert_eq!(by_path.column, Column::Path);
        assert!(by_path.ascending, "a new column starts from the top");
        let reverse = by_path.click(Column::Path);
        assert!(!reverse.ascending, "the same column did not turn round");
        assert_eq!(reverse.click(Column::Path), by_path);
        // And the word it writes reads back, both ways round.
        for sort in [sort, by_path, reverse] {
            assert_eq!(Sort::from_key(&sort.key()), Some(sort));
        }
        assert_eq!(Sort::from_key("-lines").map(|sort| sort.column), Some(Column::Lines));
        assert_eq!(Sort::from_key("size"), None);
    }

    #[test]
    fn a_cell_says_the_document_s_own_fact() {
        let path = PathBuf::from("/tmp/notes/todo.txt");
        let doc = Doc {
            title: "todo.txt",
            path: Some(&path),
            language: "C++",
            lines: 42,
            modified: Some(1_767_300_000),
            active: true,
        };
        assert_eq!(cell(&doc, Column::Name), "todo.txt *");
        assert_eq!(cell(&doc, Column::Extension), "txt");
        assert_eq!(cell(&doc, Column::Path), "/tmp/notes");
        assert_eq!(cell(&doc, Column::Type), "C++");
        assert_eq!(cell(&doc, Column::Lines), "42");
        assert_eq!(cell(&doc, Column::Modified), "2026-01-01 20:40");
        // A buffer that has never been saved has no file, no folder and no date,
        // and says so rather than naming the place it was started from.
        let fresh = entry("new 1", None, "Normal");
        assert_eq!(cell(&fresh, Column::Name), "new 1");
        assert_eq!(cell(&fresh, Column::Extension), "");
        assert_eq!(cell(&fresh, Column::Path), "");
        assert_eq!(cell(&fresh, Column::Modified), "-");
    }

    #[test]
    fn the_order_is_stable_and_follows_the_column_in_force() {
        let a = held(Path::new("/tmp/a/first.txt"));
        let b = held(Path::new("/tmp/b/Second.txt"));
        let c = held(Path::new("/tmp/c/alpha.md"));
        let docs = [
            entry("first.txt", Some(&a), "C++"),
            entry("Second.txt", Some(&b), "C++"),
            entry("alpha.md", Some(&c), "Markdown"),
        ];
        // By name, without case: alpha, first, Second.
        assert_eq!(order(Sort::default(), &docs), vec![2, 0, 1]);
        // The other way round.
        let down = Sort {
            column: Column::Name,
            ascending: false,
        };
        assert_eq!(order(down, &docs), vec![1, 0, 2]);
        // By extension, then by path.
        let ext = Sort {
            column: Column::Extension,
            ascending: true,
        };
        assert_eq!(order(ext, &docs), vec![2, 0, 1]);
        let by_path = Sort {
            column: Column::Path,
            ascending: true,
        };
        assert_eq!(order(by_path, &docs), vec![0, 1, 2]);
        // Two documents that tie keep the strip's order rather than swapping
        // every frame.
        let typecase = Sort {
            column: Column::Type,
            ascending: true,
        };
        assert_eq!(order(typecase, &docs), vec![0, 1, 2]);
    }

    #[test]
    fn the_grid_pads_every_column_and_cuts_a_row_to_the_panel() {
        let path = held(Path::new("/tmp/notes/todo.txt"));
        let docs = [
            entry("todo.txt", Some(&path), "C++"),
            entry("new 1", None, "Normal"),
        ];
        let columns = [Column::Name, Column::Lines];
        let natural = widths(&docs, &columns, 20);
        // The widest cell or the label-plus-arrow, whichever is wider: here
        // `todo.txt` is wider than `Name ▲`.
        assert_eq!(natural[0], "todo.txt".chars().count());
        let first = row(&docs[0], &columns, &natural, 40);
        assert!(first.starts_with("todo.txt"), "{first:?}");
        assert!(first.ends_with("10"), "{first:?}");
        // Cut to the panel's width, with the mark saying it was cut.
        // The `truncate` in `row` cuts the *line*, so a panel narrower than the
        // grid still gets a line that fits.
        let narrow = row(&docs[0], &columns, &natural, 6);
        assert!(narrow.chars().count() <= 6, "{narrow:?}");
        // And a long cell is cut with a mark rather than pushing the next column
        // off the line.
        let long = held(Path::new("/tmp/a-very-long-folder-name/todo.txt"));
        let wide_docs = [entry("todo.txt", Some(&long), "C++")];
        let columns = [Column::Path, Column::Lines];
        let capped = widths(&wide_docs, &columns, 12);
        let line = row(&wide_docs[0], &columns, &capped, 40);
        assert!(line.contains('\u{2026}'), "{line:?}");
        assert!(line.ends_with("10"), "{line:?}");
    }

    #[test]
    fn the_header_marks_the_column_in_force_and_a_click_names_what_it_hit() {
        let path = held(Path::new("/tmp/notes/todo.txt"));
        let docs = [entry("todo.txt", Some(&path), "C++")];
        let columns = [Column::Name, Column::Path];
        let widths = widths(&docs, &columns, 20);
        let head = header(&columns, &widths, Sort::default());
        assert!(head.starts_with("Name \u{25b2}"), "{head:?}");
        assert!(head.contains("Path"), "{head:?}");
        // A click on the first column's own characters names it; the padding of
        // the same column belongs to it too, and the gap between columns belongs
        // to neither.
        assert_eq!(column_at(&columns, &widths, 0), Some(Column::Name));
        assert_eq!(column_at(&columns, &widths, widths[0] - 1), Some(Column::Name));
        assert_eq!(column_at(&columns, &widths, widths[0] + 1), None);
        assert_eq!(
            column_at(&columns, &widths, widths[0] + 2),
            Some(Column::Path)
        );
        assert_eq!(column_at(&columns, &widths, 200), None);
        // And the arrow turns round with the sort.
        let down = Sort {
            column: Column::Name,
            ascending: false,
        };
        assert!(header(&columns, &widths, down).starts_with("Name \u{25bc}"));
    }

    #[test]
    fn a_letter_walks_to_the_next_name_that_starts_with_it() {
        let names: Vec<String> = ["alpha.txt", "beta.txt", "gamma.md", "bar.c"]
            .iter()
            .map(|name| name.to_string())
            .collect();
        // From the top, `b` finds the first `b` after the cursor.
        assert_eq!(jump(&names, 'b', 0), Some(1));
        // Pressing it again walks on, and wraps round to the first `b`.
        assert_eq!(jump(&names, 'b', 1), Some(3));
        assert_eq!(jump(&names, 'b', 3), Some(1));
        // Case does not matter, and a letter nothing starts with leaves the
        // cursor alone.
        assert_eq!(jump(&names, 'A', 3), Some(0));
        assert_eq!(jump(&names, 'z', 0), None);
        assert_eq!(jump(&[], 'a', 0), None);
    }

    #[test]
    fn a_stamp_is_a_date_and_a_time_to_the_minute() {
        // The epoch, and a day later.
        assert_eq!(stamp(0), "1970-01-01 00:00");
        assert_eq!(stamp(86_400 + 3_600 * 9 + 60 * 5), "1970-01-02 09:05");
        // A leap day, which is the one date worth pinning by hand.
        assert_eq!(stamp(951_782_400), "2000-02-29 00:00");
    }
}
