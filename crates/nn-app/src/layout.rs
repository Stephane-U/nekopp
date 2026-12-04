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

//! How the window is divided between panes.
//!
//! Split view is the one feature that changes the shape of everything else: two
//! documents on screen at once, each with its own scroll position, its own tab
//! strip, and its own idea of where the caret is. The arithmetic that decides
//! which rectangle belongs to which pane is the part that can be wrong in a way
//! nobody notices until a click lands in the wrong document, so it lives here as
//! a pure function with tests rather than inline in the renderer.

/// How the window is divided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Split {
    /// One pane, filling the window.
    #[default]
    None,
    /// Two panes side by side, divided by a vertical bar.
    Vertical,
    /// Two panes stacked, divided by a horizontal bar.
    Horizontal,
}

impl Split {
    /// Whether there are two panes.
    pub fn is_split(self) -> bool {
        self != Split::None
    }

    /// The other orientation, for a command that flips the split.
    pub fn flipped(self) -> Split {
        match self {
            Split::None => Split::None,
            Split::Vertical => Split::Horizontal,
            Split::Horizontal => Split::Vertical,
        }
    }

    /// The name this split is written as in the settings file.
    ///
    /// Stable, like `Action::name`: a settings file has to keep meaning the
    /// same thing across versions.
    pub fn key(self) -> &'static str {
        match self {
            Split::None => "none",
            Split::Vertical => "vertical",
            Split::Horizontal => "horizontal",
        }
    }

    /// Reads a name written by [`Split::key`].
    pub fn from_key(text: &str) -> Option<Split> {
        Some(match text.trim() {
            "none" => Split::None,
            "vertical" => Split::Vertical,
            "horizontal" => Split::Horizontal,
            _ => return None,
        })
    }

    /// The label the View menu shows.
    pub fn label(self) -> &'static str {
        match self {
            Split::None => "Single View",
            Split::Vertical => "Split Vertically",
            Split::Horizontal => "Split Horizontally",
        }
    }
}

/// A rectangle in window pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    /// Whether `(x, y)` is inside.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// The width of the bar between two panes.
///
/// Wide enough to hit with a mouse and to read as a divider rather than a
/// border. Notepad++ uses a hairline; a hairline is a divider you cannot grab.
pub const DIVIDER: f32 = 6.0;

/// The smallest a pane may become, in pixels.
///
/// A drag that could collapse a pane to nothing would leave a document open with
/// no way to see it, so the ratio is clamped rather than the rectangle.
pub const MIN_PANE: f32 = 120.0;

/// The two pane rectangles for `split` inside `(x, y, width, height)`.
///
/// The first rectangle is the left or top pane. With `Split::None` the second is
/// `None` and the first is the whole area.
///
/// `ratio` is the first pane's share of the space, clamped so neither pane falls
/// below [`MIN_PANE`]. When the window is too narrow for two panes at the
/// minimum, the split is even and the panes are allowed to be small: a window
/// that cannot hold a split should still show both documents rather than one
/// pane of zero width.
pub fn panes(
    split: Split,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    ratio: f32,
) -> (Rect, Option<Rect>) {
    let whole = Rect {
        x,
        y,
        width: width.max(1.0),
        height: height.max(1.0),
    };
    if !split.is_split() {
        return (whole, None);
    }
    let (extent, other) = match split {
        Split::Vertical => (width, height),
        Split::Horizontal => (height, width),
        Split::None => unreachable!(),
    };
    let usable = (extent - DIVIDER).max(1.0);
    let first = clamp_extent(usable, ratio);
    let second = usable - first;
    let (a, b) = match split {
        Split::Vertical => (
            Rect {
                x,
                y,
                width: first,
                height: other,
            },
            Rect {
                x: x + first + DIVIDER,
                y,
                width: second,
                height: other,
            },
        ),
        Split::Horizontal => (
            Rect {
                x,
                y,
                width: other,
                height: first,
            },
            Rect {
                x,
                y: y + first + DIVIDER,
                width: other,
                height: second,
            },
        ),
        Split::None => unreachable!(),
    };
    (a, Some(b))
}

/// Shrinks a pane's left edge by `amount`, keeping it at least a pixel wide.
///
/// The vertical tab strip lives inside the pane it belongs to, so the text has to
/// start to the right of it. Applied to the rectangle rather than to the view's
/// origin so the gutter, the caret, the selection rectangles and the hit testing
/// all move together: a view that knew about the column separately could disagree
/// with the rectangle about where the text begins.
pub fn inset_left(rect: Rect, amount: f32) -> Rect {
    let amount = amount.max(0.0).min(rect.width - 1.0).max(0.0);
    Rect {
        x: rect.x + amount,
        width: rect.width - amount,
        ..rect
    }
}

/// Orders two pane rectangles by focus: the focused pane's first.
///
/// Every caller wants "the focused pane" and "the other one", never "the left
/// one" and "the right one": a hit test that acted on the wrong side of the
/// divider would edit a document the user is not looking at. `focused_second`
/// says which rectangle the focused pane is drawn in, which is how a click in
/// the right-hand view moves the focus without moving either document.
///
/// A single view returns its rectangle unchanged whatever the flag says: a split
/// that has just collapsed leaves the flag set for a frame, and there is no
/// second rectangle to swap with.
pub fn by_focus(first: Rect, second: Option<Rect>, focused_second: bool) -> (Rect, Option<Rect>) {
    match (second, focused_second) {
        (Some(second), true) => (second, Some(first)),
        _ => (first, second),
    }
}

/// The bar between the panes, or `None` when there is one pane.
pub fn divider(split: Split, x: f32, y: f32, width: f32, height: f32, ratio: f32) -> Option<Rect> {
    if !split.is_split() {
        return None;
    }
    let (first, _) = panes(split, x, y, width, height, ratio);
    Some(match split {
        Split::Vertical => Rect {
            x: first.x + first.width,
            y,
            width: DIVIDER,
            height: height.max(1.0),
        },
        Split::Horizontal => Rect {
            x,
            y: first.y + first.height,
            width: width.max(1.0),
            height: DIVIDER,
        },
        Split::None => unreachable!(),
    })
}

/// The ratio a drag to `(x, y)` implies.
///
/// Returns the ratio unchanged when the pointer is nowhere near the axis the
/// divider moves along, so a drag that wanders off the bar does not jump.
pub fn ratio_at(
    split: Split,
    x: f32,
    y: f32,
    origin_x: f32,
    origin_y: f32,
    width: f32,
    height: f32,
) -> f32 {
    let (extent, at, origin) = match split {
        Split::Vertical => (width, x, origin_x),
        Split::Horizontal => (height, y, origin_y),
        Split::None => return 0.5,
    };
    let usable = (extent - DIVIDER).max(1.0);
    let first = (at - origin).clamp(0.0, usable);
    clamp_extent(usable, first / usable) / usable
}

/// Clamps a first-pane extent so neither pane falls below [`MIN_PANE`].
fn clamp_extent(usable: f32, ratio: f32) -> f32 {
    let ratio = ratio.clamp(0.0, 1.0);
    let wanted = usable * ratio;
    if usable < MIN_PANE * 2.0 {
        // Too small to honour the minimum: split evenly rather than show one
        // pane and a sliver.
        return usable * 0.5;
    }
    wanted.clamp(MIN_PANE, usable - MIN_PANE)
}

use nn_shared::dock::{Edge, Panel};

/// How tall a docked panel's title bar is: the strip that names it and that a
/// drag moves it by.
pub const TITLE: f32 = 20.0;

/// How wide the splitter between a dock and the text is.
///
/// The same as [`DIVIDER`], because it is the same gesture: a drag on a bar that
/// makes something bigger or smaller. Six pixels is what a mouse can hit.
pub const GRIP: f32 = DIVIDER;

/// The smallest the editor may become before a dock stops growing.
///
/// One page of text, so a panel can never push the document out of the window.
pub const MIN_EDITOR: f32 = 120.0;

/// What one panel asks for: which edge, and how much of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub panel: Panel,
    /// The edge it is against, or `Float`, which the division ignores.
    pub edge: Edge,
    /// Its height on the top and bottom edges, its width on the left and right.
    pub wanted: f32,
}

/// A floating panel's place and size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Float {
    pub panel: Panel,
    pub at: (f32, f32),
    pub size: (f32, f32),
}

/// Every rectangle the window's panels take, and the one the text keeps.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Docked {
    /// The area the panes divide between them.
    pub editor: Rect,
    /// One entry per docked panel, in the order they are stacked.
    pub slots: Vec<(Panel, Rect)>,
    /// One entry per floating panel, over the text.
    pub floats: Vec<(Panel, Rect)>,
    /// The edge each placed panel is against, floating ones included.
    ///
    /// Kept beside the rectangles rather than looked up in the `Dock` again so
    /// that a renderer holding only the geometry can still ask which side the
    /// title bar's splitter is on -- the one thing about a slot that is not a
    /// rectangle.
    pub edges: Vec<(Panel, Edge)>,
}

impl Docked {
    /// The rectangle `panel` was placed in, floating or docked.
    pub fn rect(&self, panel: Panel) -> Option<Rect> {
        self.slots
            .iter()
            .chain(self.floats.iter())
            .find(|(name, _)| *name == panel)
            .map(|(_, rect)| *rect)
    }

    /// The edge `panel` was placed against, or `None` when it is not on screen.
    pub fn edge(&self, panel: Panel) -> Option<Edge> {
        self.edges
            .iter()
            .find(|(name, _)| *name == panel)
            .map(|(_, edge)| *edge)
    }

    /// The area of `panel`'s content: its rectangle less its title bar and the
    /// splitter, which are the two strips the reader can grab.
    pub fn content(&self, panel: Panel) -> Option<Rect> {
        let rect = self.rect(panel)?;
        let edge = self.edge(panel)?;
        Some(content_rect(rect, edge))
    }

    /// Whether `(x, y)` is inside `panel`'s rectangle.
    pub fn contains(&self, panel: Panel, x: f32, y: f32) -> bool {
        self.rect(panel).is_some_and(|rect| rect.contains(x, y))
    }
}

/// The thickest strip, in pixels, that a drop counts as an edge rather than the
/// middle of the window.
///
/// A title let go near a side docks the panel there; let go in the middle, the
/// panel floats. Four tenths of the smaller side is a band a pointer can reach
/// without aiming, and the middle fifth is what is left.
pub const DROP_BAND: f32 = 0.25;

/// Which edge a panel dropped at `(x, y)` belongs to.
///
/// The nearest side wins when the pointer is inside its band; otherwise the
/// panel floats where it was let go. `bounds` is the area the docks divide, so a
/// drop is measured against the part of the window panels live in rather than
/// against the window, which has a menu bar above it and a status bar below.
pub fn edge_at(bounds: Rect, x: f32, y: f32) -> Edge {
    let band_x = (bounds.width * DROP_BAND).clamp(24.0, 220.0);
    let band_y = (bounds.height * DROP_BAND).clamp(24.0, 220.0);
    let distances = [
        (Edge::Left, (x - bounds.x).abs()),
        (Edge::Top, (y - bounds.y).abs()),
        (
            Edge::Right,
            (bounds.x + bounds.width - x).abs(),
        ),
        (Edge::Bottom, (bounds.y + bounds.height - y).abs()),
    ];
    let mut best: Option<(Edge, f32, f32)> = None;
    for (edge, distance) in distances {
        let band = if edge.is_horizontal() { band_y } else { band_x };
        if distance > band {
            continue;
        }
        if best.is_none_or(|(_, closest, _)| distance < closest) {
            best = Some((edge, distance, band));
        }
    }
    best.map_or(Edge::Float, |(edge, _, _)| edge)
}

/// How big a panel is when it is lifted off its edge.
///
/// A floating panel keeps no size of its own in the settings -- only its
/// top-left corner -- so the window gives it a box a list reads in: wide enough
/// for a path, tall enough for a dozen rows. The layout clamps it into the
/// window, so a small window gets a smaller box rather than one off screen.
pub const FLOAT_WIDTH: f32 = 360.0;
/// See [`FLOAT_WIDTH`].
pub const FLOAT_HEIGHT: f32 = 220.0;

/// Divides `bounds` between the panels `slots` describes and the text.
///
/// The four edges take their share in turn -- top, bottom, left, right -- so the
/// left and right docks fit between the top and bottom ones rather than under
/// them: a corner belongs to somebody, not to both. Within one edge the stack
/// grows inwards from the window's edge, in the order the dock lists it, which is
/// the order the reader sees.
///
/// Each stack is capped so the text keeps [`MIN_EDITOR`] on that axis: a window
/// too small for its panels shares what it has, and the document is never the
/// thing that goes first. A floating panel takes no part in the division and is
/// clamped into `bounds`, so a window that shrank does not leave one off screen.
pub fn docked(bounds: Rect, slots: &[Slot], floats: &[Float]) -> Docked {
    let mut editor = Rect {
        width: bounds.width.max(1.0),
        height: bounds.height.max(1.0),
        ..bounds
    };
    let mut placed = Vec::new();
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        let here: Vec<&Slot> = slots
            .iter()
            .filter(|slot| slot.edge == edge)
            .collect();
        if here.is_empty() {
            continue;
        }
        let total: f32 = here.iter().map(|slot| slot.wanted.max(0.0)).sum();
        let room = if edge.is_horizontal() {
            (editor.height - MIN_EDITOR).max(0.0)
        } else {
            (editor.width - MIN_EDITOR).max(0.0)
        };
        let share = if total > room && total > 0.0 {
            room / total
        } else {
            1.0
        };
        for slot in here {
            let thickness = (slot.wanted.max(0.0) * share).min(if edge.is_horizontal() {
                editor.height
            } else {
                editor.width
            });
            let (rect, left) = match edge {
                Edge::Top => (
                    Rect {
                        x: editor.x,
                        y: editor.y,
                        width: editor.width,
                        height: thickness,
                    },
                    Rect {
                        y: editor.y + thickness,
                        height: (editor.height - thickness).max(1.0),
                        ..editor
                    },
                ),
                Edge::Bottom => (
                    Rect {
                        x: editor.x,
                        y: editor.y + editor.height - thickness,
                        width: editor.width,
                        height: thickness,
                    },
                    Rect {
                        height: (editor.height - thickness).max(1.0),
                        ..editor
                    },
                ),
                Edge::Left => (
                    Rect {
                        x: editor.x,
                        y: editor.y,
                        width: thickness,
                        height: editor.height,
                    },
                    Rect {
                        x: editor.x + thickness,
                        width: (editor.width - thickness).max(1.0),
                        ..editor
                    },
                ),
                Edge::Right => (
                    Rect {
                        x: editor.x + editor.width - thickness,
                        y: editor.y,
                        width: thickness,
                        height: editor.height,
                    },
                    Rect {
                        width: (editor.width - thickness).max(1.0),
                        ..editor
                    },
                ),
                Edge::Float => continue,
            };
            editor = left;
            placed.push((slot.panel, rect));
        }
    }
    let floats: Vec<(Panel, Rect)> = floats
        .iter()
        .map(|float| {
            let width = float.size.0.clamp(1.0, bounds.width.max(1.0));
            let height = float.size.1.clamp(1.0, bounds.height.max(1.0));
            let x = float
                .at
                .0
                .clamp(bounds.x, (bounds.x + bounds.width - width).max(bounds.x));
            let y = float
                .at
                .1
                .clamp(bounds.y, (bounds.y + bounds.height - height).max(bounds.y));
            (
                float.panel,
                Rect {
                    x,
                    y,
                    width,
                    height,
                },
            )
        })
        .collect();
    let mut edges: Vec<(Panel, Edge)> = slots
        .iter()
        .map(|slot| (slot.panel, slot.edge))
        .collect();
    edges.extend(floats.iter().map(|(panel, _)| (*panel, Edge::Float)));
    Docked {
        editor,
        slots: placed,
        floats,
        edges,
    }
}

/// The title bar of a docked panel: always the top band, so the name reads the
/// same way whichever edge the panel is against.
pub fn title_rect(slot: Rect) -> Rect {
    Rect {
        height: TITLE.min(slot.height),
        ..slot
    }
}

/// The splitter of a docked panel: the strip on the side the text is on.
pub fn grip_rect(slot: Rect, edge: Edge) -> Rect {
    match edge {
        Edge::Top => Rect {
            y: slot.y + slot.height - GRIP.min(slot.height),
            height: GRIP.min(slot.height),
            ..slot
        },
        Edge::Bottom => Rect {
            height: GRIP.min(slot.height),
            ..slot
        },
        Edge::Left => Rect {
            x: slot.x + slot.width - GRIP.min(slot.width),
            width: GRIP.min(slot.width),
            ..slot
        },
        Edge::Right => Rect {
            width: GRIP.min(slot.width),
            ..slot
        },
        Edge::Float => slot,
    }
}

/// What is left of a docked panel once its title bar and its splitter are taken
/// out: where its content is drawn.
pub fn content_rect(slot: Rect, edge: Edge) -> Rect {
    let title = TITLE.min(slot.height);
    let tall_grip = GRIP.min(slot.height);
    let wide_grip = GRIP.min(slot.width);
    // A bottom dock wears the name at the top and the splitter above it, so its
    // content starts under both; a top dock wears the splitter at the bottom and
    // the name above it.
    let (top, bottom, left, right) = match edge {
        Edge::Top => (title, tall_grip, 0.0, 0.0),
        Edge::Bottom => (title + tall_grip, 0.0, 0.0, 0.0),
        Edge::Left => (title, 0.0, 0.0, wide_grip),
        Edge::Right => (title, 0.0, wide_grip, 0.0),
        Edge::Float => (title, 0.0, 0.0, 0.0),
    };
    let width = (slot.width - left - right).max(0.0);
    let height = (slot.height - top - bottom).max(0.0);
    Rect {
        x: slot.x + left,
        y: slot.y + top,
        width,
        height,
    }
}

/// The hit test for a floating panel's title bar, which is what moves it.
pub fn float_title(rect: Rect) -> Rect {
    title_rect(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 1000.0;
    const H: f32 = 800.0;

    fn default_slots() -> Vec<Slot> {
        vec![
            Slot {
                panel: Panel::Results,
                edge: Edge::Bottom,
                wanted: 168.0,
            },
            Slot {
                panel: Panel::DocumentList,
                edge: Edge::Bottom,
                wanted: 168.0,
            },
            Slot {
                panel: Panel::ChangeHistory,
                edge: Edge::Bottom,
                wanted: 168.0,
            },
            Slot {
                panel: Panel::FunctionList,
                edge: Edge::Right,
                wanted: 220.0,
            },
            Slot {
                panel: Panel::Folder,
                edge: Edge::Left,
                wanted: 240.0,
            },
        ]
    }

    #[test]
    fn the_default_dock_leaves_the_text_the_middle_of_the_window() {
        let bounds = Rect {
            x: 0.0,
            y: 40.0,
            width: 1000.0,
            height: 760.0,
        };
        let docked = docked(bounds, &default_slots(), &[]);
        // Three lists of 168 over the status bar, a 240 column on the left and a
        // 220 one on the right, and the text has the rest.
        assert_eq!(
            docked.editor,
            Rect {
                x: 240.0,
                y: 40.0,
                width: 540.0,
                height: 256.0,
            }
        );
        assert_eq!(docked.slots.len(), 5);
        // The bottom stack grows up from the window's bottom, so the first panel
        // the dock lists is the one nearest the edge.
        assert_eq!(
            docked.slots[0],
            (
                Panel::Results,
                Rect {
                    x: 0.0,
                    y: 632.0,
                    width: 1000.0,
                    height: 168.0
                }
            )
        );
        assert_eq!(
            docked.slots[1],
            (
                Panel::DocumentList,
                Rect {
                    x: 0.0,
                    y: 464.0,
                    width: 1000.0,
                    height: 168.0
                }
            )
        );
        // The side docks are inside the bottom band, and take its height.
        assert_eq!(
            docked.slots[3],
            (
                Panel::Folder,
                Rect {
                    x: 0.0,
                    y: 40.0,
                    width: 240.0,
                    height: 256.0
                }
            )
        );
        assert_eq!(
            docked.slots[4],
            (
                Panel::FunctionList,
                Rect {
                    x: 780.0,
                    y: 40.0,
                    width: 220.0,
                    height: 256.0
                }
            )
        );
    }

    #[test]
    fn a_panel_on_the_top_edge_takes_the_full_width_before_the_sides() {
        let bounds = Rect {
            x: 0.0,
            y: 40.0,
            width: 1000.0,
            height: 760.0,
        };
        let slots = vec![
            Slot {
                panel: Panel::Results,
                edge: Edge::Top,
                wanted: 100.0,
            },
            Slot {
                panel: Panel::Folder,
                edge: Edge::Left,
                wanted: 240.0,
            },
        ];
        let docked = docked(bounds, &slots, &[]);
        assert_eq!(
            docked.slots[0],
            (
                Panel::Results,
                Rect {
                    x: 0.0,
                    y: 40.0,
                    width: 1000.0,
                    height: 100.0
                }
            )
        );
        // The left dock starts under it and takes what is left.
        assert_eq!(
            docked.slots[1],
            (
                Panel::Folder,
                Rect {
                    x: 0.0,
                    y: 140.0,
                    width: 240.0,
                    height: 660.0
                }
            )
        );
        assert_eq!(docked.editor.x, 240.0);
        assert_eq!(docked.editor.y, 140.0);
        assert_eq!(docked.editor.height, 660.0);
    }

    #[test]
    fn a_stack_too_thick_for_the_window_shares_what_it_has() {
        // Three lists of 168 in a window 300 high: taken as asked they would
        // leave nothing of the document, so they are scaled into the 180 the
        // editor can spare.
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 300.0,
        };
        let docked = docked(bounds, &default_slots(), &[]);
        for (panel, rect) in &docked.slots {
            if matches!(panel, Panel::Results | Panel::DocumentList | Panel::ChangeHistory) {
                assert!((rect.height - 60.0).abs() < 0.01, "{panel:?} took {}", rect.height);
            }
        }
        assert!((docked.editor.height - MIN_EDITOR).abs() < 0.01);
        // And the two columns, which fit, are left at the size they asked for.
        assert_eq!(docked.editor.x, 240.0);
    }

    #[test]
    fn a_float_is_kept_inside_the_window_it_belongs_to() {
        let bounds = Rect {
            x: 0.0,
            y: 40.0,
            width: 500.0,
            height: 400.0,
        };
        let floats = vec![
            Float {
                panel: Panel::Results,
                at: (100.0, 80.0),
                size: (300.0, 200.0),
            },
            // Dropped past the right edge: pulled back so all of it is on screen.
            Float {
                panel: Panel::Folder,
                at: (480.0, 420.0),
                size: (300.0, 200.0),
            },
        ];
        let docked = docked(bounds, &[], &floats);
        assert_eq!(docked.floats[0].1.x, 100.0);
        assert_eq!(docked.floats[1].1.x, 200.0);
        assert_eq!(docked.floats[1].1.y, 240.0);
        // A float takes no part in the division: the text keeps the window.
        assert_eq!(docked.editor, bounds);
    }

    #[test]
    fn a_slot_is_a_name_a_splitter_and_a_content_rect() {
        let slot = Rect {
            x: 10.0,
            y: 100.0,
            width: 400.0,
            height: 200.0,
        };
        // The name is always the top band, so it reads the same way on every
        // edge.
        assert_eq!(
            title_rect(slot),
            Rect {
                height: TITLE,
                ..slot
            }
        );
        // The splitter is on the side the text is on.
        let bottom = grip_rect(slot, Edge::Bottom);
        assert_eq!((bottom.y, bottom.height), (100.0, GRIP));
        let top = grip_rect(slot, Edge::Top);
        assert_eq!((top.y, top.height), (300.0 - GRIP, GRIP));
        let left = grip_rect(slot, Edge::Left);
        assert_eq!((left.x, left.width), (410.0 - GRIP, GRIP));
        let right = grip_rect(slot, Edge::Right);
        assert_eq!((right.x, right.width), (10.0, GRIP));
        // The content is what is left: under the name and the splitter on the
        // bottom edge, under the name and above the splitter on the top one,
        // and inset by the splitter on the sides.
        let bottom = content_rect(slot, Edge::Bottom);
        assert_eq!(bottom.y, 100.0 + TITLE + GRIP);
        assert_eq!(bottom.height, 200.0 - TITLE - GRIP);
        assert_eq!(bottom.width, 400.0);
        let top = content_rect(slot, Edge::Top);
        assert_eq!(top.y, 100.0 + TITLE);
        assert_eq!(top.height, 200.0 - TITLE - GRIP);
        let left_dock = content_rect(slot, Edge::Left);
        assert_eq!((left_dock.x, left_dock.width), (10.0, 400.0 - GRIP));
        assert_eq!(left_dock.height, 200.0 - TITLE);
        let right_dock = content_rect(slot, Edge::Right);
        assert_eq!((right_dock.x, right_dock.width), (10.0 + GRIP, 400.0 - GRIP));
        // A panel too small for its own chrome still answers with something
        // inside itself rather than a negative width.
        let thin = Rect {
            width: 4.0,
            height: 4.0,
            ..slot
        };
        let squeezed = content_rect(thin, Edge::Bottom);
        assert!(squeezed.width <= 4.0 && squeezed.height >= 0.0);
    }

    #[test]
    fn a_dropped_title_lands_on_the_edge_it_was_let_go_over_or_floats() {
        let bounds = Rect {
            x: 0.0,
            y: 100.0,
            width: W,
            height: H,
        };
        // Inside a band, the nearest side wins.
        assert_eq!(edge_at(bounds, 40.0, 400.0), Edge::Left);
        assert_eq!(edge_at(bounds, 960.0, 400.0), Edge::Right);
        assert_eq!(edge_at(bounds, 500.0, 110.0), Edge::Top);
        assert_eq!(edge_at(bounds, 500.0, 890.0), Edge::Bottom);
        // The middle is nobody's edge: the panel floats where it was dropped.
        assert_eq!(edge_at(bounds, 500.0, 450.0), Edge::Float);
        // A corner is one edge, not two, and it is the nearer one.
        assert_eq!(edge_at(bounds, 30.0, 110.0), Edge::Top);
        assert_eq!(edge_at(bounds, 30.0, 130.0), Edge::Left);
        // A window too small for bands still answers: the bands are a minimum,
        // not a fraction that could round to nothing.
        let small = Rect {
            x: 0.0,
            y: 0.0,
            width: 60.0,
            height: 60.0,
        };
        assert_eq!(edge_at(small, 1.0, 30.0), Edge::Left);
        assert_eq!(edge_at(small, 30.0, 30.0), Edge::Float);
    }

    #[test]
    fn a_placed_panel_can_be_asked_for_its_rectangle_its_edge_and_its_content() {
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            width: W,
            height: H,
        };
        let floats = vec![Float {
            panel: Panel::Results,
            at: (100.0, 80.0),
            size: (300.0, 200.0),
        }];
        let slots = vec![Slot {
            panel: Panel::FunctionList,
            edge: Edge::Right,
            wanted: 220.0,
        }];
        let placed = docked(bounds, &slots, &floats);
        // The docked one: its rectangle is the slot on the right, and its
        // content is inset by the splitter that side.
        let rect = placed.rect(Panel::FunctionList).expect("docked");
        assert_eq!(rect.x + rect.width, W);
        assert_eq!(placed.edge(Panel::FunctionList), Some(Edge::Right));
        let content = placed.content(Panel::FunctionList).expect("content");
        assert_eq!(content.x, rect.x + GRIP);
        assert_eq!(content.y, rect.y + TITLE);
        // The floating one is over the text and its content is under its title.
        let rect = placed.rect(Panel::Results).expect("floating");
        assert_eq!((rect.x, rect.y), (100.0, 80.0));
        assert_eq!(placed.edge(Panel::Results), Some(Edge::Float));
        let content = placed.content(Panel::Results).expect("content");
        assert_eq!(content.y, 80.0 + TITLE);
        assert_eq!(content.height, 200.0 - TITLE);
        // A panel nobody placed answers nothing, and a point in a placed one is
        // in it.
        assert_eq!(placed.rect(Panel::Folder), None);
        assert_eq!(placed.content(Panel::Folder), None);
        assert!(placed.contains(Panel::Results, 150.0, 100.0));
        assert!(!placed.contains(Panel::Results, 450.0, 100.0));
    }

    #[test]
    fn every_split_round_trips_through_its_key() {
        for split in [Split::None, Split::Vertical, Split::Horizontal] {
            assert_eq!(Split::from_key(split.key()), Some(split));
        }
    }

    #[test]
    fn an_unknown_split_key_is_rejected() {
        assert_eq!(Split::from_key("diagonal"), None);
        assert_eq!(Split::from_key(""), None);
    }

    #[test]
    fn one_pane_fills_the_window() {
        let (a, b) = panes(Split::None, 0.0, 0.0, W, H, 0.5);
        assert_eq!(
            a,
            Rect {
                x: 0.0,
                y: 0.0,
                width: W,
                height: H
            }
        );
        assert!(b.is_none());
    }

    #[test]
    fn a_vertical_split_is_side_by_side() {
        let (a, b) = panes(Split::Vertical, 0.0, 0.0, W, H, 0.5);
        let b = b.unwrap();
        assert_eq!(a.height, H);
        assert_eq!(b.height, H);
        assert_eq!(a.y, 0.0);
        assert_eq!(b.y, 0.0);
        assert_eq!(a.width + DIVIDER + b.width, W);
        assert_eq!(b.x, a.x + a.width + DIVIDER);
    }

    #[test]
    fn a_horizontal_split_is_stacked() {
        let (a, b) = panes(Split::Horizontal, 0.0, 0.0, W, H, 0.5);
        let b = b.unwrap();
        assert_eq!(a.width, W);
        assert_eq!(b.width, W);
        assert_eq!(a.x, 0.0);
        assert_eq!(b.x, 0.0);
        assert_eq!(a.height + DIVIDER + b.height, H);
        assert_eq!(b.y, a.y + a.height + DIVIDER);
    }

    #[test]
    fn the_panes_do_not_overlap() {
        for split in [Split::Vertical, Split::Horizontal] {
            let (a, b) = panes(split, 0.0, 0.0, W, H, 0.5);
            let b = b.unwrap();
            // The far corner of the first pane is not inside the second.
            assert!(!b.contains(a.x + a.width - 1.0, a.y + a.height - 1.0));
            assert!(!a.contains(b.x, b.y));
        }
    }

    #[test]
    fn the_ratio_moves_the_divider() {
        let (a, _) = panes(Split::Vertical, 0.0, 0.0, W, H, 0.25);
        assert!((a.width - (W - DIVIDER) * 0.25).abs() < 0.01);
    }

    #[test]
    fn a_pane_never_falls_below_the_minimum() {
        for ratio in [0.0, 0.001, 0.5, 0.999, 1.0] {
            let (a, b) = panes(Split::Vertical, 0.0, 0.0, W, H, ratio);
            let b = b.unwrap();
            assert!(a.width >= MIN_PANE, "ratio {ratio}: {}", a.width);
            assert!(b.width >= MIN_PANE, "ratio {ratio}: {}", b.width);
        }
    }

    #[test]
    fn a_window_too_narrow_to_split_splits_evenly() {
        let (a, b) = panes(Split::Vertical, 0.0, 0.0, 200.0, H, 0.9);
        let b = b.unwrap();
        assert!((a.width - b.width).abs() < 0.01);
    }

    #[test]
    fn the_origin_is_respected() {
        let (a, b) = panes(Split::Vertical, 40.0, 60.0, W, H, 0.5);
        let b = b.unwrap();
        assert_eq!(a.x, 40.0);
        assert_eq!(a.y, 60.0);
        assert_eq!(b.y, 60.0);
        assert_eq!(b.x + b.width, 40.0 + W);
    }

    #[test]
    fn the_divider_sits_between_the_panes() {
        let (a, b) = panes(Split::Vertical, 0.0, 0.0, W, H, 0.5);
        let b = b.unwrap();
        let d = divider(Split::Vertical, 0.0, 0.0, W, H, 0.5).unwrap();
        assert_eq!(d.x, a.x + a.width);
        assert_eq!(d.width, DIVIDER);
        assert_eq!(d.x + d.width, b.x);
        assert_eq!(d.height, H);
    }

    #[test]
    fn a_horizontal_divider_spans_the_width() {
        let d = divider(Split::Horizontal, 0.0, 0.0, W, H, 0.5).unwrap();
        assert_eq!(d.x, 0.0);
        assert_eq!(d.width, W);
        assert_eq!(d.height, DIVIDER);
    }

    #[test]
    fn there_is_no_divider_without_a_split() {
        assert!(divider(Split::None, 0.0, 0.0, W, H, 0.5).is_none());
    }

    #[test]
    fn a_drag_on_the_divider_round_trips() {
        let (a, _) = panes(Split::Vertical, 0.0, 0.0, W, H, 0.5);
        let at = a.x + a.width;
        let ratio = ratio_at(Split::Vertical, at, 0.0, 0.0, 0.0, W, H);
        assert!((ratio - 0.5).abs() < 0.01, "{ratio}");
    }

    #[test]
    fn a_drag_past_the_edge_clamps() {
        let left = ratio_at(Split::Vertical, -500.0, 0.0, 0.0, 0.0, W, H);
        let right = ratio_at(Split::Vertical, 5000.0, 0.0, 0.0, 0.0, W, H);
        assert!(left < 0.2, "{left}");
        assert!(right > 0.8, "{right}");
        // And the clamped ratio still produces two legal panes.
        let (a, b) = panes(Split::Vertical, 0.0, 0.0, W, H, left);
        assert!(a.width >= MIN_PANE);
        assert!(b.unwrap().width >= MIN_PANE);
    }

    #[test]
    fn a_drag_ignores_the_other_axis() {
        let a = ratio_at(Split::Vertical, 500.0, 0.0, 0.0, 0.0, W, H);
        let b = ratio_at(Split::Vertical, 500.0, 700.0, 0.0, 0.0, W, H);
        assert_eq!(a, b);
    }

    #[test]
    fn a_horizontal_drag_measures_from_the_pane_area_top() {
        // The pane area starts below the menu and toolbar, so a drag at y = 500
        // in a window whose pane area starts at 60 is 440 pixels in, not 500.
        let top = 60.0;
        let at = top + (H - DIVIDER) * 0.25;
        let ratio = ratio_at(Split::Horizontal, 0.0, at, 0.0, top, W, H);
        assert!((ratio - 0.25).abs() < 0.01, "{ratio}");
    }

    #[test]
    fn a_click_lands_in_at_most_one_pane() {
        for split in [Split::Vertical, Split::Horizontal] {
            for ratio in [0.2, 0.5, 0.8] {
                let (a, b) = panes(split, 0.0, 0.0, W, H, ratio);
                let b = b.unwrap();
                for (x, y) in [(5.0, 5.0), (W - 5.0, H - 5.0), (W / 2.0, H / 2.0)] {
                    assert!(
                        !(a.contains(x, y) && b.contains(x, y)),
                        "{split:?} at {ratio}: ({x}, {y}) is in both"
                    );
                }
            }
        }
    }

    #[test]
    fn flipping_swaps_the_orientation() {
        assert_eq!(Split::Vertical.flipped(), Split::Horizontal);
        assert_eq!(Split::Horizontal.flipped(), Split::Vertical);
        assert_eq!(Split::None.flipped(), Split::None);
    }

    #[test]
    fn only_a_split_has_two_panes() {
        assert!(!Split::None.is_split());
        assert!(Split::Vertical.is_split());
        assert!(Split::Horizontal.is_split());
    }

    #[test]
    fn the_focused_rectangle_comes_first() {
        let a = Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 50.0,
        };
        let b = Rect {
            x: 110.0,
            y: 0.0,
            width: 200.0,
            height: 50.0,
        };
        assert_eq!(by_focus(a, Some(b), false), (a, Some(b)));
        assert_eq!(by_focus(a, Some(b), true), (b, Some(a)));
    }

    #[test]
    fn a_single_view_ignores_the_focus_order() {
        // The flag outlives the split by a frame when the last tab of one view
        // closes, and a stale `true` must not make the geometry look for a
        // second pane that is no longer there.
        let a = Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 50.0,
        };
        assert_eq!(by_focus(a, None, false), (a, None));
        assert_eq!(by_focus(a, None, true), (a, None));
    }

    #[test]
    fn an_inset_moves_the_left_edge_and_keeps_the_right_one() {
        let rect = Rect {
            x: 100.0,
            y: 20.0,
            width: 400.0,
            height: 300.0,
        };
        let inset = inset_left(rect, 168.0);
        assert_eq!(inset.x, 268.0);
        assert_eq!(inset.width, 232.0);
        assert_eq!(inset.x + inset.width, rect.x + rect.width);
        assert_eq!(inset.y, rect.y);
        assert_eq!(inset.height, rect.height);
    }

    #[test]
    fn an_inset_never_swallows_the_whole_pane() {
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 300.0,
        };
        let inset = inset_left(rect, 500.0);
        assert!(inset.width >= 1.0, "{}", inset.width);
    }

    #[test]
    fn a_zero_inset_changes_nothing() {
        let rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 400.0,
            height: 300.0,
        };
        assert_eq!(inset_left(rect, 0.0), rect);
    }

    #[test]
    fn every_split_has_a_label() {
        for split in [Split::None, Split::Vertical, Split::Horizontal] {
            assert!(!split.label().is_empty());
        }
    }
}
