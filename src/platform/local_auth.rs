// SPDX-License-Identifier: GPL-3.0-only

//! Asking the device owner to prove who they are before something private, such as a saved
//! password, shows. macOS asks with its own prompt: Touch ID, a paired Watch or the login
//! password. Linux has no such prompt, so Elaris asks for the account password and PAM checks it.
//! Where neither works the answer is no.

use elaris::passwords::Secret;

/// How the device owner proves who they are here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    /// The system asks with its own prompt; see [`authenticate`].
    System,
    /// Elaris asks for the account password and the system checks it; see [`check_password`].
    Password,
    /// Nothing here can check, so nothing private shows.
    Unavailable,
}

/// How this system checks the device owner.
pub(crate) fn method() -> Method {
    #[cfg(test)]
    return test::method();
    #[cfg(all(not(test), target_os = "macos"))]
    return Method::System;
    #[cfg(all(not(test), target_os = "linux"))]
    return if super::linux::pam::available() {
        Method::Password
    } else {
        Method::Unavailable
    };
    #[cfg(all(not(test), not(any(target_os = "macos", target_os = "linux"))))]
    return Method::Unavailable;
}

/// Whether filling a saved password asks too. The system's prompt is quick to answer, so macOS
/// asks before a fill, as Safari does; typing the account password for each fill would not be.
pub(crate) fn gates_fill() -> bool {
    #[cfg(test)]
    return test::gates_fill();
    #[cfg(not(test))]
    return method() == Method::System;
}

/// The account whose password [`check_password`] wants, for the prompt to name.
pub(crate) fn account() -> Option<String> {
    #[cfg(test)]
    return Some("ada".to_owned());
    #[cfg(all(not(test), target_os = "linux"))]
    return super::linux::pam::account();
    #[cfg(all(not(test), not(target_os = "linux")))]
    return None;
}

/// Asks the device owner with the system's prompt, saying why with `reason`, and calls `done`
/// with whether they authenticated. It never waits: `done` runs later on a thread of the system's
/// choosing. Without [`Method::System`] the answer is no.
pub(crate) fn authenticate(reason: &str, done: impl FnOnce(bool) + Send + 'static) {
    #[cfg(test)]
    test::authenticate(reason, Box::new(done));
    #[cfg(all(not(test), target_os = "macos"))]
    super::macos::local_auth::authenticate(reason, Box::new(done));
    #[cfg(all(not(test), not(target_os = "macos")))]
    {
        let _ = reason;
        done(false);
    }
}

/// Checks `password` against the account's on a thread of its own, since a wrong one makes the
/// system wait, and calls `done` there with whether it matched. Without [`Method::Password`] the
/// answer is no.
pub(crate) fn check_password(password: Secret, done: impl FnOnce(bool) + Send + 'static) {
    #[cfg(test)]
    test::check_password(&password, Box::new(done));
    #[cfg(all(not(test), target_os = "linux"))]
    {
        let spawned = std::thread::Builder::new()
            .name("elaris-local-auth".to_owned())
            .spawn(move || done(super::linux::pam::check(&password)));
        if let Err(error) = spawned {
            elaris_core::log::error!("passwords", "cannot check the account password: {error}");
        }
    }
    #[cfg(all(not(test), not(target_os = "linux")))]
    {
        drop(password);
        done(false);
    }
}

/// Tests answer for the device owner on their own thread and never show the system's prompt.
/// Until a test says otherwise, the system's prompt is the method, fills don't ask, and every
/// question is approved at once.
#[cfg(test)]
pub(crate) mod test {
    use std::cell::{Cell, RefCell};

    use super::Method;

    type Done = Box<dyn FnOnce(bool) + Send>;

    enum Answer {
        /// Answers each question as it is asked.
        AtOnce(fn(&str) -> bool),
        /// Keeps each question for [`answer_held`], as the system's prompt waits for the person.
        Held(Vec<Done>),
    }

    thread_local! {
        static ANSWER: RefCell<Answer> = RefCell::new(Answer::AtOnce(|_| true));
        static METHOD: Cell<Method> = const { Cell::new(Method::System) };
        static GATES_FILL: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn method() -> Method {
        METHOD.get()
    }

    pub(super) fn gates_fill() -> bool {
        GATES_FILL.get()
    }

    /// Makes this thread check the device owner as `method` says.
    pub(crate) fn set_method(method: Method) {
        METHOD.set(method);
    }

    /// Makes this thread ask before filling a saved password, as macOS does.
    pub(crate) fn set_gates_fill(gates: bool) {
        GATES_FILL.set(gates);
    }

    pub(super) fn authenticate(reason: &str, done: Done) {
        answer(reason, done);
    }

    /// The password is answered as a reason would be: `answer` sees the typed password.
    pub(super) fn check_password(password: &elaris::passwords::Secret, done: Done) {
        answer(password.expose(), done);
    }

    fn answer(question: &str, done: Done) {
        let at_once = ANSWER.with_borrow(|answer| match answer {
            Answer::AtOnce(answer) => Some(*answer),
            Answer::Held(_) => None,
        });
        match at_once {
            Some(answer) => done(answer(question)),
            None => ANSWER.with_borrow_mut(|answer| {
                if let Answer::Held(held) = answer {
                    held.push(done);
                }
            }),
        }
    }

    /// Answers every later question on this thread at once with `answer(reason)`, or for a
    /// password `answer(password)`.
    pub(crate) fn set_authenticator(answer: fn(&str) -> bool) {
        ANSWER.set(Answer::AtOnce(answer));
    }

    /// Keeps every later question on this thread unanswered until [`answer_held`].
    pub(crate) fn hold_answers() {
        ANSWER.set(Answer::Held(Vec::new()));
    }

    /// Answers the questions kept so far with `approved`, and returns how many there were.
    pub(crate) fn answer_held(approved: bool) -> usize {
        let held = ANSWER.with_borrow_mut(|answer| match answer {
            Answer::Held(held) => std::mem::take(held),
            Answer::AtOnce(_) => Vec::new(),
        });
        let count = held.len();
        for done in held {
            done(approved);
        }
        count
    }
}
