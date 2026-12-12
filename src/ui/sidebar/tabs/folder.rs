// SPDX-License-Identifier: GPL-3.0-only

//! Folder rows in the pinned and regular lists: the header that names, opens, and drags a
//! folder, and the slot it leaves while dragged.

use elaris_ui::tok::type_;
use elaris_ui::{El, Key, Spring, el, icon, text_input};

use super::drag_handler::folder_drag_handler;
use crate::app::AppState;
use crate::app::folders::rename_key;
use crate::browser::folders::Folder;
use crate::tab::FolderId;
use crate::ui::components::controls::{row_button_titled, row_title};
use crate::ui::icons;
use crate::ui::sidebar::folder_panel;
use crate::ui::theme::{self, Theme};

pub(in crate::ui) fn folder_key(folder: FolderId) -> String {
    format!("folder-{}", folder.raw())
}

/// A folder's header: its icon, its name or name field, and a chevron saying whether it is
/// open. Pressing it or Enter opens or closes the folder; dragging it moves the whole folder.
pub(super) fn folder_header(
    state: &AppState,
    folder: &Folder,
    index: usize,
    count: usize,
    theme: &Theme,
) -> El {
    let id = folder.id;
    let renaming = state.renaming_folder == Some(id);
    let leading = icon(&icons::FOLDER, theme::ICON)
        .color(theme.text_muted)
        .a11y_hidden();
    let title = if renaming {
        name_field(state, id, theme)
    } else {
        row_title(&folder.name, theme.text_muted)
    };
    let chevron = if folder.collapsed {
        &icons::CHEVRON_RIGHT
    } else {
        &icons::CHEVRON_DOWN
    };
    let header = row_button_titled(&folder_key(id), leading, &folder.name, title, theme)
        .child(
            el().size(theme::CLOSE_BUTTON, theme::CLOSE_BUTTON)
                .center()
                .child(
                    icon(chevron, theme::FOLDER_CHEVRON)
                        .color(theme.text_muted)
                        .a11y_hidden(),
                ),
        )
        .description_static("Folder")
        .expanded(!folder.collapsed)
        .position_in_set(index + 1, count)
        .on_secondary_press(move |state: &mut AppState, press, _| {
            state.open_folder_menu(id, press);
        })
        .on_layout_tx(move |state: &mut AppState, rect, tx| {
            if state.tab_drag.record_folder_rect(id, rect) {
                folder_panel::header_moved(state, id, tx);
            }
            tx.live_only();
        });
    let mut header = folder_panel::attach(header, id);
    if !renaming {
        header = folder_drag_handler(
            header.on_press_tx(move |state: &mut AppState, tx| {
                state.toggle_folder(id);
                tx.animated();
                tx.motion(theme::TAB_REORDER_MOTION);
            }),
            id,
        );
    }
    header
}

/// The folder name field. Return or leaving it saves the name; Escape keeps the old one.
fn name_field(state: &AppState, folder: FolderId, theme: &Theme) -> El {
    text_input(&state.folder_name_input, type_::BODY)
        .key(rename_key(folder))
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(theme.text)
        .caret(theme.text, theme.selection)
        .no_focus_ring()
        .label("Folder name")
        .on_edit(|state: &mut AppState| &mut state.folder_name_input)
        .on_input_key(|state: &mut AppState, event, _| match event.key {
            Key::Enter => {
                state.commit_folder_rename();
                true
            }
            Key::Escape => {
                state.cancel_folder_rename();
                true
            }
            _ => false,
        })
        .on_focus_change(|state: &mut AppState, focused, _| {
            if !focused {
                state.commit_folder_rename();
            }
        })
}

/// Where a dragged folder will land, keeping the header's key so the drag goes on.
pub(super) fn folder_slot(
    folder: FolderId,
    target: bool,
    index: usize,
    count: usize,
    motion: Spring,
    theme: &Theme,
) -> El {
    let section_slot = el()
        .key(folder_key(folder))
        .w_full()
        .h(theme::ROW_HEIGHT)
        .radius(theme::ROW_RADIUS)
        .continuous_corners()
        .motion(motion)
        .position_in_set(index + 1, count);
    let slot = if target {
        section_slot.fill(theme.tab_drop_indicator).opacity(0.28)
    } else {
        section_slot
    };
    folder_drag_handler(slot, folder)
}
