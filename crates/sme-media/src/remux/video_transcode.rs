// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2007 Bobby Bingham
// Copyright (c) Stratos Contributors. Modified: the video path of FFmpeg's transcode loop ported to Rust, 2026-11-06.
// Derived from: ffmpeg/fftools/ffmpeg_dec.c @ 1041abdc962f
// Derived from: ffmpeg/fftools/ffmpeg_filter.c @ 1041abdc962f
// Derived from: ffmpeg/fftools/ffmpeg_enc.c @ 1041abdc962f
// Derived from: ffmpeg/fftools/ffmpeg_mux_init.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/avformat.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/movenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavfilter/vf_scale.c @ 1041abdc962f

//! Video re-encoded inside an HLS remux (VID-02b): Jellyfin's software line `-codec:v:0 libx264 ... -vf
//! setparams=...,[scale=...,]format=yuv420p -force_key_frames:0 expr:gte(t,n_forced*<s>)`, with the audio copied or
//! on the AC-3 line. The decoder and the encoder are behind [`PictureDecoder`] and [`PictureEncoder`] (libavcodec and
//! libx264 in the GPL build; nothing native here); this module is what FFmpeg's command-line tool does between them:
//!
//! - **decode** (`video_frame_process` of `fftools/ffmpeg_dec.c`): a frame's time is its best-effort timestamp;
//! - **filters** (`vf_setparams.c`, `vf_scale.c`): the colour tags overwritten, the optional resize (bicubic, the
//!   VID-01b scaler) with the sample aspect ratio and chroma location the scale filter gives its output; `format` is a
//!   no-op on 8-bit 4:2:0;
//! - **frame rate** (`av_guess_frame_rate`, `choose_out_timebase`): the encoder's time base is the inverse of the
//!   guessed rate;
//! - **sync** (`video_sync_process`, `fg_output_frame`): `-copyts` into a muxer without variable frame rates is
//!   `VSYNC_VSCFR` (`ffmpeg_mux_init.c`): frames are dropped or duplicated onto a constant-rate grid that starts at
//!   the first frame;
//! - **forced key frames** (`forced_kf_apply` of `ffmpeg_enc.c`): the expression `gte(t,n_forced*<s>)`;
//! - **mux** (`movenc.c`): the track's time scale is the time base's denominator doubled up to 10000, the `avc1` sample
//!   entry carries `avcC`, `colr`, `pasp` and `btrt` as the MP4 muxer writes them for an encoded stream, and packets
//!   are interleaved by decode time (equal times: the lower output stream first, `ff_interleave_compare_dts`).
//!
//! Anything this does not reproduce is refused with [`Error::Unsupported`] before output (in [`VideoTranscodeSource::open`])
//! or, mid-run, so the caller can hand over to the fallback.

use crate::avc_annexb::{avcc_from_annexb, to_length_prefixed};
use crate::fmp4::init::{VideoEntryMeta, with_video_boxes};
use crate::frame_rate::reduce;
use crate::malformed::{Error, Malformed, Result};
use crate::remux::session::{ByteRange, Packet, PacketSource};
use crate::source::ByteSource;
use crate::video::scale::{Yuv420Scaler, yuv420_frame_len};
use crate::video::scale_expr::ScaleSize;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// The first offset of the virtual range the encoded pictures live at: far above any file the engine reads (and apart
/// from the AC-3 line's range, [`crate::remux::ac3_transcode::VIRTUAL_BASE`]).
pub const VIRTUAL_BASE: u64 = 1 << 57;

/// How many bytes of the newest encoded pictures stay readable: a segment plus the interleaving lag at a high bit
/// rate (10 s at 40 Mb/s is 50 MB), and the bound on the memory of a long film.
const WINDOW_BYTES: usize = 128 << 20;

/// `max_interleave_delta` of libavformat (10 s): a packet older than the newest queued one by more is written even
/// when a stream has nothing queued (a stream that ended).
const MAX_INTERLEAVE_US: i128 = 10_000_000;

/// Most packets that may wait in the interleaving queue (far above ten seconds of any stream).
const MAX_QUEUED_PACKETS: usize = 1 << 20;

/// Most copies of one picture the sync may emit at once. FFmpeg's limit is `dts_error_threshold * 30` (over three
/// million); a gap this long is not served.
const MAX_DUPLICATES: i64 = 1000;

/// `AVCOL_PRI_UNSPECIFIED`, `AVCOL_TRC_UNSPECIFIED` and `AVCOL_SPC_UNSPECIFIED`.
const UNSPECIFIED: i32 = 2;
/// `AVCOL_RANGE_JPEG`.
const RANGE_JPEG: i32 = 2;
/// `AVCHROMA_LOC_UNSPECIFIED`.
const CHROMA_UNSPECIFIED: i32 = 0;

/// Colour properties of a picture, as FFmpeg's enums number them (`AVColorRange`, `AVColorPrimaries`,
/// `AVColorTransferCharacteristic`, `AVColorSpace`, `AVChromaLocation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour {
    /// `color_range`.
    pub range: i32,
    /// `color_primaries`.
    pub primaries: i32,
    /// `color_trc`.
    pub trc: i32,
    /// `colorspace`.
    pub space: i32,
    /// `chroma_location`.
    pub chroma_location: i32,
}

/// One decoded picture: planar 8-bit 4:2:0, packed (Y, then U, then V, without padding).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedPicture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Sample aspect ratio (`0/1` when unknown).
    pub sar: (i32, i32),
    /// The best-effort timestamp, in the packets' time base; `None` when the decoder has none.
    pub pts: Option<i64>,
    /// The duration the decoder gives the frame (its packet's), in the packets' time base.
    pub duration: i64,
    /// Colour properties.
    pub colour: Colour,
    /// The three planes, packed.
    pub data: Vec<u8>,
}

/// A video decoder (libavcodec's H.264 decoder in the GPL build).
pub trait PictureDecoder {
    /// Decodes one packet (times in the packets' time base); returns the pictures it completes, in output order.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for a stream the engine does not reproduce (the decoder's own refusals).
    fn decode(
        &mut self,
        data: &[u8],
        pts: Option<i64>,
        dts: i64,
        duration: i64,
        key: bool,
    ) -> Result<Vec<DecodedPicture>>;

    /// Drains the pictures still held at the end of the stream.
    ///
    /// # Errors
    ///
    /// As [`decode`](Self::decode).
    fn finish(&mut self) -> Result<Vec<DecodedPicture>>;
}

/// What the encoder context holds when FFmpeg opens it from the first filtered frame (`enc_open` of
/// `fftools/ffmpeg_enc.c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderSetup {
    /// Picture width.
    pub width: u32,
    /// Picture height.
    pub height: u32,
    /// Sample aspect ratio (`0/1` when unknown).
    pub sar: (i32, i32),
    /// The encoder time base (the inverse of the frame rate).
    pub time_base: (i32, i32),
    /// The frame rate.
    pub framerate: (i32, i32),
    /// Colour properties of the first frame.
    pub colour: Colour,
}

/// One picture to encode, with its time in the encoder time base.
#[derive(Debug, Clone, Copy)]
pub struct RawFrame<'a> {
    /// Y, U and V planes.
    pub planes: [&'a [u8]; 3],
    /// Bytes per row of each plane.
    pub strides: [usize; 3],
    /// Presentation time.
    pub pts: i64,
    /// Forced key frame (`AV_PICTURE_TYPE_I` from the forced-keyframe expression).
    pub key: bool,
}

/// One encoded picture: Annex B NAL units, times in the encoder time base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedPacket {
    /// The access unit.
    pub data: Vec<u8>,
    /// Presentation time.
    pub pts: i64,
    /// Decode time.
    pub dts: i64,
    /// A key frame.
    pub key: bool,
}

/// What the muxer learns from the encoder: its global headers and the coded picture buffer properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderInfo {
    /// The extradata: SPS and PPS as Annex B.
    pub extradata: Vec<u8>,
    /// `AVCPBProperties` (`buffer_size`, `max_bitrate`, `avg_bitrate`) in bits and bits per second.
    pub cpb: (i64, i64, i64),
    /// The encoder context's `bit_rate` (`-b:v`; 0 for CRF).
    pub bit_rate: i64,
    /// The `encoder` tag the command-line tool sets (`LIBAVCODEC_IDENT " " codec name`), which the MP4 muxer writes as
    /// the compressor name.
    pub encoder_tag: String,
}

/// A video encoder (libx264 in the GPL build).
pub trait PictureEncoder {
    /// Headers and properties, known once the encoder is open.
    fn info(&self) -> EncoderInfo;

    /// Encodes one picture (`None` drains): at most one packet back per call (`libx264.c`'s `X264_frame`).
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when the encoder fails.
    fn encode(&mut self, frame: Option<&RawFrame<'_>>) -> Result<Option<EncodedPacket>>;
}

/// Opens the encoder from the first filtered frame.
pub type EncoderFactory = Box<dyn FnOnce(&EncoderSetup) -> Result<Box<dyn PictureEncoder>>>;

/// The colour tags `setparams` writes; `None` keeps the frame's (the filter's `-1`/`auto`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SetParams {
    /// `range`.
    pub range: Option<i32>,
    /// `color_primaries`.
    pub primaries: Option<i32>,
    /// `color_trc`.
    pub trc: Option<i32>,
    /// `colorspace`.
    pub space: Option<i32>,
}

/// The filter chain of the served line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VideoFilters {
    /// `setparams=...`, when the chain has it.
    pub setparams: Option<SetParams>,
    /// `scale=...`, when the chain has it.
    pub scale: Option<ScaleSize>,
}

/// What the command asks of the video, and what the probe says of the stream.
pub struct VideoParams {
    /// The probe index of the video stream.
    pub stream: usize,
    /// The filters.
    pub filters: VideoFilters,
    /// `-force_key_frames expr:gte(t,n_forced*<s>)`: the `<s>`.
    pub force_key_frames: Option<f64>,
    /// The frame rate `av_guess_frame_rate` gives (see [`guess_frame_rate`]).
    pub frame_rate: (u32, u32),
    /// The input `-ss` trim (`insert_trim` with the demuxer's `trim_start_us`, accurate seek): pictures whose time is
    /// below this many microseconds (on the timeline the packets carry, after any input offset) are dropped.
    pub trim_start_us: Option<i64>,
    /// `-copyts`: the sync is `VSYNC_VSCFR` (no duplicates before the first picture); without it `VSYNC_CFR`, whose
    /// grid starts at zero (`ffmpeg_mux_init.c`, an input with more than one stream).
    pub vscfr: bool,
}

/// `av_guess_frame_rate` for a stream whose codec has no field rate of its own to prefer (H.264 progressive): the real
/// base frame rate, or the average when the real one is above 210 and the average below 70 (`None` when neither is
/// known). The H.264 field-rate rule of the function only applies when the average and the real rate differ by more
/// than 10 %; such a stream is refused (`None`) rather than guessed.
pub fn guess_frame_rate(r_frame_rate: Option<(u64, u64)>, avg_frame_rate: Option<(u64, u64)>) -> Option<(u32, u32)> {
    let valid = |q: Option<(u64, u64)>| q.filter(|&(n, d)| n > 0 && d > 0);
    let (r, avg) = (valid(r_frame_rate), valid(avg_frame_rate));
    let as_f = |(n, d): (u64, u64)| n as f64 / d as f64;
    let mut fr = r?;
    if let Some(avg) = avg
        && as_f(avg) < 70.0
        && as_f(fr) > 210.0
    {
        fr = avg;
    }
    if let Some(avg) = avg
        && (1.0 - as_f(avg) / as_f(fr)).abs() > 0.1
    {
        return None;
    }
    Some((u32::try_from(fr.0).ok()?, u32::try_from(fr.1).ok()?))
}

/// The MP4 muxer's video time scale for a time base: its denominator, doubled until it reaches 10000 (`movenc.c`'s
/// `mov_init`).
pub fn mux_timescale(time_base_den: u32) -> Option<u32> {
    let mut scale = time_base_den;
    if scale == 0 {
        return None;
    }
    while scale < 10_000 {
        scale = scale.checked_mul(2)?;
    }
    Some(scale)
}

/// `av_rescale_q(a, bq, cq)`: `a·bq/cq` rounded to nearest, halves away from zero.
fn rescale_q(a: i64, bq: (i64, i64), cq: (i64, i64)) -> Option<i64> {
    let num = i128::from(a)
        .checked_mul(i128::from(bq.0))?
        .checked_mul(i128::from(cq.1))?;
    let den = i128::from(bq.1).checked_mul(i128::from(cq.0))?;
    if den <= 0 {
        return None;
    }
    let half = den / 2;
    let r = if num >= 0 {
        (num + half) / den
    } else {
        -((-num + half) / den)
    };
    i64::try_from(r).ok()
}

/// `av_log2` of a positive value.
fn log2(v: i64) -> i32 {
    63 - i32::try_from(v.max(1).leading_zeros()).unwrap_or(63)
}

/// `llrint` / `llrintf` (round half to even, as the default rounding mode does).
fn llrint(v: f64) -> i64 {
    v.round_ties_even() as i64
}

/// `median3` of `ffmpeg_filter.c`.
fn median3(a: i64, b: i64, c: i64) -> i64 {
    let (max2, min2) = if a >= b { (a, b) } else { (b, a) };
    if c >= max2 {
        max2
    } else if c <= min2 {
        min2
    } else {
        c
    }
}

/// `adjust_frame_pts_to_encoder_tb` with `start_time` 0: the frame's time in the output time base, with more
/// precision (`float_pts`), and the integer time.
fn adjust_pts(pts: i64, filter_tb: (i64, i64), tb_dst: (i64, i64)) -> Option<(f64, i64)> {
    let extra_bits = (29 - log2(tb_dst.1)).clamp(0, 16);
    let tb = (tb_dst.0, tb_dst.1.checked_shl(u32::try_from(extra_bits).ok()?)?);
    let mut float_pts = rescale_q(pts, filter_tb, tb)? as f64;
    float_pts /= f64::from(1u32 << extra_bits);
    if float_pts != llrint(float_pts) as f64 {
        let sign = if float_pts > 0.0 {
            1.0
        } else if float_pts < 0.0 {
            -1.0
        } else {
            0.0
        };
        float_pts += sign * 1.0 / f64::from(1u32 << 17);
    }
    Some((float_pts, rescale_q(pts, filter_tb, tb_dst)?))
}

/// The state of `video_sync_process` and `fg_output_frame` for `VSYNC_VSCFR` and `VSYNC_CFR` (`FPSConvContext`).
#[derive(Debug, Clone, Default)]
struct Sync {
    vscfr: bool,
    next_pts: i64,
    frame_number: i64,
    frames_prev_hist: [i64; 3],
}

impl Sync {
    /// How many copies of the previous and of this frame go out (`nb_frames`, `nb_frames_prev`); `None` at the end.
    /// `frame` is the frame's `sync_ipts` and duration in output units. (The dropped-key-frame bookkeeping is left out:
    /// it only sets a flag libx264 does not read.)
    fn process(&mut self, frame: Option<(f64, f64)>) -> (i64, i64) {
        let (nb_frames, nb_frames_prev) = match frame {
            None => {
                let m = median3(
                    self.frames_prev_hist[0],
                    self.frames_prev_hist[1],
                    self.frames_prev_hist[2],
                );
                (m, m)
            }
            Some((sync_ipts, duration)) => {
                let mut duration = duration;
                let mut sync_ipts = sync_ipts;
                let mut delta0 = sync_ipts - self.next_pts as f64;
                let mut delta = delta0 + duration;
                let mut nb_prev = 0;
                let mut nb = 1;
                if delta0 < 0.0 && delta > 0.0 {
                    sync_ipts = self.next_pts as f64;
                    duration += delta0;
                    delta0 = 0.0;
                }
                // VSYNC_VSCFR: no duplicates before the first frame.
                if self.vscfr && self.frame_number == 0 && delta0 >= 0.5 {
                    delta = duration;
                    delta0 = 0.0;
                    self.next_pts = llrint(sync_ipts);
                }
                // VSYNC_CFR (frame_drop_threshold is 0).
                if delta < -1.1 {
                    nb = 0;
                } else if delta > 1.1 {
                    nb = llrint(f64::from(delta as f32));
                    if delta0 > 1.1 {
                        nb_prev = llrint(f64::from((delta0 - 0.6) as f32));
                    }
                }
                (nb, nb_prev)
            }
        };
        self.frames_prev_hist = [nb_frames_prev, self.frames_prev_hist[0], self.frames_prev_hist[1]];
        (nb_frames, nb_frames_prev)
    }
}

/// `forced_kf_apply` for the expression `gte(t,n_forced*<s>)`.
#[derive(Debug, Clone)]
struct ForcedKeys {
    segment: f64,
    ref_pts: Option<i64>,
    n_forced: f64,
}

impl ForcedKeys {
    fn apply(&mut self, pts: i64, tb: (i64, i64)) -> bool {
        let ref_pts = *self.ref_pts.get_or_insert(pts);
        let t = (pts.wrapping_sub(ref_pts)) as f64 * (tb.0 as f64 / tb.1 as f64);
        let forced = t >= self.n_forced * self.segment;
        if forced {
            self.n_forced += 1.0;
        }
        forced
    }
}

/// A filtered picture, ready for the sync.
#[derive(Debug, Clone)]
struct Filtered {
    width: u32,
    height: u32,
    sar: (i32, i32),
    colour: Colour,
    data: Rc<Vec<u8>>,
}

/// The newest encoded pictures and the file (or AC-3 overlay) they overlay.
struct Store {
    real: Box<dyn ByteSource>,
    frames: VecDeque<(u64, Vec<u8>)>,
    next_offset: u64,
    held: usize,
}

impl Store {
    fn push(&mut self, bytes: Vec<u8>) -> Result<ByteRange> {
        let size =
            u32::try_from(bytes.len()).map_err(|_| Error::Unsupported("an encoded picture that is too large"))?;
        let offset = self.next_offset;
        self.next_offset = offset
            .checked_add(u64::from(size))
            .ok_or(Error::Unsupported("too many encoded bytes"))?;
        self.held += bytes.len();
        self.frames.push_back((offset, bytes));
        while self.held > WINDOW_BYTES && self.frames.len() > 1 {
            if let Some((_, old)) = self.frames.pop_front() {
                self.held -= old.len();
            }
        }
        Ok(ByteRange { offset, size })
    }

    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        if offset < VIRTUAL_BASE {
            return self.real.read_exact_at(offset, buf);
        }
        let gone = || Error::Malformed(Malformed::new(offset, "an encoded picture that is no longer held"));
        let mut done = 0usize;
        let mut at = offset;
        while done < buf.len() {
            let index = self.frames.partition_point(|(start, _)| *start <= at).checked_sub(1);
            let (start, bytes) = index.and_then(|i| self.frames.get(i)).ok_or_else(gone)?;
            let skip = usize::try_from(at - start).map_err(|_| gone())?;
            let available = bytes.get(skip..).ok_or_else(gone)?;
            let take = available.len().min(buf.len() - done);
            if take == 0 {
                return Err(gone());
            }
            let target = buf.get_mut(done..done + take).ok_or_else(gone)?;
            target.copy_from_slice(available.get(..take).ok_or_else(gone)?);
            done += take;
            at += take as u64;
        }
        Ok(())
    }
}

/// The byte source of a run with transcoded video: the input (or the AC-3 overlay), plus the encoded pictures above
/// [`VIRTUAL_BASE`].
pub struct VideoOverlaySource {
    store: Rc<RefCell<Store>>,
    len: u64,
}

impl ByteSource for VideoOverlaySource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.store.borrow_mut().read(offset, buf)
    }
}

/// The output track the encoded stream needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedTrack {
    /// The `avc1` sample entry.
    pub sample_entry: Vec<u8>,
    /// The track's time scale.
    pub timescale: u32,
    /// Width as `tkhd` states it (the picture width times the sample aspect ratio), whole pixels.
    pub width: u16,
    /// The fraction of that width (the low 16 bits of the 16.16 value).
    pub width_fraction: u16,
    /// Height.
    pub height: u16,
}

/// A packet source that decodes, filters and re-encodes one video stream and passes the other streams through, in
/// the muxer's interleaving order.
pub struct VideoTranscodeSource {
    inner: Box<dyn PacketSource>,
    store: Rc<RefCell<Store>>,
    video: usize,
    /// Output order of the streams (probe indexes): the tie-break of equal decode times.
    order: Vec<usize>,
    /// Ticks per second of every input stream's packets, and of the encoded track (the video's entry is replaced
    /// once the encoder is open).
    ticks: Vec<(usize, u64)>,
    in_ticks: u64,
    decoder: Box<dyn PictureDecoder>,
    factory: Option<EncoderFactory>,
    encoder: Option<Box<dyn PictureEncoder>>,
    filters: VideoFilters,
    forced: Option<ForcedKeys>,
    /// The frame rate and the encoder time base (its inverse).
    fr: (i64, i64),
    tb_out: (i64, i64),
    /// The trim's start in the input's ticks (`av_rescale_q` of `trim_start_us`).
    trim_start: Option<i64>,
    /// The output time scale and the ticks of one encoder time-base unit in it.
    timescale: u32,
    unit_ticks: i64,
    /// The size of the decoded pictures, and the scaler (with the output size) when the chain resizes.
    in_size: Option<(u32, u32)>,
    scaler: Option<(Yuv420Scaler, u32, u32)>,
    scale_checked: bool,
    sync: Sync,
    prev: Option<Filtered>,
    got_frame: bool,
    track: Option<EncodedTrack>,
    queue: VecDeque<Packet>,
    /// The latest decode time of an encoded picture (micro-free: as (value, ticks)); `None` before the first.
    video_floor: Option<(i64, u64)>,
    /// The latest decode time read from the input for each passed-through stream.
    other_floor: Option<(i64, u64)>,
    inner_done: bool,
    flushed: bool,
}

/// `a/ta` compared with `b/tb` exactly.
fn cmp_time(a: (i64, u64), b: (i64, u64)) -> std::cmp::Ordering {
    (i128::from(a.0) * i128::from(b.1)).cmp(&(i128::from(b.0) * i128::from(a.1)))
}

fn micros(t: (i64, u64)) -> i128 {
    i128::from(t.0) * 1_000_000 / i128::from(t.1.max(1))
}

/// The `avc1` sample entry `mov_write_video_tag` writes for an encoded H.264 stream in an MP4: the visual sample entry
/// with the encoder tag as compressor name, `avcC` from the extradata (`ff_isom_write_avcc`), `colr` when primaries,
/// transfer and matrix are all specified, `pasp` when the aspect ratio is known, and `btrt` from the coded picture
/// buffer properties (`calculate_mpeg4_bit_rates`; skipped when all three figures are zero).
pub fn avc1_entry(info: &EncoderInfo, width: u16, height: u16, sar: (i32, i32), colour: Colour) -> Result<Vec<u8>> {
    let avcc = avcc_from_annexb(&info.extradata)?;
    let boxed = |name: &[u8; 4], payload: &[u8]| -> Result<Vec<u8>> {
        let size = u32::try_from(payload.len() + 8).map_err(|_| Error::Unsupported("a box that is too large"))?;
        let mut out = size.to_be_bytes().to_vec();
        out.extend_from_slice(name);
        out.extend_from_slice(payload);
        Ok(out)
    };
    let mut payload = vec![0u8; 6];
    payload.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    payload.extend_from_slice(&[0; 16]); // version, revision, vendor, quality (zero in MP4 mode)
    payload.extend_from_slice(&width.to_be_bytes());
    payload.extend_from_slice(&height.to_be_bytes());
    payload.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // 72 dpi
    payload.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    payload.extend_from_slice(&[0; 4]); // data size
    payload.extend_from_slice(&1u16.to_be_bytes()); // frame count
    // `find_compressor`: the encoder tag as a Pascal string of at most 31 bytes, zero-padded to 32.
    let tag = info.encoder_tag.as_bytes();
    let tag = tag.get(..tag.len().min(31)).unwrap_or_default();
    let mut name = [0u8; 32];
    name[0] = u8::try_from(tag.len()).unwrap_or(31);
    if let Some(dst) = name.get_mut(1..=tag.len()) {
        dst.copy_from_slice(tag);
    }
    payload.extend_from_slice(&name);
    payload.extend_from_slice(&0x0018u16.to_be_bytes()); // depth
    payload.extend_from_slice(&0xFFFFu16.to_be_bytes()); // pre_defined = -1
    payload.extend_from_slice(&boxed(b"avcC", &avcc)?);
    if sar.0 != 0 && sar.1 != 0 {
        let (h, v) = (
            u32::try_from(sar.0).map_err(|_| Error::Unsupported("a negative aspect ratio"))?,
            u32::try_from(sar.1).map_err(|_| Error::Unsupported("a negative aspect ratio"))?,
        );
        payload.extend_from_slice(&boxed(b"pasp", &[h.to_be_bytes(), v.to_be_bytes()].concat())?);
    }
    let (buffer, max_rate, avg_rate) = info.cpb;
    // No sample is known yet in a fragmented file: the average comes from the properties, else the stream's rate,
    // else the maximum; a zero average in the properties marks the stream as variable-rate.
    let mut avg = if avg_rate != 0 {
        avg_rate
    } else if info.bit_rate != 0 {
        info.bit_rate
    } else {
        max_rate
    };
    let mut max = info.bit_rate.max(avg);
    if avg_rate == 0 {
        avg = 0;
    }
    max = max.max(max_rate);
    let buffer = buffer / 8;
    if max != 0 || avg != 0 || buffer != 0 {
        let field = |v: i64| u32::try_from(v).map_err(|_| Error::Unsupported("a bit rate that does not fit"));
        let mut btrt = Vec::with_capacity(12);
        for v in [buffer, max, avg] {
            btrt.extend_from_slice(&field(v)?.to_be_bytes());
        }
        payload.extend_from_slice(&boxed(b"btrt", &btrt)?);
    }
    let entry = boxed(b"avc1", &payload)?;
    let specified = colour.primaries != UNSPECIFIED && colour.trc != UNSPECIFIED && colour.space != UNSPECIFIED;
    let as_u16 = |v: i32| u16::try_from(v).map_err(|_| Error::Unsupported("a colour value out of range"));
    let colour = if specified {
        Some((
            as_u16(colour.primaries)?,
            as_u16(colour.trc)?,
            as_u16(colour.space)?,
            colour.range == RANGE_JPEG,
        ))
    } else {
        None
    };
    Ok(with_video_boxes(
        &entry,
        VideoEntryMeta {
            h264: true,
            progressive: true,
            colour,
        },
    ))
}

impl VideoTranscodeSource {
    /// Opens the transcoding of `params.stream`. `real` is a second reader of the input (the one the packets point
    /// into, or the AC-3 overlay), `ticks` the time scale of each mapped stream's packets, `order` the probe indexes in
    /// output order. Pictures are decoded and encoded until the encoder is open, so [`track`](Self::track) is known when
    /// this returns.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for anything the engine does not reproduce; the source's errors while it is read.
    pub fn open(
        inner: Box<dyn PacketSource>,
        real: Box<dyn ByteSource>,
        ticks: Vec<(usize, u64)>,
        order: Vec<usize>,
        params: VideoParams,
        decoder: Box<dyn PictureDecoder>,
        factory: EncoderFactory,
    ) -> Result<(Self, VideoOverlaySource)> {
        let in_ticks = ticks
            .iter()
            .find(|(s, _)| *s == params.stream)
            .map(|(_, t)| *t)
            .filter(|t| *t > 0)
            .ok_or(Error::Unsupported("no time scale for the video stream"))?;
        let (num, den) = params.frame_rate;
        if num == 0 || den == 0 {
            return Err(Error::Unsupported("a stream without a frame rate"));
        }
        let fr = (i64::from(num), i64::from(den));
        // `choose_out_timebase`: the inverse of the frame rate; the muxer stream's time base is that, reduced.
        let reduced = reduce(u64::from(den), u64::from(num), i32::MAX as u64);
        let tb_out = (
            i64::try_from(reduced.num).map_err(|_| Error::Unsupported("a frame rate out of range"))?,
            i64::try_from(reduced.den).map_err(|_| Error::Unsupported("a frame rate out of range"))?,
        );
        let den_u32 = u32::try_from(tb_out.1).map_err(|_| Error::Unsupported("a frame rate out of range"))?;
        let timescale = mux_timescale(den_u32).ok_or(Error::Unsupported("a time base the muxer cannot hold"))?;
        let unit_ticks = i64::from(timescale / den_u32)
            .checked_mul(tb_out.0)
            .ok_or(Error::Unsupported("a frame rate out of range"))?;
        let trim_start = match params.trim_start_us {
            Some(us) => Some(
                rescale_q(
                    us,
                    (1, 1_000_000),
                    (
                        1,
                        i64::try_from(in_ticks).map_err(|_| Error::Unsupported("a time scale out of range"))?,
                    ),
                )
                .ok_or(Error::Unsupported("a seek point out of range"))?,
            ),
            None => None,
        };
        let len = real.len();
        let store = Rc::new(RefCell::new(Store {
            real,
            frames: VecDeque::new(),
            next_offset: VIRTUAL_BASE,
            held: 0,
        }));
        let mut source = Self {
            inner,
            store: Rc::clone(&store),
            video: params.stream,
            order,
            ticks,
            in_ticks,
            decoder,
            factory: Some(factory),
            encoder: None,
            filters: params.filters,
            forced: params.force_key_frames.map(|segment| ForcedKeys {
                segment,
                ref_pts: None,
                n_forced: 0.0,
            }),
            fr,
            tb_out,
            trim_start,
            timescale,
            unit_ticks,
            in_size: None,
            scaler: None,
            scale_checked: false,
            sync: Sync {
                vscfr: params.vscfr,
                ..Sync::default()
            },
            prev: None,
            got_frame: false,
            track: None,
            queue: VecDeque::new(),
            video_floor: None,
            other_floor: None,
            inner_done: false,
            flushed: false,
        };
        while source.track.is_none() && !source.flushed {
            source.step()?;
        }
        if source.track.is_none() {
            return Err(Error::Unsupported("no video picture to encode"));
        }
        Ok((source, VideoOverlaySource { store, len }))
    }

    /// The encoded track: sample entry, time scale and size.
    pub fn track(&self) -> Option<&EncodedTrack> {
        self.track.as_ref()
    }

    fn ticks_of(&self, stream: usize) -> u64 {
        if stream == self.video {
            return u64::from(self.timescale);
        }
        self.ticks
            .iter()
            .find(|(s, _)| *s == stream)
            .map_or(1_000_000, |(_, t)| *t)
    }

    fn rank(&self, stream: usize) -> usize {
        self.order.iter().position(|s| *s == stream).unwrap_or(usize::MAX)
    }

    /// Inserts a packet in decode-time order, after the packets with an earlier time or an equal time of a stream that
    /// comes first.
    fn enqueue(&mut self, packet: Packet) -> Result<()> {
        if self.queue.len() >= MAX_QUEUED_PACKETS {
            return Err(Error::Unsupported("too many packets wait to be interleaved"));
        }
        let at = (packet.dts, self.ticks_of(packet.stream));
        let rank = self.rank(packet.stream);
        let position = self
            .queue
            .iter()
            .rposition(|p| {
                let other = (p.dts, self.ticks_of(p.stream));
                match cmp_time(other, at) {
                    std::cmp::Ordering::Less => true,
                    std::cmp::Ordering::Equal => self.rank(p.stream) <= rank,
                    std::cmp::Ordering::Greater => false,
                }
            })
            .map_or(0, |i| i + 1);
        self.queue.insert(position, packet);
        Ok(())
    }

    /// Reads and handles one input packet (or, at the end, drains the decoder, the sync and the encoder).
    fn step(&mut self) -> Result<()> {
        if self.inner_done {
            if !self.flushed {
                self.flush()?;
            }
            return Ok(());
        }
        let Some(packet) = self.inner.next_packet()? else {
            self.inner_done = true;
            return self.flush();
        };
        if packet.stream != self.video {
            let at = (packet.dts, self.ticks_of(packet.stream));
            if self.other_floor.is_none_or(|f| cmp_time(at, f).is_gt()) {
                self.other_floor = Some(at);
            }
            return self.enqueue(packet);
        }
        let size = usize::try_from(packet.data.size).map_err(|_| Error::Unsupported("a packet that is too large"))?;
        let mut bytes = vec![0u8; size];
        self.store.borrow_mut().read(packet.data.offset, &mut bytes)?;
        let pictures = self.decoder.decode(
            &bytes,
            packet.pts,
            packet.dts,
            i64::from(packet.duration),
            packet.keyframe,
        )?;
        for picture in pictures {
            self.picture(picture)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.flushed {
            return Ok(());
        }
        for picture in self.decoder.finish()? {
            self.picture(picture)?;
        }
        if self.got_frame {
            self.output(None)?;
        }
        if self.encoder.is_some() {
            while let Some(packet) = self.encoder.as_mut().map(|e| e.encode(None)).transpose()?.flatten() {
                self.push_encoded(packet)?;
            }
        }
        self.flushed = true;
        Ok(())
    }

    /// One decoded picture through the decoder's timing, the filters and the sync.
    fn picture(&mut self, picture: DecodedPicture) -> Result<()> {
        let DecodedPicture {
            width,
            height,
            sar,
            pts,
            duration,
            colour,
            data,
        } = picture;
        if *self.in_size.get_or_insert((width, height)) != (width, height) {
            return Err(Error::Unsupported("a picture size that changes"));
        }
        if yuv420_frame_len(width, height) != Some(data.len()) {
            return Err(Error::Unsupported("a picture that is not packed 4:2:0"));
        }
        // `video_frame_process`: the best-effort timestamp; extrapolating a missing one is not reproduced.
        let pts = pts.ok_or(Error::Unsupported("a picture without a timestamp"))?;
        // `trim` (`trim_filter_frame`): a picture before the seek point is dropped, each on its own time.
        if self.trim_start.is_some_and(|start| pts < start) {
            return Ok(());
        }
        // `setparams`.
        let mut colour = colour;
        if let Some(set) = self.filters.setparams {
            colour.range = set.range.unwrap_or(colour.range);
            colour.primaries = set.primaries.unwrap_or(colour.primaries);
            colour.trc = set.trc.unwrap_or(colour.trc);
            colour.space = set.space.unwrap_or(colour.space);
        }
        // `scale`: the size is evaluated once, from the first picture (the filter graph is configured then).
        if !self.scale_checked
            && let Some(scale) = &self.filters.scale
        {
            self.scale_checked = true;
            let (w, h) = scale
                .dimensions(width, height, Some(sar))
                .map_err(|e| Error::Unsupported(e.0))?;
            if (w, h) != (width, height) {
                let scaler = Yuv420Scaler::new(width, height, w, h)
                    .map_err(|_| Error::Unsupported("a resize the scaler does not do"))?;
                self.scaler = Some((scaler, w, h));
            }
        }
        let (out_w, out_h, out_sar, data) = match self.scaler.as_mut() {
            Some((scaler, w, h)) => {
                let (w, h) = (*w, *h);
                let len = yuv420_frame_len(w, h).ok_or(Error::Unsupported("a picture that is too large"))?;
                let mut out = vec![0u8; len];
                scaler
                    .scale(&data, &mut out)
                    .map_err(|_| Error::Unsupported("the scaler failed"))?;
                // `scale_frame`: the input chroma location is the filter's (unspecified) and the output keeps it.
                colour.chroma_location = CHROMA_UNSPECIFIED;
                let sar = if sar.0 == 0 {
                    sar
                } else {
                    let num = i64::from(sar.0) * i64::from(h) * i64::from(width);
                    let den = i64::from(sar.1) * i64::from(w) * i64::from(height);
                    let (Ok(num), Ok(den)) = (u64::try_from(num), u64::try_from(den)) else {
                        return Err(Error::Unsupported("a negative aspect ratio"));
                    };
                    let r = reduce(num, den, i32::MAX as u64);
                    (
                        i32::try_from(r.num).map_err(|_| Error::Unsupported("an aspect ratio out of range"))?,
                        i32::try_from(r.den).map_err(|_| Error::Unsupported("an aspect ratio out of range"))?,
                    )
                };
                (w, h, sar, out)
            }
            None => (width, height, sar, data),
        };
        let filter_tb = (
            1,
            i64::try_from(self.in_ticks).map_err(|_| Error::Unsupported("a time scale out of range"))?,
        );
        // The buffer sink gives a frame without a duration one frame period.
        let duration = if duration == 0 {
            rescale_q(1, (self.fr.1, self.fr.0), filter_tb).ok_or(Error::Unsupported("a duration out of range"))?
        } else {
            duration
        };
        let filtered = Filtered {
            width: out_w,
            height: out_h,
            sar: out_sar,
            colour,
            data: Rc::new(data),
        };
        let duration_out =
            duration as f64 * (filter_tb.0 as f64 / filter_tb.1 as f64) / (self.tb_out.0 as f64 / self.tb_out.1 as f64);
        let (sync_ipts, _) =
            adjust_pts(pts, filter_tb, self.tb_out).ok_or(Error::Unsupported("a timestamp out of range"))?;
        self.output(Some((filtered, sync_ipts, duration_out)))
    }

    /// `fg_output_frame`: the sync, then each copy to the encoder.
    fn output(&mut self, frame: Option<(Filtered, f64, f64)>) -> Result<()> {
        let (nb_frames, nb_frames_prev) = self.sync.process(frame.as_ref().map(|(_, ipts, d)| (*ipts, *d)));
        if nb_frames > MAX_DUPLICATES {
            return Err(Error::Unsupported("a gap that duplicates too many pictures"));
        }
        let current = frame.map(|(f, _, _)| f);
        for i in 0..nb_frames {
            let source = if i < nb_frames_prev && self.prev.is_some() {
                self.prev.clone()
            } else {
                current.clone()
            };
            let Some(picture) = source else { break };
            let pts = self.sync.next_pts;
            self.encode_picture(&picture, pts)?;
            self.got_frame = true;
            self.sync.frame_number += 1;
            self.sync.next_pts = self
                .sync
                .next_pts
                .checked_add(1)
                .ok_or(Error::Unsupported("a timestamp out of range"))?;
        }
        if let Some(current) = current {
            self.prev = Some(current);
        }
        Ok(())
    }

    fn encode_picture(&mut self, picture: &Filtered, pts: i64) -> Result<()> {
        if self.encoder.is_none() {
            self.open_encoder(picture)?;
        }
        let key = match self.forced.as_mut() {
            Some(forced) => forced.apply(pts, self.tb_out),
            None => false,
        };
        let w = usize::try_from(picture.width).map_err(|_| Error::Unsupported("a width out of range"))?;
        let h = usize::try_from(picture.height).map_err(|_| Error::Unsupported("a height out of range"))?;
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let bad = || Error::Unsupported("a picture that is not packed 4:2:0");
        let (y, rest) = picture.data.split_at_checked(w * h).ok_or_else(bad)?;
        let (u, v) = rest.split_at_checked(cw * ch).ok_or_else(bad)?;
        let frame = RawFrame {
            planes: [y, u, v],
            strides: [w, cw, cw],
            pts,
            key,
        };
        let packet = self
            .encoder
            .as_mut()
            .ok_or(Error::Unsupported("no encoder"))?
            .encode(Some(&frame))?;
        if let Some(packet) = packet {
            self.push_encoded(packet)?;
        }
        Ok(())
    }

    fn open_encoder(&mut self, picture: &Filtered) -> Result<()> {
        let factory = self
            .factory
            .take()
            .ok_or(Error::Unsupported("the encoder was already opened"))?;
        let as_i32 = |v: i64| i32::try_from(v).map_err(|_| Error::Unsupported("a rate out of range"));
        let setup = EncoderSetup {
            width: picture.width,
            height: picture.height,
            sar: picture.sar,
            time_base: (as_i32(self.tb_out.0)?, as_i32(self.tb_out.1)?),
            framerate: (as_i32(self.fr.0)?, as_i32(self.fr.1)?),
            colour: picture.colour,
        };
        let encoder = factory(&setup)?;
        let info = encoder.info();
        let height = u16::try_from(picture.height).map_err(|_| Error::Unsupported("a height out of range"))?;
        // `mov_write_tkhd_tag`: the width times the stream's aspect ratio, in 16.16; this engine writes whole pixels.
        let width = if picture.sar.0 > 0 && picture.sar.1 > 0 {
            let w1616 = rescale_q(
                i64::from(picture.sar.0),
                (i64::from(picture.width) * 0x10000, 1),
                (i64::from(picture.sar.1), 1),
            )
            .ok_or(Error::Unsupported("a width out of range"))?;
            // `!track_width_1616 || track_width_1616 > UINT32_MAX` falls back to the picture width.
            match u32::try_from(w1616) {
                Ok(w) if w != 0 => w,
                _ => picture
                    .width
                    .checked_mul(0x10000)
                    .ok_or(Error::Unsupported("a width out of range"))?,
            }
        } else {
            picture
                .width
                .checked_mul(0x10000)
                .ok_or(Error::Unsupported("a width out of range"))?
        };
        let (width, width_fraction) = (
            u16::try_from(width >> 16).map_err(|_| Error::Unsupported("a width out of range"))?,
            (width & 0xFFFF) as u16, // the low 16 bits: fits
        );
        let coded_width = u16::try_from(picture.width).map_err(|_| Error::Unsupported("a width out of range"))?;
        let sample_entry = avc1_entry(&info, coded_width, height, picture.sar, picture.colour)?;
        self.track = Some(EncodedTrack {
            sample_entry,
            timescale: self.timescale,
            width,
            width_fraction,
            height,
        });
        self.encoder = Some(encoder);
        Ok(())
    }

    fn push_encoded(&mut self, packet: EncodedPacket) -> Result<()> {
        let overflow = || Error::Unsupported("a timestamp out of range");
        let data = to_length_prefixed(&packet.data)?;
        let range = self.store.borrow_mut().push(data)?;
        let dts = packet.dts.checked_mul(self.unit_ticks).ok_or_else(overflow)?;
        let pts = packet.pts.checked_mul(self.unit_ticks).ok_or_else(overflow)?;
        let at = (dts, u64::from(self.timescale));
        self.video_floor = Some(at);
        self.enqueue(Packet {
            stream: self.video,
            dts,
            pts: Some(pts),
            duration: u32::try_from(self.unit_ticks).map_err(|_| overflow())?,
            keyframe: packet.key,
            data: range,
        })
    }

    /// The head of the queue may go: no later packet of any stream can come before it, or it is older than the
    /// newest by more than `max_interleave_delta`.
    fn head_ready(&self) -> bool {
        let Some(head) = self.queue.front() else {
            return false;
        };
        if self.flushed {
            return true;
        }
        let at = (head.dts, self.ticks_of(head.stream));
        let below = |floor: Option<(i64, u64)>| floor.is_some_and(|f| cmp_time(at, f).is_le());
        if below(self.video_floor) && below(self.other_floor) {
            return true;
        }
        self.queue
            .back()
            .is_some_and(|last| micros((last.dts, self.ticks_of(last.stream))) - micros(at) > MAX_INTERLEAVE_US)
    }
}

impl PacketSource for VideoTranscodeSource {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            if self.head_ready() {
                return Ok(self.queue.pop_front());
            }
            if self.flushed {
                return Ok(None);
            }
            self.step()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guess_frame_rate_prefers_the_real_rate_and_refuses_wide_disagreement() {
        assert_eq!(guess_frame_rate(Some((25, 1)), Some((25, 1))), Some((25, 1)));
        assert_eq!(
            guess_frame_rate(Some((24000, 1001)), Some((24000, 1001))),
            Some((24000, 1001))
        );
        assert_eq!(
            guess_frame_rate(Some((240, 1)), Some((25, 1))),
            Some((25, 1)),
            "r above 210, avg below 70"
        );
        assert_eq!(
            guess_frame_rate(Some((50, 1)), Some((25, 1))),
            None,
            "a field rate case"
        );
        assert_eq!(guess_frame_rate(None, Some((25, 1))), None);
        assert_eq!(guess_frame_rate(Some((0, 1)), Some((25, 1))), None);
    }

    #[test]
    fn mux_timescale_doubles_up_to_ten_thousand() {
        assert_eq!(mux_timescale(25), Some(12800));
        assert_eq!(mux_timescale(30), Some(15360));
        assert_eq!(mux_timescale(24000), Some(24000));
        assert_eq!(mux_timescale(30000), Some(30000));
        assert_eq!(mux_timescale(0), None);
    }

    #[test]
    fn adjust_pts_matches_ffmpegs_rounding_and_nudge() {
        // 40 ms ticks at 1/1000 into 1/25: exact.
        assert_eq!(adjust_pts(80, (1, 1000), (1, 25)), Some((2.0, 2)));
        // 33 ms into 1/30: 0.99 frames, nudged away from the midpoint upward.
        let (f, i) = adjust_pts(33, (1, 1000), (1, 30)).expect("in range");
        assert_eq!(i, 1);
        assert!(f > 0.99 && f < 0.9901, "{f}");
        // 1001/24000 from 1/16000 (Matroska's doubled millisecond).
        assert_eq!(adjust_pts(667 * 16, (1, 16000), (1001, 24000)).map(|x| x.1), Some(16));
    }

    #[test]
    fn sync_vscfr_starts_at_the_first_frame_and_fills_gaps() {
        let mut s = Sync {
            vscfr: true,
            ..Sync::default()
        };
        // First frame at 10 output units: no leading duplicates, the grid starts there.
        assert_eq!(s.process(Some((10.0, 1.0))), (1, 0));
        assert_eq!(s.next_pts, 10);
        s.next_pts += 1;
        s.frame_number += 1;
        // Next frame two units late: one more copy of the previous one, then this one twice (delta 3, delta0 2).
        assert_eq!(s.process(Some((13.0, 1.0))), (3, 1));
        s.next_pts += 3;
        s.frame_number += 3;
        // A frame that comes early by more than 1.1 is dropped.
        assert_eq!(s.process(Some((11.0, 1.0))), (0, 0));
        assert_eq!(s.process(None), (0, 0));
    }

    #[test]
    fn sync_cfr_fills_from_zero() {
        let mut s = Sync::default();
        // VSYNC_CFR: a first frame at 2.4 units goes out three times, at 0, 1 and 2 (delta 3.4 rounds to 3; without a previous frame the copies are of this one).
        assert_eq!(s.process(Some((2.4, 1.0))), (3, 2));
        assert_eq!(s.next_pts, 0);
    }

    #[test]
    fn forced_keys_follow_gte_t_n_forced_times_segment() {
        let mut k = ForcedKeys {
            segment: 3.0,
            ref_pts: None,
            n_forced: 0.0,
        };
        let keys: Vec<i64> = (0..200).filter(|&pts| k.apply(pts + 5, (1, 25))).collect();
        assert_eq!(keys, vec![0, 75, 150]);
    }

    #[test]
    fn cmp_time_and_micros_are_exact() {
        assert!(cmp_time((512, 12800), (1920, 48000)).is_eq());
        assert!(cmp_time((-1024, 12800), (0, 48000)).is_lt());
        assert_eq!(micros((12800, 12800)), 1_000_000);
    }

    #[test]
    fn avc1_entry_writes_the_muxers_boxes() {
        let info = EncoderInfo {
            extradata: [
                &[0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1f, 0xac, 0xd9, 0x40][..],
                &[0, 0, 0, 1, 0x68, 0xeb, 0xe3, 0xcb][..],
            ]
            .concat(),
            cpb: (4_000_000, 2_000_000, 0),
            bit_rate: 0,
            encoder_tag: "Lavc62.28.103 libx264".to_owned(),
        };
        let colour = Colour {
            range: 1,
            primaries: 1,
            trc: 1,
            space: 1,
            chroma_location: 1,
        };
        let entry = avc1_entry(&info, 640, 360, (1, 1), colour).expect("entry");
        assert_eq!(entry.get(4..8), Some(b"avc1".as_slice()));
        assert_eq!(entry.get(32..36), Some([0x02, 0x80, 0x01, 0x68].as_slice()));
        assert_eq!(entry.get(50..72), Some(b"\x15Lavc62.28.103 libx264".as_slice()));
        let tail = entry.get(86..).expect("children");
        let names: Vec<&[u8]> = {
            let mut at = 0;
            let mut out = Vec::new();
            while let Some(size) = tail.get(at..at + 4) {
                let size = u32::from_be_bytes(size.try_into().expect("4")) as usize;
                out.push(tail.get(at + 4..at + 8).expect("name"));
                at += size;
            }
            out
        };
        assert_eq!(names, vec![b"avcC".as_slice(), b"colr", b"pasp", b"btrt"]);
        assert!(entry.ends_with(&[0x00, 0x07, 0xa1, 0x20, 0x00, 0x1e, 0x84, 0x80, 0, 0, 0, 0]));
        let crf = EncoderInfo { cpb: (0, 0, 0), ..info };
        let entry = avc1_entry(&crf, 640, 360, (0, 1), colour).expect("entry");
        assert!(!entry.windows(4).any(|w| w == b"btrt" || w == b"pasp"));
    }
}
