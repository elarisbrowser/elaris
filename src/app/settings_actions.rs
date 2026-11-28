// SPDX-License-Identifier: GPL-3.0-only

use std::path::PathBuf;

use crate::engine::{Command, PRIVATE_PERMISSION_KINDS, PrivatePermissionChange};
use crate::tab::TabId;
use elaris_core::address::SearchEngine;
use elaris_core::appearance::{AccentColor, Appearance, GlassStyle};
use elaris_core::config::ConfigLoad;
use elaris_core::internal::InternalPage;
use elaris_core::permissions::{
    AutoplayPolicy, PermissionDecision, PermissionKind, PermissionState, PermissionStore,
};
#[cfg(elaris_ui = "linux")]
use elaris_core::settings::WindowDecorations;
use elaris_core::settings::{
    AddressBarPosition, ContentBlockList, DownloadDirectory, NewTabPosition, PageStyle, Settings,
    SettingsChange, SidebarSide, StartupMode, TabLayout,
};

impl super::AppState {
    pub(crate) fn horizontal_tabs(&self) -> bool {
        self.settings.tab_layout == TabLayout::Horizontal
    }

    pub(crate) fn set_tab_layout(&mut self, layout: TabLayout) {
        if self.settings.tab_layout != layout {
            self.reset_chrome();
            self.settings.tab_layout = layout;
            self.save_setting(SettingsChange::TabLayout(layout));
        }
    }

    /// Whether the address bar sits inline in a toolbar above the page, rather than opening as
    /// an overlay from the sidebar. The horizontal layout always has its toolbar, and a hidden
    /// sidebar hands its address bar to the toolbar. Mini windows have no address bar.
    pub(crate) fn toolbar_address_bar(&self) -> bool {
        self.horizontal_tabs()
            || self.settings.address_bar == AddressBarPosition::Toolbar
            || (self.sidebar.collapsed && !self.is_mini())
    }

    pub(crate) fn set_address_bar(&mut self, position: AddressBarPosition) {
        if self.settings.address_bar != position {
            self.reset_chrome();
            self.settings.address_bar = position;
            self.save_setting(SettingsChange::AddressBar(position));
        }
    }

    /// Whether the horizontal layout folds its toolbar into the tab strip, as a single row.
    pub(crate) fn compact_tabs(&self) -> bool {
        self.horizontal_tabs() && self.settings.compact_tabs
    }

    pub(crate) fn set_compact_tabs(&mut self, compact: bool) {
        if self.settings.compact_tabs != compact {
            self.reset_chrome();
            self.settings.compact_tabs = compact;
            self.save_setting(SettingsChange::CompactTabs(compact));
        }
    }

    pub(crate) fn set_open_tab_on_startup(&mut self, enabled: bool) {
        if self.settings.open_tab_on_startup != enabled {
            self.settings.open_tab_on_startup = enabled;
            self.save_setting(SettingsChange::OpenTabOnStartup(enabled));
        }
    }

    pub(crate) fn set_horizontal_address_bar_full_width(&mut self, full_width: bool) {
        if self.settings.horizontal_address_bar_full_width != full_width {
            self.reset_chrome();
            self.settings.horizontal_address_bar_full_width = full_width;
            self.save_setting(SettingsChange::HorizontalAddressBarFullWidth(full_width));
        }
    }

    pub(crate) fn sidebar_on_right(&self) -> bool {
        !self.horizontal_tabs() && self.settings.sidebar_side == SidebarSide::Right
    }

    pub(crate) fn set_sidebar_side(&mut self, side: SidebarSide) {
        if self.settings.sidebar_side != side {
            self.reset_tab_chrome();
            self.settings.sidebar_side = side;
            self.save_setting(SettingsChange::SidebarSide(side));
        }
    }

    /// Saves the Linux window frame. The open windows keep theirs, so a change that would give a
    /// different frame asks for a restart.
    #[cfg(elaris_ui = "linux")]
    pub(crate) fn set_window_decorations(&mut self, mode: WindowDecorations) {
        if self.settings.window_decorations == mode {
            return;
        }
        self.settings.window_decorations = mode;
        self.save_setting(SettingsChange::WindowDecorations(mode));
        let running = super::LinuxDecorations::current();
        let next = super::LinuxDecorations::for_setting(
            super::LinuxDecorations::override_setting().unwrap_or(mode),
        );
        self.restart_notice = next != running;
    }

    pub(crate) fn set_new_tab_position(&mut self, position: NewTabPosition) {
        if self.settings.new_tab_position != position {
            self.settings.new_tab_position = position;
            self.save_setting(SettingsChange::NewTabPosition(position));
        }
    }

    /// Shows or hides the horizontal layout's bookmarks bar.
    pub(crate) fn toggle_bookmarks_bar(&mut self) {
        let shown = !self.settings.bookmarks_bar;
        self.settings.bookmarks_bar = shown;
        self.save_setting(SettingsChange::BookmarksBar(shown));
    }

    pub(crate) fn set_page_style(&mut self, style: PageStyle) {
        if self.settings.page_style != style {
            self.settings.page_style = style;
            self.save_setting(SettingsChange::PageStyle(style));
        }
    }

    /// How far the page sits in from the window and sidebar edges; nothing when edge to edge.
    pub(crate) fn page_inset(&self) -> f32 {
        match self.settings.page_style {
            PageStyle::Card => crate::ui::theme::VIEWPORT_INSET,
            PageStyle::EdgeToEdge => 0.0,
        }
    }

    /// The page sits below horizontal browser chrome by the same inset used at its other edges.
    /// An empty horizontal window has only one toolbar row, so it does not need a card gap below it.
    pub(crate) fn page_top_inset(&self) -> f32 {
        if self.horizontal_tabs() && self.browser.tabs().is_empty() {
            0.0
        } else {
            self.page_inset()
        }
    }

    /// The page's corner radius; square when edge to edge.
    pub(crate) fn page_radius(&self) -> f32 {
        match self.settings.page_style {
            PageStyle::EdgeToEdge => 0.0,
            PageStyle::Card if self.horizontal_tabs() => {
                crate::ui::theme::HORIZONTAL_VIEWPORT_RADIUS
            }
            PageStyle::Card => crate::ui::theme::VIEWPORT_RADIUS,
        }
    }

    /// Resets the chrome before `next` settings move the tabs or the address bar.
    pub(super) fn prepare_chrome(&mut self, next: &Settings) {
        let shape = |settings: &Settings| {
            (
                settings.tab_layout,
                settings.address_bar,
                settings.compact_tabs,
                settings.horizontal_address_bar_full_width,
            )
        };
        if shape(&self.settings) != shape(next) {
            self.reset_chrome();
        }
    }

    /// Drops the tab chrome and closes the address bar, which draws differently in its new place.
    fn reset_chrome(&mut self) {
        self.reset_tab_chrome();
        self.omnibox.close();
    }

    /// Drops drags, menus and anchors that belong to where the tabs were drawn before a move.
    fn reset_tab_chrome(&mut self) {
        self.cancel_tab_drag();
        self.hover_highlight = None;
        self.tab_drag = Default::default();
        self.dismiss_context_menu();
        self.page_menu = Default::default();
        crate::ui::dismiss_tab_preview(self);
        self.site_controls_anchor = None;
        self.site_permissions_open = false;
    }

    pub(crate) fn set_appearance(&mut self, appearance: Appearance) {
        if self.settings.appearance == appearance {
            return;
        }
        self.settings.set_appearance(appearance);
        self.save_setting(SettingsChange::Appearance(appearance));
    }

    pub(crate) fn set_accent_color(&mut self, accent_color: AccentColor) {
        if self.settings.accent_color == accent_color {
            return;
        }
        self.settings.set_accent_color(accent_color);
        self.save_setting(SettingsChange::AccentColor(accent_color));
    }

    pub(crate) fn settings_tab(&mut self) -> TabId {
        self.refresh_default_browser();
        if let Some(tab) = self.browser.internal_tab(InternalPage::Settings) {
            return tab;
        }
        self.browser
            .open_tab(InternalPage::Settings.address())
            .expect("the built-in settings route is valid")
    }

    pub(crate) fn refresh_default_browser(&mut self) {
        self.default_browser = crate::platform::default_browser::is_default();
    }

    pub(crate) fn make_default_browser(&mut self) {
        self.default_browser_error = crate::platform::default_browser::make_default().err();
        self.refresh_default_browser();
    }

    pub(crate) fn set_search_engine(&mut self, search_engine: SearchEngine) {
        if self.settings.search_engine == search_engine {
            return;
        }
        self.settings.set_search_engine(search_engine);
        self.save_setting(self.settings.search_engine_change());
    }

    pub(crate) fn set_download_directory(&mut self, directory: DownloadDirectory) {
        if let Err(error) = self.settings.set_download_directory(directory.clone()) {
            self.configuration_issue = Some(error);
            return;
        }
        self.browser
            .set_download_directory(self.engine_download_directory());
        self.save_setting(SettingsChange::DownloadDirectory(directory));
    }

    pub(crate) fn download_directory(&self) -> PathBuf {
        self.engine_download_directory()
            .unwrap_or_else(|| self.default_download_directory.clone())
    }

    pub(super) fn engine_download_directory(&self) -> Option<PathBuf> {
        self.download_directory_override.clone().or_else(|| {
            match &self.settings.download_directory {
                DownloadDirectory::Default => None,
                DownloadDirectory::Custom(path) => Some(path.clone()),
            }
        })
    }

    pub(crate) fn set_startup(&mut self, startup: StartupMode) {
        if self.settings.startup == startup {
            return;
        }
        self.settings.set_startup(startup);
        self.save_setting(SettingsChange::Startup(startup));
    }

    #[cfg(elaris_ui = "macos")]
    pub(crate) fn set_show_dock_tag(&mut self, enabled: bool) {
        if self.settings.show_dock_tag == enabled {
            return;
        }
        self.settings.set_show_dock_tag(enabled);
        #[cfg(target_os = "macos")]
        crate::platform::macos::dock_tag::set_enabled(enabled);
        self.save_setting(SettingsChange::ShowDockTag(enabled));
    }

    pub(crate) fn set_glass_enabled(&mut self, enabled: bool) {
        if self.settings.glass_enabled == enabled {
            return;
        }
        self.settings.set_glass_enabled(enabled);
        self.save_setting(SettingsChange::GlassEnabled(enabled));
    }

    pub(crate) fn set_glass_style(&mut self, style: GlassStyle) {
        if self.settings.glass_style == style {
            return;
        }
        self.settings.set_glass_style(style);
        self.save_setting(SettingsChange::GlassStyle(style));
    }

    pub(crate) fn set_tint_opacity(&mut self, opacity: u8) {
        let opacity = opacity.min(100);
        if self.settings.tint_opacity == opacity {
            return;
        }
        self.settings.set_tint_opacity(opacity);
        self.save_setting(SettingsChange::TintOpacity(opacity));
    }

    pub(crate) fn set_grain_enabled(&mut self, enabled: bool) {
        if self.settings.grain_enabled == enabled {
            return;
        }
        self.settings.set_grain_enabled(enabled);
        self.save_setting(SettingsChange::GrainEnabled(enabled));
    }

    pub(crate) fn set_grain(&mut self, grain: u8) {
        let grain = grain.min(100);
        if self.settings.grain == grain {
            return;
        }
        self.settings.set_grain(grain);
        self.save_setting(SettingsChange::Grain(grain));
    }

    pub(crate) fn set_reduce_motion(&mut self, enabled: bool) {
        if self.settings.reduce_motion == enabled {
            return;
        }
        self.settings.set_reduce_motion(enabled);
        self.save_setting(SettingsChange::ReduceMotion(enabled));
    }

    pub(super) fn set_keep_awake_sites(&mut self, sites: Vec<String>) {
        self.settings.keep_awake_sites.clone_from(&sites);
        self.save_setting(SettingsChange::KeepAwakeSites(sites));
    }

    pub(crate) fn set_memory_saver(&mut self, mode: elaris_memory_saver::MemorySaver) {
        if self.settings.memory_saver == mode {
            return;
        }
        self.settings.memory_saver = mode;
        // The next poll checks at once under the new mode.
        self.memory_saver.check_now();
        self.save_setting(SettingsChange::MemorySaver(mode));
    }

    pub(crate) fn set_page_zoom(&mut self, zoom: u16) {
        if self.settings.page_zoom != zoom {
            self.settings.page_zoom = zoom;
            self.browser.set_default_zoom(zoom);
            self.save_setting(SettingsChange::PageZoom(zoom));
        }
    }

    pub(crate) fn set_autoplay_default(&mut self, policy: AutoplayPolicy) {
        if self.settings.autoplay != policy {
            self.settings.autoplay = policy;
            self.sync_engine_autoplay();
            self.save_setting(SettingsChange::Autoplay(policy));
        }
    }

    /// Sets the current site's autoplay exception; `None` follows the browser default.
    pub(crate) fn set_site_autoplay(&mut self, policy: Option<AutoplayPolicy>) {
        // Ladybird's autoplay site list is process-wide.
        if self.browser.private {
            return;
        }
        let Some(origin) = self.current_permission_origin() else {
            return;
        };
        self.permission_store.set_autoplay(&origin, policy);
        super::publish_permissions(&self.permission_store);
        self.sync_engine_autoplay();
        if let Some(storage) = &self.storage
            && let Err(error) = storage.save_autoplay(origin, policy)
        {
            self.configuration_issue = Some(error);
        }
    }

    /// Turns force dark mode on or off, and sends the engine its state.
    pub(crate) fn set_force_dark(&mut self, enabled: bool) {
        if self.settings.force_dark == enabled {
            return;
        }
        self.settings.force_dark = enabled;
        self.sync_engine_force_dark();
        self.save_setting(SettingsChange::ForceDark(enabled));
    }

    pub(crate) fn sync_engine_force_dark(&self) {
        self.browser
            .send_engine(crate::engine::Command::SetForceDark(
                self.settings.force_dark,
            ));
    }

    /// Turns content blocking on or off, and sends the engine its state.
    pub(crate) fn set_content_blocking(&mut self, enabled: bool) {
        if self.settings.content_blocking.enabled == enabled {
            return;
        }
        self.settings.content_blocking.enabled = enabled;
        self.sync_engine_content_blocking();
        self.save_setting(SettingsChange::ContentBlocking(enabled));
    }

    /// Enables or disables one built-in filter list, and sends the engine the change.
    pub(crate) fn set_content_blocking_list(&mut self, list: ContentBlockList, enabled: bool) {
        let lists = &mut self.settings.content_blocking.lists;
        if lists.contains(&list) == enabled {
            return;
        }
        if enabled {
            lists.insert(list);
        } else {
            lists.remove(&list);
        }
        self.sync_engine_content_blocking();
        self.save_setting(SettingsChange::ContentBlockingList(list, enabled));
    }

    /// Sends the engine the content blocker's state and its enabled filter lists.
    pub(crate) fn sync_engine_content_blocking(&self) {
        let blocking = &self.settings.content_blocking;
        let lists = blocking
            .lists
            .iter()
            .map(|list| list.identifier())
            .collect();
        self.browser
            .send_engine(crate::engine::Command::SetContentBlocking(
                blocking.enabled,
                lists,
            ));
    }

    /// Sends the engine the autoplay default and every site exception.
    pub(crate) fn sync_engine_autoplay(&self) {
        let sites = self
            .permission_store
            .autoplay_entries()
            .map(|(origin, policy)| (origin.to_owned(), policy))
            .collect();
        self.browser
            .send_engine(crate::engine::Command::SetAutoplay(
                self.settings.autoplay,
                sites,
            ));
    }

    pub(crate) fn set_split_view_limit(&mut self, limit: usize) {
        let limit = limit.clamp(2, 4);
        if self.settings.split_view_limit == limit {
            return;
        }
        self.settings.split_view_limit = limit;
        self.browser.split_view_limit = limit;
        self.save_setting(SettingsChange::SplitViewLimit(limit));
    }

    pub(super) fn save_setting(&mut self, change: SettingsChange) {
        super::publish_settings(&self.settings);
        if let Some(storage) = &self.storage
            && let Err(error) = storage.save_setting(change)
        {
            self.configuration_issue = Some(error);
        }
    }

    pub(crate) fn reload_configuration(&mut self) {
        let result = self
            .storage
            .as_ref()
            .ok_or_else(|| "Configuration storage is unavailable".to_owned())
            .and_then(|storage| storage.reload_configuration());
        if let Err(error) = result {
            self.configuration_issue = Some(error);
        }
    }

    pub(crate) fn open_config_file(&mut self) {
        let Some(path) = &self.config_file else {
            self.configuration_issue = Some("Configuration file path is unavailable".into());
            return;
        };
        #[cfg(target_os = "macos")]
        let result = std::process::Command::new("open").arg(path).spawn();
        #[cfg(target_os = "linux")]
        let result = std::process::Command::new("xdg-open").arg(path).spawn();
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let result: std::io::Result<std::process::Child> = Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "opening config.toml is not supported on this platform",
        ));
        if let Err(error) = result {
            self.configuration_issue = Some(format!("Cannot open config.toml: {error}"));
        }
    }

    pub(super) fn apply_config_load(&mut self, load: ConfigLoad) {
        let previous_download_directory = self.engine_download_directory();
        #[cfg(target_os = "macos")]
        let dock_tag_changed = self.settings.show_dock_tag != load.settings.show_dock_tag;
        self.prepare_chrome(&load.settings);
        self.settings = load.settings;
        #[cfg(target_os = "macos")]
        if dock_tag_changed {
            crate::platform::macos::dock_tag::set_enabled(self.settings.show_dock_tag);
        }
        self.browser.set_default_zoom(self.settings.page_zoom);
        self.browser.split_view_limit = self.settings.split_view_limit;
        super::publish_settings(&self.settings);
        self.sync_engine_permissions(&load.permissions);
        self.permission_store = load.permissions;
        super::publish_permissions(&self.permission_store);
        self.sync_engine_autoplay();
        self.sync_engine_content_blocking();
        self.sync_engine_force_dark();
        let download_directory = self.engine_download_directory();
        if previous_download_directory != download_directory {
            self.browser.set_download_directory(download_directory);
        }
        let mut issues = load.issues;
        issues.extend(crate::shortcuts::apply_keybindings(
            &self.settings.keybindings,
        ));
        self.configuration_issue = (!issues.is_empty()).then(|| issues.join("\n"));
    }

    /// Sends the engine every site decision and default that differs in `next`.
    fn sync_engine_permissions(&self, next: &PermissionStore) {
        let current = &self.permission_store;
        let changed_sites = current
            .entries()
            .chain(next.entries())
            .filter(|&(origin, kind, _)| current.state(origin, kind) != next.state(origin, kind))
            .map(|(origin, kind, _)| (origin, kind))
            .collect::<std::collections::BTreeSet<_>>();
        for (origin, kind) in changed_sites {
            self.browser
                .send_engine(crate::engine::Command::SetPermission(
                    origin.to_owned(),
                    kind,
                    next.state(origin, kind),
                ));
        }
        for kind in PermissionKind::ALL {
            let blocked = next.default_blocked(kind);
            if blocked != current.default_blocked(kind) {
                self.browser
                    .send_engine(crate::engine::Command::SetPermissionDefault(kind, blocked));
            }
        }
    }

    pub(crate) fn current_permission_origin(&self) -> Option<String> {
        self.browser
            .active_tab()
            .and_then(|tab| PermissionStore::origin(&tab.committed_url))
    }

    /// Returns the saved decision for a request; `Prompt` means the engine must ask the user.
    pub(crate) fn permission_decision(
        &self,
        origin: &str,
        kind: PermissionKind,
    ) -> PermissionDecision {
        self.permission_store.decision(origin, kind)
    }

    pub(crate) fn refresh_private_site_permissions(&mut self) {
        if !self.browser.private {
            return;
        }
        if let Some(id) = self.browser.active_tab().map(|tab| tab.id())
            && let Some(tab) = self.browser.tab_mut(id)
        {
            tab.private_site_permissions = None;
        }
        self.send_private_site_permissions(PrivatePermissionChange::Read);
    }

    fn send_private_site_permissions(&self, change: PrivatePermissionChange) {
        if let (Some(tab), Some(origin)) =
            (self.browser.active_tab(), self.current_permission_origin())
        {
            self.browser
                .send_engine(Command::PrivateSitePermissions(tab.id(), origin, change));
        }
    }

    pub(crate) fn set_site_permission(
        &mut self,
        kind: PermissionKind,
        permission: PermissionState,
    ) {
        if self.browser.private {
            if PRIVATE_PERMISSION_KINDS.contains(&kind) {
                self.send_private_site_permissions(PrivatePermissionChange::Set(kind, permission));
            }
            return;
        }
        let Some(origin) = self.current_permission_origin() else {
            return;
        };
        self.browser
            .send_engine(crate::engine::Command::SetPermission(
                origin.clone(),
                kind,
                permission,
            ));
        self.save_permission_choice(origin, kind, permission);
    }

    pub(crate) fn save_permission_choice(
        &mut self,
        origin: String,
        kind: PermissionKind,
        permission: PermissionState,
    ) {
        self.permission_store.set(&origin, kind, permission);
        super::publish_permissions(&self.permission_store);
        if let Some(storage) = &self.storage
            && let Err(error) = storage.save_permission(origin, kind, permission)
        {
            self.configuration_issue = Some(error);
        }
    }

    pub(crate) fn reset_site_permissions(&mut self) {
        if self.browser.private {
            self.send_private_site_permissions(PrivatePermissionChange::Reset);
            return;
        }
        let Some(origin) = self.current_permission_origin() else {
            return;
        };
        let had_autoplay = self.permission_store.autoplay(&origin).is_some();
        self.permission_store.reset(&origin);
        super::publish_permissions(&self.permission_store);
        if had_autoplay {
            self.sync_engine_autoplay();
            if let Some(storage) = &self.storage
                && let Err(error) = storage.save_autoplay(origin.clone(), None)
            {
                self.configuration_issue = Some(error);
            }
        }
        for kind in PermissionKind::ALL {
            self.browser
                .send_engine(crate::engine::Command::SetPermission(
                    origin.clone(),
                    kind,
                    PermissionState::Ask,
                ));
            if let Some(storage) = &self.storage
                && let Err(error) =
                    storage.save_permission(origin.clone(), kind, PermissionState::Ask)
            {
                self.configuration_issue = Some(error);
            }
        }
    }
}
