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

//! Where the windows a reader can open are kept.
//!
//! Notepad++ gives every panel a home on one of the four edges and lets the
//! reader move it: drag its title bar to another edge, let go over the middle of
//! the window and it floats, drop it on another panel's edge and the two share
//! that edge in a stack. The strip along the boundary is a grip, and dragging it
//! makes the panel thicker or thinner.
//!
//! The part that has to be shared is what a *dock* is: which panel sits on which
//! edge, in what order, how thick, and where a floating one was left. That is
//! this module -- a value, not a window: it can be written to the settings file,
//! read back, stepped from a menu and tested without a surface anywhere in
//! sight. Turning it into rectangles is `nn_app::layout`'s job, and drawing into
//! those rectangles is the renderer's.
//!
//! The five panels are the ones this build has, and a plugin's panel is the
//! sixth kind: `Panel::Plugin(slot)` is the slot `nn_core::plugin::PluginPanel`
//! arrived in, so a placement nothing draws is still not a panel -- a closed
//! plugin panel is simply not placed.

use std::fmt::Write;

/// The windows that can be docked, floated, stacked and resized.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Panel {
    /// The find-in-files tree.
    Results,
    /// The list of open documents.
    DocumentList,
    /// The undo stack as a list.
    ChangeHistory,
    /// The symbols of the document in front.
    FunctionList,
    /// The workspace tree.
    Folder,
    /// A panel a plugin opened, by the slot it arrived in.
    ///
    /// The number is the slot rather than the plugin: a plugin has one panel
    /// list of its own, the host hands the open ones over, and the slot is what
    /// keeps a placement on the panel it belongs to. A slot a plugin has closed
    /// is a panel that is not on screen, not a panel at another address.
    Plugin(u8),
}

impl Panel {
    /// The five panels this build has of its own, in the order a menu offers
    /// them.
    ///
    /// The menu rows and the commands behind them are about these: a plugin's
    /// panel is the plugin's to open and close, and the row that would move it
    /// would need a name a menu cannot spell.
    pub const BUILT_IN: [Panel; 5] = [
        Panel::Results,
        Panel::DocumentList,
        Panel::ChangeHistory,
        Panel::FunctionList,
        Panel::Folder,
    ];

    /// Every panel a dock can place: the five, then one slot per panel a plugin
    /// may have open.
    pub const ALL: [Panel; 5 + nn_core::plugin::MAX_PANELS] = [
        Panel::Results,
        Panel::DocumentList,
        Panel::ChangeHistory,
        Panel::FunctionList,
        Panel::Folder,
        Panel::Plugin(0),
        Panel::Plugin(1),
        Panel::Plugin(2),
        Panel::Plugin(3),
        Panel::Plugin(4),
        Panel::Plugin(5),
        Panel::Plugin(6),
        Panel::Plugin(7),
    ];

    /// The name this panel is written as, in the settings file and the menu.
    ///
    /// Stable: a settings file has to keep meaning the same thing across
    /// versions, so this is the key rather than the label. Owned because a
    /// plugin's slot is a number the key carries: `plugin_3`.
    pub fn key(self) -> String {
        match self {
            Panel::Results => "results".to_string(),
            Panel::DocumentList => "document_list".to_string(),
            Panel::ChangeHistory => "change_history".to_string(),
            Panel::FunctionList => "function_list".to_string(),
            Panel::Folder => "folder".to_string(),
            Panel::Plugin(slot) => format!("plugin_{slot}"),
        }
    }

    /// The label the menu shows, and a plugin panel's fallback title.
    ///
    /// A plugin's panel wears the name the plugin gave it, which is not a
    /// constant; this is what a panel with no title of its own is called.
    pub fn label(self) -> &'static str {
        match self {
            Panel::Results => "Find Results",
            Panel::DocumentList => "Document List",
            Panel::ChangeHistory => "Change History",
            Panel::FunctionList => "Function List",
            Panel::Folder => "Folder as Workspace",
            Panel::Plugin(_) => "Plugin Panel",
        }
    }

    /// The slot this panel is a plugin's in, and `None` for the five built-ins.
    pub fn plugin(self) -> Option<u8> {
        match self {
            Panel::Plugin(slot) => Some(slot),
            _ => None,
        }
    }

    /// Whether this is a plugin's panel rather than one of the five.
    pub fn is_plugin(self) -> bool {
        self.plugin().is_some()
    }

    /// Reads a name written by [`Panel::key`].
    pub fn from_key(text: &str) -> Option<Panel> {
        if let Some(slot) = text.strip_prefix("plugin_") {
            let slot = slot.parse::<u8>().ok()?;
            return ((slot as usize) < nn_core::plugin::MAX_PANELS).then_some(Panel::Plugin(slot));
        }
        Panel::BUILT_IN
            .into_iter()
            .find(|panel| panel.key() == text)
    }
}

/// The edge a panel is kept against, or that it floats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Edge {
    Top,
    Right,
    #[default]
    Bottom,
    Left,
    /// Not against an edge at all: a small window of its own, over the text.
    Float,
}

impl Edge {
    /// The four docked edges, in the order the menu steps through them.
    pub const DOCKED: [Edge; 4] = [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left];

    /// Whether this edge takes height rather than width.
    pub fn is_horizontal(self) -> bool {
        matches!(self, Edge::Top | Edge::Bottom)
    }

    /// Whether the panel is against an edge at all.
    pub fn is_docked(self) -> bool {
        self != Edge::Float
    }

    /// The name this edge is written as.
    pub fn key(self) -> &'static str {
        match self {
            Edge::Top => "top",
            Edge::Right => "right",
            Edge::Bottom => "bottom",
            Edge::Left => "left",
            Edge::Float => "float",
        }
    }

    /// Reads a name written by [`Edge::key`].
    pub fn from_key(text: &str) -> Option<Edge> {
        Some(match text {
            "top" => Edge::Top,
            "right" => Edge::Right,
            "bottom" => Edge::Bottom,
            "left" => Edge::Left,
            "float" => Edge::Float,
            _ => return None,
        })
    }

    /// The label a menu row shows.
    pub fn label(self) -> &'static str {
        match self {
            Edge::Top => "Dock at Top",
            Edge::Right => "Dock at Right",
            Edge::Bottom => "Dock at Bottom",
            Edge::Left => "Dock at Left",
            Edge::Float => "Float",
        }
    }

    /// The edge this one steps to.
    ///
    /// Top, right, bottom, left, float and round again: the order a reader
    /// presses the row in to find the corner they wanted. Float is last because
    /// it is the odd one rather than the fifth edge.
    pub fn next(self) -> Edge {
        match self {
            Edge::Top => Edge::Right,
            Edge::Right => Edge::Bottom,
            Edge::Bottom => Edge::Left,
            Edge::Left => Edge::Float,
            Edge::Float => Edge::Top,
        }
    }
}

/// Where one panel is kept.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// The edge it is against, or that it floats.
    pub edge: Edge,
    /// How thick it is on that edge, in pixels at scale 1: its height on the top
    /// and bottom edges, its width on the left and right ones. Ignored while it
    /// floats, which keeps the thickness it had when it was lifted so putting it
    /// back does not have to be sized again.
    pub extent: f32,
    /// Where its top-left corner sits when it floats, in pixels from the
    /// window's.
    pub float_at: (f32, f32),
}

impl Placement {
    /// A placement on `edge` at `extent`, floating at the top left.
    pub fn new(edge: Edge, extent: f32) -> Placement {
        Placement {
            edge,
            extent: clamp_extent(extent),
            float_at: (48.0, 48.0),
        }
    }
}

/// The thinnest a docked panel may be made.
///
/// A title bar and a row of content: thinner than this and the panel is a rule
/// with a name on it, which is not a state a drag should be able to reach.
pub const MIN_EXTENT: f32 = 32.0;

/// The thickest a docked panel may be made.
///
/// Half the window is where a panel stops being a panel and becomes the window;
/// the layout caps it again against the room the text needs.
pub const MAX_EXTENT: f32 = 900.0;

/// Clamps a thickness to what a panel may be.
pub fn clamp_extent(extent: f32) -> f32 {
    if extent.is_finite() {
        extent.clamp(MIN_EXTENT, MAX_EXTENT)
    } else {
        MIN_EXTENT
    }
}

/// Every panel's placement, and the order they are stacked in on each edge.
#[derive(Debug, Clone, PartialEq)]
pub struct Dock {
    /// One entry per panel, in the order they were last moved to their edge.
    ///
    /// The order is the stack's: two panels on the bottom edge are drawn one
    /// above the other in this order, and moving a panel to an edge puts it at
    /// the end of that edge's run.
    order: Vec<Panel>,
    placements: Vec<(Panel, Placement)>,
}

impl Default for Dock {
    /// The layout this build had before a reader could move anything: the two
    /// lists over the status bar, the function list against the right edge and
    /// the workspace tree against the left.
    fn default() -> Self {
        Dock {
            order: Panel::BUILT_IN.to_vec(),
            placements: vec![
                (Panel::Results, Placement::new(Edge::Bottom, 168.0)),
                (Panel::DocumentList, Placement::new(Edge::Bottom, 168.0)),
                (Panel::ChangeHistory, Placement::new(Edge::Bottom, 168.0)),
                (Panel::FunctionList, Placement::new(Edge::Right, 220.0)),
                (Panel::Folder, Placement::new(Edge::Left, 240.0)),
            ],
        }
    }
}

impl Dock {
    /// Where `panel` is kept.
    pub fn placement(&self, panel: Panel) -> Placement {
        self.placements
            .iter()
            .find(|(name, _)| *name == panel)
            .map(|(_, placement)| *placement)
            .unwrap_or_else(|| Placement::new(Edge::Bottom, 168.0))
    }

    /// The edge `panel` is on.
    pub fn edge(&self, panel: Panel) -> Edge {
        self.placement(panel).edge
    }

    /// How thick `panel` is on its edge.
    pub fn extent(&self, panel: Panel) -> f32 {
        self.placement(panel).extent
    }

    /// Whether `panel` is against an edge rather than floating.
    pub fn is_docked(&self, panel: Panel) -> bool {
        self.edge(panel).is_docked()
    }

    /// Whether `panel` was moved from where this build puts it.
    ///
    /// The built-in placement is also the one that lets a panel size itself: the
    /// three lists are as tall as the rows they hold, and the two trees are as
    /// wide as they were drawn, so a panel nobody has touched keeps that answer
    /// rather than [`Placement::new`]'s number. A menu row or a drag makes this
    /// true, and from then on the number in the settings file is the thickness --
    /// which is the whole point of dragging a splitter.
    pub fn moved(&self, panel: Panel) -> bool {
        let built_in = Dock::default().placement(panel);
        let here = self.placement(panel);
        here.edge != built_in.edge || (here.extent - built_in.extent).abs() > 0.01
    }

    /// The panels on `edge`, in the order they are stacked.
    ///
    /// A floating panel is on no edge, so `Edge::Float` answers with every
    /// floating panel in the order they were last moved.
    pub fn panels(&self, edge: Edge) -> Vec<Panel> {
        self.order
            .iter()
            .copied()
            .filter(|panel| self.edge(*panel) == edge)
            .collect()
    }

    /// Puts `panel` on `edge`, at the end of that edge's stack.
    pub fn set_edge(&mut self, panel: Panel, edge: Edge) {
        self.note(panel, |placement| placement.edge = edge);
        self.order.retain(|name| *name != panel);
        self.order.push(panel);
    }

    /// Moves `panel` to the next edge, which is what the menu row does.
    pub fn cycle(&mut self, panel: Panel) {
        let next = self.edge(panel).next();
        self.set_edge(panel, next);
    }

    /// Makes `panel` thicker or thinner, within what a panel may be.
    pub fn set_extent(&mut self, panel: Panel, extent: f32) {
        self.note(panel, |placement| {
            placement.extent = clamp_extent(extent)
        });
    }

    /// Nudges `panel`'s thickness by `delta`, which is what a drag does.
    pub fn grow(&mut self, panel: Panel, delta: f32) {
        let extent = self.extent(panel) + delta;
        self.set_extent(panel, extent);
    }

    /// Leaves `panel` floating with its top-left corner at `(x, y)`.
    pub fn float(&mut self, panel: Panel, x: f32, y: f32) {
        self.note(panel, |placement| {
            placement.edge = Edge::Float;
            placement.float_at = (x.max(0.0), y.max(0.0));
        });
        self.order.retain(|name| *name != panel);
        self.order.push(panel);
    }

    /// Where a floating panel was left.
    pub fn float_at(&self, panel: Panel) -> (f32, f32) {
        self.placement(panel).float_at
    }

    /// Changes one panel's placement in place.
    ///
    /// A panel that has no placement yet is a plugin's: the built-in dock names
    /// the five it ships with, and everything else starts where a list starts
    /// and is placed by the first change made to it. The panel joins the stack
    /// order at the same moment, because a thickness or a corner that is not in
    /// the order would be a setting nothing writes down.
    fn note(&mut self, panel: Panel, change: impl FnOnce(&mut Placement)) {
        let index = match self
            .placements
            .iter()
            .position(|(name, _)| *name == panel)
        {
            Some(index) => index,
            None => {
                self.placements.push((
                    panel,
                    Placement::new(Edge::Bottom, Dock::default_extent()),
                ));
                self.placements.len() - 1
            }
        };
        change(&mut self.placements[index].1);
        if !self.order.contains(&panel) {
            self.order.push(panel);
        }
    }

    /// The thickness a panel has before anybody moved it.
    ///
    /// The same number the built-in lists carry: a plugin panel that asks for
    /// nothing in particular is a list like the others.
    const fn default_extent() -> f32 {
        168.0
    }

    /// The lines a settings file holds, one per panel that differs from the
    /// built-in answer.
    ///
    /// Only what was changed is written, as every other setting in that file is:
    /// a fresh configuration says nothing about the panels and gets the layout
    /// this build ships.
    pub fn render(&self) -> String {
        let default = Dock::default();
        let mut out = String::new();
        // In stack order rather than panel order: the lines are read back in the
        // order they are written, so this is what makes two panels on one edge
        // come back stacked the way they were left.
        for panel in self.order.iter().copied() {
            let here = self.placement(panel);
            let built_in = default.placement(panel);
            if here.edge != built_in.edge || (here.extent - built_in.extent).abs() > 0.01 {
                let _ = writeln!(
                    out,
                    "dock {} {} {}",
                    panel.key(),
                    here.edge.key(),
                    here.extent.round()
                );
            }
            if (here.float_at.0 - built_in.float_at.0).abs() > 0.01
                || (here.float_at.1 - built_in.float_at.1).abs() > 0.01
            {
                let _ = writeln!(
                    out,
                    "float {} {} {}",
                    panel.key(),
                    here.float_at.0.round(),
                    here.float_at.1.round()
                );
            }
        }
        out
    }

    /// Reads one `dock` line: `dock <panel> <edge> <thickness>`.
    pub fn read_dock_line(&mut self, value: &str) {
        let mut parts = value.split_whitespace();
        let (Some(panel), Some(edge)) = (parts.next(), parts.next()) else {
            return;
        };
        let (Some(panel), Some(edge)) = (Panel::from_key(panel), Edge::from_key(edge)) else {
            return;
        };
        let extent = parts
            .next()
            .and_then(|number| number.parse::<f32>().ok())
            .map(clamp_extent);
        // The edge first, so the panel lands at the end of the right stack, then
        // the thickness, which is the one the file named.
        self.set_edge(panel, edge);
        if let Some(extent) = extent {
            self.set_extent(panel, extent);
        }
    }

    /// Reads one `float` line: `float <panel> <x> <y>`.
    pub fn read_float_line(&mut self, value: &str) {
        let mut parts = value.split_whitespace();
        let (Some(panel), Some(x), Some(y)) = (parts.next(), parts.next(), parts.next()) else {
            return;
        };
        let (Some(panel), Ok(x), Ok(y)) = (
            Panel::from_key(panel),
            x.parse::<f32>(),
            y.parse::<f32>(),
        ) else {
            return;
        };
        self.note(panel, |placement| {
            placement.float_at = (x.max(0.0), y.max(0.0));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_panel_has_a_key_and_a_label_of_its_own() {
        let keys: Vec<String> = Panel::ALL.iter().map(|panel| panel.key()).collect();
        let labels: Vec<&str> = Panel::ALL.iter().map(|panel| panel.label()).collect();
        for (index, key) in keys.iter().enumerate() {
            assert!(!key.contains(' '), "{key} is not a settings word");
            assert_eq!(keys.iter().filter(|other| *other == key).count(), 1);
            assert!(!labels[index].is_empty());
            assert_eq!(Panel::from_key(key), Some(Panel::ALL[index]));
        }
        assert_eq!(Panel::from_key("nothing"), None);
        // A plugin's slot is in the key, so every slot the host can hand out has
        // one and the slot past the last is not a panel.
        assert_eq!(Panel::Plugin(3).key(), "plugin_3");
        assert_eq!(Panel::Plugin(3).plugin(), Some(3));
        assert_eq!(Panel::Results.plugin(), None);
        assert_eq!(
            Panel::from_key("plugin_7"),
            Some(Panel::Plugin(7)),
            "the last slot"
        );
        assert_eq!(Panel::from_key("plugin_8"), None);
        assert_eq!(Panel::from_key("plugin_x"), None);
        assert_eq!(
            Panel::ALL.len(),
            5 + nn_core::plugin::MAX_PANELS,
            "one slot per panel a plugin may have open"
        );
        assert_eq!(
            Panel::ALL.iter().filter(|p| p.is_plugin()).count(),
            nn_core::plugin::MAX_PANELS
        );
        // And every edge then, which is what a settings file and a menu row both
        // have to be able to write and read.
        let mut seen = Vec::new();
        for edge in Edge::DOCKED.iter().chain(std::iter::once(&Edge::Float)) {
            assert_eq!(Edge::from_key(edge.key()), Some(*edge));
            assert!(!seen.contains(&edge.key()), "{edge:?} is named twice");
            seen.push(edge.key());
        }
        assert_eq!(Edge::from_key("middle"), None);
        assert!(Edge::Top.is_horizontal() && Edge::Bottom.is_horizontal());
        assert!(!Edge::Left.is_horizontal() && !Edge::Right.is_horizontal());
    }

    #[test]
    fn the_built_in_dock_is_the_layout_this_build_had() {
        let dock = Dock::default();
        assert_eq!(dock.edge(Panel::Results), Edge::Bottom);
        assert_eq!(dock.edge(Panel::DocumentList), Edge::Bottom);
        assert_eq!(dock.edge(Panel::ChangeHistory), Edge::Bottom);
        assert_eq!(dock.edge(Panel::FunctionList), Edge::Right);
        assert_eq!(dock.edge(Panel::Folder), Edge::Left);
        // The three lists are stacked in the order they are drawn in, and only
        // the panels that are on an edge are in its stack.
        assert_eq!(
            dock.panels(Edge::Bottom),
            vec![
                Panel::Results,
                Panel::DocumentList,
                Panel::ChangeHistory
            ]
        );
        assert_eq!(dock.panels(Edge::Right), vec![Panel::FunctionList]);
        assert!(dock.panels(Edge::Top).is_empty());
        // And a fresh dock writes nothing: the file says only what was changed.
        assert!(dock.render().is_empty());
    }

    #[test]
    fn a_panel_nobody_touched_keeps_the_size_it_asks_for() {
        // The built-in dock is not "every panel is 168 pixels": it is "every
        // panel sizes itself". `moved` is the question the layout asks to tell
        // the two apart, and a settings line is what changes the answer.
        let mut dock = Dock::default();
        for panel in Panel::ALL {
            assert!(!dock.moved(panel), "{panel:?} starts moved");
        }
        // The same number written back by hand is still nobody's decision.
        dock.set_extent(Panel::Results, 168.0);
        assert!(!dock.moved(Panel::Results));
        // A drag is, and so is an edge.
        dock.grow(Panel::Results, 40.0);
        assert!(dock.moved(Panel::Results));
        assert!(!dock.moved(Panel::DocumentList));
        dock.set_edge(Panel::Folder, Edge::Top);
        assert!(dock.moved(Panel::Folder));
        // And a file that says what the built-in says leaves it alone, which is
        // what keeps a settings file from freezing a panel's size by accident.
        let mut read = Dock::default();
        read.read_dock_line("results bottom 168");
        assert!(!read.moved(Panel::Results));
        read.read_dock_line("results bottom 200");
        assert!(read.moved(Panel::Results));
    }

    #[test]
    fn a_panel_moved_to_an_edge_joins_the_end_of_its_stack() {
        let mut dock = Dock::default();
        dock.set_edge(Panel::Folder, Edge::Bottom);
        assert_eq!(dock.edge(Panel::Folder), Edge::Bottom);
        assert_eq!(
            dock.panels(Edge::Bottom),
            vec![
                Panel::Results,
                Panel::DocumentList,
                Panel::ChangeHistory,
                Panel::Folder
            ]
        );
        assert!(dock.panels(Edge::Left).is_empty());
        // The line it writes names the edge, and reading it back is the same
        // dock.
        assert!(
            dock.render().starts_with("dock folder bottom "),
            "{}",
            dock.render()
        );
        let mut read = Dock::default();
        for line in dock.render().lines() {
            match line.split_once(' ') {
                Some(("dock", rest)) => read.read_dock_line(rest),
                Some(("float", rest)) => read.read_float_line(rest),
                _ => {}
            }
        }
        assert_eq!(read, dock);
    }

    #[test]
    fn the_menu_row_steps_the_four_edges_and_then_the_float() {
        let mut dock = Dock::default();
        let mut seen = Vec::new();
        for _ in 0..5 {
            dock.cycle(Panel::Results);
            seen.push(dock.edge(Panel::Results));
            if dock.edge(Panel::Results) == Edge::Float {
                // Floating keeps the thickness it had, so putting it back does
                // not need sizing again, and it is on no edge's stack.
                assert!((dock.extent(Panel::Results) - 168.0).abs() < 0.01);
                assert!(!dock.is_docked(Panel::Results));
                assert_eq!(dock.panels(Edge::Float), vec![Panel::Results]);
                assert!(dock.panels(Edge::Bottom).len() == 2);
            }
        }
        // Bottom is where it starts, so the walk is left, float, top, right,
        // bottom: every edge, and back to where it began.
        assert_eq!(
            seen,
            vec![Edge::Left, Edge::Float, Edge::Top, Edge::Right, Edge::Bottom]
        );
    }

    #[test]
    fn a_thickness_is_clamped_to_what_a_panel_may_be() {
        let mut dock = Dock::default();
        dock.set_extent(Panel::Results, 0.0);
        assert_eq!(dock.extent(Panel::Results), MIN_EXTENT);
        dock.set_extent(Panel::Results, 10_000.0);
        assert_eq!(dock.extent(Panel::Results), MAX_EXTENT);
        dock.set_extent(Panel::Results, f32::NAN);
        assert_eq!(dock.extent(Panel::Results), MIN_EXTENT);
        // A drag grows it by a delta, and the clamp holds there too.
        dock.set_extent(Panel::Results, 200.0);
        dock.grow(Panel::Results, -500.0);
        assert_eq!(dock.extent(Panel::Results), MIN_EXTENT);
        dock.grow(Panel::Results, 20.5);
        assert!((dock.extent(Panel::Results) - 52.5).abs() < 0.01);
    }

    #[test]
    fn a_float_is_left_where_it_was_dropped_and_the_line_says_where() {
        let mut dock = Dock::default();
        dock.float(Panel::FunctionList, 120.0, 64.0);
        assert_eq!(dock.edge(Panel::FunctionList), Edge::Float);
        assert_eq!(dock.float_at(Panel::FunctionList), (120.0, 64.0));
        assert!(dock.panels(Edge::Right).is_empty());
        let written = dock.render();
        assert!(written.contains("dock function_list float 220"), "{written}");
        assert!(written.contains("float function_list 120 64"), "{written}");
        // A corner off the window is pulled back to nought rather than written
        // as a negative place nothing draws in.
        dock.float(Panel::FunctionList, -40.0, -8.0);
        assert_eq!(dock.float_at(Panel::FunctionList), (0.0, 0.0));
    }

    #[test]
    fn a_plugins_panel_is_placed_like_any_other_and_remembered_by_its_slot() {
        // A plugin panel starts where the built-in dock would put a list, which
        // is also what makes `moved` false: a panel nobody has dragged sizes
        // itself from the text it holds.
        let mut dock = Dock::default();
        assert_eq!(dock.edge(Panel::Plugin(0)), Edge::Bottom);
        assert!(
            !dock.moved(Panel::Plugin(0)),
            "a plugin's panel starts unmoved"
        );
        assert!(dock.render().is_empty(), "{}", dock.render());
        // Moving it is one line, and the slot is in the line.
        dock.set_edge(Panel::Plugin(2), Edge::Right);
        dock.grow(Panel::Plugin(2), 40.0);
        assert!(dock.moved(Panel::Plugin(2)));
        assert_eq!(dock.edge(Panel::Plugin(2)), Edge::Right);
        assert_eq!(
            dock.panels(Edge::Right),
            vec![Panel::FunctionList, Panel::Plugin(2)]
        );
        let written = dock.render();
        assert!(written.contains("dock plugin_2 right 208"), "{written}");
        let mut read = Dock::default();
        for line in written.lines() {
            match line.split_once(' ') {
                Some(("dock", rest)) => read.read_dock_line(rest),
                Some(("float", rest)) => read.read_float_line(rest),
                _ => {}
            }
        }
        assert_eq!(read, dock);
        // And a float, which is where a plugin panel with a text field of its
        // own wants to be.
        dock.float(Panel::Plugin(5), 300.0, 120.0);
        assert_eq!(dock.float_at(Panel::Plugin(5)), (300.0, 120.0));
        assert!(dock.panels(Edge::Float) == vec![Panel::Plugin(5)]);
    }

    #[test]
    fn a_line_the_file_gets_wrong_is_skipped_rather_than_guessed() {
        let mut dock = Dock::default();
        dock.read_dock_line("results");
        dock.read_dock_line("nothing left 40");
        dock.read_dock_line("results sideways 40");
        dock.read_dock_line("results top");
        assert_eq!(dock.edge(Panel::Results), Edge::Top);
        // A line with no number still moves the panel, because the edge is the
        // half that can be read; the thickness stays what it was.
        assert!((dock.extent(Panel::Results) - 168.0).abs() < 0.01);
        dock.read_float_line("results 12");
        dock.read_float_line("results twelve 40");
        assert_eq!(dock.float_at(Panel::Results), (48.0, 48.0));
        dock.read_float_line("results 12 34");
        assert_eq!(dock.float_at(Panel::Results), (12.0, 34.0));
    }
}
