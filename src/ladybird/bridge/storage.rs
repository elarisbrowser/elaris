// SPDX-License-Identifier: GPL-3.0-only

//! The handler the browser process asks for each `chrome.storage` call.

use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

type Handler = Box<dyn FnMut(&str, &str) -> Option<String>>;

/// The handler and the buffer its last answer points into, which stays valid until the next call as
/// the C ABI promises.
pub(super) struct StorageState {
    handler: Handler,
    answer: CString,
}

impl StorageState {
    pub(super) fn new(handler: Handler) -> Box<Self> {
        Box::new(Self {
            handler,
            answer: CString::default(),
        })
    }
}

/// # Safety
/// `context` is the `StorageState` the bridge was given, `extension` and `request` are
/// NUL-terminated strings valid for the call, and the call is made on the thread that owns the
/// bridge.
pub(super) unsafe extern "C" fn handle_storage(
    context: *mut c_void,
    extension: *const c_char,
    request: *const c_char,
) -> *const c_char {
    // SAFETY: Per the contract above.
    let (state, extension, request) = unsafe {
        (
            &mut *context.cast::<StorageState>(),
            CStr::from_ptr(extension).to_string_lossy(),
            CStr::from_ptr(request).to_string_lossy(),
        )
    };
    // A panic must not unwind into C++; it answers with an error.
    let Ok(Some(answer)) = catch_unwind(AssertUnwindSafe(|| (state.handler)(&extension, &request)))
    else {
        return std::ptr::null();
    };
    let Ok(answer) = CString::new(answer) else {
        return std::ptr::null();
    };
    state.answer = answer;
    state.answer.as_ptr()
}
