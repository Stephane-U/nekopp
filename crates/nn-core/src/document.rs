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

//! The document model.
//!
//! A `Document` is a `ropey::Rope` plus the arrays Scintilla keeps alongside its
//! text: a style byte per character, and a fold level and marker mask per line.
//!
//! Styles are per character because that is what syntax highlighting needs — a
//! line is not one colour, it is a run of them. Fold levels and markers are per
//! line because folding and bookmarks are line-granular.
//!
//! Text is stored with `\n` terminators only. The document remembers the
//! line-ending mode it was loaded with and restores it on save.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ropey::{Rope, RopeBuilder};
use unicode_linebreak::linebreaks;

use crate::column::Column;
use crate::encoding::Encoding;
use crate::styles::StyleIndex;
use crate::eol::EolMode;
use crate::word::WordChars;

/// Lexer style index for a character. `0` is "no styling applied yet".
pub type Style = u8;

/// Fold level for a line, using Scintilla's bit layout.
pub type FoldLevel = u16;

/// Marker bitmask for a line.
pub type Marker = u32;

/// The size, in characters, above which a document opens in large-file mode.
///
/// Sixteen million characters is roughly a 16 MB text file. Above it the editor
/// stops doing the two things that scale with the whole document — syntax
/// highlighting and fold computation — because both are O(file) and both are
/// invisible on a file you are scrolling through rather than reading.
pub const LARGE_FILE_CHARS: usize = 16 * 1024 * 1024;

/// What to do about a file that changed on disk.
///
/// The policy lives here rather than in the event loop so it can be tested: the
/// one thing this editor must never do is throw away an unsaved edit because
/// another program wrote the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskChange {
    /// Nothing changed, or there is no file to watch.
    None,
    /// The buffer is clean, so the new text can be adopted.
    Reload,
    /// The buffer has unsaved edits. Flag it and leave the text alone.
    Conflict,
}

/// What a file looked like when it was last read or written.
///
/// Modification time plus length, because a file can be rewritten twice within
/// the same second on a filesystem with one-second timestamps, and the length is
/// the cheap half of the check that catches the second write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    /// The file's modification time, when the platform reports one.
    pub modified: Option<std::time::SystemTime>,
    /// The file's length in bytes.
    pub len: u64,
}

impl FileStamp {
    /// Reads the stamp of `path`, or `None` when it cannot be stat'd.
    ///
    /// A file that has been deleted reads as `None`, which compares unequal to
    /// any recorded stamp — so a deletion is noticed the same way a write is.
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: meta.modified().ok(),
            len: meta.len(),
        })
    }
}

/// Sentinel in `row_of` for a line hidden inside a collapsed block.
const HIDDEN: usize = usize::MAX;

/// Style index meaning "unstyled".
pub const STYLE_DEFAULT: Style = 0;

/// The styles of a line nobody has coloured, for a reader that wants a slice.
///
/// A line with no styles of its own answers from this window rather than from a
/// buffer of its own: long enough that a reader asking for a column inside it
/// gets [`STYLE_DEFAULT`] and `.last()` still answers with a style, short
/// enough to cost nothing. A column past the window answers `None` from `get`,
/// which is the default every reader already falls back to.
///
/// The window is one byte longer than the longest line the lexer colours, so a
/// line it would colour answers its whole length and a longer one answers the
/// window and the reader's own fallback for the rest.
const PLAIN_STYLES: &[Style] = &[STYLE_DEFAULT; crate::highlighter::MAX_LINE_CHARS + 1];

/// Scintilla's `SC_FOLDLEVELBASE`: the level of an unfolded top-level line.
pub const FOLD_LEVEL_BASE: FoldLevel = 0x400;
/// Scintilla's `SC_FOLDLEVELWHITEFLAG`: the line is blank.
pub const FOLD_LEVEL_WHITEFLAG: FoldLevel = 0x1000;
/// Scintilla's `SC_FOLDLEVELHEADERFLAG`: the line starts a foldable block.
pub const FOLD_LEVEL_HEADERFLAG: FoldLevel = 0x2000;
/// Mask covering the fold depth bits.
pub const FOLD_LEVEL_NUMBERMASK: FoldLevel = 0x0FFF;

/// Marker bit for a bookmark.
pub const BOOKMARK: Marker = 1 << 0;

/// The fold depth encoded in `level`, with the flag bits removed.
pub const fn fold_number(level: FoldLevel) -> FoldLevel {
    level & FOLD_LEVEL_NUMBERMASK
}

/// Whether `level` marks the start of a foldable block.
pub const fn is_fold_header(level: FoldLevel) -> bool {
    level & FOLD_LEVEL_HEADERFLAG != 0
}

/// Whether `level` marks a blank line.
pub const fn is_fold_white(level: FoldLevel) -> bool {
    level & FOLD_LEVEL_WHITEFLAG != 0
}

/// A hasher for line indices.
///
/// The keys of the wrap cache are line numbers walked in order, and SipHash
/// spends more time mixing one than the lookup costs: a wrapped 100 MB file
/// re-loads a third of a million of them per keystroke. One multiply is enough
/// for keys that differ in their low bits and are never attacker-chosen.
#[derive(Default)]
struct LineHasher(u64);

impl std::hash::Hasher for LineHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn write_usize(&mut self, value: usize) {
        self.0 = (value as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// Writes a rope with `eol` terminators, a chunk at a time.
///
/// A rope chunk is small, and a syscall per chunk turned a 200 MB snapshot into
/// 850 ms of writes against 140 ms for the same bytes in one call. One buffered
/// writer puts the bytes back in megabytes.
fn write_rope(rope: &Rope, eol: EolMode, out: &mut impl std::io::Write) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::BufWriter::with_capacity(1024 * 1024, out);
    stream_with_eol(rope, eol, |text| out.write_all(text.as_bytes()))?;
    out.flush()
}

/// Hands `write` the document's text with `eol` terminators, a piece at a time.
///
/// The pieces are slices of the rope's own chunks around the terminators, so the
/// only characters rewritten are the ones that change: a hundred megabyte file
/// with CRLF endings used to be walked one character at a time -- 290 ms of the
/// save -- to replace a byte that `memchr` finds.
fn stream_with_eol(
    rope: &Rope,
    eol: EolMode,
    mut write: impl FnMut(&str) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if eol == EolMode::Lf {
        for chunk in rope.chunks() {
            write(chunk)?;
        }
        return Ok(());
    }
    let terminator = eol.as_str();
    for chunk in rope.chunks() {
        let bytes = chunk.as_bytes();
        let mut last = 0;
        while let Some(offset) = memchr::memchr(b'\n', &bytes[last..]) {
            let at = last + offset;
            if at > last {
                write(&chunk[last..at])?;
            }
            write(terminator)?;
            last = at + 1;
        }
        if last < chunk.len() {
            write(&chunk[last..])?;
        }
    }
    Ok(())
}

/// A document's text as it stood, for a writer on another thread.
///
/// The rope shares its chunks with the document, so this is a refcount rather
/// than a copy, and it is `Send`: what a snapshot writer needs is the bytes,
/// not the buffer they came from.
#[derive(Clone)]
pub struct TextSnapshot {
    rope: Rope,
    eol: EolMode,
}

impl TextSnapshot {
    /// Says which line endings to write, LF unless the caller says otherwise.
    pub fn with_eol(mut self, eol: EolMode) -> Self {
        self.eol = eol;
        self
    }

    /// The text, written out.
    pub fn write_to(&self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        write_rope(&self.rope, self.eol, out)
    }

    /// The text as one string, for a caller that wants it in memory.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }
}

/// What an edit must not lose: the styles either side of it.
///
/// Built by [`Document::take_styles`] before the text moves and put back by
/// [`Document::graft_styles`] after, because the lines in between are replaced
/// text and the two ends are not.
struct CarriedStyles {
    /// The line the edit starts on, in the document as it was.
    start_line: usize,
    /// How far into that line the edit starts.
    start_col: usize,
    /// The styled lines the edit covered, in order, `None` where the line has
    /// no styles of its own to carry.
    old: Vec<Option<Arc<[Style]>>>,
    /// How many of the last old line's styles are the tail the edit keeps.
    tail_len: usize,
}

/// An open text buffer.
#[derive(Debug, Clone)]
pub struct Document {
    rope: Rope,
    /// Every character's style, one boxed line at a time.
    ///
    /// One `Vec<Style>` for the whole document made every edit move every byte
    /// after it, and an edit is the one thing an editor does most: a keystroke
    /// at the top of a 200 MB file memmoved 200 MB, measured at 19.6 ms, and the
    /// same keystroke at the end of the file was 22 us. A line's styles live
    /// with its line, so a keystroke rewrites one line (a byte or two of copy)
    /// and only an edit that adds or removes a *line* moves this index -- the
    /// same trade the per-line arrays beside it already make.
    ///
    /// `styles.len()` is the line count and `styles[line].len()` is that line's
    /// length without its terminator, both kept by [`Document::graft_styles`]
    /// and the arrays it is built beside.
    ///
    /// A line is `None` while nothing has coloured it, which is not a missing
    /// line: it is a line that is [`STYLE_DEFAULT`] from one end to the other,
    /// and [`Document::line_styles`] answers for it from [`PLAIN_STYLES`]. Every
    /// line of a document nobody has coloured is in that state, so a 200 MB file
    /// opens with one slot per line rather than a byte per character -- it used
    /// to open with 200 MB of `STYLE_DEFAULT`, one allocation per line, to say
    /// nothing at all.
    ///
    /// The index itself is born with the first style anything writes, so a
    /// document nobody has coloured -- every file past the large-file gate, and
    /// every file before the frame that shows it -- keeps no index at all rather
    /// than a slot a line saying `None`. At 6.8 million lines a slot is 16 bytes
    /// and the slots are 109 MB; the twin pane shares the index an `Arc` at a
    /// time, so the allocation is one per document, not one per view.
    ///
    /// And it holds runs of lines rather than a slot a line: a page coloured out
    /// of a 200 MB file is 578 KB of slots, not 109 MB with the rest saying
    /// `None`. [`StyleIndex`] is where that lives.
    styles: Option<Arc<StyleIndex>>,
    fold_levels: Column<FoldLevel>,
    markers: Column<Marker>,
    lex_states: Column<u8>,
    /// Per line: the brace depth at the start of the line, so the folder can
    /// resume from an edit instead of from the top of the file.
    fold_depths: Column<u16>,
    /// Per line: is the block that starts here collapsed?
    folded: Column<bool>,
    /// How many lines of `folded` are true.
    ///
    /// The row table is only needed when something is collapsed or wrapping is
    /// on, and the question used to be answered by scanning every line's flag on
    /// every rebuild -- 150 us of a 300 us keystroke on a 100 MB file. A count
    /// answers it in one comparison; the bulk operations recount, and an edit
    /// adjusts it by the one line it carried.
    collapsed: usize,
    /// Runs the user hid with Hide Lines, as `(first, last)` line pairs, sorted
    /// and never overlapping. Not a fold: nothing has to be foldable for a run
    /// to hide, which is the whole difference between this and `folded`.
    hidden: Vec<(usize, usize)>,
    /// Row (visible line) to `(document line, character offset, wrapped
    /// segment)`. Rebuilt lazily after a fold change, an edit, or a change of
    /// wrap width, and empty when there is nothing to say: with no wrapping and
    /// no collapsed block, row `n` is line `n`, and the vectors here would only
    /// spell that out.
    ///
    /// The offset is where the segment starts within its line, and it is what a
    /// drawer draws from and what a caret's row is found by. It rides in the
    /// tuple's padding -- `(usize, u32, u16)` is sixteen bytes, the same as
    /// `(usize, u16)` -- so storing the breaks costs nothing over dividing each
    /// line into equal pieces, which is what this used to do and what cut words
    /// in half.
    rows: Vec<(usize, u32, u16)>,
    /// Document line to its first row, or `HIDDEN` when the line is inside a
    /// collapsed block. Empty means every line is on its own row.
    row_of: Vec<usize>,
    /// Per line: how many rows it occupies once wrapped. Empty means one.
    row_count: Vec<u16>,
    /// The row starts of the long lines, kept from the last rebuild.
    ///
    /// A rebuild walks every line whether or not the edit touched it -- that
    /// walk is cheap -- but the Unicode line-breaking pass over every line past
    /// the width is not: on a 20 MB file of paragraphs it was 564 ms per
    /// keystroke, and every one of those breaks was recomputed for a line the
    /// keystroke had not moved. Only lines past the width have an entry, so the
    /// common file pays nothing for this being here.
    ///
    /// The length is stored beside the breaks because a line that grew past the
    /// width is the one case a rebuild cannot tell from the outside; the lines
    /// an edit replaced are dropped by index in `splice_lines`.
    wrap_cache: std::collections::HashMap<
        usize,
        (u32, Box<[u32]>),
        std::hash::BuildHasherDefault<LineHasher>,
    >,
    /// Per line: its length in characters, excluding the terminator. Kept here
    /// because wrapping needs every line's length and reaching into the rope for
    /// each one is a tree descent.
    line_lens: Column<u32>,
    /// A number per line that moves when that line's text or styling does.
    ///
    /// For a cache that keeps a picture of the line rather than the line: a
    /// thumbnail's bands are redrawn when the line under them is a different
    /// line, and a line number and a length cannot tell a rewrite from a line
    /// that was always that long. Four bytes a line buys the answer.
    ink: Column<u32>,
    /// Columns to wrap at, or 0 for no wrapping.
    ///
    /// The width is the pane's to decide -- it is how many columns the pane has
    /// -- while [`Document::wrap`] is the reader's, so the two are separate
    /// fields: a document that has chosen not to wrap is one whose width is
    /// still there when the choice comes back.
    wrap_cols: usize,
    /// Whether this document wraps, or `None` when it has never chosen.
    ///
    /// Per document rather than per program, which is what makes a wrapped
    /// prose tab and an unwrapped code tab sit in one window. `None` means
    /// "whatever the settings say", which is what a new tab and a session line
    /// written before the choice existed both are.
    wrap: Option<bool>,
    rows_dirty: bool,
    /// The lines the last edit touched, in the coordinates of the text it left.
    ///
    /// `None` means the whole map may have moved -- a fold opened or closed, a
    /// run hidden or shown, a document replaced. A text edit knows which lines
    /// it was in, and with no fold collapsed and nothing hidden a line's rows
    /// depend on that line alone, so the map can be rebuilt for those lines and
    /// the rows after them shifted. The rebuild used to walk every line of the
    /// file at every keystroke: 3.5 ms on a 20 MB file of prose, and typable at
    /// no larger size.
    dirty_lines: Option<(usize, usize)>,
    /// The buffer the rows of the dirty lines are built in.
    ///
    /// A field rather than a local for the reason `rows` is: a keystroke that
    /// rebuilds one line must not allocate, and the capacity outlives the call.
    rows_scratch: Vec<(usize, u32, u16)>,
    eol: EolMode,
    encoding: Encoding,
    path: Option<PathBuf>,
    /// The file's state when it was last read or written, so a change made by
    /// another program can be told apart from our own save.
    stamp: Option<FileStamp>,
    /// Set when the file changed underneath a buffer with unsaved edits. The
    /// buffer is deliberately not reloaded: the user's work wins until they say
    /// otherwise.
    disk_conflict: bool,
    dirty: bool,
    /// When set, the three editing entry points below refuse to change anything.
    /// Loading and reloading go through `set_text`, which is deliberately not
    /// guarded: a read-only buffer still has to be able to come from disk.
    read_only: bool,
    revision: u64,
    /// A process-unique id, so a cache keyed on `(id, revision)` cannot confuse
    /// two documents that happen to be at the same revision.
    ///
    /// The revision alone was not enough: two files loaded from disk are both
    /// at revision 0, so a view that cached shaped lines by revision showed the
    /// previous tab's text after a switch. The id is what makes the pair
    /// unique; the revision is what makes it change on an edit.
    id: u64,
}

/// The next document id.
///
/// Relaxed ordering is enough: the counter only has to hand out distinct
/// numbers, and nothing is published through it.
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

/// The character length of every line of `rope`, terminators excluded.
///
/// One walk over the rope's chunks rather than one descend per line. A line's
/// length is asked for on every frame that draws it, so the answer is kept in a
/// column; filling that column meant asking the rope for a line once per line,
/// and each of those descents costs more than reading the characters it lands
/// on. On a 200 MB file of 6.8 million lines the descents were 2.7 seconds of a
/// 2.7 second open -- the file itself was read in a third of a second.
///
/// The chunks are the text already in order, so one pass over them splits out
/// every line with a scan for the newline. What that pass cannot answer, it
/// declines: a `\r`, a `\u{85}`, a `\u{2028}` is a line break to the rope, and
/// a document carrying one is handed to the walk over the lines
/// ([`line_lengths_by_line`]), which asks the rope and so cannot disagree with
/// it. The count is checked as well, so a text the fast path split differently
/// from the rope is never the answer.
fn line_lengths(rope: &Rope) -> Vec<u32> {
    // One line and nothing else -- a minified bundle, a JSON dump: there is no
    // terminator to exclude and no walk to make, because a document with a
    // break in it has more than one line.
    if rope.len_lines() == 1 {
        return vec![rope.len_chars() as u32];
    }
    match line_lengths_by_chunks(rope) {
        Some(lens) if lens.len() == rope.len_lines() => lens,
        _ => line_lengths_by_line(rope),
    }
}

/// The walk over the rope's chunks, or `None` when the text has a break in it
/// that is not a newline.
///
/// A chunk boundary does not have to fall on a line boundary, and the running
/// length is what carries a line across one: a chunk that starts with the tail
/// of a line adds to the length the chunk before it began.
fn line_lengths_by_chunks(rope: &Rope) -> Option<Vec<u32>> {
    let mut lens: Vec<u32> = Vec::with_capacity(rope.len_lines());
    let mut current: u32 = 0;
    for chunk in rope.chunks() {
        // What this pass cannot answer it declines, and it declines a whole
        // chunk rather than a line: a `\r` anywhere in one is a break to the
        // rope whether or not it ends a line, and the three exotic breaks are
        // all multi-byte, so an ASCII chunk cannot hold one. What is left below
        // is a text whose breaks are newlines.
        if chunk.contains('\r')
            || (!chunk.is_ascii() && chunk.contains(['\u{85}', '\u{2028}', '\u{2029}']))
        {
            return None;
        }
        let bytes = chunk.as_bytes();
        let mut start = 0usize;
        for nl in memchr::memchr_iter(b'\n', bytes) {
            let piece = &chunk[start..nl];
            current += match piece.is_ascii() {
                true => piece.len() as u32,
                false => piece.chars().count() as u32,
            };
            lens.push(current);
            current = 0;
            start = nl + 1;
        }
        let piece = &chunk[start..];
        current += match piece.is_ascii() {
            true => piece.len() as u32,
            false => piece.chars().count() as u32,
        };
    }
    // The line the text ends in, and the empty one after a trailing newline:
    // the count `Rope::len_lines` gives, which is what every reader of this
    // column indexes by.
    lens.push(current);
    Some(lens)
}

/// The same lengths, one descend into the rope per line.
///
/// The slow way, and the one the rope cannot disagree with: it is what a text
/// with a break that is not a newline falls back to.
fn line_lengths_by_line(rope: &Rope) -> Vec<u32> {
    (0..rope.len_lines())
        .map(|line| {
            // Materialised rather than borrowed: a line that spans two chunks
            // has no `&str` in the rope, and reading it through the raw slice
            // measured the terminators as characters -- a 970-character line
            // followed by a CRLF came out 972 long whenever the CRLF landed on a
            // chunk boundary.
            let text = rope.line(line).to_string();
            text.trim_end_matches(['\n', '\r']).chars().count() as u32
        })
        .collect()
}

impl Document {
    /// An empty document: one line, no content.
    pub fn new() -> Self {
        Self::from_text("")
    }

    /// Builds a document from text that is already `\n`-terminated.
    pub fn from_text(text: &str) -> Self {
        Self::from_rope(Rope::from_str(text), Encoding::Utf8, EolMode::Lf)
    }

    /// The one constructor: every field the text decides, from a rope.
    fn from_rope(rope: Rope, encoding: Encoding, eol: EolMode) -> Self {
        let lines = rope.len_lines();
        let line_lens = line_lengths(&rope);
        Self {
            rope,
            styles: None,
            ink: Column::with_capacity(lines, 0),
            fold_levels: Column::with_capacity(lines, FOLD_LEVEL_BASE),
            markers: Column::with_capacity(lines, 0),
            lex_states: Column::with_capacity(lines, 0),
            fold_depths: Column::with_capacity(lines, 0),
            folded: Column::with_capacity(lines, false),
            collapsed: 0,
            hidden: Vec::new(),
            rows: Vec::new(),
            row_of: Vec::new(),
            row_count: Vec::new(),
            wrap_cache: std::collections::HashMap::default(),
            line_lens: Column::from_vec(line_lens),
            wrap_cols: 0,
            wrap: None,
            rows_dirty: false,
            dirty_lines: None,
            rows_scratch: Vec::new(),
            eol,
            encoding,
            path: None,
            stamp: None,
            disk_conflict: false,
            dirty: false,
            read_only: false,
            revision: 0,
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// Builds a document from raw file bytes, detecting encoding and line endings.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self::from_bytes_with(bytes, None)
    }

    /// Builds a document from raw bytes with `hint` standing in for the guess.
    ///
    /// The hint is the language's own default encoding -- see
    /// [`Encoding::detect_with`] -- and it is what a page of a file too big to
    /// read whole has to carry, because its bytes are not the whole file's and
    /// a first page can look like UTF-8 when the rest does not.
    pub fn from_bytes_with(bytes: &[u8], hint: Option<Encoding>) -> Self {
        let encoding = Encoding::detect_with(bytes, hint);
        let decoded = encoding.decode(bytes);
        let (text, eol) = EolMode::normalise(&decoded);
        Self::from_rope(Rope::from_str(&text), encoding, eol)
    }

    /// Reads a file from disk.
    pub fn from_file(path: impl AsRef<Path>) -> std::io::Result<Self> {
        Self::from_file_tracked(path, None)
    }

    /// Reads a file from disk, saying how much of it has arrived as it does.
    ///
    /// Streamed through one buffer rather than read whole and copied three
    /// times: `stream` builds the rope straight from the file, and only a file
    /// that is not UTF-8 -- a UTF-16 one, a code page, or something that is not
    /// text at all -- falls back to reading it into memory, because telling
    /// those apart needs the bytes. See `Document::from_bytes`.
    ///
    /// `read` is advanced once per buffer along both paths. A caller showing a
    /// page of a file that is still coming in has a progress line to draw, and
    /// a counter that only moves when the read is over draws a line that says
    /// nothing about how much longer it will be.
    pub fn from_file_tracked(
        path: impl AsRef<Path>,
        read: Option<&AtomicU64>,
    ) -> std::io::Result<Self> {
        let path = path.as_ref();
        // What the kind of file says about its bytes, asked before they are
        // read: a `.nfo` is CP437 and the reader would otherwise call its frame
        // Windows-1252 punctuation.
        let hint = crate::lang::encoding_for_path(path);
        let (rope, encoding, eol) = match stream(path, read) {
            Ok(streamed) => streamed,
            Err(_) => {
                let bytes = read_whole(path, read)?;
                let encoding = Encoding::detect_with(&bytes, hint);
                let decoded = encoding.decode(&bytes);
                let (text, eol) = EolMode::normalise(&decoded);
                (Rope::from_str(&text), encoding, eol)
            }
        };
        let mut doc = Self::from_rope(rope, encoding, eol);
        doc.path = Some(path.to_path_buf());
        doc.stamp = FileStamp::of(path);
        Ok(doc)
    }

    /// Reads a file, or makes the blank page for a path that does not exist yet.
    ///
    /// `npp notes.txt` in a directory where `notes.txt` is not there opens an
    /// empty buffer called `notes.txt`, and the first save creates the file.
    /// Every editor does this; the alternative -- a status message and no tab --
    /// turns a name the user has not used yet into a dead end.
    ///
    /// Only absence counts. A path that exists and cannot be read -- a
    /// directory, a file with no permission -- is still an error: replacing it
    /// with an empty buffer would offer to overwrite something the user never
    /// got to see.
    pub fn open(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let path = path.as_ref();
        match Self::from_file(path) {
            Ok(doc) => Ok(doc),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut doc = Self::new();
                doc.path = Some(path.to_path_buf());
                // The stamp of a file that is not there is `None`, and so is the
                // stamp of a buffer that has never been written. The two agree,
                // which is what stops the change monitor from reporting the file
                // as deleted on the frame the tab appears, and what stops the
                // buffer from carrying a dirty mark the user did not make.
                doc.stamp = FileStamp::of(path);
                Ok(doc)
            }
            Err(err) => Err(err),
        }
    }

    /// Writes the document back to its path.
    pub fn save(&mut self) -> std::io::Result<()> {
        let path = self.path.clone().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "document has no path")
        })?;
        self.save_as(path)
    }

    /// Writes the document to `path` and adopts it as the document's path.
    pub fn save_as(&mut self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let path = path.as_ref();
        // One rename, not a truncate and a stream of bytes: a crash mid-save used
        // to leave the file short with the tab claiming it was clean, and the
        // buffer was then the only copy. See `paths::write_atomic` for the three
        // cases that still write in place. The bytes go to the file as they are
        // read: a save used to build the whole text and then a second copy of it
        // in the target encoding, which on a 200 MB buffer was 650 MB of peak
        // memory and 779 ms for one save.
        match self.encoding {
            Encoding::Utf8 | Encoding::Utf8Bom => {
                crate::paths::write_atomic_with(path, |file| {
                    use std::io::Write;
                    let mut out = std::io::BufWriter::with_capacity(256 * 1024, file);
                    out.write_all(self.encoding.bom())?;
                    stream_with_eol(&self.rope, self.eol, |text| out.write_all(text.as_bytes()))?;
                    out.flush()
                })?;
            }
            // The other sets transcode, and their reverse tables are built once
            // per call: they keep the whole-text path, which is what a file that
            // needs transcoding has always paid.
            _ => {
                let text = self.text_with_eol(self.eol);
                crate::paths::write_atomic(path, &self.encoding.encode(&text))?;
            }
        }
        self.path = Some(path.to_path_buf());
        self.stamp = FileStamp::of(path);
        self.disk_conflict = false;
        self.dirty = false;
        Ok(())
    }

    /// Clears the dirty flag when the text already matches the file on disk.
    ///
    /// Returns whether it cleared. The comparison is against a fresh read of the
    /// file rather than against a remembered copy, so the flag can only be
    /// cleared when the claim is true: a buffer whose text differs from disk
    /// stays dirty and keeps its marker.
    ///
    /// This exists for the snapshot restore. A buffer is snapshotted *because*
    /// it was dirty, but by the time it is restored its text can be identical to
    /// the file -- the user undid the edit, or saved it from another program.
    /// Restoring it as dirty would put a permanent unsaved marker on a file with
    /// nothing unsaved, and would keep the buffer in the snapshot for every
    /// session after, so the "unsaved work" would never go away.
    ///
    /// The stamp is refreshed along with the flag, because a document that
    /// matches its file should not also be reported as changed on disk.
    pub fn mark_clean_if_unchanged(&mut self) -> bool {
        let Some(path) = self.path.clone() else {
            return false;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return false;
        };
        // Compared as text rather than as bytes: the file may use CRLF and the
        // rope never does, so a byte comparison would call an untouched file
        // modified on every Windows-style document.
        if Self::from_bytes(&bytes).text() != self.text() {
            return false;
        }
        self.dirty = false;
        self.stamp = FileStamp::of(&path);
        true
    }

    // ---- geometry -------------------------------------------------------

    /// Number of characters in the document.
    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    /// Number of lines. A document ending in a terminator has a final empty line.
    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    /// The line containing `char_idx`.
    pub fn char_to_line(&self, char_idx: usize) -> usize {
        self.rope.char_to_line(char_idx.min(self.rope.len_chars()))
    }

    /// The character index of byte offset `byte`.
    ///
    /// The search code works in bytes because that is what `str::find` returns;
    /// the view works in characters because that is what a column is.
    pub fn byte_to_char(&self, byte: usize) -> usize {
        self.rope.byte_to_char(byte.min(self.rope.len_bytes()))
    }

    /// The byte offset of character index `char`.
    ///
    /// The mirror of [`Self::byte_to_char`], for the one caller that has to
    /// hand the editor's character offsets to something outside it: the plugin
    /// host, whose every offset is a byte because the plugin measures the UTF-8
    /// it is given.
    pub fn char_to_byte(&self, char_idx: usize) -> usize {
        self.rope.char_to_byte(char_idx.min(self.rope.len_chars()))
    }

    /// The first character index of `line`.
    pub fn line_to_char(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.rope.len_lines() - 1))
    }

    /// The character range of `line`'s content, excluding its terminator.
    ///
    /// The length comes from the line's own slice rather than from the next
    /// line's start: `Rope::char` walks a chunk to reach an index, and this is
    /// called once per line by the minimap and the highlighter.
    pub fn line_range(&self, line: usize) -> Range<usize> {
        let line = line.min(self.rope.len_lines() - 1);
        let start = self.rope.line_to_char(line);
        let slice = self.rope.line(line);
        let len = match slice.as_str() {
            Some(text) => text.trim_end_matches(['\n', '\r']).chars().count(),
            None => {
                let mut len = slice.len_chars();
                while len > 0 {
                    match slice.char(len - 1) {
                        '\n' | '\r' => len -= 1,
                        _ => break,
                    }
                }
                len
            }
        };
        start..start + len
    }

    /// The content of `line`, without its terminator.
    pub fn line(&self, line: usize) -> String {
        self.rope.slice(self.line_range(line)).to_string()
    }

    /// The number of characters in `line`, excluding its terminator.
    pub fn line_len(&self, line: usize) -> usize {
        match self.line_lens.get(line) {
            Some(&len) => len as usize,
            None => {
                let r = self.line_range(line);
                r.end - r.start
            }
        }
    }

    /// A number that moves when `line`'s text or styling does.
    ///
    /// Two lines can have the same length and the same styles and still be
    /// different text, which is what a cache that keeps a picture of the line has
    /// to be able to tell apart. The number is not a revision of the document:
    /// it is per line, and it does not move when another line changes.
    pub fn line_ink(&self, line: usize) -> u32 {
        self.ink.get(line).copied().unwrap_or(0)
    }

    /// Moves [`Document::line_ink`] for `line`, and says so nowhere else.
    fn ink_moved(&mut self, line: usize) {
        if let Some(ink) = self.ink.get_mut(line) {
            *ink = ink.wrapping_add(1);
        }
    }

    /// The character at `char_idx`, if it is in bounds.
    pub fn char_at(&self, char_idx: usize) -> Option<char> {
        if char_idx < self.rope.len_chars() {
            Some(self.rope.char(char_idx))
        } else {
            None
        }
    }

    /// The whole word the caret is inside or touching.
    ///
    /// Walks outward from the caret one character at a time rather than copying
    /// the document and scanning it, because `$(CURRENT_WORD)` is expanded on
    /// every Run and a 100 MB file should not be copied to answer a question
    /// about four characters.
    ///
    /// A word is what `words` says it is -- alphanumerics and the underscore
    /// unless the reader added characters in Preferences -- which is the same
    /// list a double click and a whole-word search read. Punctuation is not part
    /// of it by default, so `foo.bar` with the caret on `bar` gives `bar`.
    pub fn word_at(&self, char_idx: usize, words: &WordChars) -> Option<String> {
        let is_word = |c: char| words.is_word(c);
        if !self.char_at(char_idx).is_some_and(is_word) {
            return None;
        }
        let mut start = char_idx;
        while start > 0 && self.char_at(start - 1).is_some_and(is_word) {
            start -= 1;
        }
        let mut end = char_idx;
        while self.char_at(end).is_some_and(is_word) {
            end += 1;
        }
        Some(self.slice(start..end))
    }

    /// A copy of the characters in `range`.
    pub fn slice(&self, range: Range<usize>) -> String {
        let start = range.start.min(self.rope.len_chars());
        let end = range.end.min(self.rope.len_chars());
        if start >= end {
            return String::new();
        }
        self.rope.slice(start..end).to_string()
    }

    /// The whole document with `\n` terminators.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// The document's characters, a rope chunk at a time.
    ///
    /// What [`Document::text`] returns, without the string it is returned in. A
    /// reader that only walks the characters -- the vocabulary counting a save's
    /// words, say -- has no reason to hold all of them at once, and on a 100 MB
    /// file that copy is 39 ms and a hundred megabytes of transient allocation.
    ///
    /// A chunk boundary can fall inside a word, so a reader that cares about
    /// tokens has to carry the tail of one chunk into the head of the next;
    /// [`crate::document::Document::text`] remains the answer for a reader that
    /// does not want to think about it.
    pub fn text_chunks(&self) -> impl Iterator<Item = &str> {
        self.rope.chunks()
    }

    /// The first `chars` characters of the document, as text.
    ///
    /// For a reader that cannot take all of it: the accessibility tree sends its
    /// text over D-Bus on every update, so asking it for the whole document
    /// would copy a hundred megabytes to hand over sixty kilobytes. A rope slice
    /// is what this costs, whatever the file weighs.
    pub fn text_upto(&self, chars: usize) -> String {
        self.rope.slice(..chars.min(self.len_chars())).to_string()
    }

    /// Writes the document with `eol` terminators, a rope chunk at a time.
    ///
    /// The same bytes [`Document::text_with_eol`] returns, without the string
    /// they would be returned in: a snapshot of a 200 MB buffer used to be a
    /// 200 MB copy, and the copy was the expensive half of writing it.
    pub fn write_with_eol(
        &self,
        eol: EolMode,
        out: &mut impl std::io::Write,
    ) -> std::io::Result<()> {
        write_rope(&self.rope, eol, out)
    }

    /// The document's text, cheap to hold and safe to hand to another thread.
    ///
    /// The rope shares its chunks, so taking one of these costs a refcount and
    /// not a copy; what it must not do is outlive the text it names, and a rope
    /// clone is a document's text as it stood.
    pub fn text_snapshot(&self) -> TextSnapshot {
        TextSnapshot {
            rope: self.rope.clone(),
            eol: EolMode::Lf,
        }
    }

    /// The whole document written with `eol` terminators.
    pub fn text_with_eol(&self, eol: EolMode) -> String {
        if eol == EolMode::Lf {
            return self.rope.to_string();
        }
        let mut out = String::with_capacity(self.rope.len_bytes() + self.rope.len_lines());
        for chunk in self.rope.chunks() {
            for c in chunk.chars() {
                if c == '\n' {
                    out.push_str(eol.as_str());
                } else {
                    out.push(c);
                }
            }
        }
        out
    }

    // ---- editing --------------------------------------------------------

    /// Inserts `text` at `char_idx`.
    ///
    /// The inserted characters start unstyled; the lexer will colour them.
    pub fn insert(&mut self, char_idx: usize, text: &str) {
        if text.is_empty() || self.read_only {
            return;
        }
        let char_idx = char_idx.min(self.rope.len_chars());
        let start_line = self.rope.char_to_line(char_idx);
        // The styles of the lines the edit lands on, taken before the text
        // moves: what the edit does not cover is the head of the first line and
        // the tail of the last, and both have to come back byte for byte.
        let carried = self.take_styles(char_idx, char_idx);
        let before = self.rope.len_lines();
        self.rope.insert(char_idx, text);
        // How many lines the text brought is the rope's answer, not a count of
        // `\n`: a form feed ends a line too, and counting one kind of break made
        // the per-line arrays disagree with the text over the other.
        let lines = self.rope.len_lines() - before + 1;
        self.splice_lines(start_line, 1, lines);
        self.graft_styles(carried, lines);
        self.touch();
    }

    /// Removes the characters in `range`.
    pub fn remove(&mut self, range: Range<usize>) {
        if self.read_only {
            return;
        }
        let start = range.start.min(self.rope.len_chars());
        let end = range.end.min(self.rope.len_chars());
        if start >= end {
            return;
        }
        let start_line = self.rope.char_to_line(start);
        let end_line = self.rope.char_to_line(end);
        let carried = self.take_styles(start, end);
        self.rope.remove(start..end);
        self.splice_lines(start_line, end_line - start_line + 1, 1);
        self.graft_styles(carried, 1);
        self.touch();
    }

    /// Replaces the characters in `range` with `text`.
    pub fn replace(&mut self, range: Range<usize>, text: &str) {
        if self.read_only {
            return;
        }
        let start = range.start.min(self.rope.len_chars());
        let end = range.end.min(self.rope.len_chars());
        if start >= end {
            self.insert(start, text);
            return;
        }
        let start_line = self.rope.char_to_line(start);
        let end_line = self.rope.char_to_line(end);
        let carried = self.take_styles(start, end);
        let before = self.rope.len_lines();
        let removed_lines = end_line - start_line + 1;
        self.rope.remove(start..end);
        self.rope.insert(start, text);
        // The rope decides how many lines the new text made, the same way it
        // decides it for an insert: a break is not always a newline.
        let lines = self.rope.len_lines() + removed_lines - before;
        self.splice_lines(start_line, removed_lines, lines);
        self.graft_styles(carried, lines);
        self.touch();
    }

    /// Replaces the entire contents, resetting all per-character state.
    pub fn set_text(&mut self, text: &str) {
        self.rope = Rope::from_str(text);
        let lines = self.rope.len_lines();
        self.fold_levels = Column::with_capacity(lines, FOLD_LEVEL_BASE);
        self.markers = Column::with_capacity(lines, 0);
        self.lex_states = Column::with_capacity(lines, 0);
        self.fold_depths = Column::with_capacity(lines, 0);
        self.folded = Column::with_capacity(lines, false);
        self.collapsed = 0;
        self.hidden.clear();
        let line_lens: Vec<u32> = (0..self.rope.len_lines())
            .map(|line| self.line_range(line).len() as u32)
            .collect();
        self.styles = None;
        self.ink = Column::with_capacity(line_lens.len(), 0);
        self.line_lens = Column::from_vec(line_lens);
        self.wrap_cache.clear();
        self.rows_moved();
        self.touch();
    }

    /// Copies `other`'s text, styling and fold structure into this document.
    ///
    /// This is for the second view on a cloned document, where the same buffer
    /// has to appear in two panes. The text could be copied with
    /// [`set_text`](Self::set_text) and re-lexed, but re-lexing a large file
    /// costs tens of milliseconds — the highlighter walks every line — and that
    /// would be paid on each keystroke of the twin. `other` has already been
    /// lexed, and its style bytes describe exactly the same characters, so
    /// copying them is a memcpy instead of a parse.
    ///
    /// Markers stay behind: a bookmark is the reader's mark on a view, not a
    /// property of the buffer, and a keystroke in the twin should not wipe a
    /// bookmark set in this pane. Folds do carry over, but only where the line
    /// is still a fold header — a collapsed block that the twin's edit turned
    /// into plain text is reopened rather than left holding invisible lines.
    pub fn mirror_from(&mut self, other: &Document) {
        self.rope = other.rope.clone();
        // The whole index is shared, not copied: a swap of one `Arc`. A write
        // in either pane copies it once, and only the first write after a mirror
        // pays that.
        self.styles = other.styles.clone();
        self.ink.clone_from(&other.ink);

        self.lex_states.clone_from(&other.lex_states);
        self.fold_levels.clone_from(&other.fold_levels);
        self.fold_depths.clone_from(&other.fold_depths);
        self.line_lens.clone_from(&other.line_lens);
        // The breaks are worth copying only when both panes wrap at the same
        // width: a line's breaks are a function of the text and that width, and
        // the twin pane is often a different one.
        if self.wrap_cols == other.wrap_cols {
            self.wrap_cache.clone_from(&other.wrap_cache);
        } else {
            self.wrap_cache.clear();
        }
        self.rows_moved();
        self.folded.resize(self.fold_levels.len(), false);
        for line in 0..self.folded.len() {
            if self.folded[line] && !is_fold_header(self.fold_level(line)) {
                self.folded[line] = false;
            }
        }
        self.collapsed = self.folded.iter().filter(|&&folded| folded).count();
        self.markers.resize(self.rope.len_lines(), 0);
        self.touch();
    }

    /// Replaces `remove` per-line entries starting at `at` with `insert` fresh
    /// ones, then reconciles the lengths with the rope.
    fn splice_lines(&mut self, at: usize, remove: usize, insert: usize) {
        let at = at.min(self.fold_levels.len());
        let remove = remove.min(self.fold_levels.len() - at);
        // The state at the start of the edited line is decided by the lines
        // above it, which the edit did not touch, so it survives the splice.
        // Keeping it is what lets the highlighter resume here instead of at the
        // top of the file.
        let carried = self.lex_states.get(at).copied().unwrap_or(0);
        // A bookmark belongs to the line it was set on, and an edit that splits
        // or extends that line leaves the first half where it was, so the marker
        // travels with it rather than being dropped.
        let carried_marker = self.markers.get(at).copied().unwrap_or(0);
        // A collapsed block belongs to the header line, not to the lines under
        // it, so it travels with the line the edit lands on. `set_fold_level`
        // opens it again if the line has stopped being a header, which is why
        // the flag can be carried before the folder has re-read the level.
        let carried_folded = self.folded.get(at).copied().unwrap_or(false);
        self.fold_levels
            .splice_repeat(at, remove, FOLD_LEVEL_BASE, insert);
        self.markers.splice_repeat(at, remove, 0, insert);
        if let Some(slot) = self.markers.get_mut(at) {
            *slot = carried_marker;
        }
        self.lex_states.splice_repeat(at, remove, 0, insert);
        // The flags in the range an edit replaces, counted before they go: one
        // line for a keystroke, so this is the count the collapsed flag needs
        // and nothing more.
        let dropped = self
            .folded
            .iter()
            .skip(at)
            .take(remove)
            .filter(|&&folded| folded)
            .count();
        self.folded.splice_repeat(at, remove, false, insert);
        if let Some(slot) = self.folded.get_mut(at) {
            *slot = carried_folded;
        }
        self.collapsed = (self.collapsed + usize::from(carried_folded)).saturating_sub(dropped);
        let carried_depth = self.fold_depths.get(at).copied().unwrap_or(0);
        self.fold_depths.splice_repeat(at, remove, 0, insert);
        if let Some(slot) = self.fold_depths.get_mut(at) {
            *slot = carried_depth;
        }
        // Hide Lines keeps line numbers, and an edit above or inside a run moves
        // them: a run left where it was hides the wrong lines -- the lines that
        // were hidden come back and a line the reader never hid disappears. The
        // lines are shifted by the net change, and a run the edit did not touch
        // is left alone, which is the common case and costs one comparison.
        if !self.hidden.is_empty() {
            let delta = insert as isize - remove as isize;
            let after = at + remove;
            self.hidden = self
                .hidden
                .iter()
                .filter_map(|&(start, end)| {
                    if end < at {
                        Some((start, end))
                    } else if start >= after {
                        Some((
                            (start as isize + delta) as usize,
                            (end as isize + delta) as usize,
                        ))
                    } else {
                        let new_start = start.min(at);
                        let new_end = (end as isize + delta).max(new_start as isize) as usize;
                        (new_end >= new_start).then_some((new_start, new_end))
                    }
                })
                .collect();
        }
        if let Some(slot) = self.lex_states.get_mut(at) {
            *slot = carried;
        }
        self.line_lens.splice_repeat(at, remove, 0, insert);
        self.forget_wrap_breaks(at, remove, insert);
        self.rows_dirty = true;
        // The rows of the lines this edit landed on, and no others: no fold is
        // collapsed and nothing is hidden here, so a line's rows are its own.
        self.dirty_lines = Some(match self.dirty_lines {
            Some((first, last)) => (first.min(at), last.max(at + insert.saturating_sub(1))),
            None => (at, at + insert.saturating_sub(1)),
        });
        self.sync_line_arrays();
        // Only the lines the edit touched can have changed length.
        let end = (at + insert).min(self.line_lens.len());
        for line in at..end {
            self.line_lens[line] = self.line_range(line).len() as u32;
        }
    }

    /// Drops the cached breaks of the lines an edit replaced, and moves the rest.
    ///
    /// A line keeps its breaks across an edit it was not part of -- that is the
    /// whole point of the cache -- so the entries above the edit stay where they
    /// are, the ones below move with their lines, and only the replaced range is
    /// forgotten. Typing inserts no line, so the common keystroke is one removal.
    fn forget_wrap_breaks(&mut self, at: usize, remove: usize, insert: usize) {
        if self.wrap_cache.is_empty() {
            return;
        }
        let delta = insert as isize - remove as isize;
        if delta == 0 {
            // The same number of lines came back: only the replaced ones can
            // have different text, and they are named by index.
            for line in at..at + insert {
                self.wrap_cache.remove(&line);
            }
            return;
        }
        let after = at + remove;
        self.wrap_cache = self
            .wrap_cache
            .drain()
            .filter_map(|(line, entry)| {
                if line < at {
                    Some((line, entry))
                } else if line >= after {
                    Some(((line as isize + delta) as usize, entry))
                } else {
                    None
                }
            })
            .collect();
    }

    /// Forces the per-line arrays to match the rope's line count.
    fn sync_line_arrays(&mut self) {
        let want = self.rope.len_lines();
        self.fold_levels.resize(want, FOLD_LEVEL_BASE);
        self.markers.resize(want, 0);
        self.lex_states.resize(want, 0);
        self.line_lens.resize(want, 0);
        self.ink.resize(want, 0);
        if self.folded.len() != want {
            self.folded.resize(want, false);
            self.collapsed = self.folded.iter().filter(|&&folded| folded).count();
        }
        self.fold_depths.resize(want, 0);
    }

    // ---- per-character style --------------------------------------------

    /// The styles of the lines an edit is about to land on.
    ///
    /// The head of the first line and the tail of the last are the styles the
    /// edit does not cover, and only they have to survive it: everything between
    /// them is replaced text, and replaced text starts unstyled. Taken before the
    /// rope moves, because the lines are about to be different ones.
    fn take_styles(&self, start: usize, end: usize) -> CarriedStyles {
        let chars = self.rope.len_chars();
        let start = start.min(chars);
        let end = end.min(chars);
        let start_line = self.rope.char_to_line(start);
        let end_line = self.rope.char_to_line(end);
        let start_col = start - self.rope.line_to_char(start_line);
        let end_col = end - self.rope.line_to_char(end_line);
        // `Arc::clone`, not a copy of the bytes: the lines the edit does not
        // change are the lines the document already has, and a keystroke should
        // not copy a coloured line to find out that it is keeping it.
        let old: Vec<Option<Arc<[Style]>>> = (start_line..=end_line)
            .map(|line| {
                self.styles
                    .as_ref()
                    .and_then(|column| column.get(line))
                    .cloned()
                    .flatten()
            })
            .collect();
        let tail_len = old
            .last()
            .and_then(|styles| styles.as_ref())
            .map_or(0, |styles| styles.len().saturating_sub(end_col));
        CarriedStyles {
            start_line,
            start_col,
            old,
            tail_len,
        }
    }

    /// Puts the carried styles back over the lines the edit made.
    ///
    /// `lines` is how many lines the edited region now spans. The first takes
    /// the head, the last takes the tail, and everything the edit inserted is
    /// unstyled -- which is what a fresh character is until the lexer colours
    /// it.
    fn graft_styles(&mut self, carried: CarriedStyles, lines: usize) {
        let CarriedStyles {
            start_line,
            start_col,
            old,
            tail_len,
        } = carried;
        let lines = lines.min(
            self.line_lens
                .len()
                .saturating_sub(start_line)
                .max(1),
        );
        // A line the edit recreates is unstyled unless the head or the tail of
        // the old styling lands on it: the default is not a byte to copy, so a
        // line that keeps nothing from the old one keeps nothing at all.
        let mut fresh: Vec<Option<Arc<[Style]>>> = vec![None; lines];
        let len_of = |line: usize| self.line_lens.get(line).copied().unwrap_or(0) as usize;
        let head = old.first().and_then(|styles| styles.as_deref()).unwrap_or(&[]);
        let last_old = old.last().and_then(|styles| styles.as_deref()).unwrap_or(&[]);
        // The head: the first old line's styles before the edit, where the new
        // first line is still long enough to hold them.
        if !head.is_empty() {
            let dst_len = len_of(start_line);
            let n = start_col.min(head.len()).min(dst_len);
            if n > 0 {
                let mut dst = vec![STYLE_DEFAULT; dst_len];
                dst[..n].copy_from_slice(&head[..n]);
                fresh[0] = Some(Arc::from(dst));
            }
        }
        // The tail: the last old line's styles after the edit, at the end of the
        // last line the edit made, because that is where that text sits now.
        if !last_old.is_empty() && tail_len > 0 {
            let at_line = start_line + lines - 1;
            let dst_len = len_of(at_line);
            let tail = &last_old[last_old.len().saturating_sub(tail_len)..];
            let take = tail.len().min(dst_len);
            if take > 0 {
                let mut dst = match fresh.last().and_then(|styles| styles.as_ref()) {
                    Some(existing) => existing.to_vec(),
                    None => vec![STYLE_DEFAULT; dst_len],
                };
                if dst.len() < take {
                    dst.resize(take, STYLE_DEFAULT);
                }
                let from = dst.len() - take;
                dst[from..].copy_from_slice(&tail[tail.len() - take..]);
                *fresh.last_mut().expect("the edit made a line") = Some(Arc::from(dst));
            }
        }
        // The lines the edit replaced lose their old chunks, the fresh ones take
        // their place, and `splice` moves the rest of the index. An index that was
        // never written holds nothing but `None`s, and the lines this edit made
        // are `None`s too: there is nothing to splice, so a document nobody has
        // coloured never grows one, and an Enter in it pays for no index at all.
        if let Some(index) = self.styles.as_mut() {
            Arc::make_mut(index).splice_range(start_line, old.len(), fresh);
        }
        for line in start_line..start_line + lines {
            self.ink_moved(line);
        }
    }

    /// The styles of `line`, made writable, copying the line first if another
    /// document still holds it.
    ///
    /// The chunks are shared between a document and its twin pane, so a keystroke
    /// in one of them has to leave the other's picture alone. Copying one line is
    /// what that costs: a split view stops doubling the style array in memory and
    /// stops copying it per keystroke, and only the line being coloured is copied.
    fn styles_mut(&mut self, line: usize) -> Option<&mut [Style]> {
        let len = self.line_len(line);
        if self.styles.is_none() {
            self.styles = Some(Arc::new(StyleIndex::new()));
        }
        let chunk = Arc::make_mut(self.styles.as_mut()?).get_mut(line);
        if chunk.is_none() {
            // The first write to a line that had no styles of its own: it gets
            // its own, one byte per character, from here on.
            *chunk = Some(Arc::from(vec![STYLE_DEFAULT; len]));
        }
        let styles = chunk.as_mut()?;
        if Arc::get_mut(styles).is_none() {
            *styles = Arc::from(styles.to_vec());
        }
        Arc::get_mut(styles)
    }

    /// The style of the character at `char_idx`.
    pub fn style_at(&self, char_idx: usize) -> Style {
        let chars = self.rope.len_chars();
        if char_idx >= chars {
            return STYLE_DEFAULT;
        }
        let line = self.rope.char_to_line(char_idx);
        let column = char_idx - self.rope.line_to_char(line);
        self.style_slot(line)
            .flatten()
            .and_then(|styles| styles.get(column))
            .copied()
            .unwrap_or(STYLE_DEFAULT)
    }

    /// Sets the style of the character at `char_idx`.
    pub fn set_style_at(&mut self, char_idx: usize, style: Style) {
        if char_idx >= self.rope.len_chars() {
            return;
        }
        let line = self.rope.char_to_line(char_idx);
        // Asked before the store is grown: a write of the style the character
        // already has is not a change, and it must not be the thing that builds
        // an index a slot a line for a document nothing has coloured.
        if self.style_at(char_idx) == style {
            return;
        }
        let column = char_idx - self.rope.line_to_char(line);
        if let Some(slot) = self
            .styles_mut(line)
            .and_then(|styles| styles.get_mut(column))
        {
            *slot = style;
        }
        self.revision = self.revision.wrapping_add(1);
        self.ink_moved(line);
    }

    /// Sets the style of every character in `range`.
    pub fn set_style_range(&mut self, range: Range<usize>, style: Style) {
        let chars = self.rope.len_chars();
        let start = range.start.min(chars);
        let end = range.end.min(chars);
        if start >= end {
            return;
        }
        // Filling with the style everything already has is not a change, and it
        // must not build the index to find that out.
        if style == STYLE_DEFAULT && self.styles.is_none() {
            return;
        }
        // One line at a time: the store is per line, and a range that spans
        // several of them is filled line by line. The range counts characters
        // and a line's styles stop where its terminator starts, so each line is
        // clipped to its own characters rather than to the range's length.
        let mut line = self.rope.char_to_line(start);
        let lines = self.rope.len_lines();
        while line < lines {
            let line_start = self.rope.line_to_char(line);
            let Some(styles) = self.styles_mut(line) else {
                break;
            };
            let from = start.saturating_sub(line_start).min(styles.len());
            let to = end.saturating_sub(line_start).min(styles.len());
            if from < to {
                styles[from..to].fill(style);
            }
            // The range ended inside this line, or in the terminator that ends
            // it: either way there is nothing on the next one.
            let done = end <= line_start + styles.len();
            if from < to {
                self.ink_moved(line);
            }
            if done {
                break;
            }
            line += 1;
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// The styles of `line`'s characters, excluding its terminator.
    pub fn line_styles(&self, line: usize) -> &[Style] {
        match self.style_slot(line) {
            Some(Some(styles)) => styles,
            Some(None) => &PLAIN_STYLES[..self.line_len(line).min(PLAIN_STYLES.len())],
            None => &[],
        }
    }

    /// The styles of a range inside one line, for a drawer that draws a window
    /// of it.
    pub fn style_slice(&self, line: usize, range: Range<usize>) -> &[Style] {
        let Some(slot) = self.style_slot(line) else {
            return &[];
        };
        let len = match slot {
            Some(styles) => styles.len(),
            None => self.line_len(line),
        };
        let start = range.start.min(len);
        let end = range.end.min(len);
        match slot {
            Some(styles) => &styles[start..end],
            None => {
                let window = PLAIN_STYLES.len().min(len);
                &PLAIN_STYLES[start.min(window)..end.min(window)]
            }
        }
    }

    /// The style slot of `line`: what it holds, `None` for a line nothing has
    /// coloured, or `None` from the function for a line that does not exist.
    ///
    /// Whether the line exists is the rope's answer and not the index's: the
    /// index holds runs of lines, so a line with no slot is the ordinary case --
    /// a line nothing has coloured -- and only the rope knows where the document
    /// ends.
    fn style_slot(&self, line: usize) -> Option<Option<&[Style]>> {
        if line >= self.rope.len_lines() {
            return None;
        }
        Some(
            self.styles
                .as_ref()
                .and_then(|index| index.get(line))
                .and_then(|slot| slot.as_deref()),
        )
    }

    /// Replaces the styles of `line`'s characters.
    ///
    /// Extra styles are ignored and missing ones leave the tail unstyled, so a
    /// lexer that is off by one cannot corrupt the document.
    pub fn set_line_styles(&mut self, line: usize, styles: &[Style]) {
        // Compared against what the line already says, and before the store is
        // grown: a lexer asked to colour a document past the large-file gate with
        // the defaults it already has must not be the reason an index a slot a
        // line exists.
        let current = self.line_styles(line);
        let n = current.len().min(styles.len());
        if n == 0 || current[..n] == styles[..n] {
            return;
        }
        let Some(slot) = self.styles_mut(line) else {
            return;
        };
        slot[..n].copy_from_slice(&styles[..n]);
        self.revision = self.revision.wrapping_add(1);
        self.ink_moved(line);
    }

    /// The whole style array, indexed by character.
    ///
    /// Copied out of the lines it is kept in, for a caller that wants it in one
    /// piece. The frame does not: it reads a row's styles through
    /// [`Document::style_slice`], which is a borrow rather than a copy.
    pub fn styles(&self) -> Vec<Style> {
        let mut out = Vec::with_capacity(self.rope.len_chars());
        let lines = self.rope.len_lines();
        // A line's styles are its own characters and no terminator, so the whole
        // array is a sum of line lengths and not the length of the text.
        let mut line = 0;
        let mut next_run = self.styles.as_ref().map(|index| index.runs_in_order());
        while line < lines {
            let run = next_run.as_mut().and_then(Iterator::next);
            // The lines between runs: unstyled, terminators excluded.
            while line < lines && run.as_ref().is_none_or(|(start, _)| line < *start) {
                out.resize(out.len() + self.line_len(line), STYLE_DEFAULT);
                line += 1;
            }
            let Some((_, slots)) = run else {
                continue;
            };
            for slot in slots {
                if line >= lines {
                    break;
                }
                match slot {
                    Some(styles) => out.extend_from_slice(styles),
                    None => out.resize(out.len() + self.line_len(line), STYLE_DEFAULT),
                }
                line += 1;
            }
        }
        out
    }

    // ---- per-line state -------------------------------------------------

    /// The fold level of `line`.
    pub fn fold_level(&self, line: usize) -> FoldLevel {
        self.fold_levels
            .get(line)
            .copied()
            .unwrap_or(FOLD_LEVEL_BASE)
    }

    /// Sets the fold level of `line`.
    pub fn set_fold_level(&mut self, line: usize, level: FoldLevel) {
        if line >= self.fold_levels.len() {
            return;
        }
        self.fold_levels[line] = level;
        // A line that stops being a header is no longer collapsed: the block it
        // held is not one any more, and a `true` left behind is a fold nothing
        // can open. The rule `mirror_from` applies by hand, applied here, where
        // the level arrives -- an edit on a collapsed header's own line used to
        // pop the block open because the splice had already reset the flag.
        if !is_fold_header(level) && self.folded.get(line).copied() == Some(true) {
            self.folded[line] = false;
            self.collapsed = self.collapsed.saturating_sub(1);
            self.rows_moved();
        }
    }

    /// The fold level of every line, in order.
    ///
    /// A copy, because the levels live in blocks now: the caller that wants them
    /// contiguous is a test comparing two documents, not the frame, which asks
    /// for one line at a time.
    pub fn fold_levels(&self) -> Vec<FoldLevel> {
        self.fold_levels.to_vec()
    }

    /// The brace depth at the start of `line`.
    pub fn fold_depth(&self, line: usize) -> u16 {
        self.fold_depths.get(line).copied().unwrap_or(0)
    }

    /// Sets the brace depth at the start of `line`.
    pub fn set_fold_depth(&mut self, line: usize, depth: u16) {
        if let Some(slot) = self.fold_depths.get_mut(line) {
            *slot = depth;
        }
    }

    /// The characters of `line`, without allocating.
    pub fn line_chars(&self, line: usize) -> impl Iterator<Item = char> + '_ {
        let last = self.rope.len_lines().saturating_sub(1);
        self.rope.line(line.min(last)).chars()
    }

    /// Replaces `out` with the text of lines `from..to`.
    ///
    /// For a scan that reads every line of a document: asking the rope for one
    /// line at a time costs it a tree walk each, 341 ns on a fifteen megabyte
    /// file, where a run of lines comes out of a slice of the rope for the price
    /// of the copy. The caller reuses `out`, so the pass allocates once.
    pub fn copy_lines(&self, from: usize, to: usize, out: &mut String) {
        out.clear();
        let lines = self.len_lines();
        if from >= to || lines == 0 {
            return;
        }
        let start = self.line_to_char(from.min(lines - 1));
        let end = if to >= lines {
            self.len_chars()
        } else {
            self.line_to_char(to)
        };
        if end <= start {
            return;
        }
        for chunk in self.rope.slice(start..end).chunks() {
            out.push_str(chunk);
        }
    }

    /// Replaces every fold level at once.
    ///
    /// Extra levels are ignored and missing ones leave the tail at the base
    /// level, so a folder that is off by one cannot corrupt the document.
    pub fn set_fold_levels(&mut self, levels: &[FoldLevel]) {
        let n = self.fold_levels.len().min(levels.len());
        if n > 0 && !self.fold_levels.iter().take(n).eq(levels[..n].iter()) {
            if n == self.fold_levels.len() {
                self.fold_levels.copy_from_slice(levels);
            } else {
                for (line, &level) in levels[..n].iter().enumerate() {
                    self.fold_levels[line] = level;
                }
            }
            // The same rule as the single setter: a fold whose header level is
            // gone is opened rather than left hidden behind a marker nothing can
            // open.
            for line in 0..n {
                if !is_fold_header(levels[line]) && self.folded[line] {
                    self.folded[line] = false;
                }
            }
            self.collapsed = self.folded.iter().filter(|&&folded| folded).count();
            self.rows_moved();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    // ---- folding --------------------------------------------------------

    /// Hides lines `first` to `last`, and says how many lines that is.
    ///
    /// Notepad++'s Hide Lines hides what the user selected, whether or not a
    /// folder could close there -- a block of `#include`s or a table's rows has
    /// nothing foldable in it. A run that touches one already hidden merges with
    /// it, so hiding a line and then its neighbours leaves one run and one
    /// Unhide All, and nothing here marks the document modified: which lines a
    /// reader is looking at is not part of the file.
    pub fn hide(&mut self, first: usize, last: usize) -> usize {
        let lines = self.rope.len_lines();
        if lines == 0 {
            return 0;
        }
        let mut start = first.min(lines - 1);
        let mut end = last.min(lines - 1).max(start);
        // How much of the asked-for range was already hidden: the answer is the
        // lines this press actually took away, so a second press over a run
        // already hidden says there was nothing left to do.
        let asked = end - start + 1;
        let covered: usize = self
            .hidden
            .iter()
            .map(|&(run_start, run_end)| {
                let lo = run_start.max(start);
                let hi = run_end.min(end);
                if lo > hi { 0 } else { hi - lo + 1 }
            })
            .sum();
        self.hidden.retain(|&(run_start, run_end)| {
            let apart = run_end + 1 < start || run_start > end + 1;
            if !apart {
                start = start.min(run_start);
                end = end.max(run_end);
            }
            apart
        });
        self.hidden.push((start, end));
        self.hidden.sort_unstable();
        self.rows_moved();
        self.revision = self.revision.wrapping_add(1);
        asked.saturating_sub(covered)
    }

    /// Brings every hidden run back, and says whether there was one.
    pub fn unhide_all(&mut self) -> bool {
        if self.hidden.is_empty() {
            return false;
        }
        self.hidden.clear();
        self.rows_moved();
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// The runs the reader has hidden, for a caller that has to say how many.
    pub fn hidden_runs(&self) -> &[(usize, usize)] {
        &self.hidden
    }

    /// The last line of the run starting at `line`, if one does.
    fn hidden_end(&self, line: usize) -> Option<usize> {
        self.hidden
            .iter()
            .find(|(start, _)| *start == line)
            .map(|&(_, end)| end)
    }

    /// Whether the block that starts at `line` is collapsed.
    pub fn is_folded(&self, line: usize) -> bool {
        self.folded.get(line).copied().unwrap_or(false)
    }

    /// The last line of the block that starts at `line`.
    ///
    /// A block runs until the fold level drops back to `line`'s level, which is
    /// how Scintilla defines it. Returns `line` when nothing is foldable.
    pub fn fold_end(&self, line: usize) -> usize {
        if let Some(end) = self.hidden_end(line) {
            return end.max(line);
        }
        let base = fold_number(self.fold_level(line));
        let mut end = line;
        let mut probe = line + 1;
        while probe < self.fold_levels.len() {
            if fold_number(self.fold_levels[probe]) <= base {
                break;
            }
            end = probe;
            probe += 1;
        }
        end
    }

    /// Whether `line` starts a block that can be collapsed.
    pub fn is_foldable(&self, line: usize) -> bool {
        is_fold_header(self.fold_level(line)) && self.fold_end(line) > line
    }

    /// Collapses the block that starts at `line`.
    pub fn fold(&mut self, line: usize) {
        if self.is_foldable(line) && !self.is_folded(line) {
            self.folded[line] = true;
            self.collapsed += 1;
            self.rows_moved();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Expands the block that starts at `line`.
    pub fn unfold(&mut self, line: usize) {
        if self.folded.get(line).copied().unwrap_or(false) {
            self.folded[line] = false;
            self.collapsed = self.collapsed.saturating_sub(1);
            self.rows_moved();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Collapses or expands the block that starts at `line`.
    pub fn toggle_fold(&mut self, line: usize) {
        if self.is_folded(line) {
            self.unfold(line);
        } else {
            self.fold(line);
        }
    }

    /// Expands every collapsed block.
    pub fn unfold_all(&mut self) {
        if self.collapsed > 0 || !self.hidden.is_empty() {
            self.folded.fill(false);
            self.collapsed = 0;
            self.hidden.clear();
            self.rows_moved();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Collapses every foldable block.
    pub fn fold_all(&mut self) {
        let mut changed = false;
        for line in 0..self.folded.len() {
            if self.is_foldable(line) && !self.folded[line] {
                self.folded[line] = true;
                changed = true;
            }
        }
        if changed {
            self.collapsed = self.folded.iter().filter(|&&folded| folded).count();
            self.rows_moved();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Collapses every block deeper than `level`.
    ///
    /// Notepad++'s "Fold Level n" means "show me the outline down to n", so a
    /// block at depth `level` or shallower stays open and anything nested inside
    /// it closes. Depth is the fold depth of the header line, which is what the
    /// fold margin already draws.
    pub fn fold_to_level(&mut self, level: u16) {
        let mut changed = false;
        for line in 0..self.folded.len() {
            if self.is_foldable(line) && self.fold_depth(line) >= level && !self.folded[line] {
                self.folded[line] = true;
                changed = true;
            }
        }
        if changed {
            self.collapsed = self.folded.iter().filter(|&&folded| folded).count();
            self.rows_moved();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Expands every block at `level` or deeper.
    pub fn unfold_to_level(&mut self, level: u16) {
        let mut changed = false;
        for line in 0..self.folded.len() {
            if self.folded[line] && self.fold_depth(line) >= level {
                self.folded[line] = false;
                changed = true;
            }
        }
        if changed {
            self.collapsed = self.folded.iter().filter(|&&folded| folded).count();
            self.rows_moved();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Expands the block that hides `line`, if any.
    pub fn reveal_line(&mut self, line: usize) {
        if !self.is_hidden(line) {
            return;
        }
        // A run the user hid brings that line back on its own, and the rest of
        // the run stays where it was: revealing one line of a hidden block is
        // what putting the caret there means.
        if let Some(at) = self
            .hidden
            .iter()
            .position(|&(start, end)| start <= line && line <= end)
        {
            let (start, end) = self.hidden.remove(at);
            if start < line {
                self.hidden.push((start, line - 1));
            }
            if line < end {
                self.hidden.push((line + 1, end));
            }
            self.hidden.sort_unstable();
            self.rows_moved();
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        // Otherwise the hiding header is the nearest foldable line above with a
        // block that spans `line`.
        let mut probe = line;
        while probe > 0 {
            probe -= 1;
            if self.is_folded(probe) && self.fold_end(probe) >= line {
                self.unfold(probe);
                return;
            }
        }
    }

    /// Rebuilds the row mapping if folding, wrapping, or the text changed since
    /// the last call.
    ///
    /// Leaves the three vectors empty when there is no mapping to build -- no
    /// wrap width and no collapsed block -- because then row `n` is line `n` and
    /// every reader below reads an empty vector as exactly that.
    /// Says that every line's rows may have moved.
    ///
    /// What a fold, a hidden run or a replaced text asks for; a text edit goes
    /// through `splice_lines` instead, which knows the lines it was in.
    fn rows_moved(&mut self) {
        self.rows_dirty = true;
        self.dirty_lines = None;
    }

    fn sync_rows(&mut self) {
        if !self.rows_dirty {
            return;
        }
        self.rows_dirty = false;
        // Nothing can have a row of its own to work out: no wrapping, no fold
        // collapsed and nothing hidden, so every line is one row and the map is
        // the empty one its readers already read as that.
        if self.wrap_cols == 0 && self.hidden.is_empty() && self.collapsed == 0 {
            self.rows.clear();
            self.row_of.clear();
            self.row_count.clear();
            self.dirty_lines = None;
            return;
        }
        if let Some((first, last)) = self.dirty_lines.take() {
            if self.rebuild_rows_from(first, last) {
                return;
            }
        }
        self.rebuild_rows();
    }

    /// Rebuilds the rows of the lines an edit touched, and shifts the rest.
    ///
    /// Answers false when the map cannot be narrowed: a collapsed fold or a
    /// hidden run makes a line's rows depend on the lines above it, because
    /// those are the lines a rebuild skips whole, and starting in the middle of
    /// such a document would give rows to lines that are not drawn at all.
    fn rebuild_rows_from(&mut self, first: usize, last: usize) -> bool {
        let lines = self.rope.len_lines();
        if self.collapsed != 0
            || !self.hidden.is_empty()
            || self.rows.is_empty()
            || self.row_of.len() != lines
            || self.row_count.len() != lines
            || lines == 0
        {
            return false;
        }
        let first = first.min(lines - 1);
        let last = last.min(lines - 1);
        if first > last {
            return false;
        }
        let start_row = self.row_of[first];
        if start_row == HIDDEN {
            return false;
        }
        let end_row = match self.row_of.get(last + 1) {
            Some(&HIDDEN) => return false,
            Some(&row) => row,
            None => self.rows.len(),
        };
        if end_row < start_row || end_row > self.rows.len() {
            return false;
        }
        // The rows of the touched lines, in a buffer that keeps its capacity.
        let mut fresh = std::mem::take(&mut self.rows_scratch);
        fresh.clear();
        let wrap = self.wrap_cols;
        for line in first..=last {
            let at = start_row + fresh.len();
            let count = self.wrap_breaks(line, wrap, &mut fresh);
            self.row_of[line] = at;
            self.row_count[line] = count as u16;
        }
        let added = fresh.len();
        let taken = end_row - start_row;
        self.rows.splice(start_row..end_row, fresh.drain(..));
        self.rows_scratch = fresh;
        if added != taken {
            // Every row after the ones that moved is at another index.
            let delta = added as isize - taken as isize;
            for row in &mut self.row_of[last + 1..] {
                if *row != HIDDEN {
                    *row = (*row as isize + delta) as usize;
                }
            }
        }
        self.dirty_lines = None;
        true
    }

    /// Rebuilds every line's rows, which is what a fold or a hidden run needs.
    fn rebuild_rows(&mut self) {
        self.dirty_lines = None;
        self.row_of.clear();
        self.row_count.clear();
        // The rows are built in a local buffer so the walk can read `self` --
        // the cache of breaks, the fold depth, the hidden runs -- while it
        // writes. Taking the vector out keeps its capacity, which is what makes
        // the rebuild allocation-free after the first one.
        let mut rows = std::mem::take(&mut self.rows);
        rows.clear();
        let lines = self.rope.len_lines();
        self.row_of.resize(lines, HIDDEN);
        self.row_count.resize(lines, 1);
        let wrap = self.wrap_cols;
        let mut line = 0;
        while line < lines {
            // A hidden run is skipped whole, before its first line is given a
            // row: the header of a folded block stays on screen, but a run the
            // reader hid is meant to be gone, first line and all.
            if let Some(end) = self.hidden_end(line) {
                line = end + 1;
                continue;
            }
            let segment_count = self.wrap_breaks(line, wrap, &mut rows);
            self.row_of[line] = rows.len() - segment_count;
            self.row_count[line] = segment_count as u16;
            if self.folded.get(line).copied().unwrap_or(false) {
                line = self.fold_end(line) + 1;
            } else {
                line += 1;
            }
        }
        self.rows = rows;
    }

    /// Appends the rows of `line` to `rows`, answering how many were added.
    ///
    /// Only a line longer than the width is read out of the rope, because only
    /// such a line has a break to find, and only such a line asks the cache. The
    /// breaks are kept from the last rebuild, so a keystroke re-runs the
    /// line-breaking pass over the line it touched and over no other: the walk
    /// itself is one array read and one push per line, and a line that fits
    /// costs nothing at all.
    ///
    /// The rows are pushed rather than returned because a `Vec<u32>` per line is
    /// an allocation per line, and a line that fits never needed one: that
    /// allocation, twice over per keystroke on a file of short lines, was half
    /// of what a wrapped keystroke cost.
    fn wrap_breaks(&mut self, line: usize, wrap: usize, rows: &mut Vec<(usize, u32, u16)>) -> usize {
        let len = self.line_len(line);
        if wrap == 0 || len <= wrap {
            rows.push((line, 0, 0));
            return 1;
        }
        let known = self
            .wrap_cache
            .get(&line)
            .is_some_and(|(cached, _)| *cached as usize == len);
        if !known {
            let last = self.rope.len_lines().saturating_sub(1);
            let text: String = self
                .rope
                .line(line.min(last))
                .chars()
                .take(len)
                .collect();
            let breaks = wrap_offsets(&text, wrap).into_boxed_slice();
            self.wrap_cache.insert(line, (len as u32, breaks));
        }
        let Some((_, breaks)) = self.wrap_cache.get(&line) else {
            rows.push((line, 0, 0));
            return 1;
        };
        // A line with more segments than a `u16` can name is cut there: the row
        // map names a segment, and the rows past the ceiling would be rows no
        // caller could ask for.
        let segments = breaks.len().min(u16::MAX as usize);
        for (segment, offset) in breaks.iter().take(segments).enumerate() {
            rows.push((line, *offset, segment as u16));
        }
        segments
    }

    /// The character range of `segment` within `line`, once wrapped.
    ///
    /// This is the row map read forwards: the very offsets the rows were built
    /// from, so a drawer, a click and Home and End all agree about where a
    /// segment begins and ends instead of each multiplying a column by the wrap
    /// width. The last segment of a line ends where the line does; a line with
    /// no row of its own -- nothing is wrapped, or the line is hidden -- is one
    /// segment covering all of it; a segment the line does not have is empty, at
    /// the line's end.
    pub fn segment_range(&mut self, line: usize, segment: u16) -> Range<usize> {
        self.sync_rows();
        let len = self.line_len(line);
        let count = self.segments_of_line(line);
        if segment >= count {
            return len..len;
        }
        let start = self
            .segment_offset(line, segment)
            .map_or(0, |at| at as usize)
            .min(len);
        let end = if segment + 1 < count {
            self.segment_offset(line, segment + 1)
                .map_or(len, |at| at as usize)
        } else {
            len
        };
        start..end.min(len).max(start)
    }

    /// The segment of `line` that `column` falls in, once wrapped.
    ///
    /// The inverse of [`Self::segment_range`], and the one place a column becomes
    /// a row: the caret's row, a click and Home and End read it rather than
    /// dividing the column by the wrap width, which is what keeps them on the
    /// character the drawer drew. Every column is in segment 0 when nothing is
    /// wrapped.
    pub fn segment_at(&mut self, line: usize, column: usize) -> u16 {
        self.sync_rows();
        let count = self.segments_of_line(line);
        let mut segment = 0u16;
        while segment + 1 < count {
            match self.segment_offset(line, segment + 1) {
                Some(offset) if (offset as usize) <= column => segment += 1,
                _ => break,
            }
        }
        segment
    }

    /// Where `segment` of `line` starts, or `None` when there is no such row.
    ///
    /// Reads the table [`Self::sync_rows`] built and nothing else, so the two
    /// readers above cannot disagree with the rows a drawer walks.
    fn segment_offset(&self, line: usize, segment: u16) -> Option<u32> {
        if self.rows.is_empty() {
            return (segment == 0).then_some(0);
        }
        let first = match self.row_of.get(line).copied()? {
            HIDDEN => return None,
            first => first,
        };
        let row = self.rows.get(first + segment as usize)?;
        // Past a line's last segment the next row belongs to the next line, so
        // the line and the segment are read back rather than trusted.
        (row.0 == line && row.2 == segment).then_some(row.1)
    }

    /// How many lines are visible, i.e. not inside a collapsed block.
    pub fn visible_line_count(&mut self) -> usize {
        self.sync_rows();
        if self.rows.is_empty() {
            return self.rope.len_lines();
        }
        self.rows.len()
    }

    /// The document line drawn at `row`.
    pub fn line_of_row(&mut self, row: usize) -> usize {
        self.sync_rows();
        if self.rows.is_empty() {
            return row.min(self.rope.len_lines().saturating_sub(1));
        }
        self.rows
            .get(row)
            .map(|r| r.0)
            .unwrap_or_else(|| self.rope.len_lines().saturating_sub(1))
    }

    /// The wrapped segment of the line drawn at `row`.
    pub fn segment_of_row(&mut self, row: usize) -> u16 {
        self.sync_rows();
        self.rows.get(row).map_or(0, |r| r.2)
    }

    /// How many rows `line` occupies once wrapped.
    pub fn segments_of_line(&mut self, line: usize) -> u16 {
        self.sync_rows();
        self.row_count.get(line).copied().unwrap_or(1).max(1)
    }

    /// The columns text is wrapped at, or 0 when wrapping is off.
    pub fn wrap_cols(&self) -> usize {
        self.wrap_cols
    }

    /// Whether this document wraps, or `None` when it has never chosen.
    ///
    /// Three answers, because "nobody said" is not "off": a document that has
    /// never chosen follows the preferences, and one that was switched off
    /// stays off when those change.
    pub fn wrap(&self) -> Option<bool> {
        self.wrap
    }

    /// Records this document's choice, returning whether it changed.
    ///
    /// The width is left alone: the pane stamps it on the next frame through
    /// [`Document::set_wrap`], and clearing it here would renumber every row
    /// twice for one keystroke.
    pub fn set_wrap_choice(&mut self, wrap: Option<bool>) -> bool {
        if self.wrap == wrap {
            return false;
        }
        self.wrap = wrap;
        self.rows_moved();
        true
    }

    /// Sets the wrap width in columns, or 0 to turn wrapping off.
    ///
    /// Returns whether anything changed, so the caller can skip a redraw.
    pub fn set_wrap(&mut self, cols: usize) -> bool {
        if self.wrap_cols == cols {
            return false;
        }
        self.wrap_cols = cols;
        // Every break in the cache was found for the old width, and a line's
        // breaks depend on it as much as on the text.
        self.wrap_cache.clear();
        self.rows_moved();
        true
    }

    /// The row `line` is drawn at, or `None` when it is hidden by a fold.
    pub fn row_of_line(&mut self, line: usize) -> Option<usize> {
        self.sync_rows();
        if self.row_of.is_empty() {
            return (line < self.rope.len_lines()).then_some(line);
        }
        match self.row_of.get(line).copied() {
            Some(HIDDEN) | None => None,
            Some(row) => Some(row),
        }
    }

    /// Whether `line` is inside a collapsed block.
    pub fn is_hidden(&mut self, line: usize) -> bool {
        self.row_of_line(line).is_none()
    }

    /// Whether `line` is inside a collapsed block, without rebuilding the row
    /// table first.
    ///
    /// `is_hidden` takes `&mut self` because it may have to rebuild the row table,
    /// which is what a caller that asks about an arbitrary line needs. A drawer
    /// has a shared borrow and has already asked once -- the frame syncs the table
    /// before it draws -- so this reads what is there. It is `false` when neither
    /// wrapping nor folding is on, which is the state the table is left in.
    pub fn is_hidden_now(&self, line: usize) -> bool {
        if self.row_of.is_empty() {
            return false;
        }
        matches!(self.row_of.get(line), Some(&HIDDEN))
    }

    /// The marker mask of `line`.
    pub fn marker(&self, line: usize) -> Marker {
        self.markers.get(line).copied().unwrap_or(0)
    }

    /// Sets the marker mask of `line`.
    pub fn set_marker(&mut self, line: usize, marker: Marker) {
        if let Some(slot) = self.markers.get_mut(line) {
            *slot = marker;
        }
    }

    /// Every line's marker, in order.
    ///
    /// A copy: the markers live in blocks, and the caller that wants them all is
    /// the session writer, which walks every line once.
    pub fn markers(&self) -> Vec<Marker> {
        self.markers.to_vec()
    }

    // ---- bookmarks -------------------------------------------------------

    /// Whether `line` carries a bookmark.
    pub fn is_bookmarked(&self, line: usize) -> bool {
        self.marker(line) & BOOKMARK != 0
    }

    /// Adds or removes the bookmark on `line`, returning its new state.
    pub fn toggle_bookmark(&mut self, line: usize) -> bool {
        if line >= self.markers.len() {
            return false;
        }
        self.markers[line] ^= BOOKMARK;
        self.remark();
        self.markers[line] & BOOKMARK != 0
    }

    /// Removes every bookmark.
    pub fn clear_bookmarks(&mut self) {
        for marker in &mut self.markers {
            *marker &= !BOOKMARK;
        }
        self.remark();
    }

    /// How many lines are bookmarked.
    pub fn bookmark_count(&self) -> usize {
        self.markers.iter().filter(|m| **m & BOOKMARK != 0).count()
    }

    /// The first bookmarked line after `from`, wrapping to the top.
    ///
    /// Wrapping is what makes `F2` useful at the end of a file: the next
    /// bookmark is always somewhere, so the key never does nothing.
    pub fn next_bookmark(&self, from: usize) -> Option<usize> {
        let n = self.markers.len();
        if n == 0 {
            return None;
        }
        let start = (from + 1).min(n);
        (start..n)
            .chain(0..start)
            .find(|&line| self.markers[line] & BOOKMARK != 0)
    }

    /// The last bookmarked line before `from`, wrapping to the bottom.
    pub fn prev_bookmark(&self, from: usize) -> Option<usize> {
        let n = self.markers.len();
        if n == 0 {
            return None;
        }
        let start = from.min(n);
        (0..start)
            .rev()
            .chain((start..n).rev())
            .find(|&line| self.markers[line] & BOOKMARK != 0)
    }

    /// The lexer state at the start of `line`, as an opaque byte.
    ///
    /// Stored per line so it shifts with the text on every edit, which is what
    /// lets the highlighter resume from an edited line instead of the top of the
    /// file.
    pub fn lex_state(&self, line: usize) -> u8 {
        self.lex_states.get(line).copied().unwrap_or(0)
    }

    /// Records the lexer state at the start of `line`.
    pub fn set_lex_state(&mut self, line: usize, state: u8) {
        if let Some(slot) = self.lex_states.get_mut(line) {
            *slot = state;
        }
    }

    // ---- metadata -------------------------------------------------------

    /// The line-ending mode used when saving.
    pub fn eol(&self) -> EolMode {
        self.eol
    }

    /// Changes the line-ending mode used when saving.
    pub fn set_eol(&mut self, eol: EolMode) {
        if self.eol != eol {
            self.eol = eol;
            self.dirty = true;
        }
    }

    /// The encoding used when saving.
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// Changes the encoding used when saving.
    pub fn set_encoding(&mut self, encoding: Encoding) {
        if self.encoding != encoding {
            self.encoding = encoding;
            self.dirty = true;
        }
    }

    /// The file this document was loaded from or saved to.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Points the document at a different file without touching either one.
    ///
    /// Used by Rename, where the file has already been moved on disk and the
    /// document has to follow it. The stamp is re-read from the new path so the
    /// change monitor does not immediately report the file as modified: the
    /// bytes did not change, only the name.
    pub fn set_path(&mut self, path: &Path) {
        self.path = Some(path.to_path_buf());
        self.stamp = FileStamp::of(path);
    }

    /// Whether the file on disk has changed since it was last read or written.
    ///
    /// An untitled buffer has no file, so it never reports a change. A file that
    /// has been deleted reports one: `FileStamp::of` returns `None`, which is
    /// unequal to any recorded stamp.
    pub fn disk_changed(&self) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        FileStamp::of(path) != self.stamp
    }

    /// What to do about the file on disk.
    ///
    /// A dirty buffer always wins: the change is reported, never applied.
    pub fn disk_change(&self) -> DiskChange {
        if !self.disk_changed() {
            return DiskChange::None;
        }
        if self.dirty {
            DiskChange::Conflict
        } else {
            DiskChange::Reload
        }
    }

    /// Whether the file changed underneath a buffer with unsaved edits.
    pub fn has_disk_conflict(&self) -> bool {
        self.disk_conflict
    }

    /// Records that the file changed while the buffer was dirty, without
    /// touching the text.
    ///
    /// The stamp is advanced so the same change is not reported again on the
    /// next poll: a warning that repeats every second is a warning nobody reads.
    /// A second, later change still reports.
    pub fn note_disk_conflict(&mut self) {
        self.disk_conflict = true;
        self.stamp = self.path.as_deref().and_then(FileStamp::of);
    }

    /// Re-reads the file, discarding unsaved changes.
    ///
    /// The path, the read-only guard, and the caret survive; the text, the
    /// styling, and the dirty flag do not. Returns an error when the file cannot
    /// be read, in which case the buffer is left exactly as it was.
    pub fn reload(&mut self) -> std::io::Result<()> {
        let path = self.path.clone().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "document has no path")
        })?;
        let bytes = std::fs::read(&path)?;
        // The same answer the file got when it was opened, so a reload does not
        // quietly re-decode a `.nfo` as Windows-1252.
        let encoding = Encoding::detect_with(&bytes, crate::lang::encoding_for_path(&path));
        self.adopt(&path, &bytes, encoding);
        Ok(())
    }

    /// Re-reads the file, decoding it as `encoding` rather than guessing.
    ///
    /// This is what the Encoding menu's top half does: the bytes on disk are
    /// unchanged and the same bytes are read again under a different assumption.
    /// It is the only way to recover a file whose encoding was guessed wrong,
    /// which is the whole reason the menu exists.
    pub fn reload_as(&mut self, encoding: Encoding) -> std::io::Result<()> {
        let path = self.path.clone().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "document has no path")
        })?;
        let bytes = std::fs::read(&path)?;
        self.adopt(&path, &bytes, encoding);
        Ok(())
    }

    /// Replaces the text with `bytes` decoded as `encoding`, and forgets the
    /// unsaved state.
    ///
    /// The one place that knows what a reload does to a document, so `reload`
    /// and `reload_as` cannot drift apart on which fields survive.
    fn adopt(&mut self, path: &Path, bytes: &[u8], encoding: Encoding) {
        let decoded = encoding.decode(bytes);
        let (text, eol) = EolMode::normalise(&decoded);
        self.set_text(&text);
        self.eol = eol;
        self.encoding = encoding;
        self.dirty = false;
        self.disk_conflict = false;
        self.stamp = FileStamp::of(path);
    }

    /// The document's display name: the file name, or `new` for untitled buffers.
    pub fn display_name(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string()),
            None => "new".to_string(),
        }
    }

    /// Whether the document has unsaved changes.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Sets or clears the unsaved marker without touching the text.
    ///
    /// The second view on a cloned document needs this: the two views hold the
    /// same text, so a save through either one clears the marker on both, and an
    /// edit through either one raises it on both. `touch` cannot serve, because
    /// it also counts as a change and would make the frame repaint for a flag.
    pub fn set_dirty(&mut self, dirty: bool) {
        self.dirty = dirty;
    }

    /// A counter that changes whenever the document's text or styling does.
    ///
    /// The view uses it to skip revalidating every visible line on frames where
    /// nothing could have changed, which is most of them.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// This document's process-unique id.
    ///
    /// A cache that holds shaped lines has to know when the document under it
    /// changed. `(id, revision)` is that answer: the id changes when the tab
    /// does, the revision when the text does.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Marks the document as changed.
    fn touch(&mut self) {
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Records a change that is not an edit of the text: the markers moved, the
    /// file did not.
    ///
    /// A bookmark is the reader's mark on a view, not something that would be
    /// written by a save, so it bumps the revision -- which is what a view
    /// watches to know it has something to redraw -- and leaves the document
    /// clean. Marking a file modified because a line was bookmarked would put an
    /// asterisk on a file whose bytes are what they were.
    fn remark(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// True if `line`'s text is exactly `text`, without allocating.
    pub fn line_matches(&self, line: usize, text: &str) -> bool {
        self.rope
            .slice(self.line_range(line))
            .chars()
            .eq(text.chars())
    }

    /// Clears the dirty flag.
    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    /// Whether edits are refused.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Turns the edit guard on or off. Not an edit, so it does not dirty the
    /// buffer.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }
}

// ---- wrapping --------------------------------------------------------------

/// Where the rows of `text` start, as character offsets, once wrapped to
/// `width` columns.
///
/// Greedy, and at a break opportunity rather than at a column: a row ends at
/// the last place the Unicode line-breaking algorithm allows a break at or
/// before the width (UAX #14, through `unicode-linebreak`). That is what keeps
/// a Latin word whole across a break, what offers the hyphen of a compound as
/// a place to break, and what lets a Chinese or Japanese line -- written
/// without spaces -- break between characters rather than mid-glyph. A no-break
/// space is a place the algorithm refuses, which is the promise the character
/// makes to the writer who typed it.
///
/// Two rules on top of the algorithm, both about a row that would otherwise be
/// wrong:
///
/// - A run with no opportunity in it is cut exactly at the width. A single word
///   longer than the pane, a URL in a comment: there is no break to find, and a
///   row that overflowed the pane would hide its own text.
/// - The whitespace a break consumes stays on the row it ends, so a row may
///   hold a trailing space. The alternative is a row that begins with the space
///   the last one ended at, which is a row whose first column is blank for no
///   reason the reader can see. The caret's Home and End subtract it.
///
/// Offsets are characters, not bytes, because a column in this editor is one
/// character. The first is always 0 and they strictly increase, so consecutive
/// pairs can be read as ranges.
pub fn wrap_offsets(text: &str, width: usize) -> Vec<u32> {
    let width = width.max(1);
    let len = text.chars().count();
    let mut starts = vec![0u32];
    if len <= width {
        return starts;
    }
    // The opportunities, once, as character offsets. UAX #14 reports the byte
    // offset of the character after the break, and the sum of the steps is one
    // pass over the line rather than a count from the start for each one.
    let mut opportunities: Vec<u32> = Vec::new();
    let (mut byte, mut chars) = (0usize, 0usize);
    for (at, _) in linebreaks(text) {
        chars += text[byte..at].chars().count();
        byte = at;
        // A break before the first character or after the last one is not a
        // row start: the first is where the line already begins and the second
        // is where it ends.
        if chars > 0 && chars < len {
            opportunities.push(chars as u32);
        }
    }
    let (mut start, mut next) = (0usize, 0usize);
    while start + width < len {
        let limit = start + width;
        // The opportunities before this row's start were consumed by an earlier
        // row, and both lists ascend, so the cursor only ever moves forward.
        while next < opportunities.len() && opportunities[next] as usize <= start {
            next += 1;
        }
        // The furthest opportunity at or before the limit; the width itself
        // when the row holds no opportunity at all.
        let mut end = limit;
        while next < opportunities.len() && opportunities[next] as usize <= limit {
            end = opportunities[next] as usize;
            next += 1;
        }
        starts.push(end as u32);
        start = end;
    }
    starts
}


// ---- loading ---------------------------------------------------------------

/// Builds a rope from `path`, one bite of the file at a time.
fn stream(path: &Path, read: Option<&AtomicU64>) -> std::io::Result<(Rope, Encoding, EolMode)> {
    use std::io::Read;

    const BITE: usize = 64 * 1024;
    let file = std::fs::File::open(path)?;
    let mut reader = std::io::BufReader::with_capacity(BITE, file);
    let mut raw = vec![0u8; BITE];
    let mut loader = Loader::new();
    loop {
        let got = reader.read(&mut raw)?;
        if got == 0 {
            break;
        }
        loader.feed(&raw[..got], false)?;
        if let Some(read) = read {
            read.fetch_add(got as u64, Ordering::Relaxed);
        }
    }
    loader.feed(&[], true)?;
    loader.finish()
}

/// Reads a whole file into memory, counting what arrives.
///
/// `std::fs::read` would be one line, but it is one `read_to_end`: a caller
/// watching a progress line would see it stand still until the file was in.
/// The chunked version costs a loop and nothing else.
fn read_whole(path: &Path, read: Option<&AtomicU64>) -> std::io::Result<Vec<u8>> {
    use std::io::Read;

    const BITE: usize = 1024 * 1024;
    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(file.metadata()?.len() as usize);
    let mut raw = vec![0u8; BITE];
    loop {
        let got = file.read(&mut raw)?;
        if got == 0 {
            break;
        }
        bytes.extend_from_slice(&raw[..got]);
        if let Some(read) = read {
            read.fetch_add(got as u64, Ordering::Relaxed);
        }
    }
    Ok(bytes)
}

/// Reads a file into a rope, folding its line terminators on the way in.
///
/// The document keeps `\n` terminators and UTF-8 text, so a UTF-8 BOM has to go
/// and every carriage return has to become a newline. Doing that to a whole-file
/// `String` means holding the file, then the normalised copy, then the rope's
/// own copy; this holds 64 KiB of file, counts the terminators as they pass, and
/// grows the rope behind them.
///
/// Anything that is not UTF-8 -- a UTF-16 file, a code page, a binary -- is
/// refused here rather than guessed at, and `Document::from_file` re-reads it
/// the old way, because telling those apart means looking at every byte at once.
/// A UTF-16 file with no mark is refused for being the shape of one: its bytes
/// are valid UTF-8, which is why the check exists at all.
struct Loader {
    builder: RopeBuilder,
    /// The bytes of this bite, with the tail of the last one in front of them.
    text: Vec<u8>,
    /// At most three bytes of a character split across two bites.
    tail: Vec<u8>,
    /// The first three bytes of the file, which are a BOM or are not.
    head: Vec<u8>,
    head_done: bool,
    bom: bool,
    /// A `\r` at the very end of a bite, waiting to see whether a `\n` follows.
    pending_cr: bool,
    /// The first pages of the file, kept only to ask whether they are the shape
    /// of UTF-16 with no mark.
    sniff: Vec<u8>,
    /// Whether that question has been answered, so a large file is counted once
    /// rather than once per bite.
    shape_done: bool,
    lf: usize,
    crlf: usize,
    cr: usize,
}

impl Loader {
    fn new() -> Self {
        Self {
            builder: RopeBuilder::new(),
            text: Vec::with_capacity(64 * 1024 + 4),
            tail: Vec::new(),
            head: Vec::new(),
            head_done: false,
            bom: false,
            pending_cr: false,
            sniff: Vec::new(),
            shape_done: false,
            lf: 0,
            crlf: 0,
            cr: 0,
        }
    }

    /// Feeds one bite of the file; `at_end` says it is the last one.
    fn feed(&mut self, bytes: &[u8], at_end: bool) -> std::io::Result<()> {
        let mut bytes = bytes;
        if !self.head_done {
            let want = 3 - self.head.len();
            let take = want.min(bytes.len());
            self.head.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.head.len() < 3 && !at_end {
                return Ok(());
            }
            self.head_done = true;
            self.bom = self.head == [0xEF, 0xBB, 0xBF];
            if !self.bom {
                let head = std::mem::take(&mut self.head);
                self.filter(&head, at_end)?;
            }
        }
        // A UTF-16 file of ASCII text is valid UTF-8 -- a NUL is a character --
        // so the streaming reader would otherwise build a rope with a hole
        // between every letter and never ask `Encoding::detect`. The shape is
        // the same one `detect` reads, over the same window, and a file that has
        // it is refused here so that `from_file` re-reads it whole and decodes
        // it properly.
        if !self.shape_done {
            let room = Encoding::UTF16_SNIFF.saturating_sub(self.sniff.len());
            let take = room.min(bytes.len());
            self.sniff.extend_from_slice(&bytes[..take]);
            if self.sniff.len() >= Encoding::UTF16_SNIFF || at_end {
                self.shape_done = true;
                if Encoding::utf16_shape(&self.sniff).is_some() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "UTF-16 without a byte-order mark",
                    ));
                }
            }
        }
        self.filter(bytes, at_end)
    }

    /// Folds the terminators in `bytes` and hands the result to the rope.
    fn filter(&mut self, bytes: &[u8], at_end: bool) -> std::io::Result<()> {
        let mut bytes = bytes;
        self.text.clear();
        self.text.append(&mut self.tail);
        if self.pending_cr {
            match bytes.first() {
                Some(&b'\n') => {
                    self.crlf += 1;
                    self.pending_cr = false;
                    bytes = &bytes[1..];
                }
                Some(_) => {
                    self.cr += 1;
                    self.pending_cr = false;
                }
                None if at_end => {
                    self.cr += 1;
                    self.pending_cr = false;
                }
                None => {}
            }
            if !self.pending_cr {
                self.text.push(b'\n');
            }
        }
        let mut index = 0;
        while index < bytes.len() {
            let byte = bytes[index];
            if byte == b'\r' {
                if index + 1 == bytes.len() && !at_end {
                    // The newline may be the first byte of the next bite.
                    self.pending_cr = true;
                    index += 1;
                    continue;
                }
                if bytes.get(index + 1) == Some(&b'\n') {
                    self.crlf += 1;
                    index += 1;
                } else {
                    self.cr += 1;
                }
                self.text.push(b'\n');
                index += 1;
                continue;
            }
            if byte == b'\n' {
                self.lf += 1;
            }
            self.text.push(byte);
            index += 1;
        }
        self.append()
    }

    /// Checks what was filtered is UTF-8, and grows the rope by it.
    ///
    /// A character split across two bites stays in `tail` until the rest of it
    /// arrives; a byte that is not UTF-8 at all ends the load, and the caller
    /// falls back to reading the file whole.
    fn append(&mut self) -> std::io::Result<()> {
        match std::str::from_utf8(&self.text) {
            Ok(text) => self.builder.append(text),
            Err(error) => {
                let valid = error.valid_up_to();
                if valid > 0 {
                    let text = std::str::from_utf8(&self.text[..valid])
                        .expect("from_utf8 said this prefix is valid");
                    self.builder.append(text);
                }
                match error.error_len() {
                    Some(_) => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "not UTF-8",
                        ))
                    }
                    None => {
                        self.tail.clear();
                        self.tail.extend_from_slice(&self.text[valid..]);
                    }
                }
            }
        }
        self.text.clear();
        Ok(())
    }

    /// The rope, once every bite has been fed.
    fn finish(self) -> std::io::Result<(Rope, Encoding, EolMode)> {
        if !self.tail.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "not UTF-8",
            ));
        }
        let encoding = if self.bom {
            Encoding::Utf8Bom
        } else {
            Encoding::Utf8
        };
        let eol = EolMode::from_counts(self.crlf, self.lf, self.cr);
        Ok((self.builder.finish(), encoding, eol))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_documents_have_different_ids() {
        let a = Document::from_text("one");
        let b = Document::from_text("two");
        assert_ne!(a.id(), b.id());
    }

    #[test]
    fn a_block_of_lines_comes_back_as_the_text_those_lines_hold() {
        // What the folder's walk reads instead of asking the rope for one line at
        // a time: the text of a run of lines, terminators and all.
        let doc = Document::from_text("a\nb\nc\n");
        let mut out = String::new();
        doc.copy_lines(1, 3, &mut out);
        assert_eq!(out, "b\nc\n");
        // Past the end is the rest of the document, not a panic.
        doc.copy_lines(2, 99, &mut out);
        assert_eq!(out, "c\n");
        doc.copy_lines(0, 1, &mut out);
        assert_eq!(out, "a\n");
        // A run with nothing in it empties the buffer rather than leaving the
        // text of the last block behind it.
        doc.copy_lines(3, 1, &mut out);
        assert_eq!(out, "");
        // An empty document is one empty line, and copying it adds nothing.
        let empty = Document::new();
        empty.copy_lines(0, 1, &mut out);
        assert_eq!(out, "");
    }

    #[test]
    fn a_documents_id_survives_an_edit() {
        // The id names the buffer, not its contents: a cache keyed on
        // `(id, revision)` must not throw its lines away because the text
        // changed, only because the tab did.
        let mut doc = Document::from_text("one");
        let id = doc.id();
        doc.insert(0, "x");
        assert_eq!(doc.id(), id);
        assert_ne!(doc.revision(), 0);
    }

    #[test]
    fn a_clone_keeps_the_id() {
        // A clone is the same buffer, so a cache built for one is valid for the
        // other. Diverging edits bump the revision, which is what invalidates.
        let doc = Document::from_text("one");
        assert_eq!(doc.clone().id(), doc.id());
    }

    #[test]
    fn word_at_finds_the_whole_word() {
        let doc = Document::from_text("let value = compute(1);");
        // Caret inside `value`.
        assert_eq!(doc.word_at(6, &WordChars::default()).as_deref(), Some("value"));
        // Caret on the first and last character of the word.
        assert_eq!(doc.word_at(4, &WordChars::default()).as_deref(), Some("value"));
        assert_eq!(doc.word_at(8, &WordChars::default()).as_deref(), Some("value"));
    }

    #[test]
    fn word_at_stops_at_punctuation() {
        let doc = Document::from_text("foo.bar");
        assert_eq!(doc.word_at(5, &WordChars::default()).as_deref(), Some("bar"));
        assert_eq!(doc.word_at(0, &WordChars::default()).as_deref(), Some("foo"));
    }

    #[test]
    fn word_at_on_punctuation_is_none() {
        let doc = Document::from_text("foo.bar");
        assert_eq!(doc.word_at(3, &WordChars::default()), None);
    }

    #[test]
    fn word_at_past_the_end_is_none() {
        let doc = Document::from_text("abc");
        assert_eq!(doc.word_at(99, &WordChars::default()), None);
    }

    #[test]
    fn word_at_keeps_underscores_and_digits() {
        let doc = Document::from_text("let _x1 = 2;");
        assert_eq!(doc.word_at(5, &WordChars::default()).as_deref(), Some("_x1"));
    }

    #[test]
    fn word_at_handles_non_ascii() {
        let doc = Document::from_text("let caf\u{e9} = 1;");
        assert_eq!(doc.word_at(5, &WordChars::default()).as_deref(), Some("caf\u{e9}"));
    }

    #[test]
    fn empty_document_has_one_line() {
        let doc = Document::new();
        assert_eq!(doc.len_lines(), 1);
        assert_eq!(doc.len_chars(), 0);
        assert_eq!(doc.line(0), "");
    }

    #[test]
    fn trailing_newline_adds_an_empty_line() {
        let doc = Document::from_text("a\nb\n");
        assert_eq!(doc.len_lines(), 3);
        assert_eq!(doc.line(0), "a");
        assert_eq!(doc.line(1), "b");
        assert_eq!(doc.line(2), "");
    }

    #[test]
    fn line_ranges_exclude_terminators() {
        let doc = Document::from_text("ab\ncde\nf");
        assert_eq!(doc.line_range(0), 0..2);
        assert_eq!(doc.line_range(1), 3..6);
        assert_eq!(doc.line_range(2), 7..8);
        assert_eq!(doc.line_len(1), 3);
    }

    #[test]
    fn insert_within_a_line_keeps_line_count() {
        let mut doc = Document::from_text("ac");
        doc.insert(1, "b");
        assert_eq!(doc.text(), "abc");
        assert_eq!(doc.len_lines(), 1);
        assert_eq!(doc.styles().len(), 3);
    }

    /// The store's invariant, line by line: every line is styled for its own
    /// characters and no terminator, and the lines together are the document.
    fn styles_match_lines(doc: &Document) {
        assert_eq!(doc.line_styles(doc.len_lines().saturating_sub(1)).len(),
            doc.line_len(doc.len_lines().saturating_sub(1)),
            "the last line's styles are its own");
        let mut total = 0;
        for line in 0..doc.len_lines() {
            assert_eq!(
                doc.line_styles(line).len(),
                doc.line_len(line),
                "line {line} is styled for its own characters"
            );
            total += doc.line_styles(line).len();
        }
        assert_eq!(total, doc.styles().len(), "the whole array is the lines");
    }

    #[test]
    fn an_edit_keeps_the_styles_either_side_of_it() {
        // The store is per line, so an edit rebuilds the lines it lands on. What
        // it must not lose is the colour of the text it did not touch: the head
        // stays where it was, the tail moves with the text it belongs to, and
        // the inserted characters are unstyled until the lexer comes.
        let mut doc = Document::from_text("abcdef");
        for (i, style) in (0..6).map(|i| (i, 10 + i as u8)) {
            doc.set_style_at(i, style);
        }
        doc.insert(3, "X");
        assert_eq!(doc.text(), "abcXdef");
        assert_eq!(doc.styles(), vec![10, 11, 12, 0, 13, 14, 15]);
        // A newline in the middle: the head keeps line one, the tail keeps line
        // two, and each line is styled for its own characters.
        doc.insert(4, "\n");
        assert_eq!(doc.text(), "abcX\ndef");
        assert_eq!(doc.line_styles(0), &[10, 11, 12, 0]);
        assert_eq!(doc.line_styles(1), &[13, 14, 15]);
        styles_match_lines(&doc);
        // Removing across the join: the head of the first line and the tail of
        // the last survive, and only what is between them goes.
        doc.remove(2..6);
        assert_eq!(doc.text(), "abef");
        assert_eq!(doc.styles(), vec![10, 11, 14, 15]);
        styles_match_lines(&doc);
    }

    #[test]
    fn a_line_is_styled_without_touching_its_neighbours() {
        let mut doc = Document::from_text("one\ntwo\nthree");
        doc.set_line_styles(1, &[7, 8, 9]);
        assert_eq!(doc.line_styles(0), &[0, 0, 0]);
        assert_eq!(doc.line_styles(1), &[7, 8, 9]);
        assert_eq!(doc.line_styles(2), &[0, 0, 0, 0, 0]);
        // A lexer that is off by one writes what it has and leaves the rest: the
        // line's length is the line's, not the caller's.
        doc.set_line_styles(1, &[1, 2, 3, 4, 5]);
        assert_eq!(doc.line_styles(1), &[1, 2, 3]);
        let revision = doc.revision();
        doc.set_line_styles(1, &[1, 2, 3]);
        assert_eq!(doc.revision(), revision, "the same styles are not a change");
    }

    #[test]
    fn a_style_range_covers_the_lines_it_spans() {
        let mut doc = Document::from_text("aab\nbbb\nbaa");
        doc.set_style_range(1..9, 4);
        assert_eq!(doc.line_styles(0), &[0, 4, 4]);
        assert_eq!(doc.line_styles(1), &[4, 4, 4]);
        assert_eq!(doc.line_styles(2), &[4, 0, 0]);
        assert_eq!(doc.style_at(1), 4);
        assert_eq!(doc.style_at(9), 0);
        styles_match_lines(&doc);
    }

    #[test]
    fn insert_newline_splits_a_line() {
        let mut doc = Document::from_text("ab");
        doc.insert(1, "\n");
        assert_eq!(doc.text(), "a\nb");
        assert_eq!(doc.len_lines(), 2);
        assert_eq!(doc.fold_levels().len(), 2);
        assert_eq!(doc.markers().len(), 2);
        // One style byte per character, and a terminator is not a character: the
        // two lines hold "a" and "b".
        assert_eq!(doc.styles().len(), 2);
        styles_match_lines(&doc);
    }

    #[test]
    fn insert_multiple_newlines_grows_arrays() {
        let mut doc = Document::from_text("ab");
        doc.insert(1, "\n\n\n");
        assert_eq!(doc.len_lines(), 4);
        assert_eq!(doc.fold_levels().len(), 4);
        assert_eq!(doc.styles().len(), 2);
        styles_match_lines(&doc);
    }

    #[test]
    fn remove_within_a_line_keeps_line_count() {
        let mut doc = Document::from_text("abc");
        doc.remove(1..2);
        assert_eq!(doc.text(), "ac");
        assert_eq!(doc.len_lines(), 1);
        assert_eq!(doc.styles().len(), 2);
    }

    #[test]
    fn remove_newline_joins_lines() {
        let mut doc = Document::from_text("a\nb\nc");
        doc.remove(1..2);
        assert_eq!(doc.text(), "ab\nc");
        assert_eq!(doc.len_lines(), 2);
        assert_eq!(doc.fold_levels().len(), 2);
    }

    #[test]
    fn remove_across_lines_collapses_arrays() {
        let mut doc = Document::from_text("aaa\nbbb\nccc\nddd");
        doc.remove(2..9);
        assert_eq!(doc.text(), "aacc\nddd");
        assert_eq!(doc.len_lines(), 2);
        assert_eq!(doc.styles().len(), 7);
        styles_match_lines(&doc);
    }

    #[test]
    fn remove_everything_leaves_one_line() {
        let mut doc = Document::from_text("a\nb\nc\n");
        doc.remove(0..doc.len_chars());
        assert_eq!(doc.len_lines(), 1);
        assert_eq!(doc.styles().len(), 0);
        assert_eq!(doc.text(), "");
    }

    #[test]
    fn replace_spanning_lines() {
        let mut doc = Document::from_text("one\ntwo\nthree");
        doc.replace(2..7, "X\nY");
        assert_eq!(doc.text(), "onX\nY\nthree");
        styles_match_lines(&doc);
    }

    #[test]
    fn arrays_stay_in_sync_through_random_edits() {
        let mut doc = Document::from_text("alpha\nbeta\ngamma\ndelta");
        let edits: &[(usize, &str)] =
            &[(0, "X"), (3, "\n\n"), (10, "Y"), (1, "\n"), (0, "Z\nW\nV")];
        for &(at, text) in edits {
            let at = at.min(doc.len_chars());
            doc.insert(at, text);
            styles_match_lines(&doc);
            assert_eq!(doc.fold_levels().len(), doc.len_lines());
            assert_eq!(doc.markers().len(), doc.len_lines());
        }
        for _ in 0..5 {
            if doc.len_chars() > 2 {
                doc.remove(0..2);
            }
            styles_match_lines(&doc);
        }
    }

    #[test]
    fn text_upto_takes_a_prefix_and_never_more() {
        let doc = Document::from_text("hello\nworld");
        assert_eq!(doc.text_upto(5), "hello");
        assert_eq!(doc.text_upto(100), "hello\nworld");
        // Characters, not bytes: a two-byte character is one character.
        let doc = Document::from_text("héllo");
        assert_eq!(doc.text_upto(2), "hé");
    }

    #[test]
    fn styles_are_per_character() {
        let mut doc = Document::from_text("abc\ndef");
        doc.set_style_at(1, 7);
        assert_eq!(doc.style_at(0), STYLE_DEFAULT);
        assert_eq!(doc.style_at(1), 7);
        assert_eq!(doc.style_at(2), STYLE_DEFAULT);
        assert_eq!(doc.style_at(4), STYLE_DEFAULT);
    }

    #[test]
    fn style_ranges_apply_to_characters() {
        let mut doc = Document::from_text("abcdef");
        doc.set_style_range(1..4, 3);
        assert_eq!(doc.styles(), &[0, 3, 3, 3, 0, 0]);
    }

    #[test]
    fn the_wrap_choice_belongs_to_the_document_and_starts_unmade() {
        // Three states, because "nobody said" is not "off": a document that has
        // never chosen follows the preferences, and one switched off stays off
        // when those change. The width is the pane's, so it is a second field.
        let mut doc = Document::from_text("abcdefghij\nxy");
        assert_eq!(doc.wrap(), None, "a new document chose for itself");
        assert_eq!(doc.wrap_cols(), 0);
        assert!(doc.set_wrap_choice(Some(true)));
        assert_eq!(doc.wrap(), Some(true));
        // The choice alone reflows nothing: the pane stamps the width.
        assert_eq!(doc.wrap_cols(), 0);
        assert!(doc.set_wrap(4));
        assert_eq!(doc.segments_of_line(0), 3);
        // A second document is untouched by the first's choice.
        let mut other = Document::from_text("abcdefghij\nxy");
        assert_eq!(other.wrap(), None);
        other.set_wrap_choice(Some(false));
        assert_eq!(other.wrap(), Some(false));
        // Saying the same thing twice is not a change, and neither is saying
        // nothing about a document that has already said nothing.
        assert!(!other.set_wrap_choice(Some(false)));
        // Back to "nobody said" is a change from a made one.
        assert!(other.set_wrap_choice(None));
        assert_eq!(other.wrap(), None);
    }

    #[test]
    fn wrapping_splits_a_long_line_into_rows() {
        let mut doc = Document::from_text("abcdefghij\nxy");
        assert_eq!(doc.visible_line_count(), 2);
        assert!(doc.set_wrap(4));
        // 10 characters at 4 columns is 3 rows, plus the short second line.
        assert_eq!(doc.visible_line_count(), 4);
        assert_eq!(doc.segments_of_line(0), 3);
        assert_eq!(doc.segments_of_line(1), 1);
        assert_eq!(doc.row_of_line(0), Some(0));
        assert_eq!(doc.row_of_line(1), Some(3));
        assert_eq!(doc.line_of_row(0), 0);
        assert_eq!(doc.segment_of_row(0), 0);
        assert_eq!(doc.line_of_row(2), 0);
        assert_eq!(doc.segment_of_row(2), 2);
        assert_eq!(doc.line_of_row(3), 1);
        assert_eq!(doc.segment_of_row(3), 0);
    }

    #[test]
    fn an_empty_line_still_occupies_one_row() {
        let mut doc = Document::from_text("\n\n");
        doc.set_wrap(4);
        assert_eq!(doc.segments_of_line(0), 1);
        assert_eq!(doc.visible_line_count(), 3);
    }

    #[test]
    fn a_sentence_breaks_at_a_space_rather_than_at_the_limit() {
        // The whole entry: at eleven columns this line is cut mid-word if the
        // break is a division. It is not -- the last space before the limit ends
        // the row, and that space stays on the row it ends so the next one
        // starts with a word.
        let mut doc = Document::from_text("the quick brown fox jumps");
        assert!(doc.set_wrap(11));
        assert_eq!(doc.segments_of_line(0), 3);
        assert_eq!(doc.segment_range(0, 0), 0..10, "\"the quick \"");
        assert_eq!(doc.segment_range(0, 1), 10..20, "\"brown fox \"");
        assert_eq!(doc.segment_range(0, 2), 20..25, "\"jumps\"");
        let first = doc.line(0)[doc.segment_range(0, 0)].to_string();
        assert_eq!(first, "the quick ");
        assert!(first.ends_with(' '), "the break consumed a space, not a letter");
    }

    #[test]
    fn a_word_longer_than_the_width_is_cut_at_the_width() {
        // Thirty characters and not one space: there is no break to find, so
        // every row is as wide as the pane. A row that overflowed would hide its
        // own text, and a word that fits nowhere has to be cut somewhere.
        let mut doc = Document::from_text("abcdefghijklmnopqrstuvwxyz0123");
        assert!(doc.set_wrap(10));
        assert_eq!(doc.segments_of_line(0), 3);
        assert_eq!(doc.segment_range(0, 0), 0..10);
        assert_eq!(doc.segment_range(0, 2), 20..30);
        let mut doc = Document::from_text("abcdefghijklmnopqrstuvwxyz0123");
        doc.set_wrap(8);
        assert_eq!(doc.segments_of_line(0), 4);
        assert_eq!(doc.segment_range(0, 3), 24..30, "the remainder is short");
        // A segment the line does not have is empty rather than the whole line.
        assert_eq!(doc.segment_range(0, 4), 30..30);
    }

    #[test]
    fn a_cjk_line_breaks_between_characters() {
        // Chinese and Japanese are written without spaces, so the fallback is
        // the rule: a row is as wide as the pane, and every character is on one
        // row and no character twice. The second row is one shorter than the
        // width because it may not begin with the closing mark: UAX #14 forbids
        // a break before a full stop, which is the rule a Japanese typesetter
        // keeps and the reason a column count is not an answer.
        let text = "\u{65e5}\u{672c}\u{8a9e}\u{306e}\u{30c6}\u{30ad}\u{30b9}\u{30c8}\u{3067}\u{3059}\u{3002}";
        let mut doc = Document::from_text(text);
        assert!(doc.set_wrap(5));
        assert_eq!(doc.segments_of_line(0), 3);
        assert_eq!(doc.segment_range(0, 0), 0..5);
        assert_eq!(doc.segment_range(0, 1), 5..9, "a closing mark may not start a row");
        assert_eq!(doc.segment_range(0, 2), 9..11, "the last row is the remainder");
        let mut text_doc = Document::from_text("\u{4e2d}\u{6587}\u{6d4b}\u{8bd5}\u{6587}\u{4ef6}");
        text_doc.set_wrap(2);
        assert_eq!(text_doc.segments_of_line(0), 3);
        assert_eq!(text_doc.segment_range(0, 0), 0..2);
        assert_eq!(text_doc.segment_range(0, 2), 4..6);
    }

    #[test]
    fn a_hyphen_is_a_place_to_break_at() {
        // A compound is two words joined by a hyphen, and the hyphen is where a
        // typesetter breaks it. The space-only rule this replaced looked for a
        // blank and found none, so it either pushed the whole compound onto the
        // next row or cut it between two letters.
        let text = "the self-contained example";
        assert_eq!(wrap_offsets(text, 14), vec![0, 9, 19]);
        let mut doc = Document::from_text(text);
        assert!(doc.set_wrap(14));
        assert_eq!(doc.segment_range(0, 0), 0..9, "\"the self-\"");
        assert_eq!(doc.segment_range(0, 1), 9..19, "\"contained \"");
        assert_eq!(doc.segment_range(0, 2), 19..26);
    }

    #[test]
    fn the_row_map_and_the_print_path_break_in_the_same_places() {
        // One break finder for both, which is the point of the entry: the screen
        // and the printed page disagreeing about where a line ends was the
        // symptom. A printed row drops the space a break consumed and a row of
        // the map keeps it, so the comparison is on the text with its trailing
        // spaces removed.
        let text = "the self-contained example of a paragraph that wraps";
        let width = 14;
        let mut doc = Document::from_text(text);
        assert!(doc.set_wrap(width));
        let mut from_the_map = String::new();
        for segment in 0..doc.segments_of_line(0) {
            let range = doc.segment_range(0, segment);
            let row: String = doc
                .line(0)
                .chars()
                .skip(range.start)
                .take(range.end - range.start)
                .collect();
            assert!(row.chars().count() <= width, "{row:?}");
            from_the_map.push_str(row.trim_end());
        }
        let from_the_page: String = crate::print::wrap_line(text, width).concat();
        assert_eq!(from_the_map, from_the_page);
        // Nothing lost and nothing counted twice on either path: the only
        // characters the rows do not carry are the spaces the breaks consumed.
        let visible = |text: &str| -> String {
            text.chars().filter(|ch| !ch.is_whitespace()).collect()
        };
        assert_eq!(visible(&from_the_page), visible(text));
    }

    #[test]
    fn a_line_shorter_than_the_width_is_one_segment() {
        let mut doc = Document::from_text("short\nand this one wraps");
        assert!(doc.set_wrap(6));
        assert_eq!(doc.segments_of_line(0), 1);
        assert_eq!(doc.segment_range(0, 0), 0..5);
        assert!(doc.segments_of_line(1) > 1, "the long line still wraps");
        // A line of exactly the width is one row too: the limit is where a row
        // stops, not where it breaks.
        let mut doc = Document::from_text("abcd");
        doc.set_wrap(4);
        assert_eq!(doc.segments_of_line(0), 1);
        assert_eq!(doc.segment_range(0, 0), 0..4);
    }

    #[test]
    fn a_non_breaking_space_is_not_a_place_to_break() {
        // What a writer types to keep two words together, kept together: the
        // break passes over it and falls at an ordinary space instead.
        let mut doc = Document::from_text("one two\u{a0}three four");
        assert!(doc.set_wrap(10));
        assert_eq!(doc.segments_of_line(0), 3);
        assert_eq!(doc.segment_range(0, 1), 4..14);
        let second = doc.line(0)[doc.segment_range(0, 1)].to_string();
        assert!(second.contains('\u{a0}'), "{second:?}");
        assert_eq!(doc.segment_at(0, 7), 1, "the no-break space is inside a row");
    }

    #[test]
    fn the_row_map_and_the_segment_ranges_agree() {
        // Three views of one table: the row map says which segment of which
        // line a row is, the ranges say where that segment starts, and
        // `segment_at` goes the other way. Walking every row through all three
        // is what catches a table that says one thing and a drawer that reads
        // another.
        let mut doc = Document::from_text("alpha beta gamma delta\nsecond line here\nx");
        assert!(doc.set_wrap(7));
        let rows = doc.visible_line_count();
        let mut rebuilt: Vec<String> = vec![String::new(); doc.len_lines()];
        for row in 0..rows {
            let line = doc.line_of_row(row);
            let segment = doc.segment_of_row(row);
            let range = doc.segment_range(line, segment);
            assert_eq!(doc.segment_at(line, range.start), segment, "row {row}");
            // Every row of a line starts where the row before it ended, and the
            // column before that start belongs to the row before.
            if range.start > 0 {
                assert_eq!(doc.segment_at(line, range.start - 1), segment - 1, "row {row}");
            }
            let text: String = doc
                .line(line)
                .chars()
                .skip(range.start)
                .take(range.end - range.start)
                .collect();
            rebuilt[line].push_str(&text);
        }
        // Every character of every line is on exactly one row, in order.
        for (line, text) in rebuilt.iter().enumerate() {
            assert_eq!(*text, doc.line(line), "line {line}");
        }
        assert_eq!(doc.row_of_line(1), Some(doc.segments_of_line(0) as usize));
    }

    #[test]
    fn a_plain_document_keeps_no_row_mapping() {
        // Sixteen bytes of `rows` and eight of `row_of` per line would say, for
        // a file with a million lines, only that row n is line n.
        let mut doc = Document::from_text("one\ntwo\nthree\n");
        assert!(doc.rows.is_empty());
        assert_eq!(doc.visible_line_count(), 4);
        assert_eq!(doc.line_of_row(2), 2);
        assert_eq!(doc.segment_of_row(2), 0);
        assert_eq!(doc.segments_of_line(2), 1);
        assert_eq!(doc.row_of_line(2), Some(2));
        assert_eq!(doc.row_of_line(9), None);
        // Wrapping needs the mapping, and turning it off drops it back to
        // nothing rather than leaving the last one behind.
        assert!(doc.set_wrap(2));
        assert_eq!(doc.segments_of_line(0), 2);
        assert!(!doc.rows.is_empty());
        assert!(doc.set_wrap(0));
        assert_eq!(doc.visible_line_count(), 4);
        assert!(doc.rows.is_empty(), "{} rows", doc.rows.len());
        assert!(doc.row_of.is_empty(), "{} rows", doc.row_of.len());
        assert!(doc.row_count.is_empty(), "{} rows", doc.row_count.len());
    }

    #[test]
    fn turning_wrapping_off_restores_one_row_per_line() {
        let mut doc = Document::from_text("abcdefghij\nxy");
        doc.set_wrap(4);
        assert_eq!(doc.visible_line_count(), 4);
        assert!(doc.set_wrap(0));
        assert_eq!(doc.visible_line_count(), 2);
        // Setting the same width again is a no-op, so callers can skip a redraw.
        assert!(!doc.set_wrap(0));
    }

    #[test]
    fn editing_keeps_line_lengths_current() {
        let mut doc = Document::from_text("abc\ndef");
        assert_eq!(doc.line_len(0), 3);
        doc.insert(3, "xyz");
        assert_eq!(doc.line_len(0), 6);
        doc.remove(0..2);
        assert_eq!(doc.line_len(0), 4);
        doc.insert(0, "one\ntwo\n");
        assert_eq!(doc.len_lines(), 4);
        assert_eq!(doc.line_len(0), 3);
        assert_eq!(doc.line_len(1), 3);
        assert_eq!(doc.line_len(2), 4);
        assert_eq!(doc.line_len(3), 3);
    }

    #[test]
    fn wrapping_follows_an_edit() {
        let mut doc = Document::from_text("abcdefgh");
        doc.set_wrap(4);
        assert_eq!(doc.visible_line_count(), 2);
        doc.insert(8, "ijkl");
        assert_eq!(doc.visible_line_count(), 3);
        doc.remove(0..8);
        assert_eq!(doc.visible_line_count(), 1);
    }

    /// The rows and their offsets, as the map would spell them out.
    fn row_map(doc: &mut Document) -> Vec<(usize, u16)> {
        let count = doc.visible_line_count();
        (0..count)
            .map(|row| (doc.line_of_row(row), doc.segment_of_row(row)))
            .collect()
    }

    #[test]
    fn a_cached_break_survives_an_edit_it_was_not_part_of() {
        // The rows of the lines an edit did not touch are the ones they had,
        // whether they came from the cache or from the line-breaking pass: the
        // cache is a shortcut, not a second answer. Compared against a document
        // that wraps the same text from scratch, after every kind of edit.
        let text = "alpha beta gamma delta\n\
                    epsilon zeta eta theta\n\
                    iota kappa lambda mu\n";
        let mut doc = Document::from_text(text);
        doc.set_wrap(12);
        let _ = doc.visible_line_count();
        // Typing inside a line, which leaves the other lines' breaks to the
        // cache and must give exactly what a fresh wrap gives.
        doc.insert(3, "XY");
        let mut fresh = Document::from_text(&doc.text());
        fresh.set_wrap(12);
        assert_eq!(row_map(&mut doc), row_map(&mut fresh));
        // Inserting a line above the rest: the cache moves its entries down.
        doc.insert(0, "nu xi\n");
        let mut fresh = Document::from_text(&doc.text());
        fresh.set_wrap(12);
        assert_eq!(row_map(&mut doc), row_map(&mut fresh));
        // Removing a line: the same, the other way.
        doc.remove(0..7);
        let mut fresh = Document::from_text(&doc.text());
        fresh.set_wrap(12);
        assert_eq!(row_map(&mut doc), row_map(&mut fresh));
    }

    /// The whole row map, forced out: the per-line first row, the per-line
    /// count, and the row list itself.
    fn whole_map(doc: &mut Document) -> (Vec<usize>, Vec<u16>, Vec<(usize, u32, u16)>) {
        let _ = doc.visible_line_count();
        (doc.row_of.clone(), doc.row_count.clone(), doc.rows.clone())
    }

    #[test]
    fn a_narrow_rebuild_gives_the_map_a_full_one_would() {
        // A narrow rebuild is a shortcut, not a second answer: every row index,
        // every count and the row list itself have to come out the same as a
        // rebuild that walked the whole file.
        let text = "short\n\
                    a line long enough to wrap several times at the width below\n\
                    another short one\n\
                    and one more long line that wraps too, right here\n";
        let mut doc = Document::from_text(text);
        doc.set_wrap(16);
        let _ = whole_map(&mut doc);
        for (at, what) in [
            (3, "two characters inside the first line"),
            (2, "one character added to a wrapped line"),
        ] {
            doc.insert(at, "XY");
            let mut full = doc.clone();
            full.rows_moved();
            assert_eq!(whole_map(&mut doc), whole_map(&mut full), "{what}");
        }
        // A newline in the middle of a wrapped line: two lines where there was
        // one, and every row after them moves.
        let middle = doc.line_to_char(1) + 8;
        doc.insert(middle, "\n");
        let mut full = doc.clone();
        full.rows_moved();
        assert_eq!(whole_map(&mut doc), whole_map(&mut full), "a split line");
        // Deleting a line, which takes rows away instead of adding them.
        let start = doc.line_to_char(2);
        let end = doc.line_to_char(3);
        doc.remove(start..end);
        let mut full = doc.clone();
        full.rows_moved();
        assert_eq!(whole_map(&mut doc), whole_map(&mut full), "a removed line");
    }

    #[test]
    fn a_collapsed_fold_gets_the_whole_map_rebuilt() {
        // A collapsed block makes a line's rows depend on the lines above it, so
        // the narrow rebuild refuses and the full one answers. The map still has
        // to be the one a full rebuild gives.
        let text = "header {\n\
                    one\n\
                    two\n\
                    three\n\
                    }\n\
                    a line long enough to wrap several times over, yes indeed\n";
        let mut doc = Document::from_text(text);
        doc.set_wrap(16);
        doc.set_fold_level(0, FOLD_LEVEL_BASE + 1);
        doc.fold(0);
        let _ = whole_map(&mut doc);
        let at = doc.line_to_char(1);
        doc.insert(at, "typed ");
        let mut full = doc.clone();
        full.rows_moved();
        assert_eq!(whole_map(&mut doc), whole_map(&mut full));
        // And a line long enough to wrap, typed inside the collapsed block, is
        // still not drawn: the fold hides it either way.
        assert_eq!(doc.visible_line_count(), full.visible_line_count());
    }

    #[test]
    fn a_shortened_line_is_wrapped_again_not_read_from_the_cache() {
        // A line that falls below the width, and one that grows past it while
        // another line takes its index: both must be broken by the pass, not
        // answered from a cache keyed on the wrong line.
        let mut doc = Document::from_text("abcdefghij\nxy");
        doc.set_wrap(4);
        assert_eq!(doc.segments_of_line(0), 3);
        doc.remove(0..8);
        assert_eq!(doc.line_len(0), 2);
        assert_eq!(doc.segments_of_line(0), 1);
        let mut fresh = Document::from_text(&doc.text());
        fresh.set_wrap(4);
        assert_eq!(doc.segments_of_line(0), fresh.segments_of_line(0));
        // And the other way: a line that grows into a wrapped one.
        doc.insert(2, "klmnop");
        let mut fresh = Document::from_text(&doc.text());
        fresh.set_wrap(4);
        assert_eq!(row_map(&mut doc), row_map(&mut fresh));
    }

    #[test]
    fn the_same_line_reaching_a_new_width_is_wrapped_at_the_new_one() {
        // The breaks belong to the width as much as to the text, so a width
        // change throws them away: a cached 3-row line is not a 1-row one.
        let mut doc = Document::from_text("abcdefghij");
        doc.set_wrap(4);
        assert_eq!(doc.segments_of_line(0), 3);
        doc.set_wrap(40);
        assert_eq!(doc.segments_of_line(0), 1);
        doc.set_wrap(3);
        assert_eq!(doc.segments_of_line(0), 4);
    }

    #[test]
    fn a_line_nobody_coloured_reads_as_defaults_without_holding_them() {
        // The store is one slot per line until a line is coloured, and a slot is
        // a window of the default rather than a byte per character: a 200 MB file
        // used to open with 200 MB of `STYLE_DEFAULT` to say nothing at all.
        let doc = Document::from_text("abcde\n\nxyz\n");
        // Not a slot a line either: a document nobody has coloured holds no
        // index at all, so an Enter in a 200 MB file neither allocates one nor
        // splices it -- 109 MB of `None`s it used to hold.
        assert!(doc.styles.is_none(), "an uncoloured document grew an index");
        // A line with characters answers with a style per character, all default,
        // so `.last()` still says "a character, unstyled" rather than "no line".
        assert_eq!(doc.line_styles(0), &[0, 0, 0, 0, 0]);
        assert_eq!(doc.line_styles(0).last(), Some(&0));
        // An empty line has no characters and says so.
        assert!(doc.line_styles(1).is_empty());
        assert_eq!(doc.line_styles(1).last(), None);
        assert_eq!(doc.line_styles(2), &[0, 0, 0]);
        assert_eq!(doc.style_at(7), 0);
        // The window is per line, not per document: a slice of one is that line's
        // styles and nothing beside them.
        assert_eq!(doc.style_slice(2, 1..3), &[0, 0]);
        assert_eq!(doc.styles(), vec![0; 8]);
        // An edit that adds a line leaves it absent: the lines it made are
        // unstyled, which is what no index already says.
        let mut spliced = Document::from_text("abcde\n\nxyz\n");
        spliced.insert(5, "\n");
        spliced.insert(0, "q");
        assert!(spliced.styles.is_none(), "an edit grew an index");
        assert_eq!(spliced.line_styles(0), &[0, 0, 0, 0, 0, 0]);
        // Colouring one character gives that line a store of its own, and the
        // bytes either side of it stay default. It also gives the document its
        // index, one `None` a line.
        let mut doc = doc;
        doc.set_style_at(1, 3);
        assert!(doc.styles.is_some(), "the first colour wrote no index");
        assert_eq!(doc.line_styles(0), &[0, 3, 0, 0, 0]);
        assert_eq!(doc.line_styles(2), &[0, 0, 0]);
    }

    #[test]
    fn the_ink_of_a_line_moves_when_its_text_or_its_styling_does() {
        // What a thumbnail's cache asks: is the line under this band still the
        // line the band drew? A line number and a length cannot tell a rewrite
        // from a line that was always that long, and one line going in at the top
        // leaves every band on the line it was already on.
        let mut doc = Document::from_text("aaa\nbbb\nccc\n");
        let start = [doc.line_ink(0), doc.line_ink(1), doc.line_ink(2)];
        doc.insert(0, "z");
        assert_ne!(doc.line_ink(0), start[0], "the line the text went into");
        assert_eq!(doc.line_ink(1), start[1], "the line beside it is the line it was");
        // Same length, different text: an overwrite is still a rewrite.
        let at = doc.line_to_char(1);
        doc.remove(at..at + 3);
        doc.insert(at, "bbb");
        assert_eq!(doc.line_len(1), 3);
        assert_ne!(doc.line_ink(1), start[1], "same length is not the same line");
        // Colouring moves it too, because the picture is of the colours as well.
        let before = doc.line_ink(2);
        let at = doc.line_to_char(2);
        doc.set_style_at(at, 5);
        assert_ne!(doc.line_ink(2), before, "the colours changed");
        // And an edit that lands on one line leaves the others alone.
        let untouched = doc.line_ink(2);
        doc.insert(0, "q");
        assert_eq!(doc.line_ink(2), untouched, "another line's edit");
    }

    #[test]
    fn line_styles_exclude_the_terminator() {
        let mut doc = Document::from_text("ab\ncd");
        doc.set_style_at(0, 1);
        doc.set_style_at(1, 2);
        doc.set_style_at(3, 4);
        assert_eq!(doc.line_styles(0), &[1, 2]);
        assert_eq!(doc.line_styles(1), &[4, 0]);
    }

    #[test]
    fn mirroring_copies_text_and_styling_but_not_bookmarks() {
        let mut source = Document::from_text("fn main() {\n}\n");
        source.set_style_range(0..4, 7);
        source.set_lex_state(1, 3);
        source.set_fold_level(0, FOLD_LEVEL_BASE | FOLD_LEVEL_HEADERFLAG);
        source.set_marker(1, 4);

        let mut twin = Document::from_text("old");
        twin.set_marker(0, 8);
        twin.mirror_from(&source);

        assert_eq!(twin.text(), source.text());
        assert_eq!(twin.styles(), source.styles(), "the styling is a copy, not a re-lex");
        assert_eq!(twin.lex_state(1), 3);
        assert_eq!(twin.fold_level(0), source.fold_level(0));
        assert_eq!(twin.marker(0), 8, "the twin keeps its own bookmark");
        assert_eq!(twin.marker(1), 0, "and does not inherit the other view's");
    }

    #[test]
    fn mirroring_reopens_a_fold_the_new_text_no_longer_has() {
        let source = Document::from_text("plain\nplain\n");
        let mut twin = Document::from_text("head\nbody\n");
        twin.set_fold_level(0, FOLD_LEVEL_BASE | FOLD_LEVEL_HEADERFLAG);
        twin.set_fold_level(1, FOLD_LEVEL_BASE + 1);
        twin.fold(0);
        assert!(twin.is_folded(0));
        twin.mirror_from(&source);
        assert!(!twin.is_folded(0), "line 0 is not a fold header any more");
        assert_eq!(twin.row_of_line(1), Some(1), "both lines are visible again");
    }

    #[test]
    fn set_line_styles_ignores_extra_and_missing() {
        let mut doc = Document::from_text("ab\ncd");
        doc.set_line_styles(0, &[5, 6, 7, 8]);
        assert_eq!(doc.line_styles(0), &[5, 6]);
        doc.set_line_styles(1, &[9]);
        assert_eq!(doc.line_styles(1), &[9, 0]);
    }

    #[test]
    fn styles_follow_text_through_edits() {
        let mut doc = Document::from_text("abc");
        doc.set_style_range(0..3, 4);
        doc.insert(0, "X");
        // The new character is unstyled; the old ones keep their style.
        assert_eq!(doc.styles(), &[0, 4, 4, 4]);
        doc.remove(0..1);
        assert_eq!(doc.styles(), &[4, 4, 4]);
    }

    #[test]
    fn fold_level_helpers() {
        let level = (FOLD_LEVEL_BASE + 2) | FOLD_LEVEL_HEADERFLAG;
        assert_eq!(fold_number(level), FOLD_LEVEL_BASE + 2);
        assert!(is_fold_header(level));
        assert!(!is_fold_white(level));
    }

    #[test]
    fn a_folded_block_is_hidden_to_a_reader_that_cannot_resync() {
        let mut doc = Document::from_text("a\nb\nc\nd");
        // One block from line 0 down to line 2, then back out.
        let levels = [
            (FOLD_LEVEL_BASE + 1) | FOLD_LEVEL_HEADERFLAG,
            FOLD_LEVEL_BASE + 2,
            FOLD_LEVEL_BASE + 2,
            FOLD_LEVEL_BASE + 1,
        ];
        doc.set_fold_levels(&levels);
        // Nothing folded and no wrapping: no table, and nothing hidden.
        assert!(doc.rows.is_empty());
        assert!(!doc.is_hidden_now(1));
        doc.fold(0);
        // One draw's worth of work: ask for the count, which builds the table.
        assert_eq!(doc.visible_line_count(), 2);
        assert!(doc.is_hidden_now(1));
        assert!(doc.is_hidden_now(2));
        assert!(!doc.is_hidden_now(0));
        assert!(!doc.is_hidden_now(3));
        doc.unfold_all();
        assert_eq!(doc.visible_line_count(), 4);
        assert!(!doc.is_hidden_now(1));
    }

    #[test]
    fn a_hidden_run_takes_its_lines_out_of_the_rows() {
        let mut doc = Document::from_text("a\nb\nc\nd\ne\n");
        // Nothing foldable anywhere: Hide Lines still hides what it is given.
        assert_eq!(doc.hide(1, 3), 3);
        // Six lines: "a", "b", "c", "d", "e" and the empty one after the last
        // terminator. Three of them went, so three rows are left.
        assert_eq!(doc.len_lines(), 6);
        assert_eq!(doc.visible_line_count(), 3);
        assert!(doc.is_hidden_now(2), "the run's middle");
        assert!(!doc.is_hidden_now(0));
        assert_eq!(doc.line_of_row(1), 4, "the row after the run");
        // The same lines a second time is nothing new, which is the sentence the
        // bar prints when there is nothing left to hide.
        assert_eq!(doc.hide(1, 3), 0);
        // A run that touches one already hidden merges with it.
        assert_eq!(doc.hide(2, 4), 1, "only line four is new");
        assert_eq!(doc.hidden_runs(), [(1, 4)]);
        assert_eq!(doc.visible_line_count(), 2);
        assert!(doc.unhide_all());
        assert_eq!(doc.visible_line_count(), 6, "every line is back");
        assert!(!doc.unhide_all(), "nothing left to bring back");
    }

    /// A collapse survives an edit on the header line itself.
    ///
    /// `splice_lines` carried the lexer state, the bookmark and the brace depth
    /// but not the collapsed flag, so one character typed on a folded header's
    /// line popped the block open -- and nothing re-collapses it, because a
    /// folder recomputes levels, never flags.
    #[test]
    fn a_collapsed_header_stays_collapsed_when_its_line_is_edited() {
        let mut doc = Document::from_text("head\none\ntwo\nthree\n");
        doc.set_fold_level(0, FOLD_LEVEL_BASE | FOLD_LEVEL_HEADERFLAG);
        doc.set_fold_level(1, FOLD_LEVEL_BASE | 1);
        doc.set_fold_level(2, FOLD_LEVEL_BASE | 1);
        doc.fold(0);
        assert!(doc.is_folded(0));
        let visible = doc.visible_line_count();
        // A keystroke on the header line, which is the line the flag belongs to.
        doc.insert(4, "!");
        assert_eq!(doc.line(0), "head!");
        assert!(doc.is_folded(0), "the block popped open on an edit");
        assert_eq!(doc.visible_line_count(), visible, "the same lines are shown");
    }

    /// A line inserted above a collapsed header pushes it down, flag and all.
    ///
    /// Only the line the splice lands on loses its state, so this half is about
    /// the lines below it: the array shift carries the flag with the header. A
    /// newline typed *into* the header line itself is the ambiguous case, and it
    /// keeps the flag on the first piece, which is the piece the caret is on.
    #[test]
    fn a_line_inserted_above_a_header_carries_the_collapse_down() {
        let mut doc = Document::from_text("top\nhead\none\ntwo\n");
        doc.set_fold_level(1, FOLD_LEVEL_BASE | FOLD_LEVEL_HEADERFLAG);
        doc.set_fold_level(2, FOLD_LEVEL_BASE | 1);
        doc.fold(1);
        assert!(doc.is_folded(1));
        // A blank line above everything: the header is line 2 now, still folded.
        doc.insert(0, "\n");
        assert!(!doc.is_folded(1), "the blank line is not a header");
        assert!(doc.is_folded(2), "the header kept its collapse");
    }

    /// The flag is dropped when the line stops being a header.
    ///
    /// A `true` left on a line no folder marks is a fold nothing can open: the
    /// marker would be drawn and the block would not be there.
    #[test]
    fn a_line_that_stops_being_a_header_is_opened() {
        let mut doc = Document::from_text("head\none\ntwo\n");
        doc.set_fold_level(0, FOLD_LEVEL_BASE | FOLD_LEVEL_HEADERFLAG);
        doc.set_fold_level(1, FOLD_LEVEL_BASE | 1);
        doc.fold(0);
        assert!(doc.is_folded(0));
        doc.set_fold_level(0, FOLD_LEVEL_BASE);
        assert!(!doc.is_folded(0), "a fold with no header under it");
    }

    /// Hide Lines keeps line numbers, so an edit has to move them.
    ///
    /// Lines 1-3 hidden out of `a b c d e`: deleting line 0 left the run reading
    /// `(1,3)`, which hid `e` -- a line the reader never hid -- and showed `b`.
    #[test]
    fn a_hidden_run_moves_with_the_lines_it_hides() {
        let mut doc = Document::from_text("a\nb\nc\nd\ne\n");
        doc.hide(1, 3);
        assert_eq!(doc.hidden_runs(), [(1, 3)]);
        // Delete the first line: every line above the run went, so the run moves
        // up with the text it holds.
        doc.replace(0..2, "");
        assert_eq!(doc.hidden_runs(), [(0, 2)]);
        // `row_of` is built on demand, so the rows are asked for before they are
        // read -- the same order the frame uses.
        let _ = doc.visible_line_count();
        assert!(doc.is_hidden_now(0), "b, which was hidden");
        assert!(doc.is_hidden_now(2), "d, which was hidden");
        assert!(!doc.is_hidden_now(3), "e was never hidden");
        // An edit below the run leaves it where it is.
        doc.replace(doc.len_chars().saturating_sub(1)..doc.len_chars(), "");
        doc.insert(doc.len_chars(), "\nextra\n");
        assert_eq!(doc.hidden_runs(), [(0, 2)]);
    }

    #[test]
    fn a_line_put_back_out_of_a_hidden_run_leaves_the_rest_hidden() {
        let mut doc = Document::from_text("a\nb\nc\nd\ne\n");
        doc.hide(1, 3);
        // Revealing the middle line splits the run rather than dropping it.
        doc.reveal_line(2);
        assert_eq!(doc.hidden_runs(), [(1, 1), (3, 3)]);
        // Six lines less the two still hidden.
        assert_eq!(doc.visible_line_count(), 4);
        assert!(!doc.is_hidden_now(2));
        // The line after a run is still the row that follows it.
        assert_eq!(doc.fold_end(1), 1, "a one-line run ends where it starts");
    }

    #[test]
    fn eol_is_detected_and_restored() {
        let doc = Document::from_bytes(b"a\r\nb\r\nc");
        assert_eq!(doc.eol(), EolMode::CrLf);
        assert_eq!(doc.text(), "a\nb\nc");
        assert_eq!(doc.text_with_eol(EolMode::CrLf), "a\r\nb\r\nc");
        assert_eq!(doc.text_with_eol(EolMode::Cr), "a\rb\rc");
    }

    #[test]
    fn encoding_is_detected() {
        let doc = Document::from_bytes(b"\xEF\xBB\xBFhi");
        assert_eq!(doc.encoding(), Encoding::Utf8Bom);
        assert_eq!(doc.text(), "hi");
    }

    #[test]
    fn a_release_note_is_read_as_the_code_page_it_was_written_in() {
        // `0xC9 0xCD 0xBB` is the top of a frame in CP437 -- `╔══╗` -- and
        // `ÉÍ»` read as Windows-1252. The language says which of the two the
        // file is, so the language decides.
        let file = Scratch::bytes("board.nfo", b"\xC9\xCD\xCD\xBB\n\xBA hi \xBA\n");
        let doc = Document::from_file(file.path()).unwrap();
        assert_eq!(
            doc.encoding(),
            Encoding::CodePage(crate::codepage::CodePage::Oem437)
        );
        assert_eq!(doc.text(), "╔══╗\n║ hi ║\n");
    }

    #[test]
    fn the_code_page_is_the_languages_and_not_the_readers() {
        // The same bytes in a file of a language that names no encoding are
        // guessed at as they always were.
        let file = Scratch::bytes("board.txt", b"\xC9\xCD\xCD\xBB\n");
        let doc = Document::from_file(file.path()).unwrap();
        assert_ne!(
            doc.encoding(),
            Encoding::CodePage(crate::codepage::CodePage::Oem437)
        );
        // And a release note that really is UTF-8 keeps its own answer: the
        // hint is a fallback, not an instruction.
        let utf8 = Scratch::bytes("board-utf8.nfo", "╔══╗\n".as_bytes());
        let doc = Document::from_file(utf8.path()).unwrap();
        assert_eq!(doc.encoding(), Encoding::Utf8);
        assert_eq!(doc.text(), "╔══╗\n");
    }

    #[test]
    fn a_bom_outranks_the_languages_encoding() {
        // A UTF-16 release note is still a UTF-16 release note: a mark about
        // the bytes is worth more than a fact about the kind of file.
        let mut bytes = vec![0xFF, 0xFE];
        for unit in "╔═╗".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let file = Scratch::bytes("board-utf16.nfo", &bytes);
        let doc = Document::from_file(file.path()).unwrap();
        assert_eq!(doc.encoding(), Encoding::Utf16Le);
        assert_eq!(doc.text(), "╔═╗");
    }

    #[test]
    fn a_tracked_read_counts_the_whole_file() {
        let file = Scratch::new("tracked.txt", "one\ntwo\n");
        let read = AtomicU64::new(0);
        let doc = Document::from_file_tracked(file.path(), Some(&read)).unwrap();
        assert_eq!(doc.text(), "one\ntwo\n");
        assert_eq!(read.load(Ordering::Relaxed), 8, "every byte is counted");
    }

    #[test]
    fn a_tracked_read_counts_the_file_it_falls_back_to() {
        // A marked UTF-16 file is read into memory rather than streamed, and a
        // count that only moved on the streaming path would stand still for it.
        let mut bytes = vec![0xFF, 0xFE];
        for unit in "╔═╗".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let file = Scratch::bytes("tracked-utf16.nfo", &bytes);
        let read = AtomicU64::new(0);
        let doc = Document::from_file_tracked(file.path(), Some(&read)).unwrap();
        assert_eq!(doc.text(), "╔═╗");
        assert_eq!(read.load(Ordering::Relaxed), bytes.len() as u64);
    }

    #[test]
    fn a_reload_keeps_the_encoding_the_file_opened_in() {
        let file = Scratch::bytes("reload.nfo", b"\xC9\xCD\xBB\n");
        let mut doc = Document::from_file(file.path()).unwrap();
        assert_eq!(
            doc.encoding(),
            Encoding::CodePage(crate::codepage::CodePage::Oem437)
        );
        doc.reload().unwrap();
        assert_eq!(
            doc.encoding(),
            Encoding::CodePage(crate::codepage::CodePage::Oem437),
            "a reload asks the same question the opening did"
        );
        assert_eq!(doc.text(), "╔═╗\n");
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let dir = std::env::temp_dir().join("nn-core-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("roundtrip.txt");

        let mut doc = Document::from_text("héllo\nwörld\n");
        doc.set_eol(EolMode::CrLf);
        doc.set_encoding(Encoding::Utf8Bom);
        doc.save_as(&path).unwrap();
        assert!(!doc.is_dirty());

        let reloaded = Document::from_file(&path).unwrap();
        assert_eq!(reloaded.text(), "héllo\nwörld\n");
        assert_eq!(reloaded.eol(), EolMode::CrLf);
        assert_eq!(reloaded.encoding(), Encoding::Utf8Bom);
        assert_eq!(reloaded.display_name(), "roundtrip.txt");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_streamed_save_writes_the_bytes_the_text_says() {
        // The save path hands the file the rope's own chunks around the
        // terminators rather than a copy of the text: the bytes have to be the
        // same ones, whatever the endings and the encoding are.
        let scratch = Scratch::new("streamed-save.txt", "");
        let mut doc = Document::from_text("one\ntwo\nthree\n");
        doc.set_eol(EolMode::CrLf);
        doc.set_encoding(Encoding::Utf8);
        doc.save_as(scratch.path()).expect("save");
        assert_eq!(
            std::fs::read(scratch.path()).expect("read"),
            b"one\r\ntwo\r\nthree\r\n",
            "a CRLF save writes two bytes per terminator and none before it"
        );
        // A byte-order mark goes in front of it, and the same text through a
        // writer is the same text.
        doc.set_encoding(Encoding::Utf8Bom);
        doc.save_as(scratch.path()).expect("save");
        assert_eq!(
            std::fs::read(scratch.path()).expect("read"),
            b"\xef\xbb\xbfone\r\ntwo\r\nthree\r\n"
        );
        let mut out: Vec<u8> = Vec::new();
        doc.write_with_eol(EolMode::CrLf, &mut out)
            .expect("write");
        assert_eq!(out, b"one\r\ntwo\r\nthree\r\n");
    }

    #[test]
    fn the_dirty_marker_can_be_set_without_editing() {
        // What a saved clone does: the text is already the twin's, so a save
        // through one view clears the marker on the other without a second edit.
        let mut doc = Document::from_text("alpha\n");
        assert!(!doc.is_dirty());
        let revision = doc.revision();
        doc.set_dirty(true);
        assert!(doc.is_dirty());
        assert_eq!(doc.revision(), revision, "setting the flag is not a change");
        doc.set_dirty(false);
        assert!(!doc.is_dirty());
    }

    #[test]
    fn a_buffer_whose_text_matches_its_file_comes_back_clean() {
        let scratch = Scratch::new("mark-clean-same.txt", "alpha\nbeta\n");
        let mut doc = Document::from_file(scratch.path()).unwrap();
        // What the snapshot restore does: replace the text, which marks dirty.
        doc.set_text("alpha\nbeta\n");
        assert!(doc.is_dirty());
        assert!(doc.mark_clean_if_unchanged());
        assert!(!doc.is_dirty());
    }

    #[test]
    fn a_buffer_with_different_text_stays_dirty() {
        let scratch = Scratch::new("mark-clean-differs.txt", "alpha\nbeta\n");
        let mut doc = Document::from_file(scratch.path()).unwrap();
        doc.set_text("alpha\nbeta\ngamma\n");
        assert!(!doc.mark_clean_if_unchanged());
        assert!(doc.is_dirty());
    }

    #[test]
    fn an_untitled_buffer_cannot_be_marked_clean() {
        let mut doc = Document::from_text("no file behind this");
        doc.set_text("still no file");
        assert!(!doc.mark_clean_if_unchanged());
        assert!(doc.is_dirty());
    }

    #[test]
    fn a_crlf_file_whose_text_matches_is_clean() {
        // The rope never holds CRLF, so a byte comparison would call this
        // modified. The comparison is on text, so it does not.
        let scratch = Scratch::new("mark-clean-crlf.txt", "alpha\r\nbeta\r\n");
        let mut doc = Document::from_file(scratch.path()).unwrap();
        doc.set_text("alpha\nbeta\n");
        assert!(doc.mark_clean_if_unchanged());
        assert!(!doc.is_dirty());
    }

    #[test]
    fn a_file_that_has_gone_away_cannot_be_marked_clean() {
        let scratch = Scratch::new("mark-clean-gone.txt", "alpha\n");
        let mut doc = Document::from_file(scratch.path()).unwrap();
        doc.set_text("alpha\n");
        std::fs::remove_file(scratch.path()).unwrap();
        assert!(!doc.mark_clean_if_unchanged());
        assert!(doc.is_dirty());
    }

    #[test]
    fn a_streamed_file_loads_the_same_as_a_whole_one() {
        // Every shape the loader has to get right: a plain file, an empty one, a
        // file shorter than the three bytes the BOM check waits for, CRLF, a
        // lone CR at the end of the file, a UTF-8 BOM, a four-byte character
        // straddling the 64 KiB bite, and bytes that are not UTF-8 at all.
        let mut split = String::new();
        split.push_str(&"a".repeat(64 * 1024 - 2));
        split.push('🎉');
        split.push_str("\nend\n");
        let cases: &[(&str, &[u8])] = &[
            ("plain", b"one\ntwo\n"),
            ("empty", b""),
            ("short", b"a"),
            ("crlf", b"one\r\ntwo\r\n"),
            ("cr-end", b"one\rtwo\r"),
            ("bom", b"\xEF\xBB\xBFhi\n"),
            ("split", split.as_bytes()),
            ("latin1", b"caf\xE9\n"),
        ];
        let dir = std::env::temp_dir().join("nn-core-tests");
        std::fs::create_dir_all(&dir).unwrap();
        for &(name, bytes) in cases {
            let path = dir.join(format!("streamed-{name}.txt"));
            std::fs::write(&path, bytes).unwrap();
            let streamed = Document::from_file(&path).unwrap();
            let whole = Document::from_bytes(bytes);
            assert_eq!(streamed.text(), whole.text(), "{name}: text");
            assert_eq!(streamed.eol(), whole.eol(), "{name}: eol");
            assert_eq!(streamed.encoding(), whole.encoding(), "{name}: encoding");
            std::fs::remove_file(&path).ok();
        }
    }

    /// A scratch file that removes itself.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str, text: &str) -> Self {
            let dir = std::env::temp_dir().join("nn-core-tests");
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            Self(path)
        }

        fn bytes(name: &str, bytes: &[u8]) -> Self {
            let dir = std::env::temp_dir().join("nn-core-tests");
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn rewrite(&self, text: &str) {
            std::fs::write(&self.0, text).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_file(&self.0).ok();
        }
    }

    /// A path in the scratch directory that nothing has created.
    fn absent(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("nn-core-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::remove_file(&path).ok();
        path
    }

    #[test]
    fn a_path_that_is_not_there_opens_a_blank_page() {
        let path = absent("never-written.txt");
        let doc = Document::open(&path).unwrap();
        assert_eq!(doc.path(), Some(path.as_path()));
        assert_eq!(doc.display_name(), "never-written.txt");
        assert!(doc.text().is_empty());
        assert!(!doc.is_dirty());
        // The stamp of an absent file is `None`, the same as the stamp of a
        // buffer that was never written, so the page is not reported as a file
        // that has just been deleted.
        assert!(!doc.disk_changed());
    }

    #[test]
    fn the_first_save_of_an_absent_file_creates_it() {
        let path = absent("first-save.txt");
        let mut doc = Document::open(&path).unwrap();
        doc.insert(0, "hello\n");
        doc.save().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello\n");
        assert!(!doc.is_dirty());
        assert!(!doc.disk_changed());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_directory_is_still_an_error() {
        // Absence is the only failure that means "blank page". A path that is
        // there and cannot be read stays an error, so the editor never offers
        // to replace something the user has not seen with an empty buffer.
        assert!(Document::open(std::env::temp_dir()).is_err());
    }

    #[test]
    fn a_freshly_loaded_file_has_not_changed() {
        let file = Scratch::new("unchanged.txt", "one\n");
        let doc = Document::from_file(file.path()).unwrap();
        assert!(!doc.disk_changed());
    }

    #[test]
    fn an_untitled_buffer_never_reports_a_change() {
        let doc = Document::from_text("hello");
        assert!(!doc.disk_changed());
    }

    #[test]
    fn a_rewrite_by_another_program_is_noticed() {
        let file = Scratch::new("rewritten.txt", "one\n");
        let doc = Document::from_file(file.path()).unwrap();
        file.rewrite("one\ntwo\n");
        assert!(doc.disk_changed());
    }

    #[test]
    fn a_same_length_rewrite_in_the_same_clock_tick_is_missed() {
        // The known limit of an mtime-and-length stamp, and the reason it is
        // written down rather than discovered later: this filesystem reports the
        // same modification time for two writes inside one tick, so a rewrite
        // that keeps the length is invisible. Every editor that polls instead of
        // watching has this hole; closing it means hashing the file on every
        // poll, which costs more than the bug.
        let file = Scratch::new("same-length.txt", "one\n");
        let doc = Document::from_file(file.path()).unwrap();
        file.rewrite("two\n");
        let _ = doc.disk_changed();
    }

    #[test]
    fn a_deleted_file_is_noticed() {
        let file = Scratch::new("deleted.txt", "one\n");
        let doc = Document::from_file(file.path()).unwrap();
        std::fs::remove_file(file.path()).unwrap();
        assert!(doc.disk_changed());
    }

    #[test]
    fn saving_clears_the_change() {
        let file = Scratch::new("saved.txt", "one\n");
        let mut doc = Document::from_file(file.path()).unwrap();
        file.rewrite("one\ntwo\n");
        assert!(doc.disk_changed());
        doc.save().unwrap();
        assert!(!doc.disk_changed());
    }

    #[test]
    fn reloading_adopts_the_new_text() {
        let file = Scratch::new("reload.txt", "one\n");
        let mut doc = Document::from_file(file.path()).unwrap();
        file.rewrite("two\nthree\n");
        doc.reload().unwrap();
        assert_eq!(doc.text(), "two\nthree\n");
        assert!(!doc.is_dirty());
        assert!(!doc.disk_changed());
    }

    #[test]
    fn reloading_keeps_the_read_only_guard() {
        let file = Scratch::new("guarded.txt", "one\n");
        let mut doc = Document::from_file(file.path()).unwrap();
        doc.set_read_only(true);
        file.rewrite("two\n");
        doc.reload().unwrap();
        assert!(doc.is_read_only());
        assert_eq!(doc.text(), "two\n");
    }

    #[test]
    fn a_conflict_is_reported_once_per_change() {
        let file = Scratch::new("conflict.txt", "one\n");
        let mut doc = Document::from_file(file.path()).unwrap();
        file.rewrite("one\ntwo\n");
        assert!(doc.disk_changed());
        doc.note_disk_conflict();
        assert!(doc.has_disk_conflict());
        // The stamp advanced, so the same change is not reported again.
        assert!(!doc.disk_changed());
        // A later change still is.
        file.rewrite("one\ntwo\nthree\n");
        assert!(doc.disk_changed());
    }

    #[test]
    fn a_clean_buffer_is_reloaded() {
        let file = Scratch::new("clean-policy.txt", "one\n");
        let doc = Document::from_file(file.path()).unwrap();
        assert_eq!(doc.disk_change(), DiskChange::None);
        file.rewrite("one\ntwo\n");
        assert_eq!(doc.disk_change(), DiskChange::Reload);
    }

    #[test]
    fn a_dirty_buffer_is_flagged_not_reloaded() {
        let file = Scratch::new("dirty-policy.txt", "one\n");
        let mut doc = Document::from_file(file.path()).unwrap();
        doc.insert(0, "mine ");
        file.rewrite("theirs\nand more\n");
        assert_eq!(doc.disk_change(), DiskChange::Conflict);
        // The policy is a question, not an action: asking twice changes nothing.
        assert_eq!(doc.text(), "mine one\n");
    }

    #[test]
    fn an_untitled_buffer_has_no_policy() {
        let mut doc = Document::from_text("hello");
        doc.insert(0, "x");
        assert_eq!(doc.disk_change(), DiskChange::None);
    }

    #[test]
    fn a_conflict_does_not_touch_the_text() {
        let file = Scratch::new("kept.txt", "mine\n");
        let mut doc = Document::from_file(file.path()).unwrap();
        doc.insert(0, "still ");
        file.rewrite("theirs\nand more\n");
        doc.note_disk_conflict();
        assert_eq!(doc.text(), "still mine\n");
        assert!(doc.is_dirty());
    }

    #[test]
    fn saving_clears_the_conflict() {
        let file = Scratch::new("resolved.txt", "one\n");
        let mut doc = Document::from_file(file.path()).unwrap();
        file.rewrite("one\ntwo\n");
        doc.note_disk_conflict();
        doc.save().unwrap();
        assert!(!doc.has_disk_conflict());
    }

    #[test]
    fn dirty_flag_tracks_edits() {
        let mut doc = Document::from_text("a");
        assert!(!doc.is_dirty());
        doc.insert(0, "b");
        assert!(doc.is_dirty());
        doc.mark_clean();
        assert!(!doc.is_dirty());
    }

    #[test]
    fn char_to_line_and_back() {
        let doc = Document::from_text("ab\ncd\nef");
        assert_eq!(doc.char_to_line(0), 0);
        assert_eq!(doc.char_to_line(2), 0);
        assert_eq!(doc.char_to_line(3), 1);
        assert_eq!(doc.char_to_line(6), 2);
        assert_eq!(doc.line_to_char(1), 3);
        assert_eq!(doc.line_to_char(2), 6);
    }

    #[test]
    fn a_bookmark_toggles_on_and_off() {
        let mut doc = Document::from_text("a\nb\nc");
        assert!(!doc.is_bookmarked(1));
        assert!(doc.toggle_bookmark(1));
        assert!(doc.is_bookmarked(1));
        assert!(!doc.toggle_bookmark(1));
        assert!(!doc.is_bookmarked(1));
    }

    #[test]
    fn a_bookmark_is_not_an_edit() {
        let mut doc = Document::from_text("a\nb\nc");
        assert!(!doc.is_dirty());
        let revision = doc.revision();
        doc.toggle_bookmark(1);
        assert!(!doc.is_dirty(), "a bookmark made the file look changed");
        assert!(doc.revision() > revision, "a view would not know to redraw");
        doc.clear_bookmarks();
        assert!(!doc.is_dirty(), "clearing the marks made the file look changed");
    }

    #[test]
    fn bookmarks_are_counted_and_cleared() {
        let mut doc = Document::from_text("a\nb\nc");
        doc.toggle_bookmark(0);
        doc.toggle_bookmark(2);
        assert_eq!(doc.bookmark_count(), 2);
        doc.clear_bookmarks();
        assert_eq!(doc.bookmark_count(), 0);
    }

    #[test]
    fn next_bookmark_wraps_past_the_end() {
        let mut doc = Document::from_text("a\nb\nc\nd");
        doc.toggle_bookmark(1);
        doc.toggle_bookmark(3);
        assert_eq!(doc.next_bookmark(0), Some(1));
        assert_eq!(doc.next_bookmark(1), Some(3));
        assert_eq!(doc.next_bookmark(3), Some(1));
    }

    #[test]
    fn prev_bookmark_wraps_past_the_start() {
        let mut doc = Document::from_text("a\nb\nc\nd");
        doc.toggle_bookmark(1);
        doc.toggle_bookmark(3);
        assert_eq!(doc.prev_bookmark(3), Some(1));
        assert_eq!(doc.prev_bookmark(1), Some(3));
        assert_eq!(doc.prev_bookmark(0), Some(3));
    }

    #[test]
    fn a_document_without_bookmarks_has_no_next() {
        let doc = Document::from_text("a\nb");
        assert_eq!(doc.next_bookmark(0), None);
        assert_eq!(doc.prev_bookmark(0), None);
    }

    #[test]
    fn a_bookmark_survives_splitting_its_line() {
        let mut doc = Document::from_text("abc\ndef");
        doc.toggle_bookmark(0);
        doc.insert(1, "\n");
        assert_eq!(doc.len_lines(), 3);
        assert!(doc.is_bookmarked(0));
        assert!(!doc.is_bookmarked(1));
    }

    #[test]
    fn a_bookmark_survives_an_edit_that_does_not_split() {
        let mut doc = Document::from_text("abc\ndef");
        doc.toggle_bookmark(1);
        doc.insert(5, "X");
        assert!(doc.is_bookmarked(1));
    }

    #[test]
    fn a_read_only_document_refuses_every_edit() {
        let mut doc = Document::from_text("abc");
        doc.set_read_only(true);
        doc.insert(1, "X");
        doc.remove(0..1);
        doc.replace(0..1, "Y");
        assert_eq!(doc.text(), "abc");
        assert!(!doc.is_dirty());
    }

    #[test]
    fn a_read_only_document_still_loads() {
        let mut doc = Document::from_text("abc");
        doc.set_read_only(true);
        doc.set_text("fresh");
        assert_eq!(doc.text(), "fresh");
    }

    #[test]
    fn clearing_read_only_lets_edits_through_again() {
        let mut doc = Document::from_text("abc");
        doc.set_read_only(true);
        doc.insert(0, "X");
        doc.set_read_only(false);
        doc.insert(0, "X");
        assert_eq!(doc.text(), "Xabc");
    }

    #[test]
    fn line_lengths_agree_with_a_walk_over_the_lines() {
        // The column is filled by one pass over the rope's chunks instead of one
        // descend per line. The test is the walk it replaced, which asks the
        // rope for each line and so is right by construction: every line's
        // length, and the count of lines, against the document's own answers.
        let mut texts = vec![
            String::new(),
            "a".to_string(),
            "a\n".to_string(),
            "a\nb".to_string(),
            "ab\ncd\n".to_string(),
            "héllo\nwörld\n".to_string(),
            "a\r\nb\r\n".to_string(),
            "\r\n\r\n".to_string(),
            "a\rb\r\n".to_string(),
            "one\u{85}two\u{2028}three\u{2029}four".to_string(),
            "x".repeat(4096),
        ];
        // A `\r` at every offset up to a few chunk sizes, so the one that lands
        // on a boundary is in the set: a chunk can end between the `\r` and the
        // `\n` that make one terminator.
        for len in 0..3000 {
            texts.push(format!("{}\r\nsecond line\r\n", "x".repeat(len)));
            texts.push(format!("{}\r\n", "y".repeat(len)));
        }
        for text in texts {
            let rope = ropey::Rope::from_str(&text);
            let slow = line_lengths_by_line(&rope);
            assert_eq!(line_lengths(&rope), slow, "{text:?}");
            let doc = Document::from_text(&text);
            assert_eq!(doc.len_lines(), slow.len(), "{text:?}");
            let got: Vec<u32> = (0..doc.len_lines()).map(|line| doc.line_len(line) as u32).collect();
            assert_eq!(got, slow, "{text:?}");
        }
    }
}
