// SPDX-License-Identifier: GPL-3.0-only

//! The save or update popover's body: the username the person may correct, the password as a
//! fixed mask, and the answers.

use elaris_ui::tok::{space, type_};
use elaris_ui::{El, TextEdit, Tx, col, row, text, text_input};
use elaris_ui_kit::{Button, ButtonVariant};

use crate::app::AppState;
use crate::tab::TabId;
use crate::ui::theme::{self, Theme};

/// Stands in for every password, whatever its length.
const MASK: &str = "••••••••";
const USERNAME_FIELD: &str = "password-offer-username";

/// Warns that a login for a plain `http` site travels where others can read it.
const INSECURE: &str =
    "This site isn\u{2019}t secure: others on the network can see what you send it.";

pub(in crate::ui) fn title(update: bool, site: &str) -> String {
    if update {
        format!("Update password for {site}?")
    } else {
        format!("Save password for {site}?")
    }
}

/// The fields and buttons. `tab` binds them to that tab's offer; the gallery draws one without.
pub(in crate::ui) fn body(
    username: &TextEdit,
    update: bool,
    insecure: bool,
    tab: Option<TabId>,
    theme: &Theme,
) -> El {
    let kit = theme.kit(theme.overlay_panel);
    let answer = |label: &'static str, variant, press: fn(&mut AppState, TabId, &mut Tx)| {
        Button::new(label)
            .variant(variant)
            .on_press_tx(move |state: &mut AppState, tx| {
                if let Some(tab) = tab {
                    press(state, tab, tx);
                }
            })
            .build(&kit)
    };
    col()
        .key("password-offer-body")
        .w(theme::PASSWORD_OFFER_WIDTH)
        .pt(theme::BOOKMARK_EDITOR_BODY_TOP_PADDING)
        .pb(theme::BOOKMARK_EDITOR_BODY_BOTTOM_PADDING)
        .gap(space::S3)
        .children(insecure.then(|| {
            text(INSECURE)
                .font(type_::BODY)
                .color(theme.danger)
                .wrap()
                .role("note")
        }))
        .child(labelled(
            "Username",
            true,
            username_field(username, tab, theme),
            theme,
        ))
        .child(labelled("Password", false, mask(theme), theme))
        .child(
            row()
                .w_full()
                .gap(space::S2)
                .center_y()
                .child(answer(
                    "Never for this site",
                    ButtonVariant::Neutral,
                    |state, tab, _| state.never_for_offer(tab),
                ))
                .child(row().grow(1.0))
                .child(answer(
                    "Not now",
                    ButtonVariant::Neutral,
                    |state, tab, _| state.dismiss_password_offer(tab),
                ))
                .child(answer(
                    if update { "Update" } else { "Save" },
                    ButtonVariant::Submit,
                    AppState::accept_password_offer,
                )),
        )
}

/// A caption over its control. A field names itself, so its caption stays out of the
/// accessibility tree; the mask's caption is what names it.
fn labelled(label: &str, field_names_itself: bool, control: El, theme: &Theme) -> El {
    let caption = text(label.to_owned())
        .font(type_::LABEL)
        .color(theme.text_muted);
    col()
        .w_full()
        .gap(space::S1)
        .child(if field_names_itself {
            caption.a11y_hidden()
        } else {
            caption
        })
        .child(control)
}

fn frame(theme: &Theme) -> El {
    row()
        .w_full()
        .h(theme::BOOKMARK_EDITOR_FIELD_HEIGHT)
        .center_y()
        .px(theme::FIELD_PADDING)
        .radius(theme::FIELD_RADIUS)
        .border(1.0, theme.control_border)
}

fn username_field(username: &TextEdit, tab: Option<TabId>, theme: &Theme) -> El {
    let input = text_input(username, type_::BODY)
        .key(USERNAME_FIELD)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(theme.text)
        .caret(theme.text, theme.selection)
        .no_focus_ring()
        .label("Username");
    let input = match tab {
        Some(tab) => input
            .on_edit(move |state: &mut AppState| state.offer_username_edit(tab))
            .on_input_key(move |state: &mut AppState, event, tx| {
                if event.key == elaris_ui::Key::Enter {
                    state.accept_password_offer(tab, tx);
                    true
                } else {
                    false
                }
            }),
        None => input,
    };
    frame(theme)
        .fill(theme.address_field)
        .focus_within_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
        .child(input)
}

/// The password as a fixed mask: never its text, nor a hint of its length.
fn mask(theme: &Theme) -> El {
    frame(theme).child(
        text(MASK)
            .font(type_::BODY)
            .color(theme.text_muted)
            .single_line()
            .a11y_hidden(),
    )
}

/// The popover's panel at rest with a sample login, for the gallery. The row keeps it as wide as
/// the popover where the gallery stacks its rows.
#[cfg(any(test, debug_assertions))]
pub(in crate::ui) fn sample(update: bool, theme: &Theme) -> El {
    let username = TextEdit::new("ada@example.com");
    row().child(
        crate::ui::components::surface::popover(
            col(),
            theme::MENU_RADIUS,
            theme.overlay_panel,
            theme,
        )
        .padding(theme::MENU_INSET)
        .child(
            col()
                .items_stretch()
                .gap(theme::MENU_SEPARATOR_GAP)
                .child(
                    row()
                        .h(theme::MENU_ROW_HEIGHT)
                        .px(theme::MENU_ROW_PADDING)
                        .center_y()
                        .child(
                            text(title(update, "example.com"))
                                .font(type_::TITLE)
                                .color(theme.text),
                        ),
                )
                .child(
                    col()
                        .px(theme::MENU_ROW_PADDING)
                        .child(body(&username, update, false, None, theme)),
                ),
        ),
    )
}
