// SPDX-License-Identifier: GPL-3.0-only

//! The browser's state: what it owns, and how it starts.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::{folders, input_routing, peek, spaces::SpaceMemory, split};
use crate::engine::Engine;
use crate::tab::{Tab, TabId};
use elaris_core::context::ProfileId;
use elaris_core::downloads::DownloadList;
use elaris_core::profiles::ProfileLease;
use elaris_session::spaces::{SpaceId, Spaces};

/// What one poll found.
#[derive(Default)]
pub(crate) struct Polled {
    /// Some tab's state changed, so the interface needs building again.
    pub(crate) changed: bool,
    /// The profiles whose download lists changed, so their kept history may need saving.
    pub(crate) downloads_changed: Vec<ProfileId>,
    /// File names of downloads that started in this poll.
    pub(crate) started_downloads: Vec<String>,
    /// Permission choices pages asked to keep, with the profile whose page asked.
    pub(crate) permission_choices: Vec<(
        ProfileId,
        String,
        elaris_core::permissions::PermissionKind,
        elaris_core::permissions::PermissionState,
    )>,
    pub(crate) clipboard: Option<String>,
    /// An image a page menu's Copy Image asked for.
    pub(crate) clipboard_image: Option<elaris::engine_api::Favicon>,
    pub(crate) close_decisions: Vec<(TabId, bool)>,
    pub(crate) form_pickers: Vec<(TabId, Option<(u64, elaris::engine_api::FormPicker)>)>,
    pub(crate) menu: Option<(TabId, elaris::engine_api::PageMenu)>,
    /// A visible tab showed a frame since the last poll, so it is likely animating.
    pub(crate) animating: bool,
    /// New preview handles. Pixel updates to existing handles wake Rune directly.
    pub(crate) thumbnails_ready: Vec<TabId>,
    /// URLs Ladybird confirmed as committed, with the profile the page browsed with and the
    /// title currently known for each tab. The tab may have closed in the same poll.
    pub(crate) committed: Vec<(TabId, elaris_core::context::ProfileId, String, String)>,
    /// Titles reported for a tab's last committed URL, with the profile whose history holds it.
    pub(crate) titles: Vec<(elaris_core::context::ProfileId, String, String)>,
    /// Asynchronously returned webpage selections requested by the open find bar.
    pub(crate) find_selections: Vec<(TabId, u64, String)>,
    /// The engine could not apply the selected download directory.
    pub(crate) download_directory_error: Option<String>,
    /// Custom content-blocker list snapshots returned for this window.
    pub(crate) content_blocker_lists: Vec<crate::engine::CustomContentBlockerListsUpdate>,
    /// User rules rejected by Ladybird's parser.
    pub(crate) content_blocker_rules_errors: Vec<String>,
    /// Links opened in new tabs without switching to them.
    pub(crate) background_tabs: Vec<TabId>,
    /// Popups pages opened, as (opener, request, activate), for the app to give a window.
    pub(crate) popups: Vec<(TabId, u64, bool)>,
    /// What pages loaded in hidden views reported.
    pub(crate) fetched: Vec<super::Fetched>,
    /// Tabs that fell asleep, for Memory Saver to count the memory they freed.
    pub(crate) slept: Vec<TabId>,
    /// Whether a screenshot this window asked for was saved, or failed, and listed.
    pub(crate) screenshot_saved: bool,
    /// The engine's processes, for the Task Manager in this tab.
    pub(crate) processes: Option<(TabId, Result<Vec<elaris_core::processes::Process>, String>)>,
    /// Why a process the Task Manager in this tab asked to end could not be ended.
    pub(crate) processes_error: Option<(TabId, String)>,
    /// Pages whose process crashed or ran out of memory in this poll.
    pub(crate) crashed: Vec<(TabId, elaris::engine_api::Crash)>,
    /// The engine failed and was started again, so this window's tabs open again.
    pub(crate) engine_restarted: bool,
    /// The engine failed and stays down, with the reason.
    pub(crate) engine_failed: Option<String>,
}

pub(crate) struct Browser {
    /// In the order the sidebar shows them.
    pub(super) tabs: Vec<Tab>,
    /// Bumped whenever the tabs change in a way the omnibox suggestions read: the list itself,
    /// or a tab's url, title or section. Lets the suggestion cache reuse its result across
    /// frames that change nothing.
    pub(super) tabs_revision: u64,
    pub(super) tab_membership_revision: u64,
    /// The active tab in this window.
    pub(crate) selection: elaris_session::tabs::Selection,
    /// Opens every page in the shared private session.
    pub(crate) private: bool,
    /// An assistive client reads this window, so pages report their accessibility trees.
    pub(super) accessibility: bool,
    /// The page trees last handed to Rune, to forget those of closed tabs.
    pub(super) accessibility_trees: std::collections::HashSet<elaris_ui::accesskit::TreeId>,
    pub(crate) peek: Option<peek::PeekState>,
    pub(super) peek_origin: Option<(TabId, [f32; 2])>,
    pub(super) promoted_visit: Option<(TabId, elaris_core::context::ProfileId, String, String)>,
    pub(crate) split: Option<split::Split>,
    /// Splits put away while another page is on screen. Each comes back when one of its tabs is
    /// shown again. A tab is in at most one of these and `split`.
    pub(crate) parked_splits: Vec<split::Split>,
    /// The window's tab folders in sidebar order, empty ones included.
    pub(super) folders: Vec<folders::Folder>,
    /// The pinned and regular sections' root entries; see [`folders`].
    pub(super) folder_roots: [Vec<folders::Node>; 2],
    /// The window's spaces. Private windows keep only the default one.
    pub(super) spaces: Spaces,
    /// The space on screen. `folder_roots` and the sidebar's tabs are this space's.
    pub(super) active_space: SpaceId,
    /// The roots of every other space, which swap with `folder_roots` when one comes on screen.
    pub(super) parked_roots: std::collections::HashMap<SpaceId, [Vec<folders::Node>; 2]>,
    /// What each space remembers while another is on screen.
    pub(super) space_memory: std::collections::HashMap<SpaceId, SpaceMemory>,
    /// Spaces in the order they were last left, most recent last.
    pub(super) visited_spaces: Vec<SpaceId>,
    /// A tab coming on screen inside a closed regular folder opens it instead of peeking out,
    /// as the horizontal tab strip shows no tab outside its closed folder.
    pub(super) open_folders_on_peek: bool,
    /// Splits after and before Add Pane, so cancellation restores the original layout.
    pub(crate) added_pane: Option<(split::Split, split::Split)>,
    pub(crate) split_view_limit: usize,
    /// The window's current page shape and chrome can cover the edges of a hosted surface.
    pub(super) hosted_pages_allowed: bool,
    /// Each profile's page zoom, which its own tabs use wherever they are.
    pub(super) zoom: HashMap<ProfileId, Zoom>,
    /// The current Ladybird page/video pacing hint, updated from known per-frame display rates.
    pub(super) display: elaris::engine_api::DisplayMetadata,
    /// The tab whose zoom changed since the window last polled.
    pub(super) zoom_changed: Option<TabId>,
    pub(super) input: input_routing::Held,
    /// The active space's profile's handle. None until the app connects one, and in a build
    /// without an engine.
    pub(super) engine: Option<Engine>,
    /// A handle for each profile in `profiles`, once connected. A tab's commands go through its
    /// own profile's, which the engine requires.
    pub(super) engines: std::collections::HashMap<ProfileId, Engine>,
    /// The profiles this window's spaces may use, with the lease that keeps each one's native
    /// session open.
    pub(super) profiles: Vec<(ProfileId, Option<Arc<ProfileLease>>)>,
    /// Why there is no engine, which every tab shows.
    pub(super) engine_error: Option<String>,
    /// How many engine restarts this browser has reopened its tabs after.
    pub(super) engine_restarts: u64,
    pub(super) engine_failure_revision: u64,
    /// Downloads belong to the browser process, not to the tab that requested them.
    pub(super) downloads: Arc<Mutex<DownloadList>>,
    /// Each profile's download list, for transfers its pages start in spaces off screen.
    pub(super) profile_downloads: std::collections::HashMap<ProfileId, Arc<Mutex<DownloadList>>>,
    /// The profile whose list `downloads` is, whose handle acts on its rows.
    pub(super) downloads_owner: ProfileId,
    /// Screenshots asked for and not yet saved: the page's profile and address at the time,
    /// which the saved file is listed under even if the page closes first.
    pub(super) screenshot_requests: std::collections::HashMap<TabId, (ProfileId, String)>,
    pub(super) download_revision: (bool, u64),
    pub(super) window: Window,
    /// Development timing: the last poll.
    pub(super) last_poll: Option<Instant>,
    /// Changes to the fields saved in a browser session.
    pub(super) session_revision: u64,
    /// Pages loading in hidden views for their title and icon.
    pub(super) fetches: Vec<super::fetch::Fetch>,
}

/// Display state and the available area for all visible panes.
pub(super) struct Window {
    /// The display scale, as the view last saw it.
    pub(super) scale: Cell<f32>,
    /// Whether the interface is dark, as the view last drew it, and what the engine was told.
    /// Unknown until the view first builds, and nothing is sent until then.
    pub(super) dark: Cell<Option<bool>>,
    pub(super) applied_dark: Cell<Option<bool>>,
    /// The page selection colours the engine was last told, light then dark.
    pub(super) applied_selection: Cell<Option<[u32; 2]>>,
    /// The viewport's size in points, from layout.
    pub(super) viewport: [f32; 2],
    /// Whether the window, and the viewport within it, have focus.
    pub(super) focused: bool,
    pub(super) viewport_focused: bool,
    /// The native window is off-screen or the app has explicitly put it to rest.
    pub(super) suspended: bool,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            tabs_revision: 0,
            tab_membership_revision: 0,
            selection: Default::default(),
            private: false,
            accessibility: false,
            accessibility_trees: Default::default(),
            peek: None,
            peek_origin: None,
            promoted_visit: None,
            split: None,
            parked_splits: Vec::new(),
            folders: Vec::new(),
            folder_roots: Default::default(),
            spaces: Spaces::default(),
            active_space: SpaceId::FIRST,
            parked_roots: Default::default(),
            space_memory: Default::default(),
            visited_spaces: Vec::new(),
            open_folders_on_peek: false,
            added_pane: None,
            split_view_limit: 2,
            hosted_pages_allowed: cfg!(target_os = "macos"),
            zoom: HashMap::new(),
            display: 60.0.into(),
            zoom_changed: None,
            input: Default::default(),
            engine: None,
            engines: Default::default(),
            profiles: vec![(ProfileId::DEFAULT, None)],
            engine_error: None,
            engine_restarts: 0,
            engine_failure_revision: 0,
            downloads: Default::default(),
            profile_downloads: Default::default(),
            downloads_owner: ProfileId::DEFAULT,
            screenshot_requests: Default::default(),
            download_revision: (false, 0),
            window: Window {
                scale: Cell::new(1.0),
                dark: Cell::new(None),
                applied_dark: Cell::new(None),
                applied_selection: Cell::new(None),
                viewport: [0.0; 2],
                focused: true,
                viewport_focused: false,
                suspended: false,
            },
            last_poll: None,
            session_revision: 0,
            fetches: Vec::new(),
        }
    }
}

impl Browser {
    pub(crate) fn mark_session_changed(&mut self) {
        self.session_revision = self.session_revision.wrapping_add(1);
    }

    pub(crate) fn session_revision(&self) -> u64 {
        self.session_revision
    }

    /// An empty browser that holds tabs between windows, in a space of this window's profile on
    /// screen, which every tab a drag carries browses with.
    pub(crate) fn transfer_buffer(&self) -> Self {
        Self {
            spaces: elaris_session::spaces::Spaces::starting_in(self.active_profile().raw()),
            engine: self.engine.clone(),
            engines: self.engines.clone(),
            profiles: self.profiles.clone(),
            private: self.private,
            display: self.display,
            zoom: self.zoom.clone(),
            ..Self::default()
        }
    }
}

/// A profile's page zoom: the default, and the sites that differ from it, saved in a normal
/// window and temporary in a private one.
#[derive(Clone)]
pub(super) struct Zoom {
    pub(super) default: u16,
    pub(super) sites: BTreeMap<String, u16>,
}

impl Zoom {
    pub(super) const NONE: Self = Self {
        default: 100,
        sites: BTreeMap::new(),
    };
}
