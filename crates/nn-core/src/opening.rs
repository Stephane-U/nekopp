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

//! A file being read on a worker thread, with a first page to show meanwhile.
//!
//! `Document::from_file` runs at about 125 MB/s, which is fast right up to the
//! point where it is not: a 50 MB file is 400 ms of the thread that draws, and
//! the window is a still picture of the *previous* document for all of it. The
//! fix is not a faster reader, it is a reader that does not stand in front of
//! the frame: read the first page now, hand the rest to a thread, and swap the
//! two when the thread is done.
//!
//! The preview is a separate document rather than a growing one. A document
//! whose length changes under the caret, the undo stack, the line index and the
//! fold tables is a much larger change than this one, and a file that is being
//! read has nothing to protect: it is read-only until the swap, and the second
//! half of the work -- making `from_rope`'s own tables cheap -- is what makes
//! the swap itself invisible.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use crate::document::Document;

/// How much of a file the first page is built from.
///
/// One megabyte is about 25,000 lines of ordinary source, which is many screens
/// and well under a tenth of a second to read. The page is cut back to its last
/// whole line, so a reader never sees half a character or half a line.
pub const FIRST_PAGE: usize = 1024 * 1024;

/// A file on its way in: the page to show now, and the answer to poll for.
pub struct Opening {
    /// The whole document when the file was small enough to read outright, and
    /// otherwise its first page, read-only until [`Opening::poll`] answers.
    preview: Document,
    /// Whether `preview` is already the whole document.
    pub complete: bool,
    /// The file being read.
    path: PathBuf,
    /// The bytes the thread has read so far, counted from the file's first byte.
    read: Arc<AtomicU64>,
    /// How many bytes the preview holds, which the thread reads a second time.
    page: u64,
    /// The file's size when it was opened, for the same line.
    total: u64,
    /// The whole document, once the thread has it.
    answers: Receiver<std::io::Result<Document>>,
}

impl Opening {
    /// The page to show, which is read-only until the whole file arrives.
    pub fn preview(&self) -> &Document {
        &self.preview
    }

    /// Hands the first page to the caller, which is building the tab it is for.
    ///
    /// The opening is still worth polling afterwards: what arrives is the whole
    /// document, and the page it replaces has already gone somewhere.
    pub fn take_preview(&mut self) -> Document {
        std::mem::replace(&mut self.preview, Document::new())
    }

    /// The file this opening is about.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// How many bytes of the file have arrived, and how many there are.
    ///
    /// Read off an atomic rather than messaged: the count is looked at once a
    /// frame while a file loads, and a channel of counts would put a figure per
    /// 64 KiB in front of the swap it is only there to describe.
    ///
    /// The thread reads from the file's first byte, so what the page already
    /// holds is only made good once the reader has passed it: the figure starts
    /// at the page, moves as the reader goes, and arrives at the total exactly
    /// when the reader does.
    pub fn progress(&self) -> (u64, u64) {
        let read = self.read.load(Ordering::Relaxed);
        let ahead = (self.total - self.page).min(read.saturating_sub(self.page));
        (self.page + ahead, self.total)
    }

    /// The whole document, when the thread has finished one.
    ///
    /// `None` while it is still reading. An error is handed over once and then
    /// reported as `None`, because a caller that has said why the file would not
    /// open has no second thing to say.
    pub fn poll(&mut self) -> Option<std::io::Result<Document>> {
        match self.answers.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => None,
            // A dropped sender is a thread that ended without an answer, which
            // cannot happen: the thread's only job is to send one. Reporting it
            // as an empty file would be a lie, so it is reported as an error.
            Err(TryRecvError::Disconnected) if !self.complete => Some(Err(
                std::io::Error::other("the reader stopped without an answer"),
            )),
            Err(TryRecvError::Disconnected) => None,
        }
    }
}

/// Opens `path` the way a launch does: a page now, the rest when it arrives.
///
/// The pair a tab is made from. `None` in the second place is the ordinary
/// answer -- a file small enough to read outright, or a name that is not on the
/// disk at all, which is the blank page its first save will create.
///
/// This is what a launch line goes through, and it is why a file named on one
/// no longer stands between the reader and the first frame: the window opens on
/// a page of it, exactly as it does for a file dropped on it or answered by the
/// Open dialog.
pub fn open_or_blank(path: &Path) -> std::io::Result<(Document, Option<Opening>)> {
    match open(path) {
        Ok(mut opening) => {
            let page = opening.take_preview();
            let waiting = (!opening.complete).then_some(opening);
            Ok((page, waiting))
        }
        // `Document::open` is the one that knows a name that is not there is a
        // page rather than a failure. Asked here instead of repeating the rule,
        // so the two ways into the same file cannot disagree about it.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok((Document::open(path)?, None))
        }
        Err(err) => Err(err),
    }
}

/// Reads the first page of `path`, and starts a thread for the rest.
///
/// A file of at most [`FIRST_PAGE`] bytes comes back whole with
/// `complete` set: there is nothing left to wait for, and a thread that has
/// nothing to do is a thread's worth of code to test for no reason. A path that
/// cannot be opened is an error here rather than in the answer, because a tab
/// that cannot be made at all is a message now, not a page later.
pub fn open(path: &Path) -> std::io::Result<Opening> {
    use std::io::Read;

    let total = std::fs::metadata(path)?.len();
    if total <= FIRST_PAGE as u64 {
        let doc = Document::from_file(path)?;
        let (_, answers) = mpsc::channel();
        return Ok(Opening {
            preview: doc,
            complete: true,
            path: path.to_path_buf(),
            read: Arc::new(AtomicU64::new(total)),
            page: total,
            total,
            answers,
        });
    }
    let mut page = Vec::with_capacity(FIRST_PAGE);
    std::fs::File::open(path)?
        .take(FIRST_PAGE as u64)
        .read_to_end(&mut page)?;
    // Back to the last whole line: the page ends where a line ends, so the row
    // under the reader is a line the file has rather than one it is still
    // becoming.
    if let Some(newline) = page.iter().rposition(|&byte| byte == b'\n') {
        page.truncate(newline + 1);
    }
    let page_len = page.len() as u64;
    // The page is decoded with the same answer the whole file will be, so the
    // two halves of the document do not disagree about their encoding.
    let mut preview = Document::from_bytes_with(&page, crate::lang::encoding_for_path(path));
    preview.set_path(path);
    preview.set_read_only(true);
    preview.mark_clean();

    let read = Arc::new(AtomicU64::new(0));
    let (sender, answers) = mpsc::channel();
    let counted = Arc::clone(&read);
    let wanted = path.to_path_buf();
    std::thread::spawn(move || {
        let answer = Document::from_file_tracked(&wanted, Some(&counted));
        // A receiver that has gone away means the tab was closed before the file
        // arrived, which is a legitimate thing to do and no reason to panic.
        let _ = sender.send(answer);
    });
    Ok(Opening {
        preview,
        complete: false,
        path: path.to_path_buf(),
        read,
        page: page_len,
        total,
        answers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("nn-opening-tests");
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir.join(name)
    }

    #[test]
    fn a_small_file_arrives_whole() {
        let path = temp("small.txt");
        std::fs::write(&path, "one\ntwo\n").expect("write");
        let mut opening = open(&path).expect("open");
        assert!(opening.complete);
        assert_eq!(opening.preview().text(), "one\ntwo\n");
        // Nothing is read-only about a file that is already all there, and
        // nothing was taken away from it.
        assert!(!opening.preview().is_read_only());
        assert_eq!(opening.progress(), (8, 8));
        assert!(opening.poll().is_none(), "a small file is already done");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_big_file_shows_a_first_page_and_the_rest_follows() {
        let path = temp("big.txt");
        // Two megabytes of numbered lines, so the page is a real prefix and the
        // whole thing is more than one page.
        let mut text = String::new();
        for line in 0..300_000 {
            text.push_str(&format!("line {line}\n"));
        }
        assert!(text.len() > FIRST_PAGE * 2, "the fixture is too small");
        std::fs::write(&path, &text).expect("write");
        let mut opening = open(&path).expect("open");
        assert!(!opening.complete);
        assert!(opening.preview().is_read_only(), "a page is not the file");
        // The page is a prefix, it ends on a line boundary, and it is not the
        // whole file.
        let page = opening.preview().text();
        assert!(text.starts_with(&page));
        assert!(page.ends_with('\n'));
        assert!(page.len() <= FIRST_PAGE);
        assert!(page.len() > FIRST_PAGE - 64, "the page is short: {}", page.len());
        // The count starts at the page and only ever grows from it.
        let (read, total) = opening.progress();
        assert_eq!(total, text.len() as u64);
        assert!(read >= page.len() as u64, "the page is read: {read}");
        // Then the rest turns up, and it is what `from_file` would have made.
        //
        // A deadline rather than a count of sleeps: the reader copies three
        // megabytes into the model, and on a machine running the rest of this
        // suite in parallel that is seconds rather than a fixed number of
        // tries. Six hundred of them was a six-second guess and it flaked.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut whole = None;
        while std::time::Instant::now() < deadline {
            if let Some(answer) = opening.poll() {
                whole = Some(answer.expect("read"));
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let whole = whole.expect("the reader never answered");
        assert_eq!(whole.text(), text);
        assert!(!whole.is_read_only());
        assert_eq!(opening.progress(), (text.len() as u64, text.len() as u64));
        let _ = std::fs::remove_file(&path);
    }

    /// An opening with nothing behind it, for asking what its count says.
    fn counted(page: u64, total: u64, read: u64) -> Opening {
        let (_, answers) = mpsc::channel();
        Opening {
            preview: Document::new(),
            complete: false,
            path: PathBuf::from("counted.txt"),
            read: Arc::new(AtomicU64::new(read)),
            page,
            total,
            answers,
        }
    }

    #[test]
    fn the_count_starts_at_the_page_and_arrives_with_the_reader() {
        // Nothing read yet: what the file has given up is the page.
        assert_eq!(counted(1_000, 5_000, 0).progress(), (1_000, 5_000));
        // The page counted a second time buys nothing: the thread reads the
        // file from its first byte, and the page is a prefix it will pass.
        assert_eq!(counted(1_000, 5_000, 1_000).progress(), (1_000, 5_000));
        // Past the page, the figure follows the reader.
        assert_eq!(counted(1_000, 5_000, 3_000).progress(), (3_000, 5_000));
        // At the end it is the total, and reading past the end says no more.
        assert_eq!(counted(1_000, 5_000, 5_000).progress(), (5_000, 5_000));
        assert_eq!(counted(1_000, 5_000, 9_000).progress(), (5_000, 5_000));
    }

    #[test]
    fn a_launch_gets_a_page_of_a_big_file_and_a_blank_page_for_a_name_that_is_not_there() {
        let path = temp("launch.txt");
        let mut text = String::new();
        for line in 0..300_000 {
            text.push_str(&format!("line {line}\n"));
        }
        std::fs::write(&path, &text).expect("write");
        let (page, waiting) = open_or_blank(&path).expect("open");
        // The page, with the reader for the rest behind it.
        assert!(page.is_read_only());
        assert!(page.text().len() <= FIRST_PAGE);
        assert!(text.starts_with(&page.text()));
        let mut opening = waiting.expect("a big file is still arriving");
        assert_eq!(opening.path(), path);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut whole = None;
        while std::time::Instant::now() < deadline {
            if let Some(answer) = opening.poll() {
                whole = Some(answer.expect("read"));
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(whole.expect("the reader never answered").text(), text);
        let _ = std::fs::remove_file(&path);

        // A small file is the whole answer, and a name that is not there is the
        // blank page its first save will create -- neither has a thread.
        let small = temp("launch-small.txt");
        std::fs::write(&small, "one\n").expect("write");
        let (doc, waiting) = open_or_blank(&small).expect("open");
        assert_eq!(doc.text(), "one\n");
        assert!(waiting.is_none());
        let _ = std::fs::remove_file(&small);

        let absent = temp("launch-absent.txt");
        let _ = std::fs::remove_file(&absent);
        let (doc, waiting) = open_or_blank(&absent).expect("a missing name is a page");
        assert_eq!(doc.text(), "");
        assert!(waiting.is_none());
        assert_eq!(doc.path(), Some(absent.as_path()));
    }

    #[test]
    fn a_file_that_is_not_there_is_refused_now() {
        let path = temp("absent.txt");
        let _ = std::fs::remove_file(&path);
        let error = match open(&path) {
            Ok(_) => panic!("the absent file opened"),
            Err(error) => error,
        };
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }
}
