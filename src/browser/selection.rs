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
    /// before it, as when closing a tab. Internal pages count as awake: they never sleep.
    pub(crate) fn awake_neighbour(&self, id: TabId) -> Option<TabId> {
        let index = self.tabs.iter().position(|tab| tab.id() == id)?;
        let awake = |tab: &Tab| !tab.asleep && !tab.engine.sleep_requested;
        self.tabs[index + 1..]
            .iter()
            .find(|tab| awake(tab))
            .or_else(|| self.tabs[..index].iter().rev().find(|tab| awake(tab)))
            .map(Tab::id)
    }

    /// Shows no tab, keeping every tab and their order: the blank page once the last awake tab
    /// sleeps. Unlike [`Self::clear_active_tab`], the recent tabs stay as they were.
    pub(crate) fn show_no_tab(&mut self) {
        self.reset_input();
        if self.active.is_some() || self.split.is_some() {
            self.mark_session_changed();
        }
        self.active = None;
        self.split = None;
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
        let split_destination = self.split.as_ref().and_then(|split| {
            (!split.panes(self.split_view_limit).contains(&Some(id)))
                .then(|| {
                    split
                        .panes(self.split_view_limit)
                        .iter()
                        .position(Option::is_none)
                })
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
