// SPDX-License-Identifier: GPL-3.0-only

use crate::ui::components::menu::{Menu, MenuItem, context_menu as menu_at, layout_presets};
use elaris_ui::{El, Tx, el};

use crate::app::{self, AppState};
use crate::tab::{Tab, TabSection};
use crate::ui::components::animated_icon;
use crate::ui::icons;
use crate::ui::theme::{self, Theme};

pub(crate) fn context_menu(
    state: &AppState,
    theme: &Theme,
    layer: &mut Vec<El>,
    window_height: f32,
) {
    let Some((tab, point)) = state.context_menu() else {
        return;
    };
    let mut menu = menu_at("sidebar-context-menu", el(), Some(point), window_height)
        .native()
        .on_close(|state: &mut AppState| state.dismiss_context_menu());
    if let Some(tab) = tab {
        let section = state
            .browser
            .tab(tab)
            .map_or(TabSection::Regular, Tab::section);
        let section_action = match section {
            TabSection::Favourite => ("Remove from Favourites", TabSection::Regular),
            TabSection::Pinned | TabSection::Regular => {
                ("Add to Favourites", TabSection::Favourite)
            }
        };
        let pin_action = match section {
            TabSection::Pinned => ("Unpin Tab", TabSection::Regular),
            TabSection::Favourite | TabSection::Regular => ("Pin Tab", TabSection::Pinned),
        };
        let left_pinned_page = state.browser.tab(tab).map(Tab::left_pinned_page);
        menu = menu
            .item(MenuItem::new("Reload").icon(&icons::RELOAD).on_select(
                move |state: &mut AppState| {
                    state.dismiss_context_menu();
                    state.reload(tab);
                },
            ))
            .item(
                MenuItem::new("Duplicate")
                    .animated(&animated_icon::COPY)
                    .on_select(move |state: &mut AppState| {
                        state.dismiss_context_menu();
                        state.duplicate(tab);
                    }),
            );
        if let Some(muted) = state
            .browser
            .tab(tab)
            .filter(|candidate| !candidate.is_internal())
            .map(|candidate| candidate.muted)
        {
            menu = menu.item(
                MenuItem::new(if muted { "Unmute Tab" } else { "Mute Tab" })
                    .icon(if muted {
                        &icons::AUTOPLAY
                    } else {
                        &icons::MUTED
                    })
                    .on_select(move |state: &mut AppState| {
                        state.dismiss_context_menu();
                        state.browser.toggle_muted(tab);
                    }),
            );
        }
        menu = menu.separator();
        if let Some(sleepable) = state
            .browser
            .tab(tab)
            .filter(|candidate| !candidate.is_internal() && !candidate.asleep)
        {
            // An on-screen tab moves away first; a busy one stays awake.
            let shown = state.browser.visible_tabs().contains(&Some(sleepable.id()));
            let bookmarked = state
                .bookmarks()
                .find_url(&sleepable.url)
                .map(|bookmark| bookmark.id);
            menu = menu
                .item(
                    MenuItem::new(if bookmarked.is_some() {
                        "Remove Bookmark"
                    } else {
                        "Bookmark Tab"
                    })
                    .icon(if bookmarked.is_some() {
                        &icons::STAR_FILLED
                    } else {
                        &icons::STAR
                    })
                    .on_select_tx(move |state: &mut AppState, tx| {
                        state.dismiss_context_menu();
                        match bookmarked {
                            Some(id) => state.remove_bookmark_with_toast(id, tx),
                            None => state.bookmark_tab_with_toast(tab, false, tx),
                        }
                    }),
                )
                .item(
                    MenuItem::new("Hibernate")
                        .icon(&icons::BED)
                        .disabled(
                            state.browser.private
                                || state
                                    .browser
                                    .active_tab()
                                    .is_some_and(|active| active.id() == tab)
                                || shown && sleepable.busy(),
                        )
                        .on_select(move |state: &mut AppState| {
                            state.dismiss_context_menu();
                            state.sleep_now(tab);
                        }),
                )
                .separator();
        }
        menu = menu.item(
            MenuItem::new(section_action.0)
                .animated(&animated_icon::HEART)
                .on_select_tx(move |state: &mut AppState, tx: &mut Tx| {
                    state.dismiss_context_menu();
                    state.move_tab_to_section_animated(tab, section_action.1, tx);
                }),
        );
        menu = menu.item(MenuItem::new(pin_action.0).icon(&icons::LINK).on_select_tx(
            move |state: &mut AppState, tx: &mut Tx| {
                state.dismiss_context_menu();
                state.move_tab_to_section_animated(tab, pin_action.1, tx);
            },
        ));
        if let Some(left) = left_pinned_page.filter(|_| section != TabSection::Regular) {
            menu = menu
                .item(
                    MenuItem::new("Reset Pinned Tab")
                        .icon(&icons::BACK)
                        .on_select(move |state: &mut AppState| {
                            state.dismiss_context_menu();
                            let _ = state.browser.reset_to_pinned_page(tab);
                        }),
                )
                .item(
                    MenuItem::new("Replace Pinned URL with Current")
                        .icon(&icons::LINK)
                        .disabled(!left)
                        .on_select(move |state: &mut AppState| {
                            state.dismiss_context_menu();
                            if let Some(tab) = state.browser.tab_mut(tab) {
                                tab.pin_current_page();
                                state.browser.mark_session_changed();
                            }
                        }),
                );
        }
        if state
            .splittable_selection()
            .is_some_and(|tabs| tabs.contains(&tab))
        {
            menu = menu.item(
                MenuItem::new("Split Tabs")
                    .animated(&animated_icon::SPLIT)
                    .on_select_tx(|state: &mut AppState, tx| {
                        state.dismiss_context_menu();
                        state.split_selected_tabs();
                        tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
                        tx.animated();
                        tx.motion(theme::TAB_REORDER_MOTION);
                    }),
            );
        }
        for (side, label) in ["Split Left", "Split Right"].into_iter().enumerate() {
            menu = menu.item(
                MenuItem::new(label)
                    .animated(&animated_icon::SPLIT)
                    .on_select_tx(move |state: &mut AppState, tx| {
                        state.dismiss_context_menu();
                        state.dismiss_find();
                        if state.browser.split.is_some_and(|split| {
                            split
                                .panes(state.browser.split_view_limit)
                                .iter()
                                .all(Option::is_some)
                        }) {
                            state.place_split_tab(tab, side);
                            tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
                        } else {
                            state.begin_split_picker(tab, side);
                            tx.focus(crate::ui::viewport::PICKER, false);
                        }
                        tx.animated();
                        tx.motion(theme::TAB_REORDER_MOTION);
                    }),
            );
        }
        if let Some(split) = state.browser.split {
            menu = menu.item(
                MenuItem::new("Swap Panes")
                    .animated(&animated_icon::SPLIT)
                    .on_select_tx(|state: &mut AppState, tx| {
                        state.dismiss_context_menu();
                        state.browser.swap_split();
                        tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
                        tx.animated();
                    }),
            );
            if split.panes.contains(&Some(tab))
                && let Some(other) = split
                    .panes(state.browser.split_view_limit)
                    .iter()
                    .flatten()
                    .copied()
                    .find(|id| *id != tab)
            {
                menu = menu.item(
                    MenuItem::new("Remove Pane")
                        .animated(&animated_icon::CLOSE)
                        .on_select_tx(move |state: &mut AppState, tx| {
                            state.dismiss_context_menu();
                            state.browser.exit_split(Some(other));
                            state.activate(other);
                            tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
                            tx.animated();
                        }),
                );
            }
            menu = menu.item(
                MenuItem::new("Exit Split View")
                    .animated(&animated_icon::SPLIT)
                    .on_select_tx(|state: &mut AppState, tx| {
                        state.dismiss_context_menu();
                        state.browser.exit_split(None);
                        tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
                        tx.animated();
                    }),
            );
        }
        menu = menu
            .separator()
            .item(
                MenuItem::new("Close Tab")
                    .animated(&animated_icon::CLOSE)
                    .on_select(move |state: &mut AppState| {
                        state.dismiss_context_menu();
                        state.close(tab);
                    }),
            )
            .item(
                MenuItem::new("Close Other Tabs")
                    .animated(&animated_icon::CLOSE_OTHERS)
                    .on_select(move |state: &mut AppState| {
                        state.dismiss_context_menu();
                        state.close_others(tab);
                    }),
            );
    } else {
        menu = menu.item(
            MenuItem::new("New Tab")
                .animated(&animated_icon::PLUS)
                .on_select_tx(|state: &mut AppState, tx: &mut Tx| {
                    state.dismiss_context_menu();
                    app::new_tab(state, tx);
                }),
        );
    }
    menu = sidebar_side_item(state, menu.separator())
        .item(
            MenuItem::new("Open File…")
                .animated(&animated_icon::FOLDER)
                .on_select_tx(|state: &mut AppState, tx: &mut Tx| {
                    state.dismiss_context_menu();
                    crate::shortcuts::open_file(tx);
                }),
        )
        .separator();
    menu = layout_presets(state, menu, |state| state.dismiss_context_menu())
        .separator()
        .item(
            MenuItem::new("Customize…")
                .icon(&icons::PALETTE)
                .on_select_tx(move |state: &mut AppState, tx: &mut Tx| {
                    state.dismiss_context_menu();
                    state.open_customize([point.x, point.y]);
                    tx.animated();
                }),
        )
        .separator()
        .item(
            MenuItem::new("Task Manager").on_select_tx(|state: &mut AppState, tx: &mut Tx| {
                state.dismiss_context_menu();
                app::open_task_manager(state, tx);
            }),
        )
        .item(MenuItem::new("Performance Inspector").on_select_tx(
            |state: &mut AppState, tx: &mut Tx| {
                state.dismiss_context_menu();
                app::open_performance_inspector(state, tx);
            },
        ))
        .item(
            MenuItem::new("Settings")
                .animated(&animated_icon::SETTINGS)
                .on_select_tx(|state: &mut AppState, tx: &mut Tx| {
                    state.dismiss_context_menu();
                    app::open_settings(state, tx);
                }),
        );
    menu.build(state, theme, layer);
}

/// Moves the sidebar between the window's edges without a trip to Settings.
fn sidebar_side_item(state: &AppState, menu: Menu) -> Menu {
    if state.horizontal_tabs() {
        return menu;
    }
    let side = state.settings.sidebar_side.opposite();
    menu.item(
        MenuItem::new(format!("Move Sidebar {}", side.label())).on_select_tx(
            move |state: &mut AppState, tx: &mut Tx| {
                state.dismiss_context_menu();
                state.set_sidebar_side(side);
                tx.animated();
                tx.motion(theme::SIDEBAR_TOGGLE);
            },
        ),
    )
}
