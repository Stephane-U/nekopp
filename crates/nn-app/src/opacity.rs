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

//! How see-through the window is.
//!
//! Not a shader: the compositor already blends every window over the desktop,
//! and X11 has one property for how much of it to show. Setting it costs a
//! round trip and nothing per frame, which is why this row exists long before
//! the offscreen passes do -- the cheapest effect in the list is the one the
//! windowing system was already willing to do.
//!
//! Wayland has no equivalent, and the request is ignored there rather than
//! pretended: a window that quietly stayed opaque would be a switch that lies.

/// The `_NET_WM_WINDOW_OPACITY` value for a percentage.
///
/// The property is a 32-bit alpha where `0xffffffff` is opaque, so the whole
/// range is the percentage scaled by that, rounded. 100 and above are opaque
/// and 0 is invisible; the preferences row offers the range in between.
pub fn atom_value(percent: u8) -> u32 {
    let percent = percent.min(100) as u64;
    (percent * u64::from(u32::MAX) / 100) as u32
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn apply(window: &winit::window::Window, percent: u8) -> Result<(), String> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = window.window_handle() else {
        return Err("the window has no handle to set an opacity on".into());
    };
    let id = match handle.as_raw() {
        RawWindowHandle::Xlib(xlib) => xlib.window as u32,
        RawWindowHandle::Xcb(xcb) => xcb.window.get(),
        // Wayland, and anything else: nothing to set, and saying so once is
        // better than a row that appears to work.
        _ => return Err("this display server has no window opacity".into()),
    };
    let (connection, _screen) =
        x11rb::connect(None).map_err(|err| format!("no X connection: {err}"))?;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt as _, PropMode};
    use x11rb::wrapper::ConnectionExt as _;
    let atom = connection
        .intern_atom(false, b"_NET_WM_WINDOW_OPACITY")
        .map_err(|err| format!("intern_atom: {err}"))?
        .reply()
        .map_err(|err| format!("intern_atom: {err}"))?
        .atom;
    let value = atom_value(percent);
    connection
        .change_property32(
            PropMode::REPLACE,
            id,
            atom,
            x11rb::protocol::xproto::AtomEnum::CARDINAL,
            &[value],
        )
        .map_err(|err| format!("change_property: {err}"))?;
    connection
        .flush()
        .map_err(|err| format!("flush: {err}"))?;
    Ok(())
}

#[cfg(any(target_os = "macos", not(unix)))]
pub fn apply(_window: &winit::window::Window, _percent: u8) -> Result<(), String> {
    Err("this platform has no window opacity".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_percentage_becomes_the_property_the_compositor_reads() {
        // Opaque is the maximum, and it is what the atom is set to when the
        // effect is off: a window with no property and a window with the
        // maximum are the same thing to a compositor, but only one of them
        // survives a compositor that was restarted.
        assert_eq!(atom_value(100), u32::MAX);
        assert_eq!(atom_value(255), u32::MAX);
        assert_eq!(atom_value(50), u32::MAX / 2);
        assert_eq!(atom_value(0), 0);
        // The middle of the offered range, so a change of one step is visible
        // in the value rather than being rounded away.
        assert!(atom_value(85) < atom_value(90));
        assert!(atom_value(90) < atom_value(100));
    }
}
