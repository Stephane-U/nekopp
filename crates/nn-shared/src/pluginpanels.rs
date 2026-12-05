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

//! Which slot a plugin's panel arrives in.
//!
//! A plugin asks the host for a panel and the host hands back a handle; the
//! shell is what turns that into a rectangle, and the rectangle is remembered by
//! a slot number rather than by the plugin. `nn_core::plugin::Plugins::panels`
//! answers the open panels in folder order and says nothing about which slot of
//! which plugin each came from, so the shell keeps the mapping itself -- and
//! keeps it *stable*, because a dock placement is written down by slot: if two
//! panels swapped slots, a reader's resized panel would become the other one.
//!
//! The rule is the title. A panel whose title was already in a slot keeps it; a
//! panel that is new takes the lowest free slot; a slot no incoming panel
//! claimed is closed. A plugin that renames its panel is a panel that moved,
//! which is the one case the host cannot hide: the title is the only name that
//! travels with the panel across a run.

use nn_core::plugin::{PluginPanel, MAX_PANELS};

/// The panels a plugin host has open, by the slot each sits in.
///
/// A closed slot is `None`, and the slots are dense from the shell's point of
/// view only when nothing has been closed: what is guaranteed is that a slot's
/// number does not change while the panel it names stays open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Panels {
    slots: Vec<Option<PluginPanel>>,
}

impl Panels {
    /// No panel open.
    pub fn new() -> Panels {
        Panels {
            slots: vec![None; MAX_PANELS],
        }
    }

    /// Takes the host's answer as the whole truth about what is open.
    ///
    /// Called after a plugin command, after a plugin is switched on or off, and
    /// once at startup: `open` is what `Plugins::panels()` says, and every slot
    /// it does not name is a panel that has been closed.
    pub fn set(&mut self, open: &[PluginPanel]) {
        let mut next: Vec<Option<PluginPanel>> = vec![None; MAX_PANELS];
        for panel in open.iter().filter(|panel| panel.open) {
            let kept = (0..MAX_PANELS).find(|slot| {
                next[*slot].is_none()
                    && self.slots[*slot]
                        .as_ref()
                        .is_some_and(|here| here.title == panel.title)
            });
            let slot = match kept.or_else(|| (0..MAX_PANELS).find(|slot| next[*slot].is_none())) {
                Some(slot) => slot,
                // More panels than the host allows: the ones after the last
                // slot are dropped rather than stacked on a panel already
                // drawn, which is the same answer the host gives when the
                // ninth is asked for.
                None => break,
            };
            next[slot] = Some(panel.clone());
        }
        self.slots = next;
    }

    /// Closes every slot, which is what switching the last plugin off does.
    pub fn clear(&mut self) {
        self.slots = vec![None; MAX_PANELS];
    }

    /// The panel in `slot`, when it is open.
    pub fn get(&self, slot: u8) -> Option<&PluginPanel> {
        self.slots.get(slot as usize)?.as_ref()
    }

    /// Whether `slot` holds an open panel.
    pub fn is_open(&self, slot: u8) -> bool {
        self.get(slot).is_some()
    }

    /// Whether any panel is open at all.
    pub fn any_open(&self) -> bool {
        self.slots.iter().any(|slot| slot.is_some())
    }

    /// The title the panel in `slot` is wearing, and empty for a closed slot.
    pub fn title(&self, slot: u8) -> &str {
        self.get(slot).map_or("", |panel| panel.title.as_str())
    }

    /// The text the panel in `slot` holds, and empty for a closed slot.
    pub fn text(&self, slot: u8) -> &str {
        self.get(slot).map_or("", |panel| panel.text.as_str())
    }

    /// The open slots, lowest first, which is the order they are drawn in.
    pub fn open_slots(&self) -> Vec<u8> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.is_some())
            .map(|(slot, _)| slot as u8)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(title: &str, text: &str) -> PluginPanel {
        PluginPanel {
            title: title.to_string(),
            text: text.to_string(),
            open: true,
        }
    }

    #[test]
    fn a_new_panel_takes_the_lowest_free_slot() {
        let mut panels = Panels::new();
        assert!(!panels.any_open());
        panels.set(&[panel("Output", "one")]);
        assert_eq!(panels.open_slots(), vec![0]);
        assert_eq!(panels.title(0), "Output");
        assert_eq!(panels.text(0), "one");
        panels.set(&[panel("Output", "one"), panel("Lint", "two")]);
        assert_eq!(panels.open_slots(), vec![0, 1]);
        assert_eq!(panels.title(1), "Lint");
        assert!(!panels.is_open(2));
    }

    #[test]
    fn a_panel_keeps_its_slot_when_the_one_above_it_closes() {
        // The whole reason the slot is kept by title: a dock placement is
        // written down as `plugin_1`, so a panel that slid into slot 0 would
        // wear the rectangle the reader gave the other one.
        let mut panels = Panels::new();
        panels.set(&[panel("Output", "one"), panel("Lint", "two")]);
        panels.set(&[panel("Lint", "two")]);
        assert_eq!(panels.open_slots(), vec![1]);
        assert_eq!(panels.title(1), "Lint");
        assert!(!panels.is_open(0));
        // A panel that comes back is a new one, and takes the free slot.
        panels.set(&[panel("Lint", "two"), panel("Output", "again")]);
        assert_eq!(panels.title(0), "Output");
        assert_eq!(panels.text(0), "again");
        assert_eq!(panels.title(1), "Lint");
    }

    #[test]
    fn a_panel_is_kept_on_the_text_it_brings_now() {
        let mut panels = Panels::new();
        panels.set(&[panel("Output", "one")]);
        panels.set(&[panel("Output", "two lines\nhere")]);
        assert_eq!(panels.open_slots(), vec![0], "the slot did not move");
        assert_eq!(panels.text(0), "two lines\nhere");
    }

    #[test]
    fn a_closed_panel_is_not_an_open_one() {
        let mut panels = Panels::new();
        let mut shut = panel("Output", "one");
        shut.open = false;
        panels.set(&[shut]);
        assert!(!panels.any_open());
        assert_eq!(panels.title(0), "");
        panels.set(&[panel("A", "1"), panel("B", "2")]);
        panels.clear();
        assert!(!panels.any_open());
        assert!(panels.open_slots().is_empty());
    }

    #[test]
    fn two_panels_of_one_name_keep_a_slot_each() {
        // Two plugins may well both call their panel `Output`; the match takes
        // the first unclaimed slot with that title, so neither is lost and
        // neither steals the other's place.
        let mut panels = Panels::new();
        panels.set(&[panel("Output", "first"), panel("Output", "second")]);
        assert_eq!(panels.open_slots(), vec![0, 1]);
        assert_eq!(panels.text(0), "first");
        assert_eq!(panels.text(1), "second");
        panels.set(&[panel("Output", "second only")]);
        assert_eq!(panels.open_slots(), vec![0]);
        assert_eq!(panels.text(0), "second only");
        assert!(!panels.is_open(1));
    }

    #[test]
    fn more_panels_than_slots_are_dropped_rather_than_stacked() {
        let mut panels = Panels::new();
        let many: Vec<PluginPanel> = (0..MAX_PANELS + 2)
            .map(|index| panel(&format!("P{index}"), "text"))
            .collect();
        panels.set(&many);
        assert_eq!(panels.open_slots().len(), MAX_PANELS);
        assert_eq!(panels.title(0), "P0");
        assert_eq!(panels.title(MAX_PANELS as u8 - 1), "P7");
    }
}
