// SPDX-License-Identifier: GPL-3.0-only

//! Starts the element zapper and keeps what it hides in the custom content-blocking filters.

use elaris_core::settings::SettingsChange;
use elaris_core::zapper::{add_rule, has_rule, remove_rule};
use elaris_ui::Tx;

use super::AppState;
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
            self.set_custom_filters(filters, rule, false);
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
        self.set_custom_filters(filters, rule.to_owned(), true);
        self.browser.zap_saved();
    }

    /// Applies `filters`, but saves only the one rule that changed: the file may have lines that were
    /// written by hand and not loaded yet.
    fn set_custom_filters(&mut self, filters: String, rule: String, add: bool) {
        if self.settings.content_blocking.custom_filters == filters {
            return;
        }
        self.settings.content_blocking.custom_filters = filters.clone();
        self.save_setting(SettingsChange::ContentBlockingCustomRule { rule, add });
        self.browser
            .send_engine(Command::SetCustomContentBlockerFilters(filters));
    }
}
