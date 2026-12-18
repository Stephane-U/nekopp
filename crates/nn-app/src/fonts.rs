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

//! The font the program carries with it.
//!
//! cosmic-text draws with whatever fontdb found installed. That is nearly
//! enough: Greek, Cyrillic, Japanese and Hebrew come out right because some
//! system font carries those scripts. Korean does not. The one face on this
//! machine that claims any Hangul at all claims U+AC00 and nothing beside it, so
//! every Korean menu label, tab title and status message drew as a row of boxes
//! -- and an editor that renders a source file as boxes is not usable for the
//! language, whatever the localization file says.
//!
//! Installing a package is not something a program may do on its own, so the
//! program ships the missing script instead. `assets/NekoHangul-Regular.ttf` is a
//! subset of NanumGothic Regular holding all 11172 syllables of U+AC00-U+D7A3,
//! both jamo blocks, Latin-1 and general punctuation, which is what Korean text
//! actually needs; the rest of the font -- Hanja, the fuller Latin, the hinted
//! outlines -- is dropped, and 1.3 MB is what remains of the original 2 MB.
//!
//! NanumGothic is under the SIL Open Font License 1.1, kept beside it in
//! `assets/OFL.txt`. The licence reserves the name `Nanum`, and a subset counts
//! as a modified version, so the face is renamed `Neko Hangul`; that is the name
//! it answers to in the fallback search, and the one a stack trace would show.
//!
//! Registering it before the `FontSystem` is built is what makes it work. The
//! fallback lists are computed from the faces present at construction, so a face
//! added to the database afterwards is never consulted for a missing glyph.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use cosmic_text::{fontdb, Attrs, Buffer, Family, FontSystem, Metrics};

pub use nn_shared::settings::MONOSPACE;

/// Hangul, as described above.
const HANGUL: &[u8] = include_bytes!("../assets/NekoHangul-Regular.ttf");

/// One script the program draws, a word of it, and what would fix a machine
/// that cannot.
///
/// The names are scripts rather than languages, because a missing face is about
/// a script: Devanagari answers for Hindi, Marathi and Nepali at once, and the
/// reader who gets the message is looking for a package, not a language list.
pub struct Sample {
    pub script: &'static str,
    pub text: &'static str,
    /// The Debian package that carries a face for it, or `None` when the
    /// program brings one with it.
    pub package: Option<&'static str>,
}

/// The scripts this program translates into, each with a sample of itself.
///
/// A script here and not in the fonts is a page of boxes, so the two lists are
/// the promise and the answer; [`missing_scripts`] is what compares them. Every
/// one of the ninety-four catalogues is covered by this list: Latin for the
/// thirty-odd that share it, Cyrillic for the twelve that write in it, and one
/// entry per script for the rest.
///
/// Traditional Mongolian is deliberately absent: the one catalogue that is
/// Mongolian is written in Cyrillic, so a machine without a Mongolian face can
/// still draw every word the program ships.
pub const SAMPLES: &[Sample] = &[
    Sample { script: "Latin", text: "Aa", package: None },
    Sample { script: "Greek", text: "Ελληνικά", package: Some(NOTO) },
    Sample { script: "Cyrillic", text: "Кириллица", package: Some(NOTO) },
    Sample { script: "Hebrew", text: "עברית", package: Some(NOTO) },
    Sample { script: "Arabic", text: "العربية", package: Some(NOTO) },
    Sample { script: "Devanagari", text: "देवनागरी", package: Some(NOTO) },
    Sample { script: "Bengali", text: "বাংলা", package: Some(NOTO) },
    Sample { script: "Gurmukhi", text: "ਪੰਜਾਬੀ", package: Some(NOTO) },
    Sample { script: "Gujarati", text: "ગુજરાતી", package: Some(NOTO) },
    Sample { script: "Tamil", text: "தமிழ்", package: Some(NOTO) },
    Sample { script: "Telugu", text: "తెలుగు", package: Some(NOTO) },
    Sample { script: "Kannada", text: "ಕನ್ನಡ", package: Some(NOTO) },
    Sample { script: "Malayalam", text: "മലയാളം", package: Some(NOTO) },
    Sample { script: "Sinhala", text: "සිංහල", package: Some(NOTO) },
    Sample { script: "Thai", text: "ไทย", package: Some(NOTO) },
    Sample { script: "Lao", text: "ລາວ", package: Some(NOTO) },
    Sample { script: "Georgian", text: "ქართული", package: Some(NOTO) },
    Sample { script: "Han", text: "你好", package: Some(NOTO_CJK) },
    Sample { script: "Kana", text: "こんにちは", package: Some(NOTO_CJK) },
    Sample { script: "Hangul", text: "한글", package: None },
];

/// The package that carries most of the scripts: Noto's own set.
const NOTO: &str = "fonts-noto-core";

/// The package that carries Han and Kana.
const NOTO_CJK: &str = "fonts-noto-cjk";

/// Creates a font system that knows the fonts this program brings.
///
/// Every `FontSystem::new()` in this crate should be one of these; the bare
/// constructor is for tests that only care about layout arithmetic and never
/// draw a Korean glyph.
pub fn font_system() -> FontSystem {
    FontSystem::new_with_fonts([fontdb::Source::Binary(Arc::new(HANGUL))])
}

/// Whether `text` can be drawn: every glyph it shapes to exists in some face.
///
/// Glyph zero is `.notdef`, which is what a face that was asked for a character
/// it has not got hands back, and every font system draws it as a box. A
/// fallback face is consulted before that happens, so a script that comes out
/// whole here is one the machine can actually draw.
pub fn draws(font_system: &mut FontSystem, text: &str) -> bool {
    draws_in(font_system, text, Family::Monospace)
}

/// Whether `text` can be drawn in `family` in particular.
///
/// The same question as [`draws`] with the face named instead of aliased: what
/// the `Font Family` row asks of a name before it offers it.
pub fn draws_in(font_system: &mut FontSystem, text: &str, family: Family<'static>) -> bool {
    let mut buffer = Buffer::new_empty(Metrics::new(14.0, 18.0));
    buffer.set_size(None, None);
    buffer.set_text(
        text,
        &Attrs::new().family(family),
        crate::text::shaping_for(text),
        None,
    );
    buffer.shape_until_scroll(font_system, false);
    let mut seen = false;
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            seen = true;
            if glyph.glyph_id == 0 {
                return false;
            }
        }
    }
    seen
}

/// The scripts in [`SAMPLES`] that no face on this machine can draw.
///
/// A script here has the exposure Korean had before the bundled face: Han and
/// Kana come from whatever Noto CJK the distribution installed, Devanagari and
/// its neighbours from Noto's own set, and a machine without them draws a page
/// of boxes that reads as a broken file. A program may not install a package, so
/// it says what is missing instead -- the window answers a name with a sentence,
/// the status bar carries it at startup, and `--check-fonts` prints the table.
pub fn missing_scripts(font_system: &mut FontSystem) -> Vec<&'static str> {
    SAMPLES
        .iter()
        .filter(|sample| !draws(font_system, sample.text))
        .map(|sample| sample.script)
        .collect()
}

/// The packages that would answer what is missing, without repeats.
///
/// The order is the one the scripts appear in, so the message reads down the
/// list rather than alphabetically across it. A script the program brings a face
/// for -- Hangul, Latin -- never appears here, because no package would help.
pub fn missing_packages(font_system: &mut FontSystem) -> Vec<&'static str> {
    let mut packages: Vec<&'static str> = Vec::new();
    for sample in SAMPLES {
        if draws(font_system, sample.text) {
            continue;
        }
        if let Some(package) = sample.package {
            if !packages.contains(&package) {
                packages.push(package);
            }
        }
    }
    packages
}

/// The table `--check-fonts` prints: one line per script, drawn or not.
///
/// Written for a support question rather than for a reader of the manual: the
/// answer to "why is my Hindi a row of boxes" is one command, and the line that
/// says `missing` carries the package that fixes it.
pub fn report(font_system: &mut FontSystem) -> String {
    let mut out = String::new();
    out.push_str("script       state\n");
    for sample in SAMPLES {
        let drawn = draws(font_system, sample.text);
        let state = match (drawn, sample.package) {
            (true, _) => "drawn".to_string(),
            (false, Some(package)) => format!("missing -- install {package}"),
            (false, None) => "missing -- the bundled face did not load".to_string(),
        };
        out.push_str(&format!("{:<11}  {state}\n", sample.script));
    }
    let missing = missing_packages(font_system);
    if missing.is_empty() {
        out.push_str(&format!("\nall {} scripts drawn\n", SAMPLES.len()));
    } else {
        out.push_str(&format!("\ninstall {}", missing.join(" ")));
        out.push('\n');
    }
    out
}

/// Every family this machine has at least one face for, sorted, without repeats.
///
/// The list a dialog offers when it asks which face a style should be drawn in.
/// Read from the font database rather than from the configuration, because the
/// only useful answer is what can actually be drawn: a name that is not here is a
/// name that would fall back to the document's face.
pub fn installed(font_system: &FontSystem) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for face in font_system.db().faces() {
        for (family, _) in &face.families {
            names.push(family.clone());
        }
    }
    names.sort_unstable();
    names.dedup();
    names
}

/// The families whose faces call themselves monospaced, sorted, without repeats,
/// with `Monospace` first.
///
/// The list the `Font Family` row walks. `Monospace` is first because it is the
/// answer the row starts on and the one fontconfig keeps up to date: a machine
/// with no monospaced face reported -- which happens inside containers -- still
/// offers a sensible entry, and `Family::Monospace` is what the editor draws in
/// when nothing is chosen.
pub fn monospaced(font_system: &mut FontSystem) -> Vec<String> {
    let mut names: Vec<String> = vec![MONOSPACE.to_string()];
    for face in font_system.db().faces() {
        if !face.monospaced {
            continue;
        }
        for (family, _) in &face.families {
            if !names.iter().any(|name| name == family) {
                names.push(family.clone());
            }
        }
    }
    // A face that calls itself monospaced and has no letters of its own is not a
    // document's font: every emoji face is flagged monospaced that way, and
    // choosing one would draw the whole file in the fallback while the row said
    // `Noto Color Emoji`. What separates the two is which face the letters came
    // from, not whether they were drawn -- the shaper finds a face for `Ag0` in
    // either case.
    names.retain(|name| {
        if name == MONOSPACE {
            return true;
        }
        owns_letters(font_system, name)
    });
    // Sorted from the second entry on: `Monospace` is a heading, not a name a
    // reader looks for in alphabetical order.
    names[1..].sort_unstable();
    names
}

/// The face `name` names, when this machine has it, spelled the way the font
/// database spells it.
///
/// `None` is the answer for a name nothing has installed, and it is the whole
/// fallback rule: a `stylers.xml` written on another machine may name a font this
/// one has never had, and the style is then drawn in the document's own face
/// rather than the file being refused or the run drawn as boxes.
///
/// The comparison ignores case, because a family is a name and people type
/// `dejavu sans mono`; the answer carries the database's own capitals, because
/// the shaper looks a family up by exact name.
pub fn family(font_system: &FontSystem, name: &str) -> Option<Family<'static>> {
    let wanted = name.trim();
    if wanted.is_empty() {
        return None;
    }
    installed(font_system)
        .into_iter()
        .find(|family| family.eq_ignore_ascii_case(wanted))
        .map(|family| Family::Name(remember(&family)))
}

/// Whether the face called `name` draws `Ag0` itself, rather than handing it to
/// the fallback.
///
/// The question a `Font Family` row has to ask before it offers a name: a face
/// with no letters -- the emoji ones, which the database marks monospaced -- is
/// a name that would leave every word in the document drawn by another face.
fn owns_letters(font_system: &mut FontSystem, name: &str) -> bool {
    let mut buffer = Buffer::new_empty(Metrics::new(14.0, 18.0));
    buffer.set_size(None, None);
    buffer.set_text(
        "Ag0",
        &Attrs::new().family(Family::Name(remember(name))),
        crate::text::shaping_for("Ag0"),
        None,
    );
    buffer.shape_until_scroll(font_system, false);
    let mut seen = false;
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            seen = true;
            if glyph.glyph_id == 0 {
                return false;
            }
            let drawn_by_the_name = font_system
                .db()
                .face(glyph.font_id)
                .is_some_and(|face| {
                    face.families
                        .iter()
                        .any(|(family, _)| family.eq_ignore_ascii_case(name))
                });
            if !drawn_by_the_name {
                return false;
            }
        }
    }
    seen
}

/// A copy of `name` that lives as long as the process, so a [`Family`] can name
/// it.
///
/// An `Attrs` carries `Family<'static>`, which is a borrowed name, while the
/// family a style table carries came from a file and lives in a `String`. Copying
/// each distinct name once is what lets the two meet without the renderer
/// rebuilding a table of names every frame. What is kept is a handful of family
/// names -- the nine a table can hold, and whatever the dialog walks -- which is
/// bytes rather than a leak that grows with the frames.
pub fn remember(name: &str) -> &'static str {
    static NAMES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(known) = names.get(name) {
        return known;
    }
    let copied: &'static str = Box::leak(name.to_string().into_boxed_str());
    names.insert(copied);
    copied
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::shaping_for;

    /// The glyphs one layout produced: who drew each, and what it drew.
    fn shape(font_system: &mut FontSystem, text: &str) -> Vec<(String, u16)> {
        let mut buffer = Buffer::new_empty(Metrics::new(14.0, 18.0));
        buffer.set_size(None, None);
        buffer.set_text(
            text,
            &Attrs::new().family(Family::Name("Neko Hangul")),
            shaping_for(text),
            None,
        );
        buffer.shape_until_scroll(font_system, false);

        let mut glyphs = Vec::new();
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let family = font_system
                    .db()
                    .face(glyph.font_id)
                    .and_then(|face| face.families.first())
                    .map_or_else(String::new, |(name, _)| name.clone());
                glyphs.push((family, glyph.glyph_id));
            }
        }
        glyphs
    }

    /// A font system with nothing but the bundled face in it, so a glyph that is
    /// missing cannot be borrowed from the machine. Glyph id 0 is `.notdef`.
    fn bundled_only() -> FontSystem {
        let mut db = fontdb::Database::new();
        db.load_font_data(HANGUL.to_vec());
        FontSystem::new_with_locale_and_db("en-US".to_string(), db)
    }

    #[test]
    fn the_bundled_face_carries_hangul_and_ascii() {
        let mut font_system = bundled_only();
        // Four syllables, a capital, a digit -- what a Korean file name is made
        // of. The subset is easy to re-run with the wrong unicodes, and a face
        // that lost its Latin would draw `파일.rs` as boxes between the boxes.
        let glyphs = shape(&mut font_system, "한글파일 A1");
        assert_eq!(glyphs.len(), 7);
        for (family, glyph_id) in &glyphs {
            assert_eq!(family, "Neko Hangul");
            assert_ne!(*glyph_id, 0, "drew a box for a character in the subset");
        }
    }

    /// Every script the program claims is answered for: the report names a
    /// script only when the shaping agrees that it would draw boxes, and the
    /// bundled face answers for Korean on every machine.
    ///
    /// This is the test the entry asks for -- it asks the font system whether it
    /// can draw 你好, こんにちは and 한글 -- turned into one that holds on any
    /// machine: a developer with Noto CJK installed gets an empty report, a
    /// machine without it gets two names, and both are the truth about the faces
    /// that are there.
    #[test]
    fn every_claimed_script_is_reported_only_when_it_has_no_face() {
        let mut font_system = font_system();
        let missing = missing_scripts(&mut font_system);
        for sample in SAMPLES {
            assert_eq!(
                missing.contains(&sample.script),
                !draws(&mut font_system, sample.text),
                "{} and the shaping disagree about whether it can be drawn",
                sample.script
            );
        }
        assert!(
            !missing.contains(&"Hangul"),
            "the bundled Hangul face was not found: a Korean file is boxes here"
        );
        assert!(
            !missing.contains(&"Latin"),
            "no face on this machine draws Latin"
        );
    }

    #[test]
    fn the_table_names_a_package_for_every_script_it_can_fix() {
        // Every script the program ships a translation in is either drawn by a
        // face the program brings, or answered by a package name. A script with
        // neither is a page of boxes and no advice.
        for sample in SAMPLES {
            if sample.package.is_none() {
                assert!(
                    matches!(sample.script, "Latin" | "Hangul"),
                    "{} has no package and no bundled face",
                    sample.script
                );
            }
        }
        let missing = missing_packages(&mut bundled_only());
        assert!(
            missing.contains(&NOTO_CJK) || missing.contains(&NOTO),
            "a machine with one face has nothing to install"
        );
    }

    #[test]
    fn the_report_lists_every_script_and_what_to_install() {
        let mut font_system = bundled_only();
        let report = report(&mut font_system);
        for sample in SAMPLES {
            assert!(
                report.contains(sample.script),
                "the table does not mention {}",
                sample.script
            );
        }
        assert!(report.contains("drawn"), "the table has no drawn line");
        assert!(
            report.contains("fonts-noto-cjk"),
            "the table does not say what would fix Han"
        );
        assert!(
            report.contains(&format!("missing -- install {NOTO}")),
            "the table does not name the package for the scripts it can fix"
        );
    }

    #[test]
    fn a_machine_with_one_face_has_the_other_scripts_named() {
        // Nothing but the bundled face: Hangul and Latin are drawn, and the
        // scripts that come from an installed Noto are not.
        let mut font_system = bundled_only();
        let missing = missing_scripts(&mut font_system);
        assert!(!missing.contains(&"Hangul"));
        assert!(!missing.contains(&"Latin"));
        assert!(
            missing.contains(&"Kana"),
            "a machine with one face draws Japanese"
        );
        let hangul = SAMPLES
            .iter()
            .find(|sample| sample.script == "Hangul")
            .expect("a Hangul sample");
        assert!(draws(&mut font_system, hangul.text));
    }

    #[test]
    fn a_family_the_machine_has_resolves_and_one_it_has_not_does_not() {
        let font_system = font_system();
        // The face the program brings is in the database whatever else is
        // installed, which is what makes this test the same on every machine.
        let resolved = family(&font_system, "Neko Hangul").expect("the bundled face");
        assert_eq!(resolved, Family::Name("Neko Hangul"));
        // A family is a name, and a name is typed in whatever case it is typed.
        assert_eq!(
            family(&font_system, "neko hangul"),
            Some(Family::Name("Neko Hangul")),
            "a family name is matched without regard to case"
        );
        // And a name nothing here has is `None`: the caller draws the document's
        // own face rather than asking for a font that is not there.
        assert_eq!(family(&font_system, "No Such Face At All"), None);
        assert_eq!(family(&font_system, "   "), None);
    }

    #[test]
    fn the_family_list_starts_on_the_alias_and_holds_only_monospaced_faces() {
        let mut font_system = font_system();
        let faces = monospaced(&mut font_system);
        assert_eq!(faces.first().map(String::as_str), Some(MONOSPACE));
        // Sorted from the second entry on, so a reader can find a name.
        let mut rest = faces[1..].to_vec();
        rest.sort_unstable();
        assert_eq!(faces[1..], rest[..], "the face list is out of order");
        // Every name is one the shaper can answer for: a family in the list
        // that `family()` cannot resolve would be a row that changes nothing.
        for name in &faces[1..] {
            assert!(
                family(&font_system, name).is_some(),
                "{name} is offered but cannot be drawn"
            );
        }
        // And a proportional face is not offered: this list is for a document
        // whose columns have to line up.
        assert!(
            !faces.iter().any(|name| name == "DejaVu Sans"),
            "a proportional face is offered as a document font"
        );
        // Nor is a face with no letters: the emoji fonts call themselves
        // monospaced, and offering one would draw the file in the fallback while
        // the row named it.
        assert!(
            !faces.iter().any(|name| name.to_lowercase().contains("emoji")),
            "{faces:?} offers an emoji face as a document font"
        );
    }

    #[test]
    fn the_installed_families_are_sorted_without_repeats() {
        let font_system = font_system();
        let families = installed(&font_system);
        assert!(
            families.iter().any(|family| family == "Neko Hangul"),
            "the bundled face is not in the list"
        );
        let mut sorted = families.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(families, sorted, "a family is listed twice or out of order");
    }

    #[test]
    fn the_fallback_finds_the_bundled_face() {
        // The installed fonts are the ones cosmic-text would pick from, and none
        // of them has Hangul. So the glyphs can only come from the face the
        // program brought, which is the whole point of bringing it.
        let mut font_system = font_system();
        let mut buffer = Buffer::new_empty(Metrics::new(14.0, 18.0));
        buffer.set_size(None, None);
        buffer.set_text(
            "한글파일",
            &Attrs::new().family(Family::Monospace),
            shaping_for("한글파일"),
            None,
        );
        buffer.shape_until_scroll(&mut font_system, false);

        let mut families = Vec::new();
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                assert_ne!(glyph.glyph_id, 0, "drew a box");
                assert!(glyph.w > 0.0, "zero-width glyph");
                families.push(
                    font_system
                        .db()
                        .face(glyph.font_id)
                        .and_then(|face| face.families.first())
                        .map_or_else(String::new, |(name, _)| name.clone()),
                );
            }
        }
        assert_eq!(families.len(), 4);
        assert!(families.iter().all(|family| family == "Neko Hangul"));
    }
}
