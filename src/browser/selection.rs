// SPDX-License-Identifier: GPL-3.0-only

//! Which tab is active, and the order the tabs were last used in.

use super::Browser;
use crate::tab::{Tab, TabId};

impl Browser {
    pub(crate) fn active_tab(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.tab(id))
    }

    pub(crate) fn clear_active_tab(&mut self) {
        self.reset_input();
        if self.active.is_some() || self.split.is_some() {
            self.mark_session_changed();
        }
        self.active = None;
        self.split = None;
        self.recent.clear();
    }

    /// The tab to show after `id` sleeps: the first awake tab after it, else the nearest one
    /// before it, as when closing a tab, skipping the tabs split with it. Internal pages count as
    /// awake: they never sleep.
    pub(crate) fn awake_neighbour(&self, id: TabId) -> Option<TabId> {
        self.neighbour_outside_split(id, |tab| !tab.asleep && !tab.engine.sleep_requested)
    }

    /// The first tab after `id` that `wanted` accepts, else the nearest one before it, skipping
    /// the tabs split with `id`.
    pub(crate) fn neighbour_outside_split(
        &self,
        id: TabId,
        wanted: impl Fn(&Tab) -> bool,
    ) -> Option<TabId> {
        let index = self.tabs.iter().position(|tab| tab.id() == id)?;
        let group = self.split_members(id);
        let fits = |tab: &Tab| !group.contains(&tab.id()) && wanted(tab);
        self.tabs[index + 1..]
            .iter()
            .find(|tab| fits(tab))
            .or_else(|| self.tabs[..index].iter().rev().find(|tab| fits(tab)))
            .map(Tab::id)
    }

    /// Shows no tab, keeping every tab, their order and their splits: the blank page once the last
    /// awake tab sleeps. Unlike [`Self::clear_active_tab`], the recent tabs stay as they were.
    pub(crate) fn show_no_tab(&mut self) {
        self.reset_input();
        if self.active.is_some() || self.split.is_some() {
            self.mark_session_changed();
        }
        self.active = None;
        self.park_split();
        self.sync_engine();
    }

    pub(super) fn set_active(&mut self, id: TabId) {
        if self.active != Some(id) {
            self.mark_session_changed();
        }
        self.active = Some(id);
        self.recent.retain(|&tab| tab != id);
        self.recent.insert(0, id);
    }

    /// Where `id` sits in the order tabs were last used, if it was used.
    pub(crate) fn recent_index(&self, id: TabId) -> Option<usize> {
        self.recent.iter().position(|&tab| tab == id)
    }

    /// Puts `id` back at `index` in the last-used order without showing it.
    pub(crate) fn insert_recent(&mut self, id: TabId, index: usize) {
        self.recent.retain(|&tab| tab != id);
        self.recent.insert(index.min(self.recent.len()), id);
    }

    pub(crate) fn recent_tabs(&self) -> Vec<TabId> {
        let seen: std::collections::HashSet<_> = self.recent.iter().copied().collect();
        self.recent
            .iter()
            .copied()
            .chain(
                self.tabs
                    .iter()
                    .map(Tab::id)
                    .filter(|id| !seen.contains(id)),
            )
            .collect()
    }

    /// Shows the tab in the viewport and gives it the page's input.
    pub(crate) fn activate_tab(&mut self, id: TabId) {
        if self.tab(id).is_none() {
            return;
        }
        let picking = self
            .split
            .is_some_and(|split| split.panes().contains(&None));
        // The split picker takes the tab, even out of a parked split.
        if !picking {
            self.restore_parked_split(id);
        }
        let split_destination = self.split.as_ref().and_then(|split| {
            (!split.panes().contains(&Some(id)))
                .then(|| split.panes().iter().position(Option::is_none))
                .flatten()
        });
        let placed_in_split =
            if let (Some(split), Some(destination)) = (&mut self.split, split_destination) {
                split.panes[destination] = Some(id);
                true
            } else {
                false
            };
        if placed_in_split {
            self.release_parked(id);
            self.mark_session_changed();
        }
        if self.active != Some(id) {
            self.reset_input();
            self.set_active(id);
        }
        if let Some(tab) = self.tab_mut(id) {
            tab.engine.deferred_load = false;
        }
        // Tell the engine now: the frame's poll has already run, and an idle window may not
        // poll again until something else wakes it, leaving the page hidden meanwhile.
        self.sync_engine();
    }
}
