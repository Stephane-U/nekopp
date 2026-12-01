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

//! What the Column Editor writes when the answer is a number.
//!
//! Notepad++ keeps this in the same dialog as the text, on a second tab: an
//! initial number, an increment, a format and a count of leading zeros. This is
//! the same four values in one place, so the two front-ends cannot disagree
//! about what `1 1 hex 4` means, and a test can ask what the fifth line holds
//! without a window being open.
//!
//! Values are `i64` rather than `usize`: a column that counts down, or one that
//! starts below zero, is a numbering the manual allows, and a negative number
//! keeps its sign in front of the padding rather than inside it.

/// How a number is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Radix {
    /// `1`, `2`, `3`.
    Dec,
    /// `1`, `2`, `A`, `FF`.
    Hex,
    /// `1`, `2`, `10`.
    Oct,
    /// `1`, `10`, `11`.
    Bin,
}

impl Radix {
    /// Every radix, in the order the preferences would list them.
    pub const ALL: [Radix; 4] = [Radix::Dec, Radix::Hex, Radix::Oct, Radix::Bin];

    /// The word the prompt takes.
    pub fn key(self) -> &'static str {
        match self {
            Radix::Dec => "dec",
            Radix::Hex => "hex",
            Radix::Oct => "oct",
            Radix::Bin => "bin",
        }
    }

    /// The word a person reads.
    pub fn label(self) -> &'static str {
        match self {
            Radix::Dec => "Decimal",
            Radix::Hex => "Hexadecimal",
            Radix::Oct => "Octal",
            Radix::Bin => "Binary",
        }
    }

    /// The base the digits are counted in.
    pub fn base(self) -> u32 {
        match self {
            Radix::Dec => 10,
            Radix::Hex => 16,
            Radix::Oct => 8,
            Radix::Bin => 2,
        }
    }

    /// Reads a keyword back, alone or as the first letter of the format's name.
    ///
    /// `d`, `h`, `o` and `b` are accepted because the prompt line is four words
    /// long and nobody wants to spell `hexadecimal` in a bar above the text.
    pub fn from_key(text: &str) -> Option<Self> {
        let text = text.to_ascii_lowercase();
        Self::ALL.into_iter().find(|radix| {
            let key = radix.key();
            text == key
                || text == radix.label().to_ascii_lowercase()
                || text == key.get(..1).unwrap_or_default()
        })
    }
}

/// A column of numbers: where it starts, how it steps, and how it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Numbering {
    /// The number on the first line.
    pub first: i64,
    /// What each following line adds.
    pub step: i64,
    /// How the number is written.
    pub radix: Radix,
    /// The least number of digits written, zero-padded; zero for no padding.
    pub digits: usize,
}

impl Default for Numbering {
    fn default() -> Self {
        Self {
            first: 1,
            step: 1,
            radix: Radix::Dec,
            digits: 0,
        }
    }
}

impl Numbering {
    /// The number on line `index`, counted from zero.
    pub fn text_at(&self, index: usize) -> String {
        let value = self.first.saturating_add(self.step.saturating_mul(index as i64));
        let sign = if value < 0 { "-" } else { "" };
        let magnitude = value.unsigned_abs();
        let digits = match self.radix {
            Radix::Dec => format!("{magnitude}"),
            Radix::Hex => format!("{magnitude:X}"),
            Radix::Oct => format!("{magnitude:o}"),
            Radix::Bin => format!("{magnitude:b}"),
        };
        let padded = if self.digits > digits.len() {
            format!("{}{digits}", "0".repeat(self.digits - digits.len()))
        } else {
            digits
        };
        format!("{sign}{padded}")
    }

    /// The line a prompt shows and a user edits: `first step kind digits`.
    ///
    /// Numbers rather than words for the first two because they are what a user
    /// changes; the last two have keywords because `16` is a number and `hex`
    /// cannot be mistaken for one.
    pub fn describe(&self) -> String {
        format!(
            "{} {} {} {}",
            self.first,
            self.step,
            self.radix.key(),
            self.digits
        )
    }

    /// Reads `first step kind digits`, every value after the first optional.
    ///
    /// Positional rather than free-form: four values in one order is a grammar a
    /// user can read off the prompt's own prefill, and a parser that took them
    /// in any order would accept `2 1` and `1 2` for the same column.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut numbering = Numbering::default();
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            return Ok(numbering);
        }
        if words.len() > 4 {
            return Err(format!(
                "too many values: `{}` is first, step, dec/hex/oct/bin, digits",
                text.trim()
            ));
        }
        let number = |word: &str| -> Result<i64, String> {
            word.parse::<i64>()
                .map_err(|_| format!("`{word}` is not a number"))
        };
        numbering.first = number(words[0])?;
        if let Some(word) = words.get(1) {
            numbering.step = number(word)?;
        }
        if let Some(word) = words.get(2) {
            numbering.radix = Radix::from_key(word)
                .ok_or_else(|| format!("`{word}` is not dec, hex, oct or bin"))?;
        }
        if let Some(word) = words.get(3) {
            let digits = number(word)?;
            if !(0..=32).contains(&digits) {
                return Err("digits has to be between 0 and 32".to_string());
            }
            numbering.digits = digits as usize;
        }
        Ok(numbering)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_counts_from_the_first_by_the_step() {
        let numbering = Numbering::default();
        assert_eq!(numbering.text_at(0), "1");
        assert_eq!(numbering.text_at(4), "5");
        let by_ten = Numbering {
            first: 10,
            step: 10,
            ..Numbering::default()
        };
        assert_eq!(by_ten.text_at(2), "30");
        // A step of zero writes the same number on every line, which is what a
        // user asking for one number on a whole block wants.
        let flat = Numbering {
            step: 0,
            ..Numbering::default()
        };
        assert_eq!(flat.text_at(7), "1");
        // And a step below zero counts down.
        let down = Numbering {
            first: 3,
            step: -1,
            ..Numbering::default()
        };
        assert_eq!(down.text_at(0), "3");
        assert_eq!(down.text_at(2), "1");
    }

    #[test]
    fn each_radix_writes_its_own_digits() {
        let value = |radix| {
            Numbering {
                first: 255,
                radix,
                ..Numbering::default()
            }
            .text_at(0)
        };
        assert_eq!(value(Radix::Dec), "255");
        assert_eq!(value(Radix::Hex), "FF");
        assert_eq!(value(Radix::Oct), "377");
        assert_eq!(value(Radix::Bin), "11111111");
    }

    #[test]
    fn the_digits_pad_with_zeros_and_the_sign_stays_in_front() {
        let padded = Numbering {
            first: 7,
            radix: Radix::Hex,
            digits: 3,
            ..Numbering::default()
        };
        assert_eq!(padded.text_at(0), "007");
        assert_eq!(padded.text_at(1), "008");
        // Padding that is already narrower than the number is not truncated.
        let wide = Numbering {
            first: 4095,
            radix: Radix::Hex,
            digits: 2,
            ..Numbering::default()
        };
        assert_eq!(wide.text_at(0), "FFF");
        // `-5` keeps its sign outside the padding rather than as `0-5`.
        let negative = Numbering {
            first: -5,
            digits: 3,
            ..Numbering::default()
        };
        assert_eq!(negative.text_at(0), "-005");
    }

    #[test]
    fn a_prompt_line_reads_the_four_values_in_order() {
        assert_eq!(Numbering::parse(""), Ok(Numbering::default()));
        assert_eq!(
            Numbering::parse("5"),
            Ok(Numbering {
                first: 5,
                ..Numbering::default()
            })
        );
        assert_eq!(
            Numbering::parse("5 2"),
            Ok(Numbering {
                first: 5,
                step: 2,
                ..Numbering::default()
            })
        );
        let hex = Numbering::parse("1 1 hex 4").expect("four values");
        assert_eq!(hex.radix, Radix::Hex);
        assert_eq!(hex.digits, 4);
        assert_eq!(hex.text_at(1), "0002");
        // The keyword may be spelled out, in any case, or given by its letter.
        for word in ["HEX", "hexadecimal", "h"] {
            let read = Numbering::parse(&format!("0 1 {word}")).expect(word);
            assert_eq!(read.radix, Radix::Hex, "{word}");
        }
    }

    #[test]
    fn a_line_that_is_not_four_values_says_which_word_is_wrong() {
        let first = Numbering::parse("one 1 dec").expect_err("not a number");
        assert!(first.contains("`one`"), "{first}");
        let step = Numbering::parse("1 two").expect_err("not a number");
        assert!(step.contains("`two`"), "{step}");
        let radix = Numbering::parse("1 1 roman").expect_err("not a radix");
        assert!(radix.contains("dec, hex, oct or bin"), "{radix}");
        let digits = Numbering::parse("1 1 dec 99").expect_err("too wide");
        assert!(digits.contains("between 0 and 32"), "{digits}");
        let many = Numbering::parse("1 1 dec 4 5").expect_err("five values");
        assert!(many.contains("too many"), "{many}");
    }

    #[test]
    fn the_description_is_what_the_parser_reads_back() {
        let numbering = Numbering {
            first: 3,
            step: -2,
            radix: Radix::Oct,
            digits: 2,
        };
        assert_eq!(numbering.describe(), "3 -2 oct 2");
        assert_eq!(Numbering::parse(&numbering.describe()), Ok(numbering));
    }
}
