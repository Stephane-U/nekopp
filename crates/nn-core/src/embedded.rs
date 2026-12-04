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

//! Stretches of a file that a second language owns.
//!
//! A web page is not one language. `<script>` holds JavaScript, `<style>` holds
//! CSS, and a `<?php` block holds PHP, so colouring the whole file with the
//! outer language's rules paints a script's `var` as plain text and its `//`
//! comment as an empty tag. A `.php` file is the same picture the other way up:
//! its prose is HTML and only the tags hold PHP.
//!
//! This module is the table: which language hands which stretch to which other
//! language, where the stretch opens and where it closes. It is data, read by
//! [`ConfigLexer`](crate::lexer::ConfigLexer), which is why every language menu
//! entry that names one of these languages gains the behaviour without a lexer
//! being written for it.
//!
//! Two shapes, and the difference is where the region starts. A tag's region
//! opens at `<script` and begins after the `>` that ends the opening tag, so
//! `<script type="module">` is the outer language's; a bare marker's region
//! opens and begins at the marker itself, because `<?php` has no tag to finish.

use crate::lang::{self, LangSpec};

/// How a region opens, and what has to follow its markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// An HTML tag: `<script type="module">` opens it and `</script>` closes
    /// it.
    ///
    /// The region begins after the `>` of the opening tag, and both markers
    /// must end at `>`, at a space or at the end of the line -- so `<scriptlet>`
    /// is not a `<script>`.
    Tag,
    /// A marker of its own: `<?php` opens it and `?>` closes it.
    ///
    /// The region begins right after the marker. The opening one must end at a
    /// space or at the end of the line, which is what PHP itself requires; the
    /// closing one needs nothing after it, because `?><p>` is a line.
    Marker,
}

/// One stretch of a file that a second language owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// The language inside the stretch, by the label `lang::LANGS` gives it.
    pub language: &'static str,
    /// What opens the stretch: `<script`, `<style`, `<?php`.
    pub open: &'static str,
    /// What closes it: `</script`, `</style`, `?>`.
    ///
    /// For a tag the marker stops before the `>`, so the closing tag's own
    /// punctuation stays the outer language's, as an opening tag's does.
    pub close: &'static str,
    /// The shape the two markers follow.
    pub shape: Shape,
}

/// What a language hands to another, and what is left when it does.
#[derive(Debug, Clone, Copy)]
pub struct Embedding {
    /// The language that paints everything outside the regions.
    ///
    /// The same language in HTML's case; HTML in PHP's, whose prose is markup
    /// that happens to sit in a `.php` file.
    pub outside: &'static str,
    /// The stretches, in the order a line is searched for an opener.
    pub regions: &'static [Region],
}

/// The stretches `<script>`, `<style>` and `<?php` open in a page.
static HTML_REGIONS: [Region; 3] = [
    Region {
        language: "JavaScript",
        open: "<script",
        close: "</script",
        shape: Shape::Tag,
    },
    Region {
        language: "CSS",
        open: "<style",
        close: "</style",
        shape: Shape::Tag,
    },
    Region {
        language: "PHP",
        open: "<?php",
        close: "?>",
        shape: Shape::Marker,
    },
];

/// The one stretch a `.php` file has: everything between `<?php` and `?>`.
static PHP_REGIONS: [Region; 1] = [Region {
    language: "PHP",
    open: "<?php",
    close: "?>",
    shape: Shape::Marker,
}];

static HTML: Embedding = Embedding {
    outside: "HTML",
    regions: &HTML_REGIONS,
};

static PHP: Embedding = Embedding {
    outside: "HTML",
    regions: &PHP_REGIONS,
};

/// Every language that holds a second one, by the name the Language menu uses.
///
/// The rest of the hundred and forty-seven are written in one language and
/// answer `None`, which is what keeps the walk in `ConfigLexer::lex_line` off
/// their path entirely.
static TABLES: [(&str, Embedding); 2] = [("HTML", HTML), ("PHP", PHP)];

/// What `language` hands to another, if anything.
///
/// The name is the Language menu's label, which is what `lang::LANGS` carries
/// and what a document's tab records. A name this table does not hold -- an
/// unknown label, a user-defined language -- answers `None`.
pub fn embedding(language: &str) -> Option<&'static Embedding> {
    TABLES
        .iter()
        .find(|(name, _)| *name == language)
        .map(|(_, table)| table)
}

/// The `LangSpec` a language name names, if this build has it.
///
/// Every name in this table is a label in `lang::LANGS` rather than an index,
/// so a table can be read and checked by eye, and a test holds the two
/// together: a region that named a language this build does not have would
/// otherwise colour its stretch as the outer language and say nothing.
pub fn language(name: &str) -> Option<&'static LangSpec> {
    lang::by_name(name).map(|index| &lang::LANGS[index])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_hands_three_stretches_to_three_languages() {
        let table = embedding("HTML").expect("HTML embeds");
        assert_eq!(table.outside, "HTML");
        assert_eq!(table.regions.len(), 3);
        let named: Vec<&str> = table.regions.iter().map(|r| r.language).collect();
        assert_eq!(named, ["JavaScript", "CSS", "PHP"]);
        let opens: Vec<&str> = table.regions.iter().map(|r| r.open).collect();
        assert_eq!(opens, ["<script", "<style", "<?php"]);
        let closes: Vec<&str> = table.regions.iter().map(|r| r.close).collect();
        assert_eq!(closes, ["</script", "</style", "?>"]);
        assert_eq!(table.regions[0].shape, Shape::Tag);
        assert_eq!(table.regions[2].shape, Shape::Marker);
    }

    #[test]
    fn a_php_file_is_html_outside_its_tag() {
        // The other way up: what is not in a tag is markup, and only the tag
        // itself is PHP.
        let table = embedding("PHP").expect("PHP embeds");
        assert_eq!(table.outside, "HTML");
        assert_eq!(table.regions.len(), 1);
        assert_eq!(table.regions[0].language, "PHP");
        assert_eq!(table.regions[0].open, "<?php");
        assert_eq!(table.regions[0].close, "?>");
        assert_eq!(table.regions[0].shape, Shape::Marker);
    }

    #[test]
    fn every_region_names_a_language_this_build_has() {
        // The table is data, and data can name a language that was renamed.
        for (outer, table) in TABLES.iter() {
            assert!(
                language(table.outside).is_some(),
                "{outer}'s outside names {}",
                table.outside
            );
            for region in table.regions {
                assert!(
                    language(region.language).is_some(),
                    "{outer} hands a stretch to {}",
                    region.language
                );
            }
        }
    }

    #[test]
    fn a_region_is_one_the_lexer_can_find() {
        // An empty marker stands at every position, and two regions that open
        // the same way would make the answer depend on the table's order rather
        // than on the file.
        for (outer, table) in TABLES.iter() {
            let mut seen: Vec<&str> = Vec::new();
            for region in table.regions {
                assert!(!region.open.is_empty(), "{outer}");
                assert!(!region.close.is_empty(), "{outer}");
                assert!(
                    !seen.contains(&region.open),
                    "{outer} opens {} twice",
                    region.open
                );
                seen.push(region.open);
            }
        }
    }

    #[test]
    fn a_language_written_in_one_language_answers_nothing() {
        for name in ["Rust", "Plain Text", "CSS", "JavaScript", "XML", "Markdown"] {
            assert!(embedding(name).is_none(), "{name}");
        }
        // A name nothing knows answers nothing too, rather than guessing.
        assert!(embedding("").is_none());
        assert!(embedding("HTML5").is_none());
    }

    #[test]
    fn a_language_is_read_by_its_label_not_its_key() {
        // The table is keyed the way a document's tab records a language, which
        // is the Language menu's label.
        let spec = language("HTML").expect("HTML");
        assert_eq!(spec.key(), "html");
        assert!(language("html").is_none());
    }
}
