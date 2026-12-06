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

//! Text encodings.
//!
//! Three families. The Unicode ones -- UTF-8 with and without a BOM, UTF-16 in
//! both byte orders -- are variable-width and carry their own byte-order mark.
//! The single-byte legacy ones are the forty-one code pages Notepad++ lists
//! under Encoding > Character sets. The multi-byte legacy ones are the five
//! Chinese, Japanese and Korean rows, which are four sets because two of the
//! rows name the older half of a set that already contains them: GBK holds
//! every GB2312 character, and one Korean decoder reads both Windows-949 and
//! EUC-KR.
//!
//! ISO 8859-1 is not a special case here: it is one of the forty-one, and it is
//! also the fallback `detect` reaches for, because every byte maps to a character
//! and so no file is ever unreadable.
//!
//! The multi-byte sets are not written out here. Each is a state machine and a
//! table an order of magnitude larger than a single-byte page, and
//! [`encoding_rs`] has all four, tested against the Encoding Standard and pure
//! Rust with no build script. What this module keeps is the part that is a
//! decision rather than a table: which set a file is in.

use std::borrow::Cow;

use encoding_rs::{BIG5, EUC_KR, GBK, SHIFT_JIS};

use crate::codepage::CodePage;

/// How the bytes of a document map to characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Encoding {
    /// UTF-8, no byte-order mark.
    #[default]
    Utf8,
    /// UTF-8 preceded by `EF BB BF`.
    Utf8Bom,
    /// UTF-16 little-endian.
    ///
    /// `FF FE` in front of the text is what a save writes, and what
    /// [`Encoding::detect`] trusts before it looks at anything else. The mark
    /// is not required to *read* one: a file written without it has its zero
    /// bytes in every other position, which is the shape `detect` recognises.
    Utf16Le,
    /// UTF-16 big-endian, for the same reading in the other byte order.
    Utf16Be,
    /// Shift-JIS, read as Windows-31J: the Japanese set.
    ShiftJis,
    /// Big5, read as Windows-950: the traditional Chinese set.
    Big5,
    /// GB2312, read as GBK, which holds every GB2312 character.
    ///
    /// The menu row says GB2312 because that is the set the file was written
    /// in; the decoder is the wider one, so a file that strays outside the
    /// older repertoire still opens instead of filling with `U+FFFD`.
    Gb2312,
    /// EUC-KR, read as Windows-949, which is KS X 1001 plus the syllables it
    /// leaves out.
    ///
    /// One decoder for both Korean rows on the menu, because they are one set
    /// read by two names: EUC-KR is the older half of Windows-949, and a file
    /// written in either decodes correctly through the wider table.
    EucKr,
    /// A single-byte code page.
    ///
    /// One variant rather than forty-one because they differ only in their
    /// table: `bom`, `detect` and the shape of `decode` are the same for all of
    /// them, and forty-one variants would mean forty-one arms in every match.
    CodePage(CodePage),
}

impl Encoding {
    /// The byte-order mark this encoding writes, if any.
    pub const fn bom(self) -> &'static [u8] {
        match self {
            Encoding::Utf8 => &[],
            Encoding::Utf8Bom => &[0xEF, 0xBB, 0xBF],
            Encoding::Utf16Le => &[0xFF, 0xFE],
            Encoding::Utf16Be => &[0xFE, 0xFF],
            // The multi-byte sets are never marked: a byte-order mark is a
            // Unicode idea, and a file in one of them has no bytes to spare.
            Encoding::ShiftJis
            | Encoding::Big5
            | Encoding::Gb2312
            | Encoding::EucKr
            | Encoding::CodePage(_) => &[],
        }
    }

    /// Name as shown in the status bar.
    pub const fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::ShiftJis => "Shift-JIS",
            Encoding::Big5 => "Big5",
            Encoding::Gb2312 => "GB2312",
            Encoding::EucKr => "EUC-KR",
            Encoding::CodePage(page) => page.name(),
        }
    }

    /// The word a settings file stores for this set.
    ///
    /// The four fixed sets have the names this file uses; a code page is stored
    /// under its own name normalised, so `ISO 8859-1` is `iso88591`. Short
    /// because a settings line is read by people, and stable because the name
    /// of a set does not change when another set is added above it.
    pub fn key(self) -> String {
        match self {
            Encoding::Utf8 => "utf-8".to_string(),
            Encoding::Utf8Bom => "utf-8-bom".to_string(),
            Encoding::Utf16Le => "utf-16-le".to_string(),
            Encoding::Utf16Be => "utf-16-be".to_string(),
            // A multi-byte set is stored under its own name normalised, like a
            // code page: `Shift-JIS` is `shiftjis`, which is the word the menu
            // row and the settings line share.
            Encoding::ShiftJis
            | Encoding::Big5
            | Encoding::Gb2312
            | Encoding::EucKr => normalise_name(self.name()),
            Encoding::CodePage(page) => normalise_name(page.name()),
        }
    }

    /// The set `key` names, if it names one. The inverse of [`Encoding::key`].
    pub fn from_key(key: &str) -> Option<Encoding> {
        match normalise_name(key).as_str() {
            "utf8bom" => return Some(Encoding::Utf8Bom),
            "utf16le" => return Some(Encoding::Utf16Le),
            "utf16be" => return Some(Encoding::Utf16Be),
            _ => {}
        }
        encoding_by_name(key)
    }

    /// Identifies the encoding of `bytes`.
    ///
    /// The order is the order of how much each rule's evidence is worth:
    ///
    /// 1. A byte-order mark. The writer put it there to be found.
    /// 2. The shape of UTF-16 without a mark: a zero byte in every other
    ///    position and text between. That is a proof about the bytes, and it has
    ///    to be asked before UTF-8 -- a UTF-16 file of ASCII text *is* valid
    ///    UTF-8, because a NUL is a character, which is exactly how such a file
    ///    used to open as text with a hole between every letter.
    /// 3. Valid UTF-8, which is a proof that the bytes are UTF-8.
    /// 4. A declaration the file makes about itself. A statement, not a proof:
    ///    a file can be wrong about what it is.
    /// 5. The language's hint, which is the same kind of statement.
    /// 6. The four multi-byte layouts, whose byte shapes are the best guess
    ///    available for a file that says nothing.
    /// 7. Windows-1252 against ISO 8859-1 on the eleven bytes that differ, then
    ///    Latin-1, which can represent any byte sequence without loss.
    ///
    /// The second step reads four kilobytes, once, on the bytes already in
    /// memory, and decodes nothing: it counts where the zeros and the characters
    /// fall, which is what makes it cheap enough to always run.
    pub fn detect(bytes: &[u8]) -> Self {
        Encoding::detect_with(bytes, None)
    }

    /// `detect`, with a `hint` standing in for the guess.
    ///
    /// A hint is what the file's language knows: MS-DOS Style names OEM-US
    /// (CP437), because a release note is written in it, and a byte in the
    /// drawable range is that language's frame rather than the Windows-1252
    /// punctuation the last two rules would read it as. It ranks where a
    /// declaration does -- below the three proofs about the bytes (a mark, the
    /// shape of UTF-16, and valid UTF-8), and above the multi-byte layouts,
    /// which are guesses.
    pub fn detect_with(bytes: &[u8], hint: Option<Encoding>) -> Self {
        if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            return Encoding::Utf8Bom;
        }
        if bytes.starts_with(&[0xFF, 0xFE]) {
            return Encoding::Utf16Le;
        }
        if bytes.starts_with(&[0xFE, 0xFF]) {
            return Encoding::Utf16Be;
        }
        // A mark is the writer's statement; this is the reader's proof, and it
        // is the one rule that has to stand in front of the UTF-8 check: a
        // UTF-16 file of ASCII text is NULs in every other byte, and a NUL is a
        // valid UTF-8 character, so validating first opens the file as text with
        // a hole between every letter. It ranks under the mark because a mark is
        // deliberate and a shape can be a coincidence in a binary; it ranks over
        // everything else because none of the other rules is a proof.
        if let Some(order) = Encoding::utf16_shape(bytes) {
            return order;
        }
        if std::str::from_utf8(bytes).is_ok() {
            return Encoding::Utf8;
        }
        // Text that is not valid UTF-8 falls back to ISO 8859-1 -- every byte
        // maps to a character, so the file always opens -- unless the file says
        // otherwise about itself. A declaration is a statement; the fallback is
        // a guess.
        if let Some(declared) = Encoding::declared(bytes) {
            return declared;
        }
        if let Some(hint) = hint {
            return hint;
        }
        // Then the multi-byte sets, whose byte layouts are structured enough to
        // recognise, and before the single-byte guesses below: a Shift-JIS file
        // read as ISO 8859-1 is the mojibake this entry was written about, and
        // the menu is not a route out of it unless the reader already suspects
        // the answer.
        if let Some(multi) = Encoding::detected_multibyte(bytes) {
            return multi;
        }
        // Windows-1252 and ISO 8859-1 agree on every byte but eleven of them, and
        // those eleven are the reason a file from a Windows editor opens with
        // punctuation that reads as line noise: a curly apostrophe, an em dash, a
        // euro sign. A byte in that range is the file saying which side of the
        // Atlantic it was written on, and one pass over the bytes -- on a file
        // that has already failed the UTF-8 check -- is cheap enough to always
        // run, which is why there is no preference to turn it off.
        if Encoding::has_windows1252_byte(bytes) {
            return Encoding::CodePage(CodePage::Windows1252);
        }
        Encoding::CodePage(CodePage::Iso8859_1)
    }

    /// The byte order `bytes` are written in, when their shape says so with no
    /// mark to say it.
    ///
    /// Text in UTF-16 has a zero byte in every other position, because its
    /// characters are mostly below `U+0100`, and the two byte orders put those
    /// zeros on opposite sides: `A\0B\0` is little-endian and `\0A\0B` is
    /// big-endian. Four zeros on one side and four printable characters on the
    /// other is eight characters of text, and a binary that arranged itself that
    /// way for eight bytes would be a one-in-2^64 accident -- but the fourth
    /// zero is the point at which the coincidence stops being the explanation,
    /// which is why the refusal below a run is part of the rule and not a
    /// rounding: an ordinary binary holds a NUL or two, and a file with one NUL
    /// in it is not a file with a NUL between every character.
    ///
    /// The zero side may hold a few zeros itself -- an astral character is two
    /// surrogates and one of its four bytes is zero, and a file can end in a
    /// binary tail -- so the rule allows one in sixty-four of the window. What
    /// it will not do is read a file whose characters have no zero byte at all:
    /// mostly CJK, whose high bytes are printable ASCII and whose low bytes are
    /// often nonzero. Such a file reads plausibly in either order, so the shape
    /// leaves it to the Encoding menu rather than guessing half the time.
    ///
    /// Four kilobytes, not the whole buffer, and no decoding: the answer is in
    /// the first page of text, and a large file should not be walked twice to
    /// learn what its first line already said.
    pub(crate) fn utf16_shape(bytes: &[u8]) -> Option<Encoding> {
        let window = &bytes[..bytes.len().min(Self::UTF16_SNIFF)];
        if window.len() < 2 * Self::UTF16_ENOUGH {
            return None;
        }
        let mut zeros = [0usize; 2];
        let mut text = [0usize; 2];
        for (at, &byte) in window.iter().enumerate() {
            let side = at % 2;
            if byte == 0 {
                zeros[side] += 1;
            } else if Self::is_text_byte(byte) {
                text[side] += 1;
            }
        }
        let allowance = window.len() / Self::UTF16_TEXT_SIDE_ALLOWANCE;
        // Little-endian puts the character first and the zero second, which is
        // the order Windows writes and so the one asked first.
        if zeros[1] >= Self::UTF16_ENOUGH && text[0] >= Self::UTF16_ENOUGH && zeros[0] <= allowance {
            return Some(Encoding::Utf16Le);
        }
        if zeros[0] >= Self::UTF16_ENOUGH && text[1] >= Self::UTF16_ENOUGH && zeros[1] <= allowance {
            return Some(Encoding::Utf16Be);
        }
        None
    }

    /// The multi-byte set `bytes` are written in, when the shape of the bytes
    /// says so.
    ///
    /// Every candidate has to decode the whole buffer with no replacement
    /// character in it -- one broken pair anywhere and this is not that set's
    /// file. Past that the three answers are asked for in the order of how much
    /// their evidence is worth:
    ///
    /// - Japanese, because kana appear in Japanese and in nothing else. Two of
    ///   them in a file are as near to a proof as a guess about bytes gets, and
    ///   the rest of the file may be kanji this build cannot place.
    /// - Korean, because Hangul text is Hangul *and nothing else*: read the same
    ///   bytes as Korean and a Chinese sentence comes back as a mixture of
    ///   syllables, jamo and symbols, while a Korean sentence comes back as
    ///   syllables, spaces and full stops. So the test is that every non-ASCII
    ///   character of the Korean reading is a syllable, which no Chinese file
    ///   passes and an ordinary Korean one does.
    /// - Chinese, which is the pair validation cannot separate: the common
    ///   characters of both sets are two bytes with a lead in `0xA1..=0xF9`, and
    ///   most such pairs are defined in both tables. It is settled on the one
    ///   pattern that differs: GB2312 keeps every pair inside `0xA1..=0xFE`, and
    ///   Big5 spends the trailers `0x40..=0x7E` on the characters it uses most.
    ///
    /// This is a guess about which of four byte layouts a file was written in,
    /// meant to be right for the ordinary file rather than for every file: a
    /// Japanese page of nothing but kanji reads as Chinese, a mainline file that
    /// uses a GBK trailer below `0xA1` reads as Big5. The Encoding menu is the
    /// correction, which is why this only ever runs on a file that no
    /// declaration and no byte-order mark has already named.
    fn detected_multibyte(bytes: &[u8]) -> Option<Encoding> {
        if script_evidence(bytes, Encoding::ShiftJis, is_kana) >= CJK_ENOUGH {
            return Some(Encoding::ShiftJis);
        }
        if pure_script_evidence(bytes, Encoding::EucKr, is_hangul) >= CJK_ENOUGH {
            return Some(Encoding::EucKr);
        }
        chinese_set(bytes)
    }

    /// The decoder a multi-byte set reads and writes through, and `None` for
    /// every set this build maps itself.
    const fn multibyte(self) -> Option<&'static encoding_rs::Encoding> {
        match self {
            Encoding::ShiftJis => Some(SHIFT_JIS),
            Encoding::Big5 => Some(BIG5),
            // GB2312 is a subset of GBK, and the decoder for the wider set reads
            // every file the narrower one can be written in.
            Encoding::Gb2312 => Some(GBK),
            // Encoding-rs's EUC-KR *is* the Windows-949 table -- the Encoding
            // Standard's `euc-kr` label points at it -- so the two Korean rows
            // on the menu are one decoder.
            Encoding::EucKr => Some(EUC_KR),
            _ => None,
        }
    }

    /// Whether `bytes` hold a byte Windows-1252 gives a character and ISO 8859-1
/// does not.
///
/// The two sets are identical below 0x80 and above 0x9F, and differ in the
/// thirty-two bytes that ISO 8859-1 calls C1 controls: Windows-1252 spends
/// twenty-seven of them on quotation marks, dashes, the euro sign, and the letters
/// of a few Western languages. The five it leaves undefined -- 0x81, 0x8D, 0x8F,
/// 0x90, 0x9D -- are not counted here, because a file holding one of those is
/// telling us nothing.
fn has_windows1252_byte(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .any(|&byte| matches!(byte, 0x80 | 0x82..=0x8C | 0x8E | 0x91..=0x9C | 0x9E | 0x9F))
}

/// How many zero bytes on one side of the pairs, and how many characters on the
/// other, make a file UTF-16-shaped.
///
/// Four, not one: a NUL is ordinary in a binary, and a file that holds one is
/// not a file with a NUL between every character. Eight bytes of text is also
/// short enough that an ordinary `hello` written on Windows is still read.
pub(crate) const UTF16_ENOUGH: usize = 4;

/// How much of the file the shape is read from.
///
/// The same four kilobytes a declaration is read from, for the same reason: the
/// answer is in the first page, and a large file should not be walked twice.
pub(crate) const UTF16_SNIFF: usize = 4096;

/// How many zeros the character side may hold, as a fraction of the window.
///
/// One in sixty-four: an astral character spends one zero per four bytes, and a
/// file can end in a binary tail. A file whose characters are *made* of zeros is
/// the other byte order read backwards, and that is what this refuses.
const UTF16_TEXT_SIDE_ALLOWANCE: usize = 64;

/// Whether `byte` is text in the sense the UTF-16 shape cares about.
///
/// The ASCII a Windows text file is made of, and the three whitespace controls.
/// Anything else on the character side is neither evidence for the shape nor
/// against it: an accented letter is one non-zero byte in a pair of them.
fn is_text_byte(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | b'\r') || (0x20..0x7F).contains(&byte)
}

/// The encoding a document declares about itself in its first bytes.
    ///
    /// XML says it in the declaration -- `<?xml version="1.0"
    /// encoding="ISO-8859-1"?>` -- and HTML in a `meta` element. Both are
    /// written in ASCII whatever the rest of the file is, which is the whole
    /// point: the declaration has to be readable before the body can be
    /// decoded. `None` when there is no declaration, or when it names a set this
    /// build has no table for -- guessing the wrong set is worse than saying the
    /// obvious one.
    pub fn declared(bytes: &[u8]) -> Option<Encoding> {
        // The declaration is in the first kilobyte or it is nowhere: no real
        // document spends more than that before it says what it is.
        let head = bytes.get(..bytes.len().min(1024))?;
        let text = String::from_utf8_lossy(head).to_ascii_lowercase();
        if let Some(name) = xml_declaration_encoding(&text).or_else(|| meta_charset(&text)) {
            if let Some(encoding) = encoding_by_name(&name) {
                return Some(encoding);
            }
        }
        // Then the comment at one end of the file, which is where an editor
        // that has no declaration to write puts the same statement.
        crate::modeline::encoding(bytes)
    }

    /// The encoding a document's own name for it selects.
    ///
    /// The one table both the declarations inside a file and the modelines in a
    /// comment are read through, so `utterly latin1` and `&#233;`'s document
    /// cannot disagree about what `latin1` means. Case, spaces and the dashes a
    /// writer happens to use are not part of the name.
    pub fn by_name(name: &str) -> Option<Encoding> {
        encoding_by_name(name)
    }

    /// Decodes `bytes` into text, borrowing them when they need no change.
    ///
    /// Invalid sequences become `U+FFFD` rather than failing: an editor must
    /// always be able to open a file. Nothing is copied for the case that
    /// matters -- valid UTF-8 with no BOM, which is most files -- so a large
    /// document is not copied whole just to be handed to the rope.
    pub fn decode(self, bytes: &[u8]) -> Cow<'_, str> {
        let body = bytes.strip_prefix(self.bom()).unwrap_or(bytes);
        match self {
            Encoding::Utf8 | Encoding::Utf8Bom => String::from_utf8_lossy(body),
            Encoding::CodePage(page) => {
                let high = page.high();
                let decoded: String = body
                    .iter()
                    .map(|&b| {
                        if b < 0x80 {
                            b as char
                        } else {
                            high[(b - 0x80) as usize]
                        }
                    })
                    .collect();
                Cow::Owned(decoded)
            }
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let units = body.chunks_exact(2).map(|pair| {
                    if self == Encoding::Utf16Le {
                        u16::from_le_bytes([pair[0], pair[1]])
                    } else {
                        u16::from_be_bytes([pair[0], pair[1]])
                    }
                });
                let decoded: String = char::decode_utf16(units)
                    .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect();
                Cow::Owned(decoded)
            }
            Encoding::ShiftJis | Encoding::Big5 | Encoding::Gb2312 | Encoding::EucKr => {
                // A sequence the set does not define becomes `U+FFFD` here too,
                // which is the promise every other arm makes: an editor opens
                // the file and shows the page, and the reader can see that
                // something in it is not text. No BOM handling, because these
                // sets have no mark to handle.
                let (text, _) = self
                    .multibyte()
                    .expect("a multi-byte set has a decoder")
                    .decode_without_bom_handling(body);
                text
            }
        }
    }

    /// Encodes `text`, prefixing the BOM when this encoding has one.
    pub fn encode(self, text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() + self.bom().len());
        out.extend_from_slice(self.bom());
        match self {
            Encoding::Utf8 | Encoding::Utf8Bom => out.extend_from_slice(text.as_bytes()),
            Encoding::CodePage(page) => {
                // A reverse table built once per save rather than a scan of the
                // forward one per character: 128 inserts against a linear search
                // of 128 for every character in the file.
                let high = page.high();
                let mut reverse = std::collections::HashMap::with_capacity(128);
                for (index, &c) in high.iter().enumerate() {
                    // A byte the mapping leaves undefined decodes to U+FFFD, and
                    // encoding that back would be a lie: it is not in the set.
                    if c != char::REPLACEMENT_CHARACTER {
                        reverse.entry(c).or_insert(0x80 + index as u8);
                    }
                }
                for c in text.chars() {
                    if (c as u32) < 0x80 {
                        out.push(c as u8);
                    } else {
                        out.push(reverse.get(&c).copied().unwrap_or(b'?'));
                    }
                }
            }
            Encoding::Utf16Le | Encoding::Utf16Be => {
                for unit in text.encode_utf16() {
                    out.extend_from_slice(&if self == Encoding::Utf16Le {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    });
                }
            }
            Encoding::ShiftJis | Encoding::Big5 | Encoding::Gb2312 | Encoding::EucKr => {
                out.extend_from_slice(&encode_multibyte(self, text));
            }
        }
        out
    }
}

/// How many characters of one script make a file that script's set.
///
/// Two, not one. A pair of adjacent high bytes is one character of some
/// multi-byte set whatever they were meant to be -- `0xE9 0xE9` is `éé` in
/// ISO 8859-1 and one Hangul syllable in EUC-KR -- and one accented French word
/// must not open as Korean. Two are two pairs in a row and one word of prose,
/// which is the point where the coincidence runs out.
const CJK_ENOUGH: usize = 2;

/// How many characters of `script` the bytes hold once decoded as `encoding`.
///
/// Zero when the set cannot read the bytes at all, which is what makes the
/// answer evidence rather than a guess: a byte sequence that leaves a
/// replacement character behind is not this set's file.
fn script_evidence(bytes: &[u8], encoding: Encoding, script: fn(char) -> bool) -> usize {
    decode_clean(bytes, encoding).map_or(0, |text| {
        text.chars().filter(|&ch| script(ch)).count()
    })
}

/// `bytes` decoded as `encoding`, or `None` when the set cannot read all of it.
fn decode_clean(bytes: &[u8], encoding: Encoding) -> Option<Cow<'_, str>> {
    encoding
        .multibyte()?
        .decode_without_bom_handling_and_without_replacement(bytes)
}

/// How many characters of `script` the bytes hold, when it holds nothing else.
///
/// The test that separates Korean from the two Chinese sets: read Chinese bytes
/// as Korean and the answer is a mixture -- a syllable out of the Windows-949
/// extension, a jamo, a symbol, an ideograph that came through whole -- while
/// read Korean bytes as Korean and every character above ASCII is a syllable.
/// So a reading with anything else in it is not Korean, whatever else it holds,
/// and counts for nothing here.
fn pure_script_evidence(bytes: &[u8], encoding: Encoding, script: fn(char) -> bool) -> usize {
    decode_clean(bytes, encoding).map_or(0, |text| {
        let mut count = 0;
        for ch in text.chars() {
            if ch.is_ascii() {
                continue;
            }
            if !script(ch) {
                return 0;
            }
            count += 1;
        }
        count
    })
}

/// Which of the two Chinese sets the bytes belong to, when either reads them.
///
/// The pair is the one place where validation cannot decide: the common
/// characters of both sets are two bytes with a lead in `0xA1..=0xF9`, and most
/// such pairs are defined in both tables, so a Big5 sentence and a GB2312
/// sentence of the same length both decode cleanly either way. What does not
/// overlap is the trailers: GB2312 keeps every pair inside `0xA1..=0xFE`, and
/// Big5 spends `0x40..=0x7E` on the characters it uses most, which is a byte
/// range a GB2312 file never holds. So a file with one short trailer is Big5,
/// and everything else that reads as both is the mainland set -- the more
/// common of the two, and the one whose decoder is a superset.
fn chinese_set(bytes: &[u8]) -> Option<Encoding> {
    let simplified = script_evidence(bytes, Encoding::Gb2312, is_ideograph);
    let traditional = script_evidence(bytes, Encoding::Big5, is_ideograph);
    if traditional >= CJK_ENOUGH && has_short_trail(bytes) {
        return Some(Encoding::Big5);
    }
    if simplified >= CJK_ENOUGH {
        return Some(Encoding::Gb2312);
    }
    (traditional >= CJK_ENOUGH).then_some(Encoding::Big5)
}

/// Whether any two-byte pair in `bytes` has a trailer in `0x40..=0x7E`.
///
/// Only asked of bytes that a set has already decoded without replacement, so
/// every high byte starts a pair: a pair cannot be broken, and a lone high byte
/// cannot be read as one.
fn has_short_trail(bytes: &[u8]) -> bool {
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] < 0x80 {
            index += 1;
            continue;
        }
        match bytes.get(index + 1) {
            Some(&trail) if (0x40..=0x7E).contains(&trail) => return true,
            Some(_) => index += 2,
            None => return false,
        }
    }
    false
}

/// Whether `ch` is kana: the script that says a file is Japanese.
///
/// The halfwidth forms are left out on purpose. Single bytes in `0xA1..=0xDF`
/// are all halfwidth katakana to Shift-JIS, and they are also the accented
/// letters and guillemets of Western Europe to ISO 8859-1: a French file that
/// quotes a word would otherwise open as Japanese. A file of nothing but
/// halfwidth kana opens as Latin-1 and the menu's row corrects it, which is the
/// trade for not opening every quoted French sentence upside down.
fn is_kana(ch: char) -> bool {
    matches!(ch, '\u{3040}'..='\u{30FF}')
}

/// Whether `ch` is a Hangul syllable or a jamo: the script that says Korean.
fn is_hangul(ch: char) -> bool {
    matches!(ch, '\u{AC00}'..='\u{D7A3}' | '\u{1100}'..='\u{11FF}')
}

/// Whether `ch` is a CJK ideograph, in the unified block or the extension the
/// rarer characters live in. What the two Chinese sets have in common, which is
/// why it can only say "one of them" on its own.
fn is_ideograph(ch: char) -> bool {
    matches!(ch, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}')
}

/// `text` in a multi-byte set, with `?` wherever the set has no character.
///
/// [`encoding_rs`] writes a character it cannot map as an HTML numeric reference
/// -- `&#29483;` for a cat in Big5 -- because the Encoding Standard is about web
/// forms and a form has to carry the value somewhere. A file is not a form: the
/// reference would be text the reader never typed, and it would read back as
/// seven characters the next time the file opened. So the fallback here is the
/// one the single-byte arm uses, a `?` per character, and the rest of the file is
/// written unchanged.
///
/// The per-character pass only runs on a file that has one of them. A save of a
/// file with nothing unmappable in it -- which is nearly every save -- pays one
/// call and no correction.
fn encode_multibyte(encoding: Encoding, text: &str) -> Vec<u8> {
    let codec = encoding
        .multibyte()
        .expect("a multi-byte set has a decoder");
    let (bytes, _, unmappable) = codec.encode(text);
    if !unmappable {
        return bytes.into_owned();
    }
    let mut out = Vec::with_capacity(bytes.len());
    for ch in text.chars() {
        let mut buffer = [0u8; 4];
        let (bytes, _, unmappable) = codec.encode(ch.encode_utf8(&mut buffer));
        if unmappable {
            out.push(b'?');
        } else {
            out.extend_from_slice(&bytes);
        }
    }
    out
}

/// The `encoding` of an XML declaration at the start of `text`.
fn xml_declaration_encoding(text: &str) -> Option<String> {
    let rest = text.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    let rest = rest.strip_prefix("<?xml")?;
    let end = rest.find("?>")?;
    let declaration = rest.get(..end)?;
    attribute_value(declaration, "encoding")
}

/// The charset of the first `meta` element in `text` that names one.
///
/// Both spellings are read: `<meta charset="...">` and the older
/// `<meta http-equiv="Content-Type" content="text/html; charset=...">`, which
/// carries it inside an attribute value.
fn meta_charset(text: &str) -> Option<String> {
    let mut at = 0;
    while let Some(found) = text.get(at..)?.find("<meta") {
        let start = at + found;
        let end = start + text.get(start..)?.find('>')?;
        let tag = text.get(start..end)?;
        if let Some(value) = attribute_value(tag, "charset") {
            return Some(value);
        }
        at = end;
    }
    None
}

/// The value of the attribute called `name` in `tag`, quoted or not.
///
/// `tag` is lowercase, because its caller lowercased it: HTML attribute names
/// are case-insensitive and this build has one copy of the search, not two.
fn attribute_value(tag: &str, name: &str) -> Option<String> {
    let at = tag.find(name)?;
    let rest = tag.get(at + name.len()..)?.trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let first = rest.chars().next()?;
    if first == '"' || first == '\'' {
        let body = rest.get(1..)?;
        let end = body.find(first)?;
        return Some(body.get(..end)?.to_string());
    }
    let value: String = rest
        .chars()
        .take_while(|ch| !ch.is_whitespace() && *ch != '>' && *ch != ';')
        .collect();
    (!value.is_empty()).then_some(value)
}

/// The set `name` declares, under the spellings documents use.
fn encoding_by_name(name: &str) -> Option<Encoding> {
    let wanted = normalise_name(name);
    match wanted.as_str() {
        "utf8" | "ascii" | "usascii" | "ansix341968" => return Some(Encoding::Utf8),
        "utf16" | "utf16le" => return Some(Encoding::Utf16Le),
        "utf16be" => return Some(Encoding::Utf16Be),
        _ => {}
    }
    let wanted = match wanted.as_str() {
        // ISO 8859-1 under the number IBM gave it, which some documents use.
        "cp819" | "ibm819" => "iso88591".to_string(),
        "latin1" | "l1" => "iso88591".to_string(),
        "latin2" | "l2" => "iso88592".to_string(),
        "latin9" => "iso885915".to_string(),
        other => other.to_string(),
    };
    // The five multi-byte rows, under the names a document or a settings line
    // writes them as. The Korean pair is deliberately one answer: the two rows
    // are one decoder, so `euc-kr` and `windows-949` cannot disagree.
    match wanted.as_str() {
        "shiftjis" | "sjis" | "mskanji" | "windows31j" | "cp932" => {
            return Some(Encoding::ShiftJis)
        }
        "big5" | "csbig5" | "windows950" | "cp950" => return Some(Encoding::Big5),
        "gb2312" | "gbk" | "csgb2312" | "cp936" => return Some(Encoding::Gb2312),
        "euckr" | "cseuckr" | "ksc56011987" | "ksc5601" | "windows949" | "cp949"
        | "korean" => return Some(Encoding::EucKr),
        _ => {}
    }
    if let Some(page) = page_named(&wanted) {
        return Some(Encoding::CodePage(page));
    }
    // `cp1252` and `ibm850` are the same sets under the names a browser or an
    // editor is as likely to write as the one this build lists.
    if let Some(rest) = wanted.strip_prefix("cp").or_else(|| wanted.strip_prefix("ibm")) {
        for prefix in ["oem", "windows", "mac"] {
            if let Some(page) = page_named(&format!("{prefix}{rest}")) {
                return Some(Encoding::CodePage(page));
            }
        }
    }
    None
}

/// The page whose name normalises to `wanted`.
fn page_named(wanted: &str) -> Option<CodePage> {
    CodePage::ALL
        .into_iter()
        .find(|page| normalise_name(page.name()) == wanted)
}

/// `name` with everything but its letters and digits removed, lowercased.
///
/// `ISO-8859-15`, `iso_8859_15` and `ISO 8859-15` are one set written three
/// ways, and a document writes whichever its editor wrote. A name that carries
/// a description after a colon -- the table has `OEM-US : CP437` and
/// `OEM 860 : Portuguese` -- is read by its part that holds a digit, because
/// that part is the number and the rest is a note.
fn normalise_name(name: &str) -> String {
    let head = name.split(':').next().unwrap_or(name);
    let tail = name.rsplit(':').next().unwrap_or(name);
    let chosen = if tail.chars().any(|ch| ch.is_ascii_digit()) {
        tail
    } else {
        head
    };
    chosen
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_boms() {
        assert_eq!(Encoding::detect(b"\xEF\xBB\xBFhi"), Encoding::Utf8Bom);
        assert_eq!(Encoding::detect(b"\xFF\xFEh\x00"), Encoding::Utf16Le);
        assert_eq!(Encoding::detect(b"\xFE\xFF\x00h"), Encoding::Utf16Be);
    }

    #[test]
    fn detects_plain_utf8() {
        assert_eq!(Encoding::detect("héllo".as_bytes()), Encoding::Utf8);
    }

    /// `text` as UTF-16 in `order`, with no byte-order mark.
    fn utf16(text: &str, order: Encoding) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in text.encode_utf16() {
            out.extend_from_slice(&if order == Encoding::Utf16Be {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            });
        }
        out
    }

    #[test]
    fn utf16_without_a_mark_is_read_from_the_shape_of_its_bytes() {
        let text = "a file from a Windows share\nline two\n";
        let le = utf16(text, Encoding::Utf16Le);
        let be = utf16(text, Encoding::Utf16Be);
        // The reason the shape is asked before the UTF-8 check: a NUL is a
        // character, so both of these files are valid UTF-8 and used to open as
        // text with a hole between every letter.
        assert!(std::str::from_utf8(&le).is_ok());
        assert!(std::str::from_utf8(&be).is_ok());
        assert_eq!(Encoding::detect(&le), Encoding::Utf16Le);
        assert_eq!(Encoding::detect(&be), Encoding::Utf16Be);
        // The side the zeros land on is the byte order, and what is detected
        // decodes to the text that was written.
        assert_ne!(Encoding::detect(&le), Encoding::detect(&be));
        assert_eq!(Encoding::Utf16Le.decode(&le), text);
        assert_eq!(Encoding::Utf16Be.decode(&be), text);
    }

    #[test]
    fn a_nul_or_two_is_not_a_utf16_file() {
        // One NUL is ordinary in a binary and proves nothing: the run has to be
        // long enough that coincidence is no longer the explanation.
        assert_eq!(Encoding::detect(b"notes\0and more notes\n"), Encoding::Utf8);
        assert_eq!(Encoding::detect(b"a\0b\0"), Encoding::Utf8);
        // Four zeros but no text between them is not text either: the shape is
        // a zero side *and* a character side.
        assert_eq!(Encoding::detect(b"\0\0\0\0\0\0\0\0"), Encoding::Utf8);
        // A header with its NULs where a binary puts them, and a length field
        // that is only zero once.
        assert!(!matches!(
            Encoding::detect(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
            Encoding::Utf16Le | Encoding::Utf16Be
        ));
        // A short file is left alone rather than guessed at: two characters of
        // UTF-16 are two zeros, under the run that makes it a proof.
        assert_eq!(Encoding::detect(b"h\0i\0"), Encoding::Utf8);
    }

    #[test]
    fn the_mark_outranks_the_shape_and_the_shape_outranks_a_hint() {
        let oem = Some(Encoding::CodePage(CodePage::Oem437));
        let le = utf16("hello, world\n", Encoding::Utf16Le);
        // A proof about the bytes outranks what the kind of file says, which is
        // where a declaration and a hint already stood.
        assert_eq!(Encoding::detect_with(&le, oem), Encoding::Utf16Le);
        // And a mark outranks the shape: it is the writer's own word, and the
        // shape is a reading of bytes the writer did not label.
        let mut marked = vec![0xFF, 0xFE];
        marked.extend_from_slice(&utf16("hello, world\n", Encoding::Utf16Be));
        assert_eq!(Encoding::detect(&marked), Encoding::Utf16Le);
    }

    #[test]
    fn a_utf16_file_on_disk_is_not_streamed_through_as_utf8() {
        // The reader's case rather than the decoder's: `from_file` streams the
        // file when its bytes are valid UTF-8, and a UTF-16 file of ASCII text
        // is exactly that, so the streamer has to notice the shape and hand the
        // bytes to `detect` instead. Without the check in the loader this file
        // opens with a NUL between every letter.
        let path = std::env::temp_dir().join(format!(
            "npp-utf16-shape-{}-{}.txt",
            std::process::id(),
            std::line!()
        ));
        let text = "a file from a share\nand its second line\n";
        std::fs::write(&path, utf16(text, Encoding::Utf16Le)).expect("the file");
        let doc = crate::Document::from_file(&path).expect("the document");
        assert_eq!(doc.encoding(), Encoding::Utf16Le);
        assert_eq!(doc.line(0), "a file from a share");
        assert_eq!(doc.line(1), "and its second line");
        // And the other byte order, on its own file.
        std::fs::write(&path, utf16(text, Encoding::Utf16Be)).expect("the file");
        let doc = crate::Document::from_file(&path).expect("the document");
        assert_eq!(doc.encoding(), Encoding::Utf16Be);
        assert_eq!(doc.line(0), "a file from a share");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_document_of_utf16_without_a_mark_opens_as_its_text() {
        // The reader's case end to end: the tab shows the lines, not a NUL
        // between every character, and the status bar names the byte order.
        let text = "one line\na second line\n";
        let doc = crate::Document::from_bytes(&utf16(text, Encoding::Utf16Le));
        assert_eq!(doc.encoding(), Encoding::Utf16Le);
        assert_eq!(doc.line(0), "one line");
        assert_eq!(doc.line(1), "a second line");
        // The shape decides the text, not the line endings: the bytes carry LF,
        // which is what the document reports.
        assert_eq!(doc.eol(), crate::EolMode::Lf);
    }

    #[test]
    fn a_hint_ranks_below_a_proof_and_above_a_guess() {
        let oem = Some(Encoding::CodePage(CodePage::Oem437));
        // A BOM is about the bytes and outranks what the kind of file says.
        assert_eq!(
            Encoding::detect_with(b"\xFF\xFEh\x00", oem),
            Encoding::Utf16Le
        );
        // So does text that really is UTF-8.
        assert_eq!(Encoding::detect_with("héllo".as_bytes(), oem), Encoding::Utf8);
        // Without either, the hint stands where a declaration stands.
        assert_eq!(
            Encoding::detect_with(b"\xC9\xCD\xBB", oem),
            Encoding::CodePage(CodePage::Oem437)
        );
        assert_eq!(
            Encoding::detect_with(b"\x89PNG\r\n", oem),
            Encoding::CodePage(CodePage::Oem437),
            "a hint is not asked whether the bytes look like text"
        );
        // No hint is the guess `detect` has always made.
        assert_eq!(
            Encoding::detect_with(b"\xC9\xCD\xBB", None),
            Encoding::CodePage(CodePage::Iso8859_1)
        );
    }

    #[test]
    fn falls_back_to_latin1() {
        assert_eq!(
            Encoding::detect(&[0xE9, 0xFF]),
            Encoding::CodePage(CodePage::Iso8859_1)
        );
    }

    /// A declaration is ASCII even when the body is not, which is why it can be
    /// read before the body has been decoded.
    #[test]
    fn a_file_that_is_not_utf8_is_read_as_the_set_it_declares() {
        let xml = b"<?xml version=\"1.0\" encoding=\"ISO-8859-15\"?><a>\xA4</a>";
        assert_eq!(
            Encoding::detect(xml),
            Encoding::CodePage(CodePage::Iso8859_15)
        );
        // The one character that tells ISO 8859-15 from ISO 8859-1: a euro at
        // 0xA4, where 8859-1 has a currency sign.
        assert!(Encoding::detect(xml).decode(xml).contains('\u{20ac}'));
        let html =
            b"<html><head><meta charset=\"windows-1252\"></head><body>\x93hi\x94</body></html>";
        assert_eq!(
            Encoding::detect(html),
            Encoding::CodePage(CodePage::Windows1252)
        );
        // Windows-1252 puts curly quotes in the C1 range.
        assert!(Encoding::detect(html).decode(html).contains('\u{201c}'));
        // The older spelling carries the charset inside an attribute value.
        let older = b"<meta http-equiv=\"Content-Type\" content=\"text/html; charset=ISO-8859-2\">\xB1";
        assert_eq!(
            Encoding::detect(older),
            Encoding::CodePage(CodePage::Iso8859_2)
        );
    }

    #[test]
    fn a_byte_only_windows1252_has_a_character_for_chooses_windows1252() {
        // 0x92 is a curly apostrophe in Windows-1252 and an invisible control in
        // ISO 8859-1, which is the whole difference between the two sets.
        let quote = b"don\x92t\n";
        assert_eq!(
            Encoding::detect(quote),
            Encoding::CodePage(CodePage::Windows1252)
        );
        assert_eq!(Encoding::detect(quote).decode(quote), "don\u{2019}t\n");
        // An em dash and a euro sign are the same story.
        for byte in [0x97u8, 0x80, 0x85, 0x9C] {
            let bytes = [b'a', byte];
            assert_eq!(
                Encoding::detect(&bytes),
                Encoding::CodePage(CodePage::Windows1252),
                "{byte:#04x}"
            );
        }
        // A byte the two sets agree on says nothing, so the older set stays the
        // answer for a file that only has accented letters in it.
        let accented = b"caf\xe9\n";
        assert_eq!(
            Encoding::detect(accented),
            Encoding::CodePage(CodePage::Iso8859_1)
        );
        assert_eq!(Encoding::detect(accented).decode(accented), "caf\u{e9}\n");
        // The five bytes Windows-1252 leaves undefined are not a signal either.
        for byte in [0x81u8, 0x8D, 0x8F, 0x90, 0x9D] {
            let bytes = [b'a', byte];
            assert_eq!(
                Encoding::detect(&bytes),
                Encoding::CodePage(CodePage::Iso8859_1),
                "{byte:#04x}"
            );
        }
    }

    #[test]
    fn a_declaration_beats_the_look_of_the_bytes() {
        // The file says what it is; a byte that could be a curly quote does not
        // get to overrule it.
        let declared = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\x92";
        assert_eq!(
            Encoding::detect(declared),
            Encoding::CodePage(CodePage::Iso8859_1)
        );
    }

    #[test]
    fn a_modeline_is_a_declaration_like_the_ones_in_the_file() {
        // Latin-1 that is not valid UTF-8, with the encoding written where vim
        // would read it: the file opens as the set it names rather than as the
        // fallback, and the accented letter survives.
        let mut bytes = b"# vim: set fileencoding=latin1 :\n".to_vec();
        bytes.extend_from_slice("caf\u{e9}\n".as_bytes());
        let decoded = Encoding::detect(&bytes).decode(&bytes);
        assert!(decoded.contains("caf\u{e9}"), "{decoded}");
        // The same for a Python declaration, which is the first two lines.
        let mut bytes = b"#!/usr/bin/env python\n# coding: cp1252\n".to_vec();
        bytes.push(0x92);
        assert_eq!(
            Encoding::detect(&bytes),
            Encoding::CodePage(CodePage::Windows1252)
        );
        // And the rule that was already there holds for a modeline too: bytes
        // that are valid UTF-8 are UTF-8, whatever a comment claims.
        let text = "# -*- coding: latin-1 -*-\n\u{e9}\n";
        assert_eq!(Encoding::detect(text.as_bytes()), Encoding::Utf8);
        // A modeline naming a set this build has no table for is no answer, so
        // the bytes decide -- and here they say Latin-1, the fallback.
        let mut unknown = b"# vim: fenc=klingon\n".to_vec();
        unknown.push(0xE9);
        assert_eq!(
            Encoding::detect(&unknown),
            Encoding::CodePage(CodePage::Iso8859_1)
        );
    }

    #[test]
    fn a_declaration_does_not_override_bytes_that_are_utf8() {
        // A file that is valid UTF-8 is UTF-8 whatever its `meta` says: the
        // bytes are the declaration, and a header can be wrong.
        let text = "<meta charset=\"iso-8859-1\">é";
        assert_eq!(Encoding::detect(text.as_bytes()), Encoding::Utf8);
    }

    #[test]
    fn a_declaration_this_build_cannot_read_falls_back_to_latin1() {
        // A set this build has no table for -- the five multi-byte ones have
        // one now, which is why the example is EUC-JP rather than Shift-JIS.
        let unknown = b"<meta charset=\"euc-jp\">\xFF";
        assert_eq!(
            Encoding::detect(unknown),
            Encoding::CodePage(CodePage::Iso8859_1)
        );
        // A declaration naming one of the five is read, and read early: the
        // statement in the file beats anything the bytes look like.
        assert_eq!(
            Encoding::declared(b"<meta charset=\"shift_jis\">"),
            Some(Encoding::ShiftJis)
        );
        assert_eq!(
            Encoding::declared(b"<meta charset=\"euc-kr\">"),
            Some(Encoding::EucKr)
        );
        // And a declared set is found under the spellings editors write.
        for name in ["iso-8859-1", "ISO_8859-1", "latin1", "cp819"] {
            let bytes = format!("<meta charset=\"{name}\">").into_bytes();
            assert_eq!(
                Encoding::declared(&bytes),
                Some(Encoding::CodePage(CodePage::Iso8859_1)),
                "{name}"
            );
        }
        assert_eq!(
            Encoding::declared(b"<meta charset=\"cp1252\">"),
            Some(Encoding::CodePage(CodePage::Windows1252))
        );
        assert_eq!(
            Encoding::declared(b"<meta charset=\"utf-8\">"),
            Some(Encoding::Utf8)
        );
    }

    #[test]
    fn four_variants_answer_for_the_five_menu_rows() {
        // The Chinese, Japanese and Korean rows of Notepad++'s Encoding menu
        // select four sets, because two of the rows name the older half of a set
        // that already contains them: GB2312 of GBK, and EUC-KR of Windows-949.
        assert_eq!(Encoding::ShiftJis.name(), "Shift-JIS");
        assert_eq!(Encoding::Big5.name(), "Big5");
        assert_eq!(Encoding::Gb2312.name(), "GB2312");
        assert_eq!(Encoding::EucKr.name(), "EUC-KR");
        // The words a settings file stores, which is the name normalised.
        assert_eq!(Encoding::ShiftJis.key(), "shiftjis");
        assert_eq!(Encoding::Big5.key(), "big5");
        assert_eq!(Encoding::Gb2312.key(), "gb2312");
        assert_eq!(Encoding::EucKr.key(), "euckr");
        // A document or an imported configuration names them every way there is.
        for (name, encoding) in [
            ("Shift_JIS", Encoding::ShiftJis),
            ("shift-jis", Encoding::ShiftJis),
            ("sjis", Encoding::ShiftJis),
            ("MS_Kanji", Encoding::ShiftJis),
            ("cp932", Encoding::ShiftJis),
            ("big5", Encoding::Big5),
            ("csBig5", Encoding::Big5),
            ("cp950", Encoding::Big5),
            ("gb2312", Encoding::Gb2312),
            ("GBK", Encoding::Gb2312),
            ("csGB2312", Encoding::Gb2312),
            ("cp936", Encoding::Gb2312),
            ("euc-kr", Encoding::EucKr),
            ("csEUCKR", Encoding::EucKr),
            ("windows-949", Encoding::EucKr),
            ("ks_c_5601-1987", Encoding::EucKr),
        ] {
            assert_eq!(Encoding::by_name(name), Some(encoding), "{name}");
        }
        // The two Korean rows cannot disagree about a file, because they are one
        // decoder: whichever the reader picks, the bytes read the same way.
        assert_eq!(
            Encoding::by_name("Windows 949"),
            Some(Encoding::EucKr),
            "the menu row's own spelling"
        );
        assert_eq!(Encoding::by_name("EUC-KR"), Encoding::by_name("Windows 949"));
    }

    #[test]
    fn each_set_round_trips_its_own_text() {
        for (encoding, text) in [
            (Encoding::ShiftJis, "日本語のテキストです。"),
            (Encoding::Big5, "繁體中文測試"),
            (Encoding::Gb2312, "简体中文测试"),
            (Encoding::EucKr, "한국어 텍스트입니다."),
        ] {
            let bytes = encoding.encode(text);
            assert_eq!(encoding.decode(&bytes), text, "{encoding:?}");
            // Nothing is marked, and ASCII passes through untouched.
            assert!(encoding.bom().is_empty(), "{encoding:?}");
            assert_eq!(encoding.encode("hello"), b"hello".to_vec(), "{encoding:?}");
            assert_eq!(encoding.decode(b"hello"), "hello", "{encoding:?}");
        }
        // The bytes are the set's own and not UTF-8's: two bytes for one
        // character, which is what makes these a state machine rather than a
        // table of 128 entries.
        assert_eq!(Encoding::ShiftJis.encode("日"), vec![0x93, 0xFA]);
        assert_eq!(Encoding::Big5.encode("中"), vec![0xA4, 0xA4]);
        assert_eq!(Encoding::Gb2312.encode("中"), vec![0xD6, 0xD0]);
        assert_eq!(Encoding::EucKr.encode("한"), vec![0xC7, 0xD1]);
        // The Korean variant is reading the Windows-949 table, so a syllable KS
        // X 1001 never had still reads: 0x81 0x41 is 갂, which EUC-KR proper
        // cannot write at all.
        assert_eq!(Encoding::EucKr.decode(&[0x81, 0x41]), "갂");
        // GB2312 is read through GBK, so a character outside the older
        // repertoire opens as itself rather than as U+FFFD: 镕 is GBK-only.
        let wide = Encoding::Gb2312.encode("镕");
        assert_eq!(Encoding::Gb2312.decode(&wide), "镕");
    }

    #[test]
    fn a_truncated_trail_byte_is_reported_rather_than_swallowed() {
        // The case that decides whether the error is reported or guessed at: a
        // lead byte whose trail is missing. The set may not invent the
        // character, and it may not lose the ones before it either.
        for (encoding, text) in [
            (Encoding::ShiftJis, "日本語"),
            (Encoding::Big5, "繁體中文"),
            (Encoding::Gb2312, "简体中文"),
            (Encoding::EucKr, "한국어"),
        ] {
            let bytes = encoding.encode(text);
            let cut = &bytes[..bytes.len() - 1];
            let decoded = encoding.decode(cut);
            assert!(decoded.ends_with('\u{FFFD}'), "{encoding:?}: {decoded:?}");
            let whole = encoding.decode(&bytes);
            let head: String = whole.chars().take(whole.chars().count() - 1).collect();
            assert_eq!(decoded, format!("{head}\u{FFFD}"), "{encoding:?}");
        }
        // A trail byte that cannot be one ends the sequence right there, and the
        // ASCII after it is still ASCII: a newline is not a Shift-JIS trail.
        assert_eq!(Encoding::ShiftJis.decode(&[0x93, b'\n']), "\u{FFFD}\n");
    }

    #[test]
    fn a_file_in_one_of_the_five_opens_as_its_own_set() {
        for (encoding, text) in [
            (Encoding::ShiftJis, "日本語のテキストです。"),
            (Encoding::Big5, "繁體中文測試，好不好？"),
            (Encoding::Gb2312, "简体中文测试，好不好？"),
            (Encoding::EucKr, "한국어 텍스트입니다."),
        ] {
            let bytes = encoding.encode(text);
            assert_eq!(Encoding::detect(&bytes), encoding, "{text}");
            assert_eq!(Encoding::detect(&bytes).decode(&bytes), text, "{text}");
        }
        // A declaration still beats the look of the bytes: the file says which
        // set it is, and a file that says so is not guessed at.
        let mut declared = b"<meta charset=\"gb2312\">".to_vec();
        declared.extend(Encoding::Big5.encode("繁體中文測試"));
        assert_eq!(Encoding::detect(&declared), Encoding::Gb2312);
        // And a file that is valid UTF-8 is still UTF-8.
        assert_eq!(Encoding::detect("日本語".as_bytes()), Encoding::Utf8);
    }

    #[test]
    fn western_text_is_not_mistaken_for_a_cjk_set() {
        // Two adjacent high bytes are one character of some multi-byte set by
        // accident: `éé` is one Hangul syllable in EUC-KR. One is below the bar
        // a file has to clear.
        assert_eq!(
            Encoding::detect(b"caf\xe9\xe9\n"),
            Encoding::CodePage(CodePage::Iso8859_1)
        );
        // A French sentence that quotes a word: 0xAB and 0xBB are halfwidth
        // katakana to Shift-JIS, which is why halfwidth kana is not evidence.
        assert_eq!(
            Encoding::detect(b"il a dit \xabmot\xbb\n"),
            Encoding::CodePage(CodePage::Iso8859_1)
        );
        // The ordinary case, one accented letter in a line of Latin: no pair at
        // all, so no multi-byte set has anything to say about it.
        assert_eq!(
            Encoding::detect(b"caf\xe9\n"),
            Encoding::CodePage(CodePage::Iso8859_1)
        );
        // A file of Latin letters and punctuation is untouched either way.
        assert_eq!(Encoding::detect(b"plain ascii\n"), Encoding::Utf8);
    }

    #[test]
    fn a_character_the_set_has_not_got_is_one_question_mark() {
        // encoding_rs writes an unmappable character as an HTML numeric
        // reference -- `&#29483;` -- because the Encoding Standard is about web
        // forms and a form has to carry the value. A file is not a form, so this
        // is the `?` the single-byte arm writes instead, and the characters the
        // set does have are still written exactly.
        // A character outside the Basic Multilingual Plane is in none of the
        // four sets: 猫 is not a counter-example, because Big5's Hong Kong
        // extension does carry it.
        assert_eq!(Encoding::Big5.encode("a\u{2000B}b"), b"a?b".to_vec());
        let mut expected = b"a".to_vec();
        expected.extend(Encoding::Big5.encode("中"));
        expected.push(b'b');
        assert_eq!(Encoding::Big5.encode("a中b"), expected);
        for encoding in [
            Encoding::ShiftJis,
            Encoding::Big5,
            Encoding::Gb2312,
            Encoding::EucKr,
        ] {
            assert_eq!(
                encoding.encode("a\u{1F389}b"),
                b"a?b".to_vec(),
                "{encoding:?}"
            );
        }
    }

    #[test]
    fn every_set_round_trips_through_its_settings_key() {
        let mut all = vec![
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
            Encoding::ShiftJis,
            Encoding::Big5,
            Encoding::Gb2312,
            Encoding::EucKr,
        ];
        all.extend(CodePage::ALL.into_iter().map(Encoding::CodePage));
        for encoding in all {
            assert_eq!(
                Encoding::from_key(&encoding.key()),
                Some(encoding),
                "{encoding:?}"
            );
        }
        // The keys are the short spellings, and a document's spelling of the
        // same set reads back to the same value.
        assert_eq!(Encoding::Utf8.key(), "utf-8");
        assert_eq!(Encoding::CodePage(CodePage::Iso8859_15).key(), "iso885915");
        assert_eq!(Encoding::CodePage(CodePage::Oem437).key(), "cp437");
        assert_eq!(Encoding::from_key("latin9"), Encoding::from_key("iso-8859-15"));
        assert_eq!(Encoding::from_key("nothing like a charset"), None);
    }

    #[test]
    fn utf8_roundtrip() {
        let text = "héllo\nwörld";
        assert_eq!(Encoding::Utf8.decode(&Encoding::Utf8.encode(text)), text);
    }

    #[test]
    fn decoding_valid_utf8_borrows_instead_of_copying() {
        // The case that matters for a large file: the bytes already are the
        // text, so decoding hands them back rather than duplicating the whole
        // document before the rope copies it a third time.
        let bytes = "héllo\nwörld".as_bytes();
        let text = Encoding::Utf8.decode(bytes);
        assert!(matches!(text, Cow::Borrowed(_)), "{text:?}");
        assert_eq!(text, "héllo\nwörld");
        // A code page cannot borrow: every high byte has to be mapped.
        let latin = Encoding::CodePage(CodePage::Iso8859_1).decode(b"caf\xE9");
        assert_eq!(latin, "café");
    }

    #[test]
    fn utf8_bom_roundtrip() {
        let text = "héllo";
        let bytes = Encoding::Utf8Bom.encode(text);
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
        assert_eq!(Encoding::Utf8Bom.decode(&bytes), text);
    }

    #[test]
    fn utf16_roundtrip_both_orders() {
        let text = "héllo\nwörld 🎉";
        for enc in [Encoding::Utf16Le, Encoding::Utf16Be] {
            assert_eq!(enc.decode(&enc.encode(text)), text);
        }
    }

    #[test]
    fn latin1_roundtrip() {
        let latin1 = Encoding::CodePage(CodePage::Iso8859_1);
        let text = "café";
        let bytes = latin1.encode(text);
        assert_eq!(bytes, vec![b'c', b'a', b'f', 0xE9]);
        assert_eq!(latin1.decode(&bytes), text);
    }

    #[test]
    fn latin1_replaces_unrepresentable() {
        assert_eq!(
            Encoding::CodePage(CodePage::Iso8859_1).encode("a→b"),
            b"a?b".to_vec()
        );
    }

    #[test]
    fn latin1_preserves_arbitrary_bytes() {
        let latin1 = Encoding::CodePage(CodePage::Iso8859_1);
        let bytes: Vec<u8> = (0u8..=255).collect();
        assert_eq!(latin1.encode(&latin1.decode(&bytes)), bytes);
    }

    #[test]
    fn a_code_page_reads_its_high_half() {
        // 0xE9 is `é` in Windows-1252 and `И` in KOI8-R, which is the whole
        // reason the menu has to exist.
        let west = Encoding::CodePage(CodePage::Windows1252);
        assert_eq!(west.decode(&[0xE9]), "é");
        let cyrillic = Encoding::CodePage(CodePage::Koi8R);
        assert_eq!(cyrillic.decode(&[0xE9]), "И");
    }

    #[test]
    fn a_code_page_leaves_ascii_alone() {
        for page in CodePage::ALL {
            let encoding = Encoding::CodePage(page);
            assert_eq!(encoding.decode(b"hello"), "hello", "{}", page.name());
            assert_eq!(encoding.encode("hello"), b"hello".to_vec(), "{}", page.name());
        }
    }

    #[test]
    fn every_code_page_round_trips_its_own_table() {
        for page in CodePage::ALL {
            let encoding = Encoding::CodePage(page);
            let bytes: Vec<u8> = (0x80u8..=0xFF).collect();
            let text = encoding.decode(&bytes);
            // A byte the mapping leaves undefined decodes to U+FFFD and encodes
            // back to `?`, so the round trip is only exact where the table is.
            let expected: Vec<u8> = page
                .high()
                .iter()
                .map(|&c| {
                    if c == char::REPLACEMENT_CHARACTER {
                        b'?'
                    } else {
                        encoding.encode(&c.to_string())[0]
                    }
                })
                .collect();
            assert_eq!(encoding.encode(&text), expected, "{}", page.name());
        }
    }

    #[test]
    fn every_code_page_has_a_name_and_a_key() {
        for page in CodePage::ALL {
            assert!(!page.name().is_empty());
            assert!(!page.key().is_empty());
            assert!(page.key().is_ascii());
        }
    }
}
