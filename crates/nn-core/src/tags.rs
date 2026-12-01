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

//! Closing a tag while it is being typed.
//!
//! The rule has one question to answer -- after a `>` goes down, is there a tag
//! that needs its partner written for it? -- and it answers it from the text
//! before the caret and nothing else, so both front-ends can ask the same
//! question of the same bytes.
//!
//! Refusing is the common answer, and every refusal has a reason: a closing tag
//! already has its partner, a comment and a declaration are not elements, a
//! self-closing tag says where it ends, and the twelve HTML void elements have no
//! closing tag by definition. Getting any of those wrong writes markup nobody
//! asked for, which is worse than writing nothing.

/// The elements HTML lets stand without a closing tag.
///
/// From the HTML standard's list of void elements. An XML document has none of
/// these -- `<br></br>` is well-formed XML -- but the switch is one switch for the
/// two languages, and a reader typing `<br>` in an XML file is not asking for a
/// partner either.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// The languages whose tags have a partner.
///
/// Named languages rather than "anything with angle brackets": a `Vec<T>` in Rust
/// and an `a < b` in C are not tags, and a rule that closed them would be a rule
/// that edits code nobody asked it to touch.
pub fn closes_tags(language: Option<&str>) -> bool {
    matches!(language, Some("HTML") | Some("XML"))
}

/// The closing tag to write after the `>` that ends at `at`, if any.
///
/// `text` is the document and `at` the byte offset just past the `>`: the caller
/// has inserted it and wants to know what to write next. `None` for a `>` that
/// ends no tag, and for every kind of tag that needs no partner.
pub fn closing_tag(text: &str, at: usize) -> Option<String> {
    let before = text.get(..at)?.strip_suffix('>')?;
    // The tag starts at the last `<` that no `>` closed. A `>` between the two
    // means the `<` belongs to something else, which is why the scan stops at
    // one: `<a> <b>` must close `b` and not `a`.
    let start = before.rfind('<')?;
    let body = before.get(start + 1..)?;
    if body.contains('>') {
        return None;
    }
    // `</a>` closes, `<!DOCTYPE>` and `<?xml?>` declare, `<![CDATA[` is data.
    if body.starts_with('/') || body.starts_with('!') || body.starts_with('?') {
        return None;
    }
    // `<a />` says where it ends, in both languages.
    if body.trim_end().ends_with('/') {
        return None;
    }
    let name: String = body
        .chars()
        .take_while(|ch| is_name_byte(*ch))
        .collect();
    if name.is_empty() {
        return None;
    }
    if VOID.iter().any(|void| void.eq_ignore_ascii_case(&name)) {
        return None;
    }
    Some(format!("</{name}>"))
}

/// The closing tag to write for the text up to the caret in `doc`.
///
/// The line rather than the document: a tag is typed on the line the caret is on,
/// and reading one line out of the rope costs a line's worth of copying instead of
/// a document's, which matters when this runs on every `>` keystroke.
pub fn closing_tag_at(doc: &crate::Document, caret: usize) -> Option<String> {
    let caret = caret.min(doc.len_chars());
    let line = doc.char_to_line(caret);
    let line_text = doc.line(line);
    let column: usize = line_text
        .chars()
        .take(caret - doc.line_to_char(line))
        .map(char::len_utf8)
        .sum();
    closing_tag(line_text.get(..column)?, column)
}

/// Whether `ch` can be part of a tag name.
///
/// The same set the XML tokenizer accepts, since a name that one of the two
/// front-ends cannot read is a name this rule has no business guessing at.
fn is_name_byte(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The closing tag for the document as it would be after typing `typed` at
    /// the end of `before`.
    fn after(before: &str, typed: &str) -> Option<String> {
        let text = format!("{before}{typed}");
        closing_tag(&text, text.len())
    }

    #[test]
    fn an_opening_tag_gets_its_partner() {
        assert_eq!(after("<div", ">"), Some("</div>".to_string()));
        assert_eq!(after("<p>text<b", ">"), Some("</b>".to_string()));
        // Attributes are part of the tag and not part of its name.
        assert_eq!(
            after("<a href=\"x.html\" target=\"_blank\"", ">"),
            Some("</a>".to_string())
        );
        // A hyphen, an underscore, a colon and a dot are all name characters in
        // one or the other of the two languages.
        assert_eq!(after("<my-tag", ">"), Some("</my-tag>".to_string()));
        assert_eq!(after("<xsl:template", ">"), Some("</xsl:template>".to_string()));
        assert_eq!(after("<h1", ">"), Some("</h1>".to_string()));
    }

    #[test]
    fn a_tag_that_has_its_own_end_is_left_alone() {
        assert_eq!(after("<div", "/>"), None);
        assert_eq!(after("<div /", ">"), None);
        assert_eq!(after("</div", ">"), None);
        assert_eq!(after("<!-- a note --", ">"), None);
        assert_eq!(after("<!DOCTYPE html", ">"), None);
        assert_eq!(after("<?xml version=\"1.0\"?", ">"), None);
    }

    #[test]
    fn the_void_elements_and_anything_not_a_tag_are_left_alone() {
        for void in ["br", "img", "hr", "input", "meta", "BR"] {
            assert_eq!(after(&format!("<{void}"), ">"), None, "{void}");
        }
        // A `>` with no `<` in front of it, a comparison, and a `>` that closes
        // an earlier tag rather than this one.
        assert_eq!(after("a > b", ">"), None);
        assert_eq!(after("if a < b && c", ">"), None);
        assert_eq!(after("<a> <b", ">"), Some("</b>".to_string()));
        assert_eq!(after("<a", "><"), None);
    }

    #[test]
    fn only_the_two_markup_languages_ask_for_a_partner() {
        assert!(closes_tags(Some("HTML")));
        assert!(closes_tags(Some("XML")));
        for other in ["Rust", "C", "Plain Text", "JavaScript", "Markdown", ""] {
            assert!(!closes_tags(Some(other)), "{other}");
        }
        assert!(!closes_tags(None));
    }
}
