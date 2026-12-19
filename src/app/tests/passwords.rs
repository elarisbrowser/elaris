// SPDX-License-Identifier: GPL-3.0-only

//! The offer to save or update a login after a form submit: the key button in the address field
//! and its popover. The fill menu: the saved logins under a focused login field or the key.

use std::sync::Arc;

use super::*;
use crate::app::passwords::LoginAnchor;
use crate::engine::{Command, Engine, FakeEngine, TabUpdate, Update, ViewCommand};
use crate::password_service::{PasswordService, PasswordStatus};
use crate::profiles::ProfileShared;
use crate::tab::TabId;
use elaris::engine_api::{LoginField, LoginFieldKind, SubmittedLogin};
use elaris::passwords::Secret;
use elaris_core::settings::AddressBarPosition;
use elaris_ui::credentials::Credentials;
use elaris_ui::{Env, Runtime};

const ORIGIN: &str = "https://a.example";
const PASSWORD: &str = "correct-horse-battery";

pub(super) struct Window {
    pub(super) runtime: Runtime<AppState>,
    fake: FakeEngine,
    tab: TabId,
    pub(super) service: Arc<PasswordService>,
    _dir: tempfile::TempDir,
}

/// A window whose profile has a working password service over an in-memory credential store.
fn window(private: bool) -> Window {
    window_at(
        private,
        AddressBarPosition::default(),
        (1080.0, 720.0),
        Env::new(false, 1.0),
    )
}

/// [`window`] with its address field at `position`, `size` and drawn as `env` says.
pub(super) fn window_at(
    private: bool,
    position: AddressBarPosition,
    size: (f32, f32),
    env: Env,
) -> Window {
    let dir = tempfile::tempdir().unwrap();
    let service =
        PasswordService::with_memory_store(dir.path().join("passwords.bin"), Credentials::memory());
    window_over(service, dir, private, position, size, env)
}

/// [`window_at`] whose profile has `service`, which keeps its file in `dir`.
fn window_over(
    service: Arc<PasswordService>,
    dir: tempfile::TempDir,
    private: bool,
    position: AddressBarPosition,
    size: (f32, f32),
    env: Env,
) -> Window {
    let shared = ProfileShared::detached();
    shared.set_passwords_for_test(Arc::clone(&service));
    let mut state = if private {
        let mut state = AppState::new_in(&shared, None);
        state.make_private();
        state.browser.open_tab("https://a.example/login").unwrap();
        state
    } else {
        AppState::new_in(&shared, Some("https://a.example/login"))
    };
    state.settings.address_bar = position;
    state.settings.glass_enabled = false;
    let tab = state.browser.active_tab().unwrap().id();
    let (engine, fake) = Engine::fake();
    state.browser.connect(engine);
    let mut runtime = Runtime::new(state, crate::ui::view, size, env);
    runtime.frame(0.0);
    runtime.frame(0.016);
    fake.commands.try_iter().for_each(drop);
    Window {
        runtime,
        fake,
        tab,
        service,
        _dir: dir,
    }
}

fn login(username: &str, password: &str) -> SubmittedLogin {
    SubmittedLogin::from_parts(ORIGIN, username, password.as_bytes(), b"").unwrap()
}

/// Saves a login straight into the vault, as an earlier visit would have.
pub(super) fn seed(service: &PasswordService, username: &str, password: &str) {
    let (username, password) = (username.to_owned(), password.to_owned());
    service.change(move |vault| {
        vault.save(ORIGIN, &username, Secret::new(password), 1);
    });
    service.flush();
    assert_eq!(service.status(), PasswordStatus::Ready);
}

/// Polls the app, lets the service finish what it was asked, polls again and runs the motion out.
pub(super) fn settle(window: &mut Window) {
    window
        .runtime
        .update_if(|state, tx| crate::app::poll(state, 0.1, tx));
    window.service.flush();
    window
        .runtime
        .update_if(|state, tx| crate::app::poll(state, 0.2, tx));
    for step in 1..30 {
        window.runtime.frame(0.2 + f64::from(step) * 0.016);
    }
}

pub(super) fn submit(window: &mut Window, username: &str, password: &str) {
    window
        .fake
        .updates
        .send(Update::LoginSubmitted(
            window.tab,
            login(username, password),
        ))
        .unwrap();
    settle(window);
}

fn shows(runtime: &Runtime<AppState>, text: &str) -> bool {
    runtime
        .elements()
        .iter()
        .any(|element| !element.exiting && element.text.as_deref() == Some(text))
}

fn has_key(runtime: &Runtime<AppState>, key: &str) -> bool {
    runtime.presented(key).is_some()
}

fn press(runtime: &mut Runtime<AppState>, role: &str, label: &str) {
    let [x, y, w, h] = runtime
        .elements()
        .into_iter()
        .find(|element| {
            !element.exiting && element.role == role && element.label.as_deref() == Some(label)
        })
        .unwrap_or_else(|| panic!("no {role} {label}"))
        .rect;
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    for step in 1..30 {
        runtime.frame(1.0 + f64::from(step) * 0.016);
    }
}

fn logins(service: &PasswordService) -> Vec<(String, String)> {
    service
        .read(|vault| {
            vault
                .logins_for(ORIGIN)
                .map(|login| {
                    (
                        login.username.clone(),
                        login.password.unseal().expose().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn submit_offers_save() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);

    let offer = window
        .runtime
        .state
        .password_offers
        .first()
        .expect("an offer");
    assert_eq!(offer.tab, window.tab);
    assert_eq!(offer.origin, ORIGIN);
    assert_eq!(offer.username.text, "ada");
    assert_eq!(offer.update, None);
    assert!(offer.open);
    assert!(has_key(&window.runtime, "password-key"));
    assert!(shows(&window.runtime, "Save password for a.example?"));
    assert!(
        !window.runtime.elements().iter().any(|element| {
            [&element.text, &element.label]
                .into_iter()
                .flatten()
                .any(|text| text.contains(PASSWORD))
        }),
        "the password is never drawn"
    );
}

#[test]
fn save_writes_vault() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);

    let tab = window.tab;
    window.runtime.update(|state, tx| {
        state.arm_password_offers();
        state.accept_password_offer(tab, tx);
    });
    window.service.flush();

    assert_eq!(logins(&window.service), [("ada".into(), PASSWORD.into())]);
    assert!(window.runtime.state.password_offers.is_empty());
}

#[test]
fn the_save_button_keeps_an_edited_username() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    window.runtime.update(|state, _| {
        state
            .password_offers
            .first_mut()
            .unwrap()
            .username
            .replace_text("ada@a.example");
    });
    window.runtime.frame(0.9);

    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Save");
    window.service.flush();

    assert_eq!(
        logins(&window.service),
        [("ada@a.example".into(), PASSWORD.into())]
    );
    assert!(window.runtime.state.password_offers.is_empty());
    assert!(!has_key(&window.runtime, "password-key"));
}

#[test]
fn an_edit_after_the_offer_went_is_dropped() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    let state = &mut window.runtime.state;
    assert_eq!(state.offer_username_edit(window.tab).text, "ada");

    // A poll drops the offer before an edit the username field queued lands.
    state.password_offers.clear();
    state.offer_username_edit(window.tab).insert("x");

    assert!(state.password_offers.is_empty());
}

#[test]
fn changed_password_offers_update() {
    let mut window = window(false);
    seed(&window.service, "ada", "old-password");
    submit(&mut window, "ada", PASSWORD);

    let offer = window
        .runtime
        .state
        .password_offers
        .first()
        .expect("an offer");
    assert!(offer.update.is_some());
    assert!(shows(&window.runtime, "Update password for a.example?"));

    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Update");
    window.service.flush();
    assert_eq!(logins(&window.service), [("ada".into(), PASSWORD.into())]);
}

#[test]
fn identical_submit_offers_nothing() {
    let mut window = window(false);
    seed(&window.service, "ada", PASSWORD);
    submit(&mut window, "ada", PASSWORD);

    assert!(window.runtime.state.password_offers.is_empty());
    assert!(!has_key(&window.runtime, "password-key"));
}

#[test]
fn never_hides_future_offers() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Never for this site");
    window.service.flush();
    assert!(window.runtime.state.password_offers.is_empty());
    assert_eq!(
        window.service.read(|vault| vault.is_never(ORIGIN)),
        Some(true)
    );

    submit(&mut window, "grace", "another-password");
    assert!(window.runtime.state.password_offers.is_empty());
    assert!(logins(&window.service).is_empty());
}

#[test]
fn not_now_drops_the_offer_and_the_key_toggles_the_popover() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);

    press(&mut window.runtime, "button", "Passwords for this site");
    assert!(!window.runtime.state.password_offers.first().unwrap().open);
    assert!(!shows(&window.runtime, "Save password for a.example?"));
    assert!(has_key(&window.runtime, "password-key"));

    press(&mut window.runtime, "button", "Passwords for this site");
    assert!(shows(&window.runtime, "Save password for a.example?"));

    press(&mut window.runtime, "button", "Not now");
    window.service.flush();
    assert!(window.runtime.state.password_offers.is_empty());
    assert!(!has_key(&window.runtime, "password-key"));
    assert!(logins(&window.service).is_empty());
}

#[test]
fn offer_waits_for_the_vault_to_open() {
    let mut window = window(false);
    window
        .fake
        .updates
        .send(Update::LoginSubmitted(window.tab, login("ada", PASSWORD)))
        .unwrap();
    window
        .runtime
        .update_if(|state, tx| crate::app::poll(state, 0.1, tx));
    assert_ne!(window.service.status(), PasswordStatus::Closed, "opened");
    assert!(!window.runtime.state.password_offers.is_empty(), "kept");

    settle(&mut window);
    assert!(shows(&window.runtime, "Save password for a.example?"));
}

#[test]
fn offer_survives_navigation() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    window
        .fake
        .updates
        .send(Update::Tab(
            window.tab,
            TabUpdate::Navigation("https://a.example/home".into()),
        ))
        .unwrap();
    window
        .fake
        .updates
        .send(Update::Tab(
            window.tab,
            TabUpdate::NavigationCommitted("https://a.example/home".into()),
        ))
        .unwrap();
    settle(&mut window);

    assert_eq!(
        window.runtime.state.browser.active_tab().unwrap().url,
        "https://a.example/home"
    );
    assert!(window.runtime.state.password_offers.first().unwrap().open);
    assert!(shows(&window.runtime, "Save password for a.example?"));
}

#[test]
fn offer_drops_with_tab() {
    let mut window = window(false);
    let tab = window.tab;
    window.runtime.update(|state, _| {
        state.browser.open_tab("https://b.example/").unwrap();
    });
    window.runtime.update(move |state, _| state.activate(tab));
    submit(&mut window, "ada", PASSWORD);
    assert!(!window.runtime.state.password_offers.is_empty());

    window.runtime.update(move |state, _| state.close(tab));
    // The page agrees to unload, and the tab goes.
    window
        .fake
        .updates
        .send(Update::CloseDecision(tab, true))
        .unwrap();
    settle(&mut window);
    assert!(window.runtime.state.browser.tab(tab).is_none());

    assert!(window.runtime.state.password_offers.is_empty());
    assert!(!has_key(&window.runtime, "password-key"));
}

#[test]
fn the_key_shows_in_every_address_field() {
    for position in AddressBarPosition::ALL {
        let mut window = window_at(false, position, (1080.0, 720.0), Env::new(false, 1.0));
        submit(&mut window, "ada", PASSWORD);
        assert!(
            has_key(&window.runtime, "password-key"),
            "the key shows with the address field in the {position:?}"
        );
        assert!(shows(&window.runtime, "Save password for a.example?"));
    }
}

#[test]
fn private_window_never_offers() {
    let mut window = window(true);
    submit(&mut window, "ada", PASSWORD);

    assert!(window.runtime.state.password_offers.is_empty());
    assert!(!has_key(&window.runtime, "password-key"));
    assert_eq!(window.service.status(), PasswordStatus::Closed);
    assert!(logins(&window.service).is_empty());
}

// The fill menu: the saved logins for the focused field's site, under the field or the key.

fn sent(fake: &FakeEngine) -> Vec<Command> {
    fake.commands.try_iter().collect()
}

/// The tab commits `url`, as a load or a navigation does.
pub(super) fn commit(window: &mut Window, url: &str) {
    for update in [
        TabUpdate::Navigation(url.into()),
        TabUpdate::NavigationCommitted(url.into()),
    ] {
        window
            .fake
            .updates
            .send(Update::Tab(window.tab, update))
            .unwrap();
    }
    settle(window);
}

/// The page reports a focused login field of `origin` at `rect` in device pixels, or none.
pub(super) fn focus_field(window: &mut Window, field: Option<(&str, LoginFieldKind, [i32; 4])>) {
    let field = field.map(|(origin, kind, rect)| LoginField {
        origin: origin.into(),
        kind,
        rect,
    });
    window
        .fake
        .updates
        .send(Update::LoginField(window.tab, field))
        .unwrap();
    settle(window);
}

/// A window on the login page of a site with a saved login for "ann".
fn window_with_login(private: bool) -> Window {
    let mut window = window(private);
    seed(&window.service, "ann", PASSWORD);
    commit(&mut window, "https://a.example/login");
    window
}

const FIELD: [i32; 4] = [10, 20, 200, 30];

fn password_field(window: &mut Window) {
    focus_field(window, Some((ORIGIN, LoginFieldKind::Password, FIELD)));
}

fn never_drawn(runtime: &Runtime<AppState>, secret: &str) -> bool {
    !runtime.elements().iter().any(|element| {
        [&element.text, &element.label]
            .into_iter()
            .flatten()
            .any(|text| text.contains(secret))
    })
}

fn fills(fake: &FakeEngine) -> Vec<(TabId, String, String, String)> {
    sent(fake)
        .into_iter()
        .filter_map(|command| match command {
            Command::View(
                tab,
                ViewCommand::FillLogin {
                    origin,
                    username,
                    password,
                    ..
                },
            ) => Some((
                tab,
                origin,
                username.expose().to_owned(),
                password.expose().to_owned(),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn field_focus_opens_fill_menu() {
    let mut window = window_with_login(false);
    password_field(&mut window);

    let menu = window
        .runtime
        .state
        .login_menu
        .as_ref()
        .expect("a fill menu");
    assert_eq!(menu.tab, window.tab);
    assert_eq!(menu.origin, ORIGIN);
    assert!(
        matches!(menu.anchor, LoginAnchor::Field([10.0, 20.0, 200.0, 30.0])),
        "anchored to the field"
    );
    assert!(shows(&window.runtime, "ann"));
    assert!(shows(&window.runtime, "Manage passwords"));
    assert!(
        never_drawn(&window.runtime, PASSWORD),
        "the password is never drawn"
    );

    // The panel hangs from the field's bottom-left corner, at least as wide as the field.
    let [left, top] = crate::ui::viewport::page_origin(&window.runtime.state);
    let ([x, y, w, _], _) = window
        .runtime
        .presented("password-fill-menu")
        .expect("the menu panel");
    assert!(
        (x - (left + 10.0)).abs() < 1.0,
        "x {x} under the field at {}",
        left + 10.0
    );
    assert!(
        y >= top + 50.0 - 1.0 && y <= top + 50.0 + 12.0,
        "y {y} under the field"
    );
    assert!(w >= 200.0, "width {w}");
}

#[test]
fn choosing_login_sends_fill() {
    let mut window = window_with_login(false);
    password_field(&mut window);
    window.runtime.state.arm_login_menu();
    sent(&window.fake);

    press(&mut window.runtime, "menuitem", "ann");

    assert_eq!(
        fills(&window.fake),
        [(
            window.tab,
            ORIGIN.to_owned(),
            "ann".to_owned(),
            PASSWORD.to_owned()
        )]
    );
    assert!(window.runtime.state.login_menu.is_none());
    assert_eq!(
        window.runtime.presented_focus_key(),
        Some(crate::ui::viewport::focus_key(
            &window.runtime.state.browser
        )),
        "focus returns to the page"
    );
}

#[test]
fn fill_refuses_a_page_that_changed_origin() {
    let mut window = window_with_login(false);
    password_field(&mut window);
    let id = window
        .service
        .read(|vault| vault.logins_for(ORIGIN).next().unwrap().id)
        .unwrap();
    let tab = window.tab;
    sent(&window.fake);

    let mut filled = true;
    window.runtime.update(|state, tx| {
        state.browser.tab_mut(tab).unwrap().committed_url = "https://b.example/".into();
        state.arm_login_menu();
        filled = state.fill_login(id, tx);
    });

    assert!(!filled);
    assert!(fills(&window.fake).is_empty());
    assert!(window.runtime.state.login_menu.is_none());
}

#[test]
fn fill_menu_skips_other_origin() {
    for page in [
        "https://b.example/login",
        "http://a.example/login",
        "https://a.example:8443/login",
        "https://sub.a.example/login",
    ] {
        let mut window = window_with_login(false);
        commit(&mut window, page);
        let origin = elaris_core::permissions::PermissionStore::origin(page).unwrap();
        focus_field(
            &mut window,
            Some((&origin, LoginFieldKind::Password, FIELD)),
        );
        assert!(
            window.runtime.state.login_menu.is_none(),
            "no menu on {page}"
        );
        assert!(!shows(&window.runtime, "ann"), "no login on {page}");
        assert!(
            !has_key(&window.runtime, "password-key"),
            "no key on {page}"
        );
    }

    // A field whose document claims the saved origin while the tab shows another site, as a
    // frame would.
    let mut window = window_with_login(false);
    commit(&mut window, "https://b.example/login");
    password_field(&mut window);
    assert!(window.runtime.state.login_menu.is_none());
}

#[test]
fn fill_menu_waits_for_the_vault_to_open() {
    // A login saved in an earlier session: the file and its key exist, and the vault is closed.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("passwords.bin");
    let credentials = Credentials::memory();
    let earlier = PasswordService::with_memory_store(file.clone(), credentials.clone());
    seed(&earlier, "ann", PASSWORD);
    drop(earlier);
    let service = PasswordService::with_memory_store(file, credentials);
    let mut window = window_over(
        service,
        dir,
        false,
        AddressBarPosition::default(),
        (1080.0, 720.0),
        Env::new(false, 1.0),
    );
    assert_eq!(window.service.status(), PasswordStatus::Closed);

    // The page commits and focuses its password field at once, while the vault opens.
    for update in [
        Update::Tab(
            window.tab,
            TabUpdate::Navigation("https://a.example/login".into()),
        ),
        Update::Tab(
            window.tab,
            TabUpdate::NavigationCommitted("https://a.example/login".into()),
        ),
        Update::LoginField(
            window.tab,
            Some(LoginField {
                origin: ORIGIN.into(),
                kind: LoginFieldKind::Password,
                rect: FIELD,
            }),
        ),
    ] {
        window.fake.updates.send(update).unwrap();
    }
    settle(&mut window);

    assert_eq!(window.service.status(), PasswordStatus::Ready);
    assert!(window.runtime.state.login_menu.is_some());
    assert!(shows(&window.runtime, "ann"));
}

#[test]
fn the_field_box_turns_into_logical_pixels() {
    let mut window = window_at(
        false,
        AddressBarPosition::default(),
        (1080.0, 720.0),
        Env::new(false, 2.0),
    );
    seed(&window.service, "ann", PASSWORD);
    commit(&mut window, "https://a.example/login");

    focus_field(
        &mut window,
        Some((ORIGIN, LoginFieldKind::Password, [20, 40, 400, 60])),
    );

    assert_eq!(
        window.runtime.state.login_menu.as_ref().unwrap().anchor,
        LoginAnchor::Field([10.0, 20.0, 200.0, 30.0])
    );
}

#[test]
fn the_field_box_is_clipped_to_the_view() {
    let mut window = window_with_login(false);
    let (width, height, _) = window
        .runtime
        .state
        .browser
        .tab(window.tab)
        .unwrap()
        .engine
        .viewport
        .expect("the view has a size");

    let huge = [-50, height - 10, i32::MAX, i32::MAX];
    focus_field(&mut window, Some((ORIGIN, LoginFieldKind::Password, huge)));
    let anchor = window.runtime.state.login_menu.as_ref().unwrap().anchor;
    assert_eq!(
        anchor,
        LoginAnchor::Field([0.0, (height - 10) as f32, width as f32, 10.0])
    );

    for rect in [
        [10, 20, 0, 30],
        [10, 20, 200, -5],
        [10, height + 5, 200, 30],
        [-300, 20, 200, 30],
    ] {
        focus_field(&mut window, None);
        focus_field(&mut window, Some((ORIGIN, LoginFieldKind::Password, rect)));
        assert!(
            window.runtime.state.login_menu.is_none(),
            "no menu for a field at {rect:?}"
        );
    }
}

#[test]
fn blur_closes_fill_menu() {
    let mut window = window_with_login(false);
    password_field(&mut window);
    assert!(window.runtime.state.login_menu.is_some());

    focus_field(&mut window, None);

    assert!(window.runtime.state.login_menu.is_none());
    assert!(!shows(&window.runtime, "ann"));
}

#[test]
fn escape_closes_fill_menu() {
    let mut window = window_with_login(false);
    password_field(&mut window);
    assert!(window.runtime.state.login_menu.is_some());

    // The menu leaves the focus on the page, which takes the key first.
    window.runtime.update(|state, tx| {
        tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
    });
    window.runtime.frame(1.9);
    window.runtime.key(elaris_ui::KeyEvent {
        key: elaris_ui::Key::Escape,
        mods: elaris_ui::Mods::default(),
    });
    window.runtime.frame(2.0);

    assert!(window.runtime.state.login_menu.is_none());
}

#[test]
fn navigation_closes_fill_menu() {
    let mut window = window_with_login(false);
    password_field(&mut window);
    assert!(window.runtime.state.login_menu.is_some());

    // The page with the focused field goes; the engine reports no blur for it.
    commit(&mut window, "https://a.example/home");

    assert!(window.runtime.state.login_menu.is_none());
    assert!(!shows(&window.runtime, "ann"));
}

#[test]
fn tab_switch_closes_fill_menu() {
    let mut window = window_with_login(false);
    password_field(&mut window);
    assert!(window.runtime.state.login_menu.is_some());

    window.runtime.update(|state, _| {
        let other = state.browser.open_tab("https://b.example/").unwrap();
        state.activate(other);
    });
    settle(&mut window);

    assert!(window.runtime.state.login_menu.is_none());
}

#[test]
fn fill_menu_waits_for_the_form_picker_and_the_save_popover() {
    let mut window = window_with_login(false);
    submit(&mut window, "ada", "another-password");
    assert!(window.runtime.state.password_offers.first().unwrap().open);

    password_field(&mut window);
    assert!(
        window.runtime.state.login_menu.is_none(),
        "the popover wins"
    );

    let mut window = window_with_login(false);
    password_field(&mut window);
    assert!(window.runtime.state.login_menu.is_some());
    window
        .fake
        .updates
        .send(Update::FormPicker(
            window.tab,
            Some((
                7,
                elaris::engine_api::FormPicker::Color {
                    value: "#000000".into(),
                },
            )),
        ))
        .unwrap();
    settle(&mut window);
    assert!(window.runtime.state.form_picker.is_some());
    assert!(window.runtime.state.login_menu.is_none(), "the picker wins");
    password_field(&mut window);
    assert!(
        window.runtime.state.login_menu.is_none(),
        "none over the picker"
    );
}

#[test]
fn key_button_opens_login_menu_without_offer() {
    let mut window = window_with_login(false);
    assert!(window.runtime.state.password_offers.is_empty());
    assert!(
        has_key(&window.runtime, "password-key"),
        "the site has logins"
    );

    press(&mut window.runtime, "button", "Passwords for this site");

    let menu = window
        .runtime
        .state
        .login_menu
        .as_ref()
        .expect("a login menu");
    assert_eq!(menu.origin, ORIGIN);
    assert!(matches!(menu.anchor, LoginAnchor::KeyButton));
    assert!(shows(&window.runtime, "ann"));
    assert!(never_drawn(&window.runtime, PASSWORD));

    press(&mut window.runtime, "button", "Passwords for this site");
    assert!(
        window.runtime.state.login_menu.is_none(),
        "the key closes it again"
    );
}

#[test]
fn key_button_menu_fills_with_no_field_focused() {
    let mut window = window_with_login(false);
    assert!(
        window.runtime.state.login_menu.is_none(),
        "no field focused"
    );
    press(&mut window.runtime, "button", "Passwords for this site");
    sent(&window.fake);

    press(&mut window.runtime, "menuitem", "ann");

    // The page fills its first login form when no login field has the focus.
    assert_eq!(
        fills(&window.fake),
        [(
            window.tab,
            ORIGIN.to_owned(),
            "ann".to_owned(),
            PASSWORD.to_owned()
        )]
    );
    assert!(window.runtime.state.login_menu.is_none());
}

/// Whether a screen reader could read `text` anywhere in the window.
fn read_aloud(runtime: &Runtime<AppState>, text: &str) -> bool {
    runtime.accessibility_json().to_string().contains(text)
}

#[test]
fn screen_readers_skip_the_fill_menu_mask() {
    let mut window = window_with_login(false);
    password_field(&mut window);
    assert!(shows(&window.runtime, crate::ui::passwords::MASK));

    assert!(read_aloud(&window.runtime, "ann"));
    assert!(!read_aloud(&window.runtime, crate::ui::passwords::MASK));
}

#[test]
fn a_login_without_a_username_reads_no_username() {
    let mut window = window(false);
    seed(&window.service, "", PASSWORD);
    commit(&mut window, "https://a.example/login");
    password_field(&mut window);
    assert!(
        window.runtime.elements().iter().any(|element| {
            !element.exiting
                && element.role == "menuitem"
                && element.label.as_deref() == Some("No username")
        }),
        "the fill menu row is labelled"
    );

    open_password_settings(&mut window);
    assert!(shows(&window.runtime, "No username"));
}

#[test]
fn manage_passwords_opens_settings() {
    let mut window = window_with_login(false);
    password_field(&mut window);

    press(&mut window.runtime, "menuitem", "Manage passwords");

    assert!(window.runtime.state.login_menu.is_none());
    let active = window.runtime.state.browser.active_tab().unwrap();
    assert_eq!(
        active.internal.as_ref().and_then(|route| route.page()),
        Some(elaris_session::internal::InternalPage::Settings)
    );
    assert_eq!(
        active.internal.as_ref().and_then(|route| route.section()),
        Some("passwords")
    );
    assert_eq!(
        window.runtime.state.settings_category(),
        "settings-passwords"
    );
}

#[test]
fn private_window_never_fills() {
    let mut window = window_with_login(true);
    password_field(&mut window);

    assert!(window.runtime.state.login_menu.is_none());
    assert!(!has_key(&window.runtime, "password-key"));
    assert!(!shows(&window.runtime, "ann"));
    let mut filled = true;
    window
        .runtime
        .update(|state, tx| filled = state.fill_login(1, tx));
    assert!(!filled);
    assert!(fills(&window.fake).is_empty());
}

/// Focuses the page, as a click into one of its fields does.
fn focus_page(window: &mut Window) {
    window.runtime.update(|state, tx| {
        tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
    });
    settle(window);
}

#[test]
fn a_page_press_reaches_the_page_through_the_fill_menu() {
    let mut window = window_with_login(false);
    focus_page(&mut window);
    password_field(&mut window);
    assert!(window.runtime.state.login_menu.is_some());
    sent(&window.fake);

    // A press on the page beside the menu, such as on the next field or the Sign in button.
    let [left, top] = crate::ui::viewport::page_origin(&window.runtime.state);
    let (x, y) = (left + 600.0, top + 400.0);
    window.runtime.pointer_move(x, y);
    window.runtime.pointer_down(x, y);
    window.runtime.pointer_up(x, y);
    window.runtime.frame(2.0);

    let tab = window.tab;
    let kinds: Vec<_> = sent(&window.fake)
        .into_iter()
        .filter_map(|command| match command {
            Command::View(id, ViewCommand::Mouse(event)) if id == tab => Some(event.kind),
            _ => None,
        })
        .collect();
    assert!(
        kinds.contains(&elaris::engine_api::MouseKind::Down)
            && kinds.contains(&elaris::engine_api::MouseKind::Up),
        "the page gets the press: {kinds:?}"
    );
}

#[test]
fn chrome_focus_closes_fill_menu() {
    let mut window = window_with_login(false);
    focus_page(&mut window);
    password_field(&mut window);
    assert!(window.runtime.state.login_menu.is_some());

    press(&mut window.runtime, "button", "Search or type a URL");
    settle(&mut window);

    assert!(window.runtime.state.login_menu.is_none());
    assert!(!shows(&window.runtime, "ann"));
}

#[test]
fn a_press_on_a_row_survives_a_poll_before_release() {
    let mut window = window_with_login(false);
    focus_page(&mut window);
    password_field(&mut window);
    sent(&window.fake);
    let [x, y, w, h] = window
        .runtime
        .elements()
        .into_iter()
        .find(|element| {
            !element.exiting
                && element.role == "menuitem"
                && element.label.as_deref() == Some("ann")
        })
        .expect("the row")
        .rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    window.runtime.state.arm_login_menu();

    window.runtime.pointer_down(x, y);
    // The app polls every frame, so one may run while the button is held.
    window
        .runtime
        .update_if(|state, tx| crate::app::poll(state, 3.0, tx));
    window.runtime.frame(3.0);
    window.runtime.pointer_up(x, y);
    window.runtime.frame(3.1);

    assert_eq!(fills(&window.fake).len(), 1, "the chosen login is filled");
}

// Settings → Passwords: the saved logins and the sites never saved, with their actions.

const SETTINGS: &str = "elaris://settings/passwords";
/// The logins [`seed_settings`] saves, by id: origin, username and password.
const SAVED: [(&str, &str, &str); 3] = [
    ("https://a.example", "ada@example.com", "ada-secret-1"),
    ("https://mail.example.org", "grace", "grace-secret-2"),
    ("http://b.example:8080", "linus", "linus-secret-3"),
];
const NEVER: &str = "https://news.example";

/// Three saved logins on three sites, and one site never saved, as earlier visits would leave.
pub(super) fn seed_settings(service: &PasswordService) {
    service.change(|vault| {
        for (at, (origin, username, password)) in (1..).zip(SAVED) {
            vault.save(origin, username, Secret::new(password.to_owned()), at);
        }
        vault.never(NEVER);
    });
    service.flush();
    assert_eq!(service.status(), PasswordStatus::Ready);
}

/// Opens Settings at the Passwords page in a new tab, then polls as the window would.
fn open_password_settings(window: &mut Window) {
    window.runtime.update(|state, _| {
        let id = state.browser.open_tab(SETTINGS).unwrap();
        state.browser.activate_tab(id);
    });
    settle(window);
}

/// A window showing Settings → Passwords over three saved logins and one never site.
fn settings_window() -> Window {
    let mut window = window(false);
    seed_settings(&window.service);
    open_password_settings(&mut window);
    window
}

fn click_key(window: &mut Window, key: &str) {
    let ([x, y, w, h], _) = window
        .runtime
        .presented(key)
        .unwrap_or_else(|| panic!("no {key}"));
    window.runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    window.runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    window.runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    // The press may run on the next frame; it must have run before the poll and the flush, or
    // a vault change it asks for could land after them.
    for step in 1..4 {
        window.runtime.frame(0.1 + f64::from(step) * 0.016);
    }
    settle(window);
}

/// Every saved login, by id: origin, username and password.
fn saved(service: &PasswordService) -> Vec<(u64, String, String, String)> {
    service
        .read(|vault| {
            vault
                .logins()
                .iter()
                .map(|login| {
                    (
                        login.id,
                        login.origin.clone(),
                        login.username.clone(),
                        login.password.unseal().expose().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn rows(runtime: &Runtime<AppState>) -> Vec<u64> {
    (1..=3)
        .filter(|id| has_key(runtime, &format!("password-{id}")))
        .collect()
}

/// The keys of the revealed passwords the page draws.
fn revealed_keys(runtime: &Runtime<AppState>) -> Vec<String> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.key)
        .filter(|key| key.ends_with("-secret"))
        .collect()
}

/// Checks that `id`'s password, and only it, is revealed: the page lists it with that login
/// alone, and draws it once, as secure text inside the login's row that no text, label or
/// accessibility read can return.
fn assert_revealed(runtime: &Runtime<AppState>, id: u64, secret: &str) {
    let crate::app::PasswordPage::Ready { logins, .. } = runtime.state.password_page() else {
        panic!("the vault is open");
    };
    let shown: Vec<_> = logins
        .iter()
        .filter_map(|login| {
            login
                .revealed
                .as_ref()
                .map(|password| (login.id, password.expose().to_owned()))
        })
        .collect();
    assert_eq!(
        shown,
        [(id, secret.to_owned())],
        "only the revealed login has its password"
    );

    let row = format!("password-{id}");
    let key = format!("{row}-secret");
    assert_eq!(
        revealed_keys(runtime),
        std::slice::from_ref(&key),
        "one password is drawn"
    );
    let element = runtime
        .elements()
        .into_iter()
        .find(|element| !element.exiting && element.key.as_deref() == Some(key.as_str()))
        .expect("the revealed password");
    assert!(
        runtime.element_is_secure(&element.path),
        "drawn as secure text"
    );
    assert_eq!(element.text, None, "secure text has no readable content");
    assert_eq!(element.text_size, None, "secure text has no cached layout");
    let ([rx, ry, rw, rh], _) = runtime.presented(&row).expect("the login's row");
    let [x, y, w, h] = element.rect;
    assert!(
        w > 0.0 && x >= rx && y >= ry && x + w <= rx + rw + 0.5 && y + h <= ry + rh + 0.5,
        "drawn inside its own row"
    );
    assert!(never_drawn(runtime, secret), "no text or label carries it");
    let dumped = format!("{element:?} {:?}", runtime.elements());
    assert!(!dumped.contains(secret), "Debug output never carries it");
}

#[test]
fn settings_lists_saved_logins() {
    let window = settings_window();

    assert_eq!(rows(&window.runtime), [1, 2, 3]);
    for host in ["a.example", "mail.example.org", "http://b.example:8080"] {
        assert!(shows(&window.runtime, host), "{host}");
    }
    for (_, username, password) in SAVED {
        assert!(shows(&window.runtime, username), "{username}");
        assert!(
            never_drawn(&window.runtime, password),
            "{username}'s password"
        );
    }
    assert!(shows(&window.runtime, "Never saved"));
    assert!(shows(&window.runtime, "news.example"));
}

#[test]
fn screen_readers_skip_the_settings_mask() {
    let window = settings_window();
    assert!(shows(&window.runtime, crate::ui::passwords::MASK));

    assert!(read_aloud(&window.runtime, "grace"));
    assert!(!read_aloud(&window.runtime, crate::ui::passwords::MASK));
}

#[test]
fn showing_the_page_opens_the_vault() {
    let mut window = window(false);
    window.runtime.update(|state, _| {
        let id = state.browser.open_tab(SETTINGS).unwrap();
        state.browser.activate_tab(id);
    });
    for step in 1..10 {
        window.runtime.frame(0.1 + f64::from(step) * 0.016);
    }
    assert_eq!(window.service.status(), PasswordStatus::Closed);
    assert!(shows(&window.runtime, "Opening\u{2026}"));

    settle(&mut window);

    assert_eq!(window.service.status(), PasswordStatus::Ready);
    assert!(!shows(&window.runtime, "Opening\u{2026}"));
    assert!(shows(&window.runtime, "Saved passwords appear here."));
}

#[test]
fn settings_filter_matches_username_and_host() {
    let mut window = settings_window();
    let filter = |window: &mut Window, query: &str| {
        window.runtime.update(|state, _| {
            state.password_filter.clear();
            state.password_filter.insert(query);
        });
        settle(window);
        rows(&window.runtime)
    };

    assert_eq!(filter(&mut window, "GRACE"), [2]);
    assert_eq!(filter(&mut window, "mail.example"), [2]);
    assert_eq!(filter(&mut window, "b.example"), [3]);
    assert_eq!(filter(&mut window, "example"), [1, 2, 3]);
    assert_eq!(filter(&mut window, "nobody"), Vec::<u64>::new());
    assert!(shows(
        &window.runtime,
        "No saved password matches the filter."
    ));
    assert!(
        never_drawn(&window.runtime, "secret"),
        "a filter never matches or shows a password"
    );
    assert_eq!(filter(&mut window, "secret"), Vec::<u64>::new());
}

#[test]
fn delete_removes_login() {
    let mut window = settings_window();

    click_key(&mut window, "password-1-delete");

    assert_eq!(
        saved(&window.service)
            .into_iter()
            .map(|(id, ..)| id)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(rows(&window.runtime), [2, 3]);
}

/// The saved login's created and updated times.
fn times(service: &PasswordService, username: &str) -> Option<(i64, i64)> {
    service
        .read(|vault| {
            vault
                .logins()
                .iter()
                .find(|login| login.username == username)
                .map(|login| (login.created_ms, login.updated_ms))
        })
        .flatten()
}

/// The toast with an action that is up, by id.
fn undo_toast(window: &Window) -> Option<u64> {
    window
        .runtime
        .state
        .toasts
        .shown
        .iter()
        .find(|shown| shown.toast.action.is_some())
        .map(|shown| shown.id)
}

#[test]
fn undo_puts_a_deleted_login_back() {
    let mut window = settings_window();
    let (_, origin, username, password) = saved(&window.service).remove(1);
    let created = times(&window.service, &username).expect("a saved login");

    click_key(&mut window, "password-2-delete");
    assert!(
        !saved(&window.service)
            .iter()
            .any(|login| login.2 == username),
        "deleted"
    );
    assert!(shows(&window.runtime, "Deleted password"));
    assert!(
        never_drawn(&window.runtime, &password),
        "the toast never draws the password"
    );

    press(&mut window.runtime, "button", "Undo");
    settle(&mut window);

    let restored = saved(&window.service);
    assert_eq!(restored.len(), SAVED.len());
    let (_, back_origin, back_username, back_password) = restored
        .into_iter()
        .find(|login| login.2 == username)
        .expect("the login is back");
    assert_eq!(
        (back_origin, back_username, back_password),
        (origin, username.clone(), password)
    );
    assert_eq!(times(&window.service, &username), Some(created));
    assert!(undo_toast(&window).is_none());
}

#[test]
fn a_deleted_login_stays_deleted_once_the_toast_goes() {
    let mut window = settings_window();
    click_key(&mut window, "password-2-delete");
    assert!(undo_toast(&window).is_some());

    window
        .runtime
        .update_if(|state, tx| crate::app::poll(state, 60.0, tx));
    settle(&mut window);

    assert!(undo_toast(&window).is_none(), "the toast expired");
    assert_eq!(
        saved(&window.service)
            .into_iter()
            .map(|(id, ..)| id)
            .collect::<Vec<_>>(),
        [1, 3]
    );
}

#[test]
fn edit_changes_username_and_password() {
    let mut window = settings_window();

    click_key(&mut window, "password-2-edit");
    let edit = window
        .runtime
        .state
        .password_edit
        .as_ref()
        .expect("an edit");
    assert_eq!(edit.id, 2);
    assert_eq!(edit.username.text, "grace");
    assert!(edit.password.is_secure());
    assert!(
        edit.password.text.is_empty(),
        "the old password is never put in the field"
    );
    window.runtime.update(|state, _| {
        let edit = state.password_edit.as_mut().unwrap();
        edit.username.replace_text("grace.hopper");
        edit.password.insert("new-secret-9");
    });
    settle(&mut window);
    assert!(
        never_drawn(&window.runtime, "new-secret-9"),
        "the password field draws bullets"
    );
    click_key(&mut window, "password-edit-save");

    assert!(window.runtime.state.password_edit.is_none());
    let (_, origin, username, password) = saved(&window.service).remove(1);
    assert_eq!(
        (origin.as_str(), username.as_str(), password.as_str()),
        ("https://mail.example.org", "grace.hopper", "new-secret-9")
    );

    // Saving with the password left empty keeps the password.
    click_key(&mut window, "password-2-edit");
    window.runtime.update(|state, _| {
        let edit = state.password_edit.as_mut().unwrap();
        edit.username.replace_text("grace");
    });
    click_key(&mut window, "password-edit-save");
    let (_, _, username, password) = saved(&window.service).remove(1);
    assert_eq!(
        (username.as_str(), password.as_str()),
        ("grace", "new-secret-9")
    );
}

#[test]
fn an_edit_after_the_edit_form_went_is_dropped() {
    let mut window = settings_window();
    click_key(&mut window, "password-2-edit");
    let state = &mut window.runtime.state;
    assert_eq!(state.password_edit_username().text, "grace");

    // A poll drops the edit, as when the login went, before an edit a field queued lands.
    state.password_edit = None;
    state.password_edit_username().insert("x");
    state.password_edit_password().insert("y");

    assert!(state.password_edit.is_none());
    settle(&mut window);
    assert_eq!(
        saved(&window.service)
            .into_iter()
            .map(|(_, _, username, _)| username)
            .collect::<Vec<_>>(),
        SAVED.map(|(_, username, _)| username.to_owned())
    );
}

#[test]
fn edit_rejects_duplicate_username() {
    let mut window = settings_window();
    window.service.change(|vault| {
        vault.save(
            "https://a.example",
            "bob",
            Secret::new("bob-secret".into()),
            4,
        );
    });
    settle(&mut window);
    let before = saved(&window.service);

    click_key(&mut window, "password-4-edit");
    window.runtime.update(|state, _| {
        let edit = state.password_edit.as_mut().unwrap();
        edit.username.replace_text("ada@example.com");
        edit.password.insert("other-secret");
    });
    settle(&mut window);
    window.runtime.update(|state, _| state.save_password_edit());
    settle(&mut window);

    assert_eq!(saved(&window.service), before, "nothing changes");
    assert!(
        window.runtime.state.password_edit.is_some(),
        "the form stays to be corrected"
    );
    assert!(shows(
        &window.runtime,
        "Another saved login for this site has this username."
    ));
}

#[test]
fn forget_never_removes_site() {
    let mut window = settings_window();

    click_key(&mut window, "password-never-https://news.example-remove");

    let never = window
        .service
        .read(|vault| vault.never_list().map(str::to_owned).collect::<Vec<_>>())
        .unwrap();
    assert!(never.is_empty());
    assert!(!shows(&window.runtime, "news.example"));
    assert!(
        !shows(&window.runtime, "Never saved"),
        "an empty list hides"
    );
}

#[test]
fn copy_uses_secret_clipboard() {
    let mut window = settings_window();
    let clipboard = elaris_ui::clipboard::memory();
    window.runtime.use_clipboard(&clipboard);

    click_key(&mut window, "password-2-copy");

    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("grace-secret-2")
    );
    assert!(never_drawn(&window.runtime, "grace-secret-2"));
    // Only a secret copy is cleared as one: a plain copy would stay on the clipboard.
    window.runtime.update(|_, tx| tx.clear_secret_clipboard());
    assert_eq!(clipboard.content(), None, "the copy was a secret copy");
}

#[test]
fn reveal_shows_one_password_only_in_its_row() {
    let mut window = settings_window();

    click_key(&mut window, "password-1-reveal");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        Some(1)
    );
    assert_revealed(&window.runtime, 1, "ada-secret-1");

    click_key(&mut window, "password-2-reveal");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        Some(2)
    );
    assert_revealed(&window.runtime, 2, "grace-secret-2");

    click_key(&mut window, "password-2-reveal");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None,
        "it toggles"
    );
    assert!(revealed_keys(&window.runtime).is_empty());
}

#[test]
fn revealed_password_hides_when_leaving_page() {
    let mut window = settings_window();
    click_key(&mut window, "password-1-reveal");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        Some(1)
    );

    window
        .runtime
        .update(|state, _| state.show_settings_category("settings-general"));
    settle(&mut window);
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None
    );

    window
        .runtime
        .update(|state, _| state.show_settings_category("settings-passwords"));
    settle(&mut window);
    assert!(revealed_keys(&window.runtime).is_empty());
}

#[test]
fn revealed_password_hides_when_the_vault_changes() {
    let mut window = settings_window();
    click_key(&mut window, "password-1-reveal");

    window
        .service
        .change(|vault| vault.never("https://other.example"));
    settle(&mut window);
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None
    );

    click_key(&mut window, "password-2-reveal");
    click_key(&mut window, "password-2-delete");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None
    );
    assert!(revealed_keys(&window.runtime).is_empty());
}

#[test]
fn unavailable_store_shows_reason() {
    let dir = tempfile::tempdir().unwrap();
    // Production refuses a store that forgets the key at exit, as a headless session's does.
    let service = PasswordService::new(dir.path().join("passwords.bin"), Credentials::memory());
    let mut window = window_over(
        service,
        dir,
        false,
        AddressBarPosition::default(),
        (1080.0, 720.0),
        Env::new(false, 1.0),
    );
    open_password_settings(&mut window);

    assert!(shows(
        &window.runtime,
        "Elaris can\u{2019}t open saved passwords right now: the system keyring is not available in this session."
    ));
    assert!(has_key(&window.runtime, "password-retry"));
}

#[test]
fn private_window_shows_private_copy() {
    let mut window = window(true);
    seed_settings(&window.service);
    open_password_settings(&mut window);

    assert!(shows(
        &window.runtime,
        "Saved passwords are not available in a private window."
    ));
    assert_eq!(rows(&window.runtime), Vec::<u64>::new());
    for (_, username, _) in SAVED {
        assert!(!shows(&window.runtime, username), "{username}");
    }
}

// Revealing or copying a saved password asks for the device owner first (macOS); the answer may
// come long after the press, from another thread.

use crate::platform::local_auth::test::{answer_held, hold_answers, set_authenticator};
use std::cell::RefCell;

thread_local! {
    /// The reasons the device owner was asked with, in order.
    static ASKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn deny(reason: &str) -> bool {
    ASKED.with_borrow_mut(|asked| asked.push(reason.to_owned()));
    false
}

fn approve(reason: &str) -> bool {
    ASKED.with_borrow_mut(|asked| asked.push(reason.to_owned()));
    true
}

fn asked() -> Vec<String> {
    ASKED.take()
}

#[test]
fn reveal_waits_for_authentication() {
    let mut window = settings_window();
    let clipboard = elaris_ui::clipboard::memory();
    window.runtime.use_clipboard(&clipboard);
    set_authenticator(deny);

    click_key(&mut window, "password-1-reveal");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None
    );
    assert!(revealed_keys(&window.runtime).is_empty());

    click_key(&mut window, "password-2-copy");
    assert_eq!(clipboard.content(), None, "nothing was copied");
    assert!(
        !shows(&window.runtime, "Copied password"),
        "no toast says it was"
    );

    assert_eq!(
        asked(),
        ["reveal a saved password", "copy a saved password"]
    );
}

#[test]
fn reveal_proceeds_after_authentication() {
    let mut window = settings_window();
    set_authenticator(approve);

    click_key(&mut window, "password-1-reveal");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        Some(1)
    );
    assert_revealed(&window.runtime, 1, "ada-secret-1");

    click_key(&mut window, "password-1-reveal");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None,
        "it hides"
    );
    assert_eq!(asked(), ["reveal a saved password"], "hiding asks nothing");
}

#[test]
fn a_late_answer_reveals_on_the_next_poll_and_covers_the_next_minute() {
    let mut window = settings_window();
    let clipboard = elaris_ui::clipboard::memory();
    window.runtime.use_clipboard(&clipboard);
    hold_answers();

    click_key(&mut window, "password-1-reveal");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None,
        "not yet"
    );
    // The system's reply comes on a thread of its own.
    std::thread::scope(|scope| {
        scope.spawn(|| assert_eq!(answer_held(true), 0, "held on the asking thread"));
    });
    assert_eq!(answer_held(true), 1);
    settle(&mut window);
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        Some(1)
    );
    assert_revealed(&window.runtime, 1, "ada-secret-1");

    // The yes covers the next minute: the copy asks nothing.
    click_key(&mut window, "password-2-copy");
    assert_eq!(answer_held(true), 0);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some("grace-secret-2")
    );

    // Once the minute is up, the next action asks again.
    window.runtime.state.password_auth_until = Some(std::time::Instant::now());
    click_key(&mut window, "password-1-copy");
    assert_eq!(answer_held(true), 1);
}

#[test]
fn a_late_refusal_does_nothing() {
    let mut window = settings_window();
    let clipboard = elaris_ui::clipboard::memory();
    window.runtime.use_clipboard(&clipboard);
    hold_answers();

    click_key(&mut window, "password-1-reveal");
    assert_eq!(answer_held(false), 1);
    settle(&mut window);
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None
    );

    click_key(&mut window, "password-2-copy");
    assert_eq!(answer_held(false), 1);
    settle(&mut window);
    assert_eq!(clipboard.content(), None);
}

#[test]
fn one_question_at_a_time() {
    let mut window = settings_window();
    hold_answers();

    click_key(&mut window, "password-1-reveal");
    click_key(&mut window, "password-2-reveal");
    assert_eq!(answer_held(true), 1, "a second press asks nothing more");
    settle(&mut window);
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        Some(1)
    );
}

#[test]
fn an_answer_after_leaving_the_page_is_dropped() {
    let mut window = settings_window();
    hold_answers();
    click_key(&mut window, "password-1-reveal");

    window
        .runtime
        .update(|state, _| state.show_settings_category("settings-general"));
    settle(&mut window);
    window
        .runtime
        .update(|state, _| state.show_settings_category("settings-passwords"));
    settle(&mut window);
    assert_eq!(answer_held(true), 1);
    settle(&mut window);

    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None
    );
    assert!(revealed_keys(&window.runtime).is_empty());
}

#[test]
fn an_answer_for_a_deleted_login_is_dropped() {
    let mut window = settings_window();
    let clipboard = elaris_ui::clipboard::memory();
    window.runtime.use_clipboard(&clipboard);
    hold_answers();

    click_key(&mut window, "password-1-reveal");
    window.service.change(|vault| {
        vault.delete(1);
    });
    settle(&mut window);
    assert_eq!(answer_held(true), 1);
    settle(&mut window);
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        None
    );

    window.runtime.state.password_auth_until = None;
    click_key(&mut window, "password-2-copy");
    window.service.change(|vault| {
        vault.delete(2);
    });
    settle(&mut window);
    assert_eq!(answer_held(true), 1);
    settle(&mut window);
    assert_eq!(clipboard.content(), None);
}

#[test]
fn clear_data_keeps_passwords_by_default() {
    use elaris_core::settings::BrowsingDataKind;

    let mut window = window(false);
    seed(&window.service, "ada", PASSWORD);
    window
        .service
        .change(|vault| vault.never("https://b.example"));
    window.runtime.update_if(|state, tx| {
        state.open_clear_data();
        assert!(
            !state
                .clear_data
                .unwrap()
                .selected(BrowsingDataKind::Passwords)
        );
        state.confirm_clear_data(tx);
        true
    });
    window.service.flush();
    assert_eq!(
        window
            .service
            .read(|vault| (vault.logins().len(), vault.never_list().count())),
        Some((1, 1))
    );
}

#[test]
fn clear_data_passwords_kind_clears_vault() {
    use elaris_core::settings::BrowsingDataKind;

    let mut window = window(false);
    seed(&window.service, "ada", PASSWORD);
    window
        .service
        .change(|vault| vault.never("https://b.example"));
    window.runtime.update_if(|state, tx| {
        state.open_clear_data();
        state.update_clear_data(|dialog| {
            dialog.range = crate::app::ClearRange::LastHour;
            dialog.toggle(BrowsingDataKind::Passwords);
        });
        state.confirm_clear_data(tx);
        true
    });
    window.service.flush();
    assert_eq!(
        window
            .service
            .read(|vault| (vault.logins().len(), vault.never_list().count())),
        Some((0, 0))
    );
}

// Offers per tab, their lifetime, plain http sites, and the save popover without a scrim.

#[test]
fn each_tab_keeps_its_own_offer() {
    let mut window = window(false);
    let first = window.tab;
    let mut second = None;
    window
        .runtime
        .update(|state, _| second = state.browser.open_tab("https://a.example/other").ok());
    let second = second.unwrap();
    submit(&mut window, "ada", PASSWORD);
    window
        .fake
        .updates
        .send(Update::LoginSubmitted(
            second,
            login("grace", "grace-password"),
        ))
        .unwrap();
    settle(&mut window);

    let offers: Vec<_> = window
        .runtime
        .state
        .password_offers
        .iter()
        .map(|offer| (offer.tab, offer.username.text.clone()))
        .collect();
    assert_eq!(
        offers,
        [(first, "ada".to_owned()), (second, "grace".to_owned())]
    );

    // A new submit in a tab replaces that tab's offer only.
    submit(&mut window, "ada2", PASSWORD);
    assert_eq!(window.runtime.state.password_offers.len(), 2);
    assert_eq!(
        window
            .runtime
            .state
            .password_offer(first)
            .unwrap()
            .username
            .text,
        "ada2"
    );
    window.runtime.update(|state, tx| {
        state.arm_password_offers();
        state.accept_password_offer(second, tx);
    });
    window.service.flush();
    assert_eq!(
        logins(&window.service),
        [("grace".into(), "grace-password".into())]
    );
    assert!(window.runtime.state.password_offer(first).is_some());
}

#[test]
fn an_offer_goes_after_a_few_minutes() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    window.runtime.state.password_offers[0].age_by(std::time::Duration::from_secs(5 * 60));
    settle(&mut window);
    assert!(window.runtime.state.password_offers.is_empty());
    assert!(!has_key(&window.runtime, "password-key"));
}

#[test]
fn a_closed_offer_goes_once_its_tab_leaves_the_site() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    commit(&mut window, "https://b.example/");
    assert!(
        !window.runtime.state.password_offers.is_empty(),
        "an open popover keeps it"
    );
    commit(&mut window, "https://a.example/home");
    press(&mut window.runtime, "button", "Passwords for this site");
    assert!(!window.runtime.state.password_offers[0].open);
    commit(&mut window, "https://b.example/");
    assert!(window.runtime.state.password_offers.is_empty());
}

#[test]
fn a_page_press_closes_the_popover_and_reaches_the_page() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    assert!(shows(&window.runtime, "Save password for a.example?"));
    sent(&window.fake);

    let [left, top] = crate::ui::viewport::page_origin(&window.runtime.state);
    window.runtime.pointer_down(left + 300.0, top + 300.0);
    window.runtime.pointer_up(left + 300.0, top + 300.0);
    settle(&mut window);

    assert!(!window.runtime.state.password_offers[0].open, "closed");
    assert!(
        has_key(&window.runtime, "password-key"),
        "kept behind the key"
    );
    assert!(
        sent(&window.fake)
            .iter()
            .any(|command| matches!(command, Command::View(_, ViewCommand::Mouse(_)))),
        "the press reached the page"
    );
}

#[test]
fn escape_closes_the_popover_and_keeps_the_offer() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    let mut closed = false;
    window
        .runtime
        .update(|state, _| closed = crate::ui::components::menu::escape(state));
    assert!(closed);
    assert!(!window.runtime.state.password_offers[0].open);
}

#[test]
fn http_logins_name_the_whole_origin_and_warn() {
    let mut window = window(false);
    commit(&mut window, "http://a.example/login");
    window
        .fake
        .updates
        .send(Update::LoginSubmitted(
            window.tab,
            SubmittedLogin::from_parts("http://a.example", "ada", PASSWORD.as_bytes(), b"")
                .unwrap(),
        ))
        .unwrap();
    settle(&mut window);
    assert!(shows(
        &window.runtime,
        "Save password for http://a.example?"
    ));
    assert!(window.runtime.elements().iter().any(|element| {
        element
            .text
            .as_deref()
            .is_some_and(|text| text.starts_with("This site isn\u{2019}t secure"))
    }));
}

#[test]
fn an_http_field_opens_no_menu_by_itself() {
    let mut window = window(false);
    window.service.change(|vault| {
        vault.save(
            "http://a.example",
            "ann",
            Secret::new(PASSWORD.to_owned()),
            1,
        );
    });
    window.service.flush();
    commit(&mut window, "http://a.example/login");
    focus_field(
        &mut window,
        Some(("http://a.example", LoginFieldKind::Password, FIELD)),
    );
    assert!(window.runtime.state.login_menu.is_none());

    // The key button still offers the site's logins, and says the site isn't secure.
    press(&mut window.runtime, "button", "Passwords for this site");
    assert!(window.runtime.state.login_menu.is_some());
    assert!(window.runtime.state.login_menu_insecure());
    assert!(shows(
        &window.runtime,
        "Not secure: others on the network can see what you send"
    ));
}

#[test]
fn the_field_menu_takes_no_choice_in_its_first_moment() {
    let mut window = window_with_login(false);
    password_field(&mut window);
    sent(&window.fake);
    let mut filled = true;
    window
        .runtime
        .update(|state, tx| filled = state.fill_login(1, tx));
    assert!(!filled);
    assert!(fills(&window.fake).is_empty());
    assert!(window.runtime.state.login_menu.is_some(), "still open");

    window.runtime.state.arm_login_menu();
    window
        .runtime
        .update(|state, tx| filled = state.fill_login(1, tx));
    assert!(filled);
    assert_eq!(fills(&window.fake).len(), 1);
}

#[test]
fn a_menu_under_a_field_fills_only_the_focused_field() {
    let mut window = window_with_login(false);
    password_field(&mut window);
    window.runtime.state.arm_login_menu();
    sent(&window.fake);
    press(&mut window.runtime, "menuitem", "ann");
    let focused_only: Vec<bool> = sent(&window.fake)
        .into_iter()
        .filter_map(|command| match command {
            Command::View(_, ViewCommand::FillLogin { focused_only, .. }) => Some(focused_only),
            _ => None,
        })
        .collect();
    assert_eq!(focused_only, [true]);
}

#[test]
fn turning_the_password_manager_off_stops_offers_and_fills() {
    let mut window = window_with_login(false);
    window
        .runtime
        .update(|state, _| state.set_password_manager(false));
    submit(&mut window, "ada", PASSWORD);
    assert!(window.runtime.state.password_offers.is_empty());
    password_field(&mut window);
    assert!(window.runtime.state.login_menu.is_none());
    assert!(!has_key(&window.runtime, "password-key"));
    // Saved logins stay.
    assert_eq!(logins(&window.service).len(), 1);
}

#[test]
fn fills_ask_the_device_owner_where_the_system_prompt_is_quick() {
    use crate::platform::local_auth::test::set_gates_fill;
    set_gates_fill(true);
    set_authenticator(deny);
    let mut window = window_with_login(false);
    password_field(&mut window);
    window.runtime.state.arm_login_menu();
    sent(&window.fake);
    press(&mut window.runtime, "menuitem", "ann");
    assert!(fills(&window.fake).is_empty(), "refused");
    assert_eq!(asked(), ["fill a saved password"]);

    set_authenticator(approve);
    password_field(&mut window);
    window.runtime.state.arm_login_menu();
    press(&mut window.runtime, "menuitem", "ann");
    assert_eq!(fills(&window.fake).len(), 1);
    assert_eq!(asked(), ["fill a saved password"]);
    set_gates_fill(false);
}

#[test]
fn edit_and_delete_ask_the_device_owner() {
    let mut window = settings_window();
    set_authenticator(deny);
    click_key(&mut window, "password-1-edit");
    assert!(window.runtime.state.password_edit.is_none());
    click_key(&mut window, "password-1-delete");
    assert_eq!(saved(&window.service).len(), SAVED.len());
    assert_eq!(
        asked(),
        ["change a saved password", "delete a saved password"]
    );
}

#[test]
fn a_revealed_password_hides_after_a_while_and_when_the_window_loses_focus() {
    let mut window = settings_window();
    click_key(&mut window, "password-1-reveal");
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        Some(1)
    );
    if let Some((_, shown)) = &mut window.runtime.state.revealed_password {
        *shown -= std::time::Duration::from_secs(30);
    }
    settle(&mut window);
    assert_eq!(window.runtime.state.revealed_password, None);

    window.runtime.state.password_auth_until = None;
    click_key(&mut window, "password-1-reveal");
    assert!(window.runtime.state.revealed_password.is_some());
    window.runtime.state.browser.set_window_focus(false);
    settle(&mut window);
    assert_eq!(window.runtime.state.revealed_password, None);
    assert!(revealed_keys(&window.runtime).is_empty());
}

#[test]
fn a_password_revealed_while_the_system_prompt_has_focus_waits_for_the_window() {
    let mut window = settings_window();
    window.runtime.state.browser.set_window_focus(false);
    click_key(&mut window, "password-1-reveal");
    settle(&mut window);
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        Some(1)
    );

    window.runtime.state.browser.set_window_focus(true);
    settle(&mut window);
    assert!(window.runtime.state.revealed_password.is_some());
    window.runtime.state.browser.set_window_focus(false);
    settle(&mut window);
    assert_eq!(window.runtime.state.revealed_password, None);
}

#[test]
fn without_a_system_prompt_elaris_asks_for_the_account_password() {
    use crate::platform::local_auth::{Method, test::set_method};
    set_method(Method::Password);
    set_authenticator(|password| password == "right");
    let mut window = settings_window();

    click_key(&mut window, "password-1-reveal");
    assert!(window.runtime.state.password_auth_prompt.is_some());
    assert!(shows(&window.runtime, "Confirm it\u{2019}s you"));
    assert_eq!(window.runtime.state.revealed_password, None);

    window.runtime.update(|state, _| {
        state.auth_prompt_password().insert("wrong");
        state.submit_auth_prompt();
    });
    settle(&mut window);
    assert!(
        window
            .runtime
            .state
            .password_auth_prompt
            .as_ref()
            .unwrap()
            .failed
    );
    assert!(shows(&window.runtime, "That password isn\u{2019}t right."));
    assert_eq!(window.runtime.state.revealed_password, None);

    window.runtime.update(|state, _| {
        state.auth_prompt_password().insert("right");
        state.submit_auth_prompt();
    });
    settle(&mut window);
    assert!(window.runtime.state.password_auth_prompt.is_none());
    assert_eq!(
        window.runtime.state.revealed_password.map(|(id, _)| id),
        Some(1)
    );
    set_method(Method::System);
}

#[test]
fn where_nothing_can_check_the_owner_nothing_shows() {
    use crate::platform::local_auth::{Method, test::set_method};
    set_method(Method::Unavailable);
    let mut window = settings_window();
    click_key(&mut window, "password-1-reveal");
    assert_eq!(window.runtime.state.revealed_password, None);
    assert!(shows(&window.runtime, crate::app::passwords::CANT_CHECK));
    set_method(Method::System);
}

#[test]
fn a_clear_takes_the_undo_of_deleted_passwords_away() {
    let mut window = settings_window();
    click_key(&mut window, "password-2-delete");
    let undo = undo_toast(&window).expect("an undo");
    window.runtime.update(|state, tx| {
        state.clear_passwords(tx);
    });
    settle(&mut window);
    assert!(
        !window
            .runtime
            .state
            .toasts
            .shown
            .iter()
            .any(|shown| shown.id == undo),
        "the undo went"
    );
    assert_eq!(saved(&window.service), []);
}

#[test]
fn an_undo_from_before_a_clear_puts_nothing_back() {
    let mut window = settings_window();
    click_key(&mut window, "password-2-delete");
    let undo = undo_toast(&window).expect("an undo");
    // The clear runs on the service thread before the toast can go.
    window.service.clear();
    window.service.flush();
    window
        .runtime
        .update(|state, tx| crate::toast::Toasts::run_action(state, undo, tx));
    settle(&mut window);
    assert_eq!(saved(&window.service), []);
}

#[test]
fn clear_data_reports_a_failure() {
    use elaris_core::settings::BrowsingDataKind;
    // Another service holds the vault, as a second Elaris would.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("passwords.bin");
    let holder = PasswordService::with_memory_store(file.clone(), Credentials::memory());
    holder.open();
    holder.flush();
    let service = PasswordService::with_memory_store(file, Credentials::memory());
    let mut window = window_over(
        service,
        dir,
        false,
        AddressBarPosition::default(),
        (1080.0, 720.0),
        Env::new(false, 1.0),
    );
    window.runtime.update_if(|state, tx| {
        state.open_clear_data();
        state.update_clear_data(|dialog| dialog.toggle(BrowsingDataKind::Passwords));
        state.confirm_clear_data(tx);
        true
    });
    settle(&mut window);
    assert!(shows(&window.runtime, "Could not remove saved passwords"));
    assert!(
        window
            .runtime
            .state
            .clear_data_status
            .as_deref()
            .is_some_and(|status| status.starts_with("Could not remove saved passwords"))
    );
    drop(holder);
}

#[test]
fn private_windows_offer_no_passwords_to_clear() {
    const PASSWORDS: &str = "Removes all saved passwords and never-saved sites, in any time range.";
    for private in [false, true] {
        let mut window = window(private);
        open_privacy_settings(&mut window);
        window.runtime.update(|state, _| state.open_clear_data());
        settle(&mut window);
        assert!(shows(&window.runtime, "Clear Data"), "the dialog shows");
        assert_eq!(shows(&window.runtime, PASSWORDS), !private);
    }
}

fn open_privacy_settings(window: &mut Window) {
    window.runtime.update(|state, _| {
        let id = state.browser.open_tab("elaris://settings/privacy").unwrap();
        state.browser.activate_tab(id);
    });
    settle(window);
}

#[test]
fn settings_can_try_opening_again() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("passwords.bin");
    let holder = PasswordService::with_memory_store(file.clone(), Credentials::memory());
    holder.open();
    holder.flush();
    let service = PasswordService::with_memory_store(file, Credentials::memory());
    let mut window = window_over(
        service,
        dir,
        false,
        AddressBarPosition::default(),
        (1080.0, 720.0),
        Env::new(false, 1.0),
    );
    open_password_settings(&mut window);
    window.service.flush();
    settle(&mut window);
    assert!(shows(
        &window.runtime,
        "Another Elaris has these saved passwords open. Quit it, then try again."
    ));

    drop(holder);
    click_key(&mut window, "password-retry");
    window.service.flush();
    settle(&mut window);
    assert_eq!(window.service.status(), PasswordStatus::Ready);
}

// The save popover's first moment, and the device owner's say over replacing and clearing.

/// Closes and opens again `tab`'s popover, so it has just appeared.
fn reshow_popover(window: &mut Window) {
    let tab = window.tab;
    window.runtime.state.toggle_password_popover(tab);
    window.runtime.state.toggle_password_popover(tab);
}

#[test]
fn the_popover_takes_no_answer_while_it_appears() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    reshow_popover(&mut window);
    press(&mut window.runtime, "button", "Save");
    press(&mut window.runtime, "button", "Never for this site");
    window.service.flush();
    assert!(logins(&window.service).is_empty());
    assert_eq!(
        window.service.read(|vault| vault.is_never(ORIGIN)),
        Some(false)
    );
    assert!(window.runtime.state.password_offer(window.tab).is_some());

    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Save");
    window.service.flush();
    assert_eq!(logins(&window.service), [("ada".into(), PASSWORD.into())]);
}

#[test]
fn saving_a_new_login_asks_nobody() {
    use crate::platform::local_auth::test::{answer_held, hold_answers};
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    hold_answers();
    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Save");
    window.service.flush();
    assert_eq!(answer_held(true), 0);
    assert_eq!(logins(&window.service), [("ada".into(), PASSWORD.into())]);
}

#[test]
fn replacing_a_saved_password_asks_the_device_owner() {
    use crate::platform::local_auth::test::{answer_held, hold_answers};
    let mut window = window(false);
    seed(&window.service, "ada", "old-password");
    submit(&mut window, "ada", PASSWORD);

    hold_answers();
    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Update");
    window.service.flush();
    assert_eq!(
        logins(&window.service),
        [("ada".into(), "old-password".into())]
    );
    assert_eq!(answer_held(false), 1);
    settle(&mut window);
    assert_eq!(
        logins(&window.service),
        [("ada".into(), "old-password".into())]
    );
    assert!(
        window.runtime.state.password_offer(window.tab).is_some(),
        "a refusal keeps the offer"
    );

    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Update");
    assert_eq!(answer_held(true), 1);
    settle(&mut window);
    assert_eq!(logins(&window.service), [("ada".into(), PASSWORD.into())]);
    assert!(window.runtime.state.password_offers.is_empty());
}

#[test]
fn the_account_password_prompt_shows_over_a_page() {
    use crate::platform::local_auth::{Method, test::set_method};
    set_method(Method::Password);
    set_authenticator(|password| password == "right");
    let mut window = window(false);
    seed(&window.service, "ada", "old-password");
    submit(&mut window, "ada", PASSWORD);

    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Update");
    assert!(shows(&window.runtime, "Confirm it\u{2019}s you"));
    window.runtime.update(|state, _| {
        state.auth_prompt_password().insert("right");
        state.submit_auth_prompt();
    });
    settle(&mut window);
    assert!(window.runtime.state.password_auth_prompt.is_none());
    assert_eq!(logins(&window.service), [("ada".into(), PASSWORD.into())]);
    set_method(Method::System);
}

#[test]
fn clearing_passwords_with_browsing_data_asks_the_device_owner() {
    use crate::platform::local_auth::test::{answer_held, hold_answers};
    use elaris_core::settings::BrowsingDataKind;
    let mut window = window(false);
    seed(&window.service, "ada", PASSWORD);
    let clear = |window: &mut Window| {
        window.runtime.update_if(|state, tx| {
            state.open_clear_data();
            state.update_clear_data(|dialog| dialog.toggle(BrowsingDataKind::Passwords));
            state.confirm_clear_data(tx);
            true
        });
    };

    hold_answers();
    clear(&mut window);
    assert_eq!(answer_held(false), 1);
    settle(&mut window);
    assert_eq!(logins(&window.service), [("ada".into(), PASSWORD.into())]);

    clear(&mut window);
    assert_eq!(answer_held(true), 1);
    settle(&mut window);
    assert!(logins(&window.service).is_empty());
}

#[test]
fn where_nothing_can_check_the_owner_nothing_is_cleared_or_replaced() {
    use crate::platform::local_auth::{Method, test::set_method};
    set_method(Method::Unavailable);
    let mut window = window(false);
    seed(&window.service, "ada", "old-password");
    submit(&mut window, "ada", PASSWORD);
    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Update");
    window.runtime.update(|state, tx| {
        state.clear_passwords(tx);
    });
    settle(&mut window);
    assert_eq!(
        logins(&window.service),
        [("ada".into(), "old-password".into())]
    );
    assert!(shows(&window.runtime, "Saved passwords unchanged"));
    set_method(Method::System);
}

#[test]
fn removing_unreadable_passwords_asks_and_then_shows_the_empty_list() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("passwords.bin");
    std::fs::write(&file, b"not a vault").unwrap();
    let service = PasswordService::with_memory_store(file.clone(), Credentials::memory());
    let mut window = window_over(
        service,
        dir,
        false,
        AddressBarPosition::default(),
        (1080.0, 720.0),
        Env::new(false, 1.0),
    );
    open_password_settings(&mut window);
    assert!(matches!(
        window.service.status(),
        PasswordStatus::Unreadable(_)
    ));

    click_key(&mut window, "password-remove-unreadable");
    press(&mut window.runtime, "button", "Remove");
    settle(&mut window);
    settle(&mut window);
    assert!(!file.exists());
    assert_eq!(window.service.status(), PasswordStatus::Ready);
    assert!(shows(&window.runtime, "Saved passwords appear here."));
}

#[test]
fn a_site_with_saved_logins_shows_the_key_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("passwords.bin");
    let store = Credentials::memory();
    let earlier = PasswordService::with_memory_store(file.clone(), store.clone());
    seed(&earlier, "ada", PASSWORD);
    drop(earlier);

    let service = PasswordService::with_memory_store(file, store);
    let mut window = window_over(
        service,
        dir,
        false,
        AddressBarPosition::default(),
        (1080.0, 720.0),
        Env::new(false, 1.0),
    );
    assert_eq!(window.service.status(), PasswordStatus::Closed);
    commit(&mut window, "https://a.example/login");
    settle(&mut window);
    assert_eq!(window.service.status(), PasswordStatus::Ready);
    assert!(has_key(&window.runtime, "password-key"));
}

#[test]
fn without_saved_passwords_a_page_leaves_the_vault_closed() {
    let mut window = window(false);
    commit(&mut window, "https://a.example/home");
    settle(&mut window);
    assert_eq!(window.service.status(), PasswordStatus::Closed);
}

/// The key of the element with the keyboard focus.
fn focused_key(runtime: &Runtime<AppState>) -> Option<String> {
    runtime
        .elements()
        .into_iter()
        .find(|element| element.focused)
        .and_then(|element| element.key)
}

/// The toasts on screen, by message, oldest first.
fn toast_messages(window: &Window) -> Vec<String> {
    let toasts = &window.runtime.state.toasts.shown;
    toasts
        .iter()
        .map(|shown| shown.toast.message.clone())
        .collect()
}

#[test]
fn the_account_password_prompt_takes_the_focus_for_its_field() {
    use crate::platform::local_auth::{Method, test::set_method};
    set_method(Method::Password);
    set_authenticator(|password| password == "right");
    let mut window = settings_window();

    click_key(&mut window, "password-1-reveal");
    settle(&mut window);
    // Not the close button, which Space or Return would press.
    assert_eq!(
        focused_key(&window.runtime).as_deref(),
        Some("password-auth-field")
    );
    set_method(Method::System);
}

/// The Peek page raises a `prompt()` dialog.
fn peek_prompt(window: &mut Window, peek: TabId) {
    window
        .fake
        .updates
        .send(Update::Tab(
            peek,
            TabUpdate::PageDialog(Some(elaris::engine_api::PageDialog {
                request_id: 1,
                kind: elaris::engine_api::PageDialogKind::Prompt,
                message: "Password?".into(),
                default_text: String::new(),
            })),
        ))
        .unwrap();
    settle(window);
}

#[test]
fn a_page_prompt_waits_while_elaris_asks_for_the_account_password() {
    use crate::platform::local_auth::{Method, test::set_method};
    set_method(Method::Password);
    set_authenticator(|password| password == "right");
    let mut window = window(false);
    seed(&window.service, "ada", PASSWORD);
    window
        .fake
        .updates
        .send(Update::Peek(window.tab, "https://b.example/".into(), 9))
        .unwrap();
    settle(&mut window);
    let peek = window
        .runtime
        .state
        .browser
        .peek
        .as_ref()
        .expect("Peek")
        .page
        .id();
    let page_dialog = format!("page-dialog-{}-dialog", peek.raw());

    // The page raises its prompt while Elaris asks, and once Elaris asks over it.
    window.runtime.update(|state, tx| {
        state.clear_passwords(tx);
    });
    settle(&mut window);
    peek_prompt(&mut window, peek);
    assert!(!has_key(&window.runtime, &page_dialog));
    assert_eq!(
        focused_key(&window.runtime).as_deref(),
        Some("password-auth-field")
    );
    window.runtime.update(|state, _| state.cancel_auth_prompt());
    settle(&mut window);
    assert!(has_key(&window.runtime, &page_dialog));

    window.runtime.update(|state, tx| {
        state.clear_passwords(tx);
    });
    settle(&mut window);
    assert!(!has_key(&window.runtime, &page_dialog));
    assert_eq!(
        focused_key(&window.runtime).as_deref(),
        Some("password-auth-field")
    );
    set_method(Method::System);
}

#[test]
fn clear_browsing_data_says_what_became_of_saved_passwords() {
    use crate::platform::local_auth::test::{answer_held, hold_answers};
    use elaris_core::settings::BrowsingDataKind;
    let mut window = window(false);
    seed(&window.service, "ada", PASSWORD);
    let clear = |window: &mut Window| {
        window.runtime.update_if(|state, tx| {
            state.open_clear_data();
            // History's toast waits for its store, which this window has none of.
            state.update_clear_data(|dialog| {
                dialog.toggle(BrowsingDataKind::Passwords);
                dialog.toggle(BrowsingDataKind::History);
            });
            state.confirm_clear_data(tx);
            true
        });
    };
    let cleared = |window: &Window| {
        let toasts = &window.runtime.state.toasts.shown;
        let toast = toasts
            .iter()
            .rev()
            .find(|shown| shown.toast.message == "Browsing data cleared")
            .expect("the clear's toast");
        toast.toast.detail.clone()
    };

    hold_answers();
    clear(&mut window);
    assert_eq!(
        cleared(&window).as_deref(),
        Some("Saved passwords go once you confirm it\u{2019}s you.")
    );
    assert_eq!(answer_held(false), 1);
    settle(&mut window);
    assert_eq!(
        toast_messages(&window).last().map(String::as_str),
        Some("Saved passwords unchanged")
    );
    assert!(!window.runtime.state.clear_data_passwords_wait);

    clear(&mut window);
    assert_eq!(answer_held(true), 1);
    settle(&mut window);
    assert!(logins(&window.service).is_empty());
    assert_eq!(
        toast_messages(&window).last().map(String::as_str),
        Some("Saved passwords removed")
    );

    // Within the minute a yes covers, they go at once and the toast says nothing of them.
    seed(&window.service, "ada", PASSWORD);
    clear(&mut window);
    settle(&mut window);
    assert!(logins(&window.service).is_empty());
    assert_eq!(cleared(&window), None);
}

#[test]
fn a_clear_asked_while_another_question_waits_says_it_did_nothing() {
    use crate::platform::local_auth::{Method, test::set_method};
    use elaris_core::settings::BrowsingDataKind;
    set_method(Method::Password);
    let mut window = window(false);
    seed(&window.service, "ada", "old-password");
    submit(&mut window, "ada", PASSWORD);
    window.runtime.state.arm_password_offers();
    press(&mut window.runtime, "button", "Update");
    assert!(window.runtime.state.password_auth_prompt.is_some());

    window.runtime.update_if(|state, tx| {
        state.open_clear_data();
        // History's toast waits for its store, which this window has none of.
        state.update_clear_data(|dialog| {
            dialog.toggle(BrowsingDataKind::Passwords);
            dialog.toggle(BrowsingDataKind::History);
        });
        state.confirm_clear_data(tx);
        true
    });
    settle(&mut window);
    let toasts = toast_messages(&window);
    assert!(toasts.contains(&"Saved passwords unchanged".to_owned()));
    assert!(toasts.contains(&"Browsing data cleared".to_owned()));
    assert_eq!(
        logins(&window.service),
        [("ada".into(), "old-password".into())]
    );
    set_method(Method::System);
}
