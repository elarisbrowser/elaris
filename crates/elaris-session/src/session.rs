// SPDX-License-Identifier: GPL-3.0-only

//! Versioned session snapshots. File permissions and atomic writes belong to the storage worker.
use crate::folder_style::{FolderColor, FolderIcon};
use crate::internal::InternalPage;
use crate::spaces::{MAX_SPACES, Space, SpaceId, Spaces};
use crate::split::{MAX_PANES, Split};
use crate::tabs::{TabId, TabSection};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

const SESSION_VERSION: u8 = 5;
/// Sessions that name the default profile of every space, the profile of every favourite and
/// of every other tab outside its space's. Each window and space can mix profiles.
const PROFILES_VERSION: u8 = 7;
const MAX_VERSION: u8 = PROFILES_VERSION;
/// A collection that holds the windows of every profile. Each profile's own session file is
/// read once, while the collection is still in the format before this one, and never again.
const COLLECTION_FORMAT: u8 = 2;
const LEGACY_COLLECTION_FORMAT: u8 = 1;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    version: u8,
    /// Saves share the list; a later snapshot can reuse each unchanged tab independently.
    pub tabs: Arc<Vec<Arc<SessionTab>>>,
    pub active_tab: usize,
    /// Positions in `tabs`, kept in sidebar order. Missing fields in version 1 mean regular tabs.
    #[serde(default)]
    pub favourites: Vec<usize>,
    /// Positions in `tabs`, kept in sidebar order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<SessionSplit>,
    /// Splits put away while another page was on screen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parked_splits: Vec<SessionSplit>,
    /// No tab is active: the window shows its blank page with every tab kept asleep or unseen.
    #[serde(default, skip_serializing_if = "is_showing_a_tab")]
    pub blank: bool,
    /// Tab folders in sidebar order. Metadata that does not parse is dropped, keeping the tabs.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub folders: Vec<SessionFolder>,
    /// The profile and container the window's tabs belong to, as the registry's raw numbers.
    /// Left out for the default profile's default container, so sessions from before profiles
    /// read as that and its files stay readable by older builds. Never a runtime handle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<SessionIdentity>,
    /// The window's spaces in switcher order. Left out while the window has only the default
    /// one, so such sessions stay readable by older builds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spaces: Vec<SessionSpace>,
    /// The space on screen, by id. Unset means the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_space: Option<SpaceId>,
    /// The profile of each favourite, matching `favourites` by position. Version 7 and later;
    /// older sessions' favourites belong to the identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    favourite_profiles: Vec<u64>,
    /// The profile of each other tab whose profile is not its space's, by position in `tabs`.
    /// Version 7 and later.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    tab_profiles: BTreeMap<usize, u64>,
    /// The link an outside launch opened this window with, while the window still shows only
    /// that tab. A later launch of the same link replaces the window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched: Option<String>,
}

/// A space and the tabs in it, as positions in the session's tabs. Favourites belong to no
/// space. Before version 7 a tab listed nowhere belongs to the first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSpace {
    pub id: SpaceId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_engine: Option<String>,
    /// The registry's raw profile number. Required from version 7; older spaces take the
    /// session's identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<usize>,
}

/// Raw registry numbers; both nonzero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionIdentity {
    pub profile: u64,
    pub container: u64,
}

impl SessionIdentity {
    /// The profile and container every session before profiles belonged to.
    pub const DEFAULT: Self = Self {
        profile: 1,
        container: 1,
    };
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionFolder {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    /// Positions in the session's tabs of the tabs directly inside. Restoring skips ones it
    /// cannot use.
    pub tabs: Vec<usize>,
    /// The enclosing folder's position in the session's folders, which comes earlier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
    /// The section; sessions from before nested folders leave it out and take it from the tabs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    /// Where the folder sits among its parent's entries. Restore uses it when none of the
    /// folder's tabs came back to place it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<usize>,
    /// The space it sits in. Unset in the first space, and in sessions from before spaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<SpaceId>,
    /// Unset draws the plain folder. An icon this build does not know reads as unset.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub icon: Option<FolderIcon>,
    /// Unset draws the folder in the interface's own colours. Unknown colours read as unset.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub color: Option<FolderColor>,
}

/// Reads a value that does not parse as its default, so a session from another build keeps its
/// tabs and only loses the folder metadata it cannot read.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSplit {
    pub left: usize,
    pub right: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional: Vec<usize>,
    /// Older sessions stored one ratio for all rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<u16>,
    /// Row boundaries in ten-thousandths, indexed by the pane on their left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dividers: Vec<u16>,
    /// How many panes each row holds, once arranged by hand; empty for an even grid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub favicon: Option<std::sync::Arc<SessionFavicon>>,
    /// Favourites and pinned tabs only. Sessions before version 5 pinned them where they were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_page: Option<PinnedPage>,
    /// The name the user gave the tab, shown in place of `title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
}

/// The page a favourite or pinned tab was pinned on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedPage {
    pub url: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon: Option<std::sync::Arc<SessionFavicon>>,
    /// Where loading `url` last ended up when the site sent it elsewhere, as a home page sent to
    /// `/questions`. That address still counts as the pinned page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionFavicon {
    pub width: u32,
    pub height: u32,
    #[serde(with = "rgba_hex")]
    rgba: Arc<[u8]>,
}

/// Store favicon pixels as compact hex while continuing to read older numeric JSON arrays.
mod rgba_hex {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    use std::sync::Arc;

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        let mut encoded = String::with_capacity(bytes.len().saturating_mul(2));
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for &byte in bytes {
            encoded.push(HEX[usize::from(byte >> 4)] as char);
            encoded.push(HEX[usize::from(byte & 0x0f)] as char);
        }
        serializer.serialize_str(&encoded)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<[u8]>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum EncodedRgba {
            Legacy(Vec<u8>),
            Hex(String),
        }

        match EncodedRgba::deserialize(deserializer)? {
            EncodedRgba::Legacy(bytes) => Ok(bytes.into()),
            EncodedRgba::Hex(text) => decode(&text).map(Arc::from).map_err(D::Error::custom),
        }
    }

    fn decode(text: &str) -> Result<Vec<u8>, &'static str> {
        if !text.len().is_multiple_of(2) {
            return Err("invalid hex");
        }
        text.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let high = hex_digit(pair[0]).ok_or("invalid hex")?;
                let low = hex_digit(pair[1]).ok_or("invalid hex")?;
                Ok((high << 4) | low)
            })
            .collect()
    }

    fn hex_digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
}

/// Which saved pages the startup settings allow this window to reopen.
#[derive(Clone, Copy)]
pub enum Restore {
    All,
    Persistent,
}

impl Session {
    /// Preserve holes for omitted pages. Folder and split references use original indices.
    pub fn restore_tabs(
        &self,
        mode: Restore,
        mut open: impl FnMut(usize, &SessionTab, bool, TabSection) -> Option<TabId>,
    ) -> Vec<Option<TabId>> {
        let mut sections = vec![TabSection::Regular; self.tabs.len()];
        for (indices, section) in [
            (&self.pinned, TabSection::Pinned),
            (&self.favourites, TabSection::Favourite),
        ] {
            for &index in indices {
                if let Some(slot) = sections.get_mut(index) {
                    *slot = section;
                }
            }
        }
        self.tabs
            .iter()
            .zip(sections)
            .enumerate()
            .map(|(index, (tab, section))| {
                let deferred = match mode {
                    Restore::Persistent if section == TabSection::Regular => return None,
                    Restore::Persistent => true,
                    Restore::All => self.blank || index != self.active_tab,
                };
                open(index, tab, deferred, section)
            })
            .collect()
    }

    /// An automatic blank tab alone should not replace the last closed window. Keep persistent
    /// tabs even when their current page is blank, and folders, even empty ones.
    pub fn has_restorable_tabs(&self) -> bool {
        !self.favourites.is_empty()
            || !self.pinned.is_empty()
            || !self.folders.is_empty()
            || self.has_configured_spaces()
            || self.tabs.iter().any(|tab| {
                !tab.url.is_empty()
                    && tab.url != "about:blank"
                    && tab.url != InternalPage::NewTab.address()
            })
    }

    /// Holds no tab, no folder and no space the user set up, as a window whose last tab moved
    /// away.
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty() && self.folders.is_empty() && !self.has_configured_spaces()
    }

    /// The user named, styled or gave a profile to a space, beyond the one every window starts
    /// with.
    fn has_configured_spaces(&self) -> bool {
        self.spaces.len() > 1
            || self.spaces.iter().any(|space| {
                space.name != crate::spaces::default_name(1)
                    || space.color.is_some()
                    || space.icon.is_some()
                    || space.search_engine.is_some()
                    || space
                        .profile
                        .is_some_and(|profile| profile != crate::spaces::DEFAULT_PROFILE)
            })
    }

    pub fn new(tabs: Vec<SessionTab>, active_tab: usize) -> Self {
        Self::new_with_sections(
            tabs.into_iter().map(Arc::new).collect(),
            active_tab,
            Vec::new(),
            Vec::new(),
        )
    }

    pub fn new_with_sections(
        tabs: Vec<Arc<SessionTab>>,
        active_tab: usize,
        favourites: Vec<usize>,
        pinned: Vec<usize>,
    ) -> Self {
        Self {
            version: SESSION_VERSION,
            active_tab: if tabs.is_empty() {
                0
            } else {
                active_tab.min(tabs.len() - 1)
            },
            tabs: Arc::new(tabs),
            favourites,
            pinned,
            split: None,
            parked_splits: Vec::new(),
            blank: false,
            folders: Vec::new(),
            identity: None,
            spaces: Vec::new(),
            active_space: None,
            favourite_profiles: Vec::new(),
            tab_profiles: BTreeMap::new(),
            launched: None,
        }
    }

    /// Records the window's spaces, `tab_space` naming each tab's by position, and
    /// `tab_profile` each tab's profile. A tab in its space's profile leaves that implicit.
    pub fn set_spaces(
        &mut self,
        spaces: &Spaces,
        active: SpaceId,
        tab_space: impl Fn(usize) -> Option<SpaceId>,
        tab_profile: impl Fn(usize) -> u64,
    ) {
        self.spaces = spaces
            .all()
            .iter()
            .map(|space| SessionSpace {
                id: space.id,
                name: space.name.clone(),
                color: space.color.clone(),
                icon: space.icon.clone(),
                search_engine: space.search_engine.clone(),
                profile: Some(space.profile),
                theme: space.theme.clone(),
                tabs: (0..self.tabs.len())
                    .filter(|&index| tab_space(index) == Some(space.id))
                    .collect(),
            })
            .collect();
        self.active_space = (active != spaces.first()).then_some(active);
        self.favourite_profiles = self.favourites.iter().map(|&i| tab_profile(i)).collect();
        self.identity = None;
        self.version = PROFILES_VERSION;
        self.tab_profiles = (0..self.tabs.len())
            .filter(|index| !self.favourites.contains(index))
            .map(|index| (index, tab_profile(index)))
            .filter(|&(index, profile)| self.space_profile_of(index) != profile)
            .collect();
    }

    /// The saved spaces, repaired, or one space of the identity's profile for a session from
    /// before spaces.
    pub fn saved_spaces(&self) -> Spaces {
        let owner = self.identity().profile;
        if self.spaces.is_empty() {
            return Spaces::starting_in(owner);
        }
        Spaces::from_saved(self.spaces.iter().map(|space| Space {
            id: space.id,
            name: space.name.clone(),
            color: space.color.clone(),
            icon: space.icon.clone(),
            search_engine: space.search_engine.clone(),
            profile: space.profile.unwrap_or(owner),
            theme: space.theme.clone(),
        }))
    }

    /// The space the saved tab at `index` belongs to in `spaces`: the first when none lists it.
    pub fn space_of(&self, index: usize, spaces: &Spaces) -> SpaceId {
        self.spaces
            .iter()
            .find(|space| space.tabs.contains(&index))
            .map(|space| space.id)
            .filter(|id| spaces.contains(*id))
            .unwrap_or_else(|| spaces.first())
    }

    /// The profile the saved tab at `index` browses with: a favourite's own, any other tab's
    /// own or else its space's.
    pub fn profile_of(&self, index: usize) -> u64 {
        if let Some(position) = self.favourites.iter().position(|&i| i == index) {
            return self
                .favourite_profiles
                .get(position)
                .copied()
                .unwrap_or(self.identity().profile);
        }
        self.tab_profiles
            .get(&index)
            .copied()
            .unwrap_or_else(|| self.space_profile_of(index))
    }

    /// The default profile of the space listing the saved tab at `index`, or of the first.
    fn space_profile_of(&self, index: usize) -> u64 {
        let owner = self.identity().profile;
        self.spaces
            .iter()
            .find(|space| space.tabs.contains(&index))
            .or(self.spaces.first())
            .and_then(|space| space.profile)
            .unwrap_or(owner)
    }

    /// Every profile the window browses with: its spaces', its favourites' and, before spaces,
    /// its identity's. Each appears once.
    pub fn profiles(&self) -> Vec<u64> {
        let owner = self.identity().profile;
        let mut profiles: Vec<u64> = self
            .spaces
            .iter()
            .map(|space| space.profile.unwrap_or(owner))
            .chain((0..self.tabs.len()).map(|index| self.profile_of(index)))
            .chain(self.spaces.is_empty().then_some(owner))
            .collect();
        profiles.sort_unstable();
        profiles.dedup();
        profiles
    }

    /// Whether any space, favourite or legacy identity names `profile`.
    pub fn uses_profile(&self, profile: u64) -> bool {
        self.spaces_of(profile).next().is_some()
            || (0..self.tabs.len()).any(|index| self.profile_of(index) == profile)
            || (self.spaces.is_empty() && self.identity().profile == profile)
    }

    /// The names of the saved spaces that browse with `profile`.
    pub fn spaces_of(&self, profile: u64) -> impl Iterator<Item = &str> {
        let owner = self.identity().profile;
        self.spaces
            .iter()
            .filter(move |space| space.profile.unwrap_or(owner) == profile)
            .map(|space| space.name.as_str())
    }

    /// Drops every tab that browses with `profile`, and the splits holding one. Spaces stay,
    /// with their default profiles.
    pub fn forget_profile(&mut self, profile: u64) {
        self.retain_tabs(|_, owner| owner != profile);
    }

    /// Filters by original index and owner, remapping every saved tab reference.
    pub fn retain_tabs(&mut self, retain: impl Fn(usize, u64) -> bool) {
        self.upgrade("");
        let keep: Vec<bool> = (0..self.tabs.len())
            .map(|index| retain(index, self.profile_of(index)))
            .collect();
        if keep.iter().all(|kept| *kept) {
            return;
        }
        self.launched = None;
        let mut position = vec![None; keep.len()];
        let mut tabs = Vec::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            if keep[index] {
                position[index] = Some(tabs.len());
                tabs.push(Arc::clone(tab));
            }
        }
        let map = |index: &usize| position.get(*index).copied().flatten();
        let mut kept_favourites = Vec::new();
        let mut kept_owners = Vec::new();
        for (index, owner) in self.favourites.iter().zip(&self.favourite_profiles) {
            if let Some(index) = map(index) {
                kept_favourites.push(index);
                kept_owners.push(*owner);
            }
        }
        self.favourites = kept_favourites;
        self.favourite_profiles = kept_owners;
        self.tab_profiles = self
            .tab_profiles
            .iter()
            .filter_map(|(index, owner)| Some((map(index)?, *owner)))
            .collect();
        self.pinned = self.pinned.iter().filter_map(map).collect();
        for space in &mut self.spaces {
            space.tabs = space.tabs.iter().filter_map(map).collect();
        }
        let remap_split = |split: &SessionSplit| {
            Some(SessionSplit {
                left: map(&split.left)?,
                right: map(&split.right)?,
                additional: split.additional.iter().map(map).collect::<Option<_>>()?,
                ..split.clone()
            })
        };
        self.split = self.split.as_ref().and_then(remap_split);
        self.parked_splits = self.parked_splits.iter().filter_map(remap_split).collect();
        for folder in &mut self.folders {
            folder.tabs = folder.tabs.iter().filter_map(map).collect();
        }
        self.active_tab = map(&self.active_tab).unwrap_or(0);
        self.tabs = Arc::new(tabs);
    }

    /// Whether the two windows differ at most in the active tab's address, title and icon,
    /// which the page itself changes as it loads and redirects. The launch link is ignored too.
    pub fn same_but_launch_page(&self, other: &Self) -> bool {
        let page_only = |session: &Self| {
            let mut session = session.clone();
            session.launched = None;
            let active = session.active_tab;
            if let Some(tab) = Arc::make_mut(&mut session.tabs).get_mut(active) {
                let tab = Arc::make_mut(tab);
                tab.url.clear();
                tab.title.clear();
                tab.favicon = None;
            }
            session
        };
        page_only(self) == page_only(other)
    }

    /// Gives every space whose default is `profile` the default profile instead.
    pub fn replace_space_profile(&mut self, profile: u64) {
        self.upgrade("");
        for space in &mut self.spaces {
            if space.profile == Some(profile) {
                space.profile = Some(crate::spaces::DEFAULT_PROFILE);
            }
        }
    }

    /// Rewrites a session from before version 7 as one: explicit spaces, each with the
    /// identity's profile, a profile for each favourite, and every other tab in a space. A
    /// session without spaces gets one, named `name` unless that is blank.
    pub fn upgrade(&mut self, name: &str) {
        if self.version >= PROFILES_VERSION {
            return;
        }
        let owner = self.identity().profile;
        if self.spaces.is_empty() {
            let name = if name.trim().is_empty() {
                Spaces::default().all()[0].name.clone()
            } else {
                name.trim().to_owned()
            };
            self.spaces.push(SessionSpace {
                id: SpaceId::FIRST,
                name,
                color: None,
                icon: None,
                search_engine: None,
                theme: None,
                profile: None,
                tabs: Vec::new(),
            });
        }
        let first = self.spaces[0].id;
        for index in 0..self.tabs.len() {
            if self.favourites.contains(&index) {
                for space in &mut self.spaces {
                    space.tabs.retain(|listed| *listed != index);
                }
                continue;
            }
            let listed = self
                .spaces
                .iter()
                .position(|space| space.tabs.contains(&index));
            for (position, space) in self.spaces.iter_mut().enumerate() {
                if Some(position) != listed {
                    space.tabs.retain(|other| *other != index);
                }
            }
            if listed.is_none()
                && let Some(space) = self.spaces.iter_mut().find(|space| space.id == first)
            {
                space.tabs.push(index);
            }
        }
        for space in &mut self.spaces {
            space.profile.get_or_insert(owner);
        }
        self.favourite_profiles = vec![owner; self.favourites.len()];
        self.identity = None;
        self.version = PROFILES_VERSION;
    }

    /// Adds `other`'s tabs, folders and splits to this window as extra spaces browsing with
    /// `profile`. A window from before spaces becomes one space named `name`. Its split waits
    /// parked, and this window's selection stays. Changes nothing and returns false when the
    /// spaces would pass [`MAX_SPACES`].
    pub fn absorb(&mut self, other: &Session, profile: u64, name: &str) -> bool {
        if self.spaces.len().max(1) + other.spaces.len().max(1) > MAX_SPACES {
            return false;
        }
        let mut other = other.clone();
        other.upgrade(name);
        self.upgrade("");
        let offset = self.tabs.len();
        let folder_offset = self.folders.len();
        let shift = |index: &usize| index + offset;
        let mut next = self
            .spaces
            .iter()
            .map(|space| space.id.raw())
            .max()
            .unwrap_or(0);
        let mut ids = Vec::new();
        for space in &other.spaces {
            next += 1;
            let id = SpaceId(next);
            ids.push((space.id, id));
            self.spaces.push(SessionSpace {
                id,
                profile: Some(profile),
                tabs: space.tabs.iter().map(shift).collect(),
                ..space.clone()
            });
        }
        let mapped = |space: SpaceId| {
            ids.iter()
                .find(|(old, _)| *old == space)
                .map(|(_, new)| *new)
        };
        let other_first = other.spaces[0].id;
        let mut tabs = (*self.tabs).clone();
        tabs.extend(other.tabs.iter().cloned());
        self.tabs = Arc::new(tabs);
        self.favourites.extend(other.favourites.iter().map(shift));
        self.favourite_profiles
            .extend(std::iter::repeat_n(profile, other.favourites.len()));
        self.pinned.extend(other.pinned.iter().map(shift));
        let shift_split = |split: &SessionSplit| SessionSplit {
            left: shift(&split.left),
            right: shift(&split.right),
            additional: split.additional.iter().map(shift).collect(),
            ..split.clone()
        };
        self.parked_splits.extend(
            other
                .split
                .iter()
                .chain(&other.parked_splits)
                .map(shift_split),
        );
        self.folders
            .extend(other.folders.iter().map(|folder| SessionFolder {
                tabs: folder.tabs.iter().map(shift).collect(),
                parent: folder.parent.map(|parent| parent + folder_offset),
                space: mapped(folder.space.unwrap_or(other_first)),
                ..folder.clone()
            }));
        true
    }

    /// Records who owns the tabs. The default identity is left implicit.
    pub fn set_identity(&mut self, identity: SessionIdentity) {
        self.identity = (identity != SessionIdentity::DEFAULT).then_some(identity);
    }

    /// Who owns the tabs; a session that never recorded one belongs to the default.
    pub fn identity(&self) -> SessionIdentity {
        self.identity.unwrap_or(SessionIdentity::DEFAULT)
    }

    pub fn section_at(&self, index: usize) -> TabSection {
        if self.favourites.contains(&index) {
            TabSection::Favourite
        } else if self.pinned.contains(&index) {
            TabSection::Pinned
        } else {
            TabSection::Regular
        }
    }

    pub fn is_supported(&self) -> bool {
        matches!(self.version, 1..=MAX_VERSION)
            && if self.version >= PROFILES_VERSION {
                self.has_valid_owners()
            } else {
                self.favourite_profiles.is_empty()
                    && self.tab_profiles.is_empty()
                    && self.spaces.iter().all(|space| space.profile.is_none())
            }
            && self
                .spaces
                .iter()
                .all(|space| space.tabs.iter().all(|index| *index < self.tabs.len()))
            && self
                .identity
                .is_none_or(|owner| owner.profile != 0 && owner.container != 0)
            && (self.tabs.is_empty() || self.active_tab < self.tabs.len())
            && self
                .split
                .iter()
                .chain(&self.parked_splits)
                .all(|split| split.is_valid(self.tabs.len()))
            && self.favourites.iter().all(|index| *index < self.tabs.len())
            && self.pinned.iter().all(|index| *index < self.tabs.len())
            && !self
                .favourites
                .iter()
                .any(|index| self.pinned.contains(index))
            && self.tabs.iter().all(|tab| {
                tab.favicon.as_deref().is_none_or(SessionFavicon::is_valid)
                    && tab.pinned_page.as_ref().is_none_or(|page| {
                        page.favicon.as_deref().is_none_or(SessionFavicon::is_valid)
                    })
            })
    }
}

impl Session {
    /// A version 7 session names a profile for every space and favourite, lists each favourite
    /// once and every other tab in exactly one space, names other tabs' own profiles only for
    /// tabs it has, and puts folders in its spaces. More spaces than a window holds would leave
    /// some tabs in the wrong space.
    fn has_valid_owners(&self) -> bool {
        let mut ids = Vec::new();
        let favourites_unique = self
            .favourites
            .iter()
            .enumerate()
            .all(|(at, index)| !self.favourites[..at].contains(index));
        let spaces_valid = favourites_unique
            && (1..=MAX_SPACES).contains(&self.spaces.len())
            && self.identity.is_none()
            && self.spaces.iter().all(|space| {
                let unique = space.id.raw() != 0 && !ids.contains(&space.id);
                ids.push(space.id);
                unique && space.profile.is_some_and(|profile| profile != 0)
            });
        if !spaces_valid
            || self.favourite_profiles.len() != self.favourites.len()
            || self.favourite_profiles.contains(&0)
            || self.tab_profiles.iter().any(|(index, profile)| {
                *profile == 0 || *index >= self.tabs.len() || self.favourites.contains(index)
            })
        {
            return false;
        }
        let memberships_valid = (0..self.tabs.len()).all(|index| {
            let listed = self
                .spaces
                .iter()
                .filter(|space| space.tabs.contains(&index))
                .count();
            listed == usize::from(!self.favourites.contains(&index))
        });
        let first = self.spaces[0].id;
        let folders_valid = self.folders.iter().all(|folder| {
            let space = folder.space.unwrap_or(first);
            self.spaces.iter().any(|saved| saved.id == space)
        });
        memberships_valid && folders_valid
    }
}

impl SessionSplit {
    /// Rebuilds a saved split from the tabs `restored` by session index, dropping missing ones.
    pub fn restore(&self, restored: &[Option<TabId>]) -> Option<Split> {
        let mut panes = [None; MAX_PANES];
        let indices = [self.left, self.right]
            .into_iter()
            .chain(self.additional.iter().copied());
        for (pane, index) in panes.iter_mut().zip(indices) {
            *pane = restored.get(index).copied().flatten();
        }
        let mut split = self.layout()?;
        split.panes = panes;
        split.compacted(None)
    }

    fn layout(&self) -> Option<Split> {
        let rows = (!self.rows.is_empty()).then(|| {
            let mut rows = [0; MAX_PANES];
            let lengths = self.rows.iter().enumerate();
            let numbers = lengths.flat_map(|(row, length)| std::iter::repeat_n(row, *length));
            for (pane, row) in rows.iter_mut().zip(numbers) {
                *pane = u8::try_from(row).unwrap_or(u8::MAX);
            }
            rows
        });
        let mut split = Split {
            panes: [None; MAX_PANES],
            pane_count: (self.additional.len() + 2).min(MAX_PANES),
            dividers: [0.0; MAX_PANES],
            rows,
        };
        if let Some(ratio) = self.ratio {
            if ratio > 10_000 || !self.dividers.is_empty() {
                return None;
            }
            split.apply_ratio(f32::from(ratio) / 10_000.0);
        } else if !self.dividers.is_empty() {
            if self.dividers.len() != split.pane_count {
                return None;
            }
            for (divider, saved) in split.dividers.iter_mut().zip(&self.dividers) {
                *divider = f32::from(*saved) / 10_000.0;
            }
            if !split.valid_dividers() {
                return None;
            }
        }
        Some(split)
    }

    pub fn capture(split: &Split, index: impl Fn(TabId) -> Option<usize>) -> Option<Self> {
        let mut indices = split.tabs().filter_map(index);
        let left = indices.next()?;
        let right = indices.next()?;
        let additional: Vec<_> = indices.collect();
        let split = split.compacted(None)?;
        let complete = split.pane_count == additional.len() + 2;
        let rows = if complete && split.rows.is_some() {
            split.row_ranges().iter().map(|range| range.len()).collect()
        } else {
            Vec::new()
        };
        let dividers = if complete && !split.is_even() {
            split.dividers[..split.pane_count]
                .iter()
                .map(|share| (share * 10_000.0).round() as u16)
                .collect()
        } else {
            Vec::new()
        };
        Some(Self {
            left,
            right,
            additional,
            ratio: None,
            dividers,
            rows,
        })
    }

    fn is_valid(&self, tabs: usize) -> bool {
        self.left < tabs
            && self.right < tabs
            && self.left != self.right
            && self.additional.iter().all(|index| *index < tabs)
            && !self.additional.contains(&self.left)
            && !self.additional.contains(&self.right)
            && (self.rows.is_empty()
                || (!self.rows.contains(&0)
                    && self
                        .rows
                        .iter()
                        .try_fold(0usize, |sum, row| sum.checked_add(*row))
                        == Some(self.additional.len() + 2)))
            && self.layout().is_some()
    }
}

impl SessionFavicon {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self {
            width,
            height,
            rgba: rgba.into(),
        }
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    pub fn shared_rgba(&self) -> Arc<[u8]> {
        self.rgba.clone()
    }

    fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && usize::try_from(self.width)
                .ok()
                .and_then(|width| {
                    usize::try_from(self.height)
                        .ok()
                        .and_then(|height| width.checked_mul(height))
                })
                .and_then(|pixels| pixels.checked_mul(4))
                == Some(self.rgba.len())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionCollection<T> {
    format: u8,
    #[serde(default = "restore_sessions_by_default")]
    restore_on_launch: bool,
    windows: T,
}

fn is_showing_a_tab(blank: &bool) -> bool {
    !blank
}

fn restore_sessions_by_default() -> bool {
    true
}

/// A session file as read.
pub struct SavedWindows {
    pub windows: Vec<Session>,
    pub restore_on_launch: bool,
    /// Whether the file already holds the windows of every profile, so their own session files
    /// are no longer read.
    pub merged: bool,
}

/// Reads a session file, including ones that do not reopen at launch.
pub fn read(bytes: &[u8]) -> io::Result<SavedWindows> {
    let invalid = |error: serde_json::Error| io::Error::new(io::ErrorKind::InvalidData, error);
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(invalid)?;
    let saved = if value.get("windows").is_some() {
        let collection: SessionCollection<Vec<Session>> =
            serde_json::from_value(value).map_err(invalid)?;
        if !matches!(
            collection.format,
            LEGACY_COLLECTION_FORMAT | COLLECTION_FORMAT
        ) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unsupported session collection format {}",
                    collection.format
                ),
            ));
        }
        SavedWindows {
            windows: collection.windows,
            restore_on_launch: collection.restore_on_launch,
            merged: collection.format == COLLECTION_FORMAT,
        }
    } else {
        // Version 1 through 5 single-window files remain valid and migrate on their next save.
        SavedWindows {
            windows: vec![serde_json::from_value(value).map_err(invalid)?],
            restore_on_launch: true,
            merged: false,
        }
    };
    if let Some(unsupported) = saved.windows.iter().find(|session| !session.is_supported()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported session version {}", unsupported.version),
        ));
    }
    Ok(saved)
}

/// The windows a session file reopens at launch, if any.
pub fn decode(bytes: &[u8]) -> io::Result<Option<Vec<Session>>> {
    let saved = read(bytes)?;
    Ok((saved.restore_on_launch && !saved.windows.is_empty()).then_some(saved.windows))
}

pub fn encode(sessions: &[Session], restore_on_launch: bool) -> io::Result<Vec<u8>> {
    let collection = SessionCollection {
        format: COLLECTION_FORMAT,
        restore_on_launch,
        windows: sessions,
    };
    serde_json::to_vec(&collection)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_round_trip_and_old_sessions_read_as_the_first() {
        let tab = |url: &str| SessionTab {
            url: url.into(),
            title: String::new(),
            favicon: None,
            pinned_page: None,
            custom_title: None,
        };
        let mut spaces = Spaces::default();
        let work = spaces.create("Work", Some("blue".into()), None, 3).unwrap();
        let mut session = Session::new(vec![tab("a"), tab("b")], 0);
        session.set_spaces(
            &spaces,
            work,
            |index| Some(if index == 1 { work } else { spaces.first() }),
            |index| if index == 1 { 3 } else { 1 },
        );
        let bytes = encode(&[session], true).unwrap();
        let loaded = decode(&bytes).unwrap().unwrap().remove(0);
        let saved = loaded.saved_spaces();
        assert_eq!(saved, spaces);
        assert_eq!(loaded.active_space, Some(work));
        assert_eq!(loaded.space_of(1, &saved), work);
        assert_eq!(loaded.space_of(0, &saved), saved.first());
        assert_eq!(loaded.profile_of(1), 3);
        assert_eq!(loaded.profile_of(0), 1);

        let legacy = Session::new(vec![tab("a")], 0);
        assert!(legacy.spaces.is_empty());
        assert_eq!(legacy.saved_spaces(), Spaces::default());
        assert_eq!(legacy.space_of(0, &saved), saved.first());
    }

    fn blank_tab() -> SessionTab {
        SessionTab {
            url: "https://a.example/".into(),
            title: String::new(),
            favicon: None,
            pinned_page: None,
            custom_title: None,
        }
    }

    /// A version 7 session of `tabs` blank tabs, all in the first space.
    fn v7(tabs: usize, spaces: &Spaces) -> Session {
        let mut session = Session::new(vec![blank_tab(); tabs], 0);
        let first = spaces.first();
        session.set_spaces(spaces, first, |_| Some(first), |_| 1);
        assert!(session.is_supported());
        session
    }

    #[test]
    fn a_profile_session_with_more_spaces_than_a_window_holds_is_rejected() {
        let mut session = v7(1, &Spaces::default());
        for id in 2..=MAX_SPACES as u64 + 1 {
            let mut space = session.spaces[0].clone();
            space.id = SpaceId(id);
            space.tabs.clear();
            session.spaces.push(space);
        }
        assert!(!session.is_supported());
        session.spaces.pop();
        assert!(session.is_supported());
    }

    #[test]
    fn a_tab_listed_twice_as_a_favourite_is_rejected() {
        let mut session = v7(1, &Spaces::default());
        session.spaces[0].tabs.clear();
        session.favourites = vec![0, 0];
        session.favourite_profiles = vec![1, 2];
        assert!(!session.is_supported());
    }

    #[test]
    fn an_empty_window_keeps_a_space_the_user_set_up() {
        let untouched = v7(0, &Spaces::default());
        assert!(untouched.is_empty());
        assert!(!untouched.has_restorable_tabs());

        let mut spaces = Spaces::starting_in(3);
        spaces.rename(spaces.first(), "Work");
        let work = v7(0, &spaces);
        assert!(!work.is_empty());
        assert!(work.has_restorable_tabs());
    }

    fn v6(tabs: &str, extra: &str) -> Session {
        let json = format!(r#"{{"version":6,"tabs":[{tabs}],"active_tab":0{extra}}}"#);
        decode(json.as_bytes()).unwrap().unwrap().remove(0)
    }

    fn page(url: &str) -> String {
        format!(r#"{{"url":"{url}","title":""}}"#)
    }

    #[test]
    fn a_secondary_profile_folds_in_as_extra_spaces_with_its_organisation() {
        let mut main = v6(
            &[page("a"), page("b")].join(","),
            r#","favourites":[0],"spaces":[{"id":1,"name":"Home"},{"id":4,"name":"Work","tabs":[1]}]"#,
        );
        let work = v6(
            &[page("w1"), page("w2"), page("w3"), page("fav")].join(","),
            r#","identity":{"profile":2,"container":1},"favourites":[3],"pinned":[0],
            "split":{"left":1,"right":2},
            "folders":[{"name":"F","tabs":[1]},{"name":"G","tabs":[2],"parent":0}]"#,
        );
        assert!(main.absorb(&work, 2, "Work profile"));
        let bytes = encode(std::slice::from_ref(&main), true).unwrap();
        let saved = read(&bytes).unwrap();
        assert!(saved.merged);
        let main = &saved.windows[0];

        let names: Vec<_> = main
            .spaces
            .iter()
            .map(|s| (s.id.raw(), s.name.as_str()))
            .collect();
        assert_eq!(names, [(1, "Home"), (4, "Work"), (5, "Work profile")]);
        assert_eq!(main.spaces_of(2).collect::<Vec<_>>(), ["Work profile"]);
        assert_eq!(
            main.spaces[0].tabs,
            [] as [usize; 0],
            "favourites leave the spaces"
        );
        assert_eq!(main.spaces[2].tabs, [2, 3, 4]);
        assert_eq!(
            (0..6).map(|i| main.profile_of(i)).collect::<Vec<_>>(),
            [1, 1, 2, 2, 2, 2]
        );
        assert_eq!(main.favourites, [0, 5]);
        assert_eq!(main.pinned, [2]);
        assert!(main.split.is_none(), "this window's selection stays");
        assert_eq!(
            (main.parked_splits[0].left, main.parked_splits[0].right),
            (3, 4)
        );
        assert_eq!(main.folders[0].tabs, [3]);
        assert_eq!(main.folders[1].parent, Some(0));
        assert!(
            main.folders
                .iter()
                .all(|f| f.space == Some(main.spaces[2].id))
        );
    }

    #[test]
    fn folding_past_the_space_limit_changes_nothing() {
        let spaces: Vec<_> = (1..=MAX_SPACES)
            .map(|id| format!(r#"{{"id":{id},"name":"S{id}"}}"#))
            .collect();
        let mut full = v6("", &format!(r#","spaces":[{}]"#, spaces.join(",")));
        let before = full.clone();
        assert!(!full.absorb(&v6(&page("x"), ""), 2, "Other"));
        assert_eq!(full, before);
    }

    #[test]
    fn version_7_sessions_with_missing_or_misplaced_owners_are_rejected() {
        let tabs = [page("a"), page("b")].join(",");
        let valid = r#""spaces":[{"id":1,"name":"A","profile":1,"tabs":[0]},{"id":2,"name":"B","profile":2,"tabs":[1]}]"#;
        let session =
            |rest: &str| format!(r#"{{"version":7,"tabs":[{tabs}],"active_tab":0,{rest}}}"#);
        assert!(decode(session(valid).as_bytes()).is_ok());
        for rest in [
            r#""spaces":[{"id":1,"name":"A","tabs":[0,1]}]"#,
            r#""spaces":[{"id":1,"name":"A","profile":0,"tabs":[0,1]}]"#,
            r#""spaces":[{"id":1,"name":"A","profile":1,"tabs":[0]}]"#,
            r#""spaces":[{"id":1,"name":"A","profile":1,"tabs":[0,1]},{"id":1,"name":"B","profile":2}]"#,
            r#""spaces":[{"id":1,"name":"A","profile":1,"tabs":[0,1]}],"favourites":[1]"#,
            r#""spaces":[{"id":1,"name":"A","profile":1,"tabs":[0]}],"favourites":[1],"favourite_profiles":[1,2]"#,
            r#""spaces":[{"id":1,"name":"A","profile":1,"tabs":[0,1]}],"identity":{"profile":2,"container":1}"#,
            r#""spaces":[{"id":1,"name":"A","profile":1,"tabs":[0,1]}],"tab_profiles":{"2":2}"#,
            r#""spaces":[{"id":1,"name":"A","profile":1,"tabs":[0,1]}],"tab_profiles":{"1":0}"#,
            r#""spaces":[{"id":1,"name":"A","profile":1,"tabs":[0]}],"favourites":[1],"favourite_profiles":[2],"tab_profiles":{"1":2}"#,
        ] {
            assert!(decode(session(rest).as_bytes()).is_err(), "{rest}");
        }
        for rest in [
            r#""folders":[{"name":"F","tabs":[0,1]}]"#,
            r#""split":{"left":0,"right":1}"#,
            r#""tab_profiles":{"0":2}"#,
        ] {
            let mixed = session(&format!("{valid},{rest}"));
            assert!(decode(mixed.as_bytes()).is_ok(), "{rest}");
        }
        for older in [
            r#"{"version":6,"tabs":[],"active_tab":0,"spaces":[{"id":1,"name":"A","profile":2}]}"#,
            r#"{"version":6,"tabs":[{"url":"a","title":""}],"active_tab":0,"tab_profiles":{"0":2}}"#,
        ] {
            assert!(decode(older.as_bytes()).is_err(), "profiles need version 7");
        }
    }

    #[test]
    fn each_tab_keeps_its_own_profile_and_one_in_its_space_profile_stays_implicit() {
        let mut spaces = Spaces::default();
        let work = spaces.create("Work", None, None, 3).unwrap();
        let mut session = Session::new(vec![blank_tab(); 4], 0);
        session.favourites = vec![3];
        let space = [spaces.first(), spaces.first(), work];
        let owner = [1, 3, 3, 2];
        session.set_spaces(
            &spaces,
            work,
            |index| (index < 3).then(|| space[index]),
            |index| owner[index],
        );
        let bytes = encode(&[session], true).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.contains(r#""tab_profiles":{"1":3}"#), "{text}");
        let loaded = decode(&bytes).unwrap().unwrap().remove(0);
        assert_eq!(
            (0..4).map(|i| loaded.profile_of(i)).collect::<Vec<_>>(),
            owner
        );
        assert_eq!(loaded.profiles(), [1, 2, 3]);
    }

    #[test]
    fn a_session_from_before_profiles_reads_every_tab_as_its_identity() {
        let v5 = format!(
            r#"{{"version":5,"tabs":[{},{}],"active_tab":0,"favourites":[1],
            "identity":{{"profile":2,"container":1}},"spaces":[{{"id":1,"name":"Home"}}]}}"#,
            page("a"),
            page("fav")
        );
        let session = decode(v5.as_bytes()).unwrap().unwrap().remove(0);
        assert_eq!((session.profile_of(0), session.profile_of(1)), (2, 2));
        assert_eq!(session.profiles(), [2]);
        assert_eq!(session.saved_spaces().all()[0].profile, 2);
    }

    #[test]
    fn forgetting_a_profile_drops_its_tabs_and_keeps_the_spaces() {
        let mut main = v6(
            &[page("a"), page("b")].join(","),
            r#","spaces":[{"id":1,"name":"Home"}],"folders":[{"name":"F","tabs":[1]}]"#,
        );
        let other = v6(
            &[page("secret"), page("fav")].join(","),
            r#","favourites":[1],"folders":[{"name":"S","tabs":[0]}]"#,
        );
        assert!(main.absorb(&other, 2, "Other"));
        main.tab_profiles.insert(1, 2);
        main.active_space = Some(main.spaces[1].id);
        main.forget_profile(2);
        assert_eq!(
            main.tabs.iter().map(|t| t.url.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
        assert_eq!(main.spaces.len(), 2);
        assert_eq!(main.active_space, Some(main.spaces[1].id));
        assert!(main.favourites.is_empty() && main.tab_profiles.is_empty());
        assert_eq!(main.folders.len(), 2);
        assert!(main.folders.iter().all(|folder| folder.tabs.is_empty()));
        assert!(main.is_supported());
        assert!(main.uses_profile(2), "the space keeps its default");
        main.replace_space_profile(2);
        assert!(!main.uses_profile(2) && main.is_supported());
    }

    #[test]
    fn files_before_the_merged_collection_are_not_merged() {
        let legacy = format!(
            r#"{{"format":1,"windows":[{{"version":5,"tabs":[{}],"active_tab":0}}]}}"#,
            page("a")
        );
        assert!(!read(legacy.as_bytes()).unwrap().merged);
        let single = format!(r#"{{"version":5,"tabs":[{}],"active_tab":0}}"#, page("a"));
        assert!(!read(single.as_bytes()).unwrap().merged);
    }

    #[test]
    fn a_spaces_theme_survives_a_save_even_for_a_single_space() {
        let mut spaces = Spaces::default();
        assert!(spaces.set_theme(spaces.first(), Some("midnight".into())));
        let mut session = Session::new(Vec::new(), 0);
        session.set_spaces(&spaces, spaces.first(), |_| None, |_| 1);
        let bytes = encode(&[session], true).unwrap();
        let loaded = decode(&bytes).unwrap().unwrap().remove(0);
        assert_eq!(
            loaded.saved_spaces().all()[0].theme.as_deref(),
            Some("midnight")
        );
        // A saved session from before themes still reads.
        let old = br#"{"version":6,"tabs":[],"active_tab":0,"spaces":[{"id":1,"name":"A"}]}"#;
        assert_eq!(
            decode(old).unwrap().unwrap()[0].saved_spaces().all()[0].theme,
            None
        );
    }

    #[test]
    fn a_session_naming_a_tab_out_of_range_is_unsupported() {
        let json =
            r#"{"version":6,"tabs":[],"active_tab":0,"spaces":[{"id":1,"name":"A","tabs":[3]}]}"#;
        assert!(decode(json.as_bytes()).is_err());
    }

    #[test]
    fn folder_style_reads_unknown_or_missing_values_as_unset_and_keeps_the_folders() {
        let folders = |styles: &str| {
            let text = format!(r#"{{"version":5,"tabs":[],"active_tab":0,"folders":[{styles}]}}"#);
            let windows = decode(text.as_bytes()).unwrap().unwrap();
            windows[0]
                .folders
                .iter()
                .map(|folder| (folder.icon, folder.color))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            folders(
                r##"{"name":"A","tabs":[],"icon":"code","color":"teal"},
                {"name":"B","tabs":[]},
                {"name":"C","tabs":[],"icon":"rocket","color":"#ff0000"},
                {"name":"D","tabs":[],"icon":7,"color":null}"##
            ),
            [
                (Some(FolderIcon::Code), Some(FolderColor::Teal)),
                (None, None),
                (None, None),
                (None, None),
            ]
        );
    }

    #[test]
    fn the_default_identity_is_implicit_and_others_round_trip() {
        let mut session = Session::new(Vec::new(), 0);
        session.set_identity(SessionIdentity::DEFAULT);
        let json = serde_json::to_string(&session).unwrap();
        assert!(
            !json.contains("identity"),
            "default files stay unchanged: {json}"
        );
        assert_eq!(session.identity(), SessionIdentity::DEFAULT);

        let other = SessionIdentity {
            profile: 3,
            container: 2,
        };
        session.set_identity(other);
        let bytes = encode(&[session], true).unwrap();
        let loaded = decode(&bytes).unwrap().unwrap();
        assert_eq!(loaded[0].identity(), other);
        assert!(
            !String::from_utf8(bytes).unwrap().contains("native"),
            "runtime handles are never saved"
        );
    }

    #[test]
    fn folder_style_round_trips_and_unset_style_is_not_written() {
        let mut session = Session::new(Vec::new(), 0);
        let folder = |icon, color| SessionFolder {
            name: "F".into(),
            collapsed: false,
            tabs: Vec::new(),
            parent: None,
            pinned: Some(true),
            slot: None,
            space: None,
            icon,
            color,
        };
        session.folders = vec![
            folder(Some(FolderIcon::Home), Some(FolderColor::Pink)),
            folder(Some(FolderIcon::Game), None),
            folder(None, None),
        ];
        let bytes = encode(std::slice::from_ref(&session), true).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert_eq!(text.matches("\"icon\"").count(), 2);
        assert_eq!(text.matches("\"color\"").count(), 1);
        assert_eq!(decode(&bytes).unwrap().unwrap(), [session]);
    }

    #[test]
    fn zero_identities_are_rejected() {
        for owner in [
            r#"{"profile":0,"container":1}"#,
            r#"{"profile":1,"container":0}"#,
        ] {
            let json = format!(r#"{{"version":5,"tabs":[],"active_tab":0,"identity":{owner}}}"#);
            assert!(decode(json.as_bytes()).is_err(), "{owner}");
        }
    }

    #[test]
    fn legacy_session_preserves_indices_and_defers_persistent_tabs() {
        let legacy = br#"{"version":1,"tabs":[{"url":"about:blank","title":""},{"url":"https://example.org","title":"Example"}],"active_tab":1,"favourites":[1]}"#;
        let windows = decode(legacy).unwrap().unwrap();
        let session = &windows[0];
        for (mode, expected) in [(Restore::Persistent, true), (Restore::All, false)] {
            let id = TabId::from_raw(7);
            let restored = session.restore_tabs(mode, |_, tab, deferred, section| {
                if tab.url == "about:blank" {
                    // The blank page is a regular tab, which a persistent restore never opens.
                    assert_eq!(section, TabSection::Regular);
                    return None;
                }
                assert_eq!(section, TabSection::Favourite);
                assert_eq!(deferred, expected);
                Some(id)
            });
            assert_eq!(restored, [None, Some(id)]);
        }
        assert!(decode(&encode(&windows, false).unwrap()).unwrap().is_none());
        assert_eq!(
            decode(&encode(&windows, true).unwrap()).unwrap().unwrap(),
            windows
        );
    }

    #[test]
    fn split_restore_drops_missing_pages_without_shifting_other_indices() {
        let ids = [1, 2, 3].map(TabId::from_raw);
        let split = Split::of(&ids, 0.625).unwrap();
        let saved =
            SessionSplit::capture(&split, |id| ids.iter().position(|&tab| tab == id)).unwrap();
        let restored = saved.restore(&[Some(ids[0]), None, Some(ids[2])]).unwrap();
        assert_eq!(restored.tabs().collect::<Vec<_>>(), [ids[0], ids[2]]);
        assert!(restored.is_even());
    }

    #[test]
    fn old_split_ratio_restores_the_first_pane_and_shares_the_rest() {
        let saved: SessionSplit = serde_json::from_str(
            r#"{"left":0,"right":1,"additional":[2],"rows":[3],"ratio":6000}"#,
        )
        .unwrap();
        assert!(saved.is_valid(3));
        let split = saved
            .restore(&[1, 2, 3].map(|n| Some(TabId::from_raw(n))))
            .unwrap();
        assert_eq!(
            [0, 1, 2].map(|i| split.pane_rect([0.0, 0.0, 916.0, 400.0], i)[2]),
            [390.0, 255.0, 255.0]
        );
    }

    #[test]
    fn split_boundaries_round_trip_and_cannot_cross() {
        let ids = [1, 2, 3].map(TabId::from_raw);
        let mut split = Split::of(&ids, 0.5).unwrap();
        split.rows = Some([0; MAX_PANES]);
        split.resize(1016.0, 0, 300.0);
        split.resize(1016.0, 1, 750.0);
        let saved =
            SessionSplit::capture(&split, |id| ids.iter().position(|tab| *tab == id)).unwrap();
        let mut saved: SessionSplit =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert!(saved.is_valid(3));
        assert!(saved.restore(&ids.map(Some)) == Some(split));
        saved.dividers.swap(0, 1);
        assert!(!saved.is_valid(3));
        assert!(saved.restore(&ids.map(Some)).is_none());
    }

    #[test]
    fn row_counts_that_overflow_are_invalid() {
        // Wrapped, these rows would sum to the two panes the split holds.
        let split = SessionSplit {
            left: 0,
            right: 1,
            additional: Vec::new(),
            ratio: Some(5_000),
            dividers: Vec::new(),
            rows: vec![usize::MAX, 3],
        };
        assert!(!split.is_valid(2));
    }
}
