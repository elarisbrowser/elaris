// SPDX-License-Identifier: GPL-3.0-only

//! Tab folders: named, collapsible runs of pinned or regular tabs that a window owns.
//!
//! The tab list stays one flat order. A tab names its folder, and every folder's tabs sit side
//! by side in one section, so each folder is a single unbroken run. Every placement goes through
//! [`Browser::place_tab`], which keeps that true.

use super::Browser;
use super::Error;
use super::tabs::section_rank;
use crate::tab::{FolderId, Tab, TabId, TabSection};

pub(crate) const DEFAULT_FOLDER_NAME: &str = "New Folder";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Folder {
    pub(crate) id: FolderId,
    pub(crate) name: String,
    /// Collapsed folders show only their header, and the tab or split on screen.
    pub(crate) collapsed: bool,
}

impl Folder {
    pub(crate) fn new(id: FolderId, name: &str, collapsed: bool) -> Self {
        Self {
            id,
            name: folder_name(name),
            collapsed,
        }
    }
}

/// `name` trimmed, or the default name when nothing is left.
pub(crate) fn folder_name(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        DEFAULT_FOLDER_NAME.to_owned()
    } else {
        name.to_owned()
    }
}

/// The nearest position to `index` among tabs whose folders are `others` where a tab joining
/// `folder` keeps every folder unbroken: inside `folder`'s run when it has one, otherwise at a
/// position that splits no folder, moving to the nearer end of the one it would split.
pub(crate) fn legal_index(
    others: &[Option<FolderId>],
    index: usize,
    folder: Option<FolderId>,
) -> usize {
    let index = index.min(others.len());
    if let Some(folder) = folder
        && let Some(start) = others.iter().position(|other| *other == Some(folder))
    {
        let end = others
            .iter()
            .rposition(|other| *other == Some(folder))
            .map_or(start, |last| last + 1);
        return index.clamp(start, end);
    }
    let (Some(Some(before)), Some(Some(after))) =
        (index.checked_sub(1).map(|at| others[at]), others.get(index))
    else {
        return index;
    };
    if before != *after {
        return index;
    }
    let start = others[..index]
        .iter()
        .rposition(|other| *other != Some(before))
        .map_or(0, |at| at + 1);
    let end = others[index..]
        .iter()
        .position(|other| *other != Some(before))
        .map_or(others.len(), |at| index + at);
    if index - start <= end - index {
        start
    } else {
        end
    }
}

impl Browser {
    #[cfg(test)]
    pub(crate) fn folders(&self) -> &[Folder] {
        &self.folders
    }

    pub(crate) fn folder(&self, id: FolderId) -> Option<&Folder> {
        self.folders.iter().find(|folder| folder.id == id)
    }

    /// The tabs of `folder`, in order.
    pub(crate) fn folder_tabs(&self, folder: FolderId) -> impl Iterator<Item = &Tab> {
        self.tabs
            .iter()
            .filter(move |tab| tab.folder() == Some(folder))
    }

    pub(crate) fn folder_section(&self, folder: FolderId) -> Option<TabSection> {
        self.folder_tabs(folder).next().map(Tab::section)
    }

    /// The folders whose tabs sit in `section`, in order.
    pub(crate) fn section_folders(&self, section: TabSection) -> Vec<FolderId> {
        let mut folders = Vec::new();
        for tab in self.section_tabs(section) {
            if let Some(folder) = tab.folder()
                && folders.last() != Some(&folder)
            {
                folders.push(folder);
            }
        }
        folders
    }

    /// Where among `section`'s tabs other than `moving` a tab joining `folder` may go, nearest
    /// to `index`. See [`legal_index`].
    pub(crate) fn legal_section_index(
        &self,
        section: TabSection,
        index: usize,
        folder: Option<FolderId>,
        moving: &[TabId],
    ) -> usize {
        let others: Vec<_> = self
            .section_tabs(section)
            .filter(|tab| !moving.contains(&tab.id()))
            .map(Tab::folder)
            .collect();
        legal_index(&others, index, folder)
    }

    /// Moves a tab to `index` among `section`'s other tabs, in `folder`, without touching its
    /// page or active state. The position moves to the nearest one that keeps every folder
    /// unbroken. A folder in another section, or any folder among favourites, is ignored.
    /// Membership changes apply even when the position stays the same.
    pub(crate) fn place_tab(
        &mut self,
        id: TabId,
        section: TabSection,
        index: usize,
        folder: Option<FolderId>,
    ) -> Result<(), Error> {
        let Some(source) = self.tabs.iter().position(|tab| tab.id() == id) else {
            return Err(Error::NoSuchTab(id));
        };
        if self.private && section != TabSection::Regular {
            return Err(Error::PrivateSection);
        }
        let others: Vec<_> = self
            .section_tabs(section)
            .filter(|tab| tab.id() != id)
            .map(Tab::folder)
            .collect();
        if index > others.len() {
            return Err(Error::InvalidSectionIndex(index));
        }
        let folder = folder.filter(|folder| {
            section != TabSection::Favourite
                && self.folder(*folder).is_some()
                && self.tabs.iter().all(|tab| {
                    tab.id() == id || tab.folder() != Some(*folder) || tab.section() == section
                })
        });
        let index = legal_index(&others, index, folder);
        let mut tab = self.tabs.remove(source);
        tab.set_section(section);
        tab.set_folder(folder);
        let start = self
            .tabs
            .iter()
            .position(|candidate| section_rank(candidate.section()) >= section_rank(section))
            .unwrap_or(self.tabs.len());
        self.tabs.insert(start + index, tab);
        self.prune_folders();
        self.bump_tabs_revision();
        self.mark_session_changed();
        Ok(())
    }

    /// Puts `tab`, just opened from `source`, at the end of `source`'s folder when that is a
    /// regular one. Pinned folders keep what was pinned, so tabs opened from them stay outside.
    pub(crate) fn join_source_folder(&mut self, tab: TabId, source: TabId) {
        let Some(folder) = self
            .tab(source)
            .filter(|source| source.section() == TabSection::Regular)
            .and_then(Tab::folder)
        else {
            return;
        };
        if self.tab(tab).map(Tab::section) != Some(TabSection::Regular) {
            return;
        }
        self.move_into_folder(&[tab], folder);
    }

    /// Puts `tabs`, a tab or the tabs of one split, into a new folder where the first of them
    /// is. Favourites keep no folders.
    pub(crate) fn create_folder(&mut self, tabs: &[TabId], name: &str) -> Option<FolderId> {
        let first = self.tab(*tabs.first()?)?;
        let section = first.section();
        if section == TabSection::Favourite || tabs.iter().any(|id| self.tab(*id).is_none()) {
            return None;
        }
        let first = first.id();
        let id = FolderId::next();
        self.folders.push(Folder::new(id, name, false));
        let mut previous: Option<TabId> = None;
        for &tab in tabs {
            let index = match previous {
                Some(previous) => self.section_position(section, previous, tab)? + 1,
                None => self.index_in_section(first)?,
            };
            self.place_tab(tab, section, index, Some(id)).ok()?;
            previous = Some(tab);
        }
        Some(id)
    }

    /// Where `tab` sits among its section's tabs.
    pub(crate) fn index_in_section(&self, tab: TabId) -> Option<usize> {
        let section = self.tab(tab)?.section();
        self.section_tabs(section)
            .position(|candidate| candidate.id() == tab)
    }

    /// Where `tab` sits among `section`'s tabs other than `moving`.
    fn section_position(&self, section: TabSection, tab: TabId, moving: TabId) -> Option<usize> {
        self.section_tabs(section)
            .filter(|candidate| candidate.id() != moving)
            .position(|candidate| candidate.id() == tab)
    }

    pub(crate) fn rename_folder(&mut self, id: FolderId, name: &str) {
        if let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id) {
            let name = folder_name(name);
            if folder.name != name {
                folder.name = name;
                self.bump_tabs_revision();
                self.mark_session_changed();
            }
        }
    }

    pub(crate) fn set_folder_collapsed(&mut self, id: FolderId, collapsed: bool) {
        if let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id)
            && folder.collapsed != collapsed
        {
            folder.collapsed = collapsed;
            self.bump_tabs_revision();
            self.mark_session_changed();
        }
    }

    /// Ends `folder`, leaving its tabs where they are.
    pub(crate) fn ungroup_folder(&mut self, folder: FolderId) {
        for tab in &mut self.tabs {
            if tab.folder() == Some(folder) {
                tab.set_folder(None);
            }
        }
        self.prune_folders();
        self.bump_tabs_revision();
        self.mark_session_changed();
    }

    /// Puts `tabs` at the end of `folder`, in their order.
    pub(crate) fn move_into_folder(&mut self, tabs: &[TabId], folder: FolderId) {
        let Some(section) = self.folder_section(folder) else {
            return;
        };
        for &tab in tabs {
            let end = self
                .section_tabs(section)
                .filter(|candidate| candidate.id() != tab)
                .count();
            let _ = self.place_tab(tab, section, end, Some(folder));
        }
    }

    /// Takes `tabs` out of their folder, just past its end, in their order: each one from the
    /// same folder goes right after the one before it.
    pub(crate) fn move_out_of_folder(&mut self, tabs: &[TabId]) {
        let mut previous: Option<(TabId, FolderId)> = None;
        for &tab in tabs {
            let Some((section, Some(folder))) =
                self.tab(tab).map(|tab| (tab.section(), tab.folder()))
            else {
                continue;
            };
            let after = previous
                .filter(|(_, left)| *left == folder)
                .and_then(|(previous, _)| self.section_position(section, previous, tab))
                .map(|at| at + 1);
            let others: Vec<_> = self
                .section_tabs(section)
                .filter(|candidate| candidate.id() != tab)
                .map(Tab::folder)
                .collect();
            let end = after
                .or_else(|| {
                    others
                        .iter()
                        .rposition(|other| *other == Some(folder))
                        .map(|last| last + 1)
                })
                .or_else(|| self.index_in_section(tab))
                .unwrap_or(others.len());
            if self.place_tab(tab, section, end, None).is_ok() {
                previous = Some((tab, folder));
            }
        }
    }

    /// Moves every tab of `folder` together to `index` among its section's other tabs, at the
    /// nearest position outside every other folder.
    pub(crate) fn move_folder(&mut self, folder: FolderId, index: usize) -> Result<(), Error> {
        let section = self
            .folder_section(folder)
            .ok_or(Error::InvalidSectionIndex(index))?;
        let members: Vec<TabId> = self.folder_tabs(folder).map(Tab::id).collect();
        let index = self.legal_section_index(section, index, None, &members);
        let mut moving = Vec::with_capacity(members.len());
        let mut kept = Vec::with_capacity(self.tabs.len());
        for tab in std::mem::take(&mut self.tabs) {
            if tab.folder() == Some(folder) {
                moving.push(tab);
            } else {
                kept.push(tab);
            }
        }
        let start = kept
            .iter()
            .position(|tab| section_rank(tab.section()) >= section_rank(section))
            .unwrap_or(kept.len());
        let at = (start + index).min(kept.len());
        kept.splice(at..at, moving);
        self.tabs = kept;
        self.bump_tabs_revision();
        self.mark_session_changed();
        Ok(())
    }

    /// Adds `folder` unless the window has it: one a failed move between windows took away, or
    /// one from a saved session. Its tabs then join it.
    pub(crate) fn ensure_folder(&mut self, folder: &Folder) {
        if self.folder(folder.id).is_none() {
            self.folders.push(folder.clone());
        }
    }

    /// Drops folders that hold no tab.
    pub(super) fn prune_folders(&mut self) {
        let tabs = &self.tabs;
        self.folders
            .retain(|folder| tabs.iter().any(|tab| tab.folder() == Some(folder.id)));
    }

    /// Makes folder membership valid after tabs joined folders without [`Self::place_tab`], as
    /// a restored session does: a folder keeps its first run in one pinned or regular section,
    /// and tabs naming a missing folder, a favourite's folder, or a later run leave it.
    pub(crate) fn normalize_folders(&mut self) {
        let mut seen: Vec<FolderId> = Vec::new();
        let mut current: Option<(FolderId, TabSection)> = None;
        let known: Vec<FolderId> = self.folders.iter().map(|folder| folder.id).collect();
        for tab in &mut self.tabs {
            let Some(folder) = tab.folder() else {
                current = None;
                continue;
            };
            if current == Some((folder, tab.section())) {
                continue;
            }
            if tab.section() == TabSection::Favourite
                || !known.contains(&folder)
                || seen.contains(&folder)
            {
                tab.set_folder(None);
                current = None;
                continue;
            }
            seen.push(folder);
            current = Some((folder, tab.section()));
        }
        let mut unique = Vec::new();
        self.folders.retain(|folder| {
            let first = !unique.contains(&folder.id);
            unique.push(folder.id);
            first
        });
        self.prune_folders();
        self.bump_tabs_revision();
    }
}

#[cfg(test)]
mod tests {
    use super::{Browser, legal_index};
    use crate::tab::{FolderId, Tab, TabId, TabSection};

    fn browser(count: usize) -> (Browser, Vec<TabId>) {
        let mut browser = Browser::default();
        let tabs = (0..count)
            .map(|index| browser.open_tab(&format!("{index}.example")).unwrap())
            .collect();
        (browser, tabs)
    }

    fn order(browser: &Browser) -> Vec<(TabId, Option<FolderId>)> {
        browser
            .tabs()
            .iter()
            .map(|tab| (tab.id(), tab.folder()))
            .collect()
    }

    #[test]
    fn legal_positions_never_split_a_folder() {
        let a = Some(FolderId::next());
        let b = Some(FolderId::next());
        let others = [None, a, a, a, None, b, b];
        assert_eq!(legal_index(&others, 2, None), 1);
        assert_eq!(legal_index(&others, 3, None), 4);
        // A tie between the two ends goes to the start.
        assert_eq!(legal_index(&others, 6, None), 5);
        assert_eq!(legal_index(&others, 4, None), 4);
        assert_eq!(legal_index(&others, 0, a), 1);
        assert_eq!(legal_index(&others, 7, a), 4);
        assert_eq!(legal_index(&others, 2, b), 5);
        assert_eq!(legal_index(&others, 99, None), 7);
        // A folder with no other tab takes any position that splits no folder.
        let fresh = Some(FolderId::next());
        assert_eq!(legal_index(&others, 6, fresh), 5);
    }

    #[test]
    fn a_new_folder_holds_a_split_where_its_first_tab_was() {
        let (mut browser, tabs) = browser(4);
        let folder = browser
            .create_folder(&[tabs[1], tabs[2]], "  Work  ")
            .unwrap();
        assert_eq!(browser.folder(folder).unwrap().name, "Work");
        assert_eq!(
            order(&browser),
            [
                (tabs[0], None),
                (tabs[1], Some(folder)),
                (tabs[2], Some(folder)),
                (tabs[3], None)
            ]
        );
        assert!(browser.create_folder(&[TabId::next()], "x").is_none());
        assert_eq!(browser.folders().len(), 1);
    }

    #[test]
    fn moves_inside_a_section_keep_membership_and_stay_in_the_folder() {
        let (mut browser, tabs) = browser(5);
        let folder = browser.create_folder(&[tabs[1]], "").unwrap();
        browser.move_into_folder(&[tabs[2]], folder);
        assert_eq!(
            browser.folder(folder).unwrap().name,
            super::DEFAULT_FOLDER_NAME
        );

        // Asked for the end of the list, the member stops at its folder's end.
        browser
            .move_tab_to(tabs[1], TabSection::Regular, 4)
            .unwrap();
        let ids: Vec<_> = browser.tabs().iter().map(Tab::id).collect();
        assert_eq!(ids, [tabs[0], tabs[2], tabs[1], tabs[3], tabs[4]]);
        assert_eq!(browser.tab(tabs[1]).unwrap().folder(), Some(folder));

        // A tab outside asked into the middle of the folder lands at an edge, here the start.
        browser
            .move_tab_to(tabs[4], TabSection::Regular, 2)
            .unwrap();
        let ids: Vec<_> = browser.tabs().iter().map(Tab::id).collect();
        assert_eq!(ids, [tabs[0], tabs[4], tabs[2], tabs[1], tabs[3]]);
        assert_eq!(browser.tab(tabs[4]).unwrap().folder(), None);
    }

    #[test]
    fn a_membership_change_at_the_same_place_still_applies() {
        let (mut browser, tabs) = browser(3);
        let folder = browser.create_folder(&[tabs[1]], "F").unwrap();
        let revision = browser.session_revision();
        // Index 2 is just past the folder: joining it there keeps the same flat order.
        browser
            .place_tab(tabs[2], TabSection::Regular, 2, Some(folder))
            .unwrap();
        assert_eq!(browser.tab(tabs[2]).unwrap().folder(), Some(folder));
        assert_ne!(browser.session_revision(), revision);
        browser
            .place_tab(tabs[2], TabSection::Regular, 2, None)
            .unwrap();
        assert_eq!(browser.tab(tabs[2]).unwrap().folder(), None);
    }

    #[test]
    fn leaving_the_section_or_the_last_tab_leaving_ends_membership() {
        let (mut browser, tabs) = browser(3);
        let folder = browser.create_folder(&[tabs[0], tabs[1]], "F").unwrap();
        browser.move_tab_to(tabs[0], TabSection::Pinned, 0).unwrap();
        assert_eq!(browser.tab(tabs[0]).unwrap().folder(), None);
        // A pinned tab cannot join a regular folder.
        browser
            .place_tab(tabs[0], TabSection::Pinned, 0, Some(folder))
            .unwrap();
        assert_eq!(browser.tab(tabs[0]).unwrap().folder(), None);
        // Nor can a favourite join any folder.
        let pinned = browser.create_folder(&[tabs[0]], "P").unwrap();
        browser
            .place_tab(tabs[0], TabSection::Favourite, 0, Some(pinned))
            .unwrap();
        assert_eq!(browser.tab(tabs[0]).unwrap().folder(), None);
        assert!(browser.folder(pinned).is_none());

        browser.close_tab(tabs[1]);
        assert!(browser.folder(folder).is_none());
    }

    #[test]
    fn ungrouping_and_taking_tabs_out_keep_them_in_place() {
        let (mut browser, tabs) = browser(4);
        let folder = browser
            .create_folder(&[tabs[0], tabs[1], tabs[2]], "F")
            .unwrap();
        browser.move_out_of_folder(&[tabs[0]]);
        let ids: Vec<_> = browser.tabs().iter().map(Tab::id).collect();
        assert_eq!(ids, [tabs[1], tabs[2], tabs[0], tabs[3]]);
        assert_eq!(browser.tab(tabs[0]).unwrap().folder(), None);

        browser.ungroup_folder(folder);
        assert!(browser.folders().is_empty());
        assert!(browser.tabs().iter().all(|tab| tab.folder().is_none()));
        let after: Vec<_> = browser.tabs().iter().map(Tab::id).collect();
        assert_eq!(after, ids);
    }

    #[test]
    fn tabs_taken_out_together_keep_their_order() {
        let (mut browser, tabs) = browser(4);
        let folder = browser
            .create_folder(&[tabs[0], tabs[1], tabs[2]], "F")
            .unwrap();
        // Two of three leave: they land past the one that stays, in the order given.
        browser.move_out_of_folder(&[tabs[0], tabs[1]]);
        assert_eq!(
            order(&browser),
            [
                (tabs[2], Some(folder)),
                (tabs[0], None),
                (tabs[1], None),
                (tabs[3], None)
            ]
        );

        // Every member leaves: the folder ends and the tabs keep their order.
        let (mut browser, tabs) = self::browser(4);
        browser.create_folder(&tabs[..3], "F").unwrap();
        browser.move_out_of_folder(&tabs[..3]);
        assert_eq!(
            order(&browser),
            tabs.iter().map(|tab| (*tab, None)).collect::<Vec<_>>()
        );
        assert!(browser.folders().is_empty());
    }

    #[test]
    fn a_folder_moves_whole_and_never_into_another() {
        let (mut browser, tabs) = browser(6);
        let a = browser.create_folder(&[tabs[1], tabs[2]], "A").unwrap();
        let b = browser.create_folder(&[tabs[3], tabs[4]], "B").unwrap();
        // Others are [0, 3b, 4b, 5]; index 3 splits nothing, so A goes after B.
        browser.move_folder(a, 3).unwrap();
        assert_eq!(
            order(&browser),
            [
                (tabs[0], None),
                (tabs[3], Some(b)),
                (tabs[4], Some(b)),
                (tabs[1], Some(a)),
                (tabs[2], Some(a)),
                (tabs[5], None)
            ]
        );
        // Others are [0, 1a, 2a, 5]; index 2 splits A, so B lands at A's start.
        browser.move_folder(b, 2).unwrap();
        let ids: Vec<_> = browser.tabs().iter().map(Tab::id).collect();
        assert_eq!(ids, [tabs[0], tabs[3], tabs[4], tabs[1], tabs[2], tabs[5]]);
        browser.move_folder(b, 4).unwrap();
        let ids: Vec<_> = browser.tabs().iter().map(Tab::id).collect();
        assert_eq!(ids, [tabs[0], tabs[1], tabs[2], tabs[5], tabs[3], tabs[4]]);
    }

    #[test]
    fn tabs_opened_from_a_regular_folder_join_it_but_not_from_a_pinned_one() {
        let (mut browser, tabs) = browser(3);
        let folder = browser.create_folder(&[tabs[0]], "F").unwrap();
        let copy = browser.duplicate_tab(tabs[0]).unwrap();
        let ids: Vec<_> = browser.tabs().iter().map(Tab::id).collect();
        assert_eq!(ids, [tabs[0], copy, tabs[1], tabs[2]]);
        assert_eq!(browser.tab(copy).unwrap().folder(), Some(folder));

        browser.move_tab_to(tabs[1], TabSection::Pinned, 0).unwrap();
        browser.create_folder(&[tabs[1]], "P").unwrap();
        let copy = browser.duplicate_tab(tabs[1]).unwrap();
        assert_eq!(browser.tab(copy).unwrap().section(), TabSection::Regular);
        assert_eq!(browser.tab(copy).unwrap().folder(), None);
        assert_eq!(browser.tabs().last().unwrap().id(), copy);
    }

    #[test]
    fn a_tab_from_another_window_lands_outside_every_folder() {
        let (mut source, from) = browser(1);
        let (mut destination, tabs) = browser(3);
        let folder = destination.create_folder(&tabs, "F").unwrap();
        source
            .hand_over_tab(&mut destination, from[0], TabSection::Regular, 1)
            .unwrap();
        let ids: Vec<_> = destination.tabs().iter().map(Tab::id).collect();
        assert_eq!(ids, [from[0], tabs[0], tabs[1], tabs[2]]);
        assert_eq!(destination.tab(from[0]).unwrap().folder(), None);
        assert_eq!(destination.folder_tabs(folder).count(), 3);
    }

    #[test]
    fn normalizing_keeps_each_folders_first_run_only() {
        let (mut browser, tabs) = browser(5);
        let a = FolderId::next();
        let b = FolderId::next();
        let missing = FolderId::next();
        browser.ensure_folder(&super::Folder::new(a, "A", true));
        browser.ensure_folder(&super::Folder::new(b, "B", false));
        browser.ensure_folder(&super::Folder::new(a, "again", false));
        let folders = [Some(a), Some(a), Some(b), Some(a), Some(missing)];
        for (tab, folder) in tabs.iter().zip(folders) {
            browser.tab_mut(*tab).unwrap().set_folder(folder);
        }
        browser.normalize_folders();
        assert_eq!(
            order(&browser),
            [
                (tabs[0], Some(a)),
                (tabs[1], Some(a)),
                (tabs[2], Some(b)),
                (tabs[3], None),
                (tabs[4], None)
            ]
        );
        assert_eq!(browser.folders().len(), 2);
        assert!(browser.folder(a).unwrap().collapsed);
    }
}
