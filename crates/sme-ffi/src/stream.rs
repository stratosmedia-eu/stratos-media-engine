// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Byte streams across the boundary (ABI-02): the caller's read and seek callbacks behind an `sme_stream_t` handle,
//! seen by the engine as `std::io::Read + Seek` (the shape of `sme-media`'s byte source, PROBE-01).
//!
//! - **Pull model:** the engine asks for bytes into its own buffer; the caller copies at most `capacity` bytes. For
//!   input already in memory, `sme_probe_open_memory` borrows the caller's buffer instead (no copy at all).
//! - **Cancellation:** `sme_stream_cancel` sets a flag checked before every callback; a callback may also return
//!   `SME_ERR_CANCELLED` itself. Either way the running operation returns `SME_ERR_CANCELLED`.
//! - **Early close:** `sme_stream_free` waits for a callback in flight (the state mutex), then marks the stream closed,
//!   so no callback runs after it returns and the caller may release `user_data`. An operation still running on
//!   another thread then gets `SME_ERR_CANCELLED`.
//! - Nothing a callback reports is trusted: a byte count above the capacity is an I/O error.

use std::ffi::c_void;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::{SME_ERR_CANCELLED, SME_ERR_IO, SME_OK, raw};

/// `typedef int32_t (*sme_read_fn)(void *user_data, uint8_t *buffer, size_t capacity, size_t *out_read)`.
pub type SmeReadFn =
    unsafe extern "C" fn(user_data: *mut c_void, buffer: *mut u8, capacity: usize, out_read: *mut usize) -> i32;

/// `typedef int32_t (*sme_seek_fn)(void *user_data, uint64_t offset)`: to an absolute offset.
pub type SmeSeekFn = unsafe extern "C" fn(user_data: *mut c_void, offset: u64) -> i32;

/// `length` value for a stream whose length is unknown.
pub(crate) const UNKNOWN_LENGTH: u64 = crate::SME_LENGTH_UNKNOWN;

/// The caller's stream.
pub(crate) struct StreamData {
    read: SmeReadFn,
    seek: Option<SmeSeekFn>,
    /// The caller's pointer as an address with exposed provenance (see `log.rs`); handed back, never dereferenced.
    user_data: usize,
    length: u64,
    cancelled: AtomicBool,
    /// Held while a callback runs; `closed` is set by `sme_stream_free`.
    state: Mutex<StreamState>,
}

struct StreamState {
    closed: bool,
    /// The input's position as far as SME knows it: `None` until the first seek (the caller's stream may start
    /// anywhere), then advanced by every read.
    position: Option<u64>,
}

impl StreamData {
    pub(crate) fn new(read: SmeReadFn, seek: Option<SmeSeekFn>, user_data: *mut c_void, length: u64) -> Self {
        Self {
            read,
            seek,
            user_data: user_data.expose_provenance(),
            length,
            cancelled: AtomicBool::new(false),
            state: Mutex::new(StreamState {
                closed: false,
                position: None,
            }),
        }
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Waits for a callback in flight, then stops all further callbacks.
    pub(crate) fn close(&self) {
        self.cancel();
        self.lock().closed = true;
    }

    /// The input's length as the caller gave it (`SME_LENGTH_UNKNOWN` when not known).
    pub(crate) fn length(&self) -> u64 {
        self.length
    }

    /// Whether the caller gave a seek callback.
    pub(crate) fn is_seekable(&self) -> bool {
        self.seek.is_some()
    }

    /// A reader for one operation; reads start at the stream's current position.
    pub(crate) fn reader(&self) -> StreamReader<'_> {
        StreamReader { stream: self }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StreamState> {
        // The state is two plain fields updated after a callback returns; a panic cannot leave them half-written.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn user_data(&self) -> *mut c_void {
        std::ptr::with_exposed_provenance_mut(self.user_data)
    }
}

/// `Read + Seek` over a [`StreamData`]. Errors carry the SME status as the inner error ([`status_of`]).
pub(crate) struct StreamReader<'a> {
    stream: &'a StreamData,
}

/// The `io::Error` for an SME status.
fn status_error(status: i32, text: &'static str) -> io::Error {
    io::Error::other(StatusError { status, text })
}

/// An SME status inside an `io::Error`.
#[derive(Debug)]
struct StatusError {
    status: i32,
    text: &'static str,
}

impl std::fmt::Display for StatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.text)
    }
}

impl std::error::Error for StatusError {}

/// The SME status and text for an error from a [`StreamReader`]; `SME_ERR_IO` for any other error.
pub(crate) fn status_of(error: &io::Error) -> (i32, String) {
    match error.get_ref().and_then(|inner| inner.downcast_ref::<StatusError>()) {
        Some(status) => (status.status, status.text.to_owned()),
        None => (SME_ERR_IO, error.to_string()),
    }
}

impl Read for StreamReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut state = self.stream.lock();
        if state.closed || self.stream.cancelled.load(Ordering::Relaxed) {
            return Err(status_error(SME_ERR_CANCELLED, "stream cancelled or closed"));
        }
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut count = 0usize;
        let status = raw::call_read(self.stream.read, self.stream.user_data(), buffer, &mut count);
        match status {
            SME_OK if count <= buffer.len() => {
                // usize → u64 cannot lose bits on the 32- and 64-bit targets SME supports.
                state.position = state.position.map(|position| position.saturating_add(count as u64));
                Ok(count)
            }
            SME_OK => Err(status_error(
                SME_ERR_IO,
                "read callback reported more bytes than the capacity",
            )),
            SME_ERR_CANCELLED => Err(status_error(SME_ERR_CANCELLED, "read callback cancelled")),
            _ => Err(status_error(SME_ERR_IO, "read callback failed")),
        }
    }
}

impl Seek for StreamReader<'_> {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let mut state = self.stream.lock();
        if state.closed || self.stream.cancelled.load(Ordering::Relaxed) {
            return Err(status_error(SME_ERR_CANCELLED, "stream cancelled or closed"));
        }
        let offset = match target {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(delta) => match state.position {
                Some(position) => position.checked_add_signed(delta),
                None => return Err(status_error(SME_ERR_IO, "relative seek before the position is known")),
            },
            SeekFrom::End(delta) if self.stream.length != UNKNOWN_LENGTH => {
                self.stream.length.checked_add_signed(delta)
            }
            SeekFrom::End(_) => {
                return Err(status_error(
                    SME_ERR_IO,
                    "seek from the end of a stream of unknown length",
                ));
            }
        }
        .ok_or_else(|| status_error(SME_ERR_IO, "seek before the start or past 2^64"))?;
        if state.position == Some(offset) {
            return Ok(offset);
        }
        let Some(seek) = self.stream.seek else {
            return Err(status_error(SME_ERR_IO, "stream is not seekable"));
        };
        match raw::call_seek(seek, self.stream.user_data(), offset) {
            SME_OK => {
                state.position = Some(offset);
                Ok(offset)
            }
            SME_ERR_CANCELLED => Err(status_error(SME_ERR_CANCELLED, "seek callback cancelled")),
            _ => Err(status_error(SME_ERR_IO, "seek callback failed")),
        }
    }
}
