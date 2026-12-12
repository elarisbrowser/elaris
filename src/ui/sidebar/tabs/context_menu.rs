// SPDX-License-Identifier: GPL-3.0-only

use crate::ui::components::menu::{Menu, MenuItem, context_menu as menu_at, layout_presets};
use elaris_ui::{El, Tx, el};

use crate::app::{self, AppState};
use crate::tab::{FolderId, Tab, TabId, TabSection};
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
    if let Some(folder) = state.context_folder() {
        folder_menu(state, menu, folder).build(state, theme, layer);
        return;
    }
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
        // Replace is offered for any other address, a different fragment included.
        let left_pinned_page = state.browser.tab(tab).map(|tab| {
            tab.pinned_page()
                .is_some_and(|pinned| pinned.url != tab.url)
        });
        menu = menu
            .item(MenuItem::new("Reload").icon(&icons::RELOAD).on_select(
                move |state: &mut AppState| {
                    state.dismiss_context_menu();
                    state.reload(tab);
                },
            ))
            .item(MenuItem::new("Duplicate").icon(&icons::COPY).on_select(
                move |state: &mut AppState| {
                    state.dismiss_context_menu();
                    state.duplicate(tab);
                },
            ));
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
                        .disabled(state.browser.private)
                        .on_select(move |state: &mut AppState| {
                            state.dismiss_context_menu();
                            state.sleep_now(tab);
                        }),
                )
                .separator();
        }
        // Private windows keep no favourites or pinned tabs.
        if !state.browser.private {
            menu = menu.item(
                MenuItem::new(section_action.0)
                    .icon(&icons::HEART)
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
        }
        // Only the vertical sidebar draws folders.
        if section != TabSection::Favourite && !state.horizontal_tabs() {
            menu = folder_items(state, menu, tab, section);
        }
        if let Some(left) = left_pinned_page.filter(|_| section != TabSection::Regular) {
            menu = menu
                .item(
                    MenuItem::new("Reset Pinned Tab")
                        .icon(&icons::BACK)
                        .on_select(move |state: &mut AppState| {
                            state.dismiss_context_menu();
                            state.reset_pinned(tab);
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
                    .icon(&icons::SPLIT_VIEW)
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
            menu = menu.item(MenuItem::new(label).icon(&icons::SPLIT_VIEW).on_select_tx(
                move |state: &mut AppState, tx| {
                    state.dismiss_context_menu();
                    state.dismiss_find();
                    if state.split_to_side(tab, side == 0) {
                        tx.focus(crate::ui::viewport::PICKER, false);
                    } else {
                        tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
                    }
                    tx.animated();
                    tx.motion(theme::TAB_REORDER_MOTION);
                },
            ));
        }
        if state.browser.splits().any(|split| split.contains(tab)) {
            menu = menu
                .item(
                    MenuItem::new("Swap Panes")
                        .icon(&icons::SPLIT_VIEW)
                        .on_select_tx(move |state: &mut AppState, tx| {
                            state.dismiss_context_menu();
                            state.browser.swap_split_of(tab);
                            tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
                            tx.animated();
                        }),
                )
                .item(
                    MenuItem::new("Remove Pane")
                        .icon(&icons::CLOSE)
                        .on_select_tx(move |state: &mut AppState, tx| {
                            state.dismiss_context_menu();
                            state.remove_split_pane(tab);
                            tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
                            tx.animated();
                        }),
                )
                .item(
                    MenuItem::new("Exit Split View")
                        .icon(&icons::SPLIT_VIEW)
                        .on_select_tx(move |state: &mut AppState, tx| {
                            state.dismiss_context_menu();
                            state.browser.exit_split_of(tab);
                            tx.focus(crate::ui::viewport::focus_key(&state.browser), false);
                            tx.animated();
                        }),
                );
        }
        menu = menu
            .separator()
            .item(MenuItem::new("Close Tab").icon(&icons::CLOSE).on_select(
                move |state: &mut AppState| {
                    state.dismiss_context_menu();
                    state.close(tab);
                },
            ))
            .item(
                MenuItem::new("Close Other Tabs")
                    .icon(&icons::CLOSE_OTHERS)
                    .on_select(move |state: &mut AppState| {
                        state.dismiss_context_menu();
                        state.close_others(tab);
                    }),
            );
    } else {
        menu = menu.item(MenuItem::new("New Tab").icon(&icons::PLUS).on_select_tx(
            |state: &mut AppState, tx: &mut Tx| {
                state.dismiss_context_menu();
                app::new_tab(state, tx);
            },
        ));
    }
    menu = sidebar_side_item(state, menu.separator())
        .item(
            MenuItem::new("Open File…")
                .icon(&icons::FOLDER)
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
                .icon(&icons::SETTINGS)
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

/// Puts the tab, with its split, in a new folder, into another folder of its section, or out of
/// its folder.
fn folder_items(state: &AppState, menu: Menu, tab: TabId, section: TabSection) -> Menu {
    let current = state.browser.tab(tab).and_then(Tab::folder);
    let mut menu = menu.item(
        MenuItem::new("New Folder with Tab")
            .icon(&icons::FOLDER)
            .on_select_tx(move |state: &mut AppState, tx: &mut Tx| {
                state.dismiss_context_menu();
                state.new_folder_with_tab(tab, tx);
                tx.animated();
                tx.motion(theme::TAB_REORDER_MOTION);
            }),
    );
    let others: Vec<MenuItem> = state
        .browser
        .section_folders(section)
        .into_iter()
        .filter(|folder| Some(*folder) != current)
        .filter_map(|folder| state.browser.folder(folder))
        .map(|folder| {
            let id = folder.id;
            MenuItem::new(folder.name.clone())
                .icon(&icons::FOLDER)
                .on_select_tx(move |state: &mut AppState, tx: &mut Tx| {
                    state.dismiss_context_menu();
                    state.move_tab_into_folder(tab, id);
                    tx.animated();
                    tx.motion(theme::TAB_REORDER_MOTION);
                })
        })
        .collect();
    if !others.is_empty() {
        menu = menu.submenu("Move to Folder", others);
    }
    if current.is_some() {
        menu = menu.item(
            MenuItem::new("Remove from Folder")
                .icon(&icons::FOLDER)
                .on_select_tx(move |state: &mut AppState, tx: &mut Tx| {
                    state.dismiss_context_menu();
                    state.move_tab_out_of_folder(tab);
                    tx.animated();
                    tx.motion(theme::TAB_REORDER_MOTION);
                }),
        );
    }
    menu
}

/// The menu of a folder's header: rename it, open or close it, or ungroup it keeping its tabs.
fn folder_menu(state: &AppState, menu: Menu, folder: FolderId) -> Menu {
    let collapsed = state
        .browser
        .folder(folder)
        .is_some_and(|found| found.collapsed);
    menu.item(
        MenuItem::new("Rename Folder")
            .icon(&icons::FOLDER)
            .on_select_tx(move |state: &mut AppState, tx: &mut Tx| {
                state.dismiss_context_menu();
                state.start_folder_rename(folder, tx);
            }),
    )
    .item(
        MenuItem::new(if collapsed {
            "Expand Folder"
        } else {
            "Collapse Folder"
        })
        .icon(if collapsed {
            &icons::CHEVRON_DOWN
        } else {
            &icons::CHEVRON_RIGHT
        })
        .on_select_tx(move |state: &mut AppState, tx: &mut Tx| {
            state.dismiss_context_menu();
            state.toggle_folder(folder);
            tx.animated();
            tx.motion(theme::TAB_REORDER_MOTION);
        }),
    )
    .separator()
    .item(
        MenuItem::new("Ungroup Folder")
            .icon(&icons::FOLDER)
            .on_select_tx(move |state: &mut AppState, tx: &mut Tx| {
                state.dismiss_context_menu();
                state.ungroup_folder(folder);
                tx.animated();
                tx.motion(theme::TAB_REORDER_MOTION);
            }),
    )
}

#[cfg(test)]
mod tests {
    use elaris_core::settings::TabLayout;
    use elaris_ui::{Env, PointerPress, Runtime};

    use crate::app::AppState;

    fn menu_labels(layout: TabLayout) -> Vec<String> {
        let mut state = AppState::new(Some("one.example"));
        let tab = state.browser.active_tab().unwrap().id();
        state.browser.open_tab("two.example").unwrap();
        state.set_tab_layout(layout);
        state.open_context_menu(Some(tab), PointerPress { x: 120.0, y: 160.0 });
        let mut runtime = Runtime::new(
            state,
            crate::ui::view,
            (1280.0, 800.0),
            Env::new(false, 1.0),
        );
        runtime.frame(0.0);
        runtime
            .elements()
            .into_iter()
            .filter(|element| {
                element.role == "menuitem"
                    && element
                        .key
                        .as_deref()
                        .is_some_and(|key| key.starts_with("sidebar-context-menu"))
            })
            .filter_map(|element| element.label)
            .collect()
    }

    #[test]
    fn folder_actions_show_only_in_the_vertical_sidebar() {
        let vertical = menu_labels(TabLayout::Vertical);
        assert!(vertical.iter().any(|label| label == "New Folder with Tab"));
        let horizontal = menu_labels(TabLayout::Horizontal);
        assert!(horizontal.iter().any(|label| label == "Close Tab"));
        assert!(!horizontal.iter().any(|label| label.contains("Folder")));
    }
}
