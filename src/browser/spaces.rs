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

    /// Where a tab of `profile` entering `section` in `space` goes in the flat list: after that
    /// space's tabs of the section and everything ordered before them.
    pub(super) fn block_end(
        &self,
        section: TabSection,
        space: SpaceId,
        profile: ProfileId,
    ) -> usize {
        let active = self.active_profile();
        let wanted = self.order_key(section, space, profile, active);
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

    /// Puts the flat list back in order after the active space or a profile changed. Within a
    /// space and section the order is the sidebar's, which a stable sort keeps.
    pub(super) fn resort(&mut self) {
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

    /// The space `id`'s tabs and folders move into when it is deleted: the nearest of the same
    /// profile, since a page cannot change profile. A space with nothing in it may go to any
    /// neighbour. None when `id` is the last space, or holds pages and is its profile's only one.
    pub(crate) fn delete_target(&self, id: SpaceId) -> Option<SpaceId> {
        let profile = self.space_profile(id);
        let empty = self.space_tab_count(id) == 0
            && self
                .parked_roots
                .get(&id)
                .is_none_or(|roots| roots.iter().all(Vec::is_empty))
            && (id != self.active_space || self.folder_roots.iter().all(Vec::is_empty));
        let len = self.spaces.len() as isize;
        (1..len)
            .flat_map(|distance| [-distance, distance])
            .filter_map(|offset| self.spaces.neighbour(id, offset))
            .find(|space| empty || self.space_profile(*space) == profile)
    }

    /// Deletes a space, folders and all moving into [`Self::delete_target`] so no page is lost.
    /// That space, or `None`, with nothing changed, when there is none.
    pub(crate) fn delete_space(&mut self, id: SpaceId) -> Option<SpaceId> {
        let target = self.delete_target(id)?;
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
        if tab.profile() != self.space_profile(space) {
            return self.move_tabs_across_profiles(&[id], space);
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
        let end = self.block_end(section, space, tab.profile());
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

    /// The pinned and regular tabs of `space`, in list order.
    pub(crate) fn tabs_of_space(&self, space: SpaceId) -> Vec<TabId> {
        self.tabs
            .iter()
            .filter(|tab| tab.section() != TabSection::Favourite && tab.space() == space)
            .map(Tab::id)
            .collect()
    }

    /// Moves `tabs` into `space`, whose profile differs from theirs, all or none. A page cannot
    /// change profile, so each web page reopens fresh at its address, without its history or
    /// state, and the old tab closes only once every new view is open. An internal page just
    /// changes profile. False, with nothing changed, when a page has no plain web address or a
    /// view could not open.
    pub(crate) fn move_tabs_across_profiles(&mut self, tabs: &[TabId], space: SpaceId) -> bool {
        let profile = self.space_profile(space);
        let Some(opened) = self.open_in_profile(tabs, space, profile) else {
            return false;
        };
        self.finish_profile_move(opened, space, profile);
        true
    }

    /// Makes `space` browse with `profile`, moving its tabs, which must be exactly `tabs`, as
    /// [`Self::move_tabs_across_profiles`] does. False, with nothing changed, when the space's
    /// tabs changed or one could not move.
    pub(crate) fn set_space_profile(
        &mut self,
        space: SpaceId,
        profile: ProfileId,
        tabs: &[TabId],
    ) -> bool {
        if self.private || self.profile_by_raw(profile.raw()).is_none() {
            return false;
        }
        if self.space_profile(space) == profile {
            return true;
        }
        if self.tabs_of_space(space) != tabs {
            return false;
        }
        let Some(opened) = self.open_in_profile(tabs, space, profile) else {
            return false;
        };
        self.spaces.set_profile(space, profile.raw());
        self.finish_profile_move(opened, space, profile);
        if space == self.active_space {
            self.engine = self.engines.get(&profile).cloned();
            self.resort();
            // The old profile's favourites are no longer on screen.
            if self
                .selection
                .active()
                .and_then(|tab| self.tab(tab))
                .is_some_and(|tab| !self.shows(tab))
            {
                let first = self.shown_tabs().first().map(Tab::id);
                match first {
                    Some(tab) => self.activate_tab(tab),
                    None => self.show_no_tab(),
                }
            }
            self.bump_tab_membership_revision();
        }
        self.mark_session_changed();
        true
    }

    /// Opens a fresh tab in `space` and `profile` for each web page among `tabs`, paired with the
    /// tab it replaces; internal pages pair with none. None, with every fresh tab closed again,
    /// when a tab cannot move or a view was refused.
    fn open_in_profile(
        &mut self,
        tabs: &[TabId],
        space: SpaceId,
        profile: ProfileId,
    ) -> Option<Vec<(TabId, Option<TabId>)>> {
        let mut plan = Vec::with_capacity(tabs.len());
        for &id in tabs {
            let tab = self.tab(id)?;
            if tab.section() == TabSection::Favourite {
                return None;
            }
            let url = if tab.is_internal() {
                None
            } else {
                Some(plain_web_address(&tab.url)?.to_owned())
            };
            plan.push((id, tab.section(), url));
        }
        let pages = plan
            .iter()
            .filter_map(|(_, section, url)| Some((url.clone()?, *section)))
            .collect();
        let mut fresh = self.open_fresh_tabs(pages, space, profile)?.into_iter();
        Some(
            plan.into_iter()
                .map(|(id, _, url)| (id, url.and_then(|_| fresh.next())))
                .collect(),
        )
    }

    /// Opens a fresh tab in `space` and `profile` for each page, all or none. None, with every
    /// new tab closed again, when the window cannot browse with `profile` or a view was refused.
    pub(crate) fn open_fresh_tabs(
        &mut self,
        pages: Vec<(String, TabSection)>,
        space: SpaceId,
        profile: ProfileId,
    ) -> Option<Vec<TabId>> {
        if self.private
            || !self.spaces.contains(space)
            || (self.engine.is_some() && !self.engines.contains_key(&profile))
        {
            return None;
        }
        let mut opened = Vec::with_capacity(pages.len());
        for (url, section) in pages {
            match self.open_fresh_tab(url, section, space, profile) {
                Some(fresh) => opened.push(fresh),
                None => {
                    for fresh in opened {
                        self.close_tab(fresh);
                    }
                    return None;
                }
            }
        }
        Some(opened)
    }

    /// Opens a tab at `url` in `space` with its view loading now, even off screen, so that the
    /// engine accepts or refuses it before anything else changes. None when it was refused.
    fn open_fresh_tab(
        &mut self,
        url: String,
        section: TabSection,
        space: SpaceId,
        profile: ProfileId,
    ) -> Option<TabId> {
        let (fresh, admitted) =
            self.insert_tab_admitted(url, String::new(), false, section, (space, profile), None);
        if self.engine.is_some() && !admitted {
            self.close_tab(fresh);
            return None;
        }
        Some(fresh)
    }

    /// Closes each moved page's old tab, or moves an internal page, once every new tab is open.
    fn finish_profile_move(
        &mut self,
        opened: Vec<(TabId, Option<TabId>)>,
        space: SpaceId,
        profile: ProfileId,
    ) {
        for (id, fresh) in opened {
            let Some(fresh) = fresh else {
                self.move_internal_to(id, space, profile);
                continue;
            };
            let was_active = self.selection.active() == Some(id);
            self.close_tab(id);
            if was_active && space == self.active_space {
                self.activate_tab(fresh);
            }
        }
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
        let end = self.block_end(section, space, profile);
        self.tabs.insert(end, tab);
        self.relayout();
        self.bump_tab_membership_revision();
        self.mark_session_changed();
        if was_shown && space != self.active_space {
            self.show_no_tab();
        }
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

/// `url` when it is an http(s) address with a host and no user name or password, which a page
/// moving to another profile may reopen at.
pub(crate) fn plain_web_address(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let clean = !authority.is_empty()
        && !authority.contains('@')
        && !url.chars().any(|c| c.is_whitespace() || c.is_control());
    clean.then_some(url)
}
