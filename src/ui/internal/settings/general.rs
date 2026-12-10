// SPDX-License-Identifier: GPL-3.0-only

//! General: startup, quitting, the default browser and downloads.

use std::path::{Path, PathBuf};

use elaris_ui::tok::type_;
use elaris_ui::{El, text};
use elaris_ui_kit::{Button, ButtonVariant};

use crate::app::AppState;
use crate::ui::components::menu::Dropdown;
use crate::ui::components::widgets::{actions, switch_kit};
use crate::ui::internal::PageContext;
use elaris_core::settings::{DownloadDirectory, StartupMode};

use super::entry::Entry;
use super::row::{described, setting, toggle, with_detail};
use super::section;

const STARTUP: Entry = Entry::new(
    "startup",
    "When Elaris opens",
    "Choose what opens when you launch Elaris.",
)
.keywords(&["launch", "restore", "session", "blank window"]);
const QUIT: Entry = Entry::new(
    "confirm-quit",
    "Quit confirmation",
    "Ask before closing Elaris and its open tabs.",
)
.keywords(&["exit", "close", "warn"]);
const DEFAULT_BROWSER: Entry = Entry::new(
    "default-browser",
    "Default web browser",
    "Open web links from other apps in Elaris.",
)
.keywords(&["links", "make default"]);
const DOWNLOADS: Entry = Entry::new(
    "download-location",
    "Download location",
    "The folder downloaded files are saved to.",
)
.keywords(&["folder", "directory", "save"]);

const HIDE_IDLE_DOWNLOADS: Entry = Entry::new(
    "hide-idle-downloads",
    "Hide idle Downloads button",
    "Show the button only while the list includes a download from this session.",
)
.keywords(&["toolbar", "sidebar", "history", "hide", "downloads"]);
pub(super) const ENTRIES: &[&Entry] = &[
    &STARTUP,
    &QUIT,
    &DEFAULT_BROWSER,
    &DOWNLOADS,
    &HIDE_IDLE_DOWNLOADS,
];

pub(super) fn sections(cx: &mut PageContext) -> Vec<El> {
    vec![startup(cx), quit(cx), default_browser(cx), downloads(cx)]
}

fn startup(cx: &mut PageContext) -> El {
    const OPTIONS: [StartupMode; 2] = [StartupMode::RestoreSession, StartupMode::BlankWindow];
    let select = Dropdown::new("settings-startup", "Startup behavior")
        .options(OPTIONS.map(|option| (option, option.label())))
        .current(cx.state.settings.startup)
        .open(cx.state.startup_picker_open)
        .on_toggle(|state, _| state.startup_picker_open = !state.startup_picker_open)
        .on_close(|state| state.startup_picker_open = false)
        .on_choose(|state, startup| {
            state.set_startup(startup);
            state.startup_picker_open = false;
        })
        .build(cx.state, cx.theme, cx.overlays);
    section("Startup", cx.theme, [setting(cx, &STARTUP, select)])
}

fn quit(cx: &mut PageContext) -> El {
    let control = elaris_ui_kit::Switch::new(cx.state.settings.confirm_quit)
        .standard()
        .label("Confirm before quitting")
        .hide_label()
        .on_toggle(|state: &mut AppState| state.set_confirm_quit(!state.settings.confirm_quit))
        .build(&switch_kit(&cx.kit));
    section("Quit", cx.theme, [toggle(cx, &QUIT, control)])
}

fn default_browser(cx: &mut PageContext) -> El {
    let description = match (&cx.state.default_browser_error, cx.state.default_browser) {
        (Some(error), _) => error.clone(),
        (None, Some(true)) => "Elaris opens web links from other apps.".into(),
        (None, _) => "Open web links from other apps in Elaris.".into(),
    };
    let control = if cx.state.default_browser == Some(true) {
        text("Current default")
            .font(type_::LABEL)
            .color(cx.theme.text_muted)
    } else {
        Button::new("Make Default")
            .variant(ButtonVariant::Neutral)
            .on_press(|state: &mut AppState| state.make_default_browser())
            .build(&cx.kit)
    };
    section(
        "Default browser",
        cx.theme,
        [described(cx, &DEFAULT_BROWSER, &description, control)],
    )
}

fn downloads(cx: &mut PageContext) -> El {
    let directory = cx.state.download_directory();
    let full_path = directory.display().to_string();
    let path = text(display_path(&directory))
        .font(type_::BODY)
        .color(cx.theme.text_muted)
        .truncate()
        .help_when_truncated(full_path);
    let change = Button::new("Change…")
        .variant(ButtonVariant::Neutral)
        .on_press_tx(move |_: &mut AppState, tx| {
            let options = elaris_ui::FileDialogOptions {
                title: "Choose Download Folder".into(),
                directory: Some(directory.clone()),
                ..Default::default()
            };
            tx.open_folder(options, |state: &mut AppState, result, _| match result {
                Ok(Some(path)) => match DownloadDirectory::custom(path) {
                    Ok(directory) => state.set_download_directory(directory),
                    Err(error) => state.configuration_issue = Some(error),
                },
                Ok(None) => {}
                Err(error) => state.configuration_issue = Some(error.to_string()),
            });
        })
        .build(&cx.kit);
    let restore = Button::new("Restore Default")
        .variant(ButtonVariant::GhostMuted)
        .on_press(|state: &mut AppState| state.set_download_directory(DownloadDirectory::Default))
        .build(&cx.kit);
    let hide_idle = elaris_ui_kit::Switch::new(cx.state.settings.hide_idle_downloads_button)
        .standard()
        .label(HIDE_IDLE_DOWNLOADS.title)
        .hide_label()
        .on_toggle(|state: &mut AppState| {
            state.set_hide_idle_downloads_button(!state.settings.hide_idle_downloads_button);
        })
        .build(&switch_kit(&cx.kit));
    section(
        "Downloads",
        cx.theme,
        [
            with_detail(cx, &DOWNLOADS, path, actions([change, restore])),
            toggle(cx, &HIDE_IDLE_DOWNLOADS, hide_idle),
        ],
    )
}

/// Shortens paths under the home directory to `~/…`.
fn display_path(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(relative) = path.strip_prefix(home)
    {
        if relative.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", relative.display())
        }
    } else {
        path.display().to_string()
    }
}
