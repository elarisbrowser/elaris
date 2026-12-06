// SPDX-License-Identifier: GPL-3.0-only

//! Shared-element settling: the drop animation that carries a tab from the pointer into its slot.

use crate::tab::{Tab, TabId, TabSection};

use super::geometry::valid_rect;
use super::state::{Settling, TabDragState};
use super::types::{DragVisual, TabDropTarget};

impl TabDragState {
    pub(crate) fn has_settle(&self) -> bool {
        self.settling.is_some()
    }

    pub(crate) fn is_incoming_settle(&self, tab: TabId) -> bool {
        self.settling
            .as_ref()
            .is_some_and(|settling| settling.tab == tab && settling.incoming)
    }

    /// Lands a card dragged in from another window on the row of `members`.
    pub(crate) fn settle_incoming(
        &mut self,
        visual: DragVisual,
        target: TabDropTarget,
        members: Vec<TabId>,
    ) {
        let from = [
            visual.to[0],
            visual.to[1],
            visual.to_size[0],
            visual.to_size[1],
        ];
        self.transition(visual.tab, visual.section, target.section, from);
        if let Some(settling) = self.settling.as_mut() {
            settling.incoming = true;
            settling.members = members;
        }
    }

    /// Starts the same shared-element settle used by a pointer drop, for a menu action.
    pub(crate) fn transition(
        &mut self,
        tab: TabId,
        source_section: TabSection,
        target_section: TabSection,
        from: [f32; 4],
    ) {
        if !valid_rect(from) {
            return;
        }
        self.settling = Some(Settling {
            tab,
            members: vec![tab],
            source_section,
            target_section,
            from: [from[0], from[1]],
            to: [from[0], from[1]],
            from_size: [from[2], from[3]],
            to_size: [from[2], from[3]],
            start_pending: true,
            incoming: false,
        });
    }

    /// The framework reports the overlay at rest after delivering destination layout.
    /// A source still waiting at that point has no destination in this layout.
    pub(crate) fn finish_settle(&mut self, visual: DragVisual) -> bool {
        if self.is_dragging() || self.outside || self.visual() != Some(visual) {
            return false;
        }
        self.settling.take().is_some()
    }

    pub(crate) fn cancel_missing_settle(&mut self, tabs: &[Tab]) -> bool {
        if self
            .settling
            .as_ref()
            .is_some_and(|settling| !tabs.iter().any(|tab| tab.id() == settling.tab))
        {
            self.settling = None;
            return true;
        }
        false
    }
}
