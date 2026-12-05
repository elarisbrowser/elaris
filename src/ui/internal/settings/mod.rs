// SPDX-License-Identifier: GPL-3.0-only

//! The browser's native settings page: side navigation over one module per category.
//!
//! To add a category, write a module whose `sections` returns its sections and list it in
//! [`CATEGORIES`].

mod about;
mod advanced;
mod appearance;
mod general;
mod keyboard;
mod layout;
mod memory;
mod privacy;
mod versions;
mod web;

use elaris_ui::El;

use crate::ui::icons;
use crate::ui::theme::Theme;

use super::layout::PageLayout;
use super::widgets::{self, NavItem};
use super::{PageAction, PageContext};

const SCROLL: &str = "settings-scroll";
pub(crate) const ABOUT_CATEGORY: &str = "settings-about";

pub(super) const ACTIONS: &[PageAction] = &[
    PageAction {
        label: "Edit config.toml",
        enabled: |_| true,
        run: |state, _| state.open_config_file(),
    },
    PageAction {
        label: "Reload config.toml",
        enabled: |_| true,
        run: |state, _| state.reload_configuration(),
    },
    PageAction {
        label: "Reset to defaults",
        enabled: |_| true,
        run: |state, _| state.reset_settings(),
    },
];

struct Category {
    nav: NavItem,
    sections: fn(&mut PageContext) -> Vec<El>,
}

static CATEGORIES: &[Category] = &[
    Category {
        nav: NavItem {
            key: "settings-general",
            title: "General",
            short: "General",
            icon: &icons::SETTINGS,
        },
        sections: general::sections,
    },
    Category {
        nav: NavItem {
            key: "settings-appearance",
            title: "Appearance",
            short: "Look",
            icon: &icons::PALETTE,
        },
        sections: appearance::sections,
    },
    Category {
        nav: NavItem {
            key: "settings-layout",
            title: "Tabs & layout",
            short: "Layout",
            icon: &icons::SIDEBAR,
        },
        sections: layout::sections,
    },
    Category {
        nav: NavItem {
            key: "settings-web",
            title: "Web content",
            short: "Web",
            icon: &icons::PAGE,
        },
        sections: web::sections,
    },
    Category {
        nav: NavItem {
            key: "settings-privacy",
            title: "Privacy & security",
            short: "Privacy",
            icon: &icons::LOCK,
        },
        sections: privacy::sections,
    },
    Category {
        nav: NavItem {
            key: "settings-performance",
            title: "Performance",
            short: "Speed",
            icon: &icons::ACTIVITY,
        },
        sections: memory::sections,
    },
    Category {
        nav: NavItem {
            key: "settings-keyboard",
            title: "Keyboard shortcuts",
            short: "Keyboard",
            icon: &icons::KEYBOARD,
        },
        sections: keyboard::sections,
    },
    Category {
        nav: NavItem {
            key: "settings-advanced",
            title: "Advanced",
            short: "Advanced",
            icon: &icons::SYSTEM,
        },
        sections: advanced::sections,
    },
    Category {
        nav: NavItem {
            key: ABOUT_CATEGORY,
            title: "About",
            short: "About",
            icon: &icons::INFO,
        },
        sections: about::sections,
    },
];

pub(super) fn view(cx: &mut PageContext) -> PageLayout {
    let current = cx
        .state
        .page_category
        .and_then(|key| CATEGORIES.iter().find(|category| category.nav.key == key))
        .unwrap_or(&CATEGORIES[0]);
    let nav = widgets::nav(
        "Settings categories",
        SCROLL,
        &CATEGORIES
            .iter()
            .map(|category| &category.nav)
            .collect::<Vec<_>>(),
        current.nav.key,
        cx,
    );
    let sections = (current.sections)(cx);
    let page = PageLayout::new(
        SCROLL,
        &icons::SITE_CONTROLS,
        widgets::category(current.nav.key, current.nav.title, sections, cx.theme),
    )
    .nav(nav);
    if current.nav.key == ABOUT_CATEGORY {
        page
    } else {
        page.footnote(versions::summary())
    }
}

/// A settings section, keyed by its title so tests and focus can find it.
fn section(title: &str, theme: &Theme, rows: impl IntoIterator<Item = El>) -> El {
    widgets::section(
        format!("settings-section-{title}"),
        title,
        theme,
        settings_rows(theme, rows),
    )
}

/// Settings groups resize immediately when their contents change.
fn settings_rows(theme: &Theme, rows: impl IntoIterator<Item = El>) -> El {
    widgets::rows(theme, rows).instant_changes()
}
