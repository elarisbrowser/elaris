// SPDX-License-Identifier: GPL-3.0-only

//! Saved passwords: the logins Elaris saved, to show, copy, change or remove, and the sites it
//! never offers to save for.
//!
//! A password is drawn only in its own row while revealed, and typed only into the secure field of
//! the edit form. Search, labels and other rows name the site and username alone.

use elaris_ui::tok::{space, type_};
use elaris_ui::{El, col, icon, row, text};
use elaris_ui_kit::{Button, ButtonVariant};

use crate::app::{AppState, PasswordPage, SavedLogin};
use crate::ui::components::controls;
use crate::ui::components::widgets::{actions, row_title, setting_with, text_field};
use crate::ui::icons;
use crate::ui::internal::PageContext;
use crate::ui::passwords::MASK;
use crate::ui::theme;
use elaris::passwords::Secret;

use super::entry::Entry;
use super::row::marked;
use super::section;

const KEYWORDS: &[&str] = &["password", "login", "credentials", "autofill"];
const SAVED: Entry = Entry::new(
    "saved-passwords",
    "Saved passwords",
    "Logins Elaris offers to fill on the sites they were saved for.",
)
.keywords(KEYWORDS);
const NEVER: Entry = Entry::new(
    "never-saved",
    "Never saved",
    "Sites where Elaris doesn\u{2019}t offer to save a password.",
)
.keywords(KEYWORDS)
.when(AppState::has_never_saved_sites);

pub(super) const ENTRIES: &[&Entry] = &[&SAVED, &NEVER];

const SAVED_TITLE: &str = "Saved passwords";
const OPENING: &str = "Opening\u{2026}";
const PRIVATE: &str = "Saved passwords are not available in a private window.";
const EMPTY: &str = "Saved passwords appear here.";
const NO_MATCH: &str = "No saved password matches the filter.";
const TAKEN: &str = "Another saved login for this site has this username.";

pub(super) fn sections(cx: &mut PageContext) -> Vec<El> {
    match cx.state.password_page() {
        PasswordPage::Ready { logins, never } => {
            let mut sections = vec![saved(cx, &logins)];
            if !never.is_empty() {
                sections.push(never_saved(cx, &never));
            }
            sections
        }
        PasswordPage::Opening => vec![notice(cx, OPENING, "status")],
        PasswordPage::Private => vec![notice(cx, PRIVATE, "note")],
        PasswordPage::Unavailable(reason) => vec![notice(
            cx,
            &format!("Elaris can't save passwords on this system: {reason}"),
            "alert",
        )],
    }
}

/// The saved passwords section holding one quiet line in place of the list.
fn notice(cx: &PageContext, message: &str, role: &'static str) -> El {
    section(
        SAVED_TITLE,
        cx.theme,
        [marked(cx, SAVED.key(), muted(cx, message).role(role))],
    )
}

fn muted(cx: &PageContext, message: &str) -> El {
    text(message.to_owned())
        .font(type_::BODY)
        .color(cx.theme.text_muted)
        .wrap()
}

/// The saved logins under a filter by site or username, each with its actions.
fn saved(cx: &PageContext, logins: &[SavedLogin]) -> El {
    if logins.is_empty() {
        return section(
            SAVED_TITLE,
            cx.theme,
            [marked(cx, SAVED.key(), muted(cx, EMPTY))],
        );
    }
    let filter = super::row::filter(
        cx,
        &cx.state.password_filter,
        "password-filter",
        "Filter saved passwords",
        |state| &mut state.password_filter,
        |state, _| state.password_filter.clear(),
    );
    let query = cx.state.password_filter.text.trim().to_lowercase();
    let mut rows = vec![marked(cx, SAVED.key(), filter)];
    rows.extend(
        logins
            .iter()
            .filter(|login| {
                login.origin.to_lowercase().contains(&query)
                    || login.username.to_lowercase().contains(&query)
            })
            .map(|login| match &cx.state.password_edit {
                Some(edit) if edit.id == login.id => edit_form(cx, login),
                _ => saved_login(cx, login),
            }),
    );
    if rows.len() == 1 {
        rows.push(muted(cx, NO_MATCH));
    }
    section(SAVED_TITLE, cx.theme, rows)
}

/// How a login's site reads: its host for `https` on the default port, otherwise the whole
/// origin, so a plain `http` or other-port login is told apart from it.
fn site(origin: &str) -> &str {
    origin.strip_prefix("https://").unwrap_or(origin)
}

/// Whose password a control acts on, for its label: the username and site, never the password.
fn subject(login: &SavedLogin) -> String {
    let site = site(&login.origin);
    if login.username.is_empty() {
        site.to_owned()
    } else {
        format!("{} on {site}", login.username)
    }
}

/// A login's row: its site, username and password, masked unless revealed, then its actions.
fn saved_login(cx: &PageContext, login: &SavedLogin) -> El {
    let theme = cx.theme;
    let id = login.id;
    let key = format!("password-{id}");
    let subject = subject(login);
    let password = match &login.revealed {
        Some(password) => revealed_text(password)
            .key(format!("{key}-secret"))
            .font(type_::BODY)
            .color(theme.text)
            .wrap_anywhere(),
        None => text(MASK).font(type_::BODY).color(theme.text_muted),
    };
    let detail = col()
        .min_w(0.0)
        .gap(theme::PAGE_ROW_COPY_GAP)
        .children((!login.username.is_empty()).then(|| {
            text(login.username.clone())
                .font(type_::BODY)
                .color(theme.text_muted)
                .single_line()
                .truncate()
        }))
        .child(password);
    let revealed = login.revealed.is_some();
    let reveal = controls::icon_button_frame(
        &format!("{key}-reveal"),
        &format!(
            "{} password for {subject}",
            if revealed { "Hide" } else { "Show" }
        ),
        theme::CLOSE_BUTTON,
        theme,
    )
    .role("button")
    .child(icon(&icons::LOCK, theme::ICON).color(if revealed { theme.accent } else { theme.icon }))
    .on_press(move |state: &mut AppState| state.reveal_password(id));
    let copy = icon_action(
        cx,
        &format!("{key}-copy"),
        &format!("Copy password for {subject}"),
        &icons::COPY,
    )
    .on_press_tx(move |state: &mut AppState, tx| state.copy_password(id, tx));
    let edit = Button::new("Edit")
        .variant(ButtonVariant::Neutral)
        .on_press(move |state: &mut AppState| state.start_password_edit(id))
        .build(&cx.kit)
        .key(format!("{key}-edit"))
        .label(format!("Edit password for {subject}"));
    let delete = icon_action(
        cx,
        &format!("{key}-delete"),
        &format!("Delete password for {subject}"),
        &icons::CLOSE,
    )
    .on_press(move |state: &mut AppState| state.delete_password(id));
    let controls = row()
        .gap(space::S1)
        .center_y()
        .child(reveal)
        .child(copy)
        .child(edit)
        .child(delete);
    setting_with(cx, site(&login.origin), detail, controls).key(key)
}

/// A revealed password: secure text shown in the clear. It keeps every other protection of a
/// password field: no selection, copy or accessibility text, redacted `Debug`, no shaping or
/// raster caches, and its buffers wiped once it goes.
fn revealed_text(password: &Secret) -> El {
    text(password.expose().to_owned()).secure().revealed(true)
}

fn icon_action(cx: &PageContext, key: &str, label: &str, glyph: &'static elaris_ui::Icon) -> El {
    controls::icon_button(key, label, glyph, theme::CLOSE_BUTTON, cx.theme).role("button")
}

/// The login's row while it is edited: its username, a new password, Cancel and Save.
fn edit_form(cx: &PageContext, login: &SavedLogin) -> El {
    let theme = cx.theme;
    let Some(edit) = &cx.state.password_edit else {
        return saved_login(cx, login);
    };
    let username = text_field(
        theme,
        &edit.username,
        "password-edit-username",
        "Username",
        "Username",
        |state| {
            &mut state
                .password_edit
                .as_mut()
                .expect("a shown edit form has its edit")
                .username
        },
        |state, _| state.save_password_edit(),
    );
    let password = text_field(
        theme,
        &edit.password,
        "password-edit-password",
        "New password",
        "Leave empty to keep the password",
        |state| {
            &mut state
                .password_edit
                .as_mut()
                .expect("a shown edit form has its edit")
                .password
        },
        |state, _| state.save_password_edit(),
    );
    let field = |label: &str, input: El| {
        col()
            .w_full()
            .gap(theme::PAGE_ROW_COPY_GAP)
            .child(
                text(label.to_owned())
                    .font(type_::LABEL)
                    .color(theme.text_muted),
            )
            .child(input)
    };
    let fields = if cx.compact {
        col()
            .w_full()
            .gap(space::S3)
            .child(field("Username", username))
            .child(field("New password", password))
    } else {
        row()
            .w_full()
            .gap(space::S3)
            .equal_columns(2)
            .child(field("Username", username).grid_cell(0))
            .child(field("New password", password).grid_cell(1))
    };
    let taken = cx.state.password_edit_taken();
    let cancel = controls::editor_cancel()
        .on_press(AppState::cancel_password_edit)
        .build(&cx.kit)
        .key("password-edit-cancel");
    let save = controls::editor_submit("Save")
        .disabled(taken)
        .on_press(AppState::save_password_edit)
        .build(&cx.kit)
        .key("password-edit-save");
    col()
        .key(format!("password-{}", login.id))
        .w_full()
        .gap(theme::PAGE_ROW_PADDING)
        .child(row_title(site(&login.origin), theme))
        .child(fields)
        .children(taken.then(|| {
            text(TAKEN)
                .font(type_::BODY)
                .color(theme.danger)
                .wrap()
                .role("alert")
        }))
        .child(row().w_full().justify_end().child(actions([cancel, save])))
}

/// The sites Elaris never offers to save for, each with a button that takes it off the list.
fn never_saved(cx: &PageContext, never: &[String]) -> El {
    let rows = never.iter().enumerate().map(|(index, origin)| {
        let remove = icon_action(
            cx,
            &format!("password-never-{origin}-remove"),
            &format!("Remove {} from Never saved", site(origin)),
            &icons::CLOSE,
        )
        .on_press({
            let origin = origin.clone();
            move |state: &mut AppState| state.forget_never(&origin)
        });
        let line = row()
            .w_full()
            .gap(theme::PAGE_ROW_GAP)
            .justify_between()
            .center_y()
            .child(
                text(site(origin).to_owned())
                    .font(theme::PAGE_ROW_TITLE)
                    .color(cx.theme.text)
                    .single_line()
                    .truncate()
                    .min_w(0.0)
                    .grow(1.0),
            )
            .child(remove)
            .key(format!("password-never-{origin}"));
        // The first row carries the entry, so search scrolls to the list.
        if index == 0 {
            marked(cx, NEVER.key(), line)
        } else {
            line
        }
    });
    section(NEVER.title, cx.theme, rows)
}
