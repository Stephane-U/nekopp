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

//! The dark mode's tones: the hint of colour a dark chrome can wear.
//!
//! Notepad++'s Dark Mode is not one set of colours but eight: Black, Red,
//! Green, Blue, Purple, Cyan and Olive, plus Customized for a reader who wants
//! to pick each component by hand. The seven built-ins are the same dark frame
//! with a tint of one hue, and the manual's word for it -- "the dark colour has
//! a hint of that coloured tone" -- is exactly what [`toned`] does: it mixes the
//! chrome a little way towards the hue and leaves everything else alone.
//!
//! What a tone does *not* touch is the page. The text, its syntax colours, the
//! margin, the selection and the caret keep the theme's own palette, because a
//! tone is the colour of the furniture around the document; a tint that reached
//! the text would be a second theme with the first one's name. Nor does it touch
//! a light theme: Notepad++'s tones belong to Dark Mode, and a pale page with a
//! navy menu bar is not something anyone asked for.
//!
//! [`Customized`](Tone::Customized) lays no tint at all, and that is not the
//! same as Black by accident: this build's hand-picked colours are the sixteen
//! slots of the Style Configurator, which already sit on top of the theme. So
//! the tonal editor the manual describes -- a colour per component -- is the
//! dialog this build already has, and the row here says which of the two ways of
//! choosing the chrome is in force.

use crate::color::{mix, Rgb};
use crate::theme::Theme;

/// Which tone the dark chrome wears.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    /// The theme's own neutrals: dark grey, no hue. The default, and what this
    /// build drew before the row existed.
    #[default]
    Black,
    Red,
    Green,
    Blue,
    Purple,
    Cyan,
    Olive,
    /// No tint: the chrome is the theme's, and the sixteen slots the Style
    /// Configurator edits are the ones that colour it.
    Customized,
}

impl Tone {
    /// Every tone, in the order the preferences row steps through them.
    ///
    /// The manual's own order, which is also the order of the spectrum with
    /// black first and the hand-picked one last.
    pub const ALL: [Tone; 8] = [
        Tone::Black,
        Tone::Red,
        Tone::Green,
        Tone::Blue,
        Tone::Purple,
        Tone::Cyan,
        Tone::Olive,
        Tone::Customized,
    ];

    /// The word the settings file holds.
    pub fn key(self) -> &'static str {
        match self {
            Tone::Black => "black",
            Tone::Red => "red",
            Tone::Green => "green",
            Tone::Blue => "blue",
            Tone::Purple => "purple",
            Tone::Cyan => "cyan",
            Tone::Olive => "olive",
            Tone::Customized => "customized",
        }
    }

    /// The label the preferences row shows, which is the manual's.
    pub fn label(self) -> &'static str {
        match self {
            Tone::Black => "Black",
            Tone::Red => "Red",
            Tone::Green => "Green",
            Tone::Blue => "Blue",
            Tone::Purple => "Purple",
            Tone::Cyan => "Cyan",
            Tone::Olive => "Olive",
            Tone::Customized => "Customized",
        }
    }

    /// Reads a keyword back, or `None` when it is not one of ours.
    pub fn from_key(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tone| tone.key() == text)
    }

    /// The next tone, wrapping.
    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|tone| *tone == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }

    /// The previous tone, wrapping.
    pub fn previous(self) -> Self {
        let at = Self::ALL.iter().position(|tone| *tone == self).unwrap_or(0);
        Self::ALL[(at + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// The hue this tone hints at, or `None` for the two that lay no tint.
    ///
    /// Saturated and dark, because the tint is a *hint*: a bright red mixed into
    /// a charcoal surface stops being a dark tone and starts being a red one.
    /// The seven are Notepad++'s own tone names, and their order round the wheel
    /// is the order its radio buttons sit in.
    pub fn hint(self) -> Option<Rgb> {
        match self {
            Tone::Black | Tone::Customized => None,
            Tone::Red => Some(Rgb::new(140, 20, 20)),
            Tone::Green => Some(Rgb::new(20, 100, 30)),
            Tone::Blue => Some(Rgb::new(20, 60, 140)),
            Tone::Purple => Some(Rgb::new(90, 30, 130)),
            Tone::Cyan => Some(Rgb::new(10, 100, 110)),
            Tone::Olive => Some(Rgb::new(100, 100, 20)),
        }
    }
}

/// How far the tint takes a chrome colour towards the tone's hue.
///
/// Three tenths: enough that Red and Blue are told apart across a room, little
/// enough that a dark theme still reads as dark. The same weight for every
/// surface, because a tone that tinted the menu bar harder than the status bar
/// would look like a bug in one of them rather than two parts of one choice.
const TINT: f32 = 0.30;

/// Lays `tone`'s hint over the chrome of `base`.
///
/// The chrome is the furniture the tone names in Notepad++'s Customized editor:
/// the menu bar and the toolbar (`Top`), the row under the pointer (the hot
/// track), the tab strip, the find bar, the status bar, a tooltip, and the
/// hairlines that edge them. The page -- background, text, syntax, margin,
/// selection, caret, marks, the minimap -- is returned untouched, and so is the
/// whole theme when it is a light one.
pub fn toned(base: Theme, tone: Tone) -> Theme {
    let Some(hue) = tone.hint() else {
        return base;
    };
    // A light theme has no dark chrome to tint. The test is the page rather than
    // the choice, so a pale theme imported from `stylers.xml` is left alone as
    // well: its menu is pale because its author said so.
    if base.background.luminance() >= 128 {
        return base;
    }
    let tint = |colour: Rgb| mix(colour, hue, TINT);
    Theme {
        menu_background: tint(base.menu_background),
        toolbar_background: tint(base.toolbar_background),
        toolbar_hover: tint(base.toolbar_hover),
        toolbar_border: tint(base.toolbar_border),
        menu_hover: tint(base.menu_hover),
        menu_border: tint(base.menu_border),
        tab_bar_background: tint(base.tab_bar_background),
        tab_inactive: tint(base.tab_inactive),
        tab_hover: tint(base.tab_hover),
        bar_background: tint(base.bar_background),
        bar_border: tint(base.bar_border),
        tooltip_background: tint(base.tooltip_background),
        ..base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tone_has_a_key_and_a_label_and_no_two_share_one() {
        let mut keys: Vec<&str> = Vec::new();
        let mut labels: Vec<&str> = Vec::new();
        for tone in Tone::ALL {
            let key = tone.key();
            let label = tone.label();
            assert!(!key.is_empty());
            assert!(!label.is_empty(), "{key}");
            assert!(!keys.contains(&key), "{key} is used twice");
            assert!(!labels.contains(&label), "{label} is used twice");
            keys.push(key);
            labels.push(label);
        }
        assert_eq!(keys.len(), Tone::ALL.len());
        // The manual's eight: seven built-ins and the hand-picked one.
        assert_eq!(Tone::ALL.len(), 8);
    }

    #[test]
    fn every_key_reads_back_as_its_tone() {
        for tone in Tone::ALL {
            assert_eq!(Tone::from_key(tone.key()), Some(tone));
        }
        assert_eq!(Tone::from_key("nonexistent"), None);
        // The empty line an older settings file has no `tone` in at all.
        assert_eq!(Tone::from_key(""), None);
    }

    #[test]
    fn stepping_wraps_in_both_directions() {
        assert_eq!(Tone::Black.next(), Tone::Red);
        assert_eq!(Tone::Olive.next(), Tone::Customized);
        assert_eq!(Tone::Customized.next(), Tone::Black);
        assert_eq!(Tone::Black.previous(), Tone::Customized);
        assert_eq!(Tone::Red.next().previous(), Tone::Red);
    }

    #[test]
    fn black_and_customized_lay_no_tint() {
        assert_eq!(toned(Theme::DARK, Tone::Black), Theme::DARK);
        assert_eq!(toned(Theme::DARK, Tone::Customized), Theme::DARK);
        assert_eq!(Tone::Black.hint(), None);
        assert_eq!(Tone::Customized.hint(), None);
    }

    #[test]
    fn a_tone_colours_the_chrome_and_never_the_page() {
        let tinted = toned(Theme::DARK, Tone::Red);
        let page = Theme::DARK;
        // The furniture moves.
        assert_ne!(tinted.menu_background, page.menu_background);
        assert_ne!(tinted.toolbar_background, page.toolbar_background);
        assert_ne!(tinted.tab_bar_background, page.tab_bar_background);
        assert_ne!(tinted.bar_background, page.bar_background);
        assert_ne!(tinted.tooltip_background, page.tooltip_background);
        // The document does not: background, text, syntax, margin, selection,
        // caret, the marks and the minimap are the theme's own.
        assert_eq!(tinted.background, page.background);
        assert_eq!(tinted.foreground, page.foreground);
        assert_eq!(tinted.syntax, page.syntax);
        assert_eq!(tinted.gutter_background, page.gutter_background);
        assert_eq!(tinted.selection, page.selection);
        assert_eq!(tinted.caret, page.caret);
        assert_eq!(tinted.mark_styles, page.mark_styles);
        assert_eq!(tinted.match_highlight, page.match_highlight);
        assert_eq!(tinted.minimap_background, page.minimap_background);
        assert_eq!(tinted.tab_active_rule, page.tab_active_rule);
    }

    #[test]
    fn each_tone_hints_at_its_own_hue() {
        // The strongest channel is the one the tone is named after, which is
        // what "a hint of that coloured tone" has to mean when the colours are
        // read back as numbers.
        let menu = |tone| toned(Theme::DARK, tone).menu_background;
        let red = menu(Tone::Red);
        assert!(red.0 > red.1 && red.0 > red.2, "{red:?}");
        let green = menu(Tone::Green);
        assert!(green.1 > green.0, "{green:?}");
        let blue = menu(Tone::Blue);
        assert!(blue.2 > blue.0, "{blue:?}");
        let purple = menu(Tone::Purple);
        assert!(purple.0 > purple.1 && purple.2 > purple.1, "{purple:?}");
        let cyan = menu(Tone::Cyan);
        assert!(cyan.1 > cyan.0 && cyan.2 > cyan.0, "{cyan:?}");
        let olive = menu(Tone::Olive);
        assert!(olive.0 > olive.2 && olive.1 > olive.2, "{olive:?}");
        // No two *tinting* tones give the same chrome: a radio group of eight
        // that drew seven pictures would be a list with a dead entry in it.
        // `Customized` is the eighth and shares Black's, because it lays no tint
        // of its own -- what colours the chrome then is the Style Configurator.
        let mut seen: Vec<Rgb> = Vec::new();
        for tone in Tone::ALL.into_iter().filter(|tone| tone.hint().is_some()) {
            let colour = menu(tone);
            assert!(!seen.contains(&colour), "{tone:?} repeats {}", tone.key());
            seen.push(colour);
        }
        assert_eq!(seen.len(), 6);
        assert_eq!(menu(Tone::Customized), menu(Tone::Black));
    }

    /// WCAG's relative luminance, which is what a contrast ratio is read off.
    ///
    /// Not [`Rgb::luminance`], which is a brightness for deciding dark from
    /// light: this one undoes the sRGB transfer curve first, because a ratio
    /// between two *perceived* brightnesses is not a ratio at all.
    fn relative(rgb: Rgb) -> f32 {
        let channel = |c: u8| {
            let s = f32::from(c) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(rgb.0) + 0.7152 * channel(rgb.1) + 0.0722 * channel(rgb.2)
    }

    /// WCAG's contrast ratio between two colours, 1 for equal and 21 for the
    /// extremes.
    fn contrast(a: Rgb, b: Rgb) -> f32 {
        let (a, b) = (relative(a), relative(b));
        let (light, dark) = if a > b { (a, b) } else { (b, a) };
        (light + 0.05) / (dark + 0.05)
    }

    #[test]
    fn a_tint_stays_dark_and_keeps_its_text_readable() {
        for tone in Tone::ALL {
            let tinted = toned(Theme::DARK, tone);
            for surface in [
                tinted.menu_background,
                tinted.toolbar_background,
                tinted.tab_bar_background,
                tinted.bar_background,
            ] {
                assert!(
                    surface.luminance() < 128,
                    "{} left a pale surface behind",
                    tone.key()
                );
            }
            // The menu's own text is still legible on the tinted bar: the
            // contrast ratio the manual's tones are meant to preserve. The
            // labels keep the generous ratio the dark palette gives them (seven
            // to one is AAA for body text), and the shortcut column -- dimmer
            // on purpose, in every tone -- stays above the three-to-one floor
            // for a secondary row.
            for (text, surface, floor) in [
                (tinted.menu_text, tinted.menu_background, 7.0),
                (tinted.toolbar_text, tinted.toolbar_background, 7.0),
                (tinted.menu_shortcut, tinted.menu_background, 3.0),
            ] {
                let ratio = contrast(text, surface);
                assert!(
                    ratio > floor,
                    "{}: contrast {ratio} is under {floor}",
                    tone.key()
                );
            }
        }
    }

    #[test]
    fn a_light_theme_is_left_alone() {
        // Notepad++'s tones are part of Dark Mode, so a pale page keeps its pale
        // furniture whatever the row says.
        for tone in Tone::ALL {
            assert_eq!(toned(Theme::LIGHT, tone), Theme::LIGHT);
        }
    }
}
