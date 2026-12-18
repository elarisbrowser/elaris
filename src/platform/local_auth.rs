// SPDX-License-Identifier: GPL-3.0-only

//! Asking the device owner to prove who they are, as Touch ID, a paired Watch or the login
//! password, before something private such as a saved password shows. Only macOS asks; elsewhere
//! the answer is yes at once, so the caller acts as it would without the question.

/// Asks the device owner to authenticate, saying why with `reason`, and calls `done` with whether
/// they did. It never waits: on macOS `done` runs later on a thread of the system's choosing, and
/// elsewhere it runs before this returns.
pub(crate) fn authenticate(reason: &str, done: impl FnOnce(bool) + Send + 'static) {
    #[cfg(test)]
    test::authenticate(reason, Box::new(done));
    #[cfg(all(not(test), target_os = "macos"))]
    super::macos::local_auth::authenticate(reason, Box::new(done));
    #[cfg(all(not(test), not(target_os = "macos")))]
    {
        let _ = reason;
        done(true);
    }
}

/// Tests answer for the device owner on their own thread and never show the system's prompt.
/// Until a test says otherwise, every question is approved at once, as on Linux.
#[cfg(test)]
pub(crate) mod test {
    use std::cell::RefCell;

    type Done = Box<dyn FnOnce(bool) + Send>;

    enum Answer {
        /// Answers each question as it is asked.
        AtOnce(fn(&str) -> bool),
        /// Keeps each question for [`answer_held`], as the system's prompt waits for the person.
        Held(Vec<Done>),
    }

    thread_local! {
        static ANSWER: RefCell<Answer> = RefCell::new(Answer::AtOnce(|_| true));
    }

    pub(super) fn authenticate(reason: &str, done: Done) {
        let at_once = ANSWER.with_borrow(|answer| match answer {
            Answer::AtOnce(answer) => Some(*answer),
            Answer::Held(_) => None,
        });
        match at_once {
            Some(answer) => done(answer(reason)),
            None => ANSWER.with_borrow_mut(|answer| {
                if let Answer::Held(held) = answer {
                    held.push(done);
                }
            }),
        }
    }

    /// Answers every later question on this thread at once with `answer(reason)`.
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
