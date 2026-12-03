// SPDX-License-Identifier: GPL-3.0-only

//! Privacy notice and browsing data.

use elaris_core::settings::BrowsingDataKind;
use elaris_ui::tok::type_;
use elaris_ui::{El, text};
use elaris_ui_kit::{Button, ButtonVariant};

use crate::app::{self, AppState};
use crate::ui::components::widgets::{setting, switch_kit};
use crate::ui::internal::PageContext;
use crate::ui::internal::clear_data;

use super::section;

pub(super) fn sections(cx: &mut PageContext) -> Vec<El> {
    vec![notice(cx), browsing_data(cx), clear_on_quit(cx)]
}

fn notice(cx: &mut PageContext) -> El {
    let control = Button::new("Read")
        .variant(ButtonVariant::Neutral)
        .on_press_tx(app::open_privacy_notice)
        .build(&cx.kit)
        .key("settings-privacy-notice");
    section(
        "Privacy notice",
        cx.theme,
        [setting(
            cx,
            "How Elaris handles your data",
            "What stays on this device, what is sent to websites and providers, and how private windows work.",
            control,
        )],
    )
}

fn browsing_data(cx: &mut PageContext) -> El {
    if let Some(dialog) = cx.state.clear_data {
        clear_data::dialog(dialog, cx.theme, cx.overlays);
    }
    let open = Button::new("Clear…")
        .variant(ButtonVariant::Neutral)
        .on_press(AppState::open_clear_data)
        .build(&cx.kit)
        .key("settings-clear-data");
    let description = cx
        .state
        .clear_data_status
        .as_deref()
        .unwrap_or("Remove history, cookies and site data, cached files and download history.");
    let usage = cx
        .state
        .browsing_data_size_bytes
        .map_or_else(|| "Calculating…".to_owned(), format_data_size);
    let usage = text(format!(
        "Your browsing data is currently using {usage} of disk space"
    ))
    .font(type_::BODY)
    .color(cx.theme.text)
    .wrap()
    .key("settings-browsing-data-size");
    section(
        "Browsing data",
        cx.theme,
        [usage, setting(cx, "Clear browsing data", description, open)],
    )
}

fn clear_on_quit(cx: &mut PageContext) -> El {
    let kit = switch_kit(&cx.kit);
    let message = if cx.state.previous_quit_cleanup_incomplete() {
        "Elaris could not confirm that the last cleanup finished. You can clear browsing data manually above."
    } else {
        "Choose what to clear when Elaris quits normally. Force quit may skip cleanup."
    };
    let intro = text(message).font(type_::BODY).color(cx.theme.text).wrap();
    let rows = BrowsingDataKind::ALL.into_iter().map(|kind| {
        let control = elaris_ui_kit::Switch::new(cx.state.settings.clear_on_quit.contains(&kind))
            .standard()
            .label(kind.label())
            .hide_label()
            .on_toggle(move |state: &mut AppState| state.toggle_clear_on_quit(kind))
            .build(&kit);
        let description = match kind {
            BrowsingDataKind::History => "Removes visited pages, not bookmarks or open tabs.",
            BrowsingDataKind::SiteData => {
                "Signs you out of websites and removes saved website data."
            }
            BrowsingDataKind::Cache => "Removes local copies of previously loaded content.",
            BrowsingDataKind::DownloadHistory => {
                "Removes finished download records, not files on disk."
            }
        };
        setting(cx, kind.label(), description, control).key(kind.key())
    });
    section(
        "Clear on quit",
        cx.theme,
        std::iter::once(intro).chain(rows),
    )
}

fn format_data_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut amount = bytes as f64;
    let mut unit = 0;
    while amount >= 1024.0 && unit < UNITS.len() - 1 {
        amount /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{amount:.1} {}", UNITS[unit])
    }
}
