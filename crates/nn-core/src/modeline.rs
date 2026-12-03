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

//! The encoding a file states about itself, in a comment.
//!
//! A document that is not UTF-8 usually has nowhere to put the byte-order mark
//! that would say so, and guessing from the bytes is what `Encoding::detect`
//! does with everything else. Two editors have an older answer: a *modeline*, a
//! comment near the top or the bottom that spells the encoding out. Vim reads
//! one in the first or last five lines, Emacs in a `-*- ... -*-` block on the
//! first, and Python has its own rule for the first two lines -- PEP 263 -- which
//! is the Emacs spelling without the stars.
//!
//! This module is that reading, and nothing else. It answers one question --
//! which encoding does this file claim? -- because the answer is the same
//! whether the file is being opened, reloaded or compared, and because a claim
//! is a statement rather than a guess: what to do with it is
//! [`crate::encoding::Encoding::detect`]'s decision.
//!
//! What a modeline can also say is *not* honoured here. `fileformat=dos` would
//! let a comment rewrite a file's line endings on the next save, and
//! `expandtab`, `shiftwidth` and the rest are settings a per-document comment
//! should not be able to reach. The line endings this build writes are the ones
//! the bytes already had.

use crate::encoding::Encoding;

/// How many lines at the top may hold a modeline: the first two, which is
/// PEP 263's window as well as Emacs's.
const HEAD_LINES: usize = 2;

/// How many lines at the bottom may hold one: vim's own five.
const TAIL_LINES: usize = 5;

/// How many bytes of each end are worth reading.
///
/// A modeline is a line, and a line longer than this is not one. The window is
/// what keeps the check constant on a file of any size: a hundred-megabyte log
/// is read at its two ends and nowhere else.
const WINDOW: usize = 4096;

/// The encoding `bytes` declares in a modeline, if it names one this build
/// knows.
///
/// `None` when there is no modeline, when it names no encoding, or when it names
/// one there is no table for: a file that says `fenc=klingon` is not evidence
/// for any of the forty-one sets here, and opening it as the wrong one would
/// garble text that the fallback reads correctly.
pub fn encoding(bytes: &[u8]) -> Option<Encoding> {
    let head = bytes.get(..bytes.len().min(WINDOW)).unwrap_or_default();
    let head = String::from_utf8_lossy(head);
    if let Some(encoding) = head
        .lines()
        .take(HEAD_LINES)
        .find_map(|line| declared_in(line, Place::Head))
    {
        return Some(encoding);
    }
    // The tail is taken from the bytes rather than from the head's text, so a
    // modeline at the end of a big file is read without reading the file.
    let tail = bytes.get(bytes.len().saturating_sub(WINDOW)..).unwrap_or_default();
    let tail = String::from_utf8_lossy(tail);
    let lines: Vec<&str> = tail.lines().collect();
    let from = lines.len().saturating_sub(TAIL_LINES);
    lines
        .get(from..)?
        .iter()
        .copied()
        .find_map(|line| declared_in(line, Place::Tail))
}

/// Where a line stands, because two of the three spellings only count at the top.
///
/// Vim reads a modeline at either end. Emacs reads its block on the first line,
/// and PEP 263 reads a comment on the first two -- which is why a `# coding:`
/// line in the middle of a file is a comment about coding and nothing more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Head,
    Tail,
}

/// The encoding `line` declares, in whichever of the three spellings it uses.
fn declared_in(line: &str, place: Place) -> Option<Encoding> {
    if line.is_empty() {
        return None;
    }
    // Matching is case-blind because every one of the three is written both
    // ways in the wild -- `fenc=UTF-8`, `-*- Coding: utf-8 -*-` -- and the
    // names themselves are normalised by `Encoding`'s own reader.
    let lower = line.to_ascii_lowercase();
    if let Some(encoding) = vim_modeline(&lower) {
        return Some(encoding);
    }
    if place == Place::Tail {
        return None;
    }
    emacs_modeline(&lower).or_else(|| python_modeline(&lower))
}

/// A vim modeline: `vim:` or `vim<` or `ex:` and then `fileencoding=`.
///
/// Both the short and the long spelling of the option are read, because a
/// reader who types one by hand uses the short one and a file written by vim's
/// `:mkview` holds the long one.
fn vim_modeline(lower: &str) -> Option<Encoding> {
    let marker = ["vim:", "vim<", "ex:"]
        .iter()
        .filter_map(|marker| lower.find(marker).map(|at| at + marker.len()))
        .min()?;
    let rest = lower.get(marker..)?;
    encoding_named_by(rest, &["fileencoding=", "fenc="])
}

/// An Emacs modeline: the first `-*- ... -*-` on the line, and `coding:` in it.
///
/// The block is read rather than the whole line, so a `coding:` in the prose
/// beside it is not taken for the declaration.
fn emacs_modeline(lower: &str) -> Option<Encoding> {
    let start = lower.find("-*-")? + 3;
    let rest = lower.get(start..)?;
    let body = rest.get(..rest.find("-*-")?)?;
    encoding_named_by(body, &["coding:", "coding="])
}

/// A Python modeline, PEP 263: a comment line in the first two that says
/// `coding:`.
///
/// The rule is the PEP's and not a looser one: the line has to start with `#`
/// after optional spaces, because a `coding:` anywhere else in the source is not
/// a declaration and reading it as one would make a comment change how the file
/// is decoded.
fn python_modeline(lower: &str) -> Option<Encoding> {
    let trimmed = lower.trim_start_matches([' ', '\t', '\u{c}']);
    trimmed.strip_prefix('#')?;
    encoding_named_by(trimmed, &["coding:", "coding="])
}

/// The encoding one of the `keys` in `text` names, if any of them is there.
fn encoding_named_by(text: &str, keys: &[&str]) -> Option<Encoding> {
    for key in keys {
        let Some(at) = text.find(key) else {
            continue;
        };
        let rest = text.get(at + key.len()..)?.trim_start();
        let end = rest
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.'))
            .unwrap_or(rest.len());
        let name = rest.get(..end)?;
        if name.is_empty() {
            continue;
        }
        if let Some(encoding) = Encoding::by_name(name) {
            return Some(encoding);
        }
        // A name this build has no table for is not a reason to stop: a line
        // can hold two modelines, and the second one may be one it knows.
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codepage::CodePage;

    /// `text` as the bytes of a file, which is what a document is before it has
    /// an encoding.
    fn bytes(text: &str) -> Vec<u8> {
        text.as_bytes().to_vec()
    }

    #[test]
    fn a_vim_modeline_names_the_encoding_in_either_spelling() {
        assert_eq!(
            encoding(&bytes("# vim: set fileencoding=latin1 :")),
            Some(Encoding::CodePage(CodePage::Iso8859_1))
        );
        // The short option, the other marker, and no spaces around the value.
        assert_eq!(
            encoding(&bytes("# vim: fenc=cp1252")),
            Some(Encoding::CodePage(CodePage::Windows1252))
        );
        assert_eq!(
            encoding(&bytes("# ex: fileencoding=utf-8")),
            Some(Encoding::Utf8)
        );
        // Case is the writer's business, not the reader's.
        assert_eq!(
            encoding(&bytes("# VIM: FENC=UTF-8")),
            Some(Encoding::Utf8)
        );
    }

    #[test]
    fn a_vim_modeline_is_read_at_the_end_of_a_big_file() {
        // The whole point of the window: a modeline at the foot of a file this
        // build never reads whole is still the file's statement.
        let mut text = String::new();
        for line in 0..10_000 {
            text.push_str(&format!("line {line}\n"));
        }
        text.push_str("# vim: set fileencoding=latin1 :\n");
        assert_eq!(
            encoding(&bytes(&text)),
            Some(Encoding::CodePage(CodePage::Iso8859_1))
        );
        // And one that stands in neither window is not read: vim stops where
        // this does, which is why a modeline belongs near an end.
        let mut text = String::new();
        for line in 0..40 {
            if line == 6 {
                text.push_str("# vim: set fileencoding=latin1 :\n");
            } else {
                text.push_str(&format!("line {line}\n"));
            }
        }
        assert_eq!(encoding(&bytes(&text)), None);
    }

    #[test]
    fn an_emacs_modeline_is_read_from_its_own_block() {
        assert_eq!(
            encoding(&bytes(";; -*- coding: latin-1 -*-")),
            Some(Encoding::CodePage(CodePage::Iso8859_1))
        );
        assert_eq!(
            encoding(&bytes("-*- mode: text; coding: utf-16le; -*-")),
            Some(Encoding::Utf16Le)
        );
        // A `coding:` outside the block is prose, and prose does not decide how
        // the file is read.
        assert_eq!(encoding(&bytes(";; coding: latin-1, says the note")), None);
    }

    #[test]
    fn a_python_comment_names_the_encoding_on_the_first_two_lines() {
        assert_eq!(
            encoding(&bytes("# coding: cp1252\nprint(1)\n")),
            Some(Encoding::CodePage(CodePage::Windows1252))
        );
        assert_eq!(
            encoding(&bytes("#!/usr/bin/python\n# -*- coding: latin-1 -*-\n")),
            Some(Encoding::CodePage(CodePage::Iso8859_1))
        );
        // A `coding:` that is not in a comment is not a modeline; nor is one
        // below the first two lines.
        assert_eq!(encoding(&bytes("coding: cp1252\n")), None);
        assert_eq!(
            encoding(&bytes("print(1)\nprint(2)\n# coding: cp1252\n")),
            None
        );
    }

    #[test]
    fn a_name_with_no_table_is_no_answer() {
        // Better to fall back to the bytes than to open the file as a set this
        // build cannot name -- and better than refusing to open it at all.
        assert_eq!(encoding(&bytes("# vim: fenc=klingon")), None);
        // A modeline about something else says nothing about the encoding.
        assert_eq!(encoding(&bytes("# vim: set fileformat=dos :")), None);
        assert_eq!(encoding(&bytes("# vim: set ts=4 noexpandtab :")), None);
        // Nothing at all, and a file whose ends are not text.
        assert_eq!(encoding(b""), None);
        assert_eq!(encoding(&[0xFF, 0xFE, 0x00]), None);
    }
}
