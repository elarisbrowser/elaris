// SPDX-License-Identifier: GPL-3.0-only

//! The Clear Browsing Data dialog, shared by Settings and the history page.

use elaris_core::settings::BrowsingDataKind;
use elaris_ui::tok::{space, type_};
use elaris_ui::{El, col, row, text};
use elaris_ui_kit::{Button, ButtonVariant, Dialog, SegmentedControl};

use crate::app::{AppState, ClearDataDialog, ClearRange};
use crate::ui::components::widgets::switch_kit;
use crate::ui::theme::{self, Theme};

const DIALOG_WIDTH: f32 = 440.0;

/// The dialog. A private window keeps no saved passwords, so it offers none to remove.
pub(super) fn dialog(
    dialog: ClearDataDialog,
    private: bool,
    theme: &Theme,
    overlays: &mut Vec<El>,
) {
    let kit = theme.kit(theme.overlay_panel);
    let switch_kit = switch_kit(&kit);
    let selected = ClearRange::ALL
        .iter()
        .position(|range| *range == dialog.range);
    let range = SegmentedControl::new(&ClearRange::ALL.map(ClearRange::label), selected)
        .label("Time range")
        .width(None)
        .on_pick(|state: &mut AppState, index, _| {
            state.update_clear_data(|dialog| dialog.range = ClearRange::ALL[index]);
        })
        .build(&kit);
    let option = |kind: BrowsingDataKind| {
        let label = kind.label();
        let description = match kind {
            BrowsingDataKind::Passwords => {
                Some("Removes all saved passwords and never-saved sites, in any time range.")
            }
            _ => None,
        };
        let name = col()
            .grow(1.0)
            .child(text(label).font(type_::BODY).color(theme.text))
            .children(description.map(|description| {
                text(description)
                    .font(type_::BODY)
                    .color(theme.text_muted)
                    .wrap()
            }));
        row().w_full().center_y().child(name).child(
            elaris_ui_kit::Switch::new(dialog.selected(kind))
                .standard()
                .label(label)
                .hide_label()
                .on_toggle(move |state: &mut AppState| {
                    state.update_clear_data(|dialog| dialog.toggle(kind));
                })
                .build(&switch_kit),
        )
    };
    let actions = row()
        .w_full()
        .gap(space::S2)
        .justify_end()
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Neutral)
                .on_press(|state: &mut AppState| state.clear_data = None)
                .build(&kit)
                .autofocus(),
        )
        .child(
            Button::new("Clear Data")
                .variant(ButtonVariant::Danger)
                .disabled(!dialog.has_selection())
                .on_press_tx(AppState::confirm_clear_data)
                .build(&kit),
        );
    Dialog::new("clear-data", "Clear browsing data")
        .open(true)
        .fit()
        .width(DIALOG_WIDTH)
        .click_outside(false)
        .on_close(|state: &mut AppState| state.clear_data = None)
        .child(
            col()
                .w_full()
                .px(theme::DIALOG_INSET)
                .pb(theme::DIALOG_INSET)
                .gap(theme::PAGE_ROW_GAP)
                .child(range)
                .child(option(BrowsingDataKind::History))
                .child(option(BrowsingDataKind::SiteData))
                .child(option(BrowsingDataKind::Cache))
                .child(option(BrowsingDataKind::DownloadHistory))
                .children((!private).then(|| option(BrowsingDataKind::Passwords)))
                .child(actions),
        )
        .build(&kit, overlays);
}
