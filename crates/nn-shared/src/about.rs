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

//! What the About box says.
//!
//! Both front-ends show the same lines, and they have to: an About box that
//! named a different version, or left out the warranty notice the licence asks an
//! interactive program to display, would be the same program telling two stories.
//! So the lines live here and each shell draws them its own way -- the window in a
//! centred box with a `Close` button, the terminal in a box that a key puts away.
//!
//! The version comes from `CARGO_PKG_VERSION` rather than from a constant, so it
//! cannot drift from the version the binary reports on the command line. The link
//! is a link because the window draws it as one; the terminal shows the address as
//! text, since there is nothing in a terminal to click.

/// The copyright line, which names the holder rather than the author: the two are
/// the same person here, and the licence speaks of a holder.
pub const COPYRIGHT: &str = "Copyright (C) 2026 Stéphane Urdy";

/// The licence, in the words the About box needs: version, not "or later",
/// because that is what `Cargo.toml` and every file's header say.
pub const LICENCE: &str = "GNU General Public License, version 3";

/// What the link line says before the address.
pub const LINK_PREFIX: &str = "LinkedIn: ";

/// The address the link opens.
///
/// A constant rather than a field of the box because there is exactly one, and a
/// box that could hold any number of links would need a layout to go with them.
pub const LINK_URL: &str = "https://fr.linkedin.com/in/stephane-urdy-05b2729";

/// The lines the box shows, in order.
///
/// A blank line is a paragraph break. The author and the LinkedIn address are
/// separate lines rather than one, because the address is long enough that joining
/// them would push the box past the width of a small window.
/// What the About box adds when the window is drawn by a software rasterizer.
///
/// Said out loud in the box as well as on the console: at five frames a second
/// every animation in the program looks broken, and the one place a reader looks
/// for an explanation is the box that names the version.
pub const SOFTWARE_NOTE: &str = "software rendering, expect a slower frame rate";

pub fn lines() -> Vec<String> {
    vec![
        crate::version::label(),
        String::new(),
        "A GPU-rendered text editor".to_string(),
        String::new(),
        COPYRIGHT.to_string(),
        LICENCE.to_string(),
        String::new(),
        "This program comes with ABSOLUTELY NO WARRANTY.".to_string(),
        "Free software: you are welcome to redistribute it".to_string(),
        "under certain conditions; Help > Neko++ License has the terms.".to_string(),
        String::new(),
        format!("{LINK_PREFIX}{LINK_URL}"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_name_the_version_and_carry_the_notice() {
        let lines = lines();
        assert_eq!(lines[0], crate::version::label());
        // The notice the licence asks an interactive program to show, which is why
        // this box exists at all in a program with no console.
        let text = lines.join("\n");
        assert!(text.contains("ABSOLUTELY NO WARRANTY"), "{text}");
        assert!(text.contains(LICENCE), "{text}");
        assert!(text.contains(COPYRIGHT), "{text}");
        // And the one link, as the window draws it.
        assert!(text.contains(&format!("{LINK_PREFIX}{LINK_URL}")), "{text}");
    }
}
