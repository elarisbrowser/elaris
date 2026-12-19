// SPDX-License-Identifier: GPL-3.0-only

//! Saved passwords: the logins Elaris saved, to show, copy, change or remove, and the sites it
//! never offers to save for.
//!
//! A password is drawn only in its own row while revealed, and typed only into the secure field of
//! the edit form. Search, labels and other rows name the site and username alone.

use elaris_ui::tok::{space, type_};
use elaris_ui::{El, col, icon, row, text};
use elaris_ui_kit::{Button, ButtonVariant, Dialog};

use crate::app::{AppState, PasswordPage, SavedLogin, site_label};
use crate::ui::components::controls;
use crate::ui::components::widgets::{
    self, actions, row_title, setting_with, switch_kit, text_field,
};
use crate::ui::icons;
use crate::ui::internal::PageContext;
use crate::ui::passwords::{MASK, NO_USERNAME};
use crate::ui::theme;
use elaris::passwords::Secret;

use super::entry::Entry;
use super::row::marked;
use super::section;

const KEYWORDS: &[&str] = &["password", "login", "credentials", "autofill"];
const OFFER: Entry = Entry::new(
    "offer-to-save-passwords",
    "Offer to save passwords",
    "Offer to save the logins you submit, and to fill saved ones.",
)
.keywords(KEYWORDS)
.when(|state| !state.browser.private);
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

pub(super) const ENTRIES: &[&Entry] = &[&OFFER, &SAVED, &NEVER];

const SAVED_TITLE: &str = "Saved passwords";
const OPENING: &str = "Opening\u{2026}";
const PRIVATE: &str = "Saved passwords are not available in a private window.";
const EMPTY: &str = "Saved passwords appear here.";
const NO_MATCH: &str = "No saved password matches the filter.";
const TAKEN: &str = "Another saved login for this site has this username.";
const IN_USE: &str = "Another Elaris has these saved passwords open. Quit it, then try again.";
const REMOVE_TITLE: &str = "Remove saved passwords?";
const REMOVE_WARNING: &str = "Elaris can\u{2019}t read them, so it removes them without looking: every saved login and never-saved site goes, and can\u{2019}t be brought back.";

pub(super) fn sections(cx: &mut PageContext) -> Vec<El> {
    if cx.state.browser.private {
        return vec![notice(cx, PRIVATE, "note", Vec::new())];
    }
    auth_prompt(cx);
    remove_dialog(cx);
    let mut sections = vec![offer_to_save(cx)];
    match cx.state.password_page() {
        PasswordPage::Ready { logins, never } => {
            sections.push(saved(cx, &logins));
            if !never.is_empty() {
                sections.push(never_saved(cx, &never));
            }
        }
        PasswordPage::Opening => sections.push(notice(cx, OPENING, "status", Vec::new())),
        PasswordPage::Private => sections.push(notice(cx, PRIVATE, "note", Vec::new())),
        PasswordPage::Unavailable(reason) => sections.push(notice(
            cx,
            &format!("Elaris can\u{2019}t open saved passwords right now: {reason}."),
            "alert",
            vec![try_again(cx)],
        )),
        PasswordPage::Unreadable(reason) => {
            let remove = Button::new("Remove Saved Passwords\u{2026}")
                .variant(ButtonVariant::Danger)
                .on_press(|state: &mut AppState| state.password_remove_confirm = true)
                .build(&cx.kit)
                .key("password-remove-unreadable");
            sections.push(notice(
                cx,
                &format!("Elaris can\u{2019}t read the saved passwords: {reason}."),
                "alert",
                vec![try_again(cx), remove],
            ));
        }
        PasswordPage::InUse => {
            sections.push(notice(cx, IN_USE, "alert", vec![try_again(cx)]));
        }
    }
    sections
}

/// The switch that turns offering to save and fill passwords on or off.
fn offer_to_save(cx: &PageContext) -> El {
    let kit = switch_kit(&cx.kit);
    let control = elaris_ui_kit::Switch::new(cx.state.settings.password_manager)
        .standard()
        .label(OFFER.title)
        .hide_label()
        .on_toggle(|state: &mut AppState| {
            state.set_password_manager(!state.settings.password_manager);
        })
        .build(&kit);
    let row = widgets::switch_setting(cx, OFFER.title, OFFER.description, control);
    section("Password manager", cx.theme, [marked(cx, OFFER.key(), row)])
}

fn try_again(cx: &PageContext) -> El {
    Button::new("Try Again")
        .variant(ButtonVariant::Neutral)
        .on_press(AppState::retry_passwords)
        .build(&cx.kit)
        .key("password-retry")
}

/// The saved passwords section holding one quiet line in place of the list, and the buttons that
/// may help.
fn notice(cx: &PageContext, message: &str, role: &'static str, buttons: Vec<El>) -> El {
    let mut rows = vec![marked(cx, SAVED.key(), muted(cx, message).role(role))];
    if !buttons.is_empty() {
        rows.push(row().w_full().gap(space::S2).children(buttons));
    }
    section(SAVED_TITLE, cx.theme, rows)
}

/// Elaris's prompt for the account password before a saved password shows, leaves or changes,
/// where the system has no prompt of its own.
fn auth_prompt(cx: &mut PageContext) {
    let Some(prompt) = &cx.state.password_auth_prompt else {
        return;
    };
    let theme = cx.theme;
    let kit = theme.kit(theme.overlay_panel);
    let account = crate::platform::local_auth::account().unwrap_or_default();
    let message = format!("Enter the password for {account} to {}.", prompt.reason);
    let field = text_field(
        theme,
        &prompt.password,
        "password-auth-field",
        "Password",
        "Password",
        AppState::auth_prompt_password,
        |state, _| state.submit_auth_prompt(),
    );
    let status = if prompt.checking {
        Some(("Checking\u{2026}", theme.text_muted, "status"))
    } else if prompt.failed {
        Some(("That password isn\u{2019}t right.", theme.danger, "alert"))
    } else {
        None
    };
    let buttons = row()
        .w_full()
        .gap(space::S2)
        .justify_end()
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Neutral)
                .on_press(AppState::cancel_auth_prompt)
                .build(&kit),
        )
        .child(
            Button::new("Confirm")
                .variant(ButtonVariant::Submit)
                .disabled(prompt.checking || prompt.password.text.is_empty())
                .on_press(AppState::submit_auth_prompt)
                .build(&kit),
        );
    Dialog::new("password-auth", "Confirm it\u{2019}s you")
        .open(true)
        .fit()
        .width(theme::PASSWORD_AUTH_WIDTH)
        .click_outside(false)
        .on_close(AppState::cancel_auth_prompt)
        .child(
            col()
                .w_full()
                .px(theme::DIALOG_INSET)
                .pb(theme::DIALOG_INSET)
                .gap(theme::PAGE_ROW_GAP)
                .child(text(message).font(type_::BODY).color(theme.text).wrap())
                .child(field)
                .children(status.map(|(message, color, role)| {
                    text(message)
                        .font(type_::BODY)
                        .color(color)
                        .wrap()
                        .role(role)
                }))
                .child(buttons),
        )
        .build(&kit, cx.overlays);
}

/// Asks before removing saved passwords Elaris can't read.
fn remove_dialog(cx: &mut PageContext) {
    if !cx.state.password_remove_confirm {
        return;
    }
    let theme = cx.theme;
    let kit = theme.kit(theme.overlay_panel);
    let close = |state: &mut AppState| state.password_remove_confirm = false;
    let buttons = row()
        .w_full()
        .gap(space::S2)
        .justify_end()
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Neutral)
                .on_press(close)
                .build(&kit)
                .autofocus(),
        )
        .child(
            Button::new("Remove")
                .variant(ButtonVariant::Danger)
                .on_press(|state: &mut AppState| {
                    state.password_remove_confirm = false;
                    state.remove_unreadable_passwords();
                })
                .build(&kit),
        );
    Dialog::new("password-remove", REMOVE_TITLE)
        .open(true)
        .fit()
        .width(theme::PASSWORD_AUTH_WIDTH)
        .click_outside(false)
        .on_close(close)
        .child(
            col()
                .w_full()
                .px(theme::DIALOG_INSET)
                .pb(theme::DIALOG_INSET)
                .gap(theme::PAGE_ROW_GAP)
                .child(
                    text(REMOVE_WARNING)
                        .font(type_::BODY)
                        .color(theme.text)
                        .wrap(),
                )
                .child(buttons),
        )
        .build(&kit, cx.overlays);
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
    if let Some(error) = &cx.state.password_auth_error {
        rows.push(
            text(error.clone())
                .font(type_::BODY)
                .color(cx.theme.danger)
                .wrap()
                .role("alert"),
        );
    }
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

/// How a login's site reads. See [`site_label`].
fn site(origin: &str) -> &str {
    site_label(origin)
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
        // The row's controls name the login; the mask says nothing a screen reader should read.
        None => text(MASK)
            .font(type_::BODY)
            .color(theme.text_muted)
            .a11y_hidden(),
    };
    let username = if login.username.is_empty() {
        NO_USERNAME
    } else {
        login.username.as_str()
    };
    let detail = col()
        .min_w(0.0)
        .gap(theme::PAGE_ROW_COPY_GAP)
        .child(
            text(username.to_owned())
                .font(type_::BODY)
                .color(theme.text_muted)
                .single_line()
                .truncate(),
        )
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
    .on_press_tx(move |state: &mut AppState, tx| state.reveal_password(id, tx));
    let copy = icon_action(
        cx,
        &format!("{key}-copy"),
        &format!("Copy password for {subject}"),
        &icons::COPY,
    )
    .on_press_tx(move |state: &mut AppState, tx| state.copy_password(id, tx));
    let edit = Button::new("Edit")
        .variant(ButtonVariant::Neutral)
        .on_press_tx(move |state: &mut AppState, tx| state.start_password_edit(id, tx))
        .build(&cx.kit)
        .key(format!("{key}-edit"))
        .label(format!("Edit password for {subject}"));
    let delete = icon_action(
        cx,
        &format!("{key}-delete"),
        &format!("Delete password for {subject}"),
        &icons::CLOSE,
    )
    .on_press_tx(move |state: &mut AppState, tx| state.delete_password(id, tx));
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
        AppState::password_edit_username,
        |state, _| state.save_password_edit(),
    );
    let password = text_field(
        theme,
        &edit.password,
        "password-edit-password",
        "New password",
        "Leave empty to keep the password",
        AppState::password_edit_password,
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
