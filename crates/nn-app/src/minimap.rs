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

//! The minimap: a compressed picture of the whole document, drawn in a narrow
//! column on the right edge.
//!
//! It is built from the same per-character styles the editor uses. Each pixel
//! row of the column stands for a band of document rows; the longest of three
//! sampled rows in the band is drawn as a handful of style runs, which is enough
//! to read the shape of a file at a glance.
//!
//! The picture is cached and rebuilt only when the document changes, and then one
//! band at a time: a band is a picture of one line out of hundreds, and a
//! keystroke changes one line. Rebuilding all of them for a keystroke cost
//! 4.8 ms of a 6.4 ms typed frame on a hundred-megabyte file. Reaching into a
//! rope is a tree descent per line, so doing it per frame would cost more than
//! drawing the text itself; a cached run list costs one buffer write.

use nn_core::{Document, Style, Viewport};

use crate::quad::QuadRenderer;
use crate::palette::Palette;
use crate::theme::{mix, ToGpu};

/// The narrowest column the runs are scaled against. A file of short lines is
/// scaled to this rather than to its own longest line, so the picture does not
/// jump around as the caret moves.
const MIN_COLUMNS: f32 = 60.0;

/// The widest column the runs are scaled against.
///
/// The column is 84 pixels wide with 78 of them to draw in, and
/// [`push_run`](Minimap::push_run) drops a run narrower than half a pixel, so
/// nothing past about two hundred characters can be drawn at all. Scaling
/// against a thirty-thousand character line therefore did not make a finer
/// picture, it made no picture: every run came out under the floor and the
/// column stayed background from top to bottom. A line longer than this is cut
/// at the right edge instead, which is what a thumbnail of a long line has to
/// be.
const MAX_COLUMNS: f32 = 200.0;

/// Style runs drawn per band. A line with more runs than this is truncated: the
/// minimap is a thumbnail, not a second renderer.
///
/// Counted against the runs that were drawn, not the ones that were measured.
/// A JSON record reaches its text after about twenty tokens, and the old count
/// of six, taken before any run was measured, stopped the walk inside
/// `"messages"` -- so the long strings that carry the shape of the line were
/// never even looked at.
const MAX_RUNS: usize = 24;

/// Bands the column is divided into. One per pixel row is more detail than a
/// thumbnail needs and makes a rebuild expensive on a large file.
const MAX_BANDS: usize = 512;

/// Height of one document row in the column, in pixels.
///
/// The column is built from this rather than from the pane, so it grows with
/// the document and stops where the pane ends. Two pixels rather than one so
/// consecutive lines stay distinguishable in a short file.
const ROW_HEIGHT: f32 = 2.0;

/// Rows the column is worth even for a nearly empty document, so the strip is
/// something a user can see and aim at rather than a two-pixel sliver.
const MIN_ROWS: usize = 3;

/// Where the picture goes: how tall the column is, how many bands divide it,
/// and how many pixels one band covers.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    column: f32,
    bands: usize,
    band_h: f32,
}

/// One cached rectangle of the picture.
#[derive(Clone)]
struct Run {
    x0: f32,
    x1: f32,
    color: [f32; 4],
}

/// One band of the picture: the line it stands for, what that line looked like,
/// and the rectangles drawn for it.
///
/// Kept apart per band so a rebuild can touch the bands that changed and leave
/// the rest of the picture alone. A keystroke changes one line, and a band is a
/// picture of one line out of hundreds: rebuilding them all cost 4.8 ms of a
/// 6.4 ms typed frame on a hundred-megabyte file.
///
/// "What the line looked like" is three cheap answers rather than a comparison
/// of its text: its length, the address of its style allocation (the store hands
/// out one per line and a line that changed gets a new one), and the scale the
/// rectangles were drawn at. Together they catch every edit that changes the
/// length of a line, which is what typing, deleting and pasting do, and every
/// restyle. The one case they cannot see is an equal-length edit to a line whose
/// styling is the same on both sides -- swapping `ab` for `ba` in a plain-text
/// file -- and that band is redrawn at the next edit of that line or of any line
/// that moves its place in the grid.
struct Band {
    /// The document line this band samples: the longest of the three rows it
    /// covers. [`usize::MAX`] until anything has been drawn.
    line: usize,
    /// That line's length when its rectangles were built.
    len: usize,
    /// The line's own number, which moves when its text or styling does.
    ink: u32,
    /// The scale the rectangles were drawn at, which is the document's longest
    /// sampled line and so moves the whole picture at once.
    scale: f32,
    /// The rectangles, in pixels from the left edge of the picture.
    runs: Vec<Run>,
}

impl Default for Band {
    fn default() -> Self {
        Self {
            line: usize::MAX,
            len: 0,
            ink: 0,
            scale: 0.0,
            runs: Vec::new(),
        }
    }
}

/// What the cached picture was built from.
///
/// The document id is part of it, not just the revision: the picture belongs to
/// the pane rather than to the tab, so switching between two documents of the
/// same language left the previous file's shape on the edge until an edit or a
/// resize happened to invalidate it. `(id, revision)` is the pair the line cache
/// already keys on, for the same reason.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CacheKey {
    doc: u64,
    revision: u64,
    bands: usize,
    width: u32,
}

/// The narrow column on the right edge that shows the whole document.
pub struct Minimap {
    width: f32,
    enabled: bool,
    /// Set while the chrome is reduced. Separate from `enabled` so leaving
    /// distraction-free mode restores whatever the user had chosen rather than
    /// turning the minimap back on for someone who had turned it off.
    suppressed: bool,
    /// The cached picture, in band order.
    bands: Vec<Band>,
    /// The document line each band stands for, kept between rebuilds so the
    /// scratch allocation is reused.
    lines: Vec<usize>,
    /// How many bands have been drawn since the minimap was built.
    ///
    /// Counted rather than timed: the contract a frame is held to is "one band
    /// per line that changed", and a clock in a test would be a flake.
    drawn: u64,
    cache: Option<CacheKey>,
}

impl Minimap {
    /// Builds a minimap at its default width.
    pub fn new() -> Self {
        Self {
            width: 84.0,
            enabled: true,
            suppressed: false,
            bands: Vec::new(),
            lines: Vec::new(),
            drawn: 0,
            cache: None,
        }
    }

    /// The width the editor has to leave free, zero when hidden.
    pub fn width(&self) -> f32 {
        if self.enabled && !self.suppressed {
            self.width
        } else {
            0.0
        }
    }

    /// Whether the minimap is shown.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Shows or hides the minimap.
    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
    }

    /// Shows or hides the minimap, for a setting rather than a keystroke.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Hides the minimap without forgetting whether the user wants it.
    ///
    /// Distraction-free mode uses this rather than `set_enabled(false)`: the
    /// mode is a temporary view of the same window, so it must not overwrite a
    /// preference the user set deliberately.
    pub fn set_suppressed(&mut self, suppressed: bool) {
        self.suppressed = suppressed;
    }

    /// Whether the minimap is hidden by the chrome rather than by the user.
    pub fn is_suppressed(&self) -> bool {
        self.suppressed
    }

    /// Drops the cached picture, forcing a rebuild on the next frame.
    ///
    /// The cache key is the document revision, which does not change when the
    /// palette does, so a theme flip has to say so explicitly.
    ///
    /// The bands go rather than just the key: every rectangle carries the colour
    /// it was mixed from, and a band that recognises its own line as unchanged
    /// would keep the previous palette's ink. Dropping them is what makes the
    /// next frame draw all of them again.
    pub fn invalidate(&mut self) {
        self.cache = None;
        self.bands.clear();
    }

    /// The document row under window pixel `y`, for click-to-scroll.
    pub fn row_at(&self, y: f32, top: f32, height: f32, total: usize) -> usize {
        if height <= 0.0 || total == 0 {
            return 0;
        }
        let t = ((y - top) / height).clamp(0.0, 1.0);
        ((t * total as f32) as usize).min(total - 1)
    }

    /// The height the column takes for a document of `total` rows, in pixels.
    ///
    /// Follows the document and stops at the space the pane has. A long file
    /// still fills the edge, which is what makes the picture readable as a map;
    /// a short one gets a short strip, because five lines stretched over six
    /// hundred pixels reads as a six hundred line file.
    pub fn column_height(total: usize, available: f32) -> f32 {
        let rows = total.max(MIN_ROWS) as f32;
        (rows * ROW_HEIGHT).min(available.max(0.0))
    }

    /// The column geometry for a document of `total` rows in `available` pixels.
    fn layout(total: usize, available: f32) -> Layout {
        let column = Minimap::column_height(total, available);
        let bands = (column.round() as usize).clamp(1, MAX_BANDS);
        Layout {
            column,
            bands,
            band_h: column / bands as f32,
        }
    }

    /// Queues the background, the document picture, and the viewport box.
    ///
    /// `right` is the window edge the column is flush against.
    #[allow(clippy::too_many_arguments)]
    pub fn push_quads(
        &mut self,
        doc: &mut Document,
        vp: &Viewport,
        top: f32,
        height: f32,
        right: f32,
        palette: &Palette,
        quads: &mut QuadRenderer,
    ) {
        if !self.enabled || self.suppressed || height < 4.0 {
            return;
        }
        // The document length is read before the background, because the
        // background is only as tall as the picture it holds.
        let total = doc.visible_line_count();
        let Layout {
            column,
            bands,
            band_h,
        } = Self::layout(total, height);
        let left = right - self.width;
        quads.push(
            left,
            top,
            self.width,
            column,
            palette.theme.minimap_background.to_linear(),
        );
        quads.push(left, top, 1.0, column, palette.theme.bar_border.to_linear());

        if total == 0 {
            return;
        }

        self.refresh(doc, bands, palette);

        let text_left = left + 3.0;
        for (band, entry) in self.bands.iter().enumerate() {
            let y = top + band as f32 * band_h;
            for run in &entry.runs {
                quads.push(text_left + run.x0, y, run.x1 - run.x0, band_h, run.color);
            }
        }

        // The viewport box, so the picture says where the window is. Mapped
        // against the column rather than the pane: a short document is all
        // visible at once, so its box covers the strip and stops there.
        let visible = vp.visible_line_count().max(1);
        let box_top = top + vp.first_line as f32 * column / total as f32;
        let box_height = (visible as f32 * column / total as f32).max(6.0);
        let box_height = box_height.min(top + column - box_top);
        quads.push(
            left,
            box_top,
            self.width,
            box_height,
            palette.theme.minimap_viewport.to_linear_alpha(0.16),
        );
        quads.push(
            left,
            box_top,
            self.width,
            1.0,
            palette.theme.minimap_viewport.to_linear_alpha(0.45),
        );
        quads.push(
            left,
            box_top + box_height - 1.0,
            self.width,
            1.0,
            palette.theme.minimap_viewport.to_linear_alpha(0.45),
        );
    }

    /// Rebuilds the picture when the cache does not describe this document at
    /// this size.
    ///
    /// Split out of [`Minimap::push_quads`] because the comparison was the thing
    /// that was wrong -- the key held the revision and the width but not the
    /// document -- and two documents of the same shape are what a test can hold
    /// without a GPU.
    fn refresh(&mut self, doc: &mut Document, bands: usize, palette: &Palette) {
        let key = CacheKey {
            doc: doc.id(),
            revision: doc.revision(),
            bands,
            width: self.width.to_bits(),
        };
        if self.cache != Some(key) {
            self.rebuild(doc, bands, palette);
            self.cache = Some(key);
        }
    }

    /// Rebuilds the picture, band by band, keeping the bands that still stand
    /// for what they stood for.
    ///
    /// The grid -- which row each band covers -- is worked out in full every
    /// time, because it is a division per band and says nothing about the text.
    /// What the document is asked, per band, is whether the line it samples is
    /// still the same line of the same length with the same styling; a band that
    /// answers yes keeps the rectangles it had.
    fn rebuild(&mut self, doc: &mut Document, bands: usize, palette: &Palette) {
        let total = doc.visible_line_count();
        self.bands.resize_with(bands, Band::default);
        self.lines.clear();
        if total == 0 {
            for entry in &mut self.bands {
                entry.line = usize::MAX;
                entry.runs.clear();
            }
            return;
        }

        // A band can stand for hundreds of lines. Sampling its first, middle and
        // last row and keeping the longest keeps the picture from aliasing into
        // stripes, at three lookups per band.
        let mut longest = 0usize;
        for band in 0..bands {
            let first = band * total / bands;
            let last = ((band + 1) * total / bands).max(first + 1).min(total);
            let mut best = doc.line_of_row(first);
            let mut best_len = doc.line_len(best);
            for row in [first + (last - first) / 2, last - 1] {
                let line = doc.line_of_row(row);
                let len = doc.line_len(line);
                if len > best_len {
                    best = line;
                    best_len = len;
                }
            }
            longest = longest.max(best_len);
            self.lines.push(best);
        }

        let columns = (longest as f32).clamp(MIN_COLUMNS, MAX_COLUMNS);
        // The picture stops where the column stops: nothing past the last pixel
        // can be drawn, and a minified line or a JSONL record is thousands of
        // characters of rope lookups per band for nothing.
        let scale = (self.width - 6.0) / columns;
        let max_chars = columns as usize;
        let width = self.width;
        for band in 0..bands {
            let line = self.lines[band];
            let len = doc.line_len(line);
            let ink = doc.line_ink(line);
            let entry = &mut self.bands[band];
            if entry.line == line && entry.len == len && entry.ink == ink && entry.scale == scale {
                continue;
            }
            entry.line = line;
            entry.len = len;
            entry.ink = ink;
            entry.scale = scale;
            entry.runs.clear();
            self.drawn += 1;
            draws(doc, &mut entry.runs, line, scale, max_chars, width, palette);
        }
    }

}

/// Draws one band: the runs of equal style along the line it samples.
///
/// Indentation is not content -- a bar at the left edge of every line would read
/// as a solid block instead of code -- so the walk starts at the line's first
/// character that is not whitespace, and stops where the column does.
///
/// The band's styles are asked for once: the store is one allocation per line,
/// and asking it character by character would walk the rope to find the line for
/// every sample.
fn draws(
    doc: &Document,
    out: &mut Vec<Run>,
    line: usize,
    scale: f32,
    max_chars: usize,
    width: f32,
    palette: &Palette,
) {
    let styles = doc.line_styles(line);
    let mut offset = 0usize;
    let mut run_start = 0usize;
    let mut run_style: Style = 0;
    let mut started = false;
    let mut runs = 0usize;
    let mut indented = true;
    for ch in doc.line_chars(line) {
        if offset >= max_chars {
            break;
        }
        let style = styles.get(offset).copied().unwrap_or(0);
        if indented && ch.is_whitespace() {
            offset += 1;
            continue;
        }
        indented = false;
        if !started {
            run_start = offset;
            run_style = style;
            started = true;
        } else if style != run_style {
            if push_run(out, run_start, offset, run_style, scale, width, palette) {
                runs += 1;
                if runs >= MAX_RUNS {
                    break;
                }
            }
            run_start = offset;
            run_style = style;
        }
        offset += 1;
    }
    if started && runs < MAX_RUNS {
        push_run(out, run_start, offset, run_style, scale, width, palette);
    }
}

/// Caches one style run of a band, and says whether it was worth drawing.
///
/// A run is clipped to the column rather than allowed to run past it: a line
/// longer than [`MAX_COLUMNS`] is cut at the right edge, and a rectangle wider
/// than the strip would paint over the text beside it.
fn push_run(
    out: &mut Vec<Run>,
    start: usize,
    end: usize,
    style: Style,
    scale: f32,
    width: f32,
    palette: &Palette,
) -> bool {
    if start >= end {
        return false;
    }
    let right = width - 6.0;
    let x0 = (start as f32 * scale).min(right);
    let x1 = (end as f32 * scale).min(right);
    if x1 - x0 < 0.5 {
        return false;
    }
    let color = mix(palette.theme.minimap_background, palette.color(style), 0.62);
    out.push(Run {
        x0,
        x1,
        color: color.to_linear(),
    });
    true
}

impl Default for Minimap {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every rectangle of the picture, with the band it was drawn in.
    fn runs(m: &Minimap) -> Vec<(usize, Run)> {
        m.bands
            .iter()
            .enumerate()
            .flat_map(|(band, entry)| entry.runs.iter().map(move |run| (band, run.clone())))
            .collect()
    }

    #[test]
    fn hidden_minimap_takes_no_width() {
        let mut m = Minimap::new();
        assert!(m.width() > 0.0);
        m.toggle();
        assert_eq!(m.width(), 0.0);
        assert!(!m.is_enabled());
    }

    #[test]
    fn suppression_hides_the_column_without_forgetting_the_preference() {
        let mut m = Minimap::new();
        m.set_suppressed(true);
        assert!(m.is_suppressed());
        assert_eq!(m.width(), 0.0);
        // The user's choice is untouched, so leaving the mode brings it back.
        assert!(m.is_enabled());
        m.set_suppressed(false);
        assert!(m.width() > 0.0);
    }

    #[test]
    fn a_suppressed_minimap_stays_hidden_when_the_user_turns_it_on() {
        // The two flags are independent: turning the minimap on while the
        // chrome is reduced must not make it appear.
        let mut m = Minimap::new();
        m.toggle();
        m.set_suppressed(true);
        m.toggle();
        assert!(m.is_enabled());
        assert_eq!(m.width(), 0.0);
    }

    #[test]
    fn row_at_maps_the_column_onto_the_document() {
        let m = Minimap::new();
        assert_eq!(m.row_at(100.0, 100.0, 400.0, 1000), 0);
        assert_eq!(m.row_at(300.0, 100.0, 400.0, 1000), 500);
        assert_eq!(m.row_at(500.0, 100.0, 400.0, 1000), 999);
        // Above and below the column clamp to the ends.
        assert_eq!(m.row_at(0.0, 100.0, 400.0, 1000), 0);
        assert_eq!(m.row_at(900.0, 100.0, 400.0, 1000), 999);
    }

    #[test]
    fn row_at_survives_an_empty_document() {
        let m = Minimap::new();
        assert_eq!(m.row_at(50.0, 0.0, 400.0, 0), 0);
        assert_eq!(m.row_at(50.0, 0.0, 0.0, 10), 0);
    }

    #[test]
    fn the_picture_is_rebuilt_only_when_the_document_changes() {
        let mut doc = Document::from_text("fn main() {\n    let x = 1;\n}\n");
        let mut m = Minimap::new();
        let palette = Palette::new(crate::theme::Theme::DARK);
        m.rebuild(&mut doc, 8, &palette);
        let first = runs(&m).len();
        assert!(first > 0);
        // A second build of an unchanged document produces the same picture.
        m.rebuild(&mut doc, 8, &palette);
        assert_eq!(runs(&m).len(), first);
    }

    #[test]
    fn a_keystroke_redraws_one_band_not_the_picture() {
        // Five hundred bands over five hundred lines, one character typed on one
        // of them. The picture is eighty-four pixels of thumbnail, and redrawing
        // all of it for one line was 4.8 ms of a 6.4 ms typed frame on a hundred
        // megabytes.
        let mut doc = Document::from_text(&"let x = 1;\n".repeat(500));
        let mut m = Minimap::new();
        let palette = Palette::new(crate::theme::Theme::DARK);
        m.refresh(&mut doc, 500, &palette);
        assert_eq!(m.drawn, 500, "the first frame drew every band");
        let at = doc.line_to_char(250);
        doc.insert(at, "z");
        m.refresh(&mut doc, 500, &palette);
        assert_eq!(
            m.drawn, 501,
            "the keystroke redrew the picture rather than the band it was in"
        );
        // A line count that moves the grid redraws all of it, because every band
        // then stands for a different line. Lines added at the top rather than
        // one: a band whose line, length and ink are all what they were is the
        // same picture, and one line going in at the top leaves every band on the
        // line it was already on.
        doc.insert(0, &"new line\n".repeat(250));
        m.refresh(&mut doc, 500, &palette);
        assert!(m.drawn > 900, "a new first line left the picture as it was");
    }

    #[test]
    fn a_palette_change_redraws_every_band() {
        // The colour is mixed into the rectangle when it is drawn, and neither
        // the revision nor the width moves when the theme does.
        let mut doc = Document::from_text(&"let x = 1;\n".repeat(20));
        let mut m = Minimap::new();
        m.refresh(&mut doc, 4, &Palette::new(crate::theme::Theme::DARK));
        assert_eq!(m.drawn, 4);
        m.invalidate();
        m.refresh(&mut doc, 4, &Palette::new(crate::theme::Theme::LIGHT));
        assert_eq!(
            m.drawn, 8,
            "the picture kept the colours of the palette before it"
        );
    }

    #[test]
    fn a_second_document_of_the_same_shape_is_drawn_afresh() {
        // The picture lives in the pane, not in the tab: two documents of the
        // same length, both freshly opened and so both at revision 0, used to hit
        // the same cache entry and leave the previous file's shape on the edge
        // until an edit or a resize happened to invalidate it.
        let mut wide = Document::from_text(&"xxxxxxxxxxxxxxxxxxxx\n".repeat(40));
        let mut narrow = Document::from_text(&"xxxxx\n".repeat(40));
        let mut m = Minimap::new();
        let palette = Palette::new(crate::theme::Theme::DARK);
        assert_eq!(wide.revision(), narrow.revision(), "the premise: same revision");
        m.refresh(&mut wide, 8, &palette);
        let first = runs(&m);
        assert!(!first.is_empty());
        m.refresh(&mut narrow, 8, &palette);
        // The two files are three times as wide as each other, so the picture is
        // too: a cache that kept the first one would draw the second at the first
        // one's columns.
        let wide_x = first.iter().map(|(_, run)| run.x1).fold(0.0f32, f32::max);
        let narrow_x = runs(&m).iter().map(|(_, run)| run.x1).fold(0.0f32, f32::max);
        assert!(
            (wide_x - narrow_x).abs() > 1.0,
            "the second document was drawn with the first one's runs ({wide_x} vs {narrow_x})"
        );
    }

    #[test]
    fn a_short_document_gets_a_short_column() {
        // Five lines is ten pixels, not a column down the whole edge: this is
        // the case that made a short file look like a long one.
        assert_eq!(Minimap::column_height(5, 600.0), 5.0 * ROW_HEIGHT);
        let layout = Minimap::layout(5, 600.0);
        assert_eq!(layout.column, 10.0);
        assert_eq!(layout.bands, 10);
        assert_eq!(layout.band_h, 1.0);
    }

    #[test]
    fn a_long_document_still_fills_the_column() {
        let layout = Minimap::layout(1000, 600.0);
        assert_eq!(layout.column, 600.0);
        // Capped, so a tall pane does not turn into an expensive rebuild.
        assert_eq!(layout.bands, MAX_BANDS);
        assert_eq!(layout.band_h, 600.0 / MAX_BANDS as f32);
    }

    #[test]
    fn the_column_never_outgrows_the_pane() {
        assert_eq!(Minimap::column_height(100_000, 300.0), 300.0);
        assert_eq!(Minimap::layout(100_000, 300.0).bands, 300);
        // A pane too short to hold a full document still gets a whole number of
        // bands, so the picture is never squeezed to nothing.
        assert_eq!(Minimap::layout(1000, 0.0).column, 0.0);
        assert_eq!(Minimap::layout(1000, 0.0).bands, 1);
    }

    #[test]
    fn an_empty_document_keeps_a_strip_to_aim_at() {
        let expected = MIN_ROWS as f32 * ROW_HEIGHT;
        assert_eq!(Minimap::column_height(0, 600.0), expected);
        assert_eq!(Minimap::column_height(1, 600.0), expected);
    }

    #[test]
    fn a_record_thousands_of_characters_long_still_draws() {
        // The JSONL case. The scale came from the longest line, so a record of
        // two thousand characters scaled every token to a fraction of a pixel,
        // `push_run` dropped each one and the column was background from top to
        // bottom -- a minimap that had disappeared rather than a map of a wall
        // of text. The picture has to reach across the strip again.
        let record = format!(
            "{{\"messages\": [{{\"role\": \"user\", \"content\": \"{}\"}}]}}",
            "Java 25 grammar and rules. ".repeat(200)
        );
        let mut doc = Document::from_text(&record);
        for (i, _) in doc.text().chars().enumerate() {
            doc.set_style_at(i, (i / 7 % 3) as Style + 1);
        }
        let mut m = Minimap::new();
        let palette = Palette::new(crate::theme::Theme::DARK);
        m.rebuild(&mut doc, 8, &palette);
        let widest = runs(&m).iter().fold(0.0f32, |w, (_, run)| w.max(run.x1));
        assert!(widest > 40.0, "the picture reached {widest:.1} px of 78");
    }

    #[test]
    fn sub_pixel_runs_do_not_spend_the_run_budget() {
        // Forty one-character tokens, then one long run. Each token is narrower
        // than the half pixel a run has to be worth, and the count used to be
        // taken before the width was measured, so six of them closed the band
        // and the long run -- the only thing with any width -- was never drawn.
        let mut text: String = (0..40).map(|i| (b'a' + (i % 26) as u8) as char).collect();
        text.push_str(&"z".repeat(1000));
        let mut doc = Document::from_text(&text);
        for i in 0..40 {
            doc.set_style_at(i, (i % 3) as Style + 1);
        }
        let mut m = Minimap::new();
        let palette = Palette::new(crate::theme::Theme::DARK);
        m.rebuild(&mut doc, 1, &palette);
        assert!(
            runs(&m).iter().any(|(_, run)| run.x1 - run.x0 > 40.0),
            "the long run was cut away with the sub-pixel ones"
        );
    }

    #[test]
    fn one_long_line_does_not_blank_the_short_ones() {
        // A stray minified line used to set the scale for the whole document, so
        // the ordinary lines beside it were slivers too narrow to draw. The cap
        // keeps them on the map, which is the difference between a picture that
        // is coarse and a picture that is not there.
        let text = format!("let x = 1;\n{}", "a".repeat(20_000));
        let mut doc = Document::from_text(&text);
        let mut m = Minimap::new();
        let palette = Palette::new(crate::theme::Theme::DARK);
        m.rebuild(&mut doc, 2, &palette);
        assert!(runs(&m).iter().any(|(band, _)| *band == 0),
            "the short line has no ink");
    }

    #[test]
    fn the_picture_stops_at_the_strips_edge() {
        // A run wider than the column would paint over the text beside it, which
        // is why the cap on characters comes with a clip and not just a scale.
        let mut doc = Document::from_text(&"a".repeat(20_000));
        let mut m = Minimap::new();
        let palette = Palette::new(crate::theme::Theme::DARK);
        m.rebuild(&mut doc, 4, &palette);
        assert!(!runs(&m).is_empty());
        let right = m.width - 6.0;
        for (_, run) in &runs(&m) {
            assert!(run.x1 <= right + 0.001, "a run reached {} px", run.x1);
        }
        let widest = runs(&m).iter().fold(0.0f32, |w, (_, run)| w.max(run.x1));
        assert!((widest - right).abs() < 0.01, "the picture stopped at {widest} px");
    }
}
