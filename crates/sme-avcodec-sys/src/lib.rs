// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The slice of libavcodec and libavutil (FFmpeg n8.1.3, LGPL build, E-11 D3) that `sme` calls, as hand-written
//! declarations (D6) and leaf functions (D5): the H.264 decoder, packets in, frames out.
//!
//! **What lives here and why.** Each public method is one native call (or a fixed sequence that only makes one call
//! sound, such as allocate-then-copy) wrapped in an owning handle: [`Context`], [`Packet`] and [`Frame`] own their
//! native object and free it in `Drop`, so no pointer escapes and nothing is freed twice. The logic built on top
//! (which options, what a frame means, errors) is in `sme-avcodec`, which forbids unsafe code. This crate is the one
//! place that trusts libav's contracts; every `unsafe` block names the contract it relies on.
//!
//! **Struct layouts** are declared by hand for the fields `sme` reads or writes, in the order of the pinned headers
//! (`libavutil/frame.h`, `libavcodec/packet.h`, `libavcodec/avcodec.h`), and each used field's offset is asserted at
//! compile time against the real header (build.rs compiles `probe/layout.c`). A mismatching header fails the build.
//!
//! The native code parses hostile bytes (the H.264 bitstream): that is libav's exposure, the same as the reference
//! build's, until E-09 step 4 ports the decoder (security.md). Our demuxer has checked the container before.

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::mem::offset_of;
use std::ptr::{self, NonNull};

mod layout {
    include!(concat!(env!("OUT_DIR"), "/layout.rs"));
}

/// `AVERROR_EOF`: the decoder is drained.
pub const AVERROR_EOF: c_int = layout::AVERROR_EOF;
/// `AVERROR(EAGAIN)`: send more input (or read output) first.
pub const AVERROR_EAGAIN: c_int = layout::AVERROR_EAGAIN;
/// `AVERROR(EINVAL)`, returned by the methods here for a call in the wrong state or a size libav cannot take.
pub const AVERROR_EINVAL: c_int = -22;
/// `AV_NOPTS_VALUE`: no timestamp.
pub const AV_NOPTS_VALUE: i64 = layout::AV_NOPTS_VALUE;
/// `AV_PIX_FMT_YUV420P`.
pub const AV_PIX_FMT_YUV420P: c_int = layout::AV_PIX_FMT_YUV420P;
/// `AV_FRAME_FLAG_KEY`.
pub const AV_FRAME_FLAG_KEY: c_int = layout::AV_FRAME_FLAG_KEY;
/// `AV_FRAME_FLAG_INTERLACED`.
pub const AV_FRAME_FLAG_INTERLACED: c_int = layout::AV_FRAME_FLAG_INTERLACED;
/// `AV_FRAME_FLAG_CORRUPT`.
pub const AV_FRAME_FLAG_CORRUPT: c_int = layout::AV_FRAME_FLAG_CORRUPT;
/// `AV_LOG_ERROR`.
pub const AV_LOG_ERROR: c_int = layout::AV_LOG_ERROR;
/// `LIBAVCODEC_VERSION_INT` of the headers this crate was built against.
pub const LIBAVCODEC_VERSION_INT: u32 = layout::LIBAVCODEC_VERSION_INT;

/// The frame side data types whose presence changes what FFmpeg's command line does with a decoded frame (closed
/// captions the encoder copies, HDR metadata it signals, rotation the filter graph applies, ...): `sme-avcodec`
/// refuses a frame carrying any of them, so such input falls back.
pub const SIDE_DATA_THAT_CHANGES_OUTPUT: [c_int; 11] = [
    layout::AV_FRAME_DATA_A53_CC,
    layout::AV_FRAME_DATA_MASTERING_DISPLAY_METADATA,
    layout::AV_FRAME_DATA_CONTENT_LIGHT_LEVEL,
    layout::AV_FRAME_DATA_DOVI_METADATA,
    layout::AV_FRAME_DATA_DYNAMIC_HDR_PLUS,
    layout::AV_FRAME_DATA_ICC_PROFILE,
    layout::AV_FRAME_DATA_SPHERICAL,
    layout::AV_FRAME_DATA_STEREO3D,
    layout::AV_FRAME_DATA_DISPLAYMATRIX,
    layout::AV_FRAME_DATA_AMBIENT_VIEWING_ENVIRONMENT,
    layout::AV_FRAME_DATA_LCEVC,
];

/// `AVRational`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct AVRational {
    num: c_int,
    den: c_int,
}

/// `AVChannelLayout` (only its size matters here: it sits between fields `sme` reads).
#[repr(C)]
struct AVChannelLayout {
    order: c_int,
    nb_channels: c_int,
    u: u64,
    opaque: *mut c_void,
}

/// `AVFrame`, the fields up to `duration` (libavutil 60).
#[repr(C)]
struct AVFrame {
    data: [*mut u8; 8],
    linesize: [c_int; 8],
    extended_data: *mut *mut u8,
    width: c_int,
    height: c_int,
    nb_samples: c_int,
    format: c_int,
    pict_type: c_int,
    sample_aspect_ratio: AVRational,
    pts: i64,
    pkt_dts: i64,
    time_base: AVRational,
    quality: c_int,
    opaque: *mut c_void,
    repeat_pict: c_int,
    sample_rate: c_int,
    buf: [*mut c_void; 8],
    extended_buf: *mut *mut c_void,
    nb_extended_buf: c_int,
    side_data: *mut *mut c_void,
    nb_side_data: c_int,
    flags: c_int,
    color_range: c_int,
    color_primaries: c_int,
    color_trc: c_int,
    colorspace: c_int,
    chroma_location: c_int,
    best_effort_timestamp: i64,
    metadata: *mut c_void,
    decode_error_flags: c_int,
    hw_frames_ctx: *mut c_void,
    opaque_ref: *mut c_void,
    crop_top: usize,
    crop_bottom: usize,
    crop_left: usize,
    crop_right: usize,
    private_ref: *mut c_void,
    ch_layout: AVChannelLayout,
    duration: i64,
}

/// `AVPacket`, the fields up to `duration` (libavcodec 62).
#[repr(C)]
struct AVPacket {
    buf: *mut c_void,
    pts: i64,
    dts: i64,
    data: *mut u8,
    size: c_int,
    stream_index: c_int,
    flags: c_int,
    side_data: *mut c_void,
    side_data_elems: c_int,
    duration: i64,
}

/// `AVCodecContext`, the fields up to `extradata_size` (libavcodec 62).
#[repr(C)]
struct AVCodecContext {
    av_class: *const c_void,
    log_level_offset: c_int,
    codec_type: c_int,
    codec: *const c_void,
    codec_id: c_int,
    codec_tag: c_uint,
    priv_data: *mut c_void,
    internal: *mut c_void,
    opaque: *mut c_void,
    bit_rate: i64,
    flags: c_int,
    flags2: c_int,
    extradata: *mut u8,
    extradata_size: c_int,
}

/// `AVCodec` is only passed around by pointer.
#[repr(C)]
struct AVCodec {
    _opaque: [u8; 0],
}

// Every field the code below touches, at the header's offset (build.rs probes the pinned headers).
const _: () = {
    assert!(offset_of!(AVFrame, data) == layout::FRAME_DATA);
    assert!(offset_of!(AVFrame, linesize) == layout::FRAME_LINESIZE);
    assert!(offset_of!(AVFrame, width) == layout::FRAME_WIDTH);
    assert!(offset_of!(AVFrame, height) == layout::FRAME_HEIGHT);
    assert!(offset_of!(AVFrame, format) == layout::FRAME_FORMAT);
    assert!(offset_of!(AVFrame, sample_aspect_ratio) == layout::FRAME_SAR);
    assert!(offset_of!(AVFrame, pts) == layout::FRAME_PTS);
    assert!(offset_of!(AVFrame, flags) == layout::FRAME_FLAGS);
    assert!(offset_of!(AVFrame, color_range) == layout::FRAME_COLOR_RANGE);
    assert!(offset_of!(AVFrame, color_primaries) == layout::FRAME_COLOR_PRIMARIES);
    assert!(offset_of!(AVFrame, color_trc) == layout::FRAME_COLOR_TRC);
    assert!(offset_of!(AVFrame, colorspace) == layout::FRAME_COLORSPACE);
    assert!(offset_of!(AVFrame, chroma_location) == layout::FRAME_CHROMA_LOCATION);
    assert!(offset_of!(AVFrame, best_effort_timestamp) == layout::FRAME_BEST_EFFORT_TIMESTAMP);
    assert!(offset_of!(AVFrame, duration) == layout::FRAME_DURATION);
    assert!(offset_of!(AVPacket, pts) == layout::PACKET_PTS);
    assert!(offset_of!(AVPacket, dts) == layout::PACKET_DTS);
    assert!(offset_of!(AVPacket, data) == layout::PACKET_DATA);
    assert!(offset_of!(AVPacket, size) == layout::PACKET_SIZE);
    assert!(offset_of!(AVPacket, flags) == layout::PACKET_FLAGS);
    assert!(offset_of!(AVPacket, duration) == layout::PACKET_DURATION);
    assert!(offset_of!(AVCodecContext, extradata) == layout::CONTEXT_EXTRADATA);
    assert!(offset_of!(AVCodecContext, extradata_size) == layout::CONTEXT_EXTRADATA_SIZE);
};

unsafe extern "C" {
    fn avcodec_version() -> c_uint;
    fn avcodec_find_decoder(id: c_int) -> *const AVCodec;
    fn avcodec_alloc_context3(codec: *const AVCodec) -> *mut AVCodecContext;
    fn avcodec_free_context(ctx: *mut *mut AVCodecContext);
    fn avcodec_open2(ctx: *mut AVCodecContext, codec: *const AVCodec, options: *mut *mut c_void) -> c_int;
    fn avcodec_send_packet(ctx: *mut AVCodecContext, pkt: *const AVPacket) -> c_int;
    fn avcodec_receive_frame(ctx: *mut AVCodecContext, frame: *mut AVFrame) -> c_int;
    fn av_opt_set(obj: *mut c_void, name: *const c_char, val: *const c_char, search_flags: c_int) -> c_int;
    fn av_packet_alloc() -> *mut AVPacket;
    fn av_packet_free(pkt: *mut *mut AVPacket);
    fn av_packet_unref(pkt: *mut AVPacket);
    fn av_new_packet(pkt: *mut AVPacket, size: c_int) -> c_int;
    fn av_frame_alloc() -> *mut AVFrame;
    fn av_frame_free(frame: *mut *mut AVFrame);
    fn av_frame_unref(frame: *mut AVFrame);
    fn av_frame_get_side_data(frame: *const AVFrame, kind: c_int) -> *mut c_void;
    fn av_mallocz(size: usize) -> *mut c_void;
    fn av_freep(ptr: *mut c_void);
    fn av_log_set_level(level: c_int);
}

/// `avcodec_version()` of the linked library (`LIBAVCODEC_VERSION_INT` at its build).
pub fn version() -> u32 {
    // SAFETY: no arguments; returns a constant of the linked library.
    unsafe { avcodec_version() }
}

/// `av_log_set_level`: how much libav itself writes to stderr.
pub fn set_log_level(level: c_int) {
    // SAFETY: sets a global integer; libav reads it atomically enough for its own logging (documented as callable any
    // time).
    unsafe { av_log_set_level(level) }
}

/// An `AVCodecContext` for a decoder, freed on drop.
pub struct Context {
    ptr: NonNull<AVCodecContext>,
    codec: NonNull<AVCodec>,
    opened: bool,
}

impl Context {
    /// `avcodec_find_decoder(AV_CODEC_ID_H264)` + `avcodec_alloc_context3`; `None` when the build has no H.264 decoder
    /// or memory runs out.
    pub fn h264_decoder() -> Option<Self> {
        // SAFETY: looks up a static codec descriptor by id; returns null or a pointer valid for the program's life.
        let codec = NonNull::new(unsafe { avcodec_find_decoder(layout::AV_CODEC_ID_H264) }.cast_mut())?;
        // SAFETY: `codec` is a valid decoder from the lookup above; returns null or a new context we now own.
        let ptr = NonNull::new(unsafe { avcodec_alloc_context3(codec.as_ptr()) })?;
        Some(Self {
            ptr,
            codec,
            opened: false,
        })
    }

    /// Sets the codec configuration record (`avcC` payload for H.264) before [`open`](Self::open): copied into a
    /// buffer libav allocates with its padding and frees with the context.
    pub fn set_extradata(&mut self, data: &[u8]) -> c_int {
        let Ok(size) = c_int::try_from(data.len()) else {
            return AVERROR_EINVAL;
        };
        let Some(total) = data.len().checked_add(layout::AV_INPUT_BUFFER_PADDING_SIZE) else {
            return AVERROR_EINVAL;
        };
        if self.opened || size > c_int::MAX - 64 {
            return AVERROR_EINVAL;
        }
        // SAFETY: allocates `total` zeroed bytes with libav's allocator (null on failure, checked below).
        let buffer = unsafe { av_mallocz(total) }.cast::<u8>();
        if buffer.is_null() {
            return AVERROR_EINVAL;
        }
        // SAFETY: `buffer` has `total >= data.len()` bytes and does not overlap `data`; the context is ours and not
        // opened, so libav does not read `extradata` concurrently. A previous buffer is freed with `av_freep`, the
        // allocator that made it, so setting twice does not leak.
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), buffer, data.len());
            let ctx = self.ptr.as_ptr();
            av_freep((&raw mut (*ctx).extradata).cast());
            (*ctx).extradata = buffer;
            (*ctx).extradata_size = size;
        }
        0
    }

    /// `av_opt_set` on the context before [`open`](Self::open) (for example `threads`).
    pub fn set_option(&mut self, name: &CStr, value: &CStr) -> c_int {
        if self.opened {
            return AVERROR_EINVAL;
        }
        // SAFETY: the context is a valid AVClass-enabled object we own; both strings are NUL-terminated and outlive the
        // call (libav copies the value).
        unsafe { av_opt_set(self.ptr.as_ptr().cast(), name.as_ptr(), value.as_ptr(), 0) }
    }

    /// `avcodec_open2` with the decoder the context was made for.
    pub fn open(&mut self) -> c_int {
        if self.opened {
            return AVERROR_EINVAL;
        }
        // SAFETY: context and codec are the pair from `h264_decoder`; no options dictionary.
        let status = unsafe { avcodec_open2(self.ptr.as_ptr(), self.codec.as_ptr(), ptr::null_mut()) };
        self.opened = status >= 0;
        status
    }

    /// `avcodec_send_packet`; the packet's data is copied or referenced by libav, so `packet` may change afterwards.
    pub fn send_packet(&mut self, packet: &Packet) -> c_int {
        if !self.opened {
            return AVERROR_EINVAL;
        }
        // SAFETY: an opened decoder context and a valid packet we own; libav takes its own reference to the data.
        unsafe { avcodec_send_packet(self.ptr.as_ptr(), packet.ptr.as_ptr()) }
    }

    /// `avcodec_send_packet(ctx, NULL)`: starts draining.
    pub fn send_eof(&mut self) -> c_int {
        if !self.opened {
            return AVERROR_EINVAL;
        }
        // SAFETY: an opened decoder context; a null packet is the documented drain signal.
        unsafe { avcodec_send_packet(self.ptr.as_ptr(), ptr::null()) }
    }

    /// `avcodec_receive_frame` into `frame` (whose previous picture is released first by libav).
    pub fn receive_frame(&mut self, frame: &mut Frame) -> c_int {
        if !self.opened {
            return AVERROR_EINVAL;
        }
        // SAFETY: an opened decoder context and a frame we own exclusively (`&mut`), so no slice borrowed from its
        // planes is alive while libav replaces them.
        unsafe { avcodec_receive_frame(self.ptr.as_ptr(), frame.ptr.as_ptr()) }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        let mut ptr = self.ptr.as_ptr();
        // SAFETY: the context is ours and freed exactly once; libav also frees the extradata it holds.
        unsafe { avcodec_free_context(&raw mut ptr) }
    }
}

/// An `AVPacket`, freed on drop.
pub struct Packet {
    ptr: NonNull<AVPacket>,
}

impl Packet {
    /// `av_packet_alloc`; `None` when memory runs out.
    pub fn new() -> Option<Self> {
        // SAFETY: returns null or a new packet we now own.
        NonNull::new(unsafe { av_packet_alloc() }).map(|ptr| Self { ptr })
    }

    /// Replaces the packet with a copy of `data` (in a ref-counted buffer with libav's padding) and its timestamps.
    pub fn set(&mut self, data: &[u8], pts: i64, dts: i64, duration: i64, key: bool) -> c_int {
        let Ok(size) = c_int::try_from(data.len()) else {
            return AVERROR_EINVAL;
        };
        if size > c_int::MAX - 64 {
            return AVERROR_EINVAL;
        }
        let packet = self.ptr.as_ptr();
        // SAFETY: the packet is ours; unref releases the previous buffer, `av_new_packet` allocates `size` bytes plus
        // padding (status checked before `data` is used).
        let status = unsafe {
            av_packet_unref(packet);
            av_new_packet(packet, size)
        };
        if status < 0 {
            return status;
        }
        // SAFETY: after a successful `av_new_packet`, `(*packet).data` points to at least `size == data.len()` writable
        // bytes that do not overlap `data`.
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), (*packet).data, data.len());
            (*packet).pts = pts;
            (*packet).dts = dts;
            (*packet).duration = duration;
            (*packet).flags = if key { layout::AV_PKT_FLAG_KEY } else { 0 };
        }
        0
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        let mut ptr = self.ptr.as_ptr();
        // SAFETY: the packet is ours and freed exactly once (with its buffer).
        unsafe { av_packet_free(&raw mut ptr) }
    }
}

/// The scalar fields of a decoded frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameInfo {
    /// `width` (after the decoder's cropping).
    pub width: i32,
    /// `height`.
    pub height: i32,
    /// `format` (an `AVPixelFormat`).
    pub format: i32,
    /// `sample_aspect_ratio` as (num, den); (0, 1) when unknown.
    pub sample_aspect_ratio: (i32, i32),
    /// `pts`.
    pub pts: i64,
    /// `best_effort_timestamp`.
    pub best_effort_timestamp: i64,
    /// `duration` in the packets' time base.
    pub duration: i64,
    /// `flags` (`AV_FRAME_FLAG_*`).
    pub flags: i32,
    /// `color_range` (`AVColorRange`).
    pub color_range: i32,
    /// `color_primaries`.
    pub color_primaries: i32,
    /// `color_trc`.
    pub color_trc: i32,
    /// `colorspace`.
    pub colorspace: i32,
    /// `chroma_location`.
    pub chroma_location: i32,
}

/// An `AVFrame`, freed on drop.
pub struct Frame {
    ptr: NonNull<AVFrame>,
}

impl Frame {
    /// `av_frame_alloc`; `None` when memory runs out.
    pub fn new() -> Option<Self> {
        // SAFETY: returns null or a new frame we now own.
        NonNull::new(unsafe { av_frame_alloc() }).map(|ptr| Self { ptr })
    }

    /// The frame's scalar fields.
    pub fn info(&self) -> FrameInfo {
        let f = self.ptr.as_ptr();
        // SAFETY: the frame is ours and valid (allocated by `av_frame_alloc`, filled or reset by libav); these are plain
        // integer reads of fields whose offsets are asserted against the header.
        unsafe {
            FrameInfo {
                width: (*f).width,
                height: (*f).height,
                format: (*f).format,
                sample_aspect_ratio: ((*f).sample_aspect_ratio.num, (*f).sample_aspect_ratio.den),
                pts: (*f).pts,
                best_effort_timestamp: (*f).best_effort_timestamp,
                duration: (*f).duration,
                flags: (*f).flags,
                color_range: (*f).color_range,
                color_primaries: (*f).color_primaries,
                color_trc: (*f).color_trc,
                colorspace: (*f).colorspace,
                chroma_location: (*f).chroma_location,
            }
        }
    }

    /// Plane `index` (0 = Y, 1 = U, 2 = V) of a `yuv420p` frame as bytes and its stride: the slice runs from the first
    /// pixel to the last pixel of the last row (`stride * (rows - 1) + row_bytes`), so it never reaches past the
    /// picture libav guarantees. `None` for another format, an empty or bottom-up plane.
    pub fn yuv420p_plane(&self, index: usize) -> Option<(&[u8], usize)> {
        let info = self.info();
        if info.format != AV_PIX_FMT_YUV420P || index > 2 {
            return None;
        }
        let width = usize::try_from(info.width).ok().filter(|&w| w > 0)?;
        let height = usize::try_from(info.height).ok().filter(|&h| h > 0)?;
        let (row_bytes, rows) = if index == 0 {
            (width, height)
        } else {
            (width.div_ceil(2), height.div_ceil(2))
        };
        let f = self.ptr.as_ptr();
        // SAFETY: plain reads of the frame's pointer and stride arrays (offsets asserted); `index < 3 < 8`.
        let (data, linesize) = unsafe { ((*f).data[index], (*f).linesize[index]) };
        let stride = usize::try_from(linesize).ok().filter(|&s| s >= row_bytes)?;
        let len = stride.checked_mul(rows - 1)?.checked_add(row_bytes)?;
        if data.is_null() || isize::try_from(len).is_err() {
            return None;
        }
        // SAFETY: for a decoded yuv420p frame libav guarantees `rows` rows of at least `row_bytes` bytes, `stride`
        // apart, starting at `data` (the frame's buffers stay alive and unchanged while `&self` is borrowed: only
        // `receive_frame`/`unref`, which take `&mut`, replace them). `len` covers exactly those bytes.
        Some((unsafe { std::slice::from_raw_parts(data, len) }, stride))
    }

    /// Whether the frame carries side data of type `kind` (`av_frame_get_side_data` is not null).
    pub fn has_side_data(&self, kind: c_int) -> bool {
        // SAFETY: a valid frame we own; the lookup only reads the frame's side data array.
        !unsafe { av_frame_get_side_data(self.ptr.as_ptr(), kind) }.is_null()
    }

    /// `av_frame_unref`: releases the picture.
    pub fn unref(&mut self) {
        // SAFETY: a valid frame we own exclusively; no borrowed plane outlives `&mut self`.
        unsafe { av_frame_unref(self.ptr.as_ptr()) }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let mut ptr = self.ptr.as_ptr();
        // SAFETY: the frame is ours and freed exactly once (with its buffers).
        unsafe { av_frame_free(&raw mut ptr) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_library_is_the_header_version() {
        assert_eq!(version(), LIBAVCODEC_VERSION_INT);
        assert_eq!(version() >> 16, 62);
    }

    #[test]
    fn decoder_opens_and_drains_without_input() {
        let mut ctx = Context::h264_decoder().expect("decoder");
        assert_eq!(ctx.set_option(c"threads", c"1"), 0);
        assert_eq!(ctx.open(), 0);
        assert_eq!(
            ctx.set_option(c"threads", c"1"),
            AVERROR_EINVAL,
            "options only before open"
        );
        assert_eq!(ctx.send_eof(), 0);
        let mut frame = Frame::new().expect("frame");
        assert_eq!(ctx.receive_frame(&mut frame), AVERROR_EOF);
        assert!(frame.yuv420p_plane(0).is_none(), "an empty frame has no planes");
    }

    #[test]
    fn calls_before_open_are_refused() {
        let mut ctx = Context::h264_decoder().expect("decoder");
        let packet = Packet::new().expect("packet");
        let mut frame = Frame::new().expect("frame");
        assert_eq!(ctx.send_packet(&packet), AVERROR_EINVAL);
        assert_eq!(ctx.receive_frame(&mut frame), AVERROR_EINVAL);
        assert_eq!(ctx.set_extradata(&[1, 2, 3]), 0);
        assert_eq!(ctx.set_extradata(&[4, 5]), 0, "a second record replaces the first");
    }

    #[test]
    fn packet_copies_its_data() {
        let mut packet = Packet::new().expect("packet");
        assert_eq!(packet.set(&[0, 0, 0, 1, 0x65], 10, 8, 2, true), 0);
        assert_eq!(packet.set(&[], 0, 0, 0, false), 0);
    }
}
