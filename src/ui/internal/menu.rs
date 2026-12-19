// SPDX-License-Identifier: GPL-3.0-only

//! The context menu for native pages: navigation, the page's own actions, and shortcuts to the
//! other internal pages.

use crate::ui::components::menu::{Menu, MenuItem, context_menu as menu};
use elaris_ui::{El, Icon, PointerPress, Tx, el};

use crate::app::{self, AppState};
use crate::tab::TabId;
use crate::ui::icons;
use crate::ui::theme::Theme;
use elaris_session::internal::InternalPage;

use crate::ui::viewport::menu::{KEY, with_header};

/// Internal pages the menu links to, except the one it is on.
type Open = fn(&mut AppState, &mut Tx);

const SHORTCUTS: [(InternalPage, &str, Open, Option<&Icon>); 4] = [
    (InternalPage::Settings, "Settings", app::open_settings, None),
    (
        InternalPage::History,
        "History",
        app::open_history,
        Some(&icons::HISTORY),
    ),
    (
        InternalPage::Bookmarks,
        "Bookmarks",
        app::open_bookmarks,
        None,
    ),
    (
        InternalPage::TaskManager,
        "Task Manager",
        app::open_task_manager,
        None,
    ),
];

/// Builds the menu for the internal page in tab `id`, opened at `point`.
pub(crate) fn context_menu(
    state: &AppState,
    id: TabId,
    point: PointerPress,
    theme: &Theme,
    layer: &mut Vec<El>,
    window_height: f32,
) {
    let Some(tab) = state.browser.active_tab().filter(|tab| tab.id() == id) else {
        return;
    };
    let Some(route) = &tab.internal else {
        return;
    };
    let current = route.page();
    let mut menu = with_header(
        menu(KEY, el(), Some(point), window_height)
            .native()
            .on_close(|state: &mut AppState| state.dismiss_page_menu()),
        tab,
        theme,
    );

    let mut sections: Vec<Vec<MenuItem>> = Vec::new();
    if let Some(page) = current {
        sections.push(
            super::page(page)
                .actions
                .iter()
                .map(|action| item(id, action.label, action.run).disabled(!(action.enabled)(state)))
                .collect(),
        );
    }

    // The address the tab is on, section and filter included, as the address bar shows it.
    let address = route.address();
    sections.push(vec![
        item(id, "Copy Page Address", move |_, tx| tx.copy(&address)).icon(&icons::COPY),
    ]);

    sections.push(
        SHORTCUTS
            .into_iter()
            .filter(|(page, ..)| Some(*page) != current)
            .map(|(_, label, open, icon)| {
                let entry = item(id, label, open);
                match icon {
                    Some(icon) => entry.icon(icon),
                    None => entry,
                }
            })
            .collect(),
    );

    menu = join(menu, sections);
    menu.build(state, theme, layer);
}

/// Adds each non-empty section, with a separator between neighbours.
fn join(mut menu: Menu, sections: Vec<Vec<MenuItem>>) -> Menu {
    let mut first = true;
    for section in sections.into_iter().filter(|section| !section.is_empty()) {
        if !first {
            menu = menu.separator();
        }
        first = false;
        for entry in section {
            menu = menu.item(entry);
        }
    }
    menu
}

/// An item that acts only while its tab is still the active one, then closes the menu.
fn item(id: TabId, label: &str, action: impl Fn(&mut AppState, &mut Tx) + 'static) -> MenuItem {
    MenuItem::new(label).on_select_tx(move |state: &mut AppState, tx| {
        state.dismiss_page_menu();
        if state.browser.active_tab().is_some_and(|tab| tab.id() == id) {
            action(state, tx);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use elaris_ui::{Env, Runtime};

    fn rect(ui: &Runtime<AppState>, wanted: impl Fn(&elaris_ui::ElementInfo) -> bool) -> [f32; 4] {
        ui.elements()
            .into_iter()
            .find(|element| !element.exiting && wanted(element))
            .expect("the element is on screen")
            .rect
    }

    fn click(ui: &mut Runtime<AppState>, [x, y, w, h]: [f32; 4]) {
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(0.0);
    }

    #[test]
    fn copying_the_address_keeps_the_pages_section_and_filter() {
        for address in ["elaris://settings/privacy", "elaris://downloads?q=report"] {
            let state = AppState::new(Some(address));
            let mut ui = Runtime::new(
                state,
                crate::ui::view,
                (1280.0, 800.0),
                Env::new(false, 1.0),
            );
            let clipboard = elaris_ui::clipboard::memory();
            ui.use_clipboard(&clipboard);
            ui.frame(0.0);

            // Right-click the page to open its menu.
            let [x, y, ..] = rect(&ui, |element| element.key.as_deref() == Some("viewport"));
            ui.secondary_down(x + 12.0, y + 2.0);
            ui.secondary_up(x + 12.0, y + 2.0);
            ui.frame(0.0);

            let copy = rect(&ui, |element| {
                element.role == "menuitem" && element.label.as_deref() == Some("Copy Page Address")
            });
            click(&mut ui, copy);

            assert_eq!(clipboard.text().as_deref().map(String::as_str), Some(address));
        }
    }
}
