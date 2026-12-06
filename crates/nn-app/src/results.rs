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

//! The find-in-files results panel.
//!
//! A docked list along the bottom edge, above the status bar, the way
//! Notepad++'s "Find result" window sits. It shows one row per matching line,
//! `path:line: text`, and clicking a row opens that file at that line.
//!
//! The panel is a fixed number of rows tall rather than resizable: a drag handle
//! is a whole interaction to build and test, and eight rows is enough to see
//! whether the search found the right thing. `PageUp`/`PageDown` scroll it.
//!
//! The rows are a tree, `nn_shared::results::tree`'s: a file's own row, then the
//! lines it matched, indented under it. A click on a file's row folds the lines
//! under it away and a click again brings them back; a click on a line opens the
//! file at that line, which is what a click always did. The four rows
//! Notepad++'s Find result window offers on a right click are the panel's own:
//! [`ResultsPanel::copy_row`], [`ResultsPanel::copy_all`],
//! [`ResultsPanel::narrow`] and the `Replace in This Result` command, which the
//! shell runs because it needs a document.
//!
//! Shaping is the expensive part, so the row buffers are rebuilt only when the
//! hit list, the scroll offset, or the panel width changes. A frame where
//! nothing moved costs one rectangle and no text work.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use glyphon::{TextArea, TextBounds};
use std::collections::BTreeSet;
use std::path::PathBuf;

use nn_core::Hit;
use nn_core::Search;
use nn_shared::results::{copy_all, copy_text, narrow, node_text, summary, tree, Node};

use crate::layout::Rect;
use crate::quad::QuadRenderer;
use crate::theme::{Theme, ToGpu};

/// How many rows the panel shows at once.
const VISIBLE_ROWS: usize = 8;

/// The docked results list.
pub struct ResultsPanel {
    hits: Vec<Hit>,
    /// The files whose rows are closed up, by path.
    folded: BTreeSet<PathBuf>,
    /// The rows the tree makes of `hits` and `folded`.
    nodes: Vec<Node>,
    /// The row the last click landed on, which is what the four context rows act
    /// on: a right click names the row it was opened over.
    current: Option<usize>,
    /// Index of the first visible hit.
    scroll: usize,
    open: bool,
    /// One shaped buffer per visible row.
    rows: Vec<Buffer>,
    /// The text currently shaped into each row, so a reshape is skipped when
    /// nothing changed.
    shaped: Vec<String>,
    /// How many rows the dock's thickness leaves room for.
    ///
    /// [`VISIBLE_ROWS`] until the panel is fitted to a rectangle: a panel on the
    /// bottom edge is as tall as the reader made it, and a list that kept eight
    /// rows whatever its height would leave the rest of the band empty.
    visible: usize,
    /// What the rows were shaped for: (hit count, scroll, width in chars, rows).
    shaped_key: (usize, usize, usize, usize),
    header: Buffer,
    header_text: String,
    header_shaped: String,
    metrics: Metrics,
    family: Family<'static>,
    char_width: f32,
}

impl ResultsPanel {
    /// Builds a closed panel.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        let mut header = Buffer::new_empty(metrics);
        header.set_size(None, None);
        header.set_text("", &Attrs::new().family(family), Shaping::Basic, None);
        Self {
            hits: Vec::new(),
            folded: BTreeSet::new(),
            nodes: Vec::new(),
            current: None,
            scroll: 0,
            open: false,
            rows: Vec::new(),
            shaped: Vec::new(),
            visible: VISIBLE_ROWS,
            shaped_key: (usize::MAX, usize::MAX, usize::MAX, usize::MAX),
            header,
            header_text: String::new(),
            header_shaped: String::new(),
            metrics,
            family,
            char_width,
        }
    }

    /// Rebuilds the list at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        // Everything in this widget that is counted in characters -- a tab's
        // width, the column a value starts in, the box around a row -- is
        // measured with `char_width`, so the width has to grow with the text or
        // the box stays the size the window opened at and the labels run out of
        // it.
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.header.set_metrics(metrics);
        for row in &mut self.rows {
            row.set_metrics(metrics);
        }
    }

    /// Replaces the hit list and opens the panel.
    pub fn set_hits(&mut self, hits: Vec<Hit>) {
        self.set_hits_named(hits, String::new());
    }

    /// Replaces the hit list and opens the panel under a header of the
    /// caller's choosing.
    ///
    /// Find in Files writes its own summary -- hits, files, and how many files
    /// were searched -- and "Find All in Current Document" writes
    /// `Search "x" (3 hits in 1 file)`, which is Notepad++'s wording. An empty
    /// header falls back to the plain count.
    pub fn set_hits_named(&mut self, hits: Vec<Hit>, header: String) {
        // The plain count is `nn-shared`'s, so the terminal's panel says the same
        // thing over the same list; a caller with something more to say -- which
        // search this was, and how many files it looked in -- passes its own.
        self.header_text = if header.is_empty() {
            summary(&hits)
        } else {
            header
        };
        self.hits = hits;
        // A new search is a new tree: the folds of the last one name files this
        // search may not have found, and a fold nobody can see the reason for is
        // a row that will not open.
        self.folded.clear();
        self.rebuild();
        self.current = None;
        self.scroll = 0;
        self.open = true;
        self.shaped_key = (usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    }

    /// Rebuilds the rows over the hits and the folds.
    fn rebuild(&mut self) {
        self.nodes = tree(&self.hits, &self.folded);
    }

    /// The row at `index`, for a caller that has one from a click.
    pub fn node(&self, index: usize) -> Option<&Node> {
        self.nodes.get(index)
    }

    /// The row the last click stood on.
    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// Remembers which row a click landed on, which is what the context rows act
    /// on.
    pub fn set_current(&mut self, index: usize) {
        self.current = Some(index);
    }

    /// Folds the rows of file `path` away, or brings them back.
    pub fn toggle_fold(&mut self, path: &std::path::Path) {
        if !self.folded.remove(path) {
            self.folded.insert(path.to_path_buf());
        }
        self.rebuild();
        let most = self.nodes.len().saturating_sub(self.visible);
        self.scroll = self.scroll.min(most);
        self.shaped_key = (usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    }

    /// What "Copy Result Row" puts on the clipboard.
    pub fn copy_row(&self) -> Option<String> {
        let index = self.current?;
        self.nodes
            .get(index)
            .map(|node| copy_text(node, &self.hits))
    }

    /// What "Copy All Results" puts on the clipboard.
    pub fn copy_all(&self) -> String {
        copy_all(&self.nodes, &self.hits)
    }

    /// Keeps only the rows whose line `search` also matches, and says how many
    /// are left.
    pub fn narrow(&mut self, search: &Search) -> usize {
        self.hits = narrow(&self.hits, search);
        // The header counts what is under it, and a filter is exactly the
        // moment that count stops being true: a named header written by the
        // command that filled the list is replaced by the plain count, which is
        // the one number the reader is checking.
        self.header_text = summary(&self.hits);
        self.rebuild();
        self.current = None;
        self.scroll = 0;
        self.shaped_key = (usize::MAX, usize::MAX, usize::MAX, usize::MAX);
        self.hits.len()
    }

    /// Closes the panel and drops the results.
    pub fn close(&mut self) {
        self.open = false;
        self.hits.clear();
        self.folded.clear();
        self.nodes.clear();
        self.current = None;
        self.scroll = 0;
        self.rows.clear();
        self.shaped.clear();
        self.shaped_key = (usize::MAX, usize::MAX, usize::MAX, usize::MAX);
    }

    /// Whether the panel is showing.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether the panel has anything to draw.
    ///
    /// A search that found nothing still writes its header -- "No results" --
    /// so an open panel with no rows is only empty before the first search,
    /// which is the case the dock leaves the band out for.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.header_text.is_empty()
    }

    /// The hits, for the click handler.
    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    /// How many rows the panel shows.
    pub fn visible(&self) -> usize {
        self.visible
    }

    /// The height the panel asks for when nobody has made it another size.
    pub fn height(&self, line_height: f32) -> f32 {
        if !self.open {
            return 0.0;
        }
        let rows = self.nodes.len().min(self.visible) as f32;
        line_height * (rows + 1.0) + 6.0
    }

    /// Says how tall the rectangle the dock gave the panel is, in rows.
    ///
    /// A panel on the bottom edge is as tall as the reader dragged it to be, so
    /// the row count is the rectangle's answer rather than a constant: a band
    /// twenty rows tall that drew eight would leave the rest of itself empty.
    pub fn fit(&mut self, height: f32) {
        let line_height = self.metrics.line_height;
        let rows = (((height - 6.0) / line_height).floor() as usize).max(1);
        if rows == self.visible {
            return;
        }
        self.visible = rows;
        self.shaped_key = (usize::MAX, usize::MAX, usize::MAX, usize::MAX);
        let max = self.nodes.len().saturating_sub(self.visible);
        self.scroll = self.scroll.min(max);
    }

    /// Scrolls the list by `delta` rows.
    pub fn scroll_by(&mut self, delta: isize) {
        let max = self.nodes.len().saturating_sub(self.visible);
        let next = (self.scroll as isize + delta).clamp(0, max as isize);
        self.scroll = next as usize;
    }

    /// The hit index under `y` inside `area`, the rectangle the panel draws in.
    pub fn node_at(&self, y: f32, area: Rect, line_height: f32) -> Option<usize> {
        if !self.open {
            return None;
        }
        let first = area.y + line_height + 3.0;
        if y < first {
            return None;
        }
        let row = ((y - first) / line_height) as usize;
        if row >= self.visible {
            return None;
        }
        let index = self.scroll + row;
        (index < self.nodes.len()).then_some(index)
    }

    /// Rebuilds the shaped rows if anything they depend on changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem, width: f32) {
        if !self.open {
            return;
        }
        let columns = ((width - 16.0) / self.char_width).max(8.0) as usize;
        let key = (self.nodes.len(), self.scroll, columns, self.visible);
        if key == self.shaped_key {
            return;
        }
        self.shaped_key = key;

        if self.header_text != self.header_shaped {
            self.header.set_text(
                &self.header_text,
                &Attrs::new().family(self.family),
                Shaping::Basic,
                None,
            );
            self.header.shape_until_scroll(font_system, false);
            self.header_shaped.clone_from(&self.header_text);
        }

        let visible = self.nodes.len().min(self.visible);
        self.rows.resize_with(visible, || {
            let mut buffer = Buffer::new_empty(self.metrics);
            buffer.set_size(None, None);
            buffer
        });
        self.shaped.resize(visible, String::new());
        for row in 0..visible {
            let text = self.row_text(self.scroll + row, columns);
            if self.shaped[row] == text {
                continue;
            }
            self.rows[row].set_text(
                &text,
                &Attrs::new().family(self.family),
                Shaping::Basic,
                None,
            );
            self.rows[row].shape_until_scroll(font_system, false);
            self.shaped[row].clone_from(&text);
        }
    }

    /// The display text of row `index`, cut to `columns`.
    fn row_text(&self, index: usize, columns: usize) -> String {
        match self.nodes.get(index) {
            Some(node) => node_text(node, &self.hits, columns),
            None => String::new(),
        }
    }

    /// Queues the panel background and its top border.
    pub fn push_quads(
        &self,
        quads: &mut QuadRenderer,
        area: Rect,
        theme: &Theme,
    ) {
        if !self.open {
            return;
        }
        quads.push(
            area.x,
            area.y,
            area.width,
            area.height,
            theme.bar_background.to_linear(),
        );
        quads.push(area.x, area.y, area.width, 1.0, theme.bar_border.to_linear());
    }

    /// The text areas of the header and the visible rows.
    pub fn text_areas<'a>(
        &'a self,
        area: Rect,
        line_height: f32,
        padding: f32,
        theme: &Theme,
    ) -> Vec<TextArea<'a>> {
        if !self.open {
            return Vec::new();
        }
        let top = area.y;
        let bounds = TextBounds {
            left: area.x as i32,
            top: area.y as i32,
            right: (area.x + area.width) as i32,
            bottom: (area.y + area.height) as i32,
        };
        let mut areas = Vec::with_capacity(self.rows.len() + 1);
        areas.push(TextArea {
            buffer: &self.header,
            left: area.x + padding,
            top: top + 3.0,
            scale: 1.0,
            bounds,
            default_color: theme.bar_label.to_cosmic(),
            custom_glyphs: &[],
        });
        for (row, buffer) in self.rows.iter().enumerate() {
            areas.push(TextArea {
                buffer,
                left: area.x + padding,
                top: top + line_height + 3.0 + row as f32 * line_height,
                scale: 1.0,
                bounds,
                default_color: theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            });
        }
        areas
    }

    /// The metrics the panel was built with.
    pub fn metrics(&self) -> Metrics {
        self.metrics
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn panel() -> ResultsPanel {
        ResultsPanel::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    fn hit(line: usize) -> Hit {
        Hit {
            path: PathBuf::from("/tmp/a.rs"),
            line,
            column: 0,
            text: format!("line {line}"),
            tab: None,
        }
    }

    /// The same line, in another file, so a tree of two branches can be built.
    fn other(line: usize) -> Hit {
        Hit {
            path: PathBuf::from("/tmp/b.rs"),
            ..hit(line)
        }
    }

    #[test]
    fn a_closed_panel_takes_no_space() {
        assert_eq!(panel().height(20.0), 0.0);
    }

    #[test]
    fn an_open_panel_is_a_header_plus_rows() {
        let mut p = panel();
        p.set_hits(vec![hit(0), hit(1)]);
        // The header, the file's own row, and the two lines under it.
        assert_eq!(p.height(20.0), 20.0 * 4.0 + 6.0);
    }

    #[test]
    fn the_panel_caps_at_the_visible_row_count() {
        let mut p = panel();
        p.set_hits((0..100).map(hit).collect());
        assert_eq!(p.height(20.0), 20.0 * (VISIBLE_ROWS as f32 + 1.0) + 6.0);
    }

    #[test]
    fn the_header_counts_results_and_files() {
        let mut p = panel();
        p.set_hits(vec![hit(0), hit(1)]);
        assert_eq!(p.header_text, "2 results in 1 file");
    }

    #[test]
    fn a_named_header_is_used_as_it_stands() {
        let mut p = panel();
        p.set_hits_named(
            vec![hit(0), hit(1), hit(2)],
            "Search \"fn\" (3 hits, 1 file)".to_string(),
        );
        assert_eq!(p.header_text, "Search \"fn\" (3 hits, 1 file)");
        assert!(p.is_open());
    }

    #[test]
    fn an_empty_result_set_says_so() {
        let mut p = panel();
        p.set_hits(Vec::new());
        assert_eq!(p.header_text, "No results");
        assert!(p.is_open());
    }

    #[test]
    fn the_panel_fills_the_band_the_dock_gave_it() {
        let mut p = panel();
        p.set_hits((0..20).map(hit).collect());
        // Eight rows is what it asks for when nobody has dragged it.
        assert_eq!(p.visible(), VISIBLE_ROWS);
        let mut fonts = FontSystem::new();
        p.prepare(&mut fonts, 800.0);
        assert_eq!(p.rows.len(), 8);
        // A thicker band shows more of the same list: 200 pixels at 20 a row is
        // eight rows and a header, and the rows are shaped for it.
        p.fit(200.0);
        assert_eq!(p.visible(), 9);
        p.prepare(&mut fonts, 800.0);
        assert_eq!(p.rows.len(), 9);
        // A thinner one shows fewer, and a scroll past the new end is pulled
        // back rather than left pointing at rows nobody can see.
        p.scroll_by(100);
        assert_eq!(p.scroll, 21 - 9);
        p.fit(80.0);
        assert_eq!(p.visible(), 3);
        // The scroll stays where it was while the list still reaches it; a
        // second scroll is clamped to the shorter window.
        assert_eq!(p.scroll, 12);
        p.scroll_by(100);
        assert_eq!(p.scroll, 21 - 3);
        // And a band too thin for even one row still answers with one, because a
        // panel with no rows is a panel nothing can be read in.
        p.fit(2.0);
        assert_eq!(p.visible(), 1);
    }

    #[test]
    fn scrolling_clamps_to_the_list() {
        let mut p = panel();
        p.set_hits((0..20).map(hit).collect());
        p.scroll_by(-5);
        assert_eq!(p.scroll, 0);
        p.scroll_by(100);
        // Twenty lines and their file: twenty-one rows, eight of them on screen.
        assert_eq!(p.scroll, 21 - VISIBLE_ROWS);
    }

    #[test]
    fn node_at_maps_a_row_to_a_row_of_the_tree() {
        let mut p = panel();
        p.set_hits((0..20).map(hit).collect());
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 200.0,
        };
        assert_eq!(p.node_at(23.0 + 5.0, area, 20.0), Some(0));
        assert_eq!(p.node_at(23.0 + 20.0 * 2.0, area, 20.0), Some(2));
        assert_eq!(p.node_at(5.0, area, 20.0), None);
        // The first row is the file and the second its first line.
        assert!(matches!(
            p.node(0),
            Some(nn_shared::results::Node::File { .. })
        ));
        assert!(matches!(
            p.node(1),
            Some(nn_shared::results::Node::Hit { hit: 0 })
        ));
    }

    #[test]
    fn node_at_follows_the_scroll() {
        let mut p = panel();
        p.set_hits((0..20).map(hit).collect());
        p.scroll_by(4);
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 200.0,
        };
        assert_eq!(p.node_at(23.0, area, 20.0), Some(4));
    }

    #[test]
    fn node_at_past_the_end_is_none() {
        let mut p = panel();
        p.set_hits(vec![hit(0)]);
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 200.0,
        };
        assert_eq!(p.node_at(23.0 + 20.0 * 3.0, area, 20.0), None);
    }

    #[test]
    fn a_click_on_a_file_row_folds_the_lines_under_it() {
        let mut p = panel();
        p.set_hits(vec![hit(0), other(1)]);
        // The header is drawn above the rows rather than into them, so row zero
        // is the first file: a.rs, its line, b.rs, its line.
        assert_eq!(p.row_text(0, 80), "▾ a.rs (1 line)");
        p.toggle_fold(std::path::Path::new("/tmp/a.rs"));
        assert_eq!(p.row_text(0, 80), "▸ a.rs (1 line)");
        assert_eq!(
            p.row_text(1, 80),
            "▾ b.rs (1 line)",
            "the branch under a fold closes up"
        );
        p.toggle_fold(std::path::Path::new("/tmp/a.rs"));
        assert_eq!(p.row_text(0, 80), "▾ a.rs (1 line)");
        assert_eq!(p.row_text(1, 80), "  1: line 0");
    }

    #[test]
    fn the_three_copy_and_narrow_rows_answer_over_the_tree() {
        let mut p = panel();
        p.set_hits(vec![hit(0), hit(1), other(7)]);
        // Nothing clicked yet, so there is no row to copy.
        assert_eq!(p.copy_row(), None);
        p.set_current(1);
        assert_eq!(p.copy_row().as_deref(), Some("a.rs:1: line 0"));
        p.set_current(0);
        assert_eq!(p.copy_row().as_deref(), Some("a.rs"));
        assert_eq!(
            p.copy_all(),
            "a.rs\n  1: line 0\n  2: line 1\nb.rs\n  8: line 7"
        );
        let search = Search::new("line 1", nn_core::SearchOptions::default()).expect("pattern");
        assert_eq!(p.narrow(&search), 1);
        assert_eq!(p.header_text, "1 result in 1 file");
        // The row a narrower list no longer has is not the row the menu acts on.
        assert_eq!(p.copy_row(), None);
    }

    #[test]
    fn closing_drops_the_results() {
        let mut p = panel();
        p.set_hits(vec![hit(0)]);
        p.close();
        assert!(!p.is_open());
        assert!(p.hits().is_empty());
        assert_eq!(p.height(20.0), 0.0);
    }

    #[test]
    fn a_file_row_says_its_count_and_a_line_names_the_line_from_one() {
        let mut p = panel();
        p.set_hits(vec![hit(4)]);
        assert_eq!(p.row_text(0, 80), "▾ a.rs (1 line)");
        assert_eq!(p.row_text(1, 80), "  5: line 4");
    }
}
