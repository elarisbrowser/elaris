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
use elaris_core::context::ProfileId;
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
    let service = PasswordService::with_memory_store(
        dir.path().join("passwords.bin"),
        ProfileId::DEFAULT,
        Credentials::memory(),
    );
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
    SubmittedLogin::from_parts(ORIGIN, username, password.as_bytes()).unwrap()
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
                .map(|login| (login.username.clone(), login.password.expose().to_owned()))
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
        .password_offer
        .as_ref()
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

    window.runtime.state.accept_password_offer();
    window.service.flush();

    assert_eq!(logins(&window.service), [("ada".into(), PASSWORD.into())]);
    assert!(window.runtime.state.password_offer.is_none());
}

#[test]
fn the_save_button_keeps_an_edited_username() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    window.runtime.update(|state, _| {
        state
            .password_offer
            .as_mut()
            .unwrap()
            .username
            .replace_text("ada@a.example");
    });
    window.runtime.frame(0.9);

    press(&mut window.runtime, "button", "Save");
    window.service.flush();

    assert_eq!(
        logins(&window.service),
        [("ada@a.example".into(), PASSWORD.into())]
    );
    assert!(window.runtime.state.password_offer.is_none());
    assert!(!has_key(&window.runtime, "password-key"));
}

#[test]
fn changed_password_offers_update() {
    let mut window = window(false);
    seed(&window.service, "ada", "old-password");
    submit(&mut window, "ada", PASSWORD);

    let offer = window
        .runtime
        .state
        .password_offer
        .as_ref()
        .expect("an offer");
    assert!(offer.update.is_some());
    assert!(shows(&window.runtime, "Update password for a.example?"));

    press(&mut window.runtime, "button", "Update");
    window.service.flush();
    assert_eq!(logins(&window.service), [("ada".into(), PASSWORD.into())]);
}

#[test]
fn identical_submit_offers_nothing() {
    let mut window = window(false);
    seed(&window.service, "ada", PASSWORD);
    submit(&mut window, "ada", PASSWORD);

    assert!(window.runtime.state.password_offer.is_none());
    assert!(!has_key(&window.runtime, "password-key"));
}

#[test]
fn never_hides_future_offers() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);
    press(&mut window.runtime, "button", "Never for this site");
    window.service.flush();
    assert!(window.runtime.state.password_offer.is_none());
    assert_eq!(
        window.service.read(|vault| vault.is_never(ORIGIN)),
        Some(true)
    );

    submit(&mut window, "grace", "another-password");
    assert!(window.runtime.state.password_offer.is_none());
    assert!(logins(&window.service).is_empty());
}

#[test]
fn not_now_drops_the_offer_and_the_key_toggles_the_popover() {
    let mut window = window(false);
    submit(&mut window, "ada", PASSWORD);

    press(&mut window.runtime, "button", "Passwords for this site");
    assert!(!window.runtime.state.password_offer.as_ref().unwrap().open);
    assert!(!shows(&window.runtime, "Save password for a.example?"));
    assert!(has_key(&window.runtime, "password-key"));

    press(&mut window.runtime, "button", "Passwords for this site");
    assert!(shows(&window.runtime, "Save password for a.example?"));

    press(&mut window.runtime, "button", "Not now");
    window.service.flush();
    assert!(window.runtime.state.password_offer.is_none());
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
    assert!(window.runtime.state.password_offer.is_some(), "kept");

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
    assert!(window.runtime.state.password_offer.as_ref().unwrap().open);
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
    assert!(window.runtime.state.password_offer.is_some());

    window.runtime.update(move |state, _| state.close(tab));
    // The page agrees to unload, and the tab goes.
    window
        .fake
        .updates
        .send(Update::CloseDecision(tab, true))
        .unwrap();
    settle(&mut window);
    assert!(window.runtime.state.browser.tab(tab).is_none());

    assert!(window.runtime.state.password_offer.is_none());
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

    assert!(window.runtime.state.password_offer.is_none());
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
                },
            ) => Some((tab, origin, username, password.expose().to_owned())),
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
    window.runtime.update(|state, _| {
        state.browser.tab_mut(tab).unwrap().committed_url = "https://b.example/".into();
        filled = state.fill_login(id);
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
    let earlier =
        PasswordService::with_memory_store(file.clone(), ProfileId::DEFAULT, credentials.clone());
    seed(&earlier, "ann", PASSWORD);
    drop(earlier);
    let service = PasswordService::with_memory_store(file, ProfileId::DEFAULT, credentials);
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
    assert!(window.runtime.state.password_offer.as_ref().unwrap().open);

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
    assert!(window.runtime.state.password_offer.is_none());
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
        .update(|state, _| filled = state.fill_login(1));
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
