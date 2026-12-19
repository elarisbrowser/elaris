// SPDX-License-Identifier: GPL-3.0-only

//! The device owner's say before a saved password shows, leaves, changes, is replaced from a page's
//! offer, is cleared with the rest or, where the system's prompt makes it quick, fills: the
//! system's prompt on macOS, Elaris's own prompt for the account password on Linux. One yes covers
//! further actions in this window for a minute.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use elaris::passwords::Secret;
use elaris_ui::{TextEdit, Tx};

use super::{AppState, discarded_edit, showing_password_settings};
use crate::platform::local_auth::{self, Method};
use crate::tab::TabId;

/// How long one authentication covers further actions on saved passwords.
const AUTH_LASTS: Duration = Duration::from_secs(60);

/// Why nothing private shows where the device owner can't be checked.
pub(crate) const CANT_CHECK: &str =
    "Elaris can\u{2019}t confirm it\u{2019}s you on this system, so saved passwords stay hidden.";
/// Why a change asked for outside Settings didn't happen where the device owner can't be checked.
const CANT_CHECK_CHANGE: &str = "Elaris can\u{2019}t confirm it\u{2019}s you on this system, so saved passwords stay as they are.";
/// Why an action asked for outside Settings didn't happen while another waits for the owner.
const ANOTHER_WAITS: &str =
    "Another change is waiting for you to confirm it\u{2019}s you. Answer it and try again.";

/// What waits for the device owner's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PasswordAction {
    Reveal(u64),
    Copy(u64),
    Edit(u64),
    Delete(u64),
    Fill {
        tab: TabId,
        origin: String,
        id: u64,
        focused_only: bool,
    },
    /// Save the tab's offer, replacing the password of the saved login it updates.
    Update {
        tab: TabId,
    },
    /// Remove every saved login and never-saved site.
    Clear,
}

impl PasswordAction {
    /// Why the prompt asks, after "Elaris is trying to".
    pub(super) fn reason(&self) -> &'static str {
        match self {
            Self::Reveal(_) => "reveal a saved password",
            Self::Copy(_) => "copy a saved password",
            Self::Edit(_) => "change a saved password",
            Self::Delete(_) => "delete a saved password",
            Self::Fill { .. } => "fill a saved password",
            Self::Update { .. } => "update a saved password",
            Self::Clear => "remove all saved passwords",
        }
    }

    /// What a toast says when the action asked for outside Settings didn't happen.
    fn refused(&self) -> &'static str {
        match self {
            Self::Fill { .. } => "Login not filled",
            _ => "Saved passwords unchanged",
        }
    }

    /// The saved login a Settings action is for; `None` for an action asked for elsewhere.
    fn settings_login(&self) -> Option<u64> {
        match self {
            Self::Reveal(id) | Self::Copy(id) | Self::Edit(id) | Self::Delete(id) => Some(*id),
            Self::Fill { .. } | Self::Update { .. } | Self::Clear => None,
        }
    }
}

/// An action waiting for the device owner, whose answer the system gives on a thread of its own
/// and the next poll takes.
pub(crate) struct PasswordAuth {
    action: PasswordAction,
    answer: Arc<OnceLock<bool>>,
}

/// Elaris's prompt for the account password, where the system has no prompt of its own.
pub(crate) struct AuthPrompt {
    /// Why it asks, after "to".
    pub(crate) reason: &'static str,
    pub(crate) password: TextEdit,
    /// The system is checking the password; the prompt waits.
    pub(crate) checking: bool,
    /// The last password was wrong.
    pub(crate) failed: bool,
}

impl AppState {
    /// Runs `action` now if the device owner authenticated in the last minute, and otherwise asks
    /// them first: it runs once they say yes, unless it no longer applies. While one question
    /// waits, another asks nothing and does nothing. Returns whether it ran now.
    pub(super) fn with_owner(&mut self, action: PasswordAction, tx: &mut Tx) -> bool {
        if self
            .password_auth_until
            .is_some_and(|until| Instant::now() < until)
        {
            return self.run_password_action(action, tx);
        }
        if self.pending_password_auth.is_some() {
            // Settings shows its question; an action asked for elsewhere says why nothing happened.
            if action.settings_login().is_none() {
                self.refuse_password_action(&action, ANOTHER_WAITS, tx);
            }
            return false;
        }
        match local_auth::method() {
            Method::Unavailable => {
                if action.settings_login().is_some() {
                    self.password_auth_error = Some(CANT_CHECK.to_owned());
                } else {
                    self.refuse_password_action(&action, CANT_CHECK_CHANGE, tx);
                }
                false
            }
            Method::System => {
                let answer = Arc::new(OnceLock::new());
                let reply = Arc::clone(&answer);
                local_auth::authenticate(action.reason(), move |approved| {
                    if reply.set(approved).is_ok() {
                        crate::engine::wake_all_windows();
                    }
                });
                if let Some(&approved) = answer.get() {
                    if approved {
                        self.owner_said_yes();
                        return self.run_password_action(action, tx);
                    }
                    return false;
                }
                self.pending_password_auth = Some(PasswordAuth { action, answer });
                false
            }
            Method::Password => {
                self.password_auth_prompt = Some(AuthPrompt {
                    reason: action.reason(),
                    password: TextEdit::default().secure(),
                    checking: false,
                    failed: false,
                });
                self.pending_password_auth = Some(PasswordAuth {
                    action,
                    answer: Arc::default(),
                });
                false
            }
        }
    }

    /// Says in a toast that `action`, asked for outside Settings, didn't happen, and why.
    fn refuse_password_action(&mut self, action: &PasswordAction, why: &str, tx: &mut Tx) {
        let toast = crate::toast::Toast::new(action.refused())
            .icon(&crate::ui::icons::PASSKEY)
            .detail(why);
        self.toasts.show(tx, toast);
    }

    /// Whether removing every saved password waits for the device owner's answer.
    pub(super) fn asking_owner_to_clear(&self) -> bool {
        self.pending_password_auth
            .as_ref()
            .is_some_and(|auth| auth.action == PasswordAction::Clear)
    }

    /// Does what the device owner approved. Returns whether it did.
    pub(super) fn run_password_action(&mut self, action: PasswordAction, tx: &mut Tx) -> bool {
        match action {
            PasswordAction::Reveal(id) => self.reveal_password_now(id, tx),
            PasswordAction::Copy(id) => self.copy_password_now(id, tx),
            PasswordAction::Edit(id) => self.open_password_edit(id),
            PasswordAction::Delete(id) => self.delete_password_now(id, tx),
            PasswordAction::Fill {
                tab,
                origin,
                id,
                focused_only,
            } => {
                let filled = self.fill_now(tab, &origin, id, focused_only);
                if filled {
                    tx.focus(crate::ui::viewport::focus_key(&self.browser), false);
                }
                return filled;
            }
            PasswordAction::Update { tab } => return self.save_offer_now(tab, true),
            PasswordAction::Clear => {
                // Clear Browsing Data said the passwords waited for this answer: say when they go.
                let announce = std::mem::take(&mut self.clear_data_passwords_wait);
                return self.clear_passwords_now(announce);
            }
        }
        true
    }

    fn owner_said_yes(&mut self) {
        self.password_auth_until = Some(Instant::now() + AUTH_LASTS);
        self.password_auth_error = None;
    }

    /// The prompt's password, which its secure field edits. See [`discarded_edit`].
    pub(crate) fn auth_prompt_password(&mut self) -> &mut TextEdit {
        match self
            .password_auth_prompt
            .as_mut()
            .filter(|prompt| !prompt.checking)
        {
            Some(prompt) => &mut prompt.password,
            None => discarded_edit(&mut self.password_discarded_edit),
        }
    }

    /// The prompt's Confirm: has the system check the typed password, which leaves the field.
    pub(crate) fn submit_auth_prompt(&mut self) {
        let (Some(prompt), Some(auth)) = (
            self.password_auth_prompt.as_mut(),
            self.pending_password_auth.as_ref(),
        ) else {
            return;
        };
        if prompt.checking || prompt.password.text.is_empty() {
            return;
        }
        let password = Secret::new(std::mem::take(&mut prompt.password.text));
        prompt.password = TextEdit::default().secure();
        prompt.checking = true;
        prompt.failed = false;
        let reply = Arc::clone(&auth.answer);
        local_auth::check_password(password, move |approved| {
            if reply.set(approved).is_ok() {
                crate::engine::wake_all_windows();
            }
        });
    }

    /// Closes the prompt and drops what waited for it.
    pub(crate) fn cancel_auth_prompt(&mut self) {
        self.password_auth_prompt = None;
        self.pending_password_auth = None;
    }
}

/// Drops a Settings action waiting for the device owner, and Elaris's prompt for it, once
/// Settings no longer shows saved passwords. A fill, an update or a clear waiting for an answer
/// stays, since it was asked for elsewhere.
pub(super) fn forget_settings_question(state: &mut AppState) {
    if state
        .pending_password_auth
        .as_ref()
        .is_some_and(|auth| auth.action.settings_login().is_some())
    {
        state.pending_password_auth = None;
        state.password_auth_prompt = None;
    }
}

/// Takes the device owner's answer, and says what came of a clear that waited for it. Returns
/// whether anything changed.
pub(in crate::app) fn poll_auth(state: &mut AppState, tx: &mut Tx) -> bool {
    let answered = poll_answer(state, tx);
    settle_clear_data(state, tx) || answered
}

/// Says the saved passwords Clear Browsing Data included stay, once the device owner said no or
/// closed the prompt. A yes clears them, which says so itself. Returns whether anything changed.
fn settle_clear_data(state: &mut AppState, tx: &mut Tx) -> bool {
    if !state.clear_data_passwords_wait || state.asking_owner_to_clear() {
        return false;
    }
    state.clear_data_passwords_wait = false;
    let toast = crate::toast::Toast::new("Saved passwords unchanged")
        .icon(&crate::ui::icons::PASSKEY)
        .detail(
            "Clearing browsing data left them, since you didn\u{2019}t confirm it\u{2019}s you.",
        );
    state.toasts.show(tx, toast);
    true
}

/// Runs the action the device owner just approved, unless it no longer applies: Settings left the
/// Passwords page or the login went while they were asked, or the tab to fill left its site. A
/// wrong password keeps Elaris's prompt open for another try. Returns whether anything changed.
fn poll_answer(state: &mut AppState, tx: &mut Tx) -> bool {
    let Some(&approved) = state
        .pending_password_auth
        .as_ref()
        .and_then(|auth| auth.answer.get())
    else {
        return false;
    };
    let Some(PasswordAuth { action, .. }) = state.pending_password_auth.take() else {
        return false;
    };
    if !approved {
        if let Some(prompt) = &mut state.password_auth_prompt {
            prompt.checking = false;
            prompt.failed = true;
            state.pending_password_auth = Some(PasswordAuth {
                action,
                answer: Arc::default(),
            });
        }
        return true;
    }
    state.password_auth_prompt = None;
    state.owner_said_yes();
    let applies = match action.settings_login() {
        Some(id) => showing_password_settings(state) && state.has_login(id),
        None => true,
    };
    if applies {
        state.run_password_action(action, tx);
    }
    true
}
