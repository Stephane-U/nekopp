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

//! What a list of search hits says about itself.
//!
//! Both front-ends show the results of Find in Files as a list, one row per
//! matching line. The list is drawn twice -- shaped glyphs in the window, cells
//! in the terminal -- but what a row *says*, and what the header above it
//! counts, is one decision and lives here. A second wording would drift the
//! first time a plural was fixed in one of them, and the drift would be
//! invisible until someone ran both programs side by side.

use nn_core::{Document, Hit, Search};

/// `text` cut to `columns` characters, marking the cut with an ellipsis.
///
/// Characters rather than bytes, because this is what a row can show: a cut
/// made in the middle of a multi-byte character would corrupt the one thing the
/// row exists to say, which is what the file contains.
pub fn truncate(text: &str, columns: usize) -> String {
    if text.chars().count() <= columns {
        return text.to_string();
    }
    let mut out: String = text.chars().take(columns.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The row `hit` is shown as: `name:line: text`, cut to `columns`.
///
/// The file's name rather than its path: a search over one tree returns the same
/// directories on every row, and the row is worth more spent on the line's text.
/// The number is counted from one, as every number a reader sees is.
pub fn row(hit: &Hit, columns: usize) -> String {
    let name = hit
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("?");
    let text = format!("{}:{}: {}", name, hit.line + 1, hit.text.trim());
    truncate(&text, columns)
}

/// "1 hit" or "3 hits", for a search results header.
pub fn hits_noun(count: usize) -> String {
    if count == 1 {
        "1 hit".to_string()
    } else {
        format!("{count} hits")
    }
}

/// "1 result left" or "3 results left", for a list a filter has just narrowed.
pub fn left_noun(count: usize) -> String {
    if count == 1 {
        "1 result left".to_string()
    } else {
        format!("{count} results left")
    }
}

/// "1 file" or "3 files", for a search results header.
pub fn files_noun(count: usize) -> String {
    if count == 1 {
        "1 file".to_string()
    } else {
        format!("{count} files")
    }
}

/// How many different files `hits` came from.
///
/// Sorted and deduplicated rather than collected into a set: the hits arrive in
/// walk order, which groups a file's lines together, so the sort is nearly free
/// and the answer does not depend on a hasher.
pub fn count_files(hits: &[Hit]) -> usize {
    let mut paths: Vec<&std::path::Path> = hits.iter().map(|hit| hit.path.as_path()).collect();
    paths.sort();
    paths.dedup();
    paths.len()
}

/// One row per match `search` finds in `doc`, named after tab `tab`.
///
/// The tab number travels with the row, so a hit in a buffer that has never
/// been saved can be opened by switching to that tab rather than by touching
/// the filesystem -- and an unsaved buffer is named `new N` here rather than in
/// each front-end, so the row says the same thing in both.
pub fn rows_in(doc: &Document, search: &Search, tab: usize) -> Vec<Hit> {
    let path = doc
        .path()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from(format!("new {}", tab + 1)));
    search
        .find_all(doc)
        .into_iter()
        .map(|range| {
            let line = doc.char_to_line(range.start);
            let column = range.start - doc.line_to_char(line);
            Hit {
                path: path.clone(),
                line,
                column,
                text: doc.line(line).trim_end().to_string(),
                tab: Some(tab),
            }
        })
        .collect()
}

/// One row of the results list, as a tree of files and their matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// A file's own row: the name, the path it stands for, and how many lines
    /// the search found in it. `folded` is true when the rows under it are
    /// closed up.
    File {
        path: std::path::PathBuf,
        name: String,
        hits: usize,
        folded: bool,
    },
    /// One match, under the file it came from: the index into the hit list the
    /// tree was built from.
    Hit { hit: usize },
}

/// The rows the tree over `hits` has, with `folded` files closed up.
///
/// The files come in the order their first hit arrived, which is the walk order
/// and therefore the order the flat list showed; grouping does not reorder the
/// tree. A file that is folded keeps its own row and loses the ones under it,
/// which is the whole point of folding: a search over a tree is read file by
/// file, and the file a reader is not in is in the way.
pub fn tree(hits: &[Hit], folded: &std::collections::BTreeSet<std::path::PathBuf>) -> Vec<Node> {
    // The files in first-appearance order: a map would answer "which files" and
    // lose the order a reader watched the search arrive in.
    let mut paths: Vec<&std::path::Path> = Vec::new();
    for hit in hits {
        if !paths.contains(&hit.path.as_path()) {
            paths.push(hit.path.as_path());
        }
    }
    let mut nodes: Vec<Node> = Vec::new();
    for path in paths {
        let mine: Vec<usize> = hits
            .iter()
            .enumerate()
            .filter(|(_, hit)| hit.path == path)
            .map(|(index, _)| index)
            .collect();
        let closed = folded.contains(&path.to_path_buf());
        nodes.push(Node::File {
            path: path.to_path_buf(),
            name: file_name(path),
            hits: mine.len(),
            folded: closed,
        });
        if !closed {
            for index in mine {
                nodes.push(Node::Hit { hit: index });
            }
        }
    }
    nodes
}

/// What a file row calls the file: its name, or the whole row-naming text for a
/// buffer with no path on disk, which [`rows_in`] writes as `new N`.
fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

/// The text of one row of the tree, cut to `columns`.
///
/// A file row says its name and how many lines matched, with a triangle that
/// says whether the rows under it are showing; a hit row is indented under it
/// and names the line from one, so the two are told apart at a glance. The
/// arrow is the one glyph both front-ends can draw: the window has it in its
/// font and a cell grid already uses it for the same job in the menu bar.
pub fn node_text(node: &Node, hits: &[Hit], columns: usize) -> String {
    let text = match node {
        Node::File { name, hits: count, folded, .. } => {
            let arrow = if *folded { '▸' } else { '▾' };
            if *count == 1 {
                format!("{arrow} {name} (1 line)")
            } else {
                format!("{arrow} {name} ({count} lines)")
            }
        }
        Node::Hit { hit } => match hits.get(*hit) {
            Some(hit) => format!("  {}: {}", hit.line + 1, hit.text.trim()),
            None => String::new(),
        },
    };
    truncate(&text, columns)
}

/// The text "Copy" puts on the clipboard for one row.
///
/// A file row copies its name alone: the row stands for the file, and a count
/// pasted into a shell is noise. A hit row copies what the flat list shows --
/// `name:line: text` -- so that a paste into a message still says where the
/// line is.
pub fn copy_text(node: &Node, hits: &[Hit]) -> String {
    match node {
        Node::File { name, .. } => name.clone(),
        Node::Hit { hit } => match hits.get(*hit) {
            Some(hit) => row(hit, usize::MAX),
            None => String::new(),
        },
    }
}

/// The text "Copy all" puts on the clipboard: the tree as it stands, one row
/// per line, without the arrows and the counts.
///
/// What a reader wants from a whole result list is the lines, grouped by file:
/// a name on its own line and the matching lines indented under it, which is
/// something a bug report or a note can be pasted into.
pub fn copy_all(nodes: &[Node], hits: &[Hit]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for node in nodes {
        match node {
            Node::File { name, .. } => lines.push(name.clone()),
            Node::Hit { hit } => {
                if let Some(hit) = hits.get(*hit) {
                    lines.push(format!("  {}: {}", hit.line + 1, hit.text.trim()));
                }
            }
        }
    }
    lines.join("\n")
}

/// The hits from `hits` whose line `search` also matches: Notepad++'s "Find in
/// these results".
///
/// The pattern is searched in the line's text, which is what the row shows and
/// what the reader is looking at; a hit whose stored text is stale -- a file
/// that changed since the search -- is filtered on the text it carries rather
/// than re-read, because narrowing a list is a reading of that list.
pub fn narrow(hits: &[Hit], search: &Search) -> Vec<Hit> {
    hits.iter()
        .filter(|hit| !search.find_in_text(&hit.text).is_empty())
        .cloned()
        .collect()
}

/// The match in `doc` that `hit` stands for, as a range of characters.
///
/// A row is a pointer to a line and a column, and "Replace" on it has to act on
/// the match that produced it rather than on the first match of the line: the
/// line may hold two. `None` when the document has changed since the search --
/// the line is shorter, or what was there is gone -- which the caller reports
/// rather than guessing at.
pub fn target(doc: &Document, hit: &Hit, search: &Search) -> Option<std::ops::Range<usize>> {
    if hit.line >= doc.len_lines() {
        return None;
    }
    let line = doc.line(hit.line);
    let start = search
        .find_in_text(&line)
        .into_iter()
        .find(|range| range.start == hit.column)?;
    let base = doc.line_to_char(hit.line);
    Some(base + start.start..base + start.end)
}

/// The plain header: how many results, in how many files.
///
/// "No results" rather than "0 results in 0 files", because an empty list is the
/// one case where the count is not what the reader is asking.
pub fn summary(hits: &[Hit]) -> String {
    match hits.len() {
        0 => "No results".to_string(),
        1 => format!("1 result in {}", files_noun(count_files(hits))),
        count => format!("{count} results in {}", files_noun(count_files(hits))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn hit(path: &str, line: usize, text: &str) -> Hit {
        Hit {
            path: PathBuf::from(path),
            line,
            column: 0,
            text: text.to_string(),
            tab: None,
        }
    }

    #[test]
    fn truncate_marks_the_cut() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abc", 4), "abc");
        // A cut made without leaving room for the mark is the mark alone, not a
        // row one character wider than it was asked for.
        assert_eq!(truncate("abcdef", 1), "…");
        assert_eq!(truncate("abcdef", 0), "…");
    }

    #[test]
    fn truncating_counts_characters_not_bytes() {
        // Three characters that take six bytes: a row of four has room for
        // three of them and the mark.
        assert_eq!(truncate("ééé", 4), "ééé");
        assert_eq!(truncate("ééééé", 4), "ééé…");
    }

    #[test]
    fn a_row_names_the_file_and_counts_the_line_from_one() {
        let one = hit("/tmp/dir/a.rs", 4, "  let x = 1;\n");
        // The line's text is trimmed, as the window has always shown it: the row
        // is a pointer to the line, not a copy of its indentation.
        assert_eq!(row(&one, 80), "a.rs:5: let x = 1;");
        assert_eq!(row(&one, 10), "a.rs:5: l…");
    }

    #[test]
    fn the_left_overs_agree_with_their_counts() {
        assert_eq!(left_noun(0), "0 results left");
        assert_eq!(left_noun(1), "1 result left");
        assert_eq!(left_noun(3), "3 results left");
    }

    #[test]
    fn the_nouns_agree_with_their_counts() {
        assert_eq!(hits_noun(0), "0 hits");
        assert_eq!(hits_noun(1), "1 hit");
        assert_eq!(hits_noun(3), "3 hits");
        assert_eq!(files_noun(1), "1 file");
        assert_eq!(files_noun(2), "2 files");
    }

    #[test]
    fn rows_from_a_buffer_name_it_and_carry_its_tab() {
        let text = "one needle\ntwo\nthree needle\n";
        let doc = Document::from_text(text);
        let search = Search::new("needle", nn_core::SearchOptions::default()).expect("pattern");
        let rows = rows_in(&doc, &search, 1);
        assert_eq!(rows.len(), 2);
        // No path on disk, so the buffer is named by its place in the strip --
        // counted from one, as every number a reader sees is.
        assert_eq!(rows[0].path, PathBuf::from("new 2"));
        assert_eq!(rows[0].line, 0);
        assert_eq!(rows[1].line, 2);
        assert_eq!(rows[1].column, 6);
        // The row is a pointer to the line, so its text is that line.
        assert_eq!(rows[1].text, "three needle");
        // And the tab it came from travels with it, which is what lets a hit in
        // a buffer nobody saved be opened by switching to it.
        assert_eq!(rows[0].tab, Some(1));
    }

    #[test]
    fn the_tree_groups_a_file_s_own_lines_under_it() {
        // Walk order, two files, the first reached twice: the tree keeps both
        // facts -- which file is first, and which line belongs to which.
        let hits = [
            hit("/tmp/dir/a.rs", 4, "let x = needle;"),
            hit("/tmp/dir/b.rs", 0, "needle here"),
            hit("/tmp/dir/a.rs", 9, "needle again"),
        ];
        let nodes = tree(&hits, &std::collections::BTreeSet::new());
        assert_eq!(
            nodes,
            vec![
                Node::File {
                    path: PathBuf::from("/tmp/dir/a.rs"),
                    name: "a.rs".to_string(),
                    hits: 2,
                    folded: false,
                },
                Node::Hit { hit: 0 },
                Node::Hit { hit: 2 },
                Node::File {
                    path: PathBuf::from("/tmp/dir/b.rs"),
                    name: "b.rs".to_string(),
                    hits: 1,
                    folded: false,
                },
                Node::Hit { hit: 1 },
            ]
        );
        // A file that was not reached is not a row, and an empty list is no rows.
        assert!(tree(&[], &std::collections::BTreeSet::new()).is_empty());
    }

    #[test]
    fn a_folded_file_keeps_its_row_and_loses_the_ones_under_it() {
        let hits = [
            hit("/tmp/dir/a.rs", 4, "one"),
            hit("/tmp/dir/a.rs", 9, "two"),
            hit("/tmp/dir/b.rs", 0, "three"),
        ];
        let folded = std::collections::BTreeSet::from([PathBuf::from("/tmp/dir/a.rs")]);
        let nodes = tree(&hits, &folded);
        // The folded file keeps its row, the other file keeps its row and the
        // one line under it, and the two lines inside the fold are gone.
        assert_eq!(nodes.len(), 3, "{nodes:?}");
        assert!(matches!(
            &nodes[0],
            Node::File { folded: true, hits: 2, .. }
        ));
        assert_eq!(
            nodes[1],
            Node::File {
                path: PathBuf::from("/tmp/dir/b.rs"),
                name: "b.rs".to_string(),
                hits: 1,
                folded: false,
            }
        );
        assert_eq!(nodes[2], Node::Hit { hit: 2 });
    }

    #[test]
    fn a_file_row_says_its_count_and_an_indented_hit_names_the_line() {
        let hits = [
            hit("/tmp/dir/a.rs", 4, "  let x = 1;\n"),
            hit("/tmp/dir/a.rs", 9, "  let y = 2;\n"),
        ];
        let nodes = tree(&hits, &std::collections::BTreeSet::new());
        assert_eq!(node_text(&nodes[0], &hits, 80), "▾ a.rs (2 lines)");
        assert_eq!(node_text(&nodes[1], &hits, 80), "  5: let x = 1;");
        // One line is one line, not "1 lines".
        let one = [hit("/tmp/dir/b.rs", 0, "x")];
        let nodes = tree(&one, &std::collections::BTreeSet::new());
        assert_eq!(node_text(&nodes[0], &one, 80), "▾ b.rs (1 line)");
        // A folded file shows the other triangle, because the row is the one
        // place the state can be read from.
        let folded = std::collections::BTreeSet::from([PathBuf::from("/tmp/dir/b.rs")]);
        let nodes = tree(&one, &folded);
        assert_eq!(node_text(&nodes[0], &one, 80), "▸ b.rs (1 line)");
        // And a long line is cut with the mark, like every other row here.
        assert!(node_text(&nodes[0], &one, 6).ends_with('…'));
    }

    #[test]
    fn a_buffer_with_no_path_is_named_by_the_row_rows_in_gave_it() {
        // `rows_in` names an unsaved buffer `new N`, which is a path with no
        // file name in it: the row has to show the whole thing rather than `?`.
        let hits = [Hit {
            path: PathBuf::from("new 2"),
            line: 0,
            column: 0,
            text: "needle".to_string(),
            tab: Some(1),
        }];
        let nodes = tree(&hits, &std::collections::BTreeSet::new());
        assert_eq!(node_text(&nodes[0], &hits, 80), "▾ new 2 (1 line)");
    }

    #[test]
    fn copy_takes_the_name_from_a_file_row_and_the_whole_row_from_a_hit() {
        let hits = [
            hit("/tmp/dir/a.rs", 4, "  let needle = 1;"),
            hit("/tmp/dir/a.rs", 9, "  let other = 2;"),
        ];
        let nodes = tree(&hits, &std::collections::BTreeSet::new());
        assert_eq!(copy_text(&nodes[0], &hits), "a.rs");
        assert_eq!(copy_text(&nodes[1], &hits), "a.rs:5: let needle = 1;");
        // "Copy all" is the tree without the arrows and the counts: a name, then
        // its lines indented under it.
        assert_eq!(
            copy_all(&nodes, &hits),
            "a.rs\n  5: let needle = 1;\n  10: let other = 2;"
        );
        // A folded row is copied as it stands, which means its lines go.
        let folded = std::collections::BTreeSet::from([PathBuf::from("/tmp/dir/a.rs")]);
        assert_eq!(copy_all(&tree(&hits, &folded), &hits), "a.rs");
    }

    #[test]
    fn narrowing_keeps_the_lines_that_match_and_drops_the_rest() {
        let hits = [
            hit("/tmp/dir/a.rs", 0, "let needle = 1;"),
            hit("/tmp/dir/a.rs", 1, "let other = 2;"),
            hit("/tmp/dir/b.rs", 0, "needle and other"),
        ];
        let search = Search::new("needle", nn_core::SearchOptions::default()).expect("pattern");
        let kept = narrow(&hits, &search);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(|hit| hit.text.contains("needle")));
        // The rows survive intact, which is what lets a narrowed list still open
        // the lines it kept.
        assert_eq!(kept[1].path, PathBuf::from("/tmp/dir/b.rs"));
        // A pattern nothing matches empties the list rather than keeping it.
        let none = Search::new("absent", nn_core::SearchOptions::default()).expect("pattern");
        assert!(narrow(&hits, &none).is_empty());
    }

    #[test]
    fn the_target_of_a_hit_is_the_match_at_its_column_and_nothing_else() {
        let text = "one needle two needle\nsecond line\n";
        let doc = Document::from_text(text);
        let search = Search::new("needle", nn_core::SearchOptions::default()).expect("pattern");
        let hits = rows_in(&doc, &search, 0);
        assert_eq!(hits.len(), 2);
        // The second match on the first line, not the first one: the row knows
        // which of them it came from.
        let range = target(&doc, &hits[1], &search).expect("a target");
        assert_eq!(&doc.text()[range.clone()], "needle");
        assert_eq!(range.start, 15);
        // A row whose line has moved on has no target, and says so rather than
        // replacing the wrong thing.
        let stale = Hit {
            path: hits[0].path.clone(),
            line: 1,
            column: 40,
            text: "second line".to_string(),
            tab: None,
        };
        assert_eq!(target(&doc, &stale, &search), None);
        let past = Hit {
            line: 99,
            ..hits[0].clone()
        };
        assert_eq!(target(&doc, &past, &search), None);
    }

    #[test]
    fn the_summary_counts_results_and_the_files_they_came_from() {
        assert_eq!(summary(&[]), "No results");
        assert_eq!(summary(&[hit("/tmp/a.rs", 0, "x")]), "1 result in 1 file");
        let two_files = [
            hit("/tmp/a.rs", 0, "x"),
            hit("/tmp/a.rs", 1, "y"),
            hit("/tmp/b.rs", 0, "z"),
        ];
        assert_eq!(summary(&two_files), "3 results in 2 files");
        // One file reached twice is one file.
        assert_eq!(
            summary(&[hit("/tmp/a.rs", 0, "x"), hit("/tmp/a.rs", 9, "y")]),
            "2 results in 1 file"
        );
    }
}
