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

//! The Document List, docked: the open documents as a grid with a header that
//! sorts.
//!
//! The same panel the terminal docks, drawn with quads: a title, a header row of
//! column names, and one line per document in the order the sort puts them. What
//! a row says and which column a click on the header lands on are
//! [`nn_shared::doclist`]'s, so the two front-ends draw the same grid and sort by
//! the same rule.
//!
//! A press on a row switches to the document it names and leaves the panel up --
//! the manual's panel, not the picker the command used to open. A press on the
//! header sorts, and the same column twice turns the order round. The columns and
//! the order are handed back to the shell, which writes them to the settings
//! file, because a list that forgot its arrangement at the next start would undo
//! work the reader did on purpose.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use glyphon::{TextArea, TextBounds};

use nn_shared::doclist::{self, Column, Doc, Row, Sort};

use crate::quad::QuadRenderer;
use crate::theme::{Theme, ToGpu};

/// How many rows the panel shows at once.
const VISIBLE_ROWS: usize = 8;

/// The widest a single column gets, in characters: a path can be a hundred
/// characters, and a column that wide would push the others off the panel.
const MAX_COLUMN: usize = 15;

/// What the panel's first line says.
pub const HEADER: &str = "Document List";

/// The docked list of open documents.
pub struct DocumentPanel {
    rows: Vec<Row>,
    /// The strip's indices in the order on screen.
    order: Vec<usize>,
    columns: Vec<Column>,
    sort: Sort,
    /// The screen row the last click landed on, which is the document in front
    /// as far as the panel is concerned.
    current: usize,
    /// Index of the first visible row of `order`.
    scroll: usize,
    open: bool,
    /// A column or the order changed, waiting for the shell to write it down.
    edited: bool,
    rows_shaped: Vec<Buffer>,
    shaped: Vec<String>,
    /// What the rows were shaped for: (order, scroll, columns shown, width).
    shaped_key: (usize, usize, usize, usize),
    title: Buffer,
    title_shaped: String,
    header: Buffer,
    header_shaped: String,
    metrics: Metrics,
    family: Family<'static>,
    char_width: f32,
}

impl DocumentPanel {
    /// Builds a closed panel.
    pub fn new(metrics: Metrics, family: Family<'static>, char_width: f32) -> Self {
        let mut title = Buffer::new_empty(metrics);
        title.set_size(None, None);
        title.set_text("", &Attrs::new().family(family), Shaping::Basic, None);
        let mut header = Buffer::new_empty(metrics);
        header.set_size(None, None);
        header.set_text("", &Attrs::new().family(family), Shaping::Basic, None);
        Self {
            rows: Vec::new(),
            order: Vec::new(),
            columns: vec![Column::Name],
            sort: Sort::default(),
            current: 0,
            scroll: 0,
            open: false,
            edited: false,
            rows_shaped: Vec::new(),
            shaped: Vec::new(),
            shaped_key: (usize::MAX, usize::MAX, usize::MAX, usize::MAX),
            title,
            title_shaped: String::new(),
            header,
            header_shaped: String::new(),
            metrics,
            family,
            char_width,
        }
    }

    /// Rebuilds the panel at a new display density.
    pub fn set_metrics(&mut self, metrics: Metrics) {
        if metrics == self.metrics {
            return;
        }
        self.char_width *= metrics.line_height / self.metrics.line_height;
        self.metrics = metrics;
        self.title.set_metrics(metrics);
        self.header.set_metrics(metrics);
        for row in &mut self.rows_shaped {
            row.set_metrics(metrics);
        }
    }

    /// Whether the panel is on screen.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The columns on show, left to right.
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// The order in force.
    pub fn sort(&self) -> Sort {
        self.sort
    }

    /// The columns and the order, and `None` while neither has changed.
    pub fn take_edit(&mut self) -> Option<(Vec<Column>, Sort)> {
        std::mem::take(&mut self.edited).then(|| (self.columns.clone(), self.sort))
    }

    /// Shows the panel with the columns and the order the settings name.
    pub fn set_view(&mut self, columns: Vec<Column>, sort: Sort) {
        self.columns = if columns.is_empty() {
            vec![Column::Name]
        } else {
            columns
        };
        self.sort = sort;
    }

    /// Opens the panel, or puts it away.
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.current = self.rows.len().min(1).saturating_sub(1);
            self.scroll = 0;
        }
    }

    /// Closes the panel.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Takes the strip as it now stands, keeping the screen row where it was.
    pub fn refresh(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.resort();
    }

    /// Sorts the strip's indices into the order on screen.
    fn resort(&mut self) {
        let docs: Vec<Doc> = self.rows.iter().map(Row::doc).collect();
        self.order = doclist::order(self.sort, &docs);
        if self.current >= self.visible() {
            self.current = self.visible().saturating_sub(1);
        }
    }

    /// How many rows the panel shows, given the documents it has.
    fn visible(&self) -> usize {
        self.order.len().min(VISIBLE_ROWS)
    }

    /// The height the panel occupies.
    pub fn height(&self, line_height: f32) -> f32 {
        if !self.open || self.order.is_empty() {
            return 0.0;
        }
        line_height * (self.visible() as f32 + 2.0) + 6.0
    }

    /// The document the screen row `row` stands for.
    fn tab_of(&self, row: usize) -> Option<usize> {
        let at = self.scroll + row;
        self.order.get(at).map(|index| self.rows[*index].tab)
    }

    /// The tab under `(x, y)`, where `top` is the panel's top edge.
    ///
    /// The first line is the title and the second the header, so a press there is
    /// not a row: the header's own hit test is [`DocumentPanel::column_at`].
    pub fn tab_at(&self, y: f32, top: f32, line_height: f32) -> Option<usize> {
        if !self.open {
            return None;
        }
        let first = top + 3.0 + 2.0 * line_height;
        if y < first {
            return None;
        }
        let row = ((y - first) / line_height) as usize;
        if row >= self.visible() {
            return None;
        }
        self.tab_of(row)
    }

    /// The column a press at `(x, y)` landed on, when it landed on the header.
    pub fn column_at(
        &self,
        x: f32,
        y: f32,
        width: f32,
        top: f32,
        line_height: f32,
    ) -> Option<Column> {
        if !self.open {
            return None;
        }
        let header_top = top + 3.0 + line_height;
        if y < header_top || y >= header_top + line_height {
            return None;
        }
        let columns = self.columns_wide(width);
        let widths = self.widths(columns);
        let at = ((x - PADDING) / self.char_width).max(0.0) as usize;
        doclist::column_at(&self.columns, &widths, at)
    }

    /// The left margin every line is drawn from, in pixels.
    fn padding(&self) -> f32 {
        PADDING
    }

    /// How many characters a line of the panel holds.
    fn columns_wide(&self, width: f32) -> usize {
        ((width - 2.0 * PADDING) / self.char_width).max(8.0) as usize
    }

    /// The width of each column, as the panel draws it.
    fn widths(&self, columns_wide: usize) -> Vec<usize> {
        let docs: Vec<Doc> = self.rows.iter().map(Row::doc).collect();
        doclist::widths(&docs, &self.columns, MAX_COLUMN.min(columns_wide))
    }

    /// Sorts by the column clicked, and says whether that changed anything.
    pub fn click_header(&mut self, column: Column) -> bool {
        let next = self.sort.click(column);
        if next == self.sort {
            return false;
        }
        self.sort = next;
        self.edited = true;
        self.resort();
        true
    }

    /// Puts the `Path` column on, or takes it off.
    pub fn toggle_path(&mut self) {
        if self.columns.contains(&Column::Path) {
            self.columns.retain(|column| *column != Column::Path);
        } else {
            self.columns.push(Column::Path);
        }
        self.edited = true;
    }

    /// Brings the screen row at `index` into view.
    pub fn set_current(&mut self, index: usize) {
        self.current = index.min(self.visible().saturating_sub(1));
    }

    /// Rebuilds the shaped lines if anything they depend on changed.
    pub fn prepare(&mut self, font_system: &mut FontSystem, width: f32) {
        if !self.open {
            return;
        }
        let columns = self.columns_wide(width);
        let key = (self.order.len(), self.scroll, self.columns.len(), columns);
        if key == self.shaped_key {
            return;
        }
        self.shaped_key = key;

        if self.title_shaped != HEADER {
            self.title.set_text(
                HEADER,
                &Attrs::new().family(self.family),
                Shaping::Basic,
                None,
            );
            self.title.shape_until_scroll(font_system, false);
            self.title_shaped = HEADER.to_string();
        }

        let widths = self.widths(columns);
        let header = doclist::header(&self.columns, &widths, self.sort);
        if self.header_shaped != header {
            self.header.set_text(
                &header,
                &Attrs::new().family(self.family),
                Shaping::Basic,
                None,
            );
            self.header.shape_until_scroll(font_system, false);
            self.header_shaped.clone_from(&header);
        }

        let visible = self.visible();
        self.rows_shaped.resize_with(visible, || {
            let mut buffer = Buffer::new_empty(self.metrics);
            buffer.set_size(None, None);
            buffer
        });
        self.shaped.resize(visible, String::new());
        for row in 0..visible {
            let at = self.scroll + row;
            let text = match self.order.get(at) {
                Some(index) => {
                    doclist::row(&self.rows[*index].doc(), &self.columns, &widths, columns)
                }
                None => String::new(),
            };
            if self.shaped[row] == text {
                continue;
            }
            self.rows_shaped[row].set_text(
                &text,
                &Attrs::new().family(self.family),
                Shaping::Basic,
                None,
            );
            self.rows_shaped[row].shape_until_scroll(font_system, false);
            self.shaped[row].clone_from(&text);
        }
    }

    /// Queues the panel background, its top border, and the row highlight.
    pub fn push_quads(
        &self,
        quads: &mut QuadRenderer,
        width: f32,
        top: f32,
        line_height: f32,
        theme: &Theme,
    ) {
        if !self.open {
            return;
        }
        let height = self.height(line_height);
        quads.push(0.0, top, width, height, theme.bar_background.to_linear());
        quads.push(0.0, top, width, 1.0, theme.bar_border.to_linear());
        // The row the reader is on, so the panel says which document a press
        // would open before the press lands.
        let first = top + 3.0 + 2.0 * line_height;
        let band = first + self.current as f32 * line_height;
        quads.push(
            0.0,
            band,
            width,
            line_height,
            theme.menu_hover.to_linear(),
        );
    }

    /// The text areas of the title, the header and the visible rows.
    pub fn text_areas<'a>(
        &'a self,
        width: f32,
        top: f32,
        line_height: f32,
        theme: &Theme,
    ) -> Vec<TextArea<'a>> {
        if !self.open {
            return Vec::new();
        }
        let height = self.height(line_height);
        let bounds = TextBounds {
            left: 0,
            top: top as i32,
            right: width as i32,
            bottom: (top + height) as i32,
        };
        let padding = self.padding();
        let mut areas = Vec::with_capacity(self.rows_shaped.len() + 2);
        areas.push(TextArea {
            buffer: &self.title,
            left: padding,
            top: top + 3.0,
            scale: 1.0,
            bounds,
            default_color: theme.bar_label.to_cosmic(),
            custom_glyphs: &[],
        });
        areas.push(TextArea {
            buffer: &self.header,
            left: padding,
            top: top + 3.0 + line_height,
            scale: 1.0,
            bounds,
            default_color: theme.bar_label.to_cosmic(),
            custom_glyphs: &[],
        });
        for (row, buffer) in self.rows_shaped.iter().enumerate() {
            areas.push(TextArea {
                buffer,
                left: padding,
                top: top + 3.0 + line_height * 2.0 + row as f32 * line_height,
                scale: 1.0,
                bounds,
                default_color: theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            });
        }
        areas
    }
}

/// The left margin of every line, in pixels.
const PADDING: f32 = 8.0;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn panel() -> DocumentPanel {
        DocumentPanel::new(Metrics::new(15.0, 20.0), Family::Monospace, 8.0)
    }

    fn row(title: &str, tab: usize, active: bool) -> Row {
        Row {
            title: title.to_string(),
            path: Some(PathBuf::from(format!("/tmp/{title}"))),
            language: "C++".to_string(),
            lines: 12,
            modified: None,
            tab,
            active,
        }
    }

    fn shown(count: usize) -> DocumentPanel {
        let mut panel = panel();
        let rows: Vec<Row> = (0..count)
            .map(|index| row(&format!("doc{index:02}.txt"), index, index == 0))
            .collect();
        panel.refresh(rows);
        panel.toggle();
        panel
    }

    #[test]
    fn a_new_panel_is_closed_and_takes_no_room() {
        let mut panel = panel();
        assert!(!panel.is_open());
        assert_eq!(panel.height(20.0), 0.0);
        panel.toggle();
        assert!(panel.is_open());
        assert_eq!(panel.height(20.0), 0.0, "an empty panel is not a panel");
        // A title line, a header line and the rows.
        let panel = shown(3);
        assert_eq!(panel.height(20.0), 20.0 * 5.0 + 6.0);
    }

    #[test]
    fn a_press_on_a_row_answers_with_the_tab_it_stands_for() {
        // The strip in one order, the sort in another: `alpha` is the first row
        // and the third tab.
        let mut panel = panel();
        panel.refresh(vec![
            row("beta.txt", 0, true),
            row("alpha.txt", 2, false),
        ]);
        panel.toggle();
        let top = 100.0;
        // The title and the header are not rows.
        assert_eq!(panel.tab_at(top + 2.0, top, 20.0), None);
        assert_eq!(panel.tab_at(top + 24.0, top, 20.0), None);
        assert_eq!(panel.tab_at(top + 44.0, top, 20.0), Some(2));
        assert_eq!(panel.tab_at(top + 64.0, top, 20.0), Some(0));
        // Past the last row there is nothing to press.
        assert_eq!(panel.tab_at(top + 84.0, top, 20.0), None);
    }

    #[test]
    fn a_press_on_the_header_sorts_and_the_same_column_turns_it_round() {
        let mut panel = shown(3);
        let (width, top, line) = (400.0, 0.0, 20.0);
        let header_y = top + 3.0 + line + 4.0;
        // The first line is the title; the header is the second.
        assert_eq!(panel.column_at(4.0, top + 4.0, width, top, line), None);
        let column = panel
            .column_at(4.0, header_y, width, top, line)
            .expect("the name column");
        assert_eq!(column, Column::Name);
        assert!(panel.click_header(column));
        assert!(!panel.sort().ascending);
        assert!(panel.click_header(column));
        assert!(panel.sort().ascending);
        // A press past the last column is not a sort at all.
        assert_eq!(panel.column_at(width - 2.0, header_y, width, top, line), None);
        // And the change is handed to the shell once.
        assert_eq!(panel.take_edit().map(|(_, sort)| sort.ascending), Some(true));
        assert_eq!(panel.take_edit(), None);
    }

    #[test]
    fn the_path_column_goes_on_and_comes_off_and_is_handed_back() {
        let mut panel = shown(2);
        assert_eq!(panel.columns(), &[Column::Name]);
        panel.toggle_path();
        assert_eq!(panel.columns(), &[Column::Name, Column::Path]);
        let (columns, _) = panel.take_edit().expect("an edit");
        assert_eq!(columns, vec![Column::Name, Column::Path]);
        panel.toggle_path();
        assert_eq!(panel.columns(), &[Column::Name]);
        assert!(panel.take_edit().is_some());
        // The settings name the view, and reading them is not an edit.
        panel.set_view(vec![Column::Name, Column::Lines], Sort::default());
        assert_eq!(panel.columns(), &[Column::Name, Column::Lines]);
        assert_eq!(panel.take_edit(), None);
    }

    #[test]
    fn the_rows_are_drawn_in_the_sort_s_order_and_the_title_says_what_it_is() {
        let mut panel = panel();
        panel.refresh(vec![row("beta.txt", 0, false), row("alpha.txt", 1, true)]);
        panel.set_view(vec![Column::Name], Sort::default());
        panel.toggle();
        let mut fonts = FontSystem::new();
        panel.prepare(&mut fonts, 400.0);
        let areas = panel.text_areas(400.0, 0.0, 20.0, &Theme::DARK);
        assert_eq!(areas.len(), 4, "a title, a header and two rows");
        // The title is the panel's name and the header marks the column.
        assert_eq!(panel.title_shaped, HEADER);
        assert!(panel.header_shaped.starts_with("Name \u{25b2}"));
        // Sorted by name, so `alpha` is the first row even though its tab is the
        // second.
        assert!(panel.shaped[0].contains("alpha.txt"), "{:?}", panel.shaped);
    }
}
