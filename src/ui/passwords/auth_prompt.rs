// SPDX-License-Identifier: GPL-3.0-only

//! Elaris's prompt for the account password, where the system has no prompt of its own: before a
//! saved password shows, leaves or changes, is replaced from a page's offer, or is cleared. It
//! belongs to the window, since those actions start in Settings, in a page's popover and in Clear
//! Browsing Data alike. It draws over every dialog a page can raise, and those wait while it shows
//! (see `page_dialog`), so a page can't put a field of its own where the password is typed.

use elaris_ui::tok::type_;
use elaris_ui::{El, col, row, text};
use elaris_ui_kit::{Button, ButtonVariant, Dialog};

use crate::app::AppState;
use crate::ui::components::widgets::{field_frame, submit_editor};
use crate::ui::theme::{self, Theme};

pub(crate) fn view(state: &AppState, theme: &Theme, overlays: &mut Vec<El>) {
    let Some(prompt) = &state.password_auth_prompt else {
        return;
    };
    let kit = theme.kit(theme.overlay_panel);
    let account = crate::platform::local_auth::account().unwrap_or_default();
    let message = format!("Enter the password for {account} to {}.", prompt.reason);
    // The field takes the focus, so the password goes into it and Return confirms rather than
    // pressing the close button.
    let field = submit_editor(
        theme,
        &prompt.password,
        "password-auth-field",
        "Password",
        "Password",
        AppState::auth_prompt_password,
        |state, _| state.submit_auth_prompt(),
    )
    .autofocus();
    let field = field_frame(theme, field);
    let status = if prompt.checking {
        Some(("Checking\u{2026}", theme.text_muted, "status"))
    } else if prompt.failed {
        Some(("That password isn\u{2019}t right.", theme.danger, "alert"))
    } else {
        None
    };
    let buttons = row()
        .w_full()
        .gap(elaris_ui::tok::space::S2)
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
        .build(&kit, overlays);
}
