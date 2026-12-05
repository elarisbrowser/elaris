// SPDX-License-Identifier: GPL-3.0-only

//! Web content: how pages load by default, and ad and tracker blocking.

use elaris_ui::tok::{space, type_};
use elaris_ui::{El, Key, col, row, text, text_input};
use elaris_ui_kit::SegmentedControl;
use elaris_ui_kit::{Button, ButtonVariant, Dialog};

use crate::app::AppState;
use crate::ui::components::widgets::{setting, switch_kit};
use crate::ui::internal::PageContext;
use crate::ui::theme;
use elaris_core::permissions::AutoplayPolicy;
use elaris_core::settings::ContentBlockList;

use super::section;

const CUSTOM_FILTER_EDITOR_HEIGHT: f32 = 240.0;
const CUSTOM_FILTER_DIALOG_WIDTH: f32 = 520.0;

pub(super) fn sections(cx: &mut PageContext) -> Vec<El> {
    vec![pages(cx), content_blocking(cx)]
}

fn pages(cx: &mut PageContext) -> El {
    const ZOOM_OPTIONS: [u16; 5] = [75, 90, 100, 125, 150];
    let current = cx.state.settings.page_zoom;
    let selected = ZOOM_OPTIONS.iter().position(|&zoom| zoom == current);
    let zoom = SegmentedControl::new(&["75%", "90%", "100%", "125%", "150%"], selected)
        .fit()
        .label("Default page zoom")
        .on_pick(|state: &mut AppState, index, _| state.set_page_zoom(ZOOM_OPTIONS[index]))
        .build(&cx.kit);
    let autoplay = SegmentedControl::new(
        &AutoplayPolicy::ALL.map(AutoplayPolicy::label),
        AutoplayPolicy::ALL
            .iter()
            .position(|policy| *policy == cx.state.settings.autoplay),
    )
    .fit()
    .label("Autoplay")
    .on_pick(|state: &mut AppState, index, _| {
        state.set_autoplay_default(AutoplayPolicy::ALL[index]);
    })
    .build(&cx.kit);
    section(
        "Pages",
        cx.theme,
        [
            setting(
                cx,
                "Default page zoom",
                &format!(
                    "Current default is {current}%. Sites with saved zoom keep their own level."
                ),
                zoom,
            ),
            setting(
                cx,
                "Autoplay",
                "Whether pages may start media on their own. Site controls can override it.",
                autoplay,
            ),
        ],
    )
}

fn content_blocking(cx: &mut PageContext) -> El {
    let switch_kit = switch_kit(&cx.kit);
    let blocking = &cx.state.settings.content_blocking;
    let master = elaris_ui_kit::Switch::new(blocking.enabled)
        .standard()
        .label("Block ads and trackers")
        .hide_label()
        .on_toggle(|state: &mut AppState| {
            state.set_content_blocking(!state.settings.content_blocking.enabled)
        })
        .build(&switch_kit);
    let lists = ContentBlockList::ALL.into_iter().map(|list| {
        let control = elaris_ui_kit::Switch::new(blocking.lists.contains(&list))
            .standard()
            .label(list.label())
            .hide_label()
            .on_toggle(move |state: &mut AppState| {
                let enabled = state.settings.content_blocking.lists.contains(&list);
                state.set_content_blocking_list(list, !enabled)
            })
            .build(&switch_kit);
        setting(cx, list.label(), list.description(), control)
    });
    let rows: Vec<El> = std::iter::once(setting(
        cx,
        "Block ads and trackers",
        "Lists download when blocking turns on, then refresh daily.",
        master,
    ))
    .chain(lists)
    .chain([
        setting(
            cx,
            "Filter subscription",
            "Add a filter list from an HTTP or HTTPS address.",
            Button::new("Add Link")
                .variant(ButtonVariant::Neutral)
                .on_press(|state: &mut AppState| state.open_content_blocker_subscription())
                .build(&cx.kit),
        ),
        setting(
            cx,
            "Filter file",
            "Import a local filter list into Ladybird.",
            Button::new("Add File")
                .variant(ButtonVariant::Neutral)
                .on_press_tx(|state: &mut AppState, tx| state.open_content_blocker_file(tx))
                .build(&cx.kit),
        ),
        setting(
            cx,
            "Custom filters",
            "Write your own content-blocking rules, one per line.",
            Button::new("Edit…")
                .variant(ButtonVariant::Neutral)
                .on_press(|state: &mut AppState| state.open_custom_content_blocker_rules())
                .build(&cx.kit),
        ),
    ])
    .collect();
    let section = section("Content blocking", cx.theme, rows);
    if let Some(dialog) = cx.state.content_blocking_dialog {
        content_blocking_dialog(dialog, cx);
    }
    section
}

fn content_blocking_dialog(dialog: crate::app::ContentBlockingDialog, cx: &mut PageContext) {
    match dialog {
        crate::app::ContentBlockingDialog::Subscription => subscription_dialog(cx),
        crate::app::ContentBlockingDialog::CustomRules => custom_rules_dialog(cx),
    }
}

fn subscription_dialog(cx: &mut PageContext) {
    let theme = cx.theme;
    let input = text_input(&cx.state.content_blocking_url, type_::BODY)
        .key("content-blocker-subscription-url")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(theme.text)
        .caret(theme.text, theme.selection)
        .placeholder("https://example.com/filters.txt", theme.text_muted)
        .label("Filter subscription URL")
        .on_edit(|state: &mut AppState| {
            state.content_blocking_error = None;
            &mut state.content_blocking_url
        })
        .on_input_key(|state: &mut AppState, event, tx| {
            if event.key == Key::Enter {
                state.add_content_blocker_subscription(tx);
                true
            } else {
                false
            }
        })
        .autofocus();
    let field = row()
        .w_full()
        .h(theme::FIELD_HEIGHT)
        .center_y()
        .px(theme::FIELD_PADDING)
        .radius(theme::FIELD_RADIUS)
        .fill(theme.address_field)
        .border(1.0, theme.control_border)
        .focus_within_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
        .child(input);
    let error = cx.state.content_blocking_error.as_ref().map(|error| {
        text(error.as_str())
            .font(type_::BODY)
            .color(theme.danger)
            .wrap()
            .role("alert")
    });
    let actions = dialog_actions(
        cx,
        Button::new("Add Link")
            .variant(ButtonVariant::Submit)
            .disabled(cx.state.content_blocking_url.text.trim().is_empty())
            .on_press_tx(|state: &mut AppState, tx| state.add_content_blocker_subscription(tx))
            .build(&cx.kit),
    );
    Dialog::new("content-blocker-subscription", "Add filter subscription")
        .open(true)
        .fit()
        .width(theme::PAGE_DIALOG_WIDTH)
        .click_outside(false)
        .on_close(|state: &mut AppState| state.close_content_blocking_dialog())
        .child(
            col()
                .w_full()
                .px(theme::PAGE_SECTION_GAP)
                .pb(theme::PAGE_SECTION_GAP)
                .gap(theme::PAGE_ROW_GAP)
                .child(
                    text("Subscriptions use HTTP or HTTPS and download into Ladybird's filter storage.")
                        .font(type_::BODY)
                        .color(theme.text_muted)
                        .wrap(),
                )
                .child(field)
                .children(error)
                .child(actions),
        )
        .build(&cx.kit, cx.overlays);
}

fn custom_rules_dialog(cx: &mut PageContext) {
    let theme = cx.theme;
    let input = text_input(&cx.state.custom_content_blocker_filters, type_::BODY)
        .key("custom-content-blocker-rules")
        .w_full()
        .h(CUSTOM_FILTER_EDITOR_HEIGHT)
        .color(theme.text)
        .caret(theme.text, theme.selection)
        .placeholder("||ads.example^", theme.text_muted)
        .label("Custom content-blocking rules")
        .on_edit(|state: &mut AppState| {
            state.content_blocking_error = None;
            &mut state.custom_content_blocker_filters
        })
        .autofocus();
    let editor = col()
        .w_full()
        .h(CUSTOM_FILTER_EDITOR_HEIGHT)
        .px(theme::FIELD_PADDING)
        .py(theme::FIELD_PADDING)
        .radius(theme::FIELD_RADIUS)
        .fill(theme.address_field)
        .border(1.0, theme.control_border)
        .focus_within_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
        .child(input);
    let error = cx.state.content_blocking_error.as_ref().map(|error| {
        text(error.as_str())
            .font(type_::BODY)
            .color(theme.danger)
            .wrap()
            .role("alert")
    });
    let actions = dialog_actions(
        cx,
        Button::new("Save")
            .variant(ButtonVariant::Submit)
            .on_press_tx(|state: &mut AppState, tx| state.save_custom_content_blocker_rules(tx))
            .build(&cx.kit),
    );
    Dialog::new("custom-content-blocker-rules", "Custom filters")
        .open(true)
        .fit()
        .width(CUSTOM_FILTER_DIALOG_WIDTH)
        .click_outside(false)
        .on_close(|state: &mut AppState| state.close_content_blocking_dialog())
        .child(
            col()
                .w_full()
                .px(theme::PAGE_SECTION_GAP)
                .pb(theme::PAGE_SECTION_GAP)
                .gap(theme::PAGE_ROW_GAP)
                .child(
                    text("Use Ladybird's adblock filter syntax, with one rule per line.")
                        .font(type_::BODY)
                        .color(theme.text_muted)
                        .wrap(),
                )
                .child(editor)
                .children(error)
                .child(actions),
        )
        .build(&cx.kit, cx.overlays);
}

fn dialog_actions(cx: &PageContext, submit: El) -> El {
    row()
        .w_full()
        .gap(space::S2)
        .justify_end()
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Neutral)
                .on_press(|state: &mut AppState| state.close_content_blocking_dialog())
                .build(&cx.kit),
        )
        .child(submit)
}
