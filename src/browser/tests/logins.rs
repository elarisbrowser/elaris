// SPDX-License-Identifier: GPL-3.0-only

use super::*;
use crate::engine::Update;
use elaris::engine_api::{LoginField, LoginFieldKind, SubmittedLogin};

#[test]
fn login_updates_reach_polled() {
    let (mut browser, fake) = ready();
    let tab = browser.open_tab("example.com").unwrap();
    let login = SubmittedLogin::from_parts("https://a.example", "ada", b"pw", b"").unwrap();
    let field = LoginField {
        origin: "https://a.example".into(),
        kind: LoginFieldKind::Password,
        rect: [1, 2, 3, 4],
    };
    fake.updates
        .send(Update::LoginSubmitted(tab, login.clone()))
        .unwrap();
    fake.updates
        .send(Update::LoginField(tab, Some(field.clone())))
        .unwrap();
    fake.updates.send(Update::LoginField(tab, None)).unwrap();

    let polled = browser.poll();

    assert_eq!(polled.logins_submitted, [(tab, login)]);
    assert_eq!(polled.login_fields, [(tab, Some(field)), (tab, None)]);
}
