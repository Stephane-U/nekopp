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
//!
//! Opaque means *no property at all*, not `0xffffffff`: a compositor has a fast
//! path for a window that carries no opacity, and a window carrying the maximum
//! is not always taken down it -- which is a copy of the whole window per frame
//! to draw something that is fully opaque anyway.

/// The `_NET_WM_WINDOW_OPACITY` value for a percentage.
///
/// The property is a 32-bit alpha where `0xffffffff` is opaque, so the whole
/// range is the percentage scaled by that, rounded. 100 and above are opaque
/// and 0 is invisible; the preferences row offers the range in between.
pub fn atom_value(percent: u8) -> u32 {
    let percent = percent.min(100) as u64;
    (percent * u64::from(u32::MAX) / 100) as u32
}

/// What the property should hold, or `None` for "the window carries no
/// property".
///
/// 100 % is the second answer rather than `0xffffffff`. A window with no
/// property is the opaque window every compositor already knows how to draw
/// cheaply; a window with the property at its maximum can stay on the blended
/// path, which costs a full-window copy per frame for something nobody can see.
/// It also means the editor looks exactly as it did before the row was touched,
/// which is what "100 %" should mean.
pub fn value_for(percent: u8) -> Option<u32> {
    match percent >= 100 {
        true => None,
        false => Some(atom_value(percent)),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
thread_local! {
    /// The connection and the interned atom, kept between presses.
    ///
    /// Opening a connection per press meant a handshake, an atom intern and a
    /// close where the work is one request. On an idle server that is half a
    /// millisecond; on one busy drawing a 1440p window at 120 Hz it is however
    /// long the queue is, and that queue is the wrong place to put between a key
    /// and the picture. One thread owns the window, so one cached connection is
    /// enough.
    static X11: std::cell::RefCell<Option<(x11rb::rust_connection::RustConnection, u32)>> =
        const { std::cell::RefCell::new(None) };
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
    X11.with(|held| {
        let mut held = held.borrow_mut();
        if held.is_none() {
            *held = Some(connect()?);
        }
        let (connection, atom) = held.as_ref().expect("just connected");
        let outcome = write(connection, *atom, id, percent);
        if outcome.is_err() {
            // A connection that failed is not one to keep: the next press opens
            // a new one rather than writing into a socket nobody is reading.
            *held = None;
        }
        outcome
    })
}

/// The connection and the atom, for a session that has neither yet.
#[cfg(all(unix, not(target_os = "macos")))]
fn connect() -> Result<(x11rb::rust_connection::RustConnection, u32), String> {
    use x11rb::protocol::xproto::ConnectionExt as _;

    let (connection, _screen) =
        x11rb::connect(None).map_err(|err| format!("no X connection: {err}"))?;
    let atom = connection
        .intern_atom(false, b"_NET_WM_WINDOW_OPACITY")
        .map_err(|err| format!("intern_atom: {err}"))?
        .reply()
        .map_err(|err| format!("intern_atom: {err}"))?
        .atom;
    Ok((connection, atom))
}

/// Writes one answer to the window, or takes the property away for opaque.
#[cfg(all(unix, not(target_os = "macos")))]
fn write(
    connection: &x11rb::rust_connection::RustConnection,
    atom: u32,
    id: u32,
    percent: u8,
) -> Result<(), String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    match value_for(percent) {
        Some(value) => connection.change_property32(
            PropMode::REPLACE,
            id,
            atom,
            AtomEnum::CARDINAL,
            &[value],
        ),
        None => connection.delete_property(id, atom),
    }
    .map_err(|err| format!("the window refused the opacity: {err}"))?;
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
        assert_eq!(atom_value(100), u32::MAX);
        assert_eq!(atom_value(255), u32::MAX);
        assert_eq!(atom_value(50), u32::MAX / 2);
        assert_eq!(atom_value(0), 0);
        // The middle of the offered range, so a change of one step is visible
        // in the value rather than being rounded away.
        assert!(atom_value(85) < atom_value(90));
        assert!(atom_value(90) < atom_value(100));
    }

    #[test]
    fn opaque_is_no_property_rather_than_the_maximum() {
        // The compositor's cheap path is the window with no opacity property at
        // all; a window carrying the maximum can stay on the blended one, which
        // is a full-window copy every frame to draw something opaque. So 100 %
        // and above say "take the property away".
        assert_eq!(value_for(100), None);
        assert_eq!(value_for(140), None);
        for percent in [0, 5, 50, 85, 95, 99] {
            assert_eq!(value_for(percent), Some(atom_value(percent)), "{percent}");
        }
    }
}
