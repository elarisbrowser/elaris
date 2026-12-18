// SPDX-License-Identifier: GPL-3.0-only

//! Elaris's page menu for a native WebKit pane. No Ladybird context IDs cross into it.

use super::*;
use crate::app::PageNavigation;
use crate::platform::macos::webkit_experiment::{Context, capture_page, edit_from_menu, open, show_source};
use crate::ui::viewport::PageEdit;

pub(super) fn view(
    state: &AppState,
    tab: &Tab,
    point: PointerPress,
    info: &Context,
    theme: &Theme,
    layer: &mut Vec<El>,
    window_height: f32,
) {
    let id = tab.id();
    let mut menu = with_header(
        context_menu(KEY, el(), Some(point), window_height)
            .native()
            .on_close(|state: &mut AppState| state.dismiss_page_menu()),
        tab,
        theme,
    )
    .item(item(id, "Reload Without Cache", |state, _| {
        state.navigate_active_page(PageNavigation::ReloadWithoutCache);
    }));

    for (url, open_label, copy_label, other_label) in [
        (
            &info.link,
            "Open Link",
            "Copy Link Address",
            "Open Link in Ladybird Tab",
        ),
        (
            &info.image,
            "Open Image",
            "Copy Image Address",
            "Open Image in Ladybird Tab",
        ),
    ] {
        let Some(url) = url.as_ref() else { continue };
        let load = url.clone();
        let copy = url.clone();
        let new_tab = url.clone();
        menu = menu.separator()
            .item(item(id, open_label, move |state, _| open_here(state, &load)).icon(&icons::OPEN))
            .item(item(id, other_label, move |state, _| {
                if let Err(error) = state.open_tab_in_front(&new_tab) {
                    state.address_error = Some(error.to_string());
                }
            }).icon(&icons::OPEN_TAB))
            .item(item(id, copy_label, move |_, tx| tx.copy(&copy)).icon(&icons::LINK));
    }

    if info.link.is_none() && info.image.is_none() {
        menu = menu.item(item(id, "View Page Source (DOM)", |state, _| show_source(state)))
            .separator()
            .item(item(id, "Take Screenshot", |state, tx| capture_page(state, tx, false)))
            .item(item(id, "Screenshot Full Page", |state, tx| capture_page(state, tx, true)));
        if let Some(url) = tab.webkit_address.as_deref() {
            let bookmark = state.bookmarks().find_url(url).map(|entry| entry.id);
            menu = menu.separator().item(item(
                id,
                if bookmark.is_some() { "Remove Bookmark" } else { "Bookmark Page" },
                move |state, tx| {
                    if let Some(bookmark) = bookmark {
                        state.remove_bookmark_with_toast(bookmark, tx);
                    } else {
                        state.bookmark_tab_with_toast(id, false, tx);
                    }
                },
            ));
        }
    }

    if !info.selection.is_empty() {
        let selected = info.selection.clone();
        menu = menu.separator()
            .item(item(id, "Copy", move |_, tx| tx.copy(&selected)).icon(&icons::COPY));
        if let Some((query, quoted)) = search_text(&info.selection) {
            let engine = state.settings.search_engine_label(state.default_search_engine());
            menu = menu.item(item(
                id,
                &format!("Search {engine} for \u{201c}{quoted}\u{201d}"),
                move |state, _| {
                    let url = state.settings.search_url_with(state.default_search_engine(), &query);
                    open_here(state, &url);
                },
            ).icon(&icons::SEARCH));
        }
    }

    if info.editable {
        if !info.selection.is_empty() {
            menu = menu.item(item(id, "Cut", |state, _| edit_from_menu(state, PageEdit::Cut)));
        }
        menu = menu.item(item(id, "Paste", |state, _| edit_from_menu(state, PageEdit::Paste)));
    }
    menu = menu.separator().item(item(id, "Select All", |state, _| {
        edit_from_menu(state, PageEdit::SelectAll);
    }));
    menu.build(state, theme, layer);
}

fn open_here(state: &mut AppState, url: &str) {
    if let Some(result) = open(state, url) {
        state.address_error = result.err().map(|error| error.to_string());
    }
}
