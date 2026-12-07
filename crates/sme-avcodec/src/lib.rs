// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! A safe H.264 decoder over libavcodec (VID-02b, E-11 D3): packets with their timestamps in, whole 8-bit 4:2:0
//! pictures out, copied into one packed buffer (Y, then U, then V, no row padding) that the scaler and the encoder
//! take. No unsafe code here; the native calls are `sme-avcodec-sys`'s leaf functions.
//!
//! What the decoder refuses (an error, so the run hands over to the fallback, which decodes as FFmpeg does): a frame
//! that is not `yuv420p`, a frame libav marks corrupt, a frame carrying side data that changes what FFmpeg's command
//! line does with it ([`sme_avcodec_sys::SIDE_DATA_THAT_CHANGES_OUTPUT`]: closed captions, HDR metadata, rotation ...),
//! a frame whose size changes mid-stream, and any error libav reports for a packet.

use sme_avcodec_sys::{
    AV_FRAME_FLAG_CORRUPT, AV_PIX_FMT_YUV420P, AVERROR_EAGAIN, AVERROR_EOF, Context, Frame, FrameInfo, Packet,
    SIDE_DATA_THAT_CHANGES_OUTPUT,
};
use std::ffi::CString;

pub use sme_avcodec_sys::{AV_FRAME_FLAG_INTERLACED, AV_FRAME_FLAG_KEY, AV_NOPTS_VALUE};

/// Most pixels a picture may have: 8192 x 8192 (above any level of H.264 the engine serves; bounds the copy).
const MAX_PIXELS: usize = 8192 * 8192;

/// Why decoding stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// Something the engine does not reproduce or libav refused; the reason is for the log.
    Unsupported(&'static str),
    /// A libav status code with the call that returned it.
    Native(&'static str, i32),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(why) => f.write_str(why),
            Self::Native(call, status) => write!(f, "{call} returned {status}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// One decoded picture, `yuv420p`, packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// The frame's scalar fields as libav set them (`pts` is the packet time, `best_effort_timestamp` FFmpeg's guess).
    pub info: FrameInfo,
    /// Y (`width * height`), then U and V (`ceil(width/2) * ceil(height/2)` each).
    pub data: Vec<u8>,
}

/// How many threads libav decodes with (`threads`): FFmpeg's default for an input is `auto`. The pictures are the
/// same either way (H.264 decoding is exact); only latency and memory differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Threads {
    /// `auto`: one per CPU.
    Auto,
    /// A fixed count.
    Count(u16),
}

/// The H.264 decoder.
pub struct Decoder {
    ctx: Context,
    packet: Packet,
    frame: Frame,
    size: Option<(i32, i32)>,
}

impl Decoder {
    /// Opens libavcodec's `h264` decoder with the stream's `avcC` configuration record (from MP4's sample entry or
    /// Matroska's `CodecPrivate`).
    ///
    /// # Errors
    ///
    /// [`DecodeError::Native`] when libav refuses the record or the options, or runs out of memory.
    pub fn h264(avcc: &[u8], threads: Threads) -> Result<Self, DecodeError> {
        sme_avcodec_sys::set_log_level(sme_avcodec_sys::AV_LOG_ERROR);
        let mut ctx = Context::h264_decoder().ok_or(DecodeError::Unsupported("no H.264 decoder in libavcodec"))?;
        let status = ctx.set_extradata(avcc);
        if status < 0 {
            return Err(DecodeError::Native("set_extradata", status));
        }
        let threads = match threads {
            Threads::Auto => CString::from(c"auto"),
            Threads::Count(n) => CString::new(n.to_string()).map_err(|_| DecodeError::Unsupported("thread count"))?,
        };
        let status = ctx.set_option(c"threads", &threads);
        if status < 0 {
            return Err(DecodeError::Native("av_opt_set(threads)", status));
        }
        let status = ctx.open();
        if status < 0 {
            return Err(DecodeError::Native("avcodec_open2", status));
        }
        Ok(Self {
            ctx,
            packet: Packet::new().ok_or(DecodeError::Unsupported("out of memory"))?,
            frame: Frame::new().ok_or(DecodeError::Unsupported("out of memory"))?,
            size: None,
        })
    }

    /// Decodes one packet (length-prefixed NAL units, as MP4 and Matroska store them) and returns the pictures that
    /// became ready, in presentation order.
    ///
    /// # Errors
    ///
    /// Any libav error for the packet, and the refusals in the module docs.
    pub fn decode(
        &mut self,
        data: &[u8],
        pts: Option<i64>,
        dts: i64,
        duration: i64,
        key: bool,
    ) -> Result<Vec<Picture>, DecodeError> {
        let status = self.packet.set(data, pts.unwrap_or(AV_NOPTS_VALUE), dts, duration, key);
        if status < 0 {
            return Err(DecodeError::Native("av_new_packet", status));
        }
        let mut out = Vec::new();
        loop {
            let status = self.ctx.send_packet(&self.packet);
            if status == AVERROR_EAGAIN {
                // The decoder wants its output read first; reading makes room, then the same packet goes again.
                if !self.drain(&mut out)? {
                    return Err(DecodeError::Unsupported(
                        "the decoder neither takes input nor gives output",
                    ));
                }
                continue;
            }
            if status < 0 {
                return Err(DecodeError::Native("avcodec_send_packet", status));
            }
            break;
        }
        self.drain(&mut out)?;
        Ok(out)
    }

    /// Signals the end of the stream and returns the pictures the decoder still held.
    ///
    /// # Errors
    ///
    /// As [`decode`](Self::decode).
    pub fn finish(&mut self) -> Result<Vec<Picture>, DecodeError> {
        let status = self.ctx.send_eof();
        if status < 0 && status != AVERROR_EOF {
            return Err(DecodeError::Native("avcodec_send_packet(NULL)", status));
        }
        let mut out = Vec::new();
        self.drain(&mut out)?;
        Ok(out)
    }

    /// Reads every ready picture into `out`; `true` when at least one was read.
    fn drain(&mut self, out: &mut Vec<Picture>) -> Result<bool, DecodeError> {
        let mut any = false;
        loop {
            let status = self.ctx.receive_frame(&mut self.frame);
            if status == AVERROR_EAGAIN || status == AVERROR_EOF {
                return Ok(any);
            }
            if status < 0 {
                return Err(DecodeError::Native("avcodec_receive_frame", status));
            }
            let picture = self.copy_out();
            self.frame.unref();
            out.push(picture?);
            any = true;
        }
    }

    fn copy_out(&mut self) -> Result<Picture, DecodeError> {
        let info = self.frame.info();
        if info.format != AV_PIX_FMT_YUV420P {
            return Err(DecodeError::Unsupported("a decoded format other than yuv420p"));
        }
        if info.flags & AV_FRAME_FLAG_CORRUPT != 0 {
            return Err(DecodeError::Unsupported("a frame the decoder marks corrupt"));
        }
        if SIDE_DATA_THAT_CHANGES_OUTPUT
            .iter()
            .any(|&kind| self.frame.has_side_data(kind))
        {
            return Err(DecodeError::Unsupported(
                "frame side data the engine does not carry over",
            ));
        }
        let size = (info.width, info.height);
        if *self.size.get_or_insert(size) != size {
            return Err(DecodeError::Unsupported("a picture size that changes mid-stream"));
        }
        let width = usize::try_from(info.width).map_err(|_| DecodeError::Unsupported("a negative width"))?;
        let height = usize::try_from(info.height).map_err(|_| DecodeError::Unsupported("a negative height"))?;
        if width == 0 || height == 0 || width.saturating_mul(height) > MAX_PIXELS {
            return Err(DecodeError::Unsupported("a picture size outside the engine's limits"));
        }
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        let mut data = Vec::with_capacity(width * height + 2 * cw * ch);
        for (index, (row_bytes, rows)) in [(width, height), (cw, ch), (cw, ch)].into_iter().enumerate() {
            let (plane, stride) = self
                .frame
                .yuv420p_plane(index)
                .ok_or(DecodeError::Unsupported("a plane libav did not fill"))?;
            for row in 0..rows {
                let start = row * stride;
                let line = plane
                    .get(start..start + row_bytes)
                    .ok_or(DecodeError::Unsupported("a plane shorter than its rows"))?;
                data.extend_from_slice(line);
            }
        }
        Ok(Picture { info, data })
    }
}
