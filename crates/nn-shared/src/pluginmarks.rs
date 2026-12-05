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

//! What a plugin put in the margin, and what it coloured.
//!
//! `marker_add` puts a mark on a line and `indicator_add` colours a byte range
//! -- a lint warning, a spelling mistake -- and both are the plugin's to clear.
//! The host keeps them, because nothing else takes a plugin's marks away and
//! they survive the command that made them; what it cannot keep is the tab, so
//! the shell holds one [`Marks`] per document and drops it with the tab. That is
//! what makes closing a document clear its marks: a mark belongs to the text it
//! was put on, and the text is gone.
//!
//! Two things are the shell's rather than the host's:
//!
//! * **The unit.** A plugin counts bytes -- it has the UTF-8, and a byte is what
//!   it can measure -- while an editor counts characters. [`Marks::ranges`] is
//!   the one conversion, asked once per frame by the shells, so a mark on a line
//!   of accented text does not drift left of what it was put on.
//! * **The colour.** The host decides nothing about how a mark looks: a mark is
//!   a line and a number, and an indicator is a range and a number. Both shells
//!   draw a marker as a small bar in the margin and an indicator range as a tint
//!   behind the characters, the terminal taking the one tint a cell grid has for
//!   marked text. Neither reads the number as a colour, which is the ABI's own
//!   rule -- the number is the plugin's, for telling its own marks apart.

use std::ops::Range;

use nn_core::document::Document;
use nn_core::plugin::{Indicator, Marker};

/// One document's plugin marks: the lines, and the ranges.
///
/// Replaced rather than added to: the host hands over the whole list after every
/// command, because it has already applied the clear and the cap, and a shell
/// that appended would keep a mark the plugin took back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marks {
    markers: Vec<Marker>,
    indicators: Vec<Indicator>,
}

impl Marks {
    /// Takes what the host says the plugin has marked as the whole list.
    pub fn set(&mut self, markers: &[Marker], indicators: &[Indicator]) {
        self.markers.clear();
        self.markers.extend_from_slice(markers);
        self.indicators.clear();
        self.indicators.extend_from_slice(indicators);
    }

    /// Takes every mark away, which is what a document that has been reloaded
    /// from disk gets: the text the marks were put on is not the text on screen.
    pub fn clear(&mut self) {
        self.markers.clear();
        self.indicators.clear();
    }

    /// Whether the document carries nothing at all.
    pub fn is_empty(&self) -> bool {
        self.markers.is_empty() && self.indicators.is_empty()
    }

    /// Whether any line carries a mark, which is what a shell asks before it
    /// gives the margin a column for one.
    pub fn has_markers(&self) -> bool {
        !self.markers.is_empty()
    }

    /// The marks themselves, in the order the plugin added them.
    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    /// The ranges themselves, in bytes as the plugin named them.
    pub fn indicators(&self) -> &[Indicator] {
        &self.indicators
    }

    /// Whether `line` carries a mark of any kind.
    ///
    /// Asked once per visible row, which is why it is a scan of a list of at most
    /// [`nn_core::plugin::MAX_MARKS`] entries rather than a set built per frame.
    pub fn marked(&self, line: usize) -> bool {
        self.markers.iter().any(|mark| mark.line == line)
    }

    /// The indicator ranges in characters, which is the unit both shells draw in.
    ///
    /// A range that runs past the end of the document -- a plugin that has not
    /// been told the file was shortened -- stops at the end rather than being
    /// dropped, because a mark on text that is still there should still show.
    pub fn ranges(&self, doc: &Document) -> Vec<Range<usize>> {
        self.indicators
            .iter()
            .map(|indicator| {
                let start = doc.byte_to_char(indicator.start);
                let end = doc.byte_to_char(indicator.start.saturating_add(indicator.len));
                start..end
            })
            .filter(|range| range.start < range.end)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(line: usize, kind: u8) -> Marker {
        Marker { line, kind }
    }

    fn indicator(start: usize, len: usize, id: u8) -> Indicator {
        Indicator { start, len, id }
    }

    #[test]
    fn the_whole_list_is_taken_so_a_mark_the_plugin_took_back_is_gone() {
        let mut marks = Marks::default();
        assert!(marks.is_empty());
        marks.set(&[marker(1, 3), marker(4, 0)], &[indicator(0, 2, 5)]);
        assert!(!marks.is_empty());
        assert!(marks.has_markers());
        assert!(marks.marked(1));
        assert!(marks.marked(4));
        assert!(!marks.marked(2));
        // A second command that cleared one of them: the list is the answer, not
        // an addition to the first one.
        marks.set(&[marker(4, 0)], &[]);
        assert!(!marks.marked(1));
        assert!(marks.marked(4));
        assert!(marks.indicators().is_empty());
    }

    #[test]
    fn a_byte_range_becomes_a_character_range() {
        // Two bytes for the `é`, so a plugin counting bytes names the third
        // character at byte 3 and the editor draws it at 2.
        let doc = Document::from_text("aéb\nsecond\n");
        let mut marks = Marks::default();
        marks.set(&[], &[indicator(3, 1, 1)]);
        assert_eq!(marks.ranges(&doc), vec![2..3]);
        // A range that runs past the end stops at the end rather than vanishing.
        marks.set(&[], &[indicator(3, 400, 1)]);
        let doc_len = doc.len_chars();
        assert_eq!(marks.ranges(&doc), vec![2..doc_len]);
        // An empty range is not drawn, because there is nothing to colour.
        marks.set(&[], &[indicator(2, 0, 1)]);
        assert!(marks.ranges(&doc).is_empty());
    }

    #[test]
    fn clearing_empties_both_lists() {
        let mut marks = Marks::default();
        marks.set(&[marker(0, 1)], &[indicator(0, 4, 2)]);
        marks.clear();
        assert!(marks.is_empty());
        assert!(!marks.has_markers());
        assert!(marks.markers().is_empty());
        assert!(marks.indicators().is_empty());
    }
}
