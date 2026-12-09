// SPDX-License-Identifier: GPL-3.0-only

//! Safe owner-thread wrappers for the optional Ladybird C ABI.

mod app;
mod callback;
mod ffi;
mod resources;
mod storage;
mod view;

pub use app::{Ladybird, Waker, gpu_frames_supported, request_gpu_frames, set_presentation_device};
pub use resources::{ProvidedResource, ResourceAsk};
pub use view::WebView;
