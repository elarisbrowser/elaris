// SPDX-License-Identifier: GPL-3.0-only

//! Starts the element zapper and keeps what it hides in the custom content-blocking filters.

use elaris_core::settings::SettingsChange;
use elaris_core::zapper::{add_rule, carry_rule, has_rule, remove_rule};
use elaris_ui::{TextEdit, Tx};

use super::AppState;
use super::content_blocking::Dialog;
use crate::browser::ZapperOutcome;
use crate::engine::Command;
use crate::ui::viewport::page_focus_key;

const BLOCKING_OFF: &str = "Turn on content blocking to hide elements";

impl AppState {
    /// Starts choosing an element to hide on the current page, or stops if one is being chosen.
    pub(crate) fn toggle_zapper(&mut self, tx: &mut Tx) {
        if self.browser.zapper_picking() {
            self.close_zapper(tx);
            return;
        }
        if !self.settings.content_blocking.enabled {
            self.toasts.show(tx, BLOCKING_OFF);
            return;
        }
        if let Err(message) = self.browser.start_zapper() {
            self.toasts.show(tx, message);
            return;
        }
        self.dismiss_find();
        self.omnibox.close();
        self.page_menu = Default::default();
        tx.focus(page_focus_key(&self.browser), false);
        tx.animated();
    }

    /// Closes the zapper's bar. An element that was being chosen stays as it was.
    pub(crate) fn close_zapper(&mut self, tx: &mut Tx) {
        if self.browser.zapper_picking() {
            tx.focus(page_focus_key(&self.browser), false);
        }
        if self.browser.end_zapper() {
            tx.animated();
        }
    }

    pub(crate) fn undo_zap(&mut self, tx: &mut Tx) {
        if let Some(rule) = self.browser.undo_zap() {
            self.sync_shared_settings();
            let filters = remove_rule(&self.settings.content_blocking.custom_filters, &rule);
            self.set_custom_filters(filters);
        }
        tx.animated();
    }

    /// Stops a choice once content blocking is off, as a rule would then hide nothing.
    pub(super) fn stop_zapper_without_blocking(&mut self, tx: &mut Tx) -> bool {
        let stops = self.browser.zapper_picking() && !self.settings.content_blocking.enabled;
        if stops {
            self.close_zapper(tx);
            self.toasts.show(tx, BLOCKING_OFF);
        }
        stops
    }

    pub(super) fn poll_zapper(&mut self, outcomes: Vec<ZapperOutcome>, tx: &mut Tx) -> bool {
        let mut changed = !outcomes.is_empty();
        for outcome in outcomes {
            match outcome {
                ZapperOutcome::Save(rule) => self.save_zap(&rule, tx),
                ZapperOutcome::Message(message) => self.toasts.show(tx, message),
            }
            tx.animated();
        }
        if self.find_open || self.omnibox.open || self.page_menu.open() {
            changed |= self.browser.end_zapper();
        }
        changed
    }

    fn save_zap(&mut self, rule: &str, tx: &mut Tx) {
        let filters = &self.settings.content_blocking.custom_filters;
        if has_rule(filters, rule) {
            self.browser.end_zapper();
            self.toasts
                .show(tx, "This element is already in your custom filters");
            return;
        }
        let Some(filters) = add_rule(filters, rule) else {
            self.browser.end_zapper();
            self.toasts.show(tx, "Your custom filters are full");
            return;
        };
        self.set_custom_filters(filters);
        self.browser.zap_saved();
    }

    fn set_custom_filters(&mut self, filters: String) {
        let before = std::mem::replace(
            &mut self.settings.content_blocking.custom_filters,
            filters.clone(),
        );
        if before == filters {
            return;
        }
        self.carry_rule_to_draft(&before);
        self.save_setting(SettingsChange::ContentBlockingCustomFilters(
            filters.clone(),
        ));
        self.browser
            .send_engine(Command::SetCustomContentBlockerFilters(filters));
    }

    /// Keeps an open Custom filters editor from dropping a rule the zapper just added, or
    /// bringing back one it removed, when the editor is saved. A save already on its way goes
    /// through with the new text.
    pub(super) fn carry_rule_to_draft(&mut self, before: &str) {
        if self.content_blocking_dialog != Some(Dialog::CustomRules) {
            return;
        }
        let after = &self.settings.content_blocking.custom_filters;
        if let Some(draft) = carry_rule(before, after, &self.custom_content_blocker_filters.text) {
            let saving = self.custom_filter_validation.is_pending()
                || self.custom_filter_validation.take().is_some();
            self.custom_content_blocker_filters = TextEdit::new(draft);
            if saving {
                self.save_custom_content_blocker_rules();
            }
        }
    }
}
