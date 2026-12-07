// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The log callback (ABI-01): one process-wide callback with a minimum level, set by `sme_set_log_callback`. Messages
//! are the engine's own short UTF-8 text, never file content; any message that names a URL must format it with
//! [`sme_core::format_url_for_output`] (E-26, LIVE-06). A call in flight holds a read lock, so replacing or removing the
//! callback waits until no call uses the old one; the callback therefore must not call back into SME.

use std::ffi::c_void;
use std::sync::{PoisonError, RwLock};

use crate::{SME_LOG_ERROR, SME_LOG_TRACE, raw};

/// `typedef void (*sme_log_fn)(void *user_data, int32_t level, const uint8_t *message, size_t message_len)`.
pub type SmeLogFn = unsafe extern "C" fn(user_data: *mut c_void, level: i32, message: *const u8, message_len: usize);

#[derive(Clone, Copy)]
struct Sink {
    callback: SmeLogFn,
    /// The caller's pointer, kept as its address (with exposed provenance) so the static is `Send + Sync` without an
    /// `unsafe impl`; SME never dereferences it, it only hands it back.
    user_data: usize,
    min_level: i32,
}

static SINK: RwLock<Option<Sink>> = RwLock::new(None);

/// Whether `level` is one of the `SME_LOG_*` values.
pub(crate) fn is_level(level: i32) -> bool {
    (SME_LOG_ERROR..=SME_LOG_TRACE).contains(&level)
}

/// Replaces the callback (`None` removes it). Waits for calls in flight to the old one.
pub(crate) fn set(callback: Option<SmeLogFn>, user_data: *mut c_void, min_level: i32) {
    let sink = callback.map(|callback| Sink {
        callback,
        user_data: user_data.expose_provenance(),
        min_level,
    });
    *SINK.write().unwrap_or_else(PoisonError::into_inner) = sink;
}

/// Sends `message` at `level` to the callback, if one is set and the level passes its filter.
pub(crate) fn log(level: i32, message: &str) {
    // The lock only guards a Copy value; poisoning cannot leave it inconsistent.
    let guard = SINK.read().unwrap_or_else(PoisonError::into_inner);
    if let Some(sink) = guard.as_ref().filter(|sink| level <= sink.min_level) {
        call(sink, level, message);
    }
}

/// Hands `message` to the sink's callback through the leaf function.
fn call(sink: &Sink, level: i32, message: &str) {
    let user_data = std::ptr::with_exposed_provenance_mut::<c_void>(sink.user_data);
    raw::call_log(sink.callback, user_data, level, message);
}
