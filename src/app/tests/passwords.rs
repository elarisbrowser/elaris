// SPDX-License-Identifier: GPL-3.0-only

//! The offer to save or update a login after a form submit: the key button in the address field
//! and its popover.

use std::sync::Arc;

use super::*;
use crate::engine::{Engine, FakeEngine, TabUpdate, Update};
use crate::password_service::{PasswordService, PasswordStatus};
use crate::profiles::ProfileShared;
use crate::tab::TabId;
use elaris::engine_api::SubmittedLogin;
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
