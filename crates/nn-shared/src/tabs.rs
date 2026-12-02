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

//! What a tab strip label says.
//!
//! One function, because the two front-ends draw the same tabs: a window strip
//! that shortened a name and a terminal strip that did not would be two answers
//! to one preference, and the preference is the manual's Max. tab label length.

/// The ellipsis a shortened label ends with, counted inside the limit.
const ELLIPSIS: &str = "...";

/// `title` cut to `limit` characters, or as it stands when there is no limit.
///
/// Zero means no limit, which is the manual's field at 0 and what both strips
/// did before the row existed. The three dots count towards the limit, so a
/// limit of 12 leaves nine characters of the title: the manual says the same,
/// and a label that grew by three characters when it was told to shorten would
/// be a surprise.
///
/// The count is characters, not bytes: a title with an accent or a Chinese name
/// is shortened by what the reader sees, which is what the strip measures.
pub fn label(title: &str, limit: usize) -> String {
    if limit == 0 || title.chars().count() <= limit {
        return title.to_string();
    }
    // A limit narrower than the ellipsis is a column of dots and nothing else,
    // so it keeps the dots and drops the title rather than cutting the dots.
    if limit <= ELLIPSIS.len() {
        return ELLIPSIS.chars().take(limit).collect();
    }
    let keep = limit - ELLIPSIS.len();
    let mut out: String = title.chars().take(keep).collect();
    out.push_str(ELLIPSIS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_that_fits_is_left_alone() {
        assert_eq!(label("notes.txt", 0), "notes.txt");
        assert_eq!(label("notes.txt", 9), "notes.txt");
        assert_eq!(label("", 4), "");
    }

    #[test]
    fn a_longer_one_is_cut_and_the_dots_count() {
        // Nine characters of the title and three of the ellipsis make twelve.
        assert_eq!(label("a-rather-long-name.txt", 12), "a-rather-...");
        assert_eq!(label("a-rather-long-name.txt", 12).chars().count(), 12);
        // A limit narrower than the dots is dots, not a title with none.
        assert_eq!(label("anything.txt", 2), "..");
        assert_eq!(label("anything.txt", 3), "...");
    }

    #[test]
    fn the_count_is_characters_not_bytes() {
        // Six characters, twelve bytes.
        assert_eq!(label("héhéhé", 6), "héhéhé");
        assert_eq!(label("héhéhé", 5), "hé...");
    }
}
