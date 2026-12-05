// SPDX-License-Identifier: GPL-3.0-only

//! General: startup, default browser, search and downloads.

use std::path::{Path, PathBuf};

use elaris_ui::tok::{space, type_};
use elaris_ui::{El, col, row, text};
use elaris_ui_kit::{Button, ButtonVariant};

use crate::app::AppState;
use crate::ui::components::controls;
use crate::ui::components::menu::Dropdown;
use crate::ui::components::widgets::{
    actions, row_title, setting, setting_with, switch_kit, text_field,
};
use crate::ui::icons;
use crate::ui::internal::PageContext;
use crate::ui::theme;
use elaris_core::address::{QUERY_PLACEHOLDER, SearchEngine};
use elaris_core::settings::{DownloadDirectory, StartupMode};

use super::section;

pub(super) fn sections(cx: &mut PageContext) -> Vec<El> {
    vec![
        startup(cx),
        quit(cx),
        default_browser(cx),
        search(cx),
        downloads(cx),
    ]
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
    section(
        "Startup",
        cx.theme,
        [setting(
            cx,
            "When Elaris opens",
            "Choose what opens when you launch Elaris.",
            select,
        )],
    )
}

fn quit(cx: &mut PageContext) -> El {
    let control = elaris_ui_kit::Switch::new(cx.state.settings.confirm_quit)
        .standard()
        .label("Confirm before quitting")
        .hide_label()
        .on_toggle(|state: &mut AppState| state.set_confirm_quit(!state.settings.confirm_quit))
        .build(&switch_kit(&cx.kit));
    section(
        "Quit",
        cx.theme,
        [setting(
            cx,
            "Quit confirmation",
            "Ask before closing Elaris and its open tabs.",
            control,
        )],
    )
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
        "Default Browser",
        cx.theme,
        [setting(cx, "Default web browser", &description, control)],
    )
}

fn search(cx: &mut PageContext) -> El {
    const BUILT_IN: [SearchEngine; 4] = [
        SearchEngine::DuckDuckGo,
        SearchEngine::Google,
        SearchEngine::Bing,
        SearchEngine::Brave,
    ];
    let settings = &cx.state.settings;
    let custom = (0..settings.custom_search_engines.len()).map(SearchEngine::Custom);
    let options: Vec<_> = BUILT_IN
        .into_iter()
        .chain(custom)
        .map(|engine| (engine, settings.search_engine_label(engine).to_owned()))
        .collect();
    let select = Dropdown::new("settings-search-engine", "Search engine")
        .options(options)
        .current(cx.state.settings.search_engine)
        .open(cx.state.settings_picker_open)
        .on_toggle(|state, _| state.settings_picker_open = !state.settings_picker_open)
        .on_close(|state| state.settings_picker_open = false)
        .on_choose(|state, engine| {
            state.set_search_engine(engine);
            state.settings_picker_open = false;
        })
        .build(cx.state, cx.theme, cx.overlays);
    let mut rows = vec![setting(
        cx,
        "Search engine",
        "Used for searches from the address bar.",
        select,
    )];
    let recent = elaris_ui_kit::Switch::new(cx.state.settings.hide_recent_searches)
        .standard()
        .label("Hide recent searches")
        .hide_label()
        .on_toggle(|state: &mut AppState| {
            state.set_hide_recent_searches(!state.settings.hide_recent_searches)
        })
        .build(&switch_kit(&cx.kit));
    rows.push(setting(
        cx,
        "Recent searches",
        "Hide the Recent section in the address bar.",
        recent,
    ));
    for index in 0..cx.state.settings.custom_search_engines.len() {
        rows.push(custom_engine(cx, index));
    }
    rows.push(add_engine(cx));
    section("Search", cx.theme, rows)
}

/// One of the user's engines: its name and address, and a button that removes it.
fn custom_engine(cx: &PageContext, index: usize) -> El {
    let engine = &cx.state.settings.custom_search_engines[index];
    let remove = controls::icon_button(
        &format!("search-engine-remove-{}", engine.key()),
        &format!("Remove {}", engine.name()),
        &icons::CLOSE,
        theme::CLOSE_BUTTON,
        cx.theme,
    )
    .focusable(true)
    .on_press_tx(move |state: &mut AppState, tx| state.remove_search_engine_with_toast(index, tx));
    let address = text(engine.url())
        .font(type_::BODY)
        .color(cx.theme.text_muted)
        .single_line()
        .truncate();
    setting_with(cx, engine.name(), address, remove).key(format!("search-engine-{}", engine.key()))
}

/// The form that adds an engine: a name, an address with %s for the query, and Add.
fn add_engine(cx: &PageContext) -> El {
    let theme = cx.theme;
    let form = &cx.state.search_engine_form;
    let name = text_field(
        theme,
        &form.name,
        "search-engine-name",
        "Search engine name",
        "e.g. Kagi",
        |state| &mut state.search_engine_form.name,
        AppState::add_search_engine,
    );
    let url = text_field(
        theme,
        &form.url,
        "search-engine-url",
        "Search engine address",
        "https://example.com/search?q=%s",
        |state| &mut state.search_engine_form.url,
        AppState::add_search_engine,
    );
    let add = Button::new("Add")
        .disabled(form.name.text.trim().is_empty() || form.url.text.trim().is_empty())
        .on_press_tx(|state: &mut AppState, tx| state.add_search_engine_with_toast(tx))
        .build(&cx.kit);
    let field = |label: &str, input: El| {
        col()
            .w_full()
            .gap(theme::PAGE_ROW_COPY_GAP)
            .child(text(label).font(type_::LABEL).color(theme.text_muted))
            .child(input)
    };
    let fields = col()
        .w_full()
        .gap(space::S2)
        .child(field("Name", name))
        .child(field("Search address", url));
    let mut control = col().w_full().gap(theme::PAGE_ROW_PADDING).child(fields);
    if let Some(error) = &form.error {
        control = control.child(
            text(error.as_str())
                .font(type_::BODY)
                .color(theme.text)
                .wrap()
                .role("alert"),
        );
    }
    control = control.child(row().w_full().justify_end().child(add));

    let detail = text(format!(
        "Use {QUERY_PLACEHOLDER} where the search terms go, for example: https://example.com/search?q={QUERY_PLACEHOLDER}."
    ))
    .font(type_::BODY)
    .color(theme.text_muted)
    .wrap();
    col()
        .w_full()
        .gap(theme::PAGE_ROW_PADDING)
        .child(
            col()
                .w_full()
                .gap(theme::PAGE_ROW_COPY_GAP)
                .child(row_title("Add a search engine", theme))
                .child(detail),
        )
        .child(control)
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
    section(
        "Downloads",
        cx.theme,
        [setting_with(
            cx,
            "Download location",
            path,
            actions([change, restore]),
        )],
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
