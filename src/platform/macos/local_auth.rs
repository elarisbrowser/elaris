// SPDX-License-Identifier: GPL-3.0-only

//! LocalAuthentication's `LAContext`: Touch ID, a paired Watch or the login password.

use std::sync::{Mutex, PoisonError};

use block2_06::RcBlock;
use objc2_06::rc::Retained;
use objc2_06::runtime::Bool;
use objc2_foundation_06::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};

/// Asks for the device owner with the system's prompt, which reads "Elaris is trying to `reason`",
/// and calls `done` with whether they authenticated. Returns at once; the reply comes on a queue
/// of the system's. A cancelled, failed or impossible check (no password set) answers false.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn authenticate(reason: &str, done: Box<dyn FnOnce(bool) + Send>) {
    // SAFETY: `LAContext` may be created on any thread.
    let context = unsafe { LAContext::new() };
    // The reply keeps the context alive until it comes, since releasing a context cancels its
    // check, and lets go of it then, so the two don't hold each other.
    let waiting: Mutex<Option<(Retained<LAContext>, Box<dyn FnOnce(bool) + Send>)>> =
        Mutex::new(Some((context.clone(), done)));
    let reply = RcBlock::new(move |approved: Bool, _error: *mut NSError| {
        let taken = waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((_context, done)) = taken {
            done(approved.as_bool());
        }
    });
    let reason = NSString::from_str(reason);
    // SAFETY: the reply only moves `Send` work to the caller and drops a context, both of which
    // are safe on the system's reply queue; the reason is non-empty, which the method requires.
    unsafe {
        context.evaluatePolicy_localizedReason_reply(
            LAPolicy::DeviceOwnerAuthentication,
            &reason,
            &reply,
        );
    }
}
