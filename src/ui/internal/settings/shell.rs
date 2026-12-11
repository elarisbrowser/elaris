// SPDX-License-Identifier: GPL-3.0-only

//! The Settings frame: a sidebar of search and categories beside the page, which scrolls on its
//! own. In narrow panes the sidebar becomes a strip above the page.

use elaris_ui::tok::{space, type_};
use elaris_ui::{El, Key, ScrollSpec, col, icon, row, text, text_input};

use crate::app::AppState;
use crate::ui::components::{controls, widgets};
use crate::ui::icons;
use crate::ui::internal::PageContext;
use crate::ui::theme;

use super::entry::Category;
use super::nav::nav;
use super::search::{self, Hit};
use super::{CATEGORIES, SCROLL};

const SEARCH_FIELD: &str = "settings-search-field";
const NAV_SCROLL: &str = "settings-nav-scroll";
/// The most results listed; a query this loose is better refined.
const MAX_RESULTS: usize = 30;

pub(super) fn shell(cx: &mut PageContext, current: &'static Category) -> El {
    let query = cx.state.settings_search.text.trim();
    let nav = nav(CATEGORIES, current.nav.key, cx);
    let body = if query.is_empty() {
        page(cx, current)
    } else {
        results(cx, query)
    };
    let content = content(body);
    if cx.side_nav {
        let sidebar = col()
            .key("settings-sidebar")
            .w(theme::SETTINGS_SIDEBAR_WIDTH)
            .h_full()
            .min_h(0.0)
            .px(space::S3)
            .pt(theme::PAGE_TOP_PADDING)
            .gap(space::S3)
            .child(
                text("Settings")
                    .font(theme::PAGE_SECTION_TITLE)
                    .color(cx.theme.text)
                    .role("heading")
                    .px(theme::PAGE_NAV_ROW_PADDING),
            )
            .child(search_field(cx))
            .child(
                col()
                    .key(NAV_SCROLL)
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .pb(space::S3)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(nav),
            );
        row()
            .key("settings")
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(sidebar)
            .child(content.grow(1.0).min_w(0.0).h_full())
    } else {
        let strip = col()
            .key("settings-strip")
            .w_full()
            .px(theme::PAGE_SECTION_GAP)
            .pt(space::S3)
            .gap(space::S2)
            .child(search_field(cx))
            .child(nav);
        col()
            .key("settings")
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(strip)
            .child(content.w_full().grow(1.0).min_h(0.0))
    }
}

/// The scrolling column, its content centred and capped in width.
fn content(body: El) -> El {
    col()
        .key(SCROLL)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row().w_full().justify_center().child(
                col()
                    .w_full()
                    .max_w(theme::PAGE_CONTENT_WIDTH)
                    .px(theme::PAGE_SECTION_GAP)
                    .pt(theme::PAGE_TOP_PADDING)
                    .pb(theme::PAGE_CATEGORY_GAP)
                    .child(body),
            ),
        )
}

/// A page's heading and summary above its sections.
fn page(cx: &mut PageContext, current: &Category) -> El {
    let theme = cx.theme;
    let header = page_heading(current.nav.title, current.summary, theme);
    col()
        .key(current.nav.key)
        .w_full()
        .gap(theme::PAGE_SECTION_GAP)
        .child(header)
        .children((current.sections)(cx))
}

fn page_heading(title: &str, summary: &str, theme: &theme::Theme) -> El {
    col()
        .w_full()
        .gap(theme::PAGE_ROW_COPY_GAP)
        .px(theme::PAGE_GROUP_PADDING)
        .child(
            text(title)
                .font(theme::PAGE_CATEGORY_TITLE)
                .color(theme.text)
                .wrap()
                .role("heading"),
        )
        .child(
            text(summary)
                .font(type_::BODY)
                .color(theme.text_muted)
                .wrap(),
        )
}

fn search_field(cx: &PageContext) -> El {
    let theme = cx.theme;
    let input = text_input(&cx.state.settings_search, type_::BODY)
        .key(SEARCH_FIELD)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(theme.text)
        .caret(theme.text, theme.selection)
        .no_focus_ring()
        .placeholder("Search settings", theme.text_muted)
        .label("Search settings")
        .on_edit(|state: &mut AppState| &mut state.settings_search)
        .on_input_key(|state: &mut AppState, event, tx| match event.key {
            Key::Enter => {
                let first = search::search(&state.settings_search.text, state, CATEGORIES)
                    .into_iter()
                    .next();
                if let Some(hit) = first {
                    state.open_setting(hit.category, hit.target, tx);
                }
                true
            }
            Key::Escape if !state.settings_search.text.is_empty() => {
                state.settings_search.clear();
                true
            }
            _ => false,
        });
    row()
        .w_full()
        .h(theme::FIELD_HEIGHT)
        .center_y()
        .gap(space::S2)
        .px(theme::FIELD_PADDING)
        .radius(theme::FIELD_RADIUS)
        .continuous_corners()
        .fill(theme.overlay_control)
        .focus_within_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
        .child(
            icon(&icons::SEARCH, theme::ICON)
                .color(theme.icon)
                .a11y_hidden(),
        )
        .child(input)
        .children((!cx.state.settings_search.text.is_empty()).then(|| {
            controls::icon_button_style(
                "settings-clear-search",
                "Clear search",
                &icons::CLOSE,
                theme::ICON_BUTTON,
                theme,
            )
            .role("button")
            .focusable(true)
            .on_press_tx(|state: &mut AppState, tx| {
                state.settings_search.clear();
                tx.focus(SEARCH_FIELD, true);
            })
        }))
}

/// What the query found, each result naming its page.
fn results(cx: &PageContext, query: &str) -> El {
    let theme = cx.theme;
    let mut hits = search::search(query, cx.state, CATEGORIES);
    let summary = match hits.len() {
        0 => "Search settings and keyboard shortcuts".to_owned(),
        1 => "1 match".to_owned(),
        n if n > MAX_RESULTS => format!(
            "Showing the first {MAX_RESULTS} of {n} matches. Refine your search to narrow the list."
        ),
        n => format!("{n} matches"),
    };
    hits.truncate(MAX_RESULTS);
    let heading = page_heading("Search results", &summary, theme);
    let list = if hits.is_empty() {
        widgets::message(
            &icons::SEARCH,
            "No matching settings",
            "Try a shorter term such as “zoom”, “tabs” or “cookies”.",
            theme,
        )
        .key("settings-search-empty")
    } else {
        super::settings_rows(theme, hits.into_iter().map(|hit| result(cx, hit)))
    };
    col()
        .key("settings-search-results")
        .w_full()
        .gap(theme::PAGE_SECTION_GAP)
        .child(heading)
        .child(list)
}

fn result(cx: &PageContext, hit: Hit) -> El {
    let theme = cx.theme;
    let Hit {
        category,
        category_title,
        title,
        detail,
        target,
    } = hit;
    let label = format!("{title}, {category_title}");
    row()
        .key(format!("result-{target}"))
        .w_full()
        .role("button")
        .label(label)
        .radius(theme::FIELD_RADIUS)
        .hover(theme.hover)
        .press(theme.press)
        .center_y()
        .gap(space::S2)
        .focusable(true)
        .focus_ring(theme::FOCUS_WIDTH, 1.0, theme.focus)
        .on_press_tx(move |state: &mut AppState, tx| {
            state.open_setting(category, target.clone(), tx)
        })
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(theme::PAGE_ROW_COPY_GAP)
                .child(widgets::row_title(title, theme))
                .child(
                    text(format!("{category_title} · {detail}"))
                        .help_when_truncated(detail)
                        .font(type_::BODY)
                        .color(theme.text_muted)
                        .single_line()
                        .truncate(),
                ),
        )
        .child(
            icon(&icons::CHEVRON_RIGHT, theme::ICON)
                .color(theme.icon)
                .a11y_hidden(),
        )
}
