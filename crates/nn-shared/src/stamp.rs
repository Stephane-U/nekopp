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

//! The two fixed stamps `Edit > Insert > Date Time` writes.
//!
//! Notepad++'s Multi-Instance and Date page has one box about these -- `Reverse
//! default date time order (short & long formats)` -- and the box is the reason
//! this is a module rather than two string literals in each shell. The short
//! stamp is the clock; the long one is the clock and then the date, separated by
//! two spaces because that is what this build has always written and what makes
//! the two halves readable side by side. Reversed, both put the date first.
//!
//! The customised stamp is not here: its pattern is the
//! `Custom Date Time Format` row's, and it is written by
//! [`nn_core::datetime::format_local`] like these two are.

/// The pattern `Date Time (short)` inserts.
///
/// `HH:MM:SS`, or `YYYY-MM-DD HH:MM:SS` when the date comes first.
pub fn short(reverse: bool) -> &'static str {
    if reverse {
        "%Y-%m-%d %H:%M:%S"
    } else {
        "%H:%M:%S"
    }
}

/// The pattern `Date Time (long)` inserts.
///
/// The same two parts as [`short`], with a date on the end when the time leads:
/// `HH:MM:SS  YYYY-MM-DD`, or `YYYY-MM-DD  HH:MM:SS` reversed. The two spaces
/// are deliberate and are what the reference documents.
pub fn long(reverse: bool) -> &'static str {
    if reverse {
        "%Y-%m-%d  %H:%M:%S"
    } else {
        "%H:%M:%S  %Y-%m-%d"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::datetime::format_local;

    /// One instant, used by every test. The value is UTC midnight-ish; what the
    /// stamps put on screen is the local time, which is why nothing below asserts
    /// a digit: a test that read the machine's zone would pass in Zürich and
    /// fail in CI.
    const AT: i64 = 1_772_600_767;

    /// `HH:MM:SS`, whichever hour it lands on.
    fn is_a_clock(text: &str) -> bool {
        let bytes = text.as_bytes();
        text.len() == 8
            && bytes[2] == b':'
            && bytes[5] == b':'
            && text
                .chars()
                .enumerate()
                .all(|(at, c)| at == 2 || at == 5 || c.is_ascii_digit())
    }

    /// `YYYY-MM-DD`, whichever day it lands on.
    fn is_a_date(text: &str) -> bool {
        let bytes = text.as_bytes();
        text.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && text
                .chars()
                .enumerate()
                .all(|(at, c)| at == 4 || at == 7 || c.is_ascii_digit())
    }

    #[test]
    fn the_short_stamp_is_the_clock_and_the_reversed_one_leads_with_the_date() {
        let clock = format_local(AT, short(false));
        assert!(is_a_clock(&clock), "{clock:?}");
        let reversed = format_local(AT, short(true));
        assert!(is_a_date(&reversed[..10]), "{reversed:?}");
        assert_eq!(&reversed[11..], clock, "the date, a space, then the clock");
        assert_eq!(reversed.len(), 19);
    }

    #[test]
    fn the_long_stamp_carries_both_halves_either_way_round() {
        let clock = format_local(AT, short(false));
        let date = format_local(AT, "%Y-%m-%d");
        let forward = format_local(AT, long(false));
        assert_eq!(forward, format!("{clock}  {date}"));
        let reversed = format_local(AT, long(true));
        assert_eq!(reversed, format!("{date}  {clock}"));
        // Both are the same two facts in the same two spaces: the row reorders
        // them rather than changing what is written.
        assert_eq!(forward.len(), reversed.len());
    }
}

