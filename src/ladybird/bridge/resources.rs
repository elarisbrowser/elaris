// SPDX-License-Identifier: GPL-3.0-only

//! Package files for `chrome-extension:` URLs: the provider the browser process asks.

use std::ffi::{CStr, CString, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::ffi::{RawResource, RawResourceRequest};

/// One request for a package file, as the browser process knows it.
#[derive(Clone, Debug)]
pub struct ResourceAsk {
    pub url: String,
    /// The serialized origin of the asking document (`null` for an opaque one), or `None` for the
    /// user: a typed URL or a navigation the browser UI started.
    pub initiator: Option<String>,
    pub is_private: bool,
}

/// A file ready to hand to the engine.
#[derive(Clone, Debug)]
pub struct ProvidedResource {
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

type Provider = Box<dyn FnMut(&ResourceAsk) -> Option<ProvidedResource>>;

/// The provider and the buffers its last answer points into, which stay valid until the next call
/// as the C ABI promises.
pub(super) struct ProviderState {
    provider: Provider,
    headers: CString,
    body: Vec<u8>,
}

impl ProviderState {
    pub(super) fn new(provider: Provider) -> Box<Self> {
        Box::new(Self {
            provider,
            headers: CString::default(),
            body: Vec::new(),
        })
    }
}

/// # Safety
/// `context` is the `ProviderState` the bridge was given, `request` and `out` are valid for the
/// call, and the call is made on the thread that owns the bridge.
pub(super) unsafe extern "C" fn provide(
    context: *mut c_void,
    request: *const RawResourceRequest,
    out: *mut RawResource,
) -> i32 {
    // SAFETY: Per the contract above.
    let (state, request, out) =
        unsafe { (&mut *context.cast::<ProviderState>(), &*request, &mut *out) };
    // SAFETY: The strings are NUL-terminated and live for the call.
    let url = unsafe { CStr::from_ptr(request.url) }
        .to_string_lossy()
        .into_owned();
    let initiator = (request.has_initiator != 0).then(|| {
        // SAFETY: As above; the origin is set whenever there is an initiator.
        unsafe { CStr::from_ptr(request.initiator_origin) }
            .to_string_lossy()
            .into_owned()
    });
    let ask = ResourceAsk {
        url,
        initiator,
        is_private: request.is_private != 0,
    };
    // A panic must not unwind into C++; it refuses the request.
    let Ok(Some(resource)) = catch_unwind(AssertUnwindSafe(|| (state.provider)(&ask))) else {
        return 1;
    };
    let pairs: Vec<[&str; 2]> = resource
        .headers
        .iter()
        .map(|(name, value)| [name.as_str(), value.as_str()])
        .collect();
    let Ok(headers) = serde_json::to_string(&pairs)
        .map_err(drop)
        .and_then(|json| CString::new(json).map_err(drop))
    else {
        return 1;
    };
    state.headers = headers;
    state.body = resource.body;
    out.headers_json = state.headers.as_ptr();
    out.body = state.body.as_ptr();
    out.body_len = state.body.len();
    0
}
