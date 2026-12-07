// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The leaf functions: the only `unsafe` blocks of `sme-ffi` outside the tests (E-11 D5, card ABI-08).
//!
//! Each function does one job, either turning a pointer from the caller into a reference (after checking what can be
//! checked: null, alignment, `isize::MAX`) or calling one function the caller handed over. No logic lives around
//! them; the exports in `lib.rs`, `log.rs` and `stream.rs` call these and stay free of `unsafe` blocks. The test
//! `unsafe_blocks_live_only_in_raw` (in `lib.rs`) keeps it that way, since the crate opts out of the `unsafe_code`
//! lint as a whole instead of allowing it per function.
//!
//! Every block names the invariant it relies on and who guarantees it (Clippy's `undocumented_unsafe_blocks` is
//! denied for the crate).

use std::ffi::c_void;

use crate::{SmeLogFn, SmeReadFn, SmeSeekFn};

/// Borrows `len` bytes at `ptr` as a slice; `None` for a null pointer with a non-zero length or a length above
/// `isize::MAX`.
pub(crate) fn input_bytes<'a>(ptr: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if ptr.is_null() || len > isize::MAX as usize {
        return None;
    }
    // SAFETY: non-null and within isize::MAX (checked above); the caller guarantees `len` readable bytes that stay
    // valid and unchanged for the duration of the call (the contract of every export in sme.h).
    Some(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// Borrows `len` writable bytes at `ptr`; `None` as for [`input_bytes`].
pub(crate) fn output_bytes<'a>(ptr: *mut u8, len: usize) -> Option<&'a mut [u8]> {
    if len == 0 {
        return Some(&mut []);
    }
    if ptr.is_null() || len > isize::MAX as usize {
        return None;
    }
    // SAFETY: non-null and within isize::MAX (checked above); the caller guarantees `len` writable bytes that no one
    // else reads or writes during the call.
    Some(unsafe { std::slice::from_raw_parts_mut(ptr, len) })
}

/// Writes `value` to `*ptr` (an out-parameter); `false` when `ptr` is null or misaligned.
pub(crate) fn write_out<T: Copy>(ptr: *mut T, value: T) -> bool {
    if ptr.is_null() || !ptr.is_aligned() {
        return false;
    }
    // SAFETY: non-null and aligned (checked above); the caller guarantees it points to a writable T (the
    // out-parameter contract of every export in sme.h). T is Copy, so nothing old is dropped.
    unsafe { ptr.write(value) };
    true
}

/// Calls the caller's log function with `message`. `log::log` holds the sink's read lock for the duration.
pub(crate) fn call_log(callback: SmeLogFn, user_data: *mut c_void, level: i32, message: &str) {
    // SAFETY: the caller of sme_set_log_callback guarantees (sme.h) that `callback` stays callable with `user_data`
    // until it is replaced, and that it does not unwind; replacing it waits for this call (read lock held by `log`).
    // `message` is a live &str: its pointer is valid for `message.len()` bytes for the duration of the call, and the
    // contract says the callback keeps no pointer after it returns.
    unsafe { callback(user_data, level, message.as_ptr(), message.len()) }
}

/// Calls the caller's read function into `buffer`.
pub(crate) fn call_read(read: SmeReadFn, user_data: *mut c_void, buffer: &mut [u8], count: &mut usize) -> i32 {
    // SAFETY: `buffer` is a live, exclusive slice: its pointer is valid for `buffer.len()` writable bytes and `count`
    // for one usize, both only for the duration of the call (sme.h: the callback keeps no pointer). The caller of
    // sme_stream_create guarantees `read` stays callable with `user_data` until sme_stream_free returns, which waits
    // for this call (the state mutex is held by our caller), and that it does not unwind.
    unsafe { read(user_data, buffer.as_mut_ptr(), buffer.len(), count) }
}

/// Calls the caller's seek function.
pub(crate) fn call_seek(seek: SmeSeekFn, user_data: *mut c_void, offset: u64) -> i32 {
    // SAFETY: as for `call_read`; no pointer is passed besides the caller's own `user_data`.
    unsafe { seek(user_data, offset) }
}
