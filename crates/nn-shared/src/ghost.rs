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

//! Ghost typing: the Easter egg behind the command line.
//!
//! Notepad++ can be launched to type for you -- `-qt="Text"` types the text,
//! `-qf="file"` types a file's content, `-qn="Name"` types one of a small set of
//! quotes it carries, and `-qSpeed1|2|3` says how fast. The manual calls it ghost
//! typing, and it is an Easter egg rather than a feature to work in: nothing here
//! writes a file, and the document that ends up on screen is dirty and unnamed,
//! exactly as if someone had typed it.
//!
//! The three pieces are here rather than in a shell because both front-ends carry
//! the switches: what a request resolves to ([`script`]), how fast a [`Speed`] is,
//! and how much of the text has arrived ([`Typist`]). A shell asks the typist once
//! per frame and appends what it hands back, which is the same door a paste goes
//! through -- there is no second way to put text into a document.
//!
//! Two rules are the manual's and are worth stating, because they are the sort of
//! detail a reader discovers by being surprised: `-qSpeed` and `-lLang` are
//! ignored for `-qn`, and a name that matches no quote is refused by name rather
//! than silently printing something else. The names are this build's own -- the
//! quotes a Windows build carries are not text this repository can ship -- and the
//! list is short on purpose: it is a thing to find, not a thesaurus.

use std::path::{Path, PathBuf};

/// How fast the text arrives, from `-qSpeed1|2|3`.
///
/// Faster than it looks, because a cell grid redraws thirty to sixty times a
/// second and a speed that only put a character on the screen every few frames
/// would read as a stuck program. The default is the middle one: the manual's
/// switches are optional, and a launch that named no speed still types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Speed {
    /// `-qSpeed1`.
    Slow,
    /// `-qSpeed2`, and what a launch that named no speed gets.
    #[default]
    Fast,
    /// `-qSpeed3`.
    Fastest,
}

impl Speed {
    /// The speed a `-qSpeed` word names, `1` to `3`, or `None` for anything else.
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "1" => Some(Speed::Slow),
            "2" => Some(Speed::Fast),
            "3" => Some(Speed::Fastest),
            _ => None,
        }
    }

    /// How many characters a second this speed types.
    ///
    /// A float because a frame is not a second: at sixty frames a second, `Fast`
    /// owes two and a half characters per frame, and a whole number would make
    /// every speed a divisor of the frame rate or nothing at all.
    pub fn chars_per_second(self) -> f32 {
        match self {
            Speed::Slow => 20.0,
            Speed::Fast => 160.0,
            Speed::Fastest => 1600.0,
        }
    }

    /// The word the status bar says, and the one the reference uses.
    pub fn name(self) -> &'static str {
        match self {
            Speed::Slow => "slow",
            Speed::Fast => "fast",
            Speed::Fastest => "fastest",
        }
    }
}

/// What the command line asked to be typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// `-qn=Name`, or `-qn=random` for one of them at random.
    Quote(String),
    /// `-qt=Text`.
    Text(String),
    /// `-qf=ContentFilePath`.
    File(PathBuf),
}

/// The quotes `-qn` can draw, by the name a reader types.
///
/// Short, and each one a sentence rather than a paragraph: the point of the
/// Easter egg is watching a document write itself, and a quote that takes a
/// minute to arrive is a quote nobody waits for.
pub const QUOTES: &[(&str, &str)] = &[
    (
        "plain text",
        "A file is a line of bytes and a memory of where it came from.\n",
    ),
    (
        "caret",
        "The caret is the only cursor this editor has. Everything else is a \
         rectangle that says where it would go.\n",
    ),
    (
        "cell",
        "A cell holds one character and two colours, which is all a terminal \
         ever needed.\n",
    ),
    (
        "test",
        "A test that fails for the right reason is worth more than one that \
         passes for the wrong one.\n",
    ),
    (
        "undo",
        "Undo is a promise rather than a feature: the text that was there comes \
         back, in the shape it was in.\n",
    ),
    (
        "gpl",
        "Free software is not free of work. It is free of having to ask \
         permission to read how it works.\n",
    ),
];

/// The name that stands for whichever quote the seed lands on.
pub const RANDOM: &str = "random";

/// Every name `-qn` accepts, in the order they are tried.
pub fn names() -> Vec<&'static str> {
    QUOTES.iter().map(|(name, _)| *name).collect()
}

/// The quote a name stands for, case-insensitively, if one does.
pub fn named(name: &str) -> Option<&'static str> {
    let name = name.trim();
    QUOTES
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|(_, text)| *text)
}

/// The quote a seed lands on, as `(name, text)`.
///
/// A seed rather than a clock, for the reason the shuffling commands take one:
/// the shells already have a source of jitter and a test needs to be able to say
/// which quote it expects.
pub fn pick(seed: u64) -> (&'static str, &'static str) {
    QUOTES[(seed % QUOTES.len() as u64) as usize]
}

/// The text a request resolves to, and the speed it types at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    text: String,
    speed: Speed,
}

impl Script {
    /// The whole text, whether or not it has all arrived yet.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// How fast it types.
    pub fn speed(&self) -> Speed {
        self.speed
    }
}

/// What a request resolves to, or the sentence saying why it does not.
///
/// `-qn` is the one request that ignores the speed it was given, because the
/// manual says so: a quote is a fixed thing and its speed is part of it. It types
/// at [`Speed::Fast`], which is the default a launch that named no speed gets.
pub fn script(request: &Request, speed: Speed, seed: u64) -> Result<Script, String> {
    match request {
        Request::Quote(name) => {
            let text = if name.eq_ignore_ascii_case(RANDOM) {
                pick(seed).1
            } else {
                named(name).ok_or_else(|| {
                    format!(
                        "No quote called {name:?}. -qn takes one of: {}, or {RANDOM}",
                        names().join(", ")
                    )
                })?
            };
            Ok(Script {
                text: text.to_string(),
                speed: Speed::Fast,
            })
        }
        Request::Text(text) => Ok(Script {
            text: text.clone(),
            speed,
        }),
        Request::File(path) => {
            // Through the document reader rather than `read_to_string`, so a
            // file the editor could open -- UTF-16, a declared code page, a BOM --
            // is a file ghost typing can type.
            let doc = nn_core::Document::from_file(path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            Ok(Script {
                text: doc.text(),
                speed,
            })
        }
    }
}

/// How much of a script has arrived.
///
/// One frame may be owed two and a half characters, so the fraction is kept:
/// rounding it away every frame would make every speed slower than the number on
/// it, and `Fastest` would arrive at a third of its rate on a slow screen.
#[derive(Debug, Clone)]
pub struct Typist {
    script: Script,
    /// How many bytes of the text have been typed, always on a char boundary.
    typed: usize,
    /// The fraction of a character the last frame did not spend.
    owed: f32,
}

impl Typist {
    /// A typist that has typed nothing yet.
    pub fn new(script: Script) -> Self {
        Typist {
            script,
            typed: 0,
            owed: 0.0,
        }
    }

    /// The whole text this typist is working through.
    pub fn text(&self) -> &str {
        self.script.text()
    }

    /// What has arrived so far.
    pub fn typed(&self) -> &str {
        &self.script.text()[..self.typed]
    }

    /// Whether every character has arrived.
    pub fn done(&self) -> bool {
        self.typed >= self.script.text().len()
    }

    /// How fast it is going.
    pub fn speed(&self) -> Speed {
        self.script.speed()
    }

    /// The next stretch of text, for a frame that lasted `dt` seconds.
    ///
    /// Never splits a character: the count is in characters and the slice is
    /// taken at a boundary, so an accent or an emoji arrives whole. A frame that
    /// asked for more than is left gets the rest, which is what finishes a script
    /// on the frame after the last one it needed.
    pub fn advance(&mut self, dt: f32) -> &str {
        self.owed += self.script.speed().chars_per_second() * dt.max(0.0);
        let wanted = self.owed.floor();
        if wanted < 1.0 {
            return "";
        }
        // The count is in characters, so the end is the start plus as many whole
        // characters as the frame could pay for -- never a byte inside one.
        let begin = self.typed;
        let mut end = begin;
        let mut taken = 0usize;
        for (offset, ch) in self.script.text()[begin..].char_indices() {
            if (taken as f32) >= wanted {
                break;
            }
            end = begin + offset + ch.len_utf8();
            taken += 1;
        }
        if taken == 0 {
            return "";
        }
        // What this frame did not spend stays owed, which is what keeps the rate
        // the number on the switch says rather than the frame rate's divisor.
        self.owed -= taken as f32;
        self.typed = end;
        &self.script.text()[begin..end]
    }
}

/// Whether the Easter eggs are allowed, given the configuration directory.
///
/// The manual's `noEasterEggs.xml`: a zero-byte file in the configuration
/// directory turns the About box's half of this off, which is the only half a
/// reader can reach by accident. The switches are the command line's own request
/// and stay on either way. A directory that cannot be read is the normal state of
/// a fresh install, and eggs are allowed there.
pub fn eggs_enabled(dir: Option<&Path>) -> bool {
    match dir {
        Some(dir) => !dir.join("noEasterEggs.xml").exists(),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("npp-ghost-{}-{name}", std::process::id()))
    }

    #[test]
    fn the_three_speeds_get_faster_and_the_middle_one_is_the_default() {
        assert!(Speed::Slow.chars_per_second() < Speed::Fast.chars_per_second());
        assert!(Speed::Fast.chars_per_second() < Speed::Fastest.chars_per_second());
        assert_eq!(Speed::default(), Speed::Fast);
        assert_eq!(Speed::from_word("1"), Some(Speed::Slow));
        assert_eq!(Speed::from_word("2"), Some(Speed::Fast));
        assert_eq!(Speed::from_word("3"), Some(Speed::Fastest));
        assert_eq!(Speed::from_word("4"), None);
        assert_eq!(Speed::from_word("fast"), None);
        assert_eq!(Speed::Fast.name(), "fast");
    }

    #[test]
    fn a_quote_is_found_by_name_whatever_its_case_and_an_unknown_one_is_refused_by_name() {
        let caret = named("caret").expect("a quote called caret");
        assert_eq!(named("Caret"), Some(caret), "the name is not case sensitive");
        assert_eq!(named("  caret  "), Some(caret), "a pasted name has spaces");
        // Every name in the table is found by the very spelling it is listed with.
        for name in names() {
            assert!(named(name).is_some(), "{name} is listed but not found");
        }
        assert_eq!(named("no such quote"), None);
        let refused = script(&Request::Quote("no such quote".to_string()), Speed::Slow, 0)
            .expect_err("an unknown quote");
        assert!(refused.contains("no such quote"), "{refused}");
        assert!(refused.contains("random"), "the refusal names the way out: {refused}");
    }

    #[test]
    fn random_is_one_of_the_quotes_and_the_seed_says_which() {
        let (first, text) = pick(0);
        assert_eq!(pick(0), (first, text), "the same seed twice");
        assert_eq!(pick(QUOTES.len() as u64), (first, text), "the list comes round");
        // Every seed in a full turn lands on a different quote.
        let mut seen: Vec<&str> = (0..QUOTES.len() as u64).map(|seed| pick(seed).0).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), QUOTES.len());
        // `-qn=random` answers a quote rather than a name nothing has.
        let picked = script(&Request::Quote(RANDOM.to_string()), Speed::Slow, 3)
            .expect("a random quote");
        assert!(names().iter().any(|name| named(name) == Some(picked.text())));
    }

    #[test]
    fn a_quote_types_at_the_default_speed_whatever_it_was_given() {
        // The manual's own caveat: `-qSpeed` is ignored for `-qn`.
        let picked = script(&Request::Quote("cell".to_string()), Speed::Fastest, 0)
            .expect("a quote");
        assert_eq!(picked.speed(), Speed::Fast);
        assert_eq!(picked.text(), named("cell").expect("cell"));
        // The other two requests keep the speed they were given.
        let typed = script(&Request::Text("hi".to_string()), Speed::Slow, 0).expect("text");
        assert_eq!(typed.speed(), Speed::Slow);
        assert_eq!(typed.text(), "hi");
    }

    #[test]
    fn a_file_is_read_through_the_document_reader_and_a_missing_one_says_which() {
        let path = temp("poem.txt");
        std::fs::write(&path, "one\ntwo\n").expect("write");
        let read = script(&Request::File(path.clone()), Speed::Fast, 0).expect("a file");
        assert_eq!(read.text(), "one\ntwo\n");
        // A file that is not there is refused with its own path in the sentence,
        // which is what a shell shows on launch.
        let missing = temp("not-there.txt");
        let _ = std::fs::remove_file(&missing);
        let refused = script(&Request::File(missing.clone()), Speed::Fast, 0)
            .expect_err("a missing file");
        assert!(refused.contains(&missing.display().to_string()), "{refused}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_typist_types_at_the_speed_it_was_given_and_stops_at_the_end() {
        let script = script(&Request::Text("abcdefghij".to_string()), Speed::Slow, 0)
            .expect("ten characters");
        let mut typist = Typist::new(script);
        assert_eq!(typist.typed(), "");
        assert!(!typist.done());
        // A second at the slow speed is twenty characters, so half a second is the
        // whole of a ten-character script.
        let first = typist.advance(0.25);
        assert_eq!(first, "abcde", "a quarter of 20 characters a second");
        assert_eq!(typist.typed(), "abcde");
        assert!(!typist.done());
        assert_eq!(typist.advance(0.25), "fghij");
        assert!(typist.done());
        assert_eq!(typist.typed(), "abcdefghij");
        // Past the end there is nothing left to hand over.
        assert_eq!(typist.advance(1.0), "");
        assert_eq!(typist.text(), "abcdefghij");
    }

    #[test]
    fn a_frame_that_owes_a_fraction_keeps_it_rather_than_rounding_it_away() {
        // At sixty frames a second the fast speed owes 2.66 characters a frame;
        // dropping the fraction every frame would type 2 and lose a fifth of it.
        let script = script(&Request::Text("0123456789".repeat(4)), Speed::Fast, 0)
            .expect("forty characters");
        let mut typist = Typist::new(script);
        let mut frames = 0;
        while !typist.done() && frames < 100 {
            typist.advance(1.0 / 60.0);
            frames += 1;
        }
        assert!(typist.done(), "the fraction was lost: {frames} frames");
        // Forty characters at 160 a second is a quarter of a second, which is
        // fifteen frames at sixty, plus the one that finishes the last fraction.
        assert!((15..=17).contains(&frames), "{frames} frames");
    }

    #[test]
    fn a_character_that_is_two_bytes_arrives_whole() {
        // The count is in characters and the slice is taken at a boundary, so a
        // frame that owes one more character than the text holds cannot cut an
        // accent in half.
        let accents = script(&Request::Text("ééé".to_string()), Speed::Slow, 0).expect("three");
        let mut typist = Typist::new(accents);
        let chunk = typist.advance(1.0);
        assert_eq!(chunk, "ééé", "every character, whole");
        assert!(typist.done());
        // One character at a time, and each pass is a whole one.
        let hello = script(&Request::Text("héllo".to_string()), Speed::Slow, 0).expect("five");
        let mut typist = Typist::new(hello);
        for expected in ["h", "é", "l", "l", "o"] {
            assert_eq!(typist.advance(0.05), expected);
        }
    }

    #[test]
    fn a_frame_that_goes_backwards_types_nothing() {
        let script = script(&Request::Text("ab".to_string()), Speed::Slow, 0).expect("two");
        let mut typist = Typist::new(script);
        assert_eq!(typist.advance(-1.0), "");
        assert_eq!(typist.typed(), "");
        assert_eq!(typist.advance(f32::NAN), "", "a clock that answers nothing");
    }

    #[test]
    fn the_marker_file_turns_the_easter_eggs_off() {
        let dir = std::env::temp_dir().join(format!("npp-ghost-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create");
        let marker = dir.join("noEasterEggs.xml");
        let _ = std::fs::remove_file(&marker);
        assert!(eggs_enabled(Some(&dir)), "a folder with no marker allows them");
        assert!(eggs_enabled(None), "no configuration directory allows them");
        std::fs::write(&marker, "").expect("write");
        assert!(!eggs_enabled(Some(&dir)), "the marker turns them off");
        let _ = std::fs::remove_file(&marker);
        let _ = std::fs::remove_dir(&dir);
    }
}
