// SPDX-License-Identifier: GPL-3.0-only

//! The site controls panel both platforms host, driven through Rune.

use super::*;
use crate::engine::TabUpdate;
use crate::site_controls::{SiteControlPresentation, SiteControlsPage};
use crate::ui::site_permissions::{Panel, content};
use elaris_core::permissions::{AutoplayPolicy, PermissionKind, PermissionState};
use elaris_core::settings::SiteForceDark;
use elaris_ui::{Cx, El, Env, Runtime};

const ORIGIN: &str = "https://example.com";

/// The panel alone, on the page the state is on, applying edits to the state as the Rune popover does.
fn panel(state: &AppState, _: &mut Cx<AppState>) -> El {
    let site = SiteControlPresentation::from_state(state);
    let theme = crate::ui::theme::for_settings(&state.settings, false);
    let page = content(
        &Panel {
            site: &site,
            page: state.site_controls_page,
            done: None,
            theme: &theme,
            reduced: true,
        },
        |state: &mut AppState, event, tx| {
            let site = SiteControlPresentation::from_state(state);
            state.apply_site_control(event, &site, tx);
        },
    );
    // Sized by its content, as the popover's root is.
    elaris_ui::row()
        .w_full()
        .h_full()
        .items_start()
        .child(elaris_ui::col().key("measured").w(300.0).child(page))
}

fn open() -> Runtime<AppState> {
    runtime(AppState::new(Some(ORIGIN)))
}

fn runtime(mut state: AppState) -> Runtime<AppState> {
    if let Some(tab) = state.browser.active_tab().map(|tab| tab.id()) {
        state
            .browser
            .tab_mut(tab)
            .unwrap()
            .update(TabUpdate::NavigationCommitted(ORIGIN.into()));
    }
    let mut runtime = Runtime::new(state, panel, (300.0, 600.0), Env::new(false, 1.0));
    runtime.frame(0.0);
    runtime
}

fn press(runtime: &mut Runtime<AppState>, key: &str) {
    let [x, y, width, height] = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"))
        .rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    runtime.frame(1.0);
}

#[test]
fn choosing_a_permission_returns_to_the_main_page() {
    let mut runtime = open();
    press(&mut runtime, "site-permission-camera");
    assert_eq!(
        runtime.state.site_controls_page,
        SiteControlsPage::Permission(PermissionKind::Camera)
    );
    // Ask, Allow, Block.
    press(&mut runtime, "site-permission-choice-1");
    assert_eq!(runtime.state.site_controls_page, SiteControlsPage::Main);
    assert_eq!(
        runtime
            .state
            .permission_store
            .state(ORIGIN, PermissionKind::Camera),
        PermissionState::Allow
    );
}

#[test]
fn choosing_autoplay_returns_to_the_main_page() {
    let mut runtime = open();
    press(&mut runtime, "site-autoplay");
    assert_eq!(runtime.state.site_controls_page, SiteControlsPage::Autoplay);
    // The default, then each policy.
    press(&mut runtime, "site-autoplay-choice-3");
    assert_eq!(runtime.state.site_controls_page, SiteControlsPage::Main);
    assert_eq!(
        runtime.state.permission_store.autoplay(ORIGIN),
        Some(AutoplayPolicy::ALL[2])
    );
}

#[test]
fn site_force_dark_can_follow_global_and_override_the_global_choice() {
    let mut runtime = open();
    press(&mut runtime, "site-force-dark");
    assert_eq!(
        runtime.state.site_controls_page,
        SiteControlsPage::ForceDark
    );
    press(&mut runtime, "site-force-dark-choice-1");
    assert_eq!(runtime.state.site_controls_page, SiteControlsPage::Main);
    assert_eq!(
        runtime.state.settings.site_force_dark["example.com"],
        SiteForceDark::ForceOn
    );

    press(&mut runtime, "site-force-dark");
    press(&mut runtime, "site-force-dark-choice-2");
    assert_eq!(
        runtime.state.settings.site_force_dark["example.com"],
        SiteForceDark::ForceOff
    );

    press(&mut runtime, "site-controls-overflow");
    press(&mut runtime, "site-more-action-0");
    assert!(
        !runtime
            .state
            .settings
            .site_force_dark
            .contains_key("example.com")
    );
}

#[test]
fn the_security_and_more_pages_lead_back_and_close() {
    let mut runtime = open();
    press(&mut runtime, "site-security-chip");
    assert_eq!(runtime.state.site_controls_page, SiteControlsPage::Security);
    press(&mut runtime, "site-controls-back");
    assert_eq!(runtime.state.site_controls_page, SiteControlsPage::Main);

    press(&mut runtime, "site-controls-overflow");
    assert_eq!(runtime.state.site_controls_page, SiteControlsPage::More);
    runtime.update(|state, _| state.site_permissions_open = true);
    press(&mut runtime, "site-controls-close");
    assert_eq!(runtime.state.site_controls_page, SiteControlsPage::Main);
    assert!(!runtime.state.site_permissions_open);
}

#[test]
fn every_page_is_as_tall_as_the_native_popover_is_told() {
    use crate::site_controls::SiteControlsPage::*;
    let mut private = AppState::new(Some(ORIGIN));
    private.browser.private = true;
    let blank = AppState::new(None);
    // A page with no site has only the main page to show.
    let sites = [
        ("a site", AppState::new(Some(ORIGIN)), true),
        ("a private site", private, true),
        ("no site", blank, false),
    ];
    for (name, state, pages) in sites {
        let mut runtime = runtime(state);
        let all = [
            Main,
            Security,
            Permission(PermissionKind::Camera),
            Autoplay,
            ForceDark,
            More,
        ];
        for page in all.into_iter().take(if pages { all.len() } else { 1 }) {
            runtime.update(move |state, _| state.site_controls_page = page);
            runtime.frame(0.0);
            runtime.frame(1.0);
            let site = SiteControlPresentation::from_state(&runtime.state);
            let shown = runtime
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some("measured"))
                .expect("the page")
                .rect[3];
            assert_eq!(
                shown,
                crate::ui::site_permissions::size(&site, page).1
                    - 2.0 * crate::ui::site_control_style::PADDING,
                "{name}, {page:?}"
            );
        }
    }
}
