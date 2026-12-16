// SPDX-License-Identifier: GPL-3.0-only

//! A window's spaces: which tabs each holds, which is on screen, and switching, creating and
//! deleting them.
//!
//! Every tab stays in the one list the engine and the session read, in the order favourites,
//! pinned, regular, and within a section space by space. What people see and navigate is the
//! active space's tabs plus the favourites of its profile, which every space of that profile
//! shares. The active space's folder roots live in `folder_roots`; the others park until their
//! space comes on screen.

use elaris_core::context::ProfileId;
use elaris_session::spaces::{SpaceId, Spaces};

use super::Browser;
use super::folders::Node;
use crate::tab::{Tab, TabId, TabSection};

/// What a space keeps while another is on screen.
#[derive(Default)]
pub(super) struct SpaceMemory {
    /// The pinned or regular tab it showed when it was left, which it shows again.
    pub(super) last_tab: Option<TabId>,
}

impl Browser {
    pub(crate) fn spaces(&self) -> &Spaces {
        &self.spaces
    }

    pub(crate) fn active_space(&self) -> SpaceId {
        self.active_space
    }

    /// The favourites and the active space's tabs, which the list keeps together at its start:
    /// favourites, then pinned, then regular, as the sidebar shows them.
    pub(crate) fn shown_tabs(&self) -> &[Tab] {
        let (active, profile) = (self.active_space, self.active_profile());
        &self.tabs[..self
            .tabs
            .partition_point(|tab| tab.in_space(active, profile))]
    }

    /// Whether `tab` is on screen with the active space: one of its tabs, or a favourite of its
    /// profile.
    pub(crate) fn shows(&self, tab: &Tab) -> bool {
        tab.in_space(self.active_space, self.active_profile())
    }

    /// The tabs of the active space and the favourites, in sidebar order.
    pub(crate) fn space_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.shown_tabs().iter()
    }

    /// How many pinned and regular tabs `space` holds.
    pub(crate) fn space_tab_count(&self, space: SpaceId) -> usize {
        self.tabs
            .iter()
            .filter(|tab| tab.section() != TabSection::Favourite && tab.space() == space)
            .count()
    }

    /// Where a tab entering `section` in `space` goes in the flat list: after that space's
    /// tabs of the section and everything ordered before them.
    pub(super) fn block_end(&self, section: TabSection, space: SpaceId) -> usize {
        let active = self.active_profile();
        let wanted = self.order_key(section, space, active, active);
        self.tabs
            .partition_point(|tab| self.tab_order_key(tab, active) <= wanted)
    }

    fn tab_order_key(&self, tab: &Tab, active: ProfileId) -> (u8, usize, TabSection) {
        self.order_key(tab.section(), tab.space(), tab.profile(), active)
    }

    /// Where the flat list puts a tab: the active profile's favourites first, then the active
    /// space, then the others in switcher order, each pinned before regular, then other
    /// profiles' favourites.
    fn order_key(
        &self,
        section: TabSection,
        space: SpaceId,
        profile: ProfileId,
        active: ProfileId,
    ) -> (u8, usize, TabSection) {
        if section == TabSection::Favourite {
            return (if profile == active { 0 } else { 2 }, 0, section);
        }
        let rank = if space == self.active_space {
            0
        } else {
            1 + self.spaces.index_of(space).unwrap_or(0)
        };
        (1, rank, section)
    }

    /// Puts the flat list back in order after the active space changed. Within a space and
    /// section the order is the sidebar's, which a stable sort keeps.
    fn resort(&mut self) {
        let mut tabs = std::mem::take(&mut self.tabs);
        let active = self.active_profile();
        tabs.sort_by_key(|tab| self.tab_order_key(tab, active));
        self.tabs = tabs;
    }

    /// Brings `id`'s roots on screen and parks the active space's, with no tab chosen.
    fn enter_space(&mut self, id: SpaceId) {
        if id == self.active_space {
            return;
        }
        self.reset_input();
        self.park_split();
        self.dismiss_peek();
        let arriving = self.parked_roots.remove(&id).unwrap_or_default();
        let leaving = std::mem::replace(&mut self.folder_roots, arriving);
        self.parked_roots.insert(self.active_space, leaving);
        self.visited_spaces
            .retain(|space| *space != self.active_space);
        self.visited_spaces.push(self.active_space);
        self.active_space = id;
        if !self.engines.is_empty() {
            self.engine = self.engines.get(&self.active_profile()).cloned();
        }
        self.resort();
        self.bump_tab_membership_revision();
        self.mark_session_changed();
    }

    /// Puts `id` on screen, showing the tab it showed when it was left, else its first, else
    /// the blank page. Whether the space changed.
    pub(crate) fn focus_space(&mut self, id: SpaceId) -> bool {
        if id == self.active_space || !self.spaces.contains(id) {
            return false;
        }
        let leaving = self.active_space;
        let current = self
            .selection
            .active()
            .and_then(|tab| self.tab(tab))
            .filter(|tab| tab.section() != TabSection::Favourite)
            .map(Tab::id);
        if let Some(tab) = current {
            self.space_memory.entry(leaving).or_default().last_tab = Some(tab);
        }
        self.enter_space(id);
        let remembered = self
            .space_memory
            .get(&id)
            .and_then(|memory| memory.last_tab)
            .filter(|tab| self.tab(*tab).is_some_and(|tab| tab.space() == id));
        let shown = remembered.or_else(|| {
            [TabSection::Pinned, TabSection::Regular]
                .into_iter()
                .find_map(|section| self.section_tabs(section).next())
                .map(Tab::id)
        });
        match shown {
            Some(tab) => self.activate_tab(tab),
            None => self.show_no_tab(),
        }
        true
    }

    /// Makes sure `tab`'s space is on screen, as showing it needs.
    pub(super) fn reveal_space_of(&mut self, tab: TabId) {
        let Some(tab) = self.tab(tab).filter(|tab| !self.shows(tab)) else {
            return;
        };
        let space = if tab.section() == TabSection::Favourite {
            self.last_space_of(tab.profile())
        } else {
            Some(tab.space())
        };
        if let Some(space) = space {
            self.enter_space(space);
        }
    }

    /// The space of `profile` most recently on screen, else its first in switcher order.
    pub(crate) fn last_space_of(&self, profile: ProfileId) -> Option<SpaceId> {
        let of_profile = |space: &SpaceId| self.space_profile(*space) == profile;
        Some(self.active_space)
            .filter(of_profile)
            .or_else(|| self.visited_spaces.iter().rev().copied().find(of_profile))
            .or_else(|| {
                self.spaces
                    .all()
                    .iter()
                    .map(|space| space.id)
                    .find(of_profile)
            })
    }

    /// Adds a space whose pages live in `profile`, which must be one this window registered.
    pub(crate) fn create_space(
        &mut self,
        name: &str,
        color: Option<String>,
        icon: Option<String>,
        profile: ProfileId,
    ) -> Option<SpaceId> {
        if self.private || self.profile_by_raw(profile.raw()).is_none() {
            return None;
        }
        let id = self.spaces.create(name, color, icon, profile.raw())?;
        self.mark_session_changed();
        Some(id)
    }

    pub(crate) fn rename_space(&mut self, id: SpaceId, name: &str) {
        if self.spaces.rename(id, name) {
            self.mark_session_changed();
        }
    }

    pub(crate) fn set_space_look(
        &mut self,
        id: SpaceId,
        color: Option<String>,
        icon: Option<String>,
    ) {
        if self.spaces.set_look(id, color, icon) {
            self.mark_session_changed();
        }
    }

    pub(crate) fn set_space_search_engine(&mut self, id: SpaceId, engine: Option<String>) {
        if self.spaces.set_search_engine(id, engine) {
            self.mark_session_changed();
        }
    }

    pub(crate) fn move_space(&mut self, id: SpaceId, index: usize) {
        if self.spaces.move_to(id, index) {
            self.relayout();
            self.bump_tab_membership_revision();
            self.mark_session_changed();
        }
    }

    /// Deletes a space, folders and all moving into its nearest neighbour so no page is lost.
    /// That neighbour, or `None` for the last space, which stays.
    pub(crate) fn delete_space(&mut self, id: SpaceId) -> Option<SpaceId> {
        let target = self
            .spaces
            .neighbour(id, -1)
            .or_else(|| self.spaces.neighbour(id, 1))?;
        if self.active_space == id {
            self.focus_space(target);
        }
        let leaving = self.parked_roots.remove(&id).unwrap_or_default();
        let arriving = if target == self.active_space {
            &mut self.folder_roots
        } else {
            self.parked_roots.entry(target).or_default()
        };
        for (into, from) in arriving.iter_mut().zip(leaving) {
            into.extend(from);
        }
        for tab in self.tabs.iter_mut().filter(|tab| tab.space() == id) {
            tab.set_space(target);
        }
        self.spaces.remove(id);
        self.space_memory.remove(&id);
        self.visited_spaces.retain(|space| *space != id);
        self.relayout();
        self.bump_tab_membership_revision();
        self.mark_session_changed();
        Some(target)
    }

    /// Moves a pinned or regular tab to the end of its section in `space`, out of any folder.
    /// Whether it moved. The tab shown stays shown unless it was the active space's: then the
    /// space shows its neighbour.
    pub(crate) fn move_tab_to_space(&mut self, id: TabId, space: SpaceId) -> bool {
        let Some(tab) = self.tab(id) else {
            return false;
        };
        let section = tab.section();
        if section == TabSection::Favourite || tab.space() == space || !self.spaces.contains(space)
        {
            return false;
        }
        let profile = self.space_profile(space);
        if tab.profile() != profile {
            return self.reopen_in(id, space, profile).is_some();
        }
        // Removing the active pane may already have selected its replacement.
        self.remove_from_split(id);
        let was_shown = self.selection.active() == Some(id);
        if was_shown {
            self.reset_input();
        }
        let neighbour = was_shown
            .then(|| self.neighbour_outside_split(id, |tab| self.shows(tab)))
            .flatten();
        let at = self.tabs.iter().position(|tab| tab.id() == id).unwrap_or(0);
        let mut tab = self.tabs.remove(at);
        tab.set_space(space);
        tab.set_folder(None);
        let end = self.block_end(section, space);
        self.tabs.insert(end, tab);
        self.relayout();
        self.bump_tab_membership_revision();
        self.mark_session_changed();
        if was_shown && space != self.active_space {
            match neighbour {
                Some(next) => self.activate_tab(next),
                None => self.show_no_tab(),
            }
        }
        true
    }

    /// Moves `id` into `space` of another profile. A page cannot change profile, so a fresh tab
    /// opens there at the page's http(s) address, without its history or state, and `id` closes
    /// once that tab's view is open. An internal page just changes profile. None, with `id` kept,
    /// when the page has no web address or the window cannot open views in `profile`.
    pub(crate) fn reopen_in(
        &mut self,
        id: TabId,
        space: SpaceId,
        profile: ProfileId,
    ) -> Option<TabId> {
        if self.private || !self.spaces.contains(space) {
            return None;
        }
        let tab = self.tab(id)?;
        let section = tab.section();
        if section == TabSection::Favourite {
            return None;
        }
        if tab.is_internal() {
            self.move_internal_to(id, space, profile);
            return Some(id);
        }
        let (url, title) = (tab.url.clone(), tab.title.clone());
        let was_active = self.selection.active() == Some(id);
        let fresh = self.open_moved_page(url, title, section, space, profile)?;
        self.close_tab(id);
        if was_active && space == self.active_space {
            self.activate_tab(fresh);
        }
        Some(fresh)
    }

    /// Opens a page moving in from another profile as a fresh tab at its http(s) `url` in
    /// `space`, which browses with `profile`. A background space opens it on first show. None,
    /// with nothing added, when the address is not a web page or no view could open.
    pub(crate) fn open_moved_page(
        &mut self,
        url: String,
        title: String,
        section: TabSection,
        space: SpaceId,
        profile: ProfileId,
    ) -> Option<TabId> {
        let web = matches!(
            url.split_once(':').map(|(scheme, _)| scheme),
            Some("http" | "https")
        );
        if self.private
            || section == TabSection::Favourite
            || !web
            || (self.engine.is_some() && !self.engines.contains_key(&profile))
        {
            return None;
        }
        let deferred = space != self.active_space;
        let fresh = self.insert_tab_in(url, title, deferred, section, (space, profile), None);
        if self.engine.is_some() && !deferred && !self.tab(fresh).is_some_and(|t| t.engine.opened) {
            self.close_tab(fresh);
            return None;
        }
        Some(fresh)
    }

    fn move_internal_to(&mut self, id: TabId, space: SpaceId, profile: ProfileId) {
        let Some(at) = self.tabs.iter().position(|tab| tab.id() == id) else {
            return;
        };
        let was_shown = self.selection.active() == Some(id);
        self.remove_from_split(id);
        let mut tab = self.tabs.remove(at);
        let section = tab.section();
        tab.set_profile(profile);
        tab.set_space(space);
        tab.set_folder(None);
        let end = self.block_end(section, space);
        self.tabs.insert(end, tab);
        self.relayout();
        self.bump_tab_membership_revision();
        self.mark_session_changed();
        if was_shown && space != self.active_space {
            self.show_no_tab();
        }
    }

    /// Makes `space` browse with `profile`, reopening each of its tabs there as a move to a space
    /// of that profile does. False, with nothing changed, when a tab could not move.
    pub(crate) fn set_space_profile(&mut self, space: SpaceId, profile: ProfileId) -> bool {
        if self.private || self.profile_by_raw(profile.raw()).is_none() {
            return false;
        }
        if self.space_profile(space) == profile {
            return true;
        }
        let tabs: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|tab| tab.space() == space && tab.section() != TabSection::Favourite)
            .map(Tab::id)
            .collect();
        let movable = |tab: &Tab| {
            tab.is_internal()
                || matches!(
                    tab.url.split_once(':').map(|(scheme, _)| scheme),
                    Some("http" | "https")
                )
        };
        if !tabs.iter().filter_map(|id| self.tab(*id)).all(movable)
            || (self.engine.is_some() && !self.engines.contains_key(&profile))
        {
            return false;
        }
        if !self.spaces.set_profile(space, profile.raw()) {
            return false;
        }
        for id in tabs {
            if self.reopen_in(id, space, profile).is_none() {
                elaris_core::log::warn!("ui", "kept a tab that could not move to another profile");
            }
        }
        if space == self.active_space {
            self.engine = self.engines.get(&profile).cloned();
        }
        self.mark_session_changed();
        true
    }

    /// Replaces the window's spaces with those of a restored session, with `active` on screen.
    /// Only for a window with no tabs yet.
    pub(crate) fn restore_spaces(&mut self, spaces: Spaces, active: SpaceId) {
        if self.private {
            return;
        }
        self.active_space = if spaces.contains(active) {
            active
        } else {
            spaces.first()
        };
        self.spaces = spaces;
        self.parked_roots.clear();
        self.space_memory.clear();
        self.visited_spaces.clear();
        self.folder_roots = Default::default();
    }

    /// The nodes of the pinned or regular root of `space`, wherever it is kept.
    pub(crate) fn space_root(&self, section: TabSection, space: SpaceId) -> &[Node] {
        if space == self.active_space {
            return self.section_root(section);
        }
        let index = match section {
            TabSection::Pinned => 0,
            TabSection::Regular => 1,
            TabSection::Favourite => return &[],
        };
        self.parked_roots
            .get(&space)
            .map_or(&[], |roots| &roots[index])
    }
}

impl Browser {
    /// The space `folder` sits in.
    pub(crate) fn folder_space(&self, folder: crate::tab::FolderId) -> SpaceId {
        let holds = |nodes: &[Node]| {
            nodes
                .iter()
                .any(|node| self.node_holds_folder(*node, folder))
        };
        self.spaces
            .all()
            .iter()
            .find(|space| {
                [TabSection::Pinned, TabSection::Regular]
                    .into_iter()
                    .any(|section| holds(self.space_root(section, space.id)))
            })
            .map_or_else(|| self.spaces.first(), |space| space.id)
    }

    fn node_holds_folder(&self, node: Node, folder: crate::tab::FolderId) -> bool {
        match node {
            Node::Tab(_) => false,
            Node::Folder(id) => {
                id == folder
                    || self.folder(id).is_some_and(|inner| {
                        inner
                            .children
                            .iter()
                            .any(|child| self.node_holds_folder(*child, folder))
                    })
            }
        }
    }
}
