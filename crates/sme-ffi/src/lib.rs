// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The C ABI of the Stratos Media Engine (E-02). `include/sme.h` is the matching header; keep both in step and bump
//! [`SME_ABI_VERSION`] on every breaking change.
//!
//! Rules for every export (the code-style rules, "Rust" and "The C ABI"):
//! - only C types cross the boundary: integers, pointers, pointer + length pairs; no Rust types, no NUL-terminated
//!   strings in new functions;
//! - the return value is an `SME_*` status code; results go through out-parameters;
//! - no panic crosses the boundary ([`guard`]);
//! - `unsafe` blocks live only in the leaf functions of the `raw` module, each with a SAFETY comment; the exports
//!   carry the unsafe `no_mangle` attribute but no `unsafe` block (E-11 D5, ABI-08; the crate opts out of the
//!   `unsafe_code` lint as a whole, and the test `unsafe_blocks_live_only_in_raw` checks the rule).

mod error;
mod handle;
mod log;
mod probe_result;
mod raw;
mod stream;

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use raw::{input_bytes, output_bytes, write_out};

pub use log::SmeLogFn;
pub use probe_result::{SmeFormatInfo, SmeStreamInfo};
pub use stream::{SmeReadFn, SmeSeekFn};

/// Version of this C ABI. A caller compares it with the version it was built against before calling anything else.
/// 2: handles, last error and the log callback (ABI-01). 3: byte streams and the probe proof (ABI-02). 4: the probe
/// (`sme_probe_open`, result handle and getters, `SME_ERR_MALFORMED`, `SME_ERR_UNSUPPORTED`). 5: the ABI-02
/// proof exports `sme_probe_stream`, `sme_probe_memory` and `sme_probe_info_t` removed (ABI-07). 6: more
/// disposition flags; the language field is empty when the stream has no language tag.
pub const SME_ABI_VERSION: u32 = 6;

/// The call succeeded.
pub const SME_OK: i32 = 0;
/// A pointer was null where data was expected, a length was too large, or text was not UTF-8.
pub const SME_ERR_INVALID_ARGUMENT: i32 = 1;
/// The output buffer is too small; the required length was written to the length out-parameter.
pub const SME_ERR_BUFFER_TOO_SMALL: i32 = 2;
/// A bug inside the engine (a caught panic). The call had no effect.
pub const SME_ERR_INTERNAL: i32 = 3;
/// A handle was null, already freed, or not one this library issued for that type.
pub const SME_ERR_INVALID_HANDLE: i32 = 4;
/// Reading or seeking the caller's input failed (a callback returned an error or broke its contract).
pub const SME_ERR_IO: i32 = 5;
/// The operation was cancelled (`sme_stream_cancel`, `sme_stream_free`, or a callback returned this status).
pub const SME_ERR_CANCELLED: i32 = 6;
/// The input breaks its format's rules or one of SME's limits: a normal outcome for a hostile file (the offset goes
/// to an out-parameter, the reason to the last error), not a bug.
pub const SME_ERR_MALFORMED: i32 = 7;
/// The input may be fine, but SME cannot read it yet (a container or feature not implemented).
pub const SME_ERR_UNSUPPORTED: i32 = 8;

/// The container could not be named from the first bytes.
pub const SME_CONTAINER_UNKNOWN: u32 = 0;
/// ISO-BMFF: MP4, MOV, fragmented MP4.
pub const SME_CONTAINER_MP4: u32 = 1;
/// Matroska or WebM (EBML).
pub const SME_CONTAINER_MATROSKA: u32 = 2;
/// MPEG transport stream.
pub const SME_CONTAINER_MPEGTS: u32 = 3;

/// Video stream (`sme_stream_info_t.kind`).
pub const SME_STREAM_KIND_VIDEO: u32 = 1;
/// Audio stream.
pub const SME_STREAM_KIND_AUDIO: u32 = 2;
/// Subtitle stream.
pub const SME_STREAM_KIND_SUBTITLE: u32 = 3;
/// Attachment (a font in Matroska).
pub const SME_STREAM_KIND_ATTACHMENT: u32 = 4;
/// Any other stream (timed metadata, data).
pub const SME_STREAM_KIND_DATA: u32 = 5;

/// `sme_format_info_t.flags`: the duration fields are set.
pub const SME_FORMAT_HAS_DURATION: u32 = 1;
/// `sme_format_info_t.flags`: `bit_rate` is set.
pub const SME_FORMAT_HAS_BIT_RATE: u32 = 2;

/// `sme_stream_info_t.flags`: the duration fields are set.
pub const SME_STREAM_HAS_DURATION: u32 = 1;
/// `sme_stream_info_t.flags`: the stream is the default of its kind.
pub const SME_STREAM_DEFAULT: u32 = 2;
/// `sme_stream_info_t.flags`: the stream must be shown (forced subtitles).
pub const SME_STREAM_FORCED: u32 = 4;
/// `sme_stream_info_t.flags`: for the hearing impaired.
pub const SME_STREAM_HEARING_IMPAIRED: u32 = 8;
/// `sme_stream_info_t.flags`: for the visually impaired.
pub const SME_STREAM_VISUAL_IMPAIRED: u32 = 16;
/// `sme_stream_info_t.flags`: a commentary stream.
pub const SME_STREAM_COMMENT: u32 = 32;
/// `sme_stream_info_t.flags`: the original-language stream.
pub const SME_STREAM_ORIGINAL: u32 = 64;
/// `sme_stream_info_t.flags`: a dubbed stream.
pub const SME_STREAM_DUB: u32 = 128;
/// `sme_stream_info_t.flags`: a cover picture stored as a stream.
pub const SME_STREAM_ATTACHED_PIC: u32 = 256;

/// `field` for [`sme_probe_stream_bytes`]: ffprobe's `codec_name` (UTF-8).
pub const SME_STREAM_FIELD_CODEC_NAME: u32 = 1;
/// The language tag ffprobe prints, ISO 639-2 (UTF-8; empty when the stream has none).
pub const SME_STREAM_FIELD_LANGUAGE: u32 = 2;
/// ffprobe's `profile` (UTF-8; empty when not known).
pub const SME_STREAM_FIELD_PROFILE: u32 = 3;
/// ffprobe's `pix_fmt` (UTF-8; empty when not known).
pub const SME_STREAM_FIELD_PIX_FMT: u32 = 4;
/// ffprobe's `channel_layout` (UTF-8; empty when not known).
pub const SME_STREAM_FIELD_CHANNEL_LAYOUT: u32 = 5;
/// The codec configuration from the container (`avcC`, `CodecPrivate`; bytes, empty when not read).
pub const SME_STREAM_FIELD_CODEC_PRIVATE: u32 = 6;

/// `length` for [`sme_stream_create`] when the input's length is unknown (`UINT64_MAX`).
pub const SME_LENGTH_UNKNOWN: u64 = 0xFFFF_FFFF_FFFF_FFFF;

/// Error: an operation failed.
pub const SME_LOG_ERROR: i32 = 1;
/// Warning: something unexpected that the engine handled.
pub const SME_LOG_WARNING: i32 = 2;
/// Information: start and end of larger operations.
pub const SME_LOG_INFO: i32 = 3;
/// Debug: details for developers (handle lifetimes, decisions).
pub const SME_LOG_DEBUG: i32 = 4;
/// Trace: very detailed, per packet or per call.
pub const SME_LOG_TRACE: i32 = 5;

/// The opaque engine context behind `sme_context_t *` (ABI-01's handle exemplar). Never constructed: a context handle
/// is an id in the context table ([`handle`]), not the address of this type.
pub struct SmeContext {
    _opaque: [u8; 0],
}

/// What a context holds. For now only its id; per-engine settings (limits, log level) come here later.
struct ContextData {
    id: u64,
}

static CONTEXTS: handle::HandleTable<ContextData> = handle::HandleTable::new();

/// The opaque byte stream behind `sme_stream_t *` (ABI-02); an id in the stream table, like [`SmeContext`].
pub struct SmeStream {
    _opaque: [u8; 0],
}

static STREAMS: handle::HandleTable<stream::StreamData> = handle::HandleTable::new();

/// The opaque probe result behind `sme_probe_t *`; an id in the probe table, like [`SmeContext`].
pub struct SmeProbe {
    _opaque: [u8; 0],
}

static PROBES: handle::HandleTable<probe_result::ProbeData> = handle::HandleTable::new();

/// Returns [`SME_ABI_VERSION`].
#[unsafe(no_mangle)]
pub extern "C" fn sme_abi_version() -> u32 {
    SME_ABI_VERSION
}

/// Writes the greeting for `name` (UTF-8, `name_len` bytes, may be empty) into `out` as UTF-8 without a terminating
/// NUL. Proves the chain from a caller to the engine; see `sme.h` for the full contract.
///
/// Always writes the greeting's length to `*out_len`. Returns [`SME_OK`], [`SME_ERR_BUFFER_TOO_SMALL`] when
/// `out_capacity` is less than that length (nothing is written to `out`), or [`SME_ERR_INVALID_ARGUMENT`].
///
/// # Safety
///
/// `name` points to `name_len` readable bytes (or `name_len` is 0), `out` points to `out_capacity` writable bytes
/// (or `out_capacity` is 0), `out_len` points to a writable `size_t`, and none of them overlap.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_hello(
    name: *const u8,
    name_len: usize,
    out: *mut u8,
    out_capacity: usize,
    out_len: *mut usize,
) -> i32 {
    guard(|| {
        let Some(name) = input_bytes(name, name_len) else {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_hello: name is null with a non-zero length",
            );
        };
        let Ok(name) = std::str::from_utf8(name) else {
            return fail(SME_ERR_INVALID_ARGUMENT, "sme_hello: name is not UTF-8");
        };
        copy_out(&sme_core::hello(name), out, out_capacity, out_len, "sme_hello")
    })
}

/// Copies this thread's last error text (UTF-8, no NUL, at most 512 bytes; empty when the last call on this thread
/// succeeded) into `out`, in the same pattern as [`sme_hello`]. Does not change the last error itself.
///
/// # Safety
///
/// As for [`sme_hello`]'s `out`, `out_capacity` and `out_len`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_last_error(out: *mut u8, out_capacity: usize, out_len: *mut usize) -> i32 {
    // Not `guard`: that would clear the text this function reports.
    catch_unwind(AssertUnwindSafe(|| {
        error::with(|text| copy_bytes(text.as_bytes(), out, out_capacity, out_len))
    }))
    .unwrap_or(SME_ERR_INTERNAL)
}

/// Sets the process-wide log callback (null removes it) with the most detailed level it receives (`min_level`, one
/// of `SME_LOG_*`; `SME_LOG_ERROR` gets errors only). Waits until no call to the previous callback is in flight.
///
/// # Safety
///
/// `callback` stays callable with `user_data` from any thread until it is replaced; it does not unwind (C++
/// exceptions, Rust panics, .NET exceptions are caught inside it), does not call into SME, and keeps no pointer to
/// `message` after it returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_set_log_callback(
    callback: Option<SmeLogFn>,
    user_data: *mut c_void,
    min_level: i32,
) -> i32 {
    guard(|| {
        if callback.is_some() && !log::is_level(min_level) {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_set_log_callback: min_level is not an SME_LOG_* value",
            );
        }
        log::set(callback, user_data, min_level);
        SME_OK
    })
}

/// Creates an engine context and writes its handle to `*out_context` (null on failure). Free it with
/// [`sme_context_free`].
///
/// # Safety
///
/// `out_context` points to a writable `sme_context_t *`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_context_create(out_context: *mut *mut SmeContext) -> i32 {
    guard(|| {
        if !write_out(out_context, std::ptr::null_mut()) {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_context_create: out_context is null or misaligned",
            );
        }
        let Some(id) = CONTEXTS.insert(|id| ContextData { id: id as u64 }) else {
            return fail(SME_ERR_INTERNAL, "sme_context_create: handle ids exhausted");
        };
        // Cannot fail: the same pointer was written successfully above.
        write_out(out_context, handle::to_pointer(id));
        log::log(SME_LOG_DEBUG, &format!("context {id} created"));
        SME_OK
    })
}

/// Frees a context. Null is a no-op ([`SME_OK`]); a handle that was already freed or never issued returns
/// [`SME_ERR_INVALID_HANDLE`] and changes nothing. A call on another thread that is still using the context finishes
/// first.
#[unsafe(no_mangle)]
pub extern "C" fn sme_context_free(context: *mut SmeContext) -> i32 {
    guard(|| {
        if context.is_null() {
            return SME_OK;
        }
        let id = handle::from_pointer(context);
        if !CONTEXTS.remove(id) {
            return fail(
                SME_ERR_INVALID_HANDLE,
                "sme_context_free: not a live context (freed twice?)",
            );
        }
        log::log(SME_LOG_DEBUG, &format!("context {id} freed"));
        SME_OK
    })
}

/// Writes the context's id (unique in this process, never reused; for log correlation) to `*out_id`.
///
/// # Safety
///
/// `out_id` points to a writable `uint64_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_context_id(context: *const SmeContext, out_id: *mut u64) -> i32 {
    guard(|| {
        let Some(data) = CONTEXTS.get(handle::from_pointer(context)) else {
            return fail(SME_ERR_INVALID_HANDLE, "sme_context_id: not a live context");
        };
        if !write_out(out_id, data.id) {
            return fail(SME_ERR_INVALID_ARGUMENT, "sme_context_id: out_id is null or misaligned");
        }
        SME_OK
    })
}

/// Creates a byte stream over the caller's callbacks (ABI-02) and writes its handle to `*out_stream` (null on
/// failure). `read` is required; `seek` may be null (then the input is read once, front to back). `length` is the
/// input's length in bytes or [`SME_LENGTH_UNKNOWN`]. Free it with [`sme_stream_free`].
///
/// # Safety
///
/// `read` and `seek` stay callable with `user_data` from any thread until [`sme_stream_free`] returns; they do not
/// unwind, do not call into SME for this stream, write at most `capacity` bytes to `buffer` and keep no pointer after
/// they return. `out_stream` points to a writable `sme_stream_t *`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_stream_create(
    read: Option<SmeReadFn>,
    seek: Option<SmeSeekFn>,
    user_data: *mut c_void,
    length: u64,
    out_stream: *mut *mut SmeStream,
) -> i32 {
    guard(|| {
        if !write_out(out_stream, std::ptr::null_mut()) {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_stream_create: out_stream is null or misaligned",
            );
        }
        let Some(read) = read else {
            return fail(SME_ERR_INVALID_ARGUMENT, "sme_stream_create: read is null");
        };
        let Some(id) = STREAMS.insert(|_| stream::StreamData::new(read, seek, user_data, length)) else {
            return fail(SME_ERR_INTERNAL, "sme_stream_create: handle ids exhausted");
        };
        // Cannot fail: the same pointer was written successfully above.
        write_out(out_stream, handle::to_pointer(id));
        SME_OK
    })
}

/// Cancels the stream: the operation running on it (and every later one) returns [`SME_ERR_CANCELLED`] at its next
/// read or seek. Any thread may call it, also while an operation runs.
#[unsafe(no_mangle)]
pub extern "C" fn sme_stream_cancel(stream: *const SmeStream) -> i32 {
    guard(|| match STREAMS.get(handle::from_pointer(stream)) {
        Some(data) => {
            data.cancel();
            SME_OK
        }
        None => fail(SME_ERR_INVALID_HANDLE, "sme_stream_cancel: not a live stream"),
    })
}

/// Frees a stream (null: no-op). Waits for a callback in flight; no callback runs after it returns, so the caller may
/// release `user_data`. An operation still running on another thread returns [`SME_ERR_CANCELLED`].
#[unsafe(no_mangle)]
pub extern "C" fn sme_stream_free(stream: *mut SmeStream) -> i32 {
    guard(|| {
        if stream.is_null() {
            return SME_OK;
        }
        let id = handle::from_pointer(stream);
        let Some(data) = STREAMS.get(id) else {
            return fail(
                SME_ERR_INVALID_HANDLE,
                "sme_stream_free: not a live stream (freed twice?)",
            );
        };
        if !STREAMS.remove(id) {
            return fail(SME_ERR_INVALID_HANDLE, "sme_stream_free: freed by another thread");
        }
        data.close();
        SME_OK
    })
}

/// Reads up to `out_capacity` bytes from the stream's current position into `out` and writes the count to
/// `*out_read` (0 at the end). The engine's own readers use the same path; this export lets callers and benchmarks
/// measure the boundary.
///
/// # Safety
///
/// `out` points to `out_capacity` writable bytes (or `out_capacity` is 0); `out_read` to a writable `size_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_stream_read(
    stream: *const SmeStream,
    out: *mut u8,
    out_capacity: usize,
    out_read: *mut usize,
) -> i32 {
    guard(|| {
        if !write_out(out_read, 0) {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_stream_read: out_read is null or misaligned",
            );
        }
        let Some(data) = STREAMS.get(handle::from_pointer(stream)) else {
            return fail(SME_ERR_INVALID_HANDLE, "sme_stream_read: not a live stream");
        };
        let Some(buffer) = output_bytes(out, out_capacity) else {
            return fail(SME_ERR_INVALID_ARGUMENT, "sme_stream_read: out is null with a capacity");
        };
        match std::io::Read::read(&mut data.reader(), buffer) {
            Ok(count) => {
                write_out(out_read, count);
                SME_OK
            }
            Err(error) => fail_io("sme_stream_read", &error),
        }
    })
}

/// Probes the stream from its start (`sme_media::probe`) and writes a result handle to `*out_probe` (null on
/// failure). The stream must be seekable and of known length (MP4 keeps its index anywhere in the file). On
/// [`SME_ERR_MALFORMED`] the byte offset goes to `*out_malformed_offset` (0 otherwise) and the reason to the last
/// error; [`SME_ERR_UNSUPPORTED`] for a container SME cannot probe yet; [`SME_ERR_IO`] / [`SME_ERR_CANCELLED`] from
/// the stream. Free the handle with [`sme_probe_free`].
///
/// # Safety
///
/// `out_probe` points to a writable `sme_probe_t *`, `out_malformed_offset` to a writable `uint64_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_probe_open(
    stream: *const SmeStream,
    out_probe: *mut *mut SmeProbe,
    out_malformed_offset: *mut u64,
) -> i32 {
    guard(|| {
        if !write_out(out_probe, std::ptr::null_mut()) || !write_out(out_malformed_offset, 0) {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_probe_open: out_probe or out_malformed_offset is null or misaligned",
            );
        }
        let Some(data) = STREAMS.get(handle::from_pointer(stream)) else {
            return fail(SME_ERR_INVALID_HANDLE, "sme_probe_open: not a live stream");
        };
        if !data.is_seekable() || data.length() == SME_LENGTH_UNKNOWN {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_probe_open: the stream needs a seek callback and a known length",
            );
        }
        let mut source = match sme_media::source::ReaderSource::new(data.reader()) {
            Ok(source) => source,
            Err(error) => return fail_io("sme_probe_open", &error),
        };
        finish_open(
            probe_result::open(&mut source),
            out_probe,
            out_malformed_offset,
            "sme_probe_open",
        )
    })
}

/// [`sme_probe_open`] for input the caller already has in memory, read in place (no copy; the result keeps no
/// pointer to `data`).
///
/// # Safety
///
/// `data` points to `len` readable bytes (or `len` is 0); the out-parameters as for [`sme_probe_open`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_probe_open_memory(
    data: *const u8,
    len: usize,
    out_probe: *mut *mut SmeProbe,
    out_malformed_offset: *mut u64,
) -> i32 {
    guard(|| {
        if !write_out(out_probe, std::ptr::null_mut()) || !write_out(out_malformed_offset, 0) {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_probe_open_memory: out_probe or out_malformed_offset is null or misaligned",
            );
        }
        let Some(bytes) = input_bytes(data, len) else {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_probe_open_memory: data is null with a non-zero length",
            );
        };
        let mut source = sme_media::source::SliceSource::new(bytes);
        finish_open(
            probe_result::open(&mut source),
            out_probe,
            out_malformed_offset,
            "sme_probe_open_memory",
        )
    })
}

/// Stores a probe result as a handle, or reports why there is none.
fn finish_open(
    outcome: Result<probe_result::ProbeData, probe_result::OpenFailure>,
    out_probe: *mut *mut SmeProbe,
    out_malformed_offset: *mut u64,
    function: &str,
) -> i32 {
    match outcome {
        Ok(data) => match PROBES.insert(|_| data) {
            Some(id) => {
                write_out(out_probe, handle::to_pointer(id));
                SME_OK
            }
            None => fail(SME_ERR_INTERNAL, &format!("{function}: handle ids exhausted")),
        },
        Err(failure) => {
            if let Some(offset) = failure.offset {
                write_out(out_malformed_offset, offset);
            }
            fail(failure.status, &format!("{function}: {}", failure.text))
        }
    }
}

/// Frees a probe result (null: no-op). [`SME_ERR_INVALID_HANDLE`] when it is not live.
#[unsafe(no_mangle)]
pub extern "C" fn sme_probe_free(probe: *mut SmeProbe) -> i32 {
    guard(|| {
        if probe.is_null() {
            return SME_OK;
        }
        if PROBES.remove(handle::from_pointer(probe)) {
            SME_OK
        } else {
            fail(SME_ERR_INVALID_HANDLE, "sme_probe_free: not a live probe result")
        }
    })
}

/// Writes the container-level facts to `*out_format`.
///
/// # Safety
///
/// `out_format` points to a writable `sme_format_info_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_probe_format(probe: *const SmeProbe, out_format: *mut SmeFormatInfo) -> i32 {
    guard(|| {
        if !write_out(out_format, SmeFormatInfo::default()) {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_probe_format: out_format is null or misaligned",
            );
        }
        let Some(data) = PROBES.get(handle::from_pointer(probe)) else {
            return fail(SME_ERR_INVALID_HANDLE, "sme_probe_format: not a live probe result");
        };
        write_out(out_format, data.format());
        SME_OK
    })
}

/// Copies ffprobe's `format_name` (`mov,mp4,m4a,3gp,3g2,mj2`) into `out` in the [`sme_hello`] pattern.
///
/// # Safety
///
/// As for [`sme_hello`]'s `out`, `out_capacity` and `out_len`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_probe_format_name(
    probe: *const SmeProbe,
    out: *mut u8,
    out_capacity: usize,
    out_len: *mut usize,
) -> i32 {
    guard(|| {
        let Some(data) = PROBES.get(handle::from_pointer(probe)) else {
            return fail(SME_ERR_INVALID_HANDLE, "sme_probe_format_name: not a live probe result");
        };
        copy_out(data.format_name(), out, out_capacity, out_len, "sme_probe_format_name")
    })
}

/// Writes the numbers of stream `index` (`0..stream_count`) to `*out_info`; [`SME_ERR_INVALID_ARGUMENT`] for an index
/// out of range.
///
/// # Safety
///
/// `out_info` points to a writable `sme_stream_info_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_probe_stream_info(
    probe: *const SmeProbe,
    index: u32,
    out_info: *mut SmeStreamInfo,
) -> i32 {
    guard(|| {
        if !write_out(out_info, SmeStreamInfo::default()) {
            return fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_probe_stream_info: out_info is null or misaligned",
            );
        }
        let Some(data) = PROBES.get(handle::from_pointer(probe)) else {
            return fail(SME_ERR_INVALID_HANDLE, "sme_probe_stream_info: not a live probe result");
        };
        match data.stream_info(index) {
            Some(info) => {
                write_out(out_info, info);
                SME_OK
            }
            None => fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_probe_stream_info: stream index out of range",
            ),
        }
    })
}

/// Copies one variable-length field (`SME_STREAM_FIELD_*`) of stream `index` into `out` in the [`sme_hello`] pattern
/// (text is UTF-8; a field the stream does not have has length 0). [`SME_ERR_INVALID_ARGUMENT`] for an index out of
/// range or an unknown field.
///
/// # Safety
///
/// As for [`sme_hello`]'s `out`, `out_capacity` and `out_len`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_probe_stream_bytes(
    probe: *const SmeProbe,
    index: u32,
    field: u32,
    out: *mut u8,
    out_capacity: usize,
    out_len: *mut usize,
) -> i32 {
    guard(|| {
        let Some(data) = PROBES.get(handle::from_pointer(probe)) else {
            return fail(
                SME_ERR_INVALID_HANDLE,
                "sme_probe_stream_bytes: not a live probe result",
            );
        };
        match data.stream_bytes(index, field) {
            Ok(bytes) => match copy_bytes(bytes, out, out_capacity, out_len) {
                SME_ERR_INVALID_ARGUMENT => fail(
                    SME_ERR_INVALID_ARGUMENT,
                    "sme_probe_stream_bytes: out_len is null or misaligned, or out is null with a capacity",
                ),
                status => status,
            },
            Err(true) => fail(
                SME_ERR_INVALID_ARGUMENT,
                "sme_probe_stream_bytes: stream index out of range",
            ),
            Err(false) => fail(SME_ERR_INVALID_ARGUMENT, "sme_probe_stream_bytes: unknown field"),
        }
    })
}

/// Records an I/O error from a stream as the last error and returns its status.
fn fail_io(function: &str, error: &std::io::Error) -> i32 {
    let (status, text) = stream::status_of(error);
    fail(status, &format!("{function}: {text}"))
}

/// Runs `body` with this thread's last error cleared and turns a panic into [`SME_ERR_INTERNAL`] (with a last-error
/// text), so no unwind crosses the C ABI. Every export except [`sme_last_error`] runs in it.
fn guard(body: impl FnOnce() -> i32) -> i32 {
    error::clear();
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|payload| {
        let reason = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("no message");
        let text = format!("internal error (a bug in SME): {reason}");
        log::log(SME_LOG_ERROR, &text);
        fail(SME_ERR_INTERNAL, &text)
    })
}

/// Records `text` as this thread's last error and returns `status`.
fn fail(status: i32, text: &str) -> i32 {
    error::set(text);
    status
}

/// The output half of the [`sme_hello`] pattern for text, with a last-error text on failure.
fn copy_out(text: &str, out: *mut u8, out_capacity: usize, out_len: *mut usize, function: &str) -> i32 {
    match copy_bytes(text.as_bytes(), out, out_capacity, out_len) {
        SME_ERR_INVALID_ARGUMENT => fail(
            SME_ERR_INVALID_ARGUMENT,
            &format!("{function}: out_len is null or misaligned, or out is null with a capacity"),
        ),
        status => status,
    }
}

/// Writes `bytes.len()` to `*out_len` and, when `out_capacity` is enough, the bytes to `out`: [`SME_OK`],
/// [`SME_ERR_BUFFER_TOO_SMALL`] (nothing written to `out`) or [`SME_ERR_INVALID_ARGUMENT`].
fn copy_bytes(bytes: &[u8], out: *mut u8, out_capacity: usize, out_len: *mut usize) -> i32 {
    if !write_out(out_len, bytes.len()) {
        return SME_ERR_INVALID_ARGUMENT;
    }
    if bytes.len() > out_capacity {
        return SME_ERR_BUFFER_TOO_SMALL;
    }
    match output_bytes(out, out_capacity).and_then(|buffer| buffer.get_mut(..bytes.len())) {
        Some(buffer) => {
            buffer.copy_from_slice(bytes);
            SME_OK
        }
        None => SME_ERR_INVALID_ARGUMENT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ABI-08: the crate opts out of the `unsafe_code` lint as a whole, so this test holds the line the lint held
    /// before: outside the tests, `unsafe` blocks and `unsafe impl`s appear only in `src/raw.rs`.
    #[test]
    fn unsafe_blocks_live_only_in_raw() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut checked = 0;
        for entry in std::fs::read_dir(&src).expect("src/ is readable") {
            let path = entry.expect("directory entry").path();
            if path.extension().is_none_or(|ext| ext != "rs") || path.ends_with("raw.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("source is UTF-8");
            let code = text.split("#[cfg(test)]").next().unwrap_or_default();
            for (number, line) in code.lines().enumerate() {
                let line: String = line.split("//").next().unwrap_or_default().split_whitespace().collect();
                assert!(
                    !line.contains("unsafe{") && !line.contains("unsafeimpl") && !line.contains("unsafefn"),
                    "{}:{}: unsafe code belongs in src/raw.rs",
                    path.display(),
                    number + 1
                );
            }
            checked += 1;
        }
        assert!(checked >= 6, "expected the crate's modules in {}", src.display());
    }

    fn call_hello(name: &[u8], capacity: usize) -> (i32, usize, Vec<u8>) {
        let mut out = vec![0u8; capacity];
        let mut len = 0usize;
        // SAFETY: all pointers come from live Rust buffers of the stated lengths.
        let status = unsafe { sme_hello(name.as_ptr(), name.len(), out.as_mut_ptr(), out.len(), &raw mut len) };
        (status, len, out)
    }

    #[test]
    fn abi_version_is_six() {
        assert_eq!(sme_abi_version(), 6);
    }

    #[test]
    fn hello_large_buffer_writes_greeting() {
        let (status, len, out) = call_hello(b"Stratos", 256);
        assert_eq!(status, SME_OK);
        assert_eq!(&out[..len], sme_core::hello("Stratos").as_bytes());
    }

    #[test]
    fn hello_small_buffer_reports_required_length() {
        let (status, len, out) = call_hello(b"Stratos", 4);
        assert_eq!(status, SME_ERR_BUFFER_TOO_SMALL);
        assert_eq!(len, sme_core::hello("Stratos").len());
        assert_eq!(out, [0u8; 4]);
    }

    #[test]
    fn hello_invalid_utf8_is_invalid_argument() {
        let (status, _, _) = call_hello(&[0xff, 0xfe], 256);
        assert_eq!(status, SME_ERR_INVALID_ARGUMENT);
    }

    #[test]
    fn hello_null_name_with_length_is_invalid_argument() {
        let mut len = 0usize;
        // SAFETY: the null name is the case under test; the function must reject it before reading.
        let status = unsafe { sme_hello(std::ptr::null(), 3, std::ptr::null_mut(), 0, &raw mut len) };
        assert_eq!(status, SME_ERR_INVALID_ARGUMENT);
    }

    #[test]
    fn hello_null_out_len_is_invalid_argument() {
        // SAFETY: the null out_len is the case under test; the function must reject it before writing.
        let status = unsafe { sme_hello(std::ptr::null(), 0, std::ptr::null_mut(), 0, std::ptr::null_mut()) };
        assert_eq!(status, SME_ERR_INVALID_ARGUMENT);
    }

    fn last_error() -> (i32, String) {
        let mut out = vec![0u8; error::MAX_ERROR_TEXT];
        let mut len = 0usize;
        // SAFETY: out and len are live Rust buffers of the stated lengths.
        let status = unsafe { sme_last_error(out.as_mut_ptr(), out.len(), &raw mut len) };
        out.truncate(len);
        (status, String::from_utf8(out).expect("last error is UTF-8"))
    }

    fn create_context() -> *mut SmeContext {
        let mut context = std::ptr::null_mut();
        // SAFETY: `context` is a live, aligned out-parameter.
        assert_eq!(unsafe { sme_context_create(&raw mut context) }, SME_OK);
        assert!(!context.is_null());
        context
    }

    fn context_id(context: *const SmeContext) -> (i32, u64) {
        let mut id = 0u64;
        // SAFETY: `id` is a live, aligned out-parameter; the handle is the value under test.
        let status = unsafe { sme_context_id(context, &raw mut id) };
        (status, id)
    }

    #[test]
    fn context_create_id_free_round_trips() {
        let a = create_context();
        let b = create_context();
        let (status_a, id_a) = context_id(a);
        let (status_b, id_b) = context_id(b);
        assert_eq!((status_a, status_b), (SME_OK, SME_OK));
        assert_ne!(id_a, id_b);
        assert_eq!(sme_context_free(a), SME_OK);
        assert_eq!(sme_context_free(b), SME_OK);
    }

    #[test]
    fn context_free_twice_is_invalid_handle_with_text() {
        let context = create_context();
        assert_eq!(sme_context_free(context), SME_OK);
        assert_eq!(sme_context_free(context), SME_ERR_INVALID_HANDLE);
        let (status, text) = last_error();
        assert_eq!(status, SME_OK);
        assert!(text.contains("not a live context"), "{text}");
    }

    #[test]
    fn context_use_after_free_is_invalid_handle() {
        let context = create_context();
        assert_eq!(sme_context_free(context), SME_OK);
        assert_eq!(context_id(context).0, SME_ERR_INVALID_HANDLE);
    }

    #[test]
    fn context_forged_and_null_handles_are_invalid() {
        assert_eq!(context_id(std::ptr::null()).0, SME_ERR_INVALID_HANDLE);
        assert_eq!(context_id(handle::to_pointer(usize::MAX)).0, SME_ERR_INVALID_HANDLE);
        assert_eq!(sme_context_free(handle::to_pointer(usize::MAX)), SME_ERR_INVALID_HANDLE);
        assert_eq!(sme_context_free(std::ptr::null_mut()), SME_OK);
    }

    #[test]
    fn context_create_null_out_is_invalid_argument() {
        // SAFETY: the null out-parameter is the case under test; it must be rejected before any write.
        let status = unsafe { sme_context_create(std::ptr::null_mut()) };
        assert_eq!(status, SME_ERR_INVALID_ARGUMENT);
    }

    #[test]
    fn context_id_null_out_is_invalid_argument() {
        let context = create_context();
        // SAFETY: the null out-parameter is the case under test; it must be rejected before any write.
        let status = unsafe { sme_context_id(context, std::ptr::null_mut()) };
        assert_eq!(status, SME_ERR_INVALID_ARGUMENT);
        assert_eq!(sme_context_free(context), SME_OK);
    }

    #[test]
    fn last_error_is_set_on_failure_and_cleared_on_success() {
        call_hello(&[0xff], 256);
        assert_eq!(last_error(), (SME_OK, "sme_hello: name is not UTF-8".to_owned()));
        assert_eq!(
            last_error().1,
            "sme_hello: name is not UTF-8",
            "reading must not clear it"
        );
        call_hello(b"ok", 256);
        assert_eq!(last_error(), (SME_OK, String::new()));
    }

    #[test]
    fn last_error_short_buffer_reports_length() {
        call_hello(&[0xff], 256);
        let mut out = [0u8; 4];
        let mut len = 0usize;
        // SAFETY: out and len are live Rust buffers of the stated lengths.
        let status = unsafe { sme_last_error(out.as_mut_ptr(), out.len(), &raw mut len) };
        assert_eq!(status, SME_ERR_BUFFER_TOO_SMALL);
        assert_eq!(len, "sme_hello: name is not UTF-8".len());
        // SAFETY: the null out_len is the case under test.
        let status = unsafe { sme_last_error(out.as_mut_ptr(), 4, std::ptr::null_mut()) };
        assert_eq!(status, SME_ERR_INVALID_ARGUMENT);
    }

    #[test]
    fn guard_panic_is_internal_with_text() {
        let status = guard(|| panic!("boom in a test"));
        assert_eq!(status, SME_ERR_INTERNAL);
        assert!(last_error().1.contains("boom in a test"));
    }

    /// Collects log messages for [`log_callback_receives_filtered_messages`]; `user_data` points to it.
    type Received = std::sync::Mutex<Vec<(i32, String)>>;

    unsafe extern "C" fn collect(user_data: *mut c_void, level: i32, message: *const u8, message_len: usize) {
        let bytes = input_bytes(message, message_len).unwrap_or_default();
        // SAFETY: the test passes a pointer to a `Received` that outlives the callback's registration.
        let received = unsafe { &*user_data.cast::<Received>() };
        if let Ok(mut received) = received.lock() {
            received.push((level, String::from_utf8_lossy(bytes).into_owned()));
        }
    }

    // One test for the process-wide callback, so no other test replaces it meanwhile. Other tests may log into it
    // (they create contexts), so the assertions look for this test's own context ids.
    #[test]
    fn log_callback_receives_filtered_messages() {
        static RECEIVED: Received = std::sync::Mutex::new(Vec::new());
        let user_data = (&raw const RECEIVED).cast_mut().cast::<c_void>();
        let saw = |text: &str| RECEIVED.lock().expect("not poisoned").iter().any(|(_, m)| m == text);

        // SAFETY: `collect` never unwinds and RECEIVED is a static, valid for the whole test.
        let status = unsafe { sme_set_log_callback(Some(collect), user_data, SME_LOG_DEBUG) };
        assert_eq!(status, SME_OK);
        let safe_url = sme_core::format_url_for_output("http://user:pw123@127.0.0.1:9/x?token=pw123");
        log::log(SME_LOG_INFO, &format!("open {safe_url}"));
        assert!(saw("open http://127.0.0.1:9/x"));
        assert!(
            RECEIVED
                .lock()
                .expect("not poisoned")
                .iter()
                .all(|(_, m)| !m.contains("pw123") && !m.contains("token="))
        );
        let context = create_context();
        let id = context_id(context).1;
        assert!(saw(&format!("context {id} created")));
        assert!(
            RECEIVED
                .lock()
                .expect("not poisoned")
                .iter()
                .filter(|(_, m)| *m == format!("context {id} created"))
                .all(|(level, _)| *level == SME_LOG_DEBUG)
        );

        // SAFETY: as above.
        let status = unsafe { sme_set_log_callback(Some(collect), user_data, SME_LOG_ERROR) };
        assert_eq!(status, SME_OK);
        assert_eq!(sme_context_free(context), SME_OK);
        assert!(
            !saw(&format!("context {id} freed")),
            "debug message passed an error-only filter"
        );

        // SAFETY: as above; an out-of-range level is the case under test.
        let status = unsafe { sme_set_log_callback(Some(collect), user_data, 9) };
        assert_eq!(status, SME_ERR_INVALID_ARGUMENT);
        // SAFETY: removing the callback; nothing is called afterwards.
        assert_eq!(unsafe { sme_set_log_callback(None, std::ptr::null_mut(), 0) }, SME_OK);
        let after = create_context();
        let after_id = context_id(after).1;
        assert_eq!(sme_context_free(after), SME_OK);
        assert!(!saw(&format!("context {after_id} created")));
    }

    /// The input behind a test stream's `user_data`.
    struct TestInput {
        bytes: std::io::Cursor<Vec<u8>>,
        /// Returned by every read when set.
        read_status: i32,
        /// Added to the reported count (to break the contract).
        extra: usize,
        /// Called when a read starts (to block it in the early-close test).
        on_read: Option<Box<dyn Fn() + Send + Sync>>,
    }

    fn test_input(bytes: Vec<u8>) -> std::sync::Mutex<TestInput> {
        std::sync::Mutex::new(TestInput {
            bytes: std::io::Cursor::new(bytes),
            read_status: SME_OK,
            extra: 0,
            on_read: None,
        })
    }

    unsafe extern "C" fn test_read(
        user_data: *mut c_void,
        buffer: *mut u8,
        capacity: usize,
        out_read: *mut usize,
    ) -> i32 {
        // SAFETY: every test passes a pointer to a live `Mutex<TestInput>` that outlives the stream.
        let input = unsafe { &*user_data.cast::<std::sync::Mutex<TestInput>>() };
        let Ok(mut input) = input.lock() else { return SME_ERR_IO };
        if let Some(on_read) = &input.on_read {
            on_read();
        }
        if input.read_status != SME_OK {
            return input.read_status;
        }
        let Some(target) = output_bytes(buffer, capacity) else {
            return SME_ERR_IO;
        };
        let count = std::io::Read::read(&mut input.bytes, target).unwrap_or(0);
        write_out(out_read, count + input.extra);
        SME_OK
    }

    unsafe extern "C" fn test_seek(user_data: *mut c_void, offset: u64) -> i32 {
        // SAFETY: as in `test_read`.
        let input = unsafe { &*user_data.cast::<std::sync::Mutex<TestInput>>() };
        let Ok(mut input) = input.lock() else { return SME_ERR_IO };
        input.bytes.set_position(offset);
        SME_OK
    }

    fn create_stream(input: &std::sync::Mutex<TestInput>, seekable: bool) -> *mut SmeStream {
        let mut stream = std::ptr::null_mut();
        let seek: Option<SmeSeekFn> = if seekable { Some(test_seek) } else { None };
        let user_data = std::ptr::from_ref(input).cast_mut().cast::<c_void>();
        // SAFETY: the callbacks never unwind; `input` outlives the stream (each test frees it before returning).
        let status =
            unsafe { sme_stream_create(Some(test_read), seek, user_data, SME_LENGTH_UNKNOWN, &raw mut stream) };
        assert_eq!(status, SME_OK);
        stream
    }

    /// Reads the stream to its end through `sme_stream_read`; the first status that is not OK, or OK at the end.
    fn read_stream(stream: *const SmeStream) -> i32 {
        let mut buffer = [0u8; 8];
        loop {
            let mut count = 0usize;
            // SAFETY: `buffer` and `count` are live for the call.
            let status = unsafe { sme_stream_read(stream, buffer.as_mut_ptr(), buffer.len(), &raw mut count) };
            if status != SME_OK || count == 0 {
                return status;
            }
        }
    }

    const MP4_HEAD: &[u8] = b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2";

    #[test]
    fn stream_cancel_before_read_is_cancelled() {
        let input = test_input(MP4_HEAD.to_vec());
        let stream = create_stream(&input, true);
        assert_eq!(sme_stream_cancel(stream), SME_OK);
        assert_eq!(read_stream(stream), SME_ERR_CANCELLED);
        assert!(last_error().1.contains("cancelled"));
        assert_eq!(sme_stream_free(stream), SME_OK);
    }

    #[test]
    fn stream_callback_errors_map_to_statuses() {
        let input = test_input(MP4_HEAD.to_vec());
        let stream = create_stream(&input, false);
        input.lock().expect("not poisoned").read_status = SME_ERR_CANCELLED;
        assert_eq!(read_stream(stream), SME_ERR_CANCELLED);
        input.lock().expect("not poisoned").read_status = 77;
        assert_eq!(read_stream(stream), SME_ERR_IO);
        assert_eq!(sme_stream_free(stream), SME_OK);
    }

    #[test]
    fn stream_read_count_above_capacity_is_io_error() {
        let input = test_input(MP4_HEAD.to_vec());
        input.lock().expect("not poisoned").extra = 1_000_000;
        let stream = create_stream(&input, false);
        assert_eq!(read_stream(stream), SME_ERR_IO);
        assert!(last_error().1.contains("more bytes than the capacity"));
        assert_eq!(sme_stream_free(stream), SME_OK);
    }

    #[test]
    fn stream_read_reads_through_and_ends_with_zero() {
        let input = test_input(vec![7u8; 10]);
        let stream = create_stream(&input, false);
        let mut buffer = [0u8; 8];
        let mut total = 0usize;
        loop {
            let mut count = usize::MAX;
            // SAFETY: buffer and count are live for the call.
            let status = unsafe { sme_stream_read(stream, buffer.as_mut_ptr(), buffer.len(), &raw mut count) };
            assert_eq!(status, SME_OK);
            if count == 0 {
                break;
            }
            total += count;
        }
        assert_eq!(total, 10);
        assert_eq!(sme_stream_free(stream), SME_OK);
    }

    #[test]
    fn stream_free_twice_and_use_after_free_are_invalid_handle() {
        let input = test_input(MP4_HEAD.to_vec());
        let stream = create_stream(&input, true);
        assert_eq!(sme_stream_free(stream), SME_OK);
        assert_eq!(sme_stream_free(stream), SME_ERR_INVALID_HANDLE);
        assert_eq!(read_stream(stream), SME_ERR_INVALID_HANDLE);
        assert_eq!(sme_stream_cancel(stream), SME_ERR_INVALID_HANDLE);
    }

    #[test]
    fn stream_create_null_read_is_invalid_argument() {
        let mut stream = std::ptr::null_mut();
        // SAFETY: a null read callback is the case under test; nothing is called.
        let status = unsafe { sme_stream_create(None, None, std::ptr::null_mut(), 0, &raw mut stream) };
        assert_eq!(status, SME_ERR_INVALID_ARGUMENT);
        assert!(stream.is_null());
    }

    // Every pointer parameter not yet covered above refuses null (with a non-zero length) before any use.
    #[test]
    fn null_pointers_of_last_error_and_read_are_invalid_argument() {
        let null_out = std::ptr::null_mut::<u8>();
        let mut len = 0usize;
        // SAFETY: the null pointers are the cases under test; each function must reject them before reading or writing.
        unsafe {
            assert_eq!(sme_last_error(null_out, 8, &raw mut len), SME_ERR_INVALID_ARGUMENT);
            assert_eq!(
                sme_last_error(null_out, 0, std::ptr::null_mut()),
                SME_ERR_INVALID_ARGUMENT
            );
            let input = test_input(MP4_HEAD.to_vec());
            let stream = create_stream(&input, true);
            assert_eq!(
                sme_stream_read(stream, null_out, 8, &raw mut len),
                SME_ERR_INVALID_ARGUMENT
            );
            let mut buffer = [0u8; 8];
            assert_eq!(
                sme_stream_read(stream, buffer.as_mut_ptr(), buffer.len(), std::ptr::null_mut()),
                SME_ERR_INVALID_ARGUMENT
            );
            assert_eq!(sme_stream_free(stream), SME_OK);
        }
    }

    // Early close: free on another thread while a read callback is blocked. Free must wait for it, and no callback may
    // start after free returned; the read ends either normally (it finished first) or cancelled.
    #[test]
    fn stream_free_during_read_waits_and_stops_callbacks() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::{Arc, mpsc};

        let freed = Arc::new(AtomicBool::new(false));
        let late_calls = Arc::new(AtomicUsize::new(0));
        let (entered_tx, entered_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let go_rx = std::sync::Mutex::new(go_rx);
        let (freed_in, late_in) = (Arc::clone(&freed), Arc::clone(&late_calls));
        // A local, not leaked: both threads hold only the stream handle and are joined before `input` drops.
        let input = test_input(MP4_HEAD.to_vec());
        input.lock().expect("not poisoned").on_read = Some(Box::new(move || {
            if freed_in.load(Ordering::SeqCst) {
                late_in.fetch_add(1, Ordering::SeqCst);
            }
            let _ = entered_tx.send(());
            let _ = go_rx.lock().map(|rx| rx.recv());
        }));
        let stream = create_stream(&input, false).addr();

        let prober = std::thread::spawn(move || read_stream(handle::to_pointer(stream)));
        entered_rx.recv().expect("the read started");
        let freer = {
            let freed = Arc::clone(&freed);
            std::thread::spawn(move || {
                let status = sme_stream_free(handle::to_pointer(stream));
                freed.store(true, Ordering::SeqCst);
                status
            })
        };
        // Let every read finish; a read that starts after free returned is counted as late.
        drop(go_tx);
        assert_eq!(freer.join().expect("no panic"), SME_OK);
        let probe_status = prober.join().expect("no panic");
        // The read in flight ends normally or cancelled; a later read of the loop finds the handle freed.
        assert!(
            matches!(probe_status, SME_OK | SME_ERR_CANCELLED | SME_ERR_INVALID_HANDLE),
            "{probe_status}"
        );
        assert_eq!(late_calls.load(Ordering::SeqCst), 0);
    }
}
