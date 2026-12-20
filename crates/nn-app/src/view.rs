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

//! The editor view: layout, per-line shaping cache, and the draw list.
//!
//! The expensive part of drawing text is shaping — turning a string into
//! positioned glyphs. Doing that for every visible line every frame would cap the
//! editor at a few hundred frames per second on a good day and far less on a
//! large file. So each line is shaped once and cached, keyed by its text and
//! style. Scrolling then costs one shape per newly revealed line, and typing
//! costs one shape for the line that changed.
//!
//! Line numbers are cached the same way, keyed by the number itself rather than
//! by line index. Rebuilding one buffer holding every visible number would
//! reshape all of them on every scroll step, which measured at 9 ms per frame at
//! 4K — the difference between missing and making the 120 Hz target.
//!
//! An unwrapped line is shaped one screenful at a time, not whole. Shaping is
//! linear in characters, so a thirty-thousand character JSONL record cost a
//! second per frame when a minimap drag put forty of them on screen; only the
//! seventy-eight columns that fit can be drawn, so only those are shaped, plus a
//! margin that keeps a scroll from reshaping on every pixel.
//!
//! A style may name a face of its own, and this view draws one half of it. The
//! *family* is free: the shaper takes one per run through `Attrs`, so a comment
//! in `DejaVu Sans Mono` beside a keyword in the document's own face is one
//! buffer with two families in it, and nothing else in the layout notices.
//!
//! The *size* is not free, and it is not drawn. One `Buffer` has one `Metrics`,
//! and every number this file computes rests on it: `char_width` places the
//! caret and converts a click back to a column, `line_height` is what the scroll,
//! the selection and the wrap width are counted in, the gutter and the minimap
//! measure with the same width, and the shape cache is keyed by `(line, segment)`
//! with the metrics assumed constant. Drawing a nine-point comment on a
//! fifteen-pixel line would take a buffer per size, a row whose height depends on
//! which runs it happens to hold, and a caret that could no longer be placed by
//! multiplying a column by one width -- and the wrap would have to be recomputed
//! per run. So the document is drawn at the size the Font Size row and the zoom
//! keys set, and a category's size is read, edited and saved without being
//! drawn. A documented half that works beats a renderer that stutters on every
//! line; the reference says the same where styles are described, and
//! `nn-app::palette` from its own side.
//!
//! A run in a proportional family is as wide as its face makes it, and the two
//! places that assume one character width say so: the caret is placed from the
//! shaped row, which keeps it on the glyph, while the wrap point and the
//! horizontal scroll are counted in the document's cells.

use std::collections::HashMap;
use std::ops::Range;

use cosmic_text::{
    Attrs, Buffer, Family, FeatureTag, FontFeatures, FontSystem, Metrics, Shaping,
    Style as Face, Weight,
};
use glyphon::{TextArea, TextBounds};
use nn_core::{Document, Editor, Style};
use nn_shared::changelog::Margin;
use nn_shared::settings::{CaretStyle, CurrentLine};

use crate::text::shaping_for;

use crate::minimap::Minimap;
use crate::quad::QuadRenderer;
use crate::palette::Palette;
use crate::theme::{Theme, ToGpu};

/// Which way a document reads.
///
/// Notepad++ keeps this on the document (`SCI_SETBIDIRECTIONAL`, whose two values
/// are its Text Direction RTL and LTR rows) and so does this build, but not in
/// the same place: `nn_core::Document` has no field for it and this pass cannot
/// add one, so the choice lives beside the tab in `nn-app` and is handed to the
/// view before each frame.
///
/// What is implemented is where a document's rows are placed and which edge its
/// caret and its pointer are measured from, not a second bidi algorithm.
/// A right-to-left document draws its rows against the right edge, the
/// horizontal scroll mirrors with it, and its caret and its clicks are read from
/// the shaped runs -- so within a line the glyphs keep the order cosmic-text gave
/// them, and the pointer and the caret both land on the glyph the reader sees. A
/// line that mixes scripts therefore needs no special case: the mapping is per
/// glyph rather than per row.
///
/// What it does not do is decide the order inside a row, or give one paragraph of
/// a document a direction of its own: the choice belongs to the document, which is
/// how Notepad++'s two rows behave. cosmic-text runs `unicode-bidi` over every
/// line it shapes and takes the paragraph level from that line's own first strong
/// character, so a Hebrew or Arabic line is already ordered right to left inside
/// the shaped row and a Latin one left to right, whichever way the document as a
/// whole is set. What the choice changes is where the row is placed and which edge
/// the caret and the pointer are measured from -- so pressing RTL on a Latin file
/// right-aligns it and does not reverse its letters.
/// How many characters of a line the direction probe is shown.
///
/// The paragraph level comes from the first strong character, and a line whose
/// first five hundred characters hold none is left to right by the algorithm's
/// own default -- so this is generous by an order of magnitude, and it is what
/// keeps the probe's cost off the length of the line.
const PROBE_CHARS: usize = 512;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextDirection {
    /// Left to right, which every document is until one says otherwise.
    #[default]
    Ltr,
    /// Right to left: the first character of a row is at its right edge.
    Rtl,
}

impl TextDirection {
    /// Whether this is the right-to-left one.
    ///
    /// A method rather than `matches!` at each of the dozen places that ask: the
    /// question is "does this document mirror", and one spelling of it is what
    /// keeps a stray `!=` from mirroring a click back into the text it came
    /// from.
    pub fn is_rtl(self) -> bool {
        matches!(self, Self::Rtl)
    }

    /// The direction a document reads in, from its own first line.
    ///
    /// `unicode-bidi`'s paragraph level rather than a table of scripts: the
    /// shaped run carries the level cosmic-text computed from the first strong
    /// character, so a Hebrew line, an Arabic one and a line that opens with
    /// digits before a Hebrew word all answer right to left, and no second
    /// implementation has to be kept in step with the shaper. A line with no
    /// strong character at all is left to right, which is the algorithm's own
    /// default.
    ///
    /// Only the head of the line is offered to the shaper. The answer is decided
    /// by the first strong character, so a probe stops being useful after a few
    /// hundred of them; handing it the whole line instead meant that opening a
    /// 20 MB single-line file shaped 20 M characters, with cosmic-text's glyph
    /// data behind each one -- 4 GB of transient allocation to learn one `bool`.
    pub fn of_line(font_system: &mut FontSystem, line: &str) -> Self {
        let head = match line.char_indices().nth(PROBE_CHARS) {
            Some((at, _)) => &line[..at],
            None => line,
        };
        let mut buffer = Buffer::new_empty(Metrics::new(15.0, 20.0));
        buffer.set_size(None, None);
        buffer.set_text(
            head,
            &Attrs::new().family(Family::Monospace),
            shaping_for(head),
            None,
        );
        buffer.shape_until_scroll(font_system, false);
        match buffer.layout_runs().next() {
            Some(run) if run.rtl => Self::Rtl,
            _ => Self::Ltr,
        }
    }
}

/// A shaped line, kept until its text or its styling changes.
struct CachedLine {
    buffer: Buffer,
    text: String,
    /// `(char offset, style)` at the start of each run of equal style.
    runs: Vec<(usize, Style)>,
    /// The column an unwrapped line's window starts at. Zero for a wrapped
    /// segment, which is already as short as the pane.
    window: usize,
    /// The line's own characters this picture is of, counted from the first
    /// character of the line rather than of the document.
    ///
    /// Kept as well as the text because a reflow moves a segment's span without
    /// touching the document: narrowing a pane rescales the rows of a wrapped
    /// line, and the revision -- which only a text change moves -- cannot say
    /// so. Comparing the span is what keeps the first frame after a resize from
    /// drawing the pane it used to be.
    ///
    /// Counted from the line because the document offsets are not the picture's
    /// business, and keying on them made every keystroke redraw the pane: one
    /// character typed above a line moves that line's first character, so all
    /// the rows below it found a span they had not shaped and shaped again --
    /// measured at 10.7 ms of a 11.9 ms typed frame, forty rows x 100 us, for
    /// an edit none of them was in. The row is drawn where the row is, so the
    /// line it belongs to is the only thing the span can mean.
    span: (usize, usize),
}

impl CachedLine {
    /// The shaped width of the row, in pixels.
    ///
    /// The shaped one rather than a column count: a right-to-left row is
    /// reflected about the centre of the text area with this number, and a wide
    /// glyph has no column count that says how wide it is drawn.
    fn width(&self) -> f32 {
        self.buffer
            .layout_runs()
            .next()
            .map_or(0.0, |run| run.line_w)
    }

    /// How many characters of the shaped text come before `byte`.
    ///
    /// Glyph offsets are bytes into the shaped text; the editor counts columns in
    /// characters. Clamped to the text, so a cluster boundary the shaper reported
    /// past the end of the string cannot panic the frame.
    fn chars_before(&self, byte: usize) -> usize {
        let mut end = byte.min(self.text.len());
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        self.text[..end].chars().count()
    }

    /// The x of a character boundary in the shaped row, in the row's own pixels.
    ///
    /// Each glyph carries the byte range of the characters it was shaped from and
    /// the direction level they were reordered at, so the start of a Hebrew
    /// cluster sits on the right of its glyph and the start of a Latin one on its
    /// left -- which is the whole reason to read the caret here instead of
    /// multiplying a column by the character width. A wide glyph, a combining
    /// mark and a proportional face all move the boundary, and a column does not
    /// know about any of them.
    ///
    /// `offset` counts characters into `text`, the shaped slice of the line. The
    /// nearest boundary answers an offset that falls inside a cluster, and `None`
    /// is a row with no glyphs to ask.
    fn boundary(&self, offset: usize) -> Option<f32> {
        let byte = self
            .text
            .char_indices()
            .nth(offset)
            .map_or(self.text.len(), |(at, _)| at);
        let mut nearest: Option<(usize, f32)> = None;
        for run in self.buffer.layout_runs() {
            for glyph in run.glyphs {
                for (at, x) in self.edges(glyph) {
                    if at == byte {
                        return Some(x);
                    }
                    let away = at.abs_diff(byte);
                    if nearest.is_none_or(|(seen, _)| away < seen) {
                        nearest = Some((away, x));
                    }
                }
            }
        }
        nearest.map(|(_, x)| x)
    }

    /// The character boundary in the row nearest a point, in the row's own pixels.
    ///
    /// The inverse of [`boundary`](Self::boundary), and the reason a click agrees
    /// with the caret rather than merely being near it: one set of glyphs answers
    /// both. Inside a glyph the nearer half wins, mapped through the glyph's own
    /// level, because the start of a right-to-left cluster is on its right.
    fn offset_at(&self, x: f32) -> Option<usize> {
        let mut nearest: Option<(f32, usize)> = None;
        for run in self.buffer.layout_runs() {
            for glyph in run.glyphs {
                if x >= glyph.x && x < glyph.x + glyph.w {
                    let mid = glyph.x + glyph.w / 2.0;
                    let at_start = if glyph.level.is_rtl() {
                        x >= mid
                    } else {
                        x < mid
                    };
                    let byte = if at_start { glyph.start } else { glyph.end };
                    return Some(self.chars_before(byte));
                }
                for (at, edge) in self.edges(glyph) {
                    let away = (x - edge).abs();
                    if nearest.is_none_or(|(seen, _)| away < seen) {
                        nearest = Some((away, at));
                    }
                }
            }
        }
        nearest.map(|(_, byte)| self.chars_before(byte))
    }

    /// The two ends of a glyph, as `(byte offset, x)`, in reading order.
    ///
    /// A right-to-left glyph starts at its right edge: the pair is the one piece
    /// of direction knowledge the three lookups above share.
    fn edges(&self, glyph: &cosmic_text::LayoutGlyph) -> [(usize, f32); 2] {
        if glyph.level.is_rtl() {
            [(glyph.start, glyph.x + glyph.w), (glyph.end, glyph.x)]
        } else {
            [(glyph.start, glyph.x), (glyph.end, glyph.x + glyph.w)]
        }
    }
}

/// Collapses a line's per-character styles into runs of equal style.
///
/// A line of code is a handful of runs, not one per character, so this keeps
/// both the cache key and the shaped span list small.
fn style_runs(styles: &[Style]) -> Vec<(usize, Style)> {
    let mut runs: Vec<(usize, Style)> = Vec::with_capacity(8);
    for (i, &style) in styles.iter().enumerate() {
        match runs.last() {
            Some(&(_, last)) if last == style => {}
            _ => runs.push((i, style)),
        }
    }
    runs
}

/// The font features a document is shaped with.
///
/// Off, an empty set: the shaper draws what the face draws by default, which is
/// what an editor that does not offer the row looks like. On, the three features
/// a programming face uses for its ligatures -- `liga`, `clig` and `calt` -- and
/// nothing else: `dlig` and the stylistic sets are a typeface's party trick, and
/// a `<->` that became one glyph is the kind of surprise a coding font has to be
/// asked for twice.
fn features(ligatures: bool) -> FontFeatures {
    let mut set = FontFeatures::new();
    if ligatures {
        set.enable(FeatureTag::STANDARD_LIGATURES);
        set.enable(FeatureTag::CONTEXTUAL_LIGATURES);
        set.enable(FeatureTag::CONTEXTUAL_ALTERNATES);
    }
    set
}

/// Cuts `text` into one slice per run, each carrying its own colour and face.
///
/// The face is the two attributes a shaper can be asked for -- bold and italic --
/// and the family the run is drawn in, which the palette resolves to the
/// document's own when the table names none or names one this machine has not
/// installed. So an italic keyword in a table that says nothing about a family is
/// the italic member of the same monospace face, and a comment in `DejaVu Sans
/// Mono` is that face and nothing else. The third attribute, underline, cannot be
/// shaped at all: glyphon draws glyphs and nothing under them, so
/// [`EditorView::underline_rects`] draws it.
///
/// A run may also carry a size, which the palette answers in pixels. The shaper
/// takes one per run (`Attrs::metrics`), so a comment the file draws at nine
/// points is nine points of glyphs inside the line the document's own size lays
/// out: smaller, and drawn on the row's own baseline, which is what a mixed-size
/// line looks like everywhere else.
///
/// A run is never drawn *larger* than the document's size. The row height is the
/// document's -- the row table, the scroll positions, the minimap and the
/// caret's y are all arithmetic on one `line_height` -- so a size that asked for
/// more would paint over the rows above and below it. It is clamped here and the
/// Style Configurator says which number it is honouring; rows that grow to their
/// tallest run are a later pass, and not one that can be slipped into this one.
fn spans<'a>(
    text: &'a str,
    runs: &[(usize, Style)],
    palette: &Palette,
    family: Family<'static>,
    ligatures: bool,
    metrics: Metrics,
) -> Vec<(&'a str, Attrs<'static>)> {
    // One set of features for every run, built once: a face that has no ligature
    // draws exactly as it did, and a face that has them draws them where the
    // table asked for none in particular.
    let features = features(ligatures);
    let mut out = Vec::with_capacity(runs.len());
    let mut chars = text.char_indices().peekable();
    let mut char_idx = 0usize;

    for (i, &(start, style)) in runs.iter().enumerate() {
        while char_idx < start && chars.next().is_some() {
            char_idx += 1;
        }
        let begin = chars.peek().map_or(text.len(), |&(b, _)| b);
        let stop = runs.get(i + 1).map_or(usize::MAX, |r| r.0);
        while char_idx < stop && chars.next().is_some() {
            char_idx += 1;
        }
        let end = chars.peek().map_or(text.len(), |&(b, _)| b);
        if begin < end {
            let attributes = palette.attributes(style);
            // The family the table named, when this machine has it; the
            // document's own otherwise, which is what an empty row and a font
            // from another machine both come to.
            let face_family = palette.family(style).unwrap_or(family);
            let mut attrs = Attrs::new()
                .family(face_family)
                .color(palette.color(style).to_cosmic())
                .font_features(features.clone());
            if attributes.bold {
                attrs = attrs.weight(Weight::BOLD);
            }
            if attributes.italic {
                attrs = attrs.style(Face::Italic);
            }
            // A size smaller than the document's, on the row's own line height:
            // the glyphs get smaller and the row keeps the height the rest of
            // the window is arithmetic on. `None` is the document's size, and
            // leaving the metrics alone there is what makes a table that names
            // no sizes shape exactly as it did before this row existed.
            if let Some(requested) = palette.size(style) {
                let size = requested.min(metrics.font_size);
                if (size - metrics.font_size).abs() > SIZE_STEP {
                    attrs = attrs.metrics(Metrics::new(size, metrics.line_height));
                }
            }
            out.push((&text[begin..end], attrs));
        }
    }
    out
}

/// Extra columns shaped beyond the ones that fit, so a scroll of a few columns
/// does not reshape the line.
const WINDOW_MARGIN: usize = 64;

/// The smallest difference in size worth shaping a run for, in pixels.
///
/// A table that names the document's own size and one that names none describe
/// the same picture, and shaping the first as a run of its own would cache a
/// second copy of every glyph on the line for nothing. `Category::size_pixels`
/// rounds to whole pixels, so any size a file really names is further than this
/// from the document's.
const SIZE_STEP: f32 = 0.5;

/// The part of `range` that falls inside the row `start..end`.
///
/// A plugin's range is a character range in the document and a row is one line's
/// segment of it, so a rectangle per row needs the overlap and nothing else: a
/// range that ends before the row begins or starts after it ends has no
/// rectangle there, and one that spans a line break -- or a wrapped row -- has
/// one on each row it touches.
fn clipped(range: &Range<usize>, start: usize, end: usize) -> Option<Range<usize>> {
    let from = range.start.max(start);
    let to = range.end.min(end);
    (from < to).then_some(from..to)
}

/// The width of the change-history strip, in pixels at scale 1.
///
/// Notepad++'s change-history margin is four pixels at 96 dpi, which is enough
/// for a bar the eye catches beside the text and little enough that the text does
/// not move when the column is turned on and off.
const HISTORY_WIDTH: f32 = 4.0;

/// The window of an unwrapped line to shape, as `(first column, columns)`.
///
/// The window always covers the columns on screen: it starts at a multiple of
/// [`WINDOW_MARGIN`] and is that much wider than the pane, so the last column in
/// view is inside it whatever the horizontal scroll. Two scrolls less than a
/// margin apart share a window, which is what keeps a drag from reshaping the
/// whole pane on every motion event.
fn line_window(scroll_x: f32, char_width: f32, visible: f32) -> (usize, usize) {
    let char_width = char_width.max(1.0);
    let across = (visible.max(0.0) / char_width).ceil() as usize;
    let first = (scroll_x.max(0.0) / char_width) as usize;
    (first / WINDOW_MARGIN * WINDOW_MARGIN, across + WINDOW_MARGIN)
}

/// The characters of `range` to shape for `window`, as a character range.
///
/// A tab is not one column wide and a wide character is more than one, so a
/// window that starts in the middle of such a line cannot be placed by width
/// alone: the shaped text is laid out from its own first character, and the tab
/// stops after the cut would be counted from the wrong place. Such a line is
/// shaped from its start and cut at the window's right edge instead, which still
/// costs what is on screen rather than what the line is: nothing past the last
/// column in view is shaped either way.
fn window_bounds(doc: &Document, range: Range<usize>, window: (usize, usize)) -> (usize, usize) {
    let stop = (range.start + window.0 + window.1).min(range.end);
    let one_column = doc
        .slice(range.start..stop)
        .chars()
        .all(|c| c.is_ascii() && c != '\t');
    let front = if one_column { window.0 } else { 0 };
    ((range.start + front).min(range.end), stop)
}

/// True if `runs` describes `styles` exactly, without allocating.
fn runs_match(styles: &[Style], runs: &[(usize, Style)]) -> bool {
    let Some(&(0, _)) = runs.first() else {
        return styles.is_empty();
    };
    let mut at = 0;
    for (i, &(start, style)) in runs.iter().enumerate() {
        let end = runs.get(i + 1).map_or(styles.len(), |r| r.0);
        if start != at || end > styles.len() {
            return false;
        }
        if styles[start..end].iter().any(|&s| s != style) {
            return false;
        }
        at = end;
    }
    at == styles.len()
}

/// Shapes and caches one `Buffer` per visible row.
///
/// The key is `(line, segment)`: with wrapping on, one document line is several
/// rows and each is shaped on its own.
struct LineCache {
    lines: HashMap<(usize, u16), CachedLine>,
    metrics: Metrics,
    family: Family<'static>,
    /// How many columns a tab occupies.
    tab_width: u16,
    /// Whether the document is shaped with its face's ligatures.
    ///
    /// Part of the key by construction: the cache is rebuilt when the row moves,
    /// because a `->` shaped as two glyphs and the same text shaped as one are
    /// the same line and different pictures.
    ligatures: bool,
    /// The document revision the cache was last reconciled against.
    revision: u64,
    /// The document the cache was last reconciled against.
    id: u64,
    /// How many times a row has been shaped since the cache was built.
    ///
    /// Counted rather than timed, because the contract a frame is held to is
    /// "one shape per line that changed" and a clock in a test would be a flake.
    /// The frame bench measures the same thing in milliseconds.
    shaped: u64,
}

impl LineCache {
    fn new(metrics: Metrics, family: Family<'static>, tab_width: u16) -> Self {
        Self {
            lines: HashMap::new(),
            metrics,
            family,
            tab_width,
            ligatures: false,
            revision: u64::MAX,
            id: u64::MAX,
            shaped: 0,
        }
    }

    /// Shapes `line` if the cache is missing or stale.
    ///
    /// `revalidate` is false when the document has not changed since the last
    /// frame, in which case a cached line is by definition still correct and the
    /// comparison — and its allocations — can be skipped entirely.
    ///
    /// `span` is the character range this row draws, and `front` the column of
    /// the line it starts at. A wrapped segment's span comes from the document's
    /// row table and starts at its segment's first character, so `front` is 0;
    /// an unwrapped line is shaped a window at a time, so `front` is where the
    /// window starts. Neither is a column times the wrap width: a wrapped row
    /// ends where the line-breaking algorithm allowed it to.
    ///
    /// The span is absolute, as the document keeps it, and is compared relative
    /// to the line: two pictures of the same characters of the same line are the
    /// same picture wherever the line has moved to.
    #[allow(clippy::too_many_arguments)]
    fn ensure(
        &mut self,
        doc: &Document,
        line: usize,
        segment: u16,
        span: (usize, usize),
        front: usize,
        font_system: &mut FontSystem,
        palette: &Palette,
        revalidate: bool,
    ) {
        let (start, end) = span;
        // The row's styles come from the line they belong to: the store is one
        // boxed line per line, so this is a borrow of that line rather than a
        // slice of a document-wide array.
        let line_start = doc.line_to_char(line);
        let local = (
            start.saturating_sub(line_start),
            end.saturating_sub(line_start),
        );
        let styles = doc.style_slice(line, local.0..local.1);

        if let Some(cached) = self.lines.get(&(line, segment)) {
            // A cached window and a cached span both have to be the ones being
            // drawn, or the picture would be of another part of the line. The
            // span covers the case a reflow makes and a text edit does not: a
            // narrower pane breaks a wrapped row somewhere else while the
            // document's revision stands still.
            if cached.window == front
                && cached.span == local
                && (!revalidate
                    || (doc.slice(start..end) == cached.text && runs_match(styles, &cached.runs)))
            {
                return;
            }
        }

        self.shaped += 1;
        let text = doc.slice(start..end);
        let runs = style_runs(styles);

        let mut buffer = Buffer::new_empty(self.metrics);
        buffer.set_size(None, None);
        buffer.set_tab_width(self.tab_width);
        let default = Attrs::new()
            .family(self.family)
            .color(palette.theme.foreground.to_cosmic());
        buffer.set_rich_text(
            spans(&text, &runs, palette, self.family, self.ligatures, self.metrics),
            &default,
            shaping_for(&text),
            None,
        );
        buffer.shape_until_scroll(font_system, false);

        self.lines.insert(
            (line, segment),
            CachedLine {
                buffer,
                text,
                runs,
                window: front,
                span: local,
            },
        );
    }

    fn get(&self, line: usize, segment: u16) -> Option<&CachedLine> {
        self.lines.get(&(line, segment))
    }

    /// Drops every row outside `keep`.
    fn retain(&mut self, keep: Range<usize>) {
        self.lines.retain(|&(line, _), _| keep.contains(&line));
    }
}

/// The input method's composition, shaped once so a frame does not reshape it.
///
/// The text is kept beside the buffer because a shaped line cannot be asked what
/// it was made of, and a composition that grew by a syllable has to be shaped
/// again from the start: there is no way to add a glyph to a shaped buffer.
struct Composition {
    text: String,
    buffer: Buffer,
}

impl Composition {
    /// How wide the shaped composition is, in pixels.
    ///
    /// Read from the shape rather than counted in characters: pinyin and mozc
    /// both draw syllables wider than a monospace cell.
    fn width(&self) -> f32 {
        self.buffer
            .layout_runs()
            .next()
            .map_or(0.0, |run| run.line_w)
    }
}

/// One row of the frame: where it is drawn, what it draws, and how much.
///
/// `start` and `end` are character offsets into the document rather than a
/// column multiplied by the wrap width. The document breaks a wrapped row at a
/// UAX #14 opportunity, so the only thing that knows where a segment begins is
/// the row table the document built; reading it once here is what keeps the
/// drawer, the caret and the pointer on the same slice of the line. A row that
/// ends after `alpha` because `beta` would not fit ends a word short of the
/// pane's width, and that column is not one a division would name.
#[derive(Clone, Copy, Debug)]
struct VisibleRow {
    /// The row's index among the document's visible rows.
    row: usize,
    /// The document line this row draws.
    line: usize,
    /// Which wrapped segment of the line it is.
    segment: u16,
    /// The first character of the segment.
    start: usize,
    /// One past its last character.
    end: usize,
}

/// The document range one wrapped segment of `line` covers.
///
/// `Document::segment_range` answers in offsets within the line, which is how
/// the row table stores them, while every range this view hands to `doc.slice`
/// counts from the document's first character. Adding the line's start here,
/// once, is what keeps the two from being the same number only on line one --
/// the mistake drew an empty `x` buffer for every row after the first.
fn segment_span(doc: &mut Document, line: usize, segment: u16) -> (usize, usize) {
    let base = doc.line_to_char(line);
    let span = doc.segment_range(line, segment);
    (base + span.start, base + span.end)
}

/// One keystroke effect in the air: which, where, and when it started.
struct Burst {
    kind: crate::sfx::Kind,
    x: f32,
    y: f32,
    born: std::time::Instant,
    /// What the sparks are thrown along: one number per burst, so the same burst
    /// throws the same sparks on every frame of it.
    seed: u32,
}

/// Everything needed to draw the editor.
pub struct EditorView {
    cache: LineCache,
    numbers: HashMap<u32, Buffer>,
    metrics: Metrics,
    family: Family<'static>,
    /// Whether the document is shaped with its face's ligatures. Off is what the
    /// editor drew before the row existed.
    ligatures: bool,
    theme: Theme,
    /// The colours the text is drawn in, which the theme alone cannot say.
    palette: Palette,
    /// Whether the page behind the text is a gradient with a vignette rather
    /// than one flat colour: a visual effect, set from the settings.
    backdrop: bool,
    /// Whether the page is drawn as a tube, through the same page quads.
    crt: bool,
    /// The three keystroke effects, and the bursts still running.
    ///
    /// A keystroke does not know where the caret is drawn -- the view works that
    /// out while it draws -- so the key that arrives sets a flag and the next
    /// frame puts a burst at the caret it has just placed. That also means a
    /// burst lands where the caret *appears*, which after a keystroke is the cell
    /// to the right of the letter just typed.
    sfx_ripple: bool,
    sfx_sparks: bool,
    sfx_wick: bool,
    sfx_pending: bool,
    bursts: Vec<Burst>,
    /// Bumped once per burst, so two keystrokes throw sparks along different
    /// lines. The view is the only thing that decides what a burst looks like,
    /// so the number that seeds it lives here too.
    sfx_seed: u32,
    /// Whether the page carries a grain of noise, and whether the caret
    /// glows: two more of the same switch's children.
    grain: bool,
    caret_glow: bool,
    width: f32,
    height: f32,
    /// Where this view's top-left corner sits in the window.
    ///
    /// Zero for a single pane. A split view gives the second pane a non-zero
    /// origin, and every coordinate this view emits is offset by it, so the
    /// drawing code never has to know which pane it is.
    origin_x: f32,
    origin_y: f32,
    char_width: f32,
    gutter_width: f32,
    /// Width of the bookmark margin, between the line numbers and the folds.
    bookmark_width: f32,
    /// Width of the fold margin, between the bookmarks and the text.
    fold_width: f32,
    /// Whether the change-history strip is drawn, between the folds and the text.
    show_change_history: bool,
    /// What the strip says about each line, read once per frame from the tab's
    /// undo stack rather than remembered here.
    change_margin: Margin,
    /// What a plugin put on the document in front: a mark on a line, and a range
    /// to colour.
    ///
    /// Read from the tab once per frame, like the change-history bars, because a
    /// mark belongs to the text it was put on and a view that kept its own copy
    /// would be a second answer to the same question.
    plugin_marks: nn_shared::pluginmarks::Marks,
    /// Where a selection being carried by the pointer would land.
    ///
    /// A character index, or `None` when nothing is being carried. The drop is
    /// drawn as the caret's own accent bar, because that is what it is: a place
    /// in the text where something would go, and the one mark in this view that
    /// already means exactly that.
    carry_drop: Option<usize>,
    padding: f32,
    /// The height available to the text, set by the renderer.
    ///
    /// Explicit rather than derived from the window height minus the bars,
    /// because a split view gives each pane a height that is not the window's and
    /// the bars are shared between them.
    text_height: f32,
    /// Height reserved at the top for the tab strip.
    content_top: f32,
    /// Width reserved on the right for the function list.
    right_dock: f32,
    /// Every search match, as character ranges.
    matches: Vec<Range<usize>>,
    /// The match the caret is on.
    current_match: Option<Range<usize>>,
    /// The bracket pair the caret is next to, as `(open, close)`.
    brace: Option<(usize, usize)>,
    /// Every occurrence of the word under the caret.
    smart: Vec<Range<usize>>,
    /// The rows of the visible window, filled by `prepare`.
    ///
    /// Folding and wrapping both make rows and lines diverge, so the row, the
    /// line and the segment are carried together rather than recomputed per draw
    /// call -- and so is the segment's character range, which only the
    /// document's row table can say.
    rows: Vec<VisibleRow>,
    /// Whether a document that has never chosen wraps.
    ///
    /// The preference, not the state: each document keeps its own answer, so
    /// this is only read for one that has none -- a new tab, and a session line
    /// written before documents could choose.
    wrap_default: bool,
    /// Whether a rewrap is being held back while the window still moves.
    ///
    /// A width change renumbers every row of a wrapped document, which is a
    /// walk of the whole file: on a drag it happens once per step, and on a
    /// file of tens of megabytes that walk is longer than the frame. Held
    /// until the window stops, then reflowed once.
    wrap_held: bool,
    /// Which way the document in front reads.
    ///
    /// Set from the tab before a frame, never by the view itself: the direction
    /// belongs to the document, and a view that chose it would forget it every
    /// time a split swapped the two panes.
    direction: TextDirection,
    /// Where the primary caret stood in the last prepared frame, in window
    /// pixels.
    ///
    /// Kept because `text_areas` is handed the editor immutably while the caret's
    /// row is asked for through `row_of_line`, which takes the document mutably:
    /// the frame that laid the rows out already knows where the caret is, and one
    /// number is cheaper than a second path to it.
    caret_at: (f32, f32),
    /// The input method's composition, shaped and waiting to be drawn.
    ///
    /// Not part of the document and never inserted into it: a composition is
    /// text the reader has not committed to, so it is drawn over the line at the
    /// caret and taken away by Escape, by a commit, or by the input method going
    /// away. `None` is the ordinary state of an editor nobody is composing in.
    composition: Option<Composition>,
    /// How many whole rows the last prepared frame had room for.
    ///
    /// Kept so the next one can tell a window that shrank from one that did not:
    /// a caret that was on screen and no longer fits is scrolled back into
    /// view, and a caret that was already scrolled away is left alone.
    last_rows: usize,
    /// How many columns a tab occupies.
    tab_width: u16,
    /// The document thumbnail on the right edge.
    minimap: Minimap,
    /// Draw a dot for every space and a bar for every tab.
    show_whitespace: bool,
    /// Draw a mark where each line ends.
    show_eol: bool,
    /// Draw a rule at every indent level.
    show_indent_guides: bool,
    /// Draw a box where a control character sits.
    ///
    /// A quad rather than a substituted glyph, for the same reason the whitespace
    /// marks are: the shaped text is cached and the caret's x is
    /// `column * char_width`, so replacing a character would move every column
    /// after it.
    show_non_printing: bool,
    /// Draw a box for control characters and for the Unicode line separators.
    ///
    /// Notepad++'s "Show Control Characters & Unicode EOL" is the non-printing
    /// marks plus U+2028, U+2029 and U+0085, which are line breaks to a text
    /// editor and invisible to a reader. A superset of `show_non_printing`, so
    /// the two flags are read together.
    show_control_chars: bool,
    /// Draw a chevron where a long line was wrapped.
    show_wrap_symbol: bool,
    /// How the line under the caret is marked.
    current_line: CurrentLine,
    /// The character columns the vertical edges stand at, left to right.
    ///
    /// The manual's Multiple Vertical Edges box, parsed by the one rule in
    /// `nn_shared::settings`: the window draws a line at each, and the terminal
    /// has no cell to spare for one.
    edges: Vec<usize>,
    /// Whether an edge shades the text to its right instead of ruling it.
    edge_background: bool,
    /// How thick that frame is, in pixels.
    frame_width: f32,
    /// The caret's shape.
    caret: CaretStyle,
    /// The display's scale, which the two widths below follow.
    ///
    /// A one-pixel bar on a 4K screen is a bar nobody finds: the settings hold
    /// the widths a scale of one would use, and the view multiplies them here.
    /// Never below one -- the widths are already the thinnest a caret can be
    /// drawn.
    scale: f32,
    /// Whether the caret is in the drawn half of its blink.
    ///
    /// The window owns the clock and flips this; the view only asks. A view
    /// that kept the clock itself would have to be told about every keystroke,
    /// and the caret standing still between two of them is exactly the case
    /// where the phase must not drift.
    caret_shown: bool,
}

impl EditorView {
    /// Measures the font and builds an empty view.
    pub fn new(font_system: &mut FontSystem, theme: Theme) -> Self {
        Self::with_char_width(theme, measure_editor_char_width(font_system))
    }

    /// Builds an empty view for a width that was measured earlier.
    ///
    /// Separated from `new` because the measurement is the first shaping a
    /// process does and the first shaping is the slow one: the font database
    /// resolves the family and the shaper fills its caches. A caller that can
    /// measure while something else is being set up -- which is what a cold
    /// start is -- does it there and comes in through this.
    pub fn with_char_width(theme: Theme, char_width: f32) -> Self {
        let font_size = 15.0;
        let line_height = 20.0;
        let metrics = Metrics::new(font_size, line_height);
        let family = Family::Monospace;

        Self {
            cache: LineCache::new(metrics, family, 4),
            numbers: HashMap::new(),
            metrics,
            family,
            ligatures: false,
            theme,
            palette: Palette::new(theme),
            width: 800.0,
            height: 600.0,
            char_width,
            gutter_width: 48.0,
            bookmark_width: 12.0,
            fold_width: 14.0,
            show_change_history: true,
            backdrop: true,
            grain: true,
            caret_glow: true,
            crt: false,
            sfx_ripple: true,
            sfx_sparks: true,
            sfx_wick: true,
            sfx_pending: false,
            bursts: Vec::new(),
            sfx_seed: 0,
            change_margin: Margin::default(),
            plugin_marks: nn_shared::pluginmarks::Marks::default(),
            carry_drop: None,
            padding: 8.0,
            text_height: 0.0,
            content_top: 0.0,
            right_dock: 0.0,
            origin_x: 0.0,
            origin_y: 0.0,
            matches: Vec::new(),
            current_match: None,
            brace: None,
            smart: Vec::new(),
            rows: Vec::new(),
            wrap_default: false,
            wrap_held: false,
            direction: TextDirection::Ltr,
            caret_at: (0.0, 0.0),
            composition: None,
            last_rows: 0,
            tab_width: 4,
            minimap: Minimap::new(),
            show_whitespace: false,
            show_eol: false,
            show_indent_guides: false,
            show_non_printing: false,
            show_control_chars: false,
            show_wrap_symbol: false,
            current_line: CurrentLine::Highlight,
            edges: Vec::new(),
            edge_background: false,
            frame_width: 1.0,
            scale: 1.0,
            caret: CaretStyle::Bar2,
            caret_shown: true,
        }
    }

    /// The gap between the window edge and the content.
    pub fn padding(&self) -> f32 {
        self.padding
    }

    /// The advance width of one character.
    pub fn char_width(&self) -> f32 {
        self.char_width
    }

    /// Reserves `height` pixels at the bottom for the find bar.
    pub fn set_text_height(&mut self, height: f32) {
        self.text_height = height;
    }

    /// Reserves `height` pixels at the top for the tab strip.
    pub fn set_content_top(&mut self, height: f32) {
        self.content_top = height;
    }

    /// Reserves `width` pixels on the right for the function list.
    pub fn set_right_dock(&mut self, width: f32) {
        self.right_dock = width;
    }

    /// The y pixel where the text area starts, below the tab strip.
    pub fn content_top(&self) -> f32 {
        self.content_top
    }

    /// The height available to the text, between the tab strip and the find bar.
    pub fn text_height(&self) -> f32 {
        self.text_height.max(1.0)
    }

    /// Converts a viewport y to a window y.
    fn y(&self, viewport_y: f32) -> f32 {
        self.top() + viewport_y
    }

    /// The window y where this pane's content begins.
    fn top(&self) -> f32 {
        self.origin_y + self.content_top
    }

    /// The point inside the text area under a point in the window.
    ///
    /// The inverse of what the renderer does: every line is drawn at
    /// [`top`](Self::top) plus the viewport's own y, and every character at
    /// [`text_left`](Self::text_left) plus its column. A pointer position has to
    /// come back the same way before the editor can turn it into a line and a
    /// column, or the caret lands wherever raw window pixels happen to fall --
    /// with the menu bar, the toolbar and the tab strip all counted as text.
    ///
    /// A right-to-left document measures from the other edge, which is the
    /// reflection the caret is drawn through.
    ///
    /// What answers a click is [`char_at`](Self::char_at), which reads the shaped
    /// row: this measures from an edge and lets the editor divide by the
    /// character width, and that is only the same answer in a monospace row that
    /// reads left to right. Kept for the case which has no shaped row -- one
    /// scrolled out of view -- and for the tests that ask about the measurement
    /// itself.
    pub fn text_point(&self, x: f32, y: f32) -> (f32, f32) {
        let x = if self.direction.is_rtl() {
            self.text_right() - x
        } else {
            x - self.text_left()
        };
        (x, y - self.top())
    }

    /// Moves this pane's top-left corner in the window.
    pub fn set_origin(&mut self, x: f32, y: f32) {
        self.origin_x = x;
        self.origin_y = y;
    }

    /// This pane's top-left corner in the window.
    pub fn origin(&self) -> (f32, f32) {
        (self.origin_x, self.origin_y)
    }

    /// The pane's width, without the origin.
    pub fn pane_width(&self) -> f32 {
        self.width
    }

    /// Sets the search matches to highlight.
    pub fn set_matches(&mut self, matches: Vec<Range<usize>>, current: Option<Range<usize>>) {
        self.matches = matches;
        self.current_match = current;
    }

    /// Sets the occurrences to highlight for smart highlighting.
    pub fn set_smart(&mut self, ranges: Vec<Range<usize>>) {
        self.smart = ranges;
    }

    /// Forgets every mark that names a position in the document.
    ///
    /// The search matches, the current match, the smart occurrences and the
    /// bracket pair are all byte ranges into the text the view was drawing. A
    /// view about to draw another document has to drop them: kept, they paint
    /// the old file's words over the new one, at offsets that mean something
    /// else there.
    pub fn forget_marks(&mut self) {
        self.matches.clear();
        self.current_match = None;
        self.smart.clear();
        self.brace = None;
    }

    /// Sets the bracket pair to highlight, if the caret is next to one.
    pub fn set_brace(&mut self, brace: Option<(usize, usize)>) {
        self.brace = brace;
    }

    /// The theme in use.
    pub fn theme(&self) -> Theme {
        self.theme
    }

    /// The height of one line, in pixels.
    ///
    /// Read from the metrics: a copy kept beside them is what left the rows and
    /// the selections at the size the window opened at when a display changed.
    pub fn line_height(&self) -> f32 {
        self.metrics.line_height
    }

    /// Draws the document in `name` from now on, or in the fontconfig alias
    /// when it is `None`.
    ///
    /// Answers whether the name was found. A name nothing on this machine has is
    /// not an error to refuse: the file that carried it may have come from
    /// another machine, and a document drawn in the alias is worth more than one
    /// that will not draw at all. The caller says so in the status bar.
    ///
    /// The character width is measured again, because it is what places the
    /// caret and what a click is divided by: a view that kept the old width
    /// would put the caret a fraction of a character away from the glyph.
    pub fn set_family(&mut self, font_system: &mut FontSystem, name: Option<&str>) -> bool {
        let (family, found) = match name {
            None => (Family::Monospace, true),
            // A face this machine has not got comes to the alias, because
            // nothing can draw it. The option is kept as the file wrote it, so
            // the sentence in the status bar can say which name it was.
            Some(name) => match crate::fonts::family(font_system, name) {
                Some(family) => (family, true),
                None => (Family::Monospace, false),
            },
        };
        if family != self.family {
            self.family = family;
            self.char_width = measure_char_width(font_system, self.metrics, self.family);
            self.drop_shapes(self.tab_width);
            self.numbers.clear();
        }
        found
    }

    /// The family the document is drawn in, for a status line that has to name
    /// it.
    pub fn family(&self) -> Family<'static> {
        self.family
    }

    /// Drops every cached shape, at the metrics, family and tab width in hand.
    ///
    /// One place rather than five, so a row that changes how a line is shaped
    /// cannot be added to four of them and forgotten in the fifth. The ligature
    /// flag rides along for the same reason: it is part of what a cached shape
    /// was shaped with, and a cache rebuilt without it would draw the old
    /// features until the next scroll.
    fn drop_shapes(&mut self, tab_width: u16) {
        self.cache = LineCache::new(self.metrics, self.family, tab_width);
        self.cache.ligatures = self.ligatures;
        self.numbers.clear();
    }

    /// Whether the document is drawn with its face's ligatures.
    ///
    /// Off by default, and off is exactly what the editor drew before the row
    /// existed. On is `liga`, `clig` and `calt`, so `->` in a programming face
    /// becomes the arrow it was drawn to be.
    pub fn set_ligatures(&mut self, ligatures: bool) {
        if ligatures == self.ligatures {
            return;
        }
        self.ligatures = ligatures;
        self.drop_shapes(self.tab_width);
    }

    /// Sets the font size in pixels, clamped to what the dialog offers.
    ///
    /// Absolute, because the number in Preferences is what the wheel writes too:
    /// a zoom that stepped a size of its own would be a second number beside the
    /// one the dialog shows, and the two would drift. The step and its ends live
    /// with the setting, in `nn_shared::settings`.
    pub fn set_font_size(&mut self, font_system: &mut FontSystem, size: f32) {
        let size = size.clamp(crate::settings::MIN_FONT_SIZE, crate::settings::MAX_FONT_SIZE);
        if (size - self.metrics.font_size).abs() < f32::EPSILON {
            return;
        }
        self.metrics = Metrics::new(size, (size * 4.0 / 3.0).round());
        self.char_width = measure_char_width(font_system, self.metrics, self.family);
        self.drop_shapes(self.tab_width);
        self.numbers.clear();
    }

    /// The font size in pixels.
    pub fn font_size(&self) -> f32 {
        self.metrics.font_size
    }

    /// How many columns a tab occupies.
    pub fn tab_width(&self) -> u16 {
        self.tab_width
    }

    /// Sets how many columns a tab occupies.
    ///
    /// Every cached shape has the old width baked into its glyph positions, so
    /// the cache is dropped rather than revalidated.
    pub fn set_tab_width(&mut self, width: u16) {
        let width = width.clamp(
            crate::settings::MIN_TAB_WIDTH,
            crate::settings::MAX_TAB_WIDTH,
        );
        if width == self.tab_width {
            return;
        }
        self.tab_width = width;
        self.drop_shapes(width);
        self.numbers.clear();
    }

    /// The caret's position in window pixels, as `(x, y)`.
    ///
    /// Used to draw the caret, to anchor the completion popup under it and to
    /// place the input method's candidate list. Read from the shaped row: the
    /// glyph under the caret carries the bytes it was shaped from and the level
    /// it was reordered at, so a mirrored line, a proportional face and a
    /// combining mark all put the caret against the glyph rather than at a
    /// column's guessed distance. The row is taken mutably because the table
    /// that says which row a line starts on is rebuilt on demand; nothing here
    /// moves the caret.
    ///
    /// A row that has not been shaped -- the caret scrolled out of view -- falls
    /// back to the column arithmetic, which is where this started and is close
    /// enough for a row nobody can see.
    pub fn caret_point(&self, editor: &mut Editor) -> (f32, f32) {
        let line = editor.caret_line();
        let column = editor.caret_column();
        let Some(first) = editor.doc.row_of_line(line) else {
            return (self.text_left(), self.top());
        };
        // Which row the caret is on, and how far into it, read from the
        // document's row table rather than divided by the wrap width: a wrapped
        // row ends where the line-breaking algorithm allowed it to, so the
        // caret's own segment has to come from the same table the drawer walks.
        let segment = editor.doc.segment_at(line, column);
        let seg_start = editor.doc.segment_range(line, segment).start;
        let within = column.saturating_sub(seg_start);
        let row = first + segment as usize;
        let y = self.y(editor.viewport.line_y(row));
        if let Some(x) = self.glyph_x(editor, line, segment, row, within) {
            return (x, y);
        }
        let x = self.text_left() + within as f32 * self.char_width - editor.viewport.scroll_x;
        (self.mirror_x(x), y)
    }

    /// Where the shaped row for `(line, segment)` is drawn, as `(left, top)`.
    ///
    /// One function for the frame, the caret and the pointer. The row is shaped
    /// from a window of the line, so it is drawn that many columns in and a
    /// wrapped segment is as short as the pane; a mirrored document reflects the
    /// shaped *width* about the centre of the text area rather than a column
    /// count, because a wide glyph is two columns and the reflection has to
    /// follow the pixels that are drawn.
    ///
    /// `None` is a row the cache has not shaped, which is a row off screen.
    fn row_origin(
        &self,
        editor: &Editor,
        line: usize,
        segment: u16,
        row: usize,
    ) -> Option<(f32, f32)> {
        let cached = self.cache.get(line, segment)?;
        let logical =
            self.text_left() - editor.viewport.scroll_x + cached.window as f32 * self.char_width;
        let (left, _) = self.mirrored(logical, cached.width());
        Some((left, self.y(editor.viewport.line_y(row))))
    }

    /// The window x of `within`, a character offset into a row's segment.
    ///
    /// `None` when the row is unshaped, when the caret stands before the window
    /// the row was shaped from, or when the offset is past what was shaped: each
    /// of those is a case for the column arithmetic and none of them is a caret
    /// that can be read from a glyph.
    fn glyph_x(
        &self,
        editor: &Editor,
        line: usize,
        segment: u16,
        row: usize,
        within: usize,
    ) -> Option<f32> {
        let cached = self.cache.get(line, segment)?;
        let offset = within.checked_sub(cached.window)?;
        if offset > cached.text.chars().count() {
            return None;
        }
        let (left, _) = self.row_origin(editor, line, segment, row)?;
        Some(left + cached.boundary(offset)?)
    }

    /// The document character under a point in the window.
    ///
    /// A click, a double click and a drag all come through here, and they read
    /// the same glyphs the caret is drawn from -- so the two agree by
    /// construction rather than by two implementations staying in step. A row
    /// that is not shaped is answered by the editor's own column arithmetic.
    pub fn char_at(&self, x: f32, y: f32, editor: &mut Editor) -> usize {
        let total = editor.doc.visible_line_count();
        let row = editor.viewport.y_to_line(y - self.top(), total);
        let line = editor.doc.line_of_row(row);
        let segment = editor.doc.segment_of_row(row);
        let seg_start = editor.doc.segment_range(line, segment).start;
        if let Some(column) = self.column_at(editor, line, segment, seg_start, row, x) {
            return editor.doc.line_to_char(line) + column;
        }
        let (text_x, text_y) = self.text_point(x, y);
        editor.char_at_point(text_x, text_y)
    }

    /// The column a window x lands on, read through the shaped row.
    fn column_at(
        &self,
        editor: &Editor,
        line: usize,
        segment: u16,
        seg_start: usize,
        row: usize,
        x: f32,
    ) -> Option<usize> {
        let cached = self.cache.get(line, segment)?;
        let (left, _) = self.row_origin(editor, line, segment, row)?;
        let offset = cached.offset_at(x - left)?;
        // An unwrapped row is a window of the line, so its first glyph belongs
        // that far in; a wrapped one starts at its segment's first character,
        // which the document's row table named.
        let base = if editor.doc.wrap_cols() == 0 {
            cached.window
        } else {
            seg_start
        };
        Some((base + offset).min(editor.doc.line_len(line)))
    }

    /// The x span of a character range on a row, in window pixels.
    ///
    /// Read from the shaped row where it has one, so a selection or a match is
    /// painted over the glyphs it actually covers instead of over the cells a
    /// column count would have put them on. The offset counts from the segment's
    /// first character, which `row` carries from the document's row table -- a
    /// wrapped row may end at a space short of the pane's width, and a range
    /// between two such rows would otherwise be painted over the wrong glyphs.
    /// A range that runs across the reordering is painted as one band from the
    /// first boundary to the last, which is the same band the previous
    /// arithmetic drew and is an answer rather than several: a mixed line would
    /// need one quad per visual run, which is a change to what is drawn rather
    /// than to where.
    fn row_span(
        &self,
        editor: &Editor,
        row: &VisibleRow,
        start: usize,
        end: usize,
    ) -> (f32, f32) {
        if let (Some(cached), Some((left, _))) = (
            self.cache.get(row.line, row.segment),
            self.row_origin(editor, row.line, row.segment, row.row),
        ) {
            let from = (start.saturating_sub(row.start)).saturating_sub(cached.window);
            let to = (end.saturating_sub(row.start)).saturating_sub(cached.window);
            if let (Some(a), Some(b)) = (cached.boundary(from), cached.boundary(to)) {
                let (a, b) = (left + a, left + b);
                return (a.min(b), a.max(b));
            }
        }
        let vp = &editor.viewport;
        let x0 = self.text_left() + (start.saturating_sub(row.start)) as f32 * self.char_width
            - vp.scroll_x;
        let x1 = self.text_left() + (end.saturating_sub(row.start)) as f32 * self.char_width
            - vp.scroll_x;
        let (x0, x1) = (self.mirror_x(x0), self.mirror_x(x1));
        (x0.min(x1), x0.max(x1))
    }

    /// Where the composition is drawn, as `(x, y, width, height)` in window
    /// pixels, from the caret's own position.
    ///
    /// The point is the caret's, so a scroll moves the overlay with the line it
    /// sits on -- which is what a column count could not promise. The width is
    /// the shaped composition's own, so a syllable of wide glyphs is as wide as
    /// what is drawn rather than as many columns as it has characters, and it
    /// grows away from the caret in the direction the committed text will take:
    /// rightwards in a left-to-right document, leftwards in a mirrored one.
    ///
    /// The caret is handed in rather than read here because the row table is
    /// rebuilt on demand, so asking where the caret is takes the editor
    /// mutably -- and `text_areas` is given it immutably.
    pub fn composition_area(&self, caret: (f32, f32)) -> Option<(f32, f32, f32, f32)> {
        let shown = self.composition.as_ref()?;
        let width = shown.width();
        if width <= 0.0 {
            return None;
        }
        let (x, y) = caret;
        let x = if self.direction.is_rtl() { x - width } else { x };
        Some((x, y, width, self.line_height()))
    }

    /// The x pixel where text begins, right of the gutter and margins.
    pub fn text_left(&self) -> f32 {
        self.origin_x
            + self.gutter_width
            + self.bookmark_width
            + self.fold_width
            + self.history_width()
    }

    /// The x pixel where the change-history strip begins.
    ///
    /// Last of the margins, against the text, which is where Notepad++ puts it:
    /// its change history is margin 2 and its line numbers margin 0, so the
    /// column sits after the folds and before the first character.
    pub fn history_left(&self) -> f32 {
        self.origin_x + self.gutter_width + self.bookmark_width + self.fold_width
    }

    /// The width of the change-history strip: none when it is switched off.
    pub fn history_width(&self) -> f32 {
        if self.show_change_history {
            (HISTORY_WIDTH * self.scale).max(2.0)
        } else {
            0.0
        }
    }

    /// Whether the change-history strip is drawn at all.
    pub fn show_change_history(&self) -> bool {
        self.show_change_history
    }

    /// Turns the change-history strip on or off.
    pub fn set_show_change_history(&mut self, on: bool) {
        self.show_change_history = on;
    }

    /// Hands the view this frame's change-history bars.
    ///
    /// Read from the tab rather than kept here: the strip is a function of that
    /// tab's undo stack and save point, and a view that cached it would be a
    /// second answer to the same question.
    pub fn set_change_margin(&mut self, margin: Margin) {
        self.change_margin = margin;
    }

    /// Hands the view this frame's plugin marks.
    ///
    /// The marks are the tab's, not the view's: they arrive on the outcome of a
    /// command and leave with the document, and a view that remembered them
    /// would draw a mark on the tab the reader switched away from.
    pub fn set_plugin_marks(&mut self, marks: nn_shared::pluginmarks::Marks) {
        self.plugin_marks = marks;
    }

    /// The x pixel where the text column ends, left of the minimap and the
    /// function list.
    pub fn text_right(&self) -> f32 {
        self.origin_x + self.width - self.minimap.width() - self.right_dock
    }

    /// Which way the document in front reads.
    pub fn direction(&self) -> TextDirection {
        self.direction
    }

    /// Points the view at a document that reads `direction`.
    ///
    /// Nothing is reshaped: the direction changes where a row is drawn, not how
    /// it is shaped, so the shaped lines are still correct and the cache is left
    /// alone. That is also why the direction can be set between a resize and a
    /// frame without costing a reshape of the whole screenful.
    pub fn set_direction(&mut self, direction: TextDirection) {
        self.direction = direction;
    }

    /// The window x for a point measured from the text area's left edge in the
    /// document's own order, and the width of what stands there.
    ///
    /// Every horizontal coordinate this view computes is written left to right,
    /// because that is how the arithmetic of a monospace row reads: `x` pixels
    /// from [`text_left`](Self::text_left), `width` pixels wide. A right-to-left
    /// document is drawn by reflecting that rectangle about the centre of the
    /// text area, which puts its first character at the right edge, its caret on
    /// the glyph the reader sees, and the horizontal scroll on the mirrored side
    /// -- one reflection rather than a second copy of the arithmetic in the
    /// fifteen places that draw a row.
    fn mirrored(&self, x: f32, width: f32) -> (f32, f32) {
        if self.direction.is_rtl() {
            (self.text_left() + self.text_right() - (x + width), width)
        } else {
            (x, width)
        }
    }

    /// The reflection of a single window x, for the caret and the pointer.
    ///
    /// Its own function rather than `mirrored` with a zero width, because that
    /// one reflects a *left edge*: a caret is a point, and the two answers differ
    /// by the width of the thing being drawn.
    fn mirror_x(&self, x: f32) -> f32 {
        if self.direction.is_rtl() {
            self.text_left() + self.text_right() - x
        } else {
            x
        }
    }

    /// Queues a rectangle whose horizontal geometry is in the document's order.
    fn push(
        &self,
        quads: &mut QuadRenderer,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: [f32; 4],
    ) {
        let (x, width) = self.mirrored(x, width);
        quads.push(x, y, width, height, color);
    }

    /// Shows `text` as the input method's composition, or takes it away with
    /// `None`.
    ///
    /// The text is shaped here, once, rather than in a frame: a composition
    /// changes when a syllable arrives, and the caret and the row under it are
    /// already shaped and cached. Nothing is written into the document, which is
    /// the whole point -- a composition is not text yet.
    pub fn set_composition(&mut self, font_system: &mut FontSystem, text: Option<&str>) {
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            self.composition = None;
            return;
        };
        if self.composition.as_ref().is_some_and(|shown| shown.text == text) {
            return;
        }
        let mut buffer = Buffer::new_empty(self.metrics);
        buffer.set_size(None, None);
        buffer.set_text(
            text,
            &Attrs::new().family(self.family),
            shaping_for(text),
            None,
        );
        buffer.shape_until_scroll(font_system, false);
        self.composition = Some(Composition {
            text: text.to_string(),
            buffer,
        });
    }

    /// The composition on screen, as the reader typed it.
    pub fn composition(&self) -> Option<&str> {
        self.composition.as_ref().map(|shown| shown.text.as_str())
    }

    /// Whether a document that has never chosen wraps.
    pub fn wrap_default(&self) -> bool {
        self.wrap_default
    }

    /// Whether spaces and tabs are drawn as visible marks.
    pub fn show_whitespace(&self) -> bool {
        self.show_whitespace
    }

    /// Turns the whitespace marks on or off.
    pub fn set_show_whitespace(&mut self, on: bool) {
        self.show_whitespace = on;
    }

    /// Whether line ends are marked.
    pub fn show_eol(&self) -> bool {
        self.show_eol
    }

    /// Turns the end-of-line marks on or off.
    pub fn set_show_eol(&mut self, on: bool) {
        self.show_eol = on;
    }

    /// Whether indent guides are drawn.
    pub fn show_indent_guides(&self) -> bool {
        self.show_indent_guides
    }

    /// Turns the indent guides on or off.
    pub fn set_show_indent_guides(&mut self, on: bool) {
        self.show_indent_guides = on;
    }

    /// Whether control characters are boxed.
    pub fn show_non_printing(&self) -> bool {
        self.show_non_printing
    }

    /// Turns the non-printing marks on or off.
    pub fn set_show_non_printing(&mut self, on: bool) {
        self.show_non_printing = on;
    }

    /// Whether control characters and Unicode line separators are boxed.
    pub fn show_control_chars(&self) -> bool {
        self.show_control_chars
    }

    /// Turns the control-character marks on or off.
    pub fn set_show_control_chars(&mut self, on: bool) {
        self.show_control_chars = on;
    }

    /// Whether a wrapped line's break is marked.
    pub fn show_wrap_symbol(&self) -> bool {
        self.show_wrap_symbol
    }

    /// Turns the wrap symbol on or off.
    pub fn set_show_wrap_symbol(&mut self, on: bool) {
        self.show_wrap_symbol = on;
    }

    /// Sets what a document that has never chosen wraps to.
    pub fn set_wrap_default(&mut self, wrap: bool) {
        self.wrap_default = wrap;
    }

    /// Holds the rewrap back, or lets it through, for the frame being built.
    pub fn hold_wrap(&mut self, held: bool) {
        self.wrap_held = held;
    }

    /// Picks how the line under the caret is marked.
    pub fn set_current_line(&mut self, line: CurrentLine) {
        self.current_line = line;
    }

    /// Sets where the vertical edges stand, and how they are drawn.
    ///
    /// Taken together because they are one control on the manual's page: the
    /// box that names the columns and the switch that says whether each is a
    /// line or a shade.
    pub fn set_edges(&mut self, columns: Vec<usize>, background: bool) {
        self.edges = columns;
        self.edge_background = background;
    }

    /// Sets the thickness of the current-line frame, in pixels at scale one.
    pub fn set_frame_width(&mut self, width: f32) {
        self.frame_width = width.max(1.0);
    }

    /// Sets the display's scale, which the frame and the caret's bars follow.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale.max(1.0);
    }

    /// Picks how the caret itself is drawn.
    pub fn set_caret(&mut self, caret: CaretStyle) {
        self.caret = caret;
    }

    /// Says whether the caret is in the drawn half of its blink.
    pub fn set_caret_shown(&mut self, shown: bool) {
        self.caret_shown = shown;
    }

    /// Swaps the palette.
    ///
    /// Every cached shape carries its colours baked in, so the cache is dropped
    /// rather than revalidated: a theme flip is a rare, deliberate act and one
    /// frame of reshaping is cheaper than a per-line colour comparison.
    pub fn set_theme(&mut self, theme: Theme) {
        // The whole theme, not just the background: an imported theme can share
        // a background with the built-in one and differ in every syntax colour,
        // and comparing the background alone would silently ignore it.
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        self.palette = Palette::new(theme);
        self.drop_shapes(self.tab_width);
        self.numbers.clear();
        self.minimap_mut().invalidate();
    }

    /// Swaps the text colours without touching the chrome.
    ///
    /// Used when a document's language changes: the theme is the same, but a
    /// user-defined language brings its own colours for the keyword and
    /// delimiter slots. The cache is dropped for the same reason as in
    /// [`EditorView::set_theme`].
    pub fn set_palette(&mut self, palette: Palette) {
        if self.palette == palette {
            return;
        }
        self.palette = palette;
        self.drop_shapes(self.tab_width);
        self.numbers.clear();
        self.minimap_mut().invalidate();
    }

    /// The palette in use.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// The wrap width in columns for the current font and window.
    fn wrap_cols(&self) -> usize {
        let width = (self.text_right() - self.text_left()).max(self.char_width);
        (width / self.char_width).floor().max(1.0) as usize
    }

    /// The minimap column as `(top, height)` in window pixels.
    ///
    /// The height follows the document rather than the pane, so the column
    /// cannot be measured without knowing how many rows there are to show.
    pub fn minimap_rect(&self, total: usize) -> (f32, f32) {
        (self.top(), Minimap::column_height(total, self.text_height()))
    }

    /// The minimap, for hit testing and toggling.
    pub fn minimap(&self) -> &Minimap {
        &self.minimap
    }

    /// The minimap, mutably.
    pub fn minimap_mut(&mut self) -> &mut Minimap {
        &mut self.minimap
    }

    /// The x pixel where the bookmark margin begins.
    pub fn bookmark_left(&self) -> f32 {
        self.origin_x + self.gutter_width
    }

    /// The x pixel where the fold margin begins.
    pub fn fold_left(&self) -> f32 {
        self.origin_x + self.gutter_width + self.bookmark_width
    }

    /// The width of the fold margin.
    pub fn fold_width(&self) -> f32 {
        self.fold_width
    }

    /// The document line under window pixel `y`.
    /// Says where a carried selection would land, or that nothing is carried.
    ///
    /// Set before a frame is drawn and cleared when the pointer lets go: the
    /// view holds no pointer state of its own, so a drop marker that stayed
    /// behind would be a mark nobody could explain.
    pub fn set_carry_drop(&mut self, at: Option<usize>) {
        self.carry_drop = at;
    }

    /// Draws the drop marker: a two-pixel bar at the column the text would
    /// arrive at, tall as the line, in the caret's accent colour.
    fn push_carry_drop(&self, editor: &Editor, quads: &mut QuadRenderer) {
        let Some(at) = self.carry_drop else {
            return;
        };
        let at = at.min(editor.doc.len_chars());
        let line = editor.doc.char_to_line(at);
        let column = at - editor.doc.line_to_char(line);
        let row = match self.rows.iter().find(|row| {
            row.line == line && row.start <= at && at <= row.end
        }) {
            Some(row) => row,
            None => return,
        };
        let x = self.text_left() + (column as f32) * self.char_width
            - editor.viewport.scroll_x;
        let Some(x) = drop_marker_x(x, self.text_left(), self.text_right()) else {
            return;
        };
        quads.push(
            x,
            self.y(editor.viewport.line_y(row.row)),
            2.0,
            self.line_height(),
            self.theme.caret.to_linear(),
        );
    }

    pub fn line_at(&self, editor: &mut Editor, y: f32) -> usize {
        let total = editor.doc.visible_line_count();
        let row = editor.viewport.y_to_line(y - self.top(), total);
        editor.doc.line_of_row(row)
    }

    /// Resizes the view and the editor's scroll window.
    pub fn resize(&mut self, editor: &mut Editor, width: f32, height: f32) {
        self.width = width.max(1.0);
        self.height = height.max(1.0);
        self.update_gutter(editor.doc.len_lines());
        editor.viewport.set_size(
            self.text_right() - self.text_left(),
            self.text_height(),
        );
        editor
            .viewport
            .set_metrics(self.line_height(), self.char_width);
    }

    /// Applies the wrap width the window now allows, keeping the top line.
    ///
    /// Rows are a function of the wrap width: a resize or a zoom renumbers every
    /// one of them, and a `first_line` that stayed put as a number would jump to
    /// another part of the document. The row is remapped through the line it was
    /// showing, so the text under the top edge does not move. Returns whether
    /// anything was reflowed.
    fn sync_wrap(&mut self, editor: &mut Editor) -> bool {
        // The width is the pane's; whether to use it is the document's. A
        // document that has never chosen follows the preference, which is what
        // a new tab and an older session line both are.
        let wraps = editor.doc.wrap().unwrap_or(self.wrap_default);
        let wrap = if wraps { self.wrap_cols() } else { 0 };
        if wrap == editor.doc.wrap_cols() {
            return false;
        }
        // A drag renumbers every row, and on a file of tens of megabytes that
        // is a walk of the whole document on every step. The wrap the document
        // already has is kept until the window stops: the lines are drawn at
        // the old width and clipped at the edge, which reads as text running
        // long rather than as the window freezing, and the frame after the
        // last step reflows once. The first wrap of a document is never held
        // -- there is nothing to renumber, and the text would arrive unwrapped.
        if self.wrap_held && wrap != 0 && editor.doc.wrap_cols() != 0 {
            return false;
        }
        let top = editor.doc.line_of_row(editor.viewport.first_line);
        editor.doc.set_wrap(wrap);
        editor.viewport.first_line = editor.doc.row_of_line(top).unwrap_or(0);
        true
    }

    /// Keeps the caret on screen when the window changes shape under it.
    ///
    /// The rule is deliberately narrow. The anchor of the view is its top row,
    /// not the caret: the wheel scrolls the pane without moving the caret, so a
    /// resize that chased the caret would throw away the place the reader had
    /// scrolled to. The caret is pulled back only when it was on screen in the
    /// last frame and the window now has room for fewer rows -- a shrink, a zoom
    /// step, or a dock that took a slice of the pane -- or when wrapping was
    /// reflowed under it.
    fn keep_the_caret_in_view(&mut self, editor: &mut Editor, reflowed: bool) {
        let rows = editor.viewport.full_line_count();
        let top = editor.viewport.first_line;
        let was_visible = editor
            .caret_row()
            .is_some_and(|row| row >= top && row < top + self.last_rows);
        let shrank = rows < self.last_rows;
        self.last_rows = rows;
        if (shrank || reflowed) && was_visible {
            editor.ensure_caret_visible();
        }
    }

    /// Says whether the page is a flat colour or a backdrop.
    ///
    /// A field rather than a parameter of `prepare`: it is a property of the
    /// view that changes when a row does, and every caller of `prepare` would
    /// otherwise have to carry a flag none of them owns.
    pub fn set_backdrop(&mut self, backdrop: bool) {
        self.backdrop = backdrop;
    }

    /// Says whether the page carries a grain, on the same terms as the backdrop.
    pub fn set_grain(&mut self, grain: bool) {
        self.grain = grain;
    }

    /// Says whether the page is a tube: scanlines and a rounded corner.
    pub fn set_crt(&mut self, crt: bool) {
        self.crt = crt;
    }

    /// Says which keystroke effects are on.
    pub fn set_sfx(&mut self, ripple: bool, sparks: bool, wick: bool) {
        self.sfx_ripple = ripple;
        self.sfx_sparks = sparks;
        self.sfx_wick = wick;
    }

    /// Says a key was pressed: the next frame puts a burst at the caret it
    /// draws.
    pub fn sfx_keystroke(&mut self) {
        self.sfx_pending = true;
    }

    /// Whether a burst is still in the air, which is what the frame loop asks to
    /// know whether to draw the next frame.
    pub fn sfx_active(&self) -> bool {
        self.sfx_pending
            || self
                .bursts
                .iter()
                .any(|burst| burst.born.elapsed() < burst.kind.life())
    }

    /// Says whether the caret has a light around it.
    pub fn set_caret_glow(&mut self, glow: bool) {
        self.caret_glow = glow;
    }

    /// Recomputes the gutter width for a document of `lines` lines.
    fn update_gutter(&mut self, lines: usize) {
        let digits = lines.max(1).to_string().len().max(3);
        self.gutter_width = digits as f32 * self.char_width + 2.0 * self.padding;
    }

    /// Shapes the visible lines, refreshes the gutter, and queues the rectangles.
    pub fn prepare(
        &mut self,
        editor: &mut Editor,
        font_system: &mut FontSystem,
        quads: &mut QuadRenderer,
    ) {
        self.update_gutter(editor.doc.len_lines());
        // The wrap width is a function of the font and the window, so it is
        // recomputed here rather than stored: a zoom or a resize changes it.
        let reflowed = self.sync_wrap(editor);
        editor.viewport.set_size(
            self.text_right() - self.text_left(),
            self.text_height(),
        );
        self.keep_the_caret_in_view(editor, reflowed);
        self.sync_rows(editor);

        let caret_line = editor.caret_line();
        let wrap = editor.doc.wrap_cols();

        // Backgrounds, back to front. The page is a gradient with a vignette
        // when the effect is on: twenty-four bands and a rim of twelve, all in
        // the same draw call the flat rectangle used, so the cost is the fill
        // and not a second pass.
        let page = [self.origin_x, self.origin_y, self.width, self.height];
        if self.backdrop {
            let background = self.theme.background;
            let light = nn_shared::color::mix(background, nn_shared::color::Rgb::new(255, 255, 255), 0.05);
            let dark = nn_shared::color::mix(background, nn_shared::color::Rgb::new(0, 0, 0), 0.07);
            for band in crate::quad::backdrop_instances(
                page,
                light.to_linear(),
                dark.to_linear(),
                crate::quad::GRADIENT_BANDS,
            ) {
                quads.push_instance(band);
            }
            let mut ink = dark.to_linear();
            ink[3] = 0.35;
            for band in crate::quad::vignette_instances(
                page,
                ink,
                self.height * 0.18,
                crate::quad::VIGNETTE_BANDS,
            ) {
                quads.push_instance(band);
            }
        } else {
            quads.push(
                self.origin_x,
                self.origin_y,
                self.width,
                self.height,
                self.theme.background.to_linear(),
            );
        }
        // The grain is its own row, so it goes over whichever page the backdrop
        // row asked for: a gradient with grain and a flat page with grain are
        // both things a reader can choose.
        if self.grain {
            // Ink that goes whichever way the page does: black on a light page
            // is a surface, and black on a dark one is nothing at all -- which is
            // how the row came to be measurable and invisible at the same time.
            // Per pixel now rather than one line in three, so the page is one
            // rectangle instead of a hundred thousand.
            let light_page = self.theme.background.luminance() > 128;
            let ink = if light_page {
                [0.0, 0.0, 0.0, 0.09]
            } else {
                [1.0, 1.0, 1.0, 0.015]
            };
            if let Some(grain) = crate::quad::grain_instance(page, ink) {
                quads.push_instance(grain);
            }
        }
        if self.crt {
            // The tube: lit rows on a dark page, dark ones on a light page, and
            // a vignette to round it off. The scanline pass is one rectangle for
            // the whole page -- the shader decides which rows take the ink -- so
            // the price of the row is one hash of a pixel, not two hundred
            // rectangles.
            let light_page = self.theme.background.luminance() > 128;
            let ink = if light_page {
                [0.0, 0.0, 0.0, 0.22]
            } else {
                [1.0, 1.0, 1.0, 0.035]
            };
            quads.push_scanlines(page[0], page[1], page[2], page[3], ink);
            // The corners of the tube: the same vignette the backdrop uses, at a
            // reach a page can lose without losing a word of it.
            let reach = 40.0 * self.scale;
            for step in crate::quad::vignette_instances(
                page,
                [0.0, 0.0, 0.0, 0.22],
                reach,
                crate::quad::VIGNETTE_BANDS,
            ) {
                quads.push_instance(step);
            }
        }
        quads.push(
            self.origin_x,
            self.top(),
            self.gutter_width,
            self.text_height(),
            self.theme.gutter_background.to_linear(),
        );
        quads.push(
            self.bookmark_left(),
            self.top(),
            self.bookmark_width,
            self.text_height(),
            self.theme.gutter_background.to_linear(),
        );
        quads.push(
            self.fold_left(),
            self.top(),
            self.fold_width,
            self.text_height(),
            self.theme.fold_background.to_linear(),
        );
        // The change-history strip's backdrop, which is the gutter's own grey:
        // the manual's "Change History margin" style defaults to the colour of
        // the line-number margin, so a document with nothing changed looks like
        // one with the column switched off.
        if self.show_change_history {
            quads.push(
                self.history_left(),
                self.top(),
                self.history_width(),
                self.text_height(),
                self.theme.gutter_background.to_linear(),
            );
        }

        self.minimap.push_quads(
            &mut editor.doc,
            &editor.viewport,
            self.top(),
            self.text_height(),
            self.origin_x + self.width - self.right_dock,
            &self.palette,
            quads,
        );

        self.push_edges(editor, quads);

        // The line under the caret: a band behind it, a rectangle round it, or
        // nothing at all. A wrapped line is several rows of one line, so the
        // rectangle goes round the whole of them -- its two horizontal edges
        // belong to the ends of the line, not to every row, or a rule between two
        // segments would say the line stops there.
        let current: Vec<usize> = self
            .rows
            .iter()
            .filter(|row| row.line == caret_line)
            .map(|row| row.row)
            .collect();
        let marked = self.theme.current_line.to_linear();
        let (left, right) = (self.text_left(), self.text_right());
        // The manual's Width slider under the Current Line Indicator: one pixel
        // by default, which is also the answer a HiDPI display scales up for
        // itself.
        let thin = self.frame_width * self.scale;
        match self.current_line {
            CurrentLine::None => {}
            CurrentLine::Highlight => {
                for &row in &current {
                    quads.push(
                        left,
                        self.y(editor.viewport.line_y(row)),
                        right - left,
                        self.line_height(),
                        marked,
                    );
                }
            }
            CurrentLine::Frame => {
                for &row in &current {
                    let top = self.y(editor.viewport.line_y(row));
                    let height = self.line_height();
                    quads.push(left, top, thin, height, marked);
                    quads.push(right - thin, top, thin, height, marked);
                    if Some(&row) == current.first() {
                        quads.push(left, top, right - left, thin, marked);
                    }
                    if Some(&row) == current.last() {
                        quads.push(left, top + height - thin, right - left, thin, marked);
                    }
                }
            }
        }

        self.push_change_history(editor, quads);
        self.push_bookmarks(editor, quads);
        self.push_plugin_markers(editor, quads);
        self.push_braces(editor, quads);
        self.push_smart(editor, quads);
        self.push_plugin_ranges(editor, quads);
        self.push_style_marks(editor, quads);
        self.push_matches(editor, quads);
        self.push_selections(editor, quads);
        // After the selection, so an underlined word inside a selected block is
        // still underlined: the bar is under the glyphs, not under the band.
        self.push_underline(editor, quads);
        self.push_carry_drop(editor, quads);
        self.push_folds(editor, quads);
        self.push_marks(editor, quads);

        // The input method's composition, drawn over the line at the caret. It
        // is not in the document and not on the undo stack, so this overlay is
        // the only thing that shows the reader the syllables they have typed but
        // not committed -- and a keyboard whose composition is invisible is a
        // keyboard that looks broken. A band behind it, because the glyphs are
        // drawn on top of whatever the row already holds.
        let caret_at = self.caret_point(editor);
        self.caret_at = caret_at;
        if let Some((x, y, width, height)) = self.composition_area(caret_at) {
            quads.push(
                x,
                y,
                width,
                height,
                self.theme.current_line.to_linear(),
            );
        }

        // One caret per selection, so a column block shows a caret on every line
        // it covers. The shape and the blink are the reader's: a bar of one to
        // three pixels, a filled cell, or nothing at all, and a caret that is
        // drawn in the half of its period the window says.
        let visible = editor.viewport.visible_lines(editor.doc.visible_line_count());
        let caret_color = self.theme.caret.to_linear();
        // Where the primary caret was drawn, which is where a keystroke's burst
        // goes: filled in by the loop below, and read by the block under it.
        let mut placed: Option<(f32, f32)> = None;
        let caret = if self.caret_shown { self.caret } else { CaretStyle::None };
        if caret != CaretStyle::None {
            // The positions first, because a caret read from the shaped row needs
            // the document to answer which row a line starts on, and the list is
            // borrowed while it is walked.
            let positions: Vec<usize> = editor.selections.iter().map(|sel| sel.caret).collect();
            for pos in positions {
                let line = editor.doc.char_to_line(pos);
                let column = pos - editor.doc.line_to_char(line);
                let Some(first) = editor.doc.row_of_line(line) else {
                    continue;
                };
                let segment = editor.doc.segment_at(line, column);
                let seg_start = editor.doc.segment_range(line, segment).start;
                let within = column.saturating_sub(seg_start);
                let row = first + segment as usize;
                if !visible.contains(&row) {
                    continue;
                }
                let top = self.y(editor.viewport.line_y(row));
                let height = self.line_height();
                // From the glyph the caret stands at, which is where it is drawn:
                // a caret placed by a click and a caret placed by a keystroke are
                // one number, in a mirrored row and in a proportional font alike.
                // The column arithmetic is for a row that was never shaped.
                let shaped = self.glyph_x(editor, line, segment, row, within);
                let x = shaped.unwrap_or_else(|| {
                    self.text_left() + within as f32 * self.char_width - editor.viewport.scroll_x
                });
                let (left, width) = match caret.bar_width() {
                    Some(width) => (x, width * self.scale),
                    // A block is one cell of the font, which is the width the
                    // whole view measures with. Over the character before the
                    // caret, except at the start of a line, where there is no
                    // character to its left and the cell in front is the one
                    // being typed over. Both are read from the glyph the
                    // character was shaped to, so a wide or a right-to-left
                    // cluster is covered where it is drawn.
                    None if caret == CaretStyle::Block && within > 0 => {
                        match self.glyph_x(editor, line, segment, row, within - 1) {
                            Some(prev) => (prev.min(x), (prev - x).abs()),
                            None => (x - self.char_width, self.char_width),
                        }
                    }
                    None => (x, self.char_width),
                };
                // The caret's own light, under the caret and around it: five
                // rings in the caret's colour, each larger and fainter than the
                // one inside it, so the brightest thing in the middle is the
                // caret itself. Four rings of five pixels at half the caret's
                // ink came out as a handful of pixels: a glow that has to be
                // zoomed in on is a glow nobody turned on.
                if self.caret_glow {
                    let mut ink = caret_color;
                    ink[3] = caret_color[3] * 0.35;
                    for ring in
                        crate::quad::glow_instances([left, top, width, height], ink, 7.0, 5)
                    {
                        quads.push_instance(ring);
                    }
                }
                quads.push(left, top, width, height, caret_color);
                if pos == editor.selections.primary().caret {
                    placed = Some((x + width / 2.0, top + height / 2.0));
                }
            }
        }

        // The keystroke effects, at the caret that was just placed. The burst is
        // made here rather than when the key arrived because this is the only
        // place that knows where the caret is drawn, and the caret moves with the
        // letter the key typed.
        match placed {
            Some((cx, cy)) => {
                if self.sfx_pending {
                    self.sfx_pending = false;
                    self.sfx_seed = self.sfx_seed.wrapping_add(1);
                    let seed = self.sfx_seed;
                    let now = std::time::Instant::now();
                    for (on, kind) in [
                        (self.sfx_ripple, crate::sfx::Kind::Ripple),
                        (self.sfx_sparks, crate::sfx::Kind::Sparks),
                        (self.sfx_wick, crate::sfx::Kind::Wick),
                    ] {
                        if on {
                            self.bursts.push(Burst {
                                kind,
                                x: cx,
                                y: cy,
                                born: now,
                                seed,
                            });
                        }
                    }
                }
                self.bursts
                    .retain(|burst| burst.born.elapsed() < burst.kind.life());
                // The ink of a ring is the caret's own; a flame and a spark have
                // theirs inside them, because a coal is not the colour of a
                // cursor.
                let mut ink = caret_color;
                ink[3] = 0.9;
                for burst in &self.bursts {
                    for part in burst.kind.instances(
                        burst.x,
                        burst.y,
                        burst.born.elapsed(),
                        ink,
                        burst.seed,
                        self.scale,
                    ) {
                        quads.push_instance(part);
                    }
                }
            }
            // No caret on this page: a burst has nowhere to land, and one left
            // waiting would fire on the next frame that had a caret.
            None => self.sfx_pending = false,
        }

        // The cache is keyed by document line, so it is trimmed to the span the
        // visible rows cover rather than to the row range itself.
        let lo = self.rows.first().map_or(0, |r| r.line).saturating_sub(8);
        let hi = self.rows.last().map_or(0, |r| r.line) + 8;
        self.cache.retain(lo..hi);
        // Both halves matter: the id changes when the tab does, the revision
        // when the text does. Keying on the revision alone showed the previous
        // tab's text after a switch, because two files loaded from disk are
        // both at revision 0.
        let revalidate =
            editor.doc.id() != self.cache.id || editor.doc.revision() != self.cache.revision;
        self.cache.id = editor.doc.id();
        self.cache.revision = editor.doc.revision();
        // One window for every row of this frame: an unwrapped line is shaped a
        // screenful at a time, so a record of thirty thousand characters costs
        // what a line of code does.
        let window = line_window(
            editor.viewport.scroll_x,
            self.char_width,
            self.text_right() - self.text_left(),
        );
        for i in 0..self.rows.len() {
            let row = self.rows[i];
            // A wrapped row is shaped from the segment the document named, and
            // its span starts there, so it is drawn from the pane's left edge.
            // An unwrapped row is a window of the line -- a screenful wide --
            // and is drawn that many columns in.
            let (span, front) = if wrap == 0 {
                let range = editor.doc.line_range(row.line);
                let (start, end) = window_bounds(&editor.doc, range.clone(), window);
                ((start, end), start - range.start)
            } else {
                ((row.start, row.end), 0)
            };
            self.cache.ensure(
                &editor.doc,
                row.line,
                row.segment,
                span,
                front,
                font_system,
                &self.palette,
                revalidate,
            );
        }

        for i in 0..self.rows.len() {
            let row = self.rows[i];
            if row.segment == 0 {
                self.ensure_number(row.line as u32 + 1, font_system);
            }
        }
        self.retain_numbers();
    }

    /// Queues a dot in the bookmark margin for every bookmarked visible line.
    ///
    /// The dot is a small filled square rather than a circle: the quad renderer
    /// draws rectangles, and at six pixels across the difference is invisible.
    /// The vertical edges: one line per column, or a shade behind the text to
    /// the right of each.
    ///
    /// The manual's `Edge Color` is a Global Style this build has not split out
    /// as a slot of its own, so the tone is the gutter's: `gutter_foreground`,
    /// which every bundled theme already keeps dim enough to be furniture. A
    /// shade is a fifth of the way from the page to `gutter_background`, which
    /// reads as a tint in both of the bundled themes without a second
    /// preference.
    ///
    /// The column is a character column, so a tab counts as one -- the edge is a
    /// guide for line length, and the character the reader is counting is the
    /// one after the column they named, as the manual says.
    fn push_edges(&self, editor: &Editor, quads: &mut QuadRenderer) {
        if self.edges.is_empty() {
            return;
        }
        let (left, right) = (self.text_left(), self.text_right());
        let top = self.top();
        let height = self.text_height();
        let thin = self.frame_width * self.scale;
        let colour = if self.edge_background {
            nn_shared::color::mix(self.theme.background, self.theme.gutter_background, 0.2)
                .to_linear()
        } else {
            self.theme.gutter_foreground.to_linear()
        };
        for &column in &self.edges {
            // The edge stands *after* the column the reader named, which is the
            // manual's own wording, so column 80 puts the line after the 80th
            // character.
            let x = self.text_left() + column as f32 * self.char_width
                - editor.viewport.scroll_x;
            if x <= left || x >= right {
                continue;
            }
            if self.edge_background {
                self.push(quads, x, top, right - x, height, colour);
            } else {
                self.push(quads, x, top, thin, height, colour);
            }
        }
    }

    /// Queues a bar in the change-history strip for every visible line whose
    /// text is not the file's own.
    ///
    /// One bar per line, the height of the row and as wide as the strip, so a run
    /// of changed lines reads as one unbroken bar and a change on a single line
    /// reads as a tick. A wrapped line is several rows; the bar goes on the
    /// first, because it says what the *line* is, not what the row is.
    fn push_change_history(&self, editor: &Editor, quads: &mut QuadRenderer) {
        if !self.show_change_history || self.change_margin.is_empty() {
            return;
        }
        let vp = &editor.viewport;
        let left = self.history_left();
        let width = self.history_width();
        for row in &self.rows {
            if row.segment != 0 {
                continue;
            }
            let Some(colour) = self.change_margin.status(row.line + 1).swatch() else {
                continue;
            };
            quads.push(
                left,
                self.y(vp.line_y(row.row)),
                width,
                self.line_height(),
                colour.to_linear(),
            );
        }
    }

    /// Queues the bar a plugin's own mark draws in the margin.
    ///
    /// A plugin marks a *line* and nothing else -- `marker_add` takes a line and
    /// a kind, and this ABI says nothing about a shape -- so the mark is a bar
    /// the height of the row at the left of the bookmark margin. A bar rather
    /// than a square because the margin already holds a square, the bookmark's
    /// dot, and two squares beside each other would read as one thing drawn
    /// twice.
    fn push_plugin_markers(&self, editor: &Editor, quads: &mut QuadRenderer) {
        if !self.plugin_marks.has_markers() {
            return;
        }
        let vp = &editor.viewport;
        let colour = self.theme.link.to_linear();
        let (x, width) = self.plugin_marker_area();
        for row in &self.rows {
            if row.segment != 0 || !self.plugin_marks.marked(row.line) {
                continue;
            }
            quads.push(
                x,
                self.y(vp.line_y(row.row)),
                width,
                self.line_height(),
                colour,
            );
        }
    }

    /// Where a plugin's mark stands, as its left edge and its width.
    ///
    /// The left of the bookmark margin, two pixels wide, which is clear of the
    /// bookmark's own dot: that one is centred in the same margin and six pixels
    /// across, so the two marks never touch and a line carrying both says both.
    fn plugin_marker_area(&self) -> (f32, f32) {
        (self.bookmark_left(), (2.0 * self.scale).max(1.0))
    }

    fn push_bookmarks(&self, editor: &Editor, quads: &mut QuadRenderer) {
        let doc = &editor.doc;
        let vp = &editor.viewport;
        let color = self.theme.bookmark.to_linear();
        let size = 6.0;
        let cx = self.bookmark_left() + self.bookmark_width * 0.5;

        for row in &self.rows {
            if row.segment != 0 || !doc.is_bookmarked(row.line) {
                continue;
            }
            let y = self.y(vp.line_y(row.row)) + (self.line_height() - size) * 0.5;
            quads.push(cx - size * 0.5, y, size, size, color);
        }
    }

    /// Queues the whitespace, end-of-line, and indent-guide marks.
    ///
    /// All three are quads rather than substituted glyphs. The row is shaped once
    /// and cached, and the caret and the pointer are read out of those same glyphs:
    /// a space drawn as a middle dot is another glyph with another advance, so
    /// every boundary after it would answer for the dot rather than for the
    /// document -- besides reshaping each row that carries one. A quad costs eight
    /// floats and no reshaping.
    fn push_marks(&self, editor: &Editor, quads: &mut QuadRenderer) {
        if !(self.show_whitespace
            || self.show_eol
            || self.show_indent_guides
            || self.show_non_printing
            || self.show_control_chars
            || self.show_wrap_symbol)
        {
            return;
        }
        let doc = &editor.doc;
        let vp = &editor.viewport;
        let wrap = doc.wrap_cols();
        let mark = self.theme.whitespace.to_linear();
        let guide = self.theme.indent_guide.to_linear();
        let cw = self.char_width;
        let tab = self.tab_width.max(1) as usize;
        let mid = self.line_height() * 0.5;
        // Marks are placed column by column, so an unwrapped line is walked only
        // as far as the window that was shaped for it. Nothing is missed: the
        // columns past the window are off screen.
        let window = line_window(vp.scroll_x, cw, self.text_right() - self.text_left());
        for row in &self.rows {
            let (start, end) = (row.start, row.end);
            let (first, last) = if wrap == 0 {
                window_bounds(doc, start..end, window)
            } else {
                (start, end)
            };
            let clipped = last < end;
            let y = self.y(vp.line_y(row.row));
            let left = self.text_left() - vp.scroll_x;
            let mut col = first - start;
            let mut indent = 0usize;
            let mut seen_text = first > start;
            for c in doc.slice(first..last).chars() {
                match c {
                    ' ' => {
                        if self.show_whitespace {
                            self.push(
                                quads,
                                left + col as f32 * cw + cw * 0.5 - 1.0,
                                y + mid - 1.0,
                                2.0,
                                2.0,
                                mark,
                            );
                        }
                        if !seen_text {
                            indent += 1;
                        }
                        col += 1;
                    }
                    '\t' => {
                        let next = (col / tab + 1) * tab;
                        if self.show_whitespace {
                            let width = (next - col) as f32 * cw;
                            self.push(
                                quads,
                                left + col as f32 * cw + 2.0,
                                y + mid - 1.0,
                                (width - 4.0).max(2.0),
                                2.0,
                                mark,
                            );
                        }
                        if !seen_text {
                            indent = next;
                        }
                        col = next;
                    }
                    c if self.boxes(c) => {
                        // A box the height of the line's x-height, centred on the
                        // same baseline the whitespace dots use, so a run of
                        // control characters reads as a row of boxes rather than
                        // as a dashed line.
                        self.push(
                            quads,
                            left + col as f32 * cw + 1.0,
                            y + mid - 4.0,
                            (cw - 2.0).max(2.0),
                            8.0,
                            mark,
                        );
                        seen_text = true;
                        col += 1;
                    }
                    _ => {
                        seen_text = true;
                        col += 1;
                    }
                }
            }
            if self.show_indent_guides && indent >= tab {
                let mut at = tab;
                while at <= indent {
                    self.push(quads, left + at as f32 * cw, y, 1.0, self.line_height(), guide);
                    at += tab;
                }
            }
            // Only the last segment of a wrapped line carries the line's end,
            // and "last" is where the document's row map ends the line rather
            // than where a column count would stop.
            let last_segment = end == doc.line_range(row.line).end;
            // A wrapped line's break gets a chevron in the right margin, which is
            // where Notepad++ puts it: the point is to tell a soft break from a
            // hard one without reading the gutter. It sits after the last
            // character the row holds, which a break opportunity may have put
            // short of the pane's width.
            if self.show_wrap_symbol && wrap != 0 && !last_segment {
                let x = left + (end - start) as f32 * cw - 6.0;
                self.push(quads, x, y + mid - 1.0, 4.0, 2.0, mark);
                self.push(quads, x + 2.0, y + mid - 3.0, 2.0, 2.0, mark);
                self.push(quads, x + 2.0, y + mid + 1.0, 2.0, 2.0, mark);
            }
            // The end-of-line mark sits one column past the last character, so it
            // only exists while the walk reached the line's end.
            if self.show_eol && last_segment && !clipped {
                self.push(
                    quads,
                    left + col as f32 * cw + 2.0,
                    y + mid - 3.0,
                    2.0,
                    6.0,
                    mark,
                );
            }
        }
    }

    /// Whether `c` gets a box under the current Show Symbol settings.
    ///
    /// Tab is excluded because it already has a bar of its own, and the two line
    /// breaks are excluded because they are the line's structure rather than its
    /// content. The Unicode separators are only boxed by the wider of the two
    /// settings, which is exactly the difference Notepad++ draws between them.
    fn boxes(&self, c: char) -> bool {
        if c == '\t' || c == '\n' || c == '\r' {
            return false;
        }
        if self.show_control_chars && matches!(c, '\u{2028}' | '\u{2029}' | '\u{85}') {
            return true;
        }
        self.show_non_printing && (c.is_control() || c == '\u{7f}')
    }

    fn push_folds(&self, editor: &Editor, quads: &mut QuadRenderer) {
        let doc = &editor.doc;
        let vp = &editor.viewport;
        let color = self.theme.fold_marker.to_linear();
        let size = 9.0;
        let stroke = 1.0;
        let cx = self.fold_left() + self.fold_width * 0.5;

        for row in &self.rows {
            if row.segment != 0 || !doc.is_foldable(row.line) {
                continue;
            }
            let y = self.y(vp.line_y(row.row)) + (self.line_height() - size) * 0.5;
            let left = cx - size * 0.5;
            let right = cx + size * 0.5 - stroke;
            let bottom = y + size - stroke;
            quads.push(left, y, size, stroke, color);
            quads.push(left, bottom, size, stroke, color);
            quads.push(left, y, stroke, size, color);
            quads.push(right, y, stroke, size, color);
            quads.push(cx - size * 0.25, y + size * 0.5 - stroke * 0.5, size * 0.5, stroke, color);
            if doc.is_folded(row.line) {
                quads.push(cx - stroke * 0.5, y + size * 0.25, stroke, size * 0.5, color);
            }
        }
    }

    /// Queues a rectangle behind each half of the matched bracket pair.
    ///
    /// Drawn before the search matches so a find highlight wins when the two
    /// overlap, which is what you want while stepping through results.
    fn push_braces(&self, editor: &Editor, quads: &mut QuadRenderer) {
        let Some((open, close)) = self.brace else {
            return;
        };
        let vp = &editor.viewport;
        let color = self.theme.match_current.to_linear();
        for row in &self.rows {
            for pos in [open, close] {
                if pos < row.start || pos >= row.end {
                    continue;
                }
                let x = self.text_left() + (pos - row.start) as f32 * self.char_width
                    - vp.scroll_x;
                self.push(
                    quads,
                    x,
                    self.y(vp.line_y(row.row)),
                    self.char_width,
                    self.line_height(),
                    color,
                );
            }
        }
    }

    /// Queues one rectangle per visible line touched by a search match.
    /// Queues a rectangle behind every occurrence of the caret's word.
    ///
    /// Drawn before the search matches so a search highlight wins on the same
    /// character: the search is what the user asked for, the smart highlight is
    /// ambient.
    fn push_smart(&self, editor: &Editor, quads: &mut QuadRenderer) {
        if self.smart.is_empty() {
            return;
        }
        let vp = &editor.viewport;
        let color = self.theme.smart_highlight.to_linear();
        for row in &self.rows {
            for m in &self.smart[first_touching(&self.smart, row.start)..] {
                if m.start >= row.end {
                    break;
                }
                let start = m.start.max(row.start);
                let end = m.end.min(row.end);
                if start >= end {
                    continue;
                }
                let (x0, x1) = self.row_span(editor, row, start, end);
                let x1 = x1.min(self.text_right());
                quads.push(
                    x0,
                    self.y(vp.line_y(row.row)),
                    x1 - x0,
                    self.line_height(),
                    color,
                );
            }
        }
    }

    /// Queues a rectangle behind each range a plugin coloured.
    ///
    /// `indicator_add` names a byte range and nothing about how it looks, so the
    /// colour is this build's: the smart highlight's tint, because a cell grid
    /// has exactly one background for text a mark stands on and the terminal
    /// draws this range in that same tone. The two front-ends therefore say the
    /// same thing in the same colour. Drawn after the bracket pair and before
    /// the user's own style marks and the search matches, so a find's answer
    /// still wins on the characters it shares.
    fn push_plugin_ranges(&self, editor: &Editor, quads: &mut QuadRenderer) {
        if self.plugin_marks.indicators().is_empty() {
            return;
        }
        // Bytes are the plugin's unit and characters are this view's, so the
        // conversion is asked once per frame rather than per row.
        let ranges = self.plugin_marks.ranges(&editor.doc);
        if ranges.is_empty() {
            return;
        }
        let vp = &editor.viewport;
        let colour = self.theme.smart_highlight.to_linear();
        for row in &self.rows {
            for range in &ranges[first_touching(&ranges, row.start)..] {
                if range.start >= row.end {
                    break;
                }
                let Some(part) = clipped(range, row.start, row.end) else {
                    continue;
                };
                let (x0, x1) = self.row_span(editor, row, part.start, part.end);
                let x1 = x1.min(self.text_right());
                quads.push(
                    x0,
                    self.y(vp.line_y(row.row)),
                    x1 - x0,
                    self.line_height(),
                    colour,
                );
            }
        }
    }

    /// Queues one rectangle per visible styled mark, in its style's colour.
    ///
    /// Drawn before the search matches so a match stays visible on top of a mark:
    /// a mark is a note the user made, a match is the answer to a question they
    /// just asked, and the answer should win.
    fn push_style_marks(&self, editor: &Editor, quads: &mut QuadRenderer) {
        let vp = &editor.viewport;
        for (style, color) in self.theme.mark_styles.iter().enumerate() {
            let marks = editor.marks(style);
            if marks.is_empty() {
                continue;
            }
            let color = color.to_linear();
            for row in &self.rows {
                for mark in &marks[first_touching(marks, row.start)..] {
                    if mark.start >= row.end {
                        break;
                    }
                    let start = mark.start.max(row.start);
                    let end = mark.end.min(row.end);
                    if start >= end {
                        continue;
                    }
                    let (x0, x1) = self.row_span(editor, row, start, end);
                    let x1 = x1.min(self.text_right());
                    quads.push(
                        x0,
                        self.y(vp.line_y(row.row)),
                        x1 - x0,
                        self.line_height(),
                        color,
                    );
                }
            }
        }
    }

    fn push_matches(&self, editor: &Editor, quads: &mut QuadRenderer) {
        if self.matches.is_empty() {
            return;
        }
        let vp = &editor.viewport;
        let all = self.theme.match_highlight.to_linear();
        let current = self.theme.match_current.to_linear();

        for row in &self.rows {
            // Find All of a common word in a large file is hundreds of
            // thousands of ranges, and this pass draws a handful per row: the
            // walk starts at the row's place in the list and stops at the first
            // entry past it, as the three passes above already do. Without it
            // every visible row scanned every match, every frame.
            for m in &self.matches[first_touching(&self.matches, row.start)..] {
                if m.start >= row.end {
                    break;
                }
                let start = m.start.max(row.start);
                let end = m.end.min(row.end);
                if start >= end {
                    continue;
                }
                let (x0, x1) = self.row_span(editor, row, start, end);
                let x1 = x1.min(self.text_right());
                let color = if self.current_match.as_ref() == Some(m) {
                    current
                } else {
                    all
                };
                quads.push(
                    x0,
                    self.y(vp.line_y(row.row)),
                    x1 - x0,
                    self.line_height(),
                    color,
                );
            }
        }
    }

    /// Queues one rectangle per visible line touched by a selection.
    fn push_selections(&self, editor: &Editor, quads: &mut QuadRenderer) {
        let doc = &editor.doc;
        let vp = &editor.viewport;
        let color = self.theme.selection.to_linear();

        // The rope is asked once per visible row rather than once per
        // (selection, row): a column block over a few thousand lines is a few
        // thousand selections, and every one of them walked the rope to find the
        // same line ends.
        let line_ends: Vec<usize> = self
            .rows
            .iter()
            .map(|row| doc.line_range(row.line).end)
            .collect();
        for sel in editor.selections.iter() {
            if sel.is_empty() {
                continue;
            }
            for (row, &line_end) in self.rows.iter().zip(&line_ends) {
                let start = sel.start().max(row.start);
                let end = sel.end().min(row.end);
                // A selection that runs past the end of the line covers its
                // terminator, which is drawn as a band to the right edge. Only
                // the last segment of the line can reach the terminator.
                let covers_break = sel.end() > line_end && row.end == line_end;

                if start > end || (start == end && !covers_break) {
                    continue;
                }

                let (x0, x1) = self.row_span(editor, row, start, end);
                let x1 = if covers_break { self.text_right() } else { x1 };
                quads.push(
                    x0,
                    self.y(vp.line_y(row.row)),
                    x1 - x0,
                    self.line_height(),
                    color,
                );
            }
        }
    }

    /// The rectangles the underlined stretches of the visible rows are drawn as,
    /// with the style each one is drawn in.
    ///
    /// The third attribute is not something a shaper can be asked for -- glyphon
    /// draws glyphs and nothing under them -- so it is a bar, placed from the same
    /// glyph boundaries the caret is: a wide character, a tab and a proportional
    /// face all move where a run begins and ends, and a column count knows about
    /// none of them.
    ///
    /// A run that is cut by the row's own span is drawn for the part on screen,
    /// which is what a wrapped line and a horizontally scrolled one both need.
    pub fn underline_rects(&self, editor: &Editor) -> Vec<(f32, f32, f32, f32, Style)> {
        let vp = &editor.viewport;
        let thickness = self.underline_thickness();
        let mut out = Vec::new();
        for row in &self.rows {
            let Some(cached) = self.cache.get(row.line, row.segment) else {
                continue;
            };
            // The cached span counts from the line's first character, and the
            // row it is drawn in is measured from the document's: the line is
            // the bridge between the two.
            let base = editor.doc.line_to_char(row.line);
            let (span_start, span_end) = cached.span;
            for (i, &(start, style)) in cached.runs.iter().enumerate() {
                if !self.palette.attributes(style).underline {
                    continue;
                }
                let next = cached.runs.get(i + 1).map_or(span_end - span_start, |r| r.0);
                let from = (base + span_start + start).max(row.start);
                let to = (base + span_start + next).min(row.end);
                if from >= to {
                    continue;
                }
                let (x0, x1) = self.row_span(editor, row, from, to);
                if x1 - x0 <= 0.0 {
                    continue;
                }
                let top = self.y(vp.line_y(row.row));
                let y = top + self.line_height() - 2.0 * thickness;
                out.push((x0, y, x1 - x0, thickness, style));
            }
        }
        out
    }

    /// How thick an underline is drawn.
    ///
    /// Proportional to the face rather than fixed, because a zoom changes the
    /// glyphs and a bar left at one pixel looks like a rule under 28-point text.
    /// Never thinner than one physical pixel, which is the thinnest thing a
    /// display can draw.
    fn underline_thickness(&self) -> f32 {
        (self.metrics.font_size / 14.0).max(1.0)
    }

    /// Queues one bar per underlined run on screen.
    fn push_underline(&self, editor: &Editor, quads: &mut QuadRenderer) {
        for (x, y, width, height, style) in self.underline_rects(editor) {
            quads.push(x, y, width, height, self.palette.color(style).to_linear());
        }
    }

    /// Rebuilds the rows this frame draws, one entry per visible row.
    ///
    /// Beside [`EditorView::prepare`] rather than in it because it asks the
    /// renderer for nothing: the rows are the document's answer to what is on
    /// screen, and the underline geometry is worked out from them.
    fn sync_rows(&mut self, editor: &mut Editor) {
        let total = editor.doc.visible_line_count();
        let visible = editor.viewport.visible_lines(total);
        self.rows.clear();
        for row in visible {
            let line = editor.doc.line_of_row(row);
            let segment = editor.doc.segment_of_row(row);
            // The row map read forwards: the very offsets the document broke
            // the line at, not a column count. A wrapped row can end at a space
            // before the pane's width, and the drawer, the caret and the pointer
            // all have to cut the line in the same place.
            let (start, end) = segment_span(&mut editor.doc, line, segment);
            self.rows.push(VisibleRow {
                row,
                line,
                segment,
                start,
                end,
            });
        }
    }

    /// Shapes the line number `n` if it is not already cached.
    fn ensure_number(&mut self, n: u32, font_system: &mut FontSystem) {
        if self.numbers.contains_key(&n) {
            return;
        }
        let mut buffer = Buffer::new_empty(self.metrics);
        buffer.set_size(None, None);
        buffer.set_tab_width(self.tab_width);
        buffer.set_text(
            &n.to_string(),
            &Attrs::new().family(self.family),
            Shaping::Basic,
            None,
        );
        buffer.shape_until_scroll(font_system, false);
        self.numbers.insert(n, buffer);
    }

    /// Drops cached numbers that are no longer on screen.
    fn retain_numbers(&mut self) {
        let lo = self.rows.first().map_or(0, |r| r.line) as u32 + 1;
        let hi = self.rows.last().map_or(0, |r| r.line) as u32 + 1;
        self.numbers.retain(|n, _| *n >= lo && *n <= hi);
    }

    /// The text areas to hand to glyphon: line numbers and text, interleaved.
    pub fn text_areas<'a>(&'a self, editor: &Editor) -> Vec<TextArea<'a>> {
        let doc = &editor.doc;
        let vp = &editor.viewport;
        let caret_line = doc.char_to_line(editor.caret());
        let mut areas = Vec::with_capacity(self.rows.len() * 2);

        let gutter_bounds = TextBounds {
            left: self.origin_x as i32,
            top: self.top() as i32,
            right: (self.origin_x + self.gutter_width) as i32,
            bottom: (self.top() + self.text_height()) as i32,
        };
        // Clipped at `text_right`, not at the pane's edge: the minimap and the
        // function list are drawn as quads before the text, so a long line that
        // ran to the pane's edge would be painted over them.
        let text_bounds = TextBounds {
            left: self.text_left() as i32,
            top: self.top() as i32,
            right: self.text_right() as i32,
            bottom: (self.top() + self.text_height()) as i32,
        };

        for row in &self.rows {
            if row.segment != 0 {
                continue;
            }
            let n = row.line as u32 + 1;
            if let Some(buffer) = self.numbers.get(&n) {
                let digits = n.to_string().len() as f32;
                areas.push(TextArea {
                    buffer,
                    left: self.origin_x + self.gutter_width
                        - self.padding
                        - digits * self.char_width,
                    top: self.y(vp.line_y(row.row)),
                    scale: 1.0,
                    bounds: gutter_bounds,
                    default_color: if row.line == caret_line {
                        self.theme.gutter_active.to_cosmic()
                    } else {
                        self.theme.gutter_foreground.to_cosmic()
                    },
                    custom_glyphs: &[],
                });
            }
        }

        for row in &self.rows {
            let Some(cached) = self.cache.get(row.line, row.segment) else {
                continue;
            };
            // An unwrapped line is shaped from the column its window starts at,
            // so the buffer's first glyph belongs that far into the line. A
            // right-to-left document reflects that block about the centre of the
            // text area, which is what puts the shaped row against the right
            // edge. The width reflected with it is the shaped one rather than a
            // column count, because a wide glyph is two columns and the
            // reflection has to follow the pixels the reader can see.
            let Some((left, _)) = self.row_origin(editor, row.line, row.segment, row.row) else {
                continue;
            };
            areas.push(TextArea {
                buffer: &cached.buffer,
                left,
                top: self.y(vp.line_y(row.row)),
                scale: 1.0,
                bounds: text_bounds,
                default_color: self.theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            });
        }

        // The composition has no row of its own, because it is not in the
        // document: it is drawn where the caret stands, in the direction the
        // text will take when it is committed.
        if let (Some(shown), Some((left, top, _, _))) =
            (&self.composition, self.composition_area(self.caret_at))
        {
            areas.push(TextArea {
                buffer: &shown.buffer,
                left,
                top,
                scale: 1.0,
                bounds: text_bounds,
                default_color: self.theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            });
        }

        areas
    }
}

/// Measures the advance width of the font an editor draws with.
///
/// Public so the measurement can be made on whichever thread built the font
/// system; see [`EditorView::with_char_width`].
pub fn measure_editor_char_width(font_system: &mut FontSystem) -> f32 {
    measure_char_width(font_system, Metrics::new(15.0, 20.0), Family::Monospace)
}

/// Measures the advance width of the monospace font.
fn measure_char_width(
    font_system: &mut FontSystem,
    metrics: Metrics,
    family: Family<'static>,
) -> f32 {
    const SAMPLE: &str = "0123456789";
    let mut buffer = Buffer::new_empty(metrics);
    buffer.set_size(None, None);
    buffer.set_text(SAMPLE, &Attrs::new().family(family), Shaping::Basic, None);
    buffer.shape_until_scroll(font_system, false);
    let width = buffer
        .layout_runs()
        .next()
        .map(|run| run.line_w)
        .unwrap_or(0.0);
    if width > 0.0 {
        width / SAMPLE.len() as f32
    } else {
        metrics.font_size * 0.6
    }
}

/// The first entry of a list sorted by `start` that can touch `start`.
///
/// The highlight passes used to walk the whole list once per visible row, which
/// is `rows x matches` every frame: Find All of a common word in a large file is
/// hundreds of thousands of matches against sixty rows, four times over, and the
/// window stops answering. The lists come out of the searcher sorted, so a row's
/// own place in them is a binary search and the walk after it stops at the first
/// entry that starts past the row.
fn first_touching(entries: &[std::ops::Range<usize>], start: usize) -> usize {
    entries.partition_point(|entry| entry.end <= start)
}

/// Where the carried-selection marker goes, or `None` when the pane has no text
/// area to put it in.
///
/// A pane narrower than its own margins inverts the range, and `f32::clamp`
/// panics on an inverted range -- with `panic = "abort"` that is every unsaved
/// tab. The split minimum is 120 px while the gutter, the change-history strip
/// and the minimap together can want more, so a narrow split reaches it, and a
/// pane with no text area has no column to mark.
pub fn drop_marker_x(x: f32, left: f32, right: f32) -> Option<f32> {
    let right = right - 2.0;
    (right > left).then(|| x.clamp(left, right))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    /// A pane narrower than its margins marks nothing instead of panicking.
    ///
    /// The split minimum is 120 px and the gutter, the change-history strip and
    /// the minimap together can want more, so `text_right() - 2` lands left of
    /// `text_left()`. `f32::clamp` panics on an inverted range, and the release
    /// profile aborts on a panic: dragging a selection in such a pane took the
    /// window and every unsaved tab with it.
    /// The row passes answer the same rectangles as a full scan would, without
    /// walking the whole list for every row.
    ///
    /// `first_touching` is the binary search that keeps Find All of a common word
    /// from costing `rows x matches` per frame; the row's own walk then starts at
    /// its place in the list and stops at the first entry past it. Both halves
    /// have to agree with the old full scan, which is what this pins: every entry
    /// the scan would have drawn is drawn, and nothing else is.
    #[test]
    fn the_row_walk_finds_every_entry_the_full_scan_would() {
        let entries: Vec<std::ops::Range<usize>> = vec![
            0..2, 3..5, 9..12, 20..21, 40..60, 61..62, 90..100,
        ];
        // A row covering 10..50 touches three entries: 9..12, 20..21, 40..60.
        let (start, end) = (10, 50);
        let mut touched = Vec::new();
        for entry in &entries[first_touching(&entries, start)..] {
            if entry.start >= end {
                break;
            }
            if entry.end.max(entry.start) > start {
                touched.push(entry.clone());
            }
        }
        assert_eq!(
            touched,
            entries
                .iter()
                .filter(|entry| entry.start < end && entry.end > start)
                .cloned()
                .collect::<Vec<_>>()
        );
        // A row past every entry touches nothing, and the search answers the end.
        assert_eq!(first_touching(&entries, 200), entries.len());
        // An empty list is no special case.
        assert_eq!(first_touching(&[], 0), 0);
    }

    #[test]
    fn a_pane_with_no_text_area_marks_no_carry() {
        // The pane the split allows, with the margins a wide gutter brings.
        assert_eq!(drop_marker_x(200.0, 90.0, 34.0), None);
        assert_eq!(drop_marker_x(200.0, 90.0, 91.0), None, "one pixel is not a column");
        // A pane with room keeps the marker inside the text.
        assert_eq!(drop_marker_x(10.0, 40.0, 400.0), Some(40.0));
        assert_eq!(drop_marker_x(900.0, 40.0, 400.0), Some(398.0));
        assert_eq!(drop_marker_x(120.0, 40.0, 400.0), Some(120.0));
    }
    use nn_core::style;

    /// A keystroke above the pane reshapes the line it was in, and no other.
    ///
    /// The document's own offsets are not what a cached picture is of, and
    /// comparing them made every typed frame redraw the whole pane: one
    /// character typed above a line moves that line's first character, so every
    /// row below it found a span it had not shaped. Ten rows of a ten-line file
    /// is a frame in miniature, and the counter is exact where a clock would not
    /// be.
    #[test]
    fn a_keystroke_above_the_pane_reshapes_only_its_own_line() {
        let mut editor = Editor::new(Document::from_text(&"aaaa\n".repeat(10)));
        let mut view = EditorView::with_char_width(Theme::default(), 8.0);
        let mut fonts = crate::fonts::font_system();
        let palette = Palette::new(Theme::default());
        // Every line of the document, shaped the way a frame shapes a row.
        let spans: Vec<(usize, usize)> = (0..10)
            .map(|line| {
                let start = editor.doc.line_to_char(line);
                (start, start + 4)
            })
            .collect();
        for (line, span) in spans.iter().copied().enumerate() {
            view.cache
                .ensure(&editor.doc, line, 0, span, 0, &mut fonts, &palette, true);
        }
        assert_eq!(view.cache.shaped, 10, "the first frame shaped every row");
        // One character typed at the very top of the file, which the frame that
        // follows sees as a new revision.
        editor.doc.insert(0, "x");
        for line in 0..10 {
            let start = editor.doc.line_to_char(line);
            let end = start + if line == 0 { 5 } else { 4 };
            view.cache
                .ensure(&editor.doc, line, 0, (start, end), 0, &mut fonts, &palette, true);
        }
        assert_eq!(
            view.cache.shaped, 11,
            "the keystroke reshaped the pane, not the line it was typed in"
        );
    }

    /// The ligature row is a shaping option, and the cache is what it changes.
    ///
    /// The face that would ligate `->` is not guaranteed on a test machine, so
    /// this holds the contract rather than the picture: off is an empty feature
    /// set (the shaper's own default, which is what the editor drew before the
    /// row existed), on is the three a programming face keys its ligatures off,
    /// and moving the row drops every cached shape so the next frame reshapes.
    #[test]
    fn the_ligature_row_asks_for_the_three_features_and_drops_the_shapes() {
        let editor = Editor::new(Document::from_text("fn main() { a -> b; }\n"));
        let mut view = EditorView::with_char_width(Theme::default(), 8.0);
        assert!(!view.ligatures, "the row starts off");
        // A line shaped and cached: the cache is what the row has to drop.
        let mut fonts = crate::fonts::font_system();
        let palette = Palette::new(Theme::default());
        let end = editor.doc.len_chars();
        view.cache.ensure(
            &editor.doc,
            0,
            0,
            (0, end),
            0,
            &mut fonts,
            &palette,
            true,
        );
        assert_eq!(view.cache.lines.len(), 1, "nothing was cached to drop");
        view.set_ligatures(true);
        assert!(view.ligatures);
        assert!(
            view.cache.lines.is_empty(),
            "the cache survived a change of shaping"
        );
        assert!(view.cache.ligatures, "the rebuilt cache lost the row");
        // Setting it to what it already is changes nothing, and drops nothing.
        view.set_ligatures(true);
        assert!(view.ligatures);
        view.set_ligatures(false);
        assert!(!view.ligatures);
        assert!(!view.cache.ligatures);
    }

    #[test]
    fn the_three_ligature_features_are_what_the_row_turns_on() {
        // `FontFeatures` keeps its list private, so the count is the observable:
        // nothing is asked for when the row is off, and three things when it is
        // on, which is what `liga`, `clig` and `calt` are.
        let off = format!("{:?}", features(false));
        assert_eq!(off, format!("{:?}", FontFeatures::new()));
        let on = format!("{:?}", features(true));
        assert_ne!(on, off);
        // One `tag:` per feature asked for: `liga`, `clig` and `calt`.
        assert_eq!(on.matches("tag:").count(), 3);
        assert_eq!(off.matches("tag:").count(), 0);
    }

    /// A document of `lines` lines, each roughly `width` characters wide.
    ///
    /// The numbers are part of the text so a line can be recognised in a
    /// failure, and the padding makes lines long enough to wrap.
    fn document(lines: usize, width: usize) -> Document {
        let mut text = String::new();
        for line in 0..lines {
            text.push_str(&format!("{line:04} "));
            text.push_str(&"x".repeat(width.saturating_sub(5)));
            text.push('\n');
        }
        Document::from_text(&text)
    }

    /// A view sized like a window, as if one frame had already been drawn.
    fn view(editor: &mut Editor, width: f32, height: f32) -> EditorView {
        let mut view = EditorView::with_char_width(Theme::default(), 8.0);
        view.set_text_height(height);
        view.resize(editor, width, height);
        view.last_rows = editor.viewport.full_line_count();
        view
    }

    /// One resize, the way `prepare` sees it.
    fn resize(view: &mut EditorView, editor: &mut Editor, height: f32) -> bool {
        view.set_text_height(height);
        view.resize(editor, 900.0, height);
        let reflowed = view.sync_wrap(editor);
        view.keep_the_caret_in_view(editor, reflowed);
        reflowed
    }

    #[test]
    fn the_change_history_strip_stands_between_the_folds_and_the_text() {
        let mut editor = Editor::new(document(3, 10));
        let mut view = view(&mut editor, 900.0, 120.0);
        // On by default, as the manual's box is, and four pixels wide at scale 1.
        assert!(view.show_change_history());
        assert!((view.history_width() - 4.0).abs() < 0.01);
        assert!((view.history_left() - view.fold_left() - view.fold_width()).abs() < 0.01);
        assert!((view.text_left() - view.history_left() - view.history_width()).abs() < 0.01);
        // Off is no column at all: the text takes the strip's pixels back, and
        // nothing else in the layout moves.
        let before = view.text_left();
        view.set_show_change_history(false);
        assert_eq!(view.history_width(), 0.0);
        assert!((before - view.text_left() - 4.0).abs() < 0.01);
        // And it doubles with the display, as every other pixel does.
        view.set_show_change_history(true);
        view.set_scale(2.0);
        assert!((view.history_width() - 8.0).abs() < 0.01);
    }

    #[test]
    fn a_view_starts_with_no_bars_and_takes_the_ones_the_frame_reads() {
        let mut editor = Editor::new(document(4, 10));
        let mut view = view(&mut editor, 900.0, 200.0);
        // Nothing has been typed, so the strip is there and says nothing.
        assert!(view.change_margin.is_empty());
        assert_eq!(
            view.change_margin.status(1),
            nn_shared::changelog::Status::Untouched
        );
        // The frame hands over the margin its tab's stack makes; the view does
        // not keep a stack of its own.
        editor.insert("x");
        let margin = Margin::of(editor.history(), editor.redo_history(), 0);
        assert_eq!(margin.status(1), nn_shared::changelog::Status::Modified);
        view.set_change_margin(margin);
        assert!(!view.change_margin.is_empty());
        assert_eq!(
            view.change_margin.status(1),
            nn_shared::changelog::Status::Modified
        );
    }

    #[test]
    fn a_plugin_range_is_clipped_to_each_row_it_touches() {
        // A range that starts on one line and ends on the next has a rectangle on
        // both, and each one is bounded by the row rather than by the document.
        let range = 4..13;
        assert_eq!(clipped(&range, 0, 10), Some(4..10));
        assert_eq!(clipped(&range, 10, 20), Some(10..13));
        // A range wholly off the row draws nothing there.
        assert_eq!(clipped(&range, 13, 20), None);
        assert_eq!(clipped(&range, 0, 4), None);
        // And an empty row or an empty range is no rectangle either.
        assert_eq!(clipped(&range, 5, 5), None);
        assert_eq!(clipped(&(6..6), 0, 20), None);
    }

    #[test]
    fn a_plugin_mark_stands_clear_of_the_bookmark_s_dot() {
        let mut editor = Editor::new(document(3, 10));
        let mut view = view(&mut editor, 900.0, 120.0);
        let (x, width) = view.plugin_marker_area();
        // The bar is in the bookmark margin, at its left edge, and the dot is
        // centred six pixels across: the two marks never touch, so a line that
        // carries both draws both.
        assert!((x - view.bookmark_left()).abs() < 0.01);
        assert!(width >= 1.0);
        let dot_left = view.bookmark_left() + view.bookmark_width * 0.5 - 3.0;
        assert!(x + width <= dot_left, "{} {}", x + width, dot_left);
        // The width follows the display scale, as every other pixel does.
        view.set_scale(2.0);
        assert!((view.plugin_marker_area().1 - 4.0).abs() < 0.01);
    }

    #[test]
    fn the_view_takes_the_marks_the_tab_holds_and_gives_them_back() {
        let mut editor = Editor::new(document(3, 10));
        let mut view = view(&mut editor, 900.0, 120.0);
        assert!(view.plugin_marks.is_empty());
        let mut marks = nn_shared::pluginmarks::Marks::default();
        marks.set(
            &[nn_core::plugin::Marker { line: 1, kind: 3 }],
            &[nn_core::plugin::Indicator {
                start: 0,
                len: 2,
                id: 5,
            }],
        );
        view.set_plugin_marks(marks.clone());
        assert_eq!(view.plugin_marks, marks);
        assert!(view.plugin_marks.marked(1));
        // One conversion, in the document's own unit: the two bytes are the
        // two characters the drawer clips to a row.
        assert_eq!(view.plugin_marks.ranges(&editor.doc), vec![0..2]);
    }

    #[test]
    fn resizing_leaves_a_view_that_was_scrolled_away_from_the_caret_alone() {
        // The wheel scrolls without moving the caret, so this is the ordinary
        // state of a reader three hundred lines into a file whose caret is
        // still on line one. Resizing used to chase the caret and throw that
        // place away.
        let mut editor = Editor::new(document(500, 20));
        let mut view = view(&mut editor, 900.0, 420.0);
        assert_eq!(editor.viewport.full_line_count(), 21);
        editor.viewport.first_line = 100;
        editor.set_caret(0);
        assert_eq!(editor.caret_row(), Some(0));

        resize(&mut view, &mut editor, 700.0);
        assert_eq!(editor.viewport.first_line, 100, "growing moved the view");

        resize(&mut view, &mut editor, 200.0);
        assert_eq!(editor.viewport.first_line, 100, "shrinking moved the view");
    }

    #[test]
    fn a_window_that_shrinks_keeps_the_caret_it_was_showing() {
        let mut editor = Editor::new(document(500, 20));
        let mut view = view(&mut editor, 900.0, 420.0);
        editor.viewport.first_line = 100;
        editor.set_caret(editor.doc.line_to_char(110));
        assert_eq!(editor.caret_row(), Some(110));

        resize(&mut view, &mut editor, 200.0);

        let total = editor.doc.visible_line_count();
        let visible = editor.viewport.visible_lines(total);
        assert!(
            visible.contains(&110),
            "the caret is off screen at {visible:?}"
        );
    }

    #[test]
    fn a_window_that_grows_does_not_scroll_to_a_visible_caret() {
        let mut editor = Editor::new(document(500, 20));
        let mut view = view(&mut editor, 900.0, 420.0);
        editor.viewport.first_line = 100;
        editor.set_caret(editor.doc.line_to_char(105));

        resize(&mut view, &mut editor, 700.0);

        assert_eq!(editor.viewport.first_line, 100);
    }

    #[test]
    fn wrapping_keeps_the_line_under_the_top_edge() {
        // Rows are a function of the wrap width, so a resize renumbers every one
        // of them: without a remap the top row would show another line.
        let mut editor = Editor::new(document(300, 200));
        let mut view = view(&mut editor, 900.0, 420.0);
        editor.viewport.first_line = 40;
        assert_eq!(editor.doc.wrap_cols(), 0);
        assert_eq!(editor.doc.line_of_row(40), 40);

        editor.doc.set_wrap_choice(Some(true));
        let reflowed = view.sync_wrap(&mut editor);

        assert!(reflowed, "the wrap width did not change");
        assert!(editor.doc.wrap_cols() > 0);
        assert_eq!(
            editor.doc.line_of_row(editor.viewport.first_line),
            40,
            "the top of the view moved to another line"
        );
    }

    #[test]
    fn a_wider_window_that_unwraps_keeps_the_line_too() {
        let mut editor = Editor::new(document(300, 200));
        let mut view = view(&mut editor, 900.0, 420.0);
        editor.doc.set_wrap_choice(Some(true));
        view.sync_wrap(&mut editor);
        editor.viewport.first_line = editor.doc.row_of_line(40).unwrap();

        editor.doc.set_wrap_choice(Some(false));
        let reflowed = view.sync_wrap(&mut editor);

        assert!(reflowed);
        assert_eq!(editor.doc.wrap_cols(), 0);
        assert_eq!(editor.doc.line_of_row(editor.viewport.first_line), 40);
    }

    #[test]
    fn a_held_wrap_keeps_the_width_until_the_window_stops() {
        // A drag sends a width per step, and each one renumbers every row of
        // the document: on a file of tens of megabytes that walk is longer
        // than the frame. Held, the width the document has stays put;
        // released, the frame after the last step reflows once.
        let mut editor = Editor::new(document(300, 200));
        let mut wide = view(&mut editor, 900.0, 420.0);
        editor.doc.set_wrap_choice(Some(true));
        assert!(wide.sync_wrap(&mut editor));
        let width = editor.doc.wrap_cols();
        assert!(width > 0);

        let mut narrow = view(&mut editor, 500.0, 420.0);
        narrow.hold_wrap(true);
        assert!(!narrow.sync_wrap(&mut editor), "a held wrap reflowed");
        assert_eq!(editor.doc.wrap_cols(), width, "the width moved anyway");

        narrow.hold_wrap(false);
        assert!(narrow.sync_wrap(&mut editor), "the release did not reflow");
        assert_ne!(editor.doc.wrap_cols(), width, "the release kept the old width");
    }

    #[test]
    fn a_held_wrap_never_holds_the_first_one() {
        // Nothing to renumber before a document has wrapped at all, and text
        // that arrived unwrapped would be a frame the reader has to sit
        // through: the first wrap goes through whatever the window is doing.
        let mut editor = Editor::new(document(300, 200));
        let mut view = view(&mut editor, 900.0, 420.0);
        view.set_wrap_default(true);
        view.hold_wrap(true);
        assert!(view.sync_wrap(&mut editor), "the first wrap was held");
        assert!(editor.doc.wrap_cols() > 0);
    }

    #[test]
    fn a_document_that_has_not_chosen_follows_the_preference() {
        // Three answers, and `None` is the one a new tab and an older session
        // line both give: the preferences row decides until the document does.
        let mut editor = Editor::new(document(300, 200));
        let mut view = view(&mut editor, 900.0, 420.0);
        assert_eq!(editor.doc.wrap(), None);
        assert_eq!(editor.doc.wrap_cols(), 0);

        view.set_wrap_default(true);
        assert!(view.sync_wrap(&mut editor), "the preference did not reflow");
        let wrapped = editor.doc.wrap_cols();
        assert!(wrapped > 0, "a document on the default did not wrap");

        // The choice is still nobody's, so the preference can still change it.
        view.set_wrap_default(false);
        assert!(view.sync_wrap(&mut editor));
        assert_eq!(editor.doc.wrap_cols(), 0);
        assert_eq!(editor.doc.wrap(), None);
    }

    #[test]
    fn two_documents_keep_their_own_wrap_choice() {
        // One window, prose wrapped and code not, which is what a per-document
        // choice buys: the second document's reflow must not touch the first.
        let mut prose = Editor::new(document(300, 200));
        let mut first = view(&mut prose, 900.0, 420.0);
        prose.doc.set_wrap_choice(Some(true));
        first.sync_wrap(&mut prose);
        let width = prose.doc.wrap_cols();
        assert!(width > 0);

        let mut code = Editor::new(document(300, 200));
        code.doc.set_wrap_choice(Some(false));
        let mut second = view(&mut code, 900.0, 420.0);
        // Nothing to reflow: an unwrapped document has no width of its own.
        assert!(!second.sync_wrap(&mut code));
        assert_eq!(code.doc.wrap_cols(), 0, "the second document wrapped");
        assert_eq!(
            prose.doc.wrap_cols(),
            width,
            "the first document was reflowed by the second"
        );
        // And the preference is not consulted for either of them.
        second.set_wrap_default(true);
        second.sync_wrap(&mut code);
        assert_eq!(code.doc.wrap_cols(), 0, "a choice was overruled");
    }

    #[test]
    fn a_narrower_window_reflows_only_the_wrapped_document() {
        let mut editor = Editor::new(document(300, 200));
        let mut wrapped = view(&mut editor, 900.0, 420.0);
        editor.doc.set_wrap_choice(Some(true));
        wrapped.sync_wrap(&mut editor);
        let wide = editor.doc.wrap_cols();
        wrapped.resize(&mut editor, 500.0, 420.0);
        wrapped.sync_wrap(&mut editor);
        assert!(
            editor.doc.wrap_cols() < wide,
            "a narrower pane did not wrap sooner"
        );

        // The unwrapped one has no width to change, however the pane is sized.
        let mut plain = Editor::new(document(300, 200));
        let mut other = view(&mut plain, 900.0, 420.0);
        plain.doc.set_wrap_choice(Some(false));
        other.sync_wrap(&mut plain);
        other.resize(&mut plain, 500.0, 420.0);
        other.sync_wrap(&mut plain);
        assert_eq!(plain.doc.wrap_cols(), 0);
    }

    #[test]
    fn the_window_covers_every_column_that_fits() {
        // Whatever the horizontal scroll, the columns the pane shows must be
        // inside the window that gets shaped, or a line would draw blank at its
        // right edge.
        let (char_width, across) = (8.0, 800.0);
        for step in 0..200 {
            let scroll_x = step as f32 * 31.0;
            let (first, columns) = line_window(scroll_x, char_width, across);
            let left = (scroll_x / char_width) as usize;
            assert_eq!(first % WINDOW_MARGIN, 0, "window is not aligned");
            assert!(first <= left, "window starts past the left edge");
            assert!(
                first + columns >= left + 100,
                "window ends before the right edge at scroll {scroll_x}"
            );
        }
    }

    #[test]
    fn a_scroll_shorter_than_the_margin_keeps_the_window() {
        // The point of the margin: dragging a few columns must not reshape every
        // line in the pane.
        let first = line_window(0.0, 8.0, 800.0).0;
        for column in 0..WINDOW_MARGIN {
            let scroll_x = column as f32 * 8.0;
            assert_eq!(line_window(scroll_x, 8.0, 800.0).0, first);
        }
        assert!(line_window(WINDOW_MARGIN as f32 * 8.0, 8.0, 800.0).0 > first);
    }

    #[test]
    fn the_window_stops_at_the_end_of_the_line() {
        // A line shorter than its window is shaped whole; a longer one is cut
        // where the window ends.
        let line = Document::from_text(&format!("{}\n", "x".repeat(30_000)));
        assert_eq!(window_bounds(&line, 0..30_000, (640, 164)), (640, 804));

        let short = Document::from_text(&format!("{}\n", "x".repeat(700)));
        assert_eq!(window_bounds(&short, 0..700, (640, 164)), (640, 700));

        let tiny = Document::from_text(&format!("{}\n", "x".repeat(100)));
        assert_eq!(window_bounds(&tiny, 0..100, (640, 164)), (100, 100));
    }

    #[test]
    fn a_tabbed_line_is_shaped_from_its_start() {
        // A tab is not one column wide, so a window starting inside a tabbed
        // line would be drawn where the text is not. Those lines keep their start
        // and are cut at the window's right edge alone -- comparing rendered
        // frames caught this, 79,168 pixels of a tabbed file displaced by a
        // window that started at column 640.
        let plain = "x".repeat(2_000);
        let tabbed = Document::from_text(&format!("\t\t{plain}\n"));
        assert_eq!(window_bounds(&tabbed, 0..2_002, (640, 164)), (0, 804));

        let narrow = Document::from_text(&format!("{plain}x\n"));
        assert_eq!(window_bounds(&narrow, 0..2_001, (640, 164)), (640, 804));

        let wide = Document::from_text(&format!("{}\n", "é".repeat(2_000)));
        assert_eq!(window_bounds(&wide, 0..2_001, (640, 164)), (0, 804));
    }

    #[test]
    fn a_long_line_is_shaped_only_as_far_as_its_window() {
        // The cost of a frame used to grow with the longest line in the file:
        // shaping a record of thirty thousand characters took a whole second a
        // frame. Only the window is shaped now.
        let mut font_system = FontSystem::new();
        let palette = Palette::new(Theme::DARK);
        let mut cache = LineCache::new(Metrics::new(15.0, 20.0), Family::Monospace, 4);
        let doc = Document::from_text(&format!("{}\n", "x".repeat(30_000)));

        cache.ensure(&doc, 0, 0, (640, 804), 640, &mut font_system, &palette, false);

        let cached = cache.get(0, 0).expect("the line was not shaped");
        assert_eq!(cached.window, 640);
        assert_eq!(cached.text.chars().count(), 164);
    }

    /// Shapes the first line of `editor` the way a frame would, without a
    /// window: the frame's own call is a cache fill once the rows are known.
    fn shape_row(view: &mut EditorView, editor: &mut Editor) {
        shape_segment(view, editor, 0);
    }

    /// Shapes one wrapped segment of the first line, the way a frame would.
    fn shape_segment(view: &mut EditorView, editor: &mut Editor, segment: u16) {
        shape_segment_on(view, editor, 0, segment);
    }

    /// Shapes one wrapped segment of `line`, the way a frame would.
    ///
    /// A wrapped line is shaped a segment at a time, from its segment's first
    /// character rather than from the line's, which is the difference the
    /// mapping has to survive: the caret counts its offset from the segment and
    /// the shaped glyphs count from their own first byte.
    fn shape_segment_on(view: &mut EditorView, editor: &mut Editor, line: usize, segment: u16) {
        let mut font_system = crate::fonts::font_system();
        let (span, front) = if editor.doc.wrap_cols() == 0 {
            let range = editor.doc.line_range(line);
            let (start, end) = window_bounds(&editor.doc, range.clone(), (0, 200));
            ((start, end), start - range.start)
        } else {
            (segment_span(&mut editor.doc, line, segment), 0)
        };
        view.cache.ensure(
            &editor.doc,
            line,
            segment,
            span,
            front,
            &mut font_system,
            &view.palette,
            true,
        );
    }

    /// How many characters of the first line were shaped.
    fn shaped(view: &EditorView) -> usize {
        view.cache
            .get(0, 0)
            .expect("the row was not shaped")
            .text
            .chars()
            .count()
    }

    /// How many characters of one wrapped segment of the first line were shaped.
    fn shaped_segment(view: &EditorView, segment: u16) -> usize {
        view.cache
            .get(0, segment)
            .expect("the segment was not shaped")
            .text
            .chars()
            .count()
    }

    /// Every offset of the shaped row: the caret is drawn at one x and a click
    /// at that x comes back to the same x.
    ///
    /// The property that matters. It holds for a combining mark by landing on the
    /// glyph the mark belongs to, which is why the round trip is asserted on the
    /// pixel rather than on the offset: two offsets inside one cluster are one
    /// place on screen, and a caret placed at either is drawn in the same spot.
    fn round_trip(view: &mut EditorView, editor: &mut Editor) {
        let line_start = editor.doc.line_to_char(0);
        for offset in 0..=shaped(view) {
            editor.set_caret(line_start + offset);
            let (x, y) = view.caret_point(editor);
            let pos = view.char_at(x, y, editor);
            editor.set_caret(pos);
            let (back, _) = view.caret_point(editor);
            assert!(
                (back - x).abs() < 0.5,
                "offset {offset} was drawn at {x} and clicked back to {back}"
            );
        }
    }

    /// The x of the caret at each offset of the first line.
    fn caret_xs(view: &mut EditorView, editor: &mut Editor) -> Vec<f32> {
        let line_start = editor.doc.line_to_char(0);
        (0..=shaped(view))
            .map(|offset| {
                editor.set_caret(line_start + offset);
                view.caret_point(editor).0
            })
            .collect()
    }

    /// The same round trip, one wrapped segment at a time.
    ///
    /// The segment's first character is the origin, because that is where its
    /// shaping starts and where the caret's offset is counted from. The offset
    /// that ends a segment is not walked here: it is the next segment's first
    /// character, drawn on the next row, and that row asserts it in its turn. So
    /// only the last segment walks its end, which is the end of the line.
    fn round_trip_segment(view: &mut EditorView, editor: &mut Editor, segment: u16) {
        let segments = editor.doc.segments_of_line(0);
        let base = segment_span(&mut editor.doc, 0, segment).0;
        let end = shaped_segment(view, segment);
        let offsets = 0..if segment + 1 == segments {
            end + 1
        } else {
            end
        };
        for offset in offsets {
            editor.set_caret(base + offset);
            let (x, y) = view.caret_point(editor);
            let pos = view.char_at(x, y, editor);
            editor.set_caret(pos);
            let (back, _) = view.caret_point(editor);
            assert!(
                (back - x).abs() < 0.5,
                "segment {segment} offset {offset} was drawn at {x} and clicked back to {back}"
            );
        }
    }

    #[test]
    fn a_hebrew_word_draws_its_caret_on_the_glyph_before_the_one_the_column_names() {
        // A Hebrew line shaped by cosmic-text comes out in reading order, so the
        // first character's boundary is the rightmost one and each character
        // after it is drawn to the left. A caret read from `column * char_width`
        // would move rightwards through this word and land on the wrong letter,
        // which is the whole of the bug the entry describes.
        let mut editor = Editor::new(Document::from_text("שלום\n"));
        let mut view = view(&mut editor, 800.0, 420.0);
        shape_row(&mut view, &mut editor);

        let xs = caret_xs(&mut view, &mut editor);
        assert_eq!(xs.len(), 5, "the word was not shaped whole");
        for (offset, pair) in xs.windows(2).enumerate() {
            assert!(
                pair[1] < pair[0],
                "offset {} was drawn right of offset {offset}: {xs:?}",
                offset + 1
            );
        }
        round_trip(&mut view, &mut editor);
    }

    #[test]
    fn a_mixed_hebrew_and_latin_line_keeps_both_runs_where_they_are_drawn() {
        // Two directions in one row is the case no whole-row reflection can
        // answer: the caret follows the Latin run rightwards and the Hebrew run
        // leftwards, in the order the shaper put them on screen.
        let mut editor = Editor::new(Document::from_text("abc שלום def\n"));
        let mut view = view(&mut editor, 800.0, 420.0);
        shape_row(&mut view, &mut editor);

        let xs = caret_xs(&mut view, &mut editor);
        // The Latin word at the start grows to the right...
        for pair in xs[..4].windows(2) {
            assert!(pair[1] > pair[0], "the latin run was not left to right: {xs:?}");
        }
        // ...and the Hebrew one is drawn across it, its boundaries descending.
        for pair in xs[5..9].windows(2) {
            assert!(pair[1] < pair[0], "the hebrew run was not right to left: {xs:?}");
        }
        assert!(xs.iter().all(|x| (view.text_left()..=view.text_right()).contains(x)));
        round_trip(&mut view, &mut editor);
    }

    #[test]
    fn a_pointed_hebrew_word_keeps_the_niqqud_with_its_letter() {
        // A combining mark is not a cell: it shares the cluster of the letter it
        // sits under, so its offset and the letter's are one place on screen.
        let mut editor = Editor::new(Document::from_text("שָׁלוֹם\n"));
        let mut view = view(&mut editor, 800.0, 420.0);
        shape_row(&mut view, &mut editor);

        let xs = caret_xs(&mut view, &mut editor);
        assert!(xs.len() > 4, "the points were not in the line");
        assert!(
            xs.windows(2).any(|pair| (pair[1] - pair[0]).abs() < 0.5),
            "every offset took a whole cell: {xs:?}"
        );
        round_trip(&mut view, &mut editor);
    }

    #[test]
    fn a_mirrored_row_is_drawn_from_its_right_edge() {
        // The paragraph direction puts the row against the right edge of the text
        // area, and the caret at the row's first boundary is at that edge too --
        // read from the glyph, not from a reflection of a column.
        let mut editor = Editor::new(Document::from_text("שלום\n"));
        let mut view = view(&mut editor, 800.0, 420.0);
        shape_row(&mut view, &mut editor);

        let line_start = editor.doc.line_to_char(0);
        editor.set_caret(line_start);
        let width = view
            .cache
            .get(0, 0)
            .expect("the row was not shaped")
            .width();
        // Left to right, the row starts at the text area's left edge, so the
        // boundary of its first character is the row's width in.
        let (ltr, y) = view.caret_point(&mut editor);
        assert!(
            (ltr - (view.text_left() + width)).abs() < 0.5,
            "the row did not start at the left edge: {ltr} for a width of {width}"
        );
        // Mirrored, the same row ends at the right edge, and the same boundary is
        // there -- a whole row's width away from where it was.
        view.set_direction(TextDirection::Rtl);
        let (rtl, _) = view.caret_point(&mut editor);
        assert!(
            (rtl - view.text_right()).abs() < 0.5,
            "the mirrored row did not end at the right edge: {rtl}"
        );
        assert_eq!(y, view.top(), "the row moved down the page");
        round_trip(&mut view, &mut editor);
    }

    #[test]
    fn a_latin_row_told_to_read_right_to_left_is_placed_and_not_reversed() {
        // The two rows place a document; they do not order it. cosmic-text takes
        // the paragraph level from each line's own first strong character, so a
        // Latin line is left to right inside the shaped row whichever way the
        // document is set, and choosing RTL moves that row to the right edge and
        // stops there. The property is worth a test of its own because the
        // opposite would look like a working feature: a reader pressing the row on
        // a Latin file and finding their line drawn backwards would have no way to
        // tell a second bidi pass from a first one.
        let mut editor = Editor::new(Document::from_text("abc\n"));
        let mut view = view(&mut editor, 800.0, 420.0);
        shape_row(&mut view, &mut editor);
        let cw = view.char_width();

        let ltr = caret_xs(&mut view, &mut editor);
        view.set_direction(TextDirection::Rtl);
        let rtl = caret_xs(&mut view, &mut editor);
        assert_eq!(ltr.len(), 4, "the sample is three characters and an end");

        // Every boundary moved right by the same amount, which is what placing
        // the row there means: the reflection is a translation of the picture.
        let moved = rtl[0] - ltr[0];
        assert!(moved > cw, "the row was not moved to the right edge: {moved}");
        for (a, b) in ltr.iter().zip(&rtl) {
            assert!(
                (b - a - moved).abs() < 0.5,
                "a boundary moved by something else: {ltr:?} against {rtl:?}"
            );
        }
        // Its letters keep their order: the boundaries step rightwards by one
        // glyph's advance, whatever that advance is, and the row ends at the text
        // area's right edge rather than at its left one.
        let advance = rtl[1] - rtl[0];
        assert!(advance > 0.0, "the row reads rightwards: {rtl:?}");
        for pair in rtl.windows(2) {
            assert!(
                (pair[1] - pair[0] - advance).abs() < 0.5,
                "a latin row was reordered: {rtl:?}"
            );
        }
        assert!(
            (rtl[3] - view.text_right()).abs() < 0.5,
            "the row did not end at the right edge: {rtl:?}"
        );
        round_trip(&mut view, &mut editor);
    }

    #[test]
    fn a_wrapped_hebrew_line_keeps_its_caret_and_its_clicks_across_the_break() {
        // Wrapping is where a mapping read from a shaped row has the most to get
        // wrong: the line becomes several rows, each shaped from its own first
        // character, so the caret's offset counts from the segment while the
        // glyphs count from their own byte. The failures are visible ones -- a
        // caret a segment's worth of characters away, or a click that lands on
        // the row above -- so the round trip is asserted on every offset of every
        // segment of a mirrored line, which is the case a reader of a Hebrew
        // paragraph with prose wrapping meets first.
        let mut editor = Editor::new(Document::from_text(
            "שלום עולם זה טקסט ארוך מאוד שנועד להישבר לשתי שורות או לשלוש\n",
        ));
        let mut view = view(&mut editor, 300.0, 420.0);
        view.set_wrap_default(true);
        assert!(view.sync_wrap(&mut editor), "the line did not wrap");
        let wrap = editor.doc.wrap_cols();
        assert!(wrap > 0, "the document has no wrap width");
        view.set_direction(TextDirection::Rtl);

        let segments = editor.doc.segments_of_line(0);
        assert!(segments > 1, "the sample fits one row of {wrap} columns");
        for segment in 0..segments as u16 {
            shape_segment(&mut view, &mut editor, segment);
            round_trip_segment(&mut view, &mut editor, segment);
        }

        // Each row is right aligned, whichever segment it holds, and the second
        // is one line under the first. A whole-row reflection that forgot the
        // segment would put the second row where the first one starts.
        let line_start = editor.doc.line_to_char(0);
        editor.set_caret(line_start);
        let (first, top) = view.caret_point(&mut editor);
        let second_start = editor.doc.segment_range(0, 1).start;
        editor.set_caret(line_start + second_start);
        let (second, next) = view.caret_point(&mut editor);
        for x in [first, second] {
            assert!(
                (x - view.text_right()).abs() < 0.5,
                "a row did not end at the right edge: {x} against {}",
                view.text_right()
            );
        }
        assert!(
            (next - top - view.line_height()).abs() < 0.5,
            "the second row is not one line down: {next} against {top}"
        );
    }

    #[test]
    fn a_wrapped_row_is_cut_where_the_document_broke_it() {
        // Prose is where the row map and the drawer used to disagree: the
        // document breaks a row at a space, while the view divided the line
        // every `wrap` characters. The first character of the second row then
        // belonged to the shaped row above it, so the caret was drawn over the
        // word the break had kept whole and a click there landed in another
        // word. The row's range is read from the document's row table now, and
        // this is the property that says so, on two lines rather than the first
        // one -- `segment_range` answers in offsets within the line, so reading
        // it without the line's start is right only on line one.
        let sentence =
            "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron\n";
        let mut editor = Editor::new(Document::from_text(&format!("{sentence}{sentence}")));
        let mut view = view(&mut editor, 200.0, 420.0);
        view.set_wrap_default(true);
        assert!(view.sync_wrap(&mut editor), "the lines did not wrap");
        let wrap = editor.doc.wrap_cols();
        for line in 0..2 {
            let segments = editor.doc.segments_of_line(line);
            assert!(segments > 2, "line {line} fits one row of {wrap} columns");
            let line_start = editor.doc.line_to_char(line);
            let first_row = editor.doc.row_of_line(line).expect("line {line} is hidden");
            for segment in 0..segments {
                let span = segment_span(&mut editor.doc, line, segment);
                assert_eq!(
                    span.0,
                    line_start + editor.doc.segment_range(line, segment).start,
                    "line {line} segment {segment} lost its line"
                );
                shape_segment_on(&mut view, &mut editor, line, segment);
                let shaped = view
                    .cache
                    .get(line, segment)
                    .expect("the row was not shaped")
                    .text
                    .clone();
                assert_eq!(
                    shaped,
                    editor.doc.slice(span.0..span.1),
                    "line {line} segment {segment} was shaped from the wrong characters"
                );
                editor.set_caret(span.0);
                let (x, y) = view.caret_point(&mut editor);
                assert_eq!(
                    y,
                    view.top() + (first_row + segment as usize) as f32 * view.line_height(),
                    "line {line} segment {segment} was drawn on another row"
                );
                assert_eq!(
                    view.char_at(x, y, &mut editor),
                    span.0,
                    "a click at the start of line {line} segment {segment} landed elsewhere"
                );
            }
            // The line ends where its last row ends, not a column count past it.
            let last = segment_span(&mut editor.doc, line, segments - 1);
            assert_eq!(last.1, editor.doc.line_range(line).end);
        }
    }

    #[test]
    fn a_documents_direction_is_read_from_its_own_first_line() {
        // `unicode-bidi`'s paragraph level, not a table of scripts: the run
        // cosmic-text shaped says which way the line reads, digits and spaces
        // before the first strong character included.
        let mut font_system = crate::fonts::font_system();
        assert_eq!(
            TextDirection::of_line(&mut font_system, "שלום עולם"),
            TextDirection::Rtl
        );
        assert_eq!(
            TextDirection::of_line(&mut font_system, "مرحبا بالعالم"),
            TextDirection::Rtl
        );
        assert_eq!(
            TextDirection::of_line(&mut font_system, "hello world"),
            TextDirection::Ltr
        );
        // A line that opens with digits and spaces reads with its first strong
        // character, which is the Hebrew one.
        assert_eq!(
            TextDirection::of_line(&mut font_system, " 123 שלום"),
            TextDirection::Rtl
        );
        // Nothing strong at all is the algorithm's own default.
        assert_eq!(
            TextDirection::of_line(&mut font_system, "123 + 456"),
            TextDirection::Ltr
        );
        assert_eq!(
            TextDirection::of_line(&mut font_system, ""),
            TextDirection::Ltr
        );
    }

    #[test]
    fn a_composition_is_shaped_and_never_written_into_the_document() {
        // A preedit is what the input method is still deciding: it is drawn
        // under the caret and it is not text. Nothing here may reach the
        // document, the undo stack or the dirty flag -- the commit does that,
        // once, when the reader has chosen.
        let mut font_system = crate::fonts::font_system();
        let mut editor = Editor::new(Document::from_text("x\n"));
        let mut view = view(&mut editor, 800.0, 420.0);
        view.set_composition(&mut font_system, Some("にほん"));
        assert_eq!(view.composition(), Some("にほん"));
        assert_eq!(editor.doc.text(), "x\n", "the preedit reached the document");
        assert!(!editor.doc.is_dirty(), "the preedit marked it dirty");
        // An empty preedit is the platform clearing its composition, and is
        // spelled `None` rather than as an empty string.
        view.set_composition(&mut font_system, Some(""));
        assert_eq!(view.composition(), None);
    }

    #[test]
    fn the_composition_grows_away_from_the_caret() {
        // The overlay starts where the caret is and takes the shaped width of
        // what was typed -- pinyin and mozc both draw a syllable wider than a
        // cell. In a mirrored document it grows leftwards, which is the
        // direction the committed text will take.
        let mut font_system = crate::fonts::font_system();
        let mut editor = Editor::new(Document::from_text("x\n"));
        let mut view = view(&mut editor, 800.0, 420.0);
        assert_eq!(view.composition_area((100.0, 40.0)), None, "an empty overlay was drawn");
        view.set_composition(&mut font_system, Some("日"));
        let area = view.composition_area((100.0, 40.0)).expect("no overlay");
        assert_eq!(area.0, 100.0, "a left-to-right overlay did not start at the caret");
        assert!(area.2 > 0.0, "the overlay has no width");
        assert_eq!(area.3, view.line_height());
        view.set_direction(TextDirection::Rtl);
        let area = view.composition_area((100.0, 40.0)).expect("no overlay");
        let right = area.0 + area.2;
        assert!((right - 100.0).abs() < 0.5, "a mirrored overlay did not end at the caret");
    }

    /// A palette whose table for Rust gives `slot` the `fontStyle` bits `code`.
    fn palette_with(slot: Style, code: u8) -> Palette {
        let mut set = nn_core::stylers::Stylers::new("stylers");
        let mut table = nn_core::stylers::LangStyles::new("rust", "Rust");
        table.set(
            slot,
            Some(nn_core::stylers::Category::default().with_font_style(code)),
        );
        set.tables.push(table);
        Palette::styled(Theme::default(), &set, "Rust")
    }

    #[test]
    fn a_bold_and_italic_style_reaches_the_shaper() {
        // The two attributes a shaper can be asked for are asked of the family
        // the document already uses, so an italic keyword is the italic member of
        // the same face rather than another font.
        let palette = palette_with(style::KEYWORD, 3);
        let runs = vec![(0, style::KEYWORD), (3, style::DEFAULT)];
        let cut = spans(
            "fn main",
            &runs,
            &palette,
            Family::Monospace,
            false,
            Metrics::new(15.0, 20.0),
        );
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[0].0, "fn ");
        assert_eq!(cut[0].1.weight, Weight::BOLD);
        assert_eq!(cut[0].1.style, Face::Italic);
        // And the run the table does not name is written plainly.
        assert_eq!(cut[1].0, "main");
        assert_eq!(cut[1].1.weight, Weight::NORMAL);
        assert_eq!(cut[1].1.style, Face::Normal);
    }

    /// A palette whose table for Rust draws `slot` in `family`, resolved against
    /// the fonts this machine has.
    fn palette_in(slot: Style, family: &str) -> Palette {
        let mut set = nn_core::stylers::Stylers::new("stylers");
        let mut table = nn_core::stylers::LangStyles::new("rust", "Rust");
        table.set(
            slot,
            Some(nn_core::stylers::Category::default().with_family(Some(family))),
        );
        set.tables.push(table);
        Palette::styled(Theme::default(), &set, "Rust").with_faces(&crate::fonts::font_system())
    }

    #[test]
    fn the_direction_probe_reads_the_head_of_a_very_long_line() {
        // One-line files are where this used to cost: the probe was handed the
        // whole line, so a 20 MB single-line file shaped 20 M characters to
        // learn one `bool` -- 4 GB of transient allocation before the first
        // frame. The answer only depends on the head, and it still does for a
        // line whose head is Hebrew.
        let mut font_system = crate::fonts::font_system();
        let latin = format!("fn main() {{ {} }}", "x".repeat(2 * 1024 * 1024));
        assert_eq!(
            TextDirection::of_line(&mut font_system, &latin),
            TextDirection::Ltr
        );
        let hebrew = format!("שלום {}", "x".repeat(2 * 1024 * 1024));
        assert_eq!(
            TextDirection::of_line(&mut font_system, &hebrew),
            TextDirection::Rtl,
            "a right-to-left head is still right to left"
        );
        // And a line with no strong character in its head is the algorithm's
        // own default, which is what the cap has to preserve.
        let digits = "1 2 3 ".repeat(1000);
        assert_eq!(
            TextDirection::of_line(&mut font_system, &digits),
            TextDirection::Ltr
        );
    }

    #[test]
    fn a_family_of_a_category_reaches_the_attrs_of_its_run() {
        // The family half of a category's face is free: the shaper takes one per
        // run, so the keyword is drawn in the face the table names and the rest of
        // the line in the document's own.
        let palette = palette_in(style::KEYWORD, "Neko Hangul");
        let runs = vec![(0, style::KEYWORD), (3, style::DEFAULT)];
        let cut = spans(
            "fn main",
            &runs,
            &palette,
            Family::Monospace,
            false,
            Metrics::new(15.0, 20.0),
        );
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[0].1.family, Family::Name("Neko Hangul"));
        assert_eq!(cut[1].1.family, Family::Monospace);
    }

    /// A palette whose table for Rust draws `slot` at `points`.
    fn palette_sized(slot: Style, points: f32) -> Palette {
        let mut set = nn_core::stylers::Stylers::new("stylers");
        let mut table = nn_core::stylers::LangStyles::new("rust", "Rust");
        table.set(
            slot,
            Some(nn_core::stylers::Category::default().with_size(Some(points))),
        );
        set.tables.push(table);
        Palette::styled(Theme::default(), &set, "Rust")
    }

    /// The size a category asks for reaches its run, is clamped to the document's,
    /// and leaves the row's line height alone.
    ///
    /// One `Buffer` carries one set of metrics and the shaper takes one size per
    /// run (`Attrs::metrics`), which is what makes this a run's business rather
    /// than a second buffer's: the smaller run is shaped at its own size on the
    /// row's line height, so the row it is in is as tall as it always was. A size
    /// past the document's own is clamped, because the row height, the scroll
    /// positions and the caret's y are all arithmetic on one number.
    #[test]
    fn a_category_size_reaches_its_run_and_is_clamped_to_the_document_s() {
        let metrics = Metrics::new(15.0, 20.0);
        // Six points is eight pixels: smaller than the document's fifteen.
        let small = palette_sized(style::COMMENT, 6.0);
        let cut = spans("# x", &[(0, style::COMMENT)], &small, Family::Monospace, false, metrics);
        assert_eq!(
            cut[0].1.metrics_opt.map(Metrics::from),
            Some(Metrics::new(8.0, 20.0)),
            "the smaller run keeps the row's line height"
        );
        // Thirty points is forty: the row is twenty pixels tall, so it is drawn at
        // the document's size instead and the dialog says which number it honours.
        let large = palette_sized(style::KEYWORD, 30.0);
        let cut = spans("fn", &[(0, style::KEYWORD)], &large, Family::Monospace, false, metrics);
        assert_eq!(cut[0].1.metrics_opt, None, "a larger size is clamped away");
        // A table naming the document's own size is the same picture, so no run is
        // shaped for it: `None` is what keeps a file that names nothing unchanged.
        let same = palette_sized(style::STRING, 11.25);
        let cut = spans("\"s\"", &[(0, style::STRING)], &same, Family::Monospace, false, metrics);
        assert_eq!(cut[0].1.metrics_opt, None);
        // And a slot the table says nothing about carries no size at all.
        let plain = Palette::new(Theme::default());
        let cut = spans("main", &[(0, style::DEFAULT)], &plain, Family::Monospace, false, metrics);
        assert_eq!(cut[0].1.metrics_opt, None);
    }

    #[test]
    fn a_family_nothing_has_draws_the_document_s_own_face() {
        // A file from another machine names a font this one has not got. The run
        // is the document's face rather than a substitution the shaper would
        // pick on its own, which is what the palette resolves the name away.
        let palette = palette_in(style::COMMENT, "Some Face Nobody Has");
        let runs = vec![(0, style::COMMENT)];
        let cut = spans(
            "# x",
            &runs,
            &palette,
            Family::Monospace,
            false,
            Metrics::new(15.0, 20.0),
        );
        assert_eq!(cut[0].1.family, Family::Monospace);
    }

    #[test]
    fn a_plain_palette_asks_the_shaper_for_nothing() {
        let palette = Palette::new(Theme::default());
        let runs = vec![(0, style::KEYWORD)];
        let cut = spans(
            "fn",
            &runs,
            &palette,
            Family::Monospace,
            false,
            Metrics::new(15.0, 20.0),
        );
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0].1.weight, Weight::NORMAL);
        assert_eq!(cut[0].1.style, Face::Normal);
    }

    /// A line with three sizes on it: the caret walks them, the selection spans
    /// them, and the row is as tall as it was.
    ///
    /// This is the contract stage (a) of the fonts plan rests on. The caret is
    /// placed from the shaped run (`CachedLine::boundary`) rather than from a
    /// column count, so a smaller run of glyphs moves it less per column than the
    /// document's own size does; the selection rectangles come from the same
    /// boundaries, so the seam between two sizes has no gap in it; and the row's
    /// height is the document's, because the scroll positions, the minimap and the
    /// gutter are arithmetic on that one number.
    #[test]
    fn a_row_of_three_sizes_places_the_caret_and_the_selection_on_the_glyphs() {
        // Five characters at six points, five at thirty (clamped, so drawn at the
        // document's size), and five more at six.
        let text = "abcdeABCDEfghij\n";
        let mut editor = Editor::new(Document::from_text(text));
        let start = editor.doc.line_range(0).start;
        editor.doc.set_style_range(start..start + 5, style::COMMENT);
        editor.doc.set_style_range(start + 5..start + 10, style::STRING);
        editor.doc.set_style_range(start + 10..start + 15, style::COMMENT);
        let mut view = view(&mut editor, 900.0, 420.0);
        // One table naming both sizes, so the row really has three on it: six
        // points, the document's own (the string's thirty is clamped to it), and
        // six again.
        let mut set = nn_core::stylers::Stylers::new("stylers");
        let mut table = nn_core::stylers::LangStyles::new("python", "Python");
        table.set(
            style::COMMENT,
            Some(nn_core::stylers::Category::default().with_size(Some(6.0))),
        );
        table.set(
            style::STRING,
            Some(nn_core::stylers::Category::default().with_size(Some(30.0))),
        );
        set.tables.push(table);
        view.set_palette(Palette::styled(Theme::default(), &set, "Python"));
        shape_row(&mut view, &mut editor);
        view.sync_rows(&mut editor);

        let line_height = view.line_height();
        // The row is the document's height whatever it holds.
        assert_eq!(line_height, 20.0, "a sized run changed the row's height");

        // The caret's own walk: the small run moves it less per column than the
        // clamped one does, because those glyphs are smaller.
        let x = |editor: &mut Editor, column: usize| {
            editor.set_caret(start + column);
            view.caret_point(editor).0
        };
        let small = (x(&mut editor, 5) - x(&mut editor, 0)) / 5.0;
        let large = (x(&mut editor, 10) - x(&mut editor, 5)) / 5.0;
        assert!(small > 1.0 && large > 1.0, "a pitch of nothing: {small} {large}");
        assert!(
            small < large * 0.8,
            "six points is not narrower than the document's size: {small} vs {large}"
        );
        // And every step is monotone: no column puts the caret left of the one
        // before it, which is what a run shaped at another size could break.
        let mut last = f32::MIN;
        for column in 0..=15 {
            let at = x(&mut editor, column);
            assert!(at >= last - 0.01, "column {column} went backwards");
            last = at;
        }

        // The selection: one rectangle per run, and the runs meet rather than
        // leaving a gap at a change of size.
        let row = view.rows[0];
        let span = |view: &EditorView, from: usize, to: usize| {
            view.row_span(&editor, &row, start + from, start + to)
        };
        let (a0, a1) = span(&view, 0, 5);
        let (b0, b1) = span(&view, 5, 10);
        let (c0, c1) = span(&view, 10, 15);
        assert!((a1 - b0).abs() < 0.5, "the seam between two sizes has a gap");
        assert!((b1 - c0).abs() < 0.5, "the seam between two sizes has a gap");
        assert!(a0 < a1 && b0 < b1 && c0 < c1, "an empty rectangle");
        // The whole selection covers the same pixels as its three parts.
        let (all0, all1) = span(&view, 0, 15);
        assert!((all0 - a0).abs() < 0.5 && (all1 - c1).abs() < 0.5, "the whole is not the sum");
        assert!((all1 - all0 - ((a1 - a0) + (b1 - b0) + (c1 - c0))).abs() < 0.5);
    }

    #[test]
    fn an_underlined_style_draws_one_bar_under_its_run() {
        // glyphon draws glyphs and nothing under them, so the third attribute is
        // a bar: `main` is styled underlined, so one bar sits under its four
        // characters and none anywhere else.
        let mut editor = Editor::new(Document::from_text("fn main() {}\n"));
        let start = editor.doc.line_range(0).start;
        editor.doc.set_style_range(start + 3..start + 7, style::KEYWORD);
        let mut view = view(&mut editor, 800.0, 420.0);
        view.set_palette(palette_with(style::KEYWORD, 4));
        shape_row(&mut view, &mut editor);
        view.sync_rows(&mut editor);

        let bars = view.underline_rects(&editor);
        assert_eq!(bars.len(), 1, "the underlined run was not drawn once");
        let (x, y, width, height, slot) = bars[0];
        assert_eq!(slot, style::KEYWORD);
        assert!(height >= 1.0, "a bar thinner than a pixel is not drawn");
        // From the glyph boundary of the run's first character to the one past
        // its last, which is where the caret is drawn at those two offsets.
        editor.set_caret(start + 3);
        let from = view.caret_point(&mut editor).0;
        editor.set_caret(start + 7);
        let to = view.caret_point(&mut editor).0;
        assert!((x - from).abs() < 0.5, "{x} is not {from}");
        assert!((width - (to - from)).abs() < 0.5, "{width} is not {}", to - from);
        // Under the glyphs, inside the row's own height.
        let top = view.y(editor.viewport.line_y(0));
        assert!(y > top && y + height <= top + view.line_height() + 0.5);
    }

    #[test]
    fn a_run_with_no_underline_draws_no_bar() {
        // The same document and a table that asks for bold instead: one bar
        // fewer, which is what keeps a fresh install's picture unchanged.
        let mut editor = Editor::new(Document::from_text("fn main() {}\n"));
        let start = editor.doc.line_range(0).start;
        editor.doc.set_style_range(start + 3..start + 7, style::KEYWORD);
        let mut view = view(&mut editor, 800.0, 420.0);
        view.set_palette(palette_with(style::KEYWORD, 1));
        shape_row(&mut view, &mut editor);
        view.sync_rows(&mut editor);
        assert!(view.underline_rects(&editor).is_empty());
    }

    #[test]
    fn an_underline_on_a_later_line_is_drawn_under_that_line() {
        // The cached span counts from the line's first character and the row is
        // measured from the document's, so a line that is not the first one is
        // where the two are told apart: the bar sits under this line's glyphs,
        // not under the same columns of the first line.
        let mut editor = Editor::new(Document::from_text("// head\nfn main() {}\n"));
        let start = editor.doc.line_range(1).start;
        editor.doc.set_style_range(start + 3..start + 7, style::KEYWORD);
        let mut view = view(&mut editor, 800.0, 420.0);
        view.set_palette(palette_with(style::KEYWORD, 4));
        shape_segment_on(&mut view, &mut editor, 1, 0);
        view.sync_rows(&mut editor);

        let bars = view.underline_rects(&editor);
        assert_eq!(bars.len(), 1, "the underlined run on the second line was not drawn once");
        let (x, _, width, _, slot) = bars[0];
        assert_eq!(slot, style::KEYWORD);
        editor.set_caret(start + 3);
        let from = view.caret_point(&mut editor).0;
        editor.set_caret(start + 7);
        let to = view.caret_point(&mut editor).0;
        assert!((x - from).abs() < 0.5, "{x} is not {from}");
        assert!((width - (to - from)).abs() < 0.5, "{width} is not {}", to - from);
    }

    #[test]
    fn a_wrapped_underline_is_drawn_for_the_part_on_screen() {
        // A run that a wrapped row cuts in two is drawn twice, once per row, and
        // each bar stops where its row does rather than running past the pane.
        let long = format!("{}x\n", "y".repeat(200));
        let mut editor = Editor::new(Document::from_text(&long));
        editor.doc.set_wrap_choice(Some(true));
        let mut view = view(&mut editor, 200.0, 420.0);
        view.set_palette(palette_with(style::KEYWORD, 4));
        view.sync_wrap(&mut editor);
        let start = editor.doc.line_range(0).start;
        editor.doc.set_style_range(start..start + 201, style::KEYWORD);
        view.sync_rows(&mut editor);
        for segment in 0..2u16 {
            shape_segment(&mut view, &mut editor, segment);
        }
        let bars = view.underline_rects(&editor);
        assert!(bars.len() >= 2, "the cut run was drawn once: {bars:?}");
        for (x, _, width, _, _) in &bars {
            assert!(*x >= view.text_left() - 0.5, "a bar started left of the text");
            assert!(
                x + width <= view.text_right() + 0.5,
                "a bar ran past the text's right edge"
            );
        }
    }
}

