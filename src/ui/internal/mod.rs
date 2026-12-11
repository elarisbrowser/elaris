// SPDX-License-Identifier: GPL-3.0-only

//! Native Rune pages for routes owned by Elaris.
//!
//! To add a page: declare its route in `crates/elaris-core/src/internal.rs`, with whether the
//! address bar shows its address, add its renderer here, and register it in [`page`]. Framed pages return a [`PageLayout`]; the New Tab page renders its
//! pane directly. A page can also list [`PageAction`]s, which its context menu offers.

mod menu;

mod bookmarks;
mod clear_data;
mod history;
mod layout;
mod new_tab;
mod placeholders;
mod privacy_notice;
mod settings;
mod task_manager;
use crate::ui::components::widgets;

use elaris_ui::El;
use elaris_ui_kit::Kit;

use crate::app::AppState;
use crate::ui::{
    icons,
    theme::{self, Theme},
};
use elaris_core::internal::{InternalPage, InternalRoute};

use self::layout::PageLayout;

/// Everything a page renderer reads, built once per frame by [`view`].
pub(crate) struct PageContext<'a> {
    pub(crate) state: &'a AppState,
    pub(crate) theme: &'a Theme,
    /// Rune Kit palette seeded from the page's grouped surface.
    pub(crate) kit: Kit,
    /// Dialogs and popovers that render above the page.
    pub(crate) overlays: &'a mut Vec<El>,
    pub(crate) reduced_motion: bool,
    /// The pane is narrow, so rows stack their controls under their copy.
    pub(crate) compact: bool,
    /// The pane is wide enough for category navigation beside the content.
    pub(crate) side_nav: bool,
}

/// A command a page offers in its context menu.
pub(super) struct PageAction {
    pub(crate) label: &'static str,
    /// Whether it can run now; disabled items stay visible so the menu keeps its shape.
    pub(crate) enabled: fn(&AppState) -> bool,
    pub(crate) run: fn(&mut AppState, &mut elaris_ui::Tx),
}

/// How Elaris renders one internal page.
struct Page {
    /// `None` means the route renders its own pane without the shared title and scroll frame.
    view: Option<fn(&mut PageContext) -> PageLayout>,
    actions: &'static [PageAction],
}

fn page(page: InternalPage) -> Page {
    match page {
        InternalPage::NewTab => Page {
            view: None,
            actions: &[],
        },
        InternalPage::Settings => Page {
            view: Some(settings::view),
            actions: settings::ACTIONS,
        },
        InternalPage::History => Page {
            view: Some(history::view),
            actions: history::ACTIONS,
        },
        InternalPage::Bookmarks => Page {
            view: Some(bookmarks::view),
            actions: bookmarks::ACTIONS,
        },
        InternalPage::Downloads => Page {
            view: Some(placeholders::downloads),
            actions: &[],
        },
        InternalPage::TaskManager => Page {
            view: Some(task_manager::view),
            actions: task_manager::ACTIONS,
        },
        InternalPage::About => Page {
            view: Some(placeholders::about),
            actions: &[],
        },
        InternalPage::Privacy => Page {
            view: Some(privacy_notice::view),
            actions: &[],
        },
    }
}

pub(crate) use self::menu::context_menu;
pub(crate) use self::settings::ABOUT_CATEGORY as SETTINGS_ABOUT;
#[cfg(test)]
pub(crate) use self::settings::settings_categories;

pub(crate) fn view(
    state: &AppState,
    route: &InternalRoute,
    theme: &Theme,
    overlays: &mut Vec<El>,
    reduced_motion: bool,
    pane_width: f32,
) -> El {
    let mut cx = PageContext {
        state,
        theme,
        kit: theme.kit(theme.settings_surface),
        overlays,
        reduced_motion,
        compact: pane_width > 0.0 && pane_width < theme::PAGE_COMPACT_BREAKPOINT,
        side_nav: pane_width <= 0.0 || pane_width >= theme::PAGE_NAV_BREAKPOINT,
    };
    let side_nav = cx.side_nav;
    let page = match route {
        InternalRoute::Page(route) => match page(*route).view {
            Some(view) => view(&mut cx),
            None => return new_tab::view(),
        },
        InternalRoute::NotFound(address) => not_found(address, theme),
    };
    page.view(route.title(), theme, side_nav)
}

fn not_found(address: &str, theme: &Theme) -> PageLayout {
    PageLayout::new(
        "internal-not-found-scroll",
        &icons::INFO,
        widgets::message(
            &icons::INFO,
            "Unknown address",
            &format!("Elaris does not have an internal page at {address}."),
            theme,
        ),
    )
}
