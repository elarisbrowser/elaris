// SPDX-License-Identifier: GPL-3.0-only

//! Web content: how pages load by default, and ad and tracker blocking.

use elaris_ui::El;
use elaris_ui_kit::SegmentedControl;

use crate::app::AppState;
use crate::ui::components::widgets::{setting, switch_kit};
use crate::ui::internal::PageContext;
use elaris_core::permissions::AutoplayPolicy;
use elaris_core::settings::ContentBlockList;

use super::section;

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
    .collect();
    section("Content blocking", cx.theme, rows)
}
