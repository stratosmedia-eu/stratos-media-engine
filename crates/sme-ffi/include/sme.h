// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

// The C ABI of the Stratos Media Engine (libsme_native). Matches crates/sme-ffi/src/lib.rs; keep both in step.
//
// Contract for every function: pointers passed with a length point to at least that many bytes (or the length is 0),
// stay valid for the duration of the call, and do not overlap. Text is UTF-8 with an explicit length, never
// NUL-terminated. Functions return an SME_* status code; results go through out-parameters. No function keeps a
// pointer after it returns. Thread-safe unless a function says otherwise.

#ifndef SME_H
#define SME_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// 2: handles, last error and the log callback (ABI-01). 3: byte streams and the probe proof (ABI-02).
// 4: the probe (sme_probe_open, result handle and getters, SME_ERR_MALFORMED, SME_ERR_UNSUPPORTED).
// 5: the ABI-02 proof exports sme_probe_stream, sme_probe_memory and sme_probe_info_t removed (ABI-07).
// 6: more disposition flags; the language field is empty when the stream has no language tag.
#define SME_ABI_VERSION 6

#define SME_OK 0
#define SME_ERR_INVALID_ARGUMENT 1
#define SME_ERR_BUFFER_TOO_SMALL 2
#define SME_ERR_INTERNAL 3
#define SME_ERR_INVALID_HANDLE 4
#define SME_ERR_IO 5
#define SME_ERR_CANCELLED 6
// The input breaks its format's rules or one of SME's limits: a normal outcome for a hostile file, not a bug.
#define SME_ERR_MALFORMED 7
// The input may be fine, but SME cannot read it yet (a container or feature not implemented).
#define SME_ERR_UNSUPPORTED 8

// Containers named by sme_format_info_t.container.
#define SME_CONTAINER_UNKNOWN 0
#define SME_CONTAINER_MP4 1
#define SME_CONTAINER_MATROSKA 2
#define SME_CONTAINER_MPEGTS 3

// Stream kinds (sme_stream_info_t.kind).
#define SME_STREAM_KIND_VIDEO 1
#define SME_STREAM_KIND_AUDIO 2
#define SME_STREAM_KIND_SUBTITLE 3
#define SME_STREAM_KIND_ATTACHMENT 4
#define SME_STREAM_KIND_DATA 5

// sme_format_info_t.flags: which optional fields are set.
#define SME_FORMAT_HAS_DURATION 1
#define SME_FORMAT_HAS_BIT_RATE 2

// sme_stream_info_t.flags.
#define SME_STREAM_HAS_DURATION 1
#define SME_STREAM_DEFAULT 2
#define SME_STREAM_FORCED 4
#define SME_STREAM_HEARING_IMPAIRED 8
#define SME_STREAM_VISUAL_IMPAIRED 16
#define SME_STREAM_COMMENT 32
#define SME_STREAM_ORIGINAL 64
#define SME_STREAM_DUB 128
#define SME_STREAM_ATTACHED_PIC 256

// Fields for sme_probe_stream_bytes: UTF-8 text except CODEC_PRIVATE (bytes); a field the stream lacks has length 0.
#define SME_STREAM_FIELD_CODEC_NAME 1
#define SME_STREAM_FIELD_LANGUAGE 2
#define SME_STREAM_FIELD_PROFILE 3
#define SME_STREAM_FIELD_PIX_FMT 4
#define SME_STREAM_FIELD_CHANNEL_LAYOUT 5
#define SME_STREAM_FIELD_CODEC_PRIVATE 6

// `length` for sme_stream_create when the input's length is unknown (UINT64_MAX).
#define SME_LENGTH_UNKNOWN 0xFFFFFFFFFFFFFFFF

// Log levels for sme_set_log_callback, most important first.
#define SME_LOG_ERROR 1
#define SME_LOG_WARNING 2
#define SME_LOG_INFO 3
#define SME_LOG_DEBUG 4
#define SME_LOG_TRACE 5

// Handles (ABI-01). A handle is opaque: never dereference it. It is an id, not an address, so a freed, foreign or
// forged handle returns SME_ERR_INVALID_HANDLE in every build (never undefined behaviour), and ids are never reused.
// sme_<thing>_free accepts null (no-op, SME_OK) and returns SME_ERR_INVALID_HANDLE for a handle freed twice. A handle
// may be used from any thread; a call in flight keeps its object alive while another thread frees the handle.
typedef struct sme_context sme_context_t;

// The log callback: `level` is one of SME_LOG_*, `message` is UTF-8 without NUL, valid only during the call.
// It must not unwind (catch C++/.NET exceptions inside it), must not call into SME, and may run on any thread.
typedef void (*sme_log_fn)(void *user_data, int32_t level, const uint8_t *message, size_t message_len);

// Byte streams (ABI-02): the engine pulls bytes from the caller through these callbacks into its own buffer.
// read: copy at most `capacity` bytes into `buffer`, write the count to `*out_read` (0 = end of input) and return
// SME_OK; or return SME_ERR_CANCELLED (the caller's cancellation) or any other non-zero value (an I/O error).
// seek: move to the absolute `offset`; SME_OK or an error as for read.
// Both may run on any thread (one at a time per stream), must not unwind, and keep no pointer after they return.
typedef struct sme_stream sme_stream_t;
typedef int32_t (*sme_read_fn)(void *user_data, uint8_t *buffer, size_t capacity, size_t *out_read);
typedef int32_t (*sme_seek_fn)(void *user_data, uint64_t offset);

// The probe: a result handle owning a copy of everything the probe found (no pointer into the input).
typedef struct sme_probe sme_probe_t;

// Container-level facts. Fields are only added at the end, with an ABI version bump. A duration is exact as
// `duration_ticks` of `duration_time_base_num/den` seconds, and rounded to the nearest millisecond in `duration_ms`.
typedef struct sme_format_info {
    uint32_t container;    // SME_CONTAINER_*
    uint32_t stream_count; // stream indexes are 0..stream_count-1
    uint32_t flags;        // SME_FORMAT_HAS_*
    uint32_t reserved;     // always 0
    uint64_t duration_ticks;
    uint64_t duration_time_base_num;
    uint64_t duration_time_base_den;
    uint64_t duration_ms;
    uint64_t bit_rate;     // bits per second
} sme_format_info_t;

// The numbers of one stream; 0 means unknown for width, height, sample_rate, channels. Fields only added at the end.
typedef struct sme_stream_info {
    uint32_t index;
    uint32_t kind;  // SME_STREAM_KIND_*
    uint32_t flags; // SME_STREAM_HAS_DURATION, SME_STREAM_DEFAULT, SME_STREAM_FORCED and the other SME_STREAM_* flags
    uint32_t width;
    uint32_t height;
    uint32_t sample_rate;
    uint32_t channels;
    uint32_t reserved; // always 0
    uint64_t time_base_num; // the unit of the stream's timestamps
    uint64_t time_base_den;
    uint64_t duration_ticks; // in duration_time_base (MP4: the movie's, which may differ from the stream's)
    uint64_t duration_time_base_num;
    uint64_t duration_time_base_den;
    uint64_t duration_ms;
} sme_stream_info_t;

// Returns the ABI version of the loaded library. Compare it with SME_ABI_VERSION before calling anything else.
uint32_t sme_abi_version(void);

// Writes a greeting for `name` into `out` (no terminating NUL) and its length to `*out_len`, which is always set.
// Returns SME_ERR_BUFFER_TOO_SMALL, and writes nothing to `out`, when `out_capacity` is less than that length.
int32_t sme_hello(const uint8_t *name, size_t name_len, uint8_t *out, size_t out_capacity, size_t *out_len);

// Error details (ABI-01): every function except this one clears the calling thread's last error when it starts and
// sets a short UTF-8 text (at most 512 bytes, never file content) when it fails. This copies it into `out` as
// sme_hello does (an empty text after a successful call) and does not change it.
int32_t sme_last_error(uint8_t *out, size_t out_capacity, size_t *out_len);

// Sets the process-wide log callback (null removes it; then `min_level` is ignored). `min_level` is the most detailed
// level delivered (SME_LOG_ERROR: errors only). `user_data` is passed back unchanged. Returns only after no call to
// the previous callback is in flight, so its `user_data` may be released afterwards.
int32_t sme_set_log_callback(sme_log_fn callback, void *user_data, int32_t min_level);

// Creates an engine context; writes its handle to `*out_context` (null on failure). Free with sme_context_free.
int32_t sme_context_create(sme_context_t **out_context);

// Frees a context (null: no-op). SME_ERR_INVALID_HANDLE when it is not live; nothing changes then.
int32_t sme_context_free(sme_context_t *context);

// Writes the context's id (unique in this process, never reused; for log correlation) to `*out_id`.
int32_t sme_context_id(const sme_context_t *context, uint64_t *out_id);

// Creates a stream over the caller's callbacks; `read` is required, `seek` may be null (input read once, front to
// back), `length` is the input's length or SME_LENGTH_UNKNOWN. Reading starts at the input's current position; an
// operation that needs the start seeks to 0. The callbacks and `user_data` stay valid until sme_stream_free returns.
int32_t sme_stream_create(sme_read_fn read, sme_seek_fn seek, void *user_data, uint64_t length, sme_stream_t **out_stream);

// Cancels the stream from any thread: the running operation, and every later one, returns SME_ERR_CANCELLED at its
// next read or seek.
int32_t sme_stream_cancel(const sme_stream_t *stream);

// Frees a stream (null: no-op). Waits for a callback in flight; no callback runs after it returns (early close), so
// `user_data` may be released. An operation still running on another thread returns SME_ERR_CANCELLED.
int32_t sme_stream_free(sme_stream_t *stream);

// Reads up to `out_capacity` bytes through the stream into `out`; `*out_read` is 0 at the end. For callers and
// benchmarks of the boundary; the engine's own readers use the same path.
int32_t sme_stream_read(const sme_stream_t *stream, uint8_t *out, size_t out_capacity, size_t *out_read);

// Probes the stream from its start and writes a result handle to `*out_probe` (null on failure). The stream needs a
// seek callback and a known length. SME_ERR_MALFORMED: the byte offset goes to `*out_malformed_offset` (0 otherwise)
// and the reason (never file content) to the last error. SME_ERR_UNSUPPORTED: a container SME cannot probe yet.
// SME_ERR_IO / SME_ERR_CANCELLED: from the stream. Free the result with sme_probe_free.
int32_t sme_probe_open(const sme_stream_t *stream, sme_probe_t **out_probe, uint64_t *out_malformed_offset);

// The same for input the caller already has in memory, read in place (no copy; the result keeps no pointer to it).
int32_t sme_probe_open_memory(const uint8_t *data, size_t len, sme_probe_t **out_probe, uint64_t *out_malformed_offset);

// Frees a probe result (null: no-op). SME_ERR_INVALID_HANDLE when it is not live.
int32_t sme_probe_free(sme_probe_t *probe);

// Writes the container-level facts.
int32_t sme_probe_format(const sme_probe_t *probe, sme_format_info_t *out_format);

// Copies ffprobe's format_name (`mov,mp4,m4a,3gp,3g2,mj2`) as sme_hello does.
int32_t sme_probe_format_name(const sme_probe_t *probe, uint8_t *out, size_t out_capacity, size_t *out_len);

// Writes the numbers of stream `index`; SME_ERR_INVALID_ARGUMENT for an index out of range.
int32_t sme_probe_stream_info(const sme_probe_t *probe, uint32_t index, sme_stream_info_t *out_info);

// Copies one SME_STREAM_FIELD_* of stream `index` as sme_hello does; SME_ERR_INVALID_ARGUMENT for an index out of
// range or an unknown field.
int32_t sme_probe_stream_bytes(const sme_probe_t *probe, uint32_t index, uint32_t field, uint8_t *out,
                               size_t out_capacity, size_t *out_len);

#ifdef __cplusplus
}
#endif

#endif // SME_H
