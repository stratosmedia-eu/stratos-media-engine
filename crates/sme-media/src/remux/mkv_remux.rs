// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005-2012 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2003 Thomas Raivio
// Copyright (c) 2004 Gildas Bazin <gbazin at videolan dot org>
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: rescale timestamps and write the video compressor name.
// Derived from: ffmpeg/libavutil/mathematics.c @ 1041abdc962f
// Copyright (c) 2003-2008 The FFmpeg Project
// Derived from: ffmpeg/libavformat/movenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/matroskadec.c @ 1041abdc962f

//! Matroska/WebM input for the HLS remux: the packets of [`MatroskaPacketSource`] turned into what the fMP4
//! writer needs, as the reference muxer does for the same file.
//!
//! - **Time scale of a track:** audio keeps its sample rate; video starts from the Matroska tick (1 ms by default) and
//!   doubles until it is at least 10000 (`1000 → 16000`), the `movenc.c` rule for a stream whose time base is below that.
//! - **Timestamps:** Matroska stores presentation times only. For H.264 with a stated reorder depth `d` (the SPS' VUI
//!   `num_reorder_frames`) the decode time is the smallest of the last `d + 1` presentation times of the stream in decode
//!   order, seeded with `pts₀ + (i − d − 1) × duration`, in Matroska ticks; both are then rescaled (nearest) to the track's
//!   time scale. Without a stated depth the depth is the one the decoder settles on while the stream is probed
//!   ([`guessed_depth`]), served only where that is certain from the presentation times.
//! - **Audio timestamps** are sample-accurate: `fftools/ffmpeg_mux.c` rescales a copied audio stream with `av_rescale_delta`
//!   (ported below), which keeps a running sample count while the next block's millisecond time stays within rounding of
//!   it, so the 1 ms ticks of Matroska do not show as jitter in the output. A packet without a duration gets
//!   `floor(1024 samples in ticks)` as the demuxer sets it, rescaled to samples.
//! - **Sample entries:** `avc1` with the file's `avcC` and a `pasp`, `mp4a` with an `esds` for AAC, as `movenc.c` writes
//!   them for a stream without a bit rate.
//! - **HEVC** (`V_MPEGH/ISO/HEVC`): an `hev1` entry with the file's `hvcC` (the CLI renames it for `-tag:v hvc1`);
//!   the reorder depth is the SPS' `sps_max_num_reorder_pics`.
//! - Gate: H.264 or HEVC video and AAC-LC audio, square pixels; everything else is [`Error::Unsupported`] (the CLI then falls back).

use super::mkv_source::{MatroskaPacketSource, MatroskaPacketStream};
use super::mp4_source::COMPRESSOR_NAME;
use super::session::{Packet, PacketSource};
use crate::fmp4::init::{Handler, TrackInit};
use crate::limits::MAX_PROBE_MEMORY_PER_FILE;
use crate::malformed::{Error, Malformed, Result};
use crate::matroska::packet_payloads::MatroskaPayloads;
use crate::matroska::probe::{MatroskaProbe, MatroskaTrack, probe_detailed};
use crate::probe::{StreamInfo, StreamKind};
use crate::source::ByteSource;

/// `movenc.c` raises a video time scale below this by doubling it.
const MIN_VIDEO_TIMESCALE: u64 = 10_000;
/// The most reorder frames the reference tracks (`MAX_REORDER_DELAY`).
const MAX_REORDER_DELAY: usize = 16;
/// `H264_MAX_DPB_FRAMES`: the presentation times the decoder keeps to guess the reorder depth (`last_pocs`).
const GUESS_WINDOW: usize = 16;
/// Pictures the stream analysis decodes at least before it stops guessing the depth: `has_decode_delay_been_guessed`
/// (`demux.c`) waits for 7 decoded frames while the depth is below 3, and longer for more.
const GUESS_MIN_PICTURES: usize = 7;
/// Video pictures from the start of the file a guessed depth looks at: more than the stream analysis can decode.
/// `has_decode_delay_been_guessed` (demux.c:771-776) stops the decoding after at most 20 output pictures and the decoder
/// holds at most 16 more (`H264_MAX_DPB_FRAMES`), so reordering after these pictures cannot change the depth it settles
/// on; the muxer's decode-time repair handles it like any other picture ([`Timeline::push`]).
const GUESS_READ_PICTURES: usize = 64;
/// Bytes of the mapped streams' packets, from the start of the file, whose MP3 frames must all have the first one's bit
/// rate. The stream analysis stops once `read_size`, the bytes of every track's packets it read, reaches
/// `-probesize` (5,000,000 by default, demux.c:2790); the bit rate the muxer writes is the MP3 parser's running mean over
/// the frames it saw by then (`mpegaudio_parser.c`, copied into the stream's parameters when the analysis ends). Twice
/// that limit, counted over the two mapped streams only, covers every frame the analysis can have parsed.
const MP3_ANALYSIS_BYTES: u64 = 10_000_000;
/// Samples in one AAC-LC frame.
/// Samples (48 kHz) the reference writes for an Opus packet without `BlockDuration`: 20 ms.
const OPUS_MEASURED_SAMPLES: u32 = 960;
const AAC_FRAME_SAMPLES: u32 = 1024;

/// Packets of the mapped video and audio streams in the reference's output timeline.
#[derive(Debug)]
pub struct MatroskaRemux {
    packets: Vec<Packet>,
    next: usize,
}

impl PacketSource for MatroskaRemux {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let packet = self.packets.get(self.next).copied();
        self.next += usize::from(packet.is_some());
        Ok(packet)
    }
}

/// `value × from_ns × timescale / 1e9`, rounded to nearest (half away from zero), `None` on overflow.
fn rescale(value: i64, from_ns: u64, timescale: u64) -> Option<i64> {
    let numerator = i128::from(value)
        .checked_mul(i128::from(from_ns))?
        .checked_mul(i128::from(timescale))?;
    let half = 500_000_000i128;
    let adjusted = if numerator >= 0 {
        numerator + half
    } else {
        numerator - half
    };
    i64::try_from(adjusted / 1_000_000_000).ok()
}

/// Floor division.
fn div_floor(a: i128, b: i128) -> i128 {
    a.div_euclid(b)
}

/// Ceiling division.
fn div_ceil(a: i128, b: i128) -> i128 {
    -((-a).div_euclid(b))
}

/// `av_rescale_delta(in_tb, ts, 1/rate, duration, last, 1/rate)` for a time base of `tick_ns` nanoseconds per tick
/// (`libavutil/mathematics.c`): `ts` in ticks to samples, keeping `last` (the sample count the previous packet ended
/// at, `None` before the first) while it lies within the rounding interval of `ts`.
pub(crate) fn rescale_delta(ts: i64, tick_ns: u64, rate: u64, duration: i64, last: &mut Option<i64>) -> Option<i64> {
    let ns = i128::from(tick_ns);
    let rate = i128::from(rate);
    let unit = 1_000_000_000i128;
    // A time base at least as fine as the sample period takes the simple path.
    let coarse = ns * rate > unit;
    let simple = |last: &mut Option<i64>| {
        let samples = rescale(ts, tick_ns, u64::try_from(rate).ok()?)?;
        *last = Some(samples.checked_add(duration)?);
        Some(samples)
    };
    let (Some(previous), true) = (*last, coarse && duration != 0) else {
        return simple(last);
    };
    let two = 2 * i128::from(ts);
    let a = div_floor(div_floor((two - 1) * ns * rate, unit), 2);
    let b = div_floor(div_ceil((two + 1) * ns * rate, unit) + 1, 2);
    let previous = i128::from(previous);
    if previous < 2 * a - b || previous > 2 * b - a {
        return simple(last);
    }
    let this = previous.clamp(a, b);
    *last = Some(i64::try_from(this + i128::from(duration)).ok()?);
    i64::try_from(this).ok()
}

fn video_timescale(tick_ns: u64) -> u64 {
    // The time base is 1/(1e9 / tick_ns) s; its denominator is the starting point.
    let mut scale = (1_000_000_000 / tick_ns.max(1)).max(1);
    while scale < MIN_VIDEO_TIMESCALE {
        scale *= 2;
    }
    scale
}

/// How the reference gives a decode time to the first pictures. The demuxer reorders presentation times with a
/// window of `delay + 1` and states no decode time for the first `delay` pictures (`N/A`); `ffmpeg_demux.c` then estimates
/// them: the first at `−delay / avg_frame_rate` microseconds (truncated) plus the first packet's presentation time, each
/// next one a packet duration (in microseconds) later, all rescaled to the file's tick and rounded to nearest. For whole-millisecond periods that is
/// `−delay × period`; for 24/1.001 or 30 fps it gives −42, −83 and −34, −67 as measured. Every later picture has the
/// window's smallest presentation time.
#[derive(Debug, Clone, Copy)]
struct Estimate {
    /// The start in microseconds.
    start_us: i64,
    /// A packet's duration in microseconds.
    step_us: i64,
    /// Nanoseconds per tick of the file.
    tick_ns: u64,
}

/// The start of the estimate, `−delay × AV_TIME_BASE / av_q2d(avg_frame_rate)` in microseconds, truncated to an integer.
fn estimate_start_us(delay: usize, average_num: u64, average_den: u64) -> i64 {
    (-(delay as f64) * 1_000_000.0 / (average_num as f64 / average_den as f64)) as i64
}

/// The step of the estimate: the duration, in microseconds, of the first video packet that has one (a packet without a
/// duration would give a step of 0 and every estimated decode time the same value).
fn estimate_step_us(durations: impl IntoIterator<Item = u32>, tick_ns: u64) -> Result<i64> {
    let ticks = durations.into_iter().find(|&d| d != 0).map_or(0, i64::from);
    i64::try_from(tick_ns)
        .ok()
        .and_then(|ns| ticks.checked_mul(ns))
        .map(|ns| ns / 1000)
        .ok_or(Error::Unsupported("a timestamp that does not fit"))
}

/// The decode times of the video packets with presentation times `pts` in decode order: the window's smallest
/// presentation time, the estimate while the window still holds `None` ([`VideoDts`] one packet at a time).
#[cfg(test)]
fn video_dts(pts: &[i64], delay: usize, estimate: &Estimate) -> Result<Vec<i64>> {
    let mut dts = VideoDts::new(delay, *estimate);
    pts.iter().map(|&p| dts.next(p)).collect()
}

/// The reorder depth FFmpeg's H.264 decoder settles on for a stream whose SPS does not state it, from the
/// presentation times of the video packets in decode order. `h264_select_output_frame` (`h264_slice.c`) keeps the 16
/// largest picture order counts seen and raises `has_b_frames` to the number of them above the current picture; the
/// stream analysis copies the value it has when it stops decoding (after at least [`GUESS_MIN_PICTURES`] pictures, or
/// as soon as it reaches the depth the decoder derives from the level, `limit`). Presentation order is picture order
/// within each IDR period and later periods come later, so counting presentation times gives the same numbers.
///
/// Served only where that answer is certain: the deepest reordering of the first [`GUESS_READ_PICTURES`] pictures (as far
/// as the analysis can decode; `pts` may hold more, which are not looked at) must already show in its first
/// [`GUESS_MIN_PICTURES`] pictures (deeper reordering in between may or may not be seen by the decoder), must be at
/// least 1 (with none the decoder may still choose 1 for a B slice or a gap in the picture order counts, which the
/// presentation times do not show) and must not exceed `limit` (the analysis would stop at `limit`).
fn guessed_depth(pts: &[i64], limit: Option<u32>) -> Result<usize> {
    // `last_pocs`, ascending: the largest presentation times seen so far.
    let mut largest: Vec<i64> = Vec::with_capacity(GUESS_WINDOW);
    let (mut deepest, mut early) = (0usize, 0usize);
    for (index, &p) in pts.iter().take(GUESS_READ_PICTURES).enumerate() {
        let above = largest.len() - largest.partition_point(|&q| q <= p);
        if above >= GUESS_WINDOW {
            // The decoder's "Invalid POC" reset: its guess no longer follows the presentation times.
            return Err(Error::Unsupported(
                "an H.264 stream reordered deeper than the decoder tracks",
            ));
        }
        let at = largest.partition_point(|&q| q < p);
        largest.insert(at, p);
        if largest.len() > GUESS_WINDOW {
            largest.remove(0);
        }
        deepest = deepest.max(above);
        if index < GUESS_MIN_PICTURES {
            early = early.max(above);
        }
    }
    let within_limit = limit.is_none_or(|limit| usize::try_from(limit).is_ok_and(|limit| deepest <= limit));
    if deepest == 0 || early != deepest || !within_limit {
        return Err(Error::Unsupported(
            "an H.264 stream that does not state its reorder depth and whose guessed depth is not certain",
        ));
    }
    Ok(deepest)
}

fn be32(value: usize) -> Result<[u8; 4]> {
    u32::try_from(value)
        .map(u32::to_be_bytes)
        .map_err(|_| Error::Unsupported("a codec record that does not fit a box"))
}

/// A box: size, name, payload.
fn boxed(name: &[u8; 4], payload: &[u8]) -> Result<Vec<u8>> {
    let mut out = be32(payload.len() + 8)?.to_vec();
    out.extend_from_slice(name);
    out.extend_from_slice(payload);
    Ok(out)
}

/// The video sample entry of an H.264 (`avc1` + `avcC`) or HEVC (`hev1` + `hvcC`) track: the file's configuration record
/// as it is and a `pasp`. The reference's `-tag:v hvc1` renames the HEVC entry later (`remux_mode.rs`).
pub(super) fn video_entry(config: &[u8], hevc: bool, width: u16, height: u16) -> Result<Vec<u8>> {
    let mut payload = vec![0u8; 6];
    payload.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    payload.extend_from_slice(&[0; 16]); // pre_defined, reserved
    payload.extend_from_slice(&width.to_be_bytes());
    payload.extend_from_slice(&height.to_be_bytes());
    payload.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // 72 dpi
    payload.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    payload.extend_from_slice(&[0; 4]);
    payload.extend_from_slice(&1u16.to_be_bytes()); // frame_count
    payload.extend_from_slice(&[0; 32]); // compressor name
    payload.extend_from_slice(&0x0018u16.to_be_bytes()); // depth
    payload.extend_from_slice(&0xFFFFu16.to_be_bytes()); // pre_defined = -1
    payload.extend_from_slice(&boxed(if hevc { b"hvcC" } else { b"avcC" }, config)?);
    payload.extend_from_slice(&boxed(b"pasp", &[0, 0, 0, 1, 0, 0, 0, 1])?);
    boxed(if hevc { b"hev1" } else { b"avc1" }, &payload)
}

/// The Pascal string written by `find_compressor` and `mov_write_video_tag` (`movenc.c:2707–2718,2821–2823`).
pub(super) fn compressor_name(encoder: &str) -> [u8; 32] {
    let bytes = encoder.split('\0').next().unwrap_or_default().as_bytes();
    let bytes = bytes.get(..bytes.len().min(31)).unwrap_or_default();
    let mut name = [0; 32];
    name[0] = u8::try_from(bytes.len()).unwrap_or(31);
    if let Some(value) = name.get_mut(1..1 + bytes.len()) {
        value.copy_from_slice(bytes);
    }
    name
}

/// Copies the selected Matroska video stream's encoder tag into its MP4 sample entry.
///
/// # Errors
///
/// Unsupported when the stream metadata is incomplete or the sample entry is too short.
pub fn copy_encoder_name(entry: &mut [u8], stream: &StreamInfo) -> Result<()> {
    if !stream.tags_complete {
        return Err(Error::Unsupported(
            "incomplete Matroska video metadata for compressorname",
        ));
    }
    if let Some((_, encoder)) = stream.tags.iter().find(|(key, _)| key.eq_ignore_ascii_case("encoder")) {
        let field = entry
            .get_mut(COMPRESSOR_NAME..COMPRESSOR_NAME + 32)
            .ok_or(Error::Unsupported("video sample entry without a compressor name"))?;
        field.copy_from_slice(&compressor_name(encoder));
    }
    Ok(())
}

/// The VP9 sample entry the reference writes for a copied stream: `vp09`, a `vpcC`, `fiel` (progressive) and `pasp`.
/// Everything the `vpcC` states comes from the first key frame's header, which is all FFmpeg's decoder knows when the
/// stream is copied: profile, bit depth, subsampling, range and colour space; the level from the picture size alone
/// (`ff_isom_write_vpcc` is given no frame rate); colour primaries and transfer are unspecified. A track with colour
/// information of its own is the reference's to run (not measured).
fn vp9_entry(
    frame: &crate::vp9_header::Vp9KeyFrame,
    signal: &crate::video_signal::ContainerVideo,
    width: u16,
    height: u16,
) -> Result<Vec<u8>> {
    let subsampling: u8 = match (frame.subsampling_x, frame.subsampling_y) {
        // `AVCHROMA_LOC_UNSPECIFIED` is not `LEFT`: the co-located code.
        (true, true) => 1,
        (true, false) => 2,
        (false, false) => 3,
        (false, true) => return Err(Error::Unsupported("VP9 with 4:4:0 subsampling")),
    };
    if signal.unsupported
        // The container's range (1 limited, 2 full) is only accepted when the key frame says the same: which of the two
        // the reference keeps when they differ is not measured.
        || !matches!((signal.color_range, frame.full_range), (0, _) | (1, false) | (2, true))
        || (signal.primaries, signal.transfer, signal.matrix) != (2, 2, 2)
        || u32::from(width) != frame.width
        || u32::from(height) != frame.height
        || !matches!(frame.bit_depth, 8 | 10 | 12)
    {
        return Err(Error::Unsupported(
            "a VP9 track with colour information or a size that differs from its key frame",
        ));
    }
    let level = crate::vpcc::vp9_level(frame.width, frame.height, None);
    let vpcc = [
        1,
        0,
        0,
        0,
        frame.profile,
        level,
        (frame.bit_depth << 4) | (subsampling << 1) | u8::from(frame.full_range),
        2,
        2,
        frame.color_space,
        0,
        0,
    ];
    let mut payload = vec![0u8; 6];
    payload.extend_from_slice(&1u16.to_be_bytes());
    payload.extend_from_slice(&[0; 16]);
    payload.extend_from_slice(&width.to_be_bytes());
    payload.extend_from_slice(&height.to_be_bytes());
    payload.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    payload.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    payload.extend_from_slice(&[0; 4]);
    payload.extend_from_slice(&1u16.to_be_bytes());
    payload.extend_from_slice(&[0; 32]);
    payload.extend_from_slice(&0x0018u16.to_be_bytes());
    payload.extend_from_slice(&0xFFFFu16.to_be_bytes());
    payload.extend_from_slice(&boxed(b"vpcC", &vpcc)?);
    payload.extend_from_slice(&boxed(b"fiel", &[1, 0])?);
    payload.extend_from_slice(&boxed(b"pasp", &[0, 0, 0, 1, 0, 0, 0, 1])?);
    boxed(b"vp09", &payload)
}

/// The AV1 sample entry the reference writes for a copied stream: `av01`, the `av1C` record as the file states it (the
/// reference's `ff_isom_write_av1c` writes a version-1 record as it is: measured, the record with the
/// sequence header OBU equals the file's `CodecPrivate` byte for byte), `fiel` (progressive) and `pasp`. Served only
/// when the record is complete and agrees with the track, the colour description is unspecified (the reference would
/// add a `colr`) and the first packet starts without a temporal delimiter (the reference's muxer drops those OBUs).
fn av1_entry(record: &[u8], first_packet: &[u8], width: u16, height: u16) -> Result<Vec<u8>> {
    let refuse = || Error::Unsupported("an AV1 track whose record is not the reference's, or with colour information");
    if record.first() != Some(&0x81) {
        return Err(refuse());
    }
    let config = crate::av1_config::parse_av1_config_record(record).map_err(|_| refuse())?;
    let sequence = config.sequence.ok_or_else(refuse)?;
    let unspecified = !sequence.color_description_present
        || (
            sequence.color_primaries,
            sequence.transfer_characteristics,
            sequence.matrix_coefficients,
        ) == (2, 2, 2);
    if !unspecified
        || sequence.max_frame_width != u32::from(width)
        || sequence.max_frame_height != u32::from(height)
        // An OBU header byte of type 2 (temporal delimiter): `(byte >> 3) & 15 == 2`.
        || first_packet.first().is_none_or(|b| (b >> 3) & 15 == 2)
    {
        return Err(refuse());
    }
    let mut payload = vec![0u8; 6];
    payload.extend_from_slice(&1u16.to_be_bytes());
    payload.extend_from_slice(&[0; 16]);
    payload.extend_from_slice(&width.to_be_bytes());
    payload.extend_from_slice(&height.to_be_bytes());
    payload.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    payload.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    payload.extend_from_slice(&[0; 4]);
    payload.extend_from_slice(&1u16.to_be_bytes());
    payload.extend_from_slice(&[0; 32]);
    payload.extend_from_slice(&0x0018u16.to_be_bytes());
    payload.extend_from_slice(&0xFFFFu16.to_be_bytes());
    payload.extend_from_slice(&boxed(b"av1C", record)?);
    payload.extend_from_slice(&boxed(b"fiel", &[1, 0])?);
    payload.extend_from_slice(&boxed(b"pasp", &[0, 0, 0, 1, 0, 0, 0, 1])?);
    boxed(b"av01", &payload)
}

/// The first bytes of the first video packet in file order.
fn first_video_bytes(source: &mut dyn ByteSource, raw: &[Packet], video: usize) -> Result<Vec<u8>> {
    let first = raw
        .iter()
        .filter(|p| p.stream == video)
        .min_by_key(|p| p.data.offset)
        .ok_or(Error::Unsupported("a mapped stream without packets"))?;
    let mut head = vec![0u8; usize::try_from(first.data.size).unwrap_or(0).min(8)];
    source.read_exact_at(first.data.offset, &mut head)?;
    Ok(head)
}

/// The key frame header at the start of the first video packet in file order.
fn first_vp9_frame(
    source: &mut dyn ByteSource,
    raw: &[Packet],
    video: usize,
) -> Result<crate::vp9_header::Vp9KeyFrame> {
    let first = raw
        .iter()
        .filter(|p| p.stream == video)
        .min_by_key(|p| p.data.offset)
        .ok_or(Error::Unsupported("a mapped stream without packets"))?;
    let mut head = [0u8; 32];
    let len = usize::try_from(first.data.size).unwrap_or(0).min(head.len());
    let (read, _) = head.split_at_mut(len);
    source.read_exact_at(first.data.offset, read)?;
    crate::vp9_header::parse_key_frame(read)
        .map_err(|_| Error::Unsupported("a VP9 stream whose first packet is not a readable key frame"))
}

/// An MPEG-4 descriptor length in the four-byte form `movenc.c` writes (`0x80 0x80 0x80 n`).
fn descriptor(tag: u8, body: &[u8]) -> Result<Vec<u8>> {
    let length = u8::try_from(body.len()).map_err(|_| Error::Unsupported("an audio config that is too long"))?;
    if length > 0x7F {
        return Err(Error::Unsupported("an audio config that is too long"));
    }
    let mut out = vec![tag, 0x80, 0x80, 0x80, length];
    out.extend_from_slice(body);
    Ok(out)
}

fn mp4a_entry(track: &MatroskaTrack, track_id: u32, channels: u16, sample_rate: u32) -> Result<Vec<u8>> {
    let asc = &track.codec_private;
    let decoder_specific = descriptor(0x05, asc)?;
    let mut decoder = vec![0x40, 0x15, 0, 0, 0]; // AAC, audio stream, buffer size
    decoder.extend_from_slice(&[0; 4]); // max bit rate
    decoder.extend_from_slice(&[0; 4]); // average bit rate
    decoder.extend_from_slice(&decoder_specific);
    let mut es = Vec::new();
    es.extend_from_slice(
        &u16::try_from(track_id)
            .map_err(|_| Error::Unsupported("track id"))?
            .to_be_bytes(),
    );
    es.push(0);
    es.extend_from_slice(&descriptor(0x04, &decoder)?);
    es.extend_from_slice(&descriptor(0x06, &[0x02])?);
    let mut esds = vec![0, 0, 0, 0];
    esds.extend_from_slice(&descriptor(0x03, &es)?);
    let mut payload = vec![0u8; 6];
    payload.extend_from_slice(&1u16.to_be_bytes());
    payload.extend_from_slice(&[0; 8]);
    payload.extend_from_slice(&channels.to_be_bytes());
    payload.extend_from_slice(&16u16.to_be_bytes());
    payload.extend_from_slice(&[0; 4]);
    payload.extend_from_slice(&(sample_rate << 16).to_be_bytes());
    payload.extend_from_slice(&boxed(b"esds", &esds)?);
    boxed(b"mp4a", &payload)
}

/// The language `mdhd` stores: the three letters, or `und`.
fn language(track: &MatroskaTrack) -> [u8; 3] {
    <[u8; 3]>::try_from(track.language.as_bytes())
        .ok()
        .filter(|l| l.iter().all(u8::is_ascii_lowercase))
        .unwrap_or(*b"und")
}

/// What a seek needs to know about the file.
struct SeekPlan<'a> {
    video: usize,
    seek_us: i64,
    file_start_us: i64,
    reorders: bool,
    tick_ns: u64,
    cluster_starts: &'a [u64],
    /// Every non-subtitle track (the tracks whose blocks take part in the skipping).
    audio_streams: Vec<usize>,
    only_audio: Option<usize>,
}

/// `av_rescale` to nearest, half away from zero: `value × num / den`.
fn rescale_nearest(value: i128, num: i128, den: i128) -> i128 {
    let product = value * num;
    let half = den / 2;
    if product >= 0 {
        (product + half) / den
    } else {
        (product - half) / den
    }
}

/// The packets (all tracks, any order in) that `matroska_read_seek` and the generic layer deliver after the seek, in file
/// order.
fn seek_packets(mut all: Vec<Packet>, plan: &SeekPlan<'_>) -> Result<Vec<Packet>> {
    all.sort_by_key(|p| p.data.offset);
    let target = seek_target(plan.seek_us, plan.file_start_us, plan.reorders, plan.tick_ns);
    // The index: the video's key blocks, by their time.
    let mut keys: Vec<(i64, u64)> = all
        .iter()
        .filter(|p| p.stream == plan.video && p.keyframe)
        .map(|p| (p.pts.unwrap_or(p.dts), p.data.offset))
        .collect();
    keys.sort_by_key(|&(time, offset)| (time, offset));
    let Some(&(first_time, _)) = keys.first() else {
        return Err(Error::Unsupported("no video key frame to seek to"));
    };
    let target = target.max(i128::from(first_time));
    let &(key_time, key_offset) = keys
        .iter()
        .rev()
        .find(|&&(time, _)| i128::from(time) <= target)
        .ok_or(Error::Unsupported("no video key frame to seek to"))?;
    // An open-GOP key frame with leading pictures (decoded after it, shown before it): the reference keeps them but
    // rewrites their times (its decode times run backwards there and the muxer bumps them), which is not reproduced
    // (measured on x264 open-GOP files).
    if has_leading_pictures(&all, plan.video, key_time, key_offset) {
        return Err(Error::Unsupported(
            "a seek to an open-GOP key frame with leading pictures",
        ));
    }
    // The seek restarts at the cluster of that key block.
    let start = plan
        .cluster_starts
        .iter()
        .rev()
        .find(|&&c| c <= key_offset)
        .copied()
        .unwrap_or(0);
    let mut skip = SeekSkip::new(plan.video, key_time, plan.audio_streams.clone(), plan.only_audio);
    Ok(all
        .into_iter()
        .filter(|p| p.data.offset >= start && skip.keep(p))
        .collect())
}

/// The seek target in the file's ticks before it is raised to the first index entry: `-ss` plus the file's start, minus
/// 3/23 s when the video reorders, rescaled (`av_rescale(ts, tb.den, AV_TIME_BASE * tb.num)`, to nearest).
fn seek_target(seek_us: i64, file_start_us: i64, reorders: bool, tick_ns: u64) -> i128 {
    let mut target_us = i128::from(seek_us) + i128::from(file_start_us);
    if reorders {
        target_us -= 3_000_000 / 23;
    }
    rescale_nearest(target_us, 1000, i128::from(tick_ns))
}

/// Whether the video packets after the key frame at `key_offset` (in file order, up to the next key frame) include one
/// shown before it: an open-GOP key frame with leading pictures. `packets` are in file order.
fn has_leading_pictures(packets: &[Packet], video: usize, key_time: i64, key_offset: u64) -> bool {
    packets
        .iter()
        .filter(|p| p.stream == video && p.data.offset > key_offset)
        .take_while(|p| !p.keyframe)
        .any(|p| p.pts.unwrap_or(p.dts) < key_time)
}

/// What the demuxer and the generic layer drop after a seek, packet by packet in file order from the restart cluster:
/// blocks of every non-subtitle track until the first key block at or after the key frame's time, then the seek
/// stream's packets until its first key frame.
#[derive(Debug, Clone)]
struct SeekSkip {
    video: usize,
    key_time: i64,
    /// Every non-subtitle track (the tracks whose blocks take part in the skipping).
    takes_part: Vec<usize>,
    only_audio: Option<usize>,
    skipping: bool,
    video_key_seen: bool,
}

impl SeekSkip {
    fn new(video: usize, key_time: i64, takes_part: Vec<usize>, only_audio: Option<usize>) -> Self {
        Self {
            video,
            key_time,
            takes_part,
            only_audio,
            skipping: true,
            video_key_seen: false,
        }
    }

    /// Whether `packet`, the next one in file order, is delivered.
    fn keep(&mut self, packet: &Packet) -> bool {
        // matroska_parse_block ignores discarded tracks before testing skip_to_keyframe.
        // Keep the seek anchor for the shared packet path but let only mapped audio end the skipping.
        if self.only_audio.is_some_and(|audio| audio != packet.stream) {
            return packet.stream == self.video && self.keep_video(packet);
        }
        if !self.takes_part.contains(&packet.stream) {
            return false;
        }
        if self.skipping {
            if packet.pts.unwrap_or(packet.dts) < self.key_time {
                return false;
            }
            if packet.keyframe {
                self.skipping = false;
            }
        }
        self.keep_video(packet)
    }

    fn keep_video(&mut self, packet: &Packet) -> bool {
        // The generic layer drops the seek stream's packets until its first key frame.
        if packet.stream == self.video && !self.video_key_seen {
            if !packet.keyframe {
                return false;
            }
            self.video_key_seen = true;
        }
        true
    }
}

/// The non-subtitle streams of the file (the tracks a seek's skipping looks at).
fn seek_streams(probed: &MatroskaProbe) -> Vec<usize> {
    probed
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.kind != StreamKind::Subtitle)
        .map(|(i, _)| i)
        .collect()
}

/// Opens `source` for the remux of the stream indexes `video` and `audio`.
///
/// # Errors
///
/// [`Error::Malformed`] for a broken file; [`Error::Unsupported`] for a stream outside the gate (see the module docs).
pub fn open_remux(
    source: &mut dyn ByteSource,
    video: usize,
    audio: usize,
) -> Result<(MatroskaRemux, Vec<(usize, TrackInit)>)> {
    open_remux_at(source, video, audio, None)
}

/// [`open_remux`] after an input `-ss` of `seek_us` microseconds, as the reference's demuxer seeks (read from
/// `matroska_read_seek` and `ffmpeg_demux.c`, measured on files with and without `Cues`): the target is `-ss` plus the
/// file's start time, minus 3/23 s when the video has reordering (`ffmpeg` moves back for the decode-time heuristic
/// Matroska has no `SEEK_TO_PTS` flag for); the seek lands on the last video key frame at or before it (the first one if
/// there is none), restarts at that frame's cluster, and drops blocks of every track until the first key block at or after
/// the key frame's time (by the block time with the codec delay already taken off, as the demuxer compares), then the video until its key frame.
///
/// # Errors
///
/// As [`open_remux`]; [`Error::Unsupported`] for a file without video key frames or without a known start time.
pub fn open_remux_at(
    source: &mut dyn ByteSource,
    video: usize,
    audio: usize,
    seek_us: Option<i64>,
) -> Result<(MatroskaRemux, Vec<(usize, TrackInit)>)> {
    open_remux_with_offset(source, video, audio, seek_us, 0)
}

/// [`open_remux_at`] with the command line tool's input offset (`ts_offset` of `ffmpeg_demux.c`: `−(start + -ss)`
/// without `-copyts`, `−start` with `-copyts -start_at_zero`) of `offset_us` microseconds, added to every packet in the
/// file's ticks (rounded to nearest, as `av_rescale_q`) before the decode times are estimated and rescaled to the track
/// time scales, as the tool adds it before the muxer sees the packet.
///
/// # Errors
///
/// As [`open_remux_at`].
pub fn open_remux_with_offset(
    source: &mut dyn ByteSource,
    video: usize,
    audio: usize,
    seek_us: Option<i64>,
    offset_us: i64,
) -> Result<(MatroskaRemux, Vec<(usize, TrackInit)>)> {
    let probed = probe_detailed(source)?;
    let gate = Gate::new(&probed, video, audio, None, AudioMapping::Copy)?;
    open_batch(source, &probed, &gate, seek_us, offset_us)
}

/// An opened remux: the packets in the output order and the two tracks' init descriptions.
pub type OwnedRemux = (Box<dyn PacketSource>, Vec<(usize, TrackInit)>);

/// [`open_remux_with_offset`] on an owned input, as the HLS run reads it: the packets are read cluster by cluster
/// while the run asks for them, so the first segment does not wait for the whole file. The packets, their order and every
/// timestamp are those of [`open_remux_with_offset`] (both paths share the per-stream timeline); what differs is when a
/// problem further into the file shows: before the first packet there, from [`PacketSource::next_packet`] here.
///
/// A guessed reorder depth and the MP3 bit rate depend only on what the reference's stream analysis reads from the start
/// of the file: that prefix ([`GUESS_READ_PICTURES`] video pictures, [`MP3_ANALYSIS_BYTES`]) is read first. A
/// seek reads from the cluster the Cues name, or from the start up to the first video key frame after the target when
/// the Cues give the video no entry; the whole file is read first only where neither path can show its answer.
///
/// # Errors
///
/// As [`open_remux_with_offset`] for everything known before the first packet.
pub fn open_remux_owned(
    source: Box<dyn ByteSource>,
    video: usize,
    audio: usize,
    seek_us: Option<i64>,
    offset_us: i64,
) -> Result<OwnedRemux> {
    open_owned(source, video, audio, seek_us, offset_us, false, AudioMapping::Copy).map(|(remux, _)| remux)
}

/// Opens an fMP4 HLS remux with frame-scope Matroska header stripping in the mapped tracks.
/// The returned payload layout also wraps the independent reader used by the muxer and audio decoder.
///
/// # Errors
///
/// As [`open_remux_owned`], and for unsupported Matroska content encodings.
pub fn open_remux_with_content_encodings(
    source: Box<dyn ByteSource>,
    video: usize,
    audio: usize,
    seek_us: Option<i64>,
    offset_us: i64,
) -> Result<(OwnedRemux, MatroskaPayloads)> {
    open_owned(source, video, audio, seek_us, offset_us, true, AudioMapping::Copy)
}

/// Opens an fMP4 HLS remux whose audio sample entry will be replaced after decoding.
///
/// # Errors
/// As for the Matroska remux and its optional header restoration.
pub fn open_remux_for_audio_transcode(
    source: Box<dyn ByteSource>,
    video: usize,
    audio: usize,
    seek_us: Option<i64>,
    offset_us: i64,
    restore_headers: bool,
) -> Result<(OwnedRemux, MatroskaPayloads)> {
    open_owned(
        source,
        video,
        audio,
        seek_us,
        offset_us,
        restore_headers,
        AudioMapping::Transcode,
    )
}

/// Opens the FLAC transcode packet source with a sample entry supplied by the encoder.
pub use open_remux_for_audio_transcode as open_remux_for_flac_transcode;

/// Opens an audio-only cut that uses the video as its seek anchor.
///
/// # Errors
/// As for Matroska remuxing with header restoration.
pub fn open_remux_for_audio_cut(
    source: Box<dyn ByteSource>,
    video: usize,
    audio: usize,
    seek_us: i64,
    offset_us: i64,
) -> Result<(OwnedRemux, MatroskaPayloads)> {
    open_owned(source, video, audio, Some(seek_us), offset_us, true, AudioMapping::Cut)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AudioMapping {
    Copy,
    Transcode,
    Cut,
}

fn open_owned(
    mut source: Box<dyn ByteSource>,
    video: usize,
    audio: usize,
    seek_us: Option<i64>,
    offset_us: i64,
    restore_headers: bool,
    audio_mapping: AudioMapping,
) -> Result<(OwnedRemux, MatroskaPayloads)> {
    let probed = probe_detailed(source.as_mut())?;
    let payloads = restore_headers
        .then(|| MatroskaPayloads::read(source.as_mut(), &probed, &[video, audio]))
        .transpose()?;
    let gate = Gate::new(&probed, video, audio, payloads.as_ref(), audio_mapping)?;
    // REMUX-01: an input seek on HEVC/AAC can make the final fragment differ even on the unstripped source.
    if gate.hevc && seek_us.is_some() && (gate.v.content_encoded || gate.a.content_encoded) {
        return Err(Error::Unsupported(
            "an input seek with Matroska header stripping and HEVC",
        ));
    }
    let delay = if gate.stated.is_err() || gate.mp3 {
        let mut prefix = MatroskaPacketStream::open(source, &probed, &[video, audio])?;
        let head = analysis_prefix(&mut prefix, &gate)?;
        let delay = gate.delay(&head, video)?;
        mp3_analysis_agrees(prefix.source_mut(), &head, &gate, &probed)?;
        source = prefix.into_source();
        delay
    } else {
        gate.delay(&[], video)?
    };
    let packets = if let Some(seek_us) = seek_us {
        match open_seek_stream(source, &probed, &gate, seek_us, delay)? {
            Ok(packets) => packets,
            Err(mut source) => {
                let (packets, setups) = open_batch(source.as_mut(), &probed, &gate, Some(seek_us), offset_us)?;
                let payloads = payloads.unwrap_or_default();
                return Ok(((payloads.wrap_packets(Box::new(packets)), setups), payloads));
            }
        }
    } else {
        SeekStream {
            packets: MatroskaPacketStream::open(source, &probed, &[video, audio])?,
            pending: std::collections::VecDeque::new(),
            skip: None,
            mapped: [video, audio],
            stream_first: None,
        }
    };
    let (packets, setups) = open_streaming(packets, &gate, delay, offset_us)?;
    let payloads = payloads.unwrap_or_default();
    Ok(((payloads.wrap_packets(packets), setups), payloads))
}

/// The streamed remux from `packets`.
fn open_streaming(mut packets: SeekStream, gate: &Gate<'_>, delay: usize, offset_us: i64) -> Result<OwnedRemux> {
    let (video, audio) = (gate.video, gate.audio);
    // What the init segment and the first decode times need: the first packets of both streams (the first AC-3 frames
    // for the sample entry) and the first video packet with a duration (the estimate's step), or the end of the file.
    let mut head: Vec<Packet> = Vec::new();
    let mut ended = false;
    loop {
        let audio_seen = head.iter().filter(|p| p.stream == audio).count();
        let step_known = head.iter().any(|p| p.stream == video && p.duration != 0);
        if step_known && audio_seen >= super::mkv_audio::AC3_PACKETS_SEEN {
            break;
        }
        if (head.len() as u64 + 1) * std::mem::size_of::<Packet>() as u64 > MAX_PROBE_MEMORY_PER_FILE {
            return Err(Error::Unsupported("a stream whose first packets are too far apart"));
        }
        match packets.next_packet()? {
            Some(p) => head.push(p),
            None => {
                ended = true;
                break;
            }
        }
    }
    let flac_entry = gate.flac_entry()?;
    let mut timelines = Vec::with_capacity(2);
    let mut mp3_object_type = 0x6B;
    for stream in [video, audio] {
        let own: Vec<&Packet> = head.iter().filter(|p| p.stream == stream).collect();
        let Some(&&first) = own.first() else {
            return Err(Error::Unsupported("a mapped stream without packets"));
        };
        let mut timeline = gate.timeline(stream, delay, offset_us, own.iter().map(|p| p.duration))?;
        if gate.mp3 && stream == audio {
            let (samples, object_type) = gate.mp3_frame(source_of(&mut packets), &first)?;
            timeline.set_mp3_frame(samples, gate.tick_ns)?;
            mp3_object_type = object_type;
        }
        timelines.push(timeline);
    }
    let stream_first = packets.stream_first;
    let setups = gate.setups(
        source_of(&mut packets),
        &head,
        stream_first,
        flac_entry,
        mp3_object_type,
    )?;
    let [video_timeline, audio_timeline] =
        <[Timeline; 2]>::try_from(timelines).map_err(|_| Error::Unsupported("two mapped streams"))?;
    let mut queued = std::collections::VecDeque::new();
    queued.extend(head);
    Ok((
        Box::new(StreamingRemux {
            packets,
            queued,
            ended,
            video: video_timeline,
            audio: audio_timeline,
            out_video: std::collections::VecDeque::new(),
            out_audio: std::collections::VecDeque::new(),
        }),
        setups,
    ))
}

/// The mapped streams' packets from the start of the file that the reference's stream analysis decides the guessed depth
/// and the MP3 bit rate from: up to [`GUESS_READ_PICTURES`] video packets for a guessed depth and
/// [`MP3_ANALYSIS_BYTES`] of packets for MP3, fewer when the file ends first.
fn analysis_prefix(packets: &mut MatroskaPacketStream, gate: &Gate<'_>) -> Result<Vec<Packet>> {
    let mut head: Vec<Packet> = Vec::new();
    let (mut pictures, mut bytes) = (0usize, 0u64);
    while (gate.stated.is_err() && pictures < GUESS_READ_PICTURES) || (gate.mp3 && bytes < MP3_ANALYSIS_BYTES) {
        if (head.len() as u64 + 1) * std::mem::size_of::<Packet>() as u64 > MAX_PROBE_MEMORY_PER_FILE {
            return Err(Error::Unsupported("a stream whose first packets are too far apart"));
        }
        let Some(p) = packets.next_packet()? else {
            break;
        };
        pictures += usize::from(p.stream == gate.video);
        bytes = bytes.saturating_add(u64::from(p.data.size));
        head.push(p);
    }
    Ok(head)
}

/// MP3: whether every frame the stream analysis can have parsed has the first frame's bit rate, so that the
/// parser's mean, which the muxer writes into `esds` and `btrt`, is that rate, as the probe states it. `mapped` holds the
/// two mapped streams' packets in file order from the start of the file (at least [`MP3_ANALYSIS_BYTES`] of them, or the
/// whole file). A stream whose rate changes within them (VBR, most of the time) is [`Error::Unsupported`]: the mean over
/// exactly the frames the analysis read is not reproduced (measured: 96 kb/s for a `-q:a 4`
/// file).
fn mp3_analysis_agrees(
    source: &mut dyn ByteSource,
    mapped: &[Packet],
    gate: &Gate<'_>,
    probed: &MatroskaProbe,
) -> Result<()> {
    // Only stream copy writes the analysed bitrate back into the audio sample entry.
    if !gate.mp3 || gate.audio_mapping != AudioMapping::Copy {
        return Ok(());
    }
    let rate = mp3_analysis_rate(source, mapped, gate.audio)?;
    let stated = probed.probe.streams.get(gate.audio).and_then(|s| s.bit_rate);
    if rate.map(u64::from) != stated {
        return Err(Error::Unsupported("an MP3 bit rate the probe does not state"));
    }
    Ok(())
}

/// The bit rate every MP3 frame of stream `audio` has among the packets of `mapped` (file order) that start before
/// [`MP3_ANALYSIS_BYTES`] of them; frames after that are not read. `None` when there is no such frame or the first
/// frame states no rate (free format).
fn mp3_analysis_rate(source: &mut dyn ByteSource, mapped: &[Packet], audio: usize) -> Result<Option<u32>> {
    let mut first: Option<Option<u32>> = None;
    let mut before = 0u64;
    for p in mapped {
        if before >= MP3_ANALYSIS_BYTES {
            break;
        }
        before = before.saturating_add(u64::from(p.data.size));
        if p.stream != audio {
            continue;
        }
        let rate = mpeg_header(source, p.data)?.bit_rate;
        if *first.get_or_insert(rate) != rate {
            return Err(Error::Unsupported("MP3 frames of different bit rates"));
        }
    }
    Ok(first.flatten())
}

/// The byte source behind a packet stream, for reading the first frames' bytes.
fn source_of(packets: &mut SeekStream) -> &mut dyn ByteSource {
    packets.packets.source_mut()
}

/// The most packets read ahead from the restart cluster while a streamed seek looks for the key frame after the target
///, as bytes of [`Packet`]s: the same memory limit as the rest of the remux; a file whose key frames are farther
/// apart than this takes the whole-file path.
const MAX_SEEK_READ_AHEAD: u64 = MAX_PROBE_MEMORY_PER_FILE;

/// The packets of the two mapped streams as the remux reads them: the stream's packets (all tracks after a seek, then
/// the seek's skipping) restricted to the mapped streams.
struct SeekStream {
    packets: MatroskaPacketStream,
    /// Packets read before the remux started (the seek's read-ahead), already through the skipping, in file order.
    pending: std::collections::VecDeque<Packet>,
    skip: Option<SeekSkip>,
    mapped: [usize; 2],
    /// The audio track's first packet in the file when the stream starts after it (an E-AC-3 seek).
    stream_first: Option<Packet>,
}

impl PacketSource for SeekStream {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        if let Some(p) = self.pending.pop_front() {
            return Ok(Some(p));
        }
        while let Some(p) = self.packets.next_packet()? {
            if self.skip.as_mut().is_none_or(|skip| skip.keep(&p)) && self.mapped.contains(&p.stream) {
                return Ok(Some(p));
            }
        }
        Ok(None)
    }
}

/// What the `Cues` give the video's seek index.
enum CueIndex {
    /// The video track's (time, cluster offset) entries.
    Entries(Vec<(i64, u64)>),
    /// No entry for the video: no `Cues`, or ones FFmpeg adds nothing from. Its index then holds only the key
    /// blocks the demuxer has parsed.
    Empty,
    /// An index this path does not reproduce exactly.
    Unusable,
}

/// The video's seek index from the `Cues` as FFmpeg builds it for a seek (`matroska_add_index_entries`: no index from
/// fewer than two cue points or with a second time above `1e14 / TimestampScale`). [`CueIndex::Unusable`] for Cues that
/// cannot be read, times not strictly rising, a codec delay on the video track or a position outside the file.
fn video_cue_index(source: &mut dyn ByteSource, probed: &MatroskaProbe, video: usize) -> CueIndex {
    let Some(track) = probed.tracks.get(video) else {
        return CueIndex::Unusable;
    };
    if track.codec_delay_ns != 0 {
        return CueIndex::Unusable;
    }
    let total = source.len();
    let Ok(segment) = super::mkv_source::find_segment(source, total) else {
        return CueIndex::Unusable;
    };
    let cues = match crate::matroska::cues::read_cues(source, &segment) {
        Ok(Some(cues)) => cues,
        Ok(None) => return CueIndex::Empty,
        Err(_) => return CueIndex::Unusable,
    };
    let scale = probed.timestamp_scale.max(1);
    if cues.points < 2 || cues.second_time.is_some_and(|t| t as f64 > 1e14 / scale as f64) {
        return CueIndex::Empty;
    }
    let mut index: Vec<(i64, u64)> = Vec::new();
    for entry in cues.entries.iter().filter(|e| e.track == track.number) {
        let (Ok(time), Some(at)) = (
            i64::try_from(entry.time),
            segment.data_offset().checked_add(entry.cluster_position),
        ) else {
            return CueIndex::Unusable;
        };
        if index.last().is_some_and(|&(t, _)| t >= time) {
            return CueIndex::Unusable;
        }
        index.push((time, at));
    }
    if index.is_empty() {
        CueIndex::Empty
    } else {
        CueIndex::Entries(index)
    }
}

/// Video key frames a seek without Cues reads before the target at most: FFmpeg's index keeps
/// `max_index_size / sizeof(AVIndexEntry)` entries (1 MiB / 24 bytes, 43690) and then drops every second one
/// (`ff_reduce_index`), which this path does not reproduce; below this count it never does.
const MAX_SEEK_INDEX_KEYS: usize = 40_000;

/// The packets after a seek in a file whose `Cues` give the video no index entry, read from the first cluster
/// up to the first video key frame after the target instead of the whole file, or the input handed back for the
/// whole-file path ([`seek_packets`]).
///
/// FFmpeg's index then holds the key blocks the stream analysis parsed (`av_add_index_entry` in `matroska_parse_block`).
/// `matroska_read_seek` raises the target to the first entry; when the last entry at or before it is the index's last,
/// it parses clusters on from there, adding every key block, until an entry after the target appears or the file ends,
/// and restarts at the last entry at or before the target. Those entries are the video's key frames from the file's
/// start, so the answer is the last video key frame at or before the target among all key frames up to the first one
/// after it: the whole-file path's answer, without reading past that key frame. Served where the video's key frames rise
/// in time, its first packet is a key frame (the analysis reads it, so the index is not empty) and fewer than
/// [`MAX_SEEK_INDEX_KEYS`] of them come first. Only the packets from the cluster of the latest key frame at or before the
/// target on are kept while reading: the seek delivers nothing before it.
fn open_seek_from_start(
    source: Box<dyn ByteSource>,
    probed: &MatroskaProbe,
    gate: &Gate<'_>,
    raw_target: i128,
) -> Result<std::result::Result<SeekStream, Box<dyn ByteSource>>> {
    let video = gate.video;
    let mut packets = MatroskaPacketStream::open(source, probed, &[])?;
    let cluster_of = |offset: u64, starts: &[u64]| starts.iter().rev().find(|&&c| c <= offset).copied();
    let mut read: std::collections::VecDeque<Packet> = std::collections::VecDeque::new();
    // The audio track's first packet in the file, for E-AC-3's `btrt`.
    let mut stream_first: Option<Packet> = None;
    let mut video_seen = false;
    let mut first_key: Option<i64> = None;
    let mut previous_key: Option<i64> = None;
    let mut keys = 0usize;
    // The last video key frame at or before the target read so far: (time, offset).
    let mut chosen: Option<(i64, u64)> = None;
    loop {
        if (read.len() as u64 + 1) * std::mem::size_of::<Packet>() as u64 > MAX_SEEK_READ_AHEAD {
            return Ok(Err(packets.into_source()));
        }
        let packet = match packets.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(_) => return Ok(Err(packets.into_source())),
        };
        if packet.stream == gate.audio && stream_first.is_none() {
            stream_first = Some(packet);
        }
        if packet.stream == video {
            if !video_seen && !packet.keyframe {
                return Ok(Err(packets.into_source()));
            }
            video_seen = true;
        }
        if packet.stream == video && packet.keyframe {
            let time = packet.pts.unwrap_or(packet.dts);
            keys += 1;
            if previous_key.is_some_and(|t| t >= time) || keys > MAX_SEEK_INDEX_KEYS {
                return Ok(Err(packets.into_source()));
            }
            previous_key = Some(time);
            let target = raw_target.max(i128::from(*first_key.get_or_insert(time)));
            if i128::from(time) > target {
                read.push_back(packet);
                break;
            }
            // The seek would restart at this key frame's cluster: nothing before it is delivered.
            let Some(restart) = cluster_of(packet.data.offset, packets.cluster_starts()) else {
                return Ok(Err(packets.into_source()));
            };
            while read.front().is_some_and(|p| p.data.offset < restart) {
                read.pop_front();
            }
            chosen = Some((time, packet.data.offset));
        }
        read.push_back(packet);
    }
    let Some((key_time, key_offset)) = chosen else {
        return Ok(Err(packets.into_source()));
    };
    let read = Vec::from(read);
    let restart = cluster_of(key_offset, packets.cluster_starts());
    let Some(restart) = restart.filter(|_| !has_leading_pictures(&read, video, key_time, key_offset)) else {
        return Ok(Err(packets.into_source()));
    };
    let mapped = [video, gate.audio];
    let mut skip = SeekSkip::new(video, key_time, seek_streams(probed), gate.only_audio());
    let pending = read
        .into_iter()
        .filter(|p| p.data.offset >= restart && skip.keep(p) && mapped.contains(&p.stream))
        .collect();
    Ok(Ok(SeekStream {
        packets,
        pending,
        skip: Some(skip),
        mapped,
        stream_first,
    }))
}

/// The packets after a seek read from the cluster the `Cues` name instead of the whole file, or the input
/// handed back for the whole-file path ([`seek_packets`]) wherever this path cannot show that its answer is that one.
///
/// FFmpeg's demuxer (`matroska_read_seek`) picks the last index entry at or before the target (raised to the first
/// entry); when that is the last entry it reads clusters on from there, adding each key frame to the index, until an
/// entry after the target appears. It restarts at the entry's cluster and skips to the entry's time. The whole-file
/// path picks the last video key frame at or before the target among all key frames; the two agree where the Cues list
/// the video's key frames. This path reads from the chosen cue's cluster up to the first video key frame after the
/// target and serves only when what it read shows the same answer: the last key frame at or before the target is the
/// cue's own (time and cluster), the next one is the next cue's, the key frames read rise in time, and the first
/// packet read has its own time (a block without one takes the previous packet's). With the last cue the forward read
/// is the reference's own. Key frames before the cue's cluster are taken to be earlier than the cue, as the index does.
fn open_seek_stream(
    mut source: Box<dyn ByteSource>,
    probed: &MatroskaProbe,
    gate: &Gate<'_>,
    seek_us: i64,
    delay: usize,
) -> Result<std::result::Result<SeekStream, Box<dyn ByteSource>>> {
    let video = gate.video;
    let Some(start) = probed.probe.format.start_time else {
        return Ok(Err(source));
    };
    let Ok(file_start_us) = i64::try_from(start.ticks) else {
        return Ok(Err(source));
    };
    let raw_target = seek_target(seek_us, file_start_us, delay > 0, gate.tick_ns);
    let index = match video_cue_index(source.as_mut(), probed, video) {
        CueIndex::Entries(index) => index,
        CueIndex::Empty => return open_seek_from_start(source, probed, gate, raw_target),
        CueIndex::Unusable => return Ok(Err(source)),
    };
    let Some(&(first_time, _)) = index.first() else {
        return Ok(Err(source));
    };
    let target = raw_target.max(i128::from(first_time));
    let Some(chosen) = index.iter().rposition(|&(t, _)| i128::from(t) <= target) else {
        return Ok(Err(source));
    };
    let Some(&(cue_time, cue_at)) = index.get(chosen) else {
        return Ok(Err(source));
    };
    let next_cue = index.get(chosen + 1).copied();
    // E-AC-3: `btrt` holds the bit rate of the track's first frame in the file, read from the start.
    let mut stream_first = None;
    if gate.a.codec_id == "A_EAC3" {
        let mut from_start = MatroskaPacketStream::open(source, probed, &[gate.audio])?;
        let first = from_start.next_packet();
        source = from_start.into_source();
        match first {
            Ok(Some(p)) if p.stream == gate.audio => stream_first = Some(p),
            _ => return Ok(Err(source)),
        }
    }
    let (mut packets, first_cluster) = match MatroskaPacketStream::open_at(source, probed, &[], cue_at)? {
        Ok(opened) => opened,
        Err(source) => return Ok(Err(source)),
    };
    // A target before the first entry: the whole-file path takes the file's first key frame, which is the cue's only
    // when no cluster comes before the cue's.
    if raw_target < target && !first_cluster {
        return Ok(Err(packets.into_source()));
    }
    // Read ahead to the first video key frame after the target (or the end).
    let mut read: Vec<Packet> = Vec::new();
    let mut after: Option<Packet> = None;
    loop {
        if (read.len() as u64 + 1) * std::mem::size_of::<Packet>() as u64 > MAX_SEEK_READ_AHEAD {
            return Ok(Err(packets.into_source()));
        }
        let packet = match packets.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(_) => return Ok(Err(packets.into_source())),
        };
        read.push(packet);
        if packet.stream == video && packet.keyframe && i128::from(packet.pts.unwrap_or(packet.dts)) > target {
            after = Some(packet);
            break;
        }
    }
    let cluster_of = |offset: u64, starts: &[u64]| starts.iter().rev().find(|&&c| c <= offset).copied();
    let keys: Vec<(i64, u64)> = read
        .iter()
        .filter(|p| p.stream == video && p.keyframe)
        .map(|p| (p.pts.unwrap_or(p.dts), p.data.offset))
        .collect();
    let rising = keys.windows(2).all(|w| matches!(w, [a, b] if a.0 < b.0));
    // Raised to the first cue: the whole-file path raises the target to the file's first key frame instead, the first
    // one read here (the cue's cluster is the first); they agree when that key frame is the cue's.
    if raw_target < target && keys.first().map(|k| k.0) != Some(cue_time) {
        return Ok(Err(packets.into_source()));
    }
    let own_time = read.first().is_some_and(|p| p.pts.is_some());
    let Some(&(key_time, key_offset)) = keys.iter().rev().find(|&&(t, _)| i128::from(t) <= target) else {
        return Ok(Err(packets.into_source()));
    };
    let starts = packets.cluster_starts();
    let key_cluster = cluster_of(key_offset, starts);
    let agrees = match next_cue {
        // Not the last entry: the reference restarts at this cue, so the key frame must be the cue's own and the next
        // key frame the next cue's.
        Some((next_time, next_at)) => {
            key_time == cue_time
                && key_cluster == Some(cue_at)
                && after.is_some_and(|a| {
                    a.pts.unwrap_or(a.dts) == next_time && cluster_of(a.data.offset, starts) == Some(next_at)
                })
        }
        // The last entry: the reference reads on from it as this path did.
        None => key_time >= cue_time,
    };
    if !rising || !own_time || !agrees || has_leading_pictures(&read, video, key_time, key_offset) {
        return Ok(Err(packets.into_source()));
    }
    let Some(restart) = key_cluster else {
        return Ok(Err(packets.into_source()));
    };
    let mapped = [video, gate.audio];
    let mut skip = SeekSkip::new(video, key_time, seek_streams(probed), gate.only_audio());
    let pending = read
        .into_iter()
        .filter(|p| p.data.offset >= restart && skip.keep(p) && mapped.contains(&p.stream))
        .collect();
    Ok(Ok(SeekStream {
        packets,
        pending,
        skip: Some(skip),
        mapped,
        stream_first,
    }))
}

/// The remux of the whole file read first: every packet, then the timelines, then one interleaving sort.
fn open_batch(
    source: &mut dyn ByteSource,
    probed: &MatroskaProbe,
    gate: &Gate<'_>,
    seek_us: Option<i64>,
    offset_us: i64,
) -> Result<(MatroskaRemux, Vec<(usize, TrackInit)>)> {
    let (video, audio) = (gate.video, gate.audio);
    // A seek needs every track: a key block of any of them ends the skipping.
    let wanted = [video, audio];
    let mut packets_source = MatroskaPacketSource::open(source, if seek_us.is_some() { &[] } else { &wanted })?;
    let tick_ns = gate.tick_ns;

    // Decode order is file order, within a stream.
    let mut raw: Vec<Packet> = Vec::new();
    while let Some(p) = packets_source.next_packet()? {
        raw.push(p);
    }
    // The analysis reads the mapped streams (and others) from the start of the file, whatever `-ss` says.
    let mut mapped: Vec<Packet> = raw
        .iter()
        .copied()
        .filter(|p| p.stream == video || p.stream == audio)
        .collect();
    mapped.sort_by_key(|p| p.data.offset);
    let delay = gate.delay(&mapped, video)?;
    mp3_analysis_agrees(source, &mapped, gate, probed)?;
    drop(mapped);
    // Decode order is file order: the audio track's first packet in the file, for the stream's bit rate.
    let stream_first = raw.iter().find(|p| p.stream == audio).copied();
    if let Some(seek_us) = seek_us {
        let file_start_us = probed
            .probe
            .format
            .start_time
            .ok_or(Error::Unsupported("a file whose start time is not known"))?;
        let file_start_us = i64::try_from(file_start_us.ticks).map_err(|_| Error::Unsupported("start time"))?;
        raw = seek_packets(
            raw,
            &SeekPlan {
                video,
                seek_us,
                file_start_us,
                reorders: delay > 0,
                tick_ns,
                cluster_starts: packets_source.cluster_starts(),
                audio_streams: seek_streams(probed),
                only_audio: gate.only_audio(),
            },
        )?;
    } else {
        raw.retain(|p| p.stream == video || p.stream == audio);
    }
    // MP3 and FLAC: the samples of one frame come from the packets' headers (the demuxer's parser gives each packet the
    // length of its frame); `ffmpeg_mux.c` accumulates with the frame length the codec states (MP3: the header's; FLAC: none, each packet
    // is rescaled on its own, measured).
    let mut mp3_object_type = 0x6B;
    let mut mp3_samples: Option<u32> = None;
    let flac_entry = gate.flac_entry()?;
    if gate.mp3 {
        let first = raw
            .iter()
            .filter(|p| p.stream == audio)
            .min_by_key(|p| p.data.offset)
            .ok_or(Error::Unsupported("a mapped stream without packets"))?;
        let (samples, object_type) = gate.mp3_frame(source, first)?;
        mp3_samples = Some(samples);
        mp3_object_type = object_type;
    }
    let mut out: Vec<Packet> = Vec::with_capacity(raw.len());
    for stream in [video, audio] {
        let mut own: Vec<Packet> = raw.iter().copied().filter(|p| p.stream == stream).collect();
        own.sort_by_key(|p| p.data.offset);
        if own.is_empty() {
            return Err(Error::Unsupported("a mapped stream without packets"));
        }
        let mut timeline = gate.timeline(stream, delay, offset_us, own.iter().map(|p| p.duration))?;
        if let Some(samples) = mp3_samples
            && stream == audio
        {
            timeline.set_mp3_frame(samples, tick_ns)?;
        }
        for p in &own {
            out.push(timeline.push(source, p)?);
        }
    }
    // Interleave by decode time (cross-multiplied so the two scales compare exactly), file order on a tie.
    out.sort_by_key(|p| gate.order_key(p));
    let setups = gate.setups(source, &raw, stream_first, flac_entry, mp3_object_type)?;
    Ok((MatroskaRemux { packets: out, next: 0 }, setups))
}

/// What the gate settles about the two mapped tracks before any packet is read.
struct Gate<'a> {
    video: usize,
    audio: usize,
    v: &'a MatroskaTrack,
    a: &'a MatroskaTrack,
    payloads: Option<&'a MatroskaPayloads>,
    hevc: bool,
    vp9: bool,
    av1: bool,
    opus: bool,
    mp3: bool,
    flac: bool,
    audio_mapping: AudioMapping,
    /// Samples in one audio frame, as `av_get_audio_frame_duration2` knows them (0 where packets say it).
    frame_samples: u32,
    /// The frame duration `ffmpeg_mux.c` gives `av_rescale_delta` (0: every packet rescaled on its own).
    delta_samples: u32,
    /// The decoder's reorder depth: stated by the stream (`Ok`), or guessed from the packets (`Err`, with the depth the
    /// decoder derives from the level).
    stated: std::result::Result<u32, Option<u32>>,
    sample_rate: u32,
    channels: u16,
    width: u16,
    height: u16,
    tick_ns: u64,
    video_scale: u64,
    audio_scale: u64,
}

impl<'a> Gate<'a> {
    fn new(
        probed: &'a MatroskaProbe,
        video: usize,
        audio: usize,
        payloads: Option<&'a MatroskaPayloads>,
        audio_mapping: AudioMapping,
    ) -> Result<Self> {
        let (Some(v), Some(a)) = (probed.tracks.get(video), probed.tracks.get(audio)) else {
            return Err(Error::Unsupported("a mapped stream index the file does not have"));
        };
        if v.kind != StreamKind::Video || a.kind != StreamKind::Audio {
            return Err(Error::Unsupported("a mapped stream of the wrong kind"));
        }
        let hevc = v.codec_id == "V_MPEGH/ISO/HEVC";
        let vp9 = v.codec_id == "V_VP9";
        let av1 = v.codec_id == "V_AV1";
        let truehd = a.codec_id == "A_TRUEHD" && audio_mapping == AudioMapping::Transcode;
        if !(hevc || vp9 || av1 || v.codec_id == "V_MPEG4/ISO/AVC")
            || !(truehd
                || matches!(
                    a.codec_id.as_str(),
                    "A_AAC" | "A_AC3" | "A_EAC3" | "A_OPUS" | "A_MPEG/L3" | "A_FLAC" | "A_DTS"
                ))
        {
            return Err(Error::Unsupported(
                "a codec other than H.264 or HEVC video and AAC, AC-3, DTS, Opus, MP3 or FLAC audio",
            ));
        }
        if v.content_encoded || a.content_encoded {
            if payloads.is_none() {
                return Err(Error::Unsupported("a track whose frames have a content encoding"));
            }
            if (v.content_encoded && (vp9 || av1))
                || (a.content_encoded && !matches!(a.codec_id.as_str(), "A_AAC" | "A_AC3" | "A_DTS"))
            {
                return Err(Error::Unsupported(
                    "Matroska header stripping on an unverified remux codec",
                ));
            }
        }
        let aac = a.codec_id == "A_AAC";
        let opus = a.codec_id == "A_OPUS";
        let mp3 = a.codec_id == "A_MPEG/L3";
        let flac = a.codec_id == "A_FLAC";
        let (Some(vt), Some(at)) = (v.video.as_ref(), a.audio.as_ref()) else {
            return Err(Error::Unsupported("a track without its video or audio settings"));
        };
        if vt.display_width.is_some_and(|w| w != vt.width) || vt.display_height.is_some_and(|h| h != vt.height) {
            return Err(Error::Unsupported("a display size that differs from the coded size"));
        }
        // AAC-LC at the coded rate: an SBR/PS stream is changed by the decoder while probing.
        if aac {
            let asc = a
                .codec_private
                .get(..2)
                .ok_or(Error::Unsupported("an AAC track without its config"))?;
            let object_type = <[u8; 2]>::try_from(asc).ok().map(|b| u16::from_be_bytes(b) >> 11);
            if object_type != Some(2) || at.output_sampling_frequency.is_some() {
                return Err(Error::Unsupported("AAC that is not plain LC"));
            }
        }
        // Samples in one audio frame, as `av_get_audio_frame_duration2` knows them (`ffmpeg_mux.c` rescales with it).
        let frame_samples: u32 = match a.codec_id.as_str() {
            "A_AAC" => AAC_FRAME_SAMPLES,
            "A_AC3" | "A_EAC3" => 1536,
            "A_TRUEHD" => 40,
            // DTS: no frame length is known to `av_get_audio_frame_duration2`, and the stream's `frame_size` is 0.
            // Opus has no fixed frame: a packet without a duration is measured from its own header (`opus_packet_samples`).
            // MP3 and FLAC are read from the packets' headers once they are read.
            _ => 0,
        };
        // The frame duration `ffmpeg_mux.c` gives `av_rescale_delta`: none is known for Opus (no decoder frame size), so
        // every packet is rescaled on its own. The same holds for E-AC-3 (only AC-3 has a fixed frame length in
        // `libavcodec/utils.c`; measured at 44.1 kHz, where the durations alternate between 1544 and 1543).
        let delta_samples: u32 = if matches!(a.codec_id.as_str(), "A_OPUS" | "A_EAC3") {
            0
        } else {
            frame_samples
        };
        // The decoder's reorder depth: stated by the SPS (`Ok`), or guessed from the packets once they are read (`Err`, with
        // the depth the decoder derives from the level).
        let stated: std::result::Result<u32, Option<u32>> = if vp9 || av1 {
            // AV1 and VP9 reorder inside its frames (hidden frames in superframes), never across packets: the decoder states none.
            Ok(0)
        } else if hevc {
            // `has_b_frames` of the HEVC decoder is the SPS' `sps_max_num_reorder_pics` of the highest sub-layer.
            Ok(crate::hevc_sps::sps_of_hvcc(&v.codec_private)
                .ok()
                .flatten()
                .map(|sps| sps.num_reorder_pics)
                .ok_or(Error::Unsupported("an HEVC track without one readable SPS"))?)
        } else {
            let sps = crate::h264_sps::sps_of_avcc(&v.codec_private)
                .ok()
                .flatten()
                .ok_or(Error::Unsupported("an H.264 track without one readable SPS"))?;
            match sps.vui {
                Some(vui) if vui.bitstream_restriction => Ok(vui.num_reorder_frames.ok_or(Error::Unsupported(
                    "an H.264 stream whose stated reorder depth the decoder refuses",
                ))?),
                _ => Err(sps.derived_num_reorder_frames()),
            }
        };
        // The reference's demuxer states 48 kHz for every Opus track whatever its header says (an 8 kHz `SamplingFrequency` of
        // a file from a low-rate encoder gives a 48 kHz time scale; measured on `vp9_opus.webm`).
        let sample_rate = if opus { 48_000.0 } else { at.sampling_frequency };
        if !(sample_rate.is_finite() && sample_rate >= 1.0 && sample_rate.fract() == 0.0 && sample_rate <= 192_000.0) {
            return Err(Error::Unsupported("a sample rate that is not a whole number of Hz"));
        }
        let sample_rate = sample_rate as u32;
        let channels = u16::try_from(at.channels).map_err(|_| Error::Unsupported("channel count"))?;
        let width = u16::try_from(vt.width).map_err(|_| Error::Unsupported("picture size"))?;
        let height = u16::try_from(vt.height).map_err(|_| Error::Unsupported("picture size"))?;
        let tick_ns = probed.timestamp_scale.max(1);
        Ok(Self {
            video,
            audio,
            v,
            a,
            payloads,
            hevc,
            vp9,
            av1,
            opus,
            mp3,
            flac,
            audio_mapping,
            frame_samples,
            delta_samples,
            stated,
            sample_rate,
            channels,
            width,
            height,
            tick_ns,
            video_scale: video_timescale(tick_ns),
            audio_scale: u64::from(sample_rate),
        })
    }

    fn only_audio(&self) -> Option<usize> {
        (self.audio_mapping == AudioMapping::Cut).then_some(self.audio)
    }

    /// The reorder depth: the stated one, or the one guessed from the video packets of `raw` (packets from the start of
    /// the file: at least the first [`GUESS_READ_PICTURES`] video packets, or every one the file has).
    fn delay(&self, raw: &[Packet], video: usize) -> Result<usize> {
        let delay = match self.stated {
            Ok(depth) => usize::try_from(depth).unwrap_or(usize::MAX),
            Err(limit) => {
                // The stream analysis decodes from the start of the file, whatever `-ss` says.
                let mut decode_order: Vec<&Packet> = raw.iter().filter(|p| p.stream == video).collect();
                decode_order.sort_by_key(|p| p.data.offset);
                let pts: Vec<i64> = decode_order.iter().map(|p| p.pts.unwrap_or(p.dts)).collect();
                guessed_depth(&pts, limit)?
            }
        };
        if delay > MAX_REORDER_DELAY {
            return Err(Error::Unsupported("a reorder depth above the reference's limit"));
        }
        Ok(delay)
    }

    /// MP3: the samples of every frame and the `esds` object type, from the header of the stream's first packet `first`.
    fn mp3_frame(&self, source: &mut dyn ByteSource, first: &Packet) -> Result<(u32, u8)> {
        let header = mpeg_header(source, first.data)?;
        if header.sample_rate != self.sample_rate || header.layer != 3 {
            return Err(Error::Unsupported(
                "an MP3 track whose frames differ from its stated rate or layer",
            ));
        }
        Ok((
            u32::from(header.samples_per_frame),
            if header.version_id == 3 { 0x6B } else { 0x69 },
        ))
    }

    fn flac_entry(&self) -> Result<Option<Vec<u8>>> {
        if !self.flac {
            return Ok(None);
        }
        // The encoder writes the sample entry afterwards. The packet clock still uses the input rate.
        if self.audio_mapping == AudioMapping::Transcode {
            return Ok(Some(Vec::new()));
        }
        Ok(Some(super::mkv_audio::flac_entry(
            &self.a.codec_private,
            u32::from(self.channels),
            self.sample_rate,
        )?))
    }

    /// The timeline of one mapped stream; `durations` are its packets' durations in file order (the video's estimate
    /// steps by the first that is not 0).
    fn timeline(
        &self,
        stream: usize,
        delay: usize,
        offset_us: i64,
        durations: impl IntoIterator<Item = u32>,
    ) -> Result<Timeline> {
        let overflow = || Error::Unsupported("a timestamp that does not fit");
        let tick_ns = self.tick_ns;
        let offset_ticks =
            i64::try_from(rescale_nearest(i128::from(offset_us), 1000, i128::from(tick_ns))).map_err(|_| overflow())?;
        let video = if stream == self.video {
            let (average, _) = self
                .v
                .default_duration_ns
                .and_then(crate::frame_rate::matroska)
                .ok_or(Error::Unsupported("a video track without a frame period"))?;
            // `ds->dts = −video_delay × AV_TIME_BASE / av_q2d(avg_frame_rate)`, truncated to an integer.
            Some(VideoDts::new(
                delay,
                Estimate {
                    start_us: estimate_start_us(delay, average.num, average.den),
                    step_us: estimate_step_us(durations, tick_ns)?,
                    tick_ns,
                },
            ))
        } else {
            None
        };
        // The demuxer gives an audio packet without a duration the length of one frame, rounded down to ticks.
        let audio_ticks = i64::try_from(
            u128::from(self.frame_samples) * 1_000_000_000 / u128::from(self.sample_rate) / u128::from(tick_ns),
        )
        .map_err(|_| overflow())?;
        Ok(Timeline {
            stream,
            timescale: if stream == self.video {
                self.video_scale
            } else {
                self.audio_scale
            },
            tick_ns,
            offset_ticks,
            video,
            audio_ticks,
            delta_samples: self.delta_samples,
            opus: self.opus,
            flac: self.flac,
            sample_rate: self.sample_rate,
            mp3: None,
            last_delta: None,
            last_dts: i64::MIN,
        })
    }

    /// The interleaving order: decode time (cross-multiplied so the two scales compare exactly), file order on a tie.
    fn order_key(&self, p: &Packet) -> (i128, u64) {
        let scale = if p.stream == self.video {
            self.video_scale
        } else {
            self.audio_scale
        };
        (i128::from(p.dts) * 1_000_000_000 / i128::from(scale), p.data.offset)
    }

    /// The two tracks' init descriptions; `raw` holds at least the first packets of both streams. `stream_first` is the
    /// audio track's first packet in the file when `raw` starts later (after a seek).
    fn setups(
        &self,
        source: &mut dyn ByteSource,
        raw: &[Packet],
        stream_first: Option<Packet>,
        flac_entry: Option<Vec<u8>>,
        mp3_object_type: u8,
    ) -> Result<Vec<(usize, TrackInit)>> {
        let (video, audio, v, a) = (self.video, self.audio, self.v, self.a);
        let vt = v
            .video
            .as_ref()
            .ok_or(Error::Unsupported("a track without its video or audio settings"))?;
        let base = |track_id: u32, handler, timescale: u64, track: &MatroskaTrack, width, height, entry| {
            Ok::<_, Error>(TrackInit {
                track_id,
                handler,
                timescale: u32::try_from(timescale).map_err(|_| Error::Unsupported("time scale"))?,
                duration: 0,
                language: language(track),
                width,
                height,
                width_fraction: 0,
                sample_entry: entry,
                edits: Vec::new(),
            })
        };
        let audio_entry = match a.codec_id.as_str() {
            "A_AAC" => mp4a_entry(a, 2, self.channels, self.sample_rate)?,
            "A_AC3" | "A_EAC3" => {
                let bytes = first_ac3_packets(source, raw, audio, self.payloads)?;
                let views: Vec<&[u8]> = bytes.iter().map(Vec::as_slice).collect();
                if a.codec_id == "A_AC3" {
                    super::mkv_audio::ac3_entry(&views)?.0
                } else {
                    let first = stream_first
                        .map(|p| first_ac3_packets(source, &[p], audio, self.payloads))
                        .transpose()?;
                    let first = first.as_ref().and_then(|bytes| bytes.first()).map(Vec::as_slice);
                    super::mkv_audio::eac3_entry(&views, first)?.0
                }
            }
            "A_MPEG/L3" => super::mkv_audio::mp3_entry(u32::from(self.channels), self.sample_rate, mp3_object_type)?,
            "A_FLAC" => flac_entry.ok_or(Error::Unsupported("a FLAC track without its header"))?,
            "A_TRUEHD" => Vec::new(),
            "A_DTS" => super::mkv_audio::dts_stand_in_entry(u32::from(self.channels), self.sample_rate)?,
            _ => super::mkv_audio::opus_entry(&a.codec_private)?,
        };
        Ok(vec![
            (
                video,
                base(
                    1,
                    Handler::Video,
                    self.video_scale,
                    v,
                    self.width,
                    self.height,
                    if self.av1 {
                        av1_entry(
                            &v.codec_private,
                            &first_video_bytes(source, raw, video)?,
                            self.width,
                            self.height,
                        )?
                    } else if self.vp9 {
                        vp9_entry(
                            &first_vp9_frame(source, raw, video)?,
                            &vt.signal,
                            self.width,
                            self.height,
                        )?
                    } else {
                        video_entry(&v.codec_private, self.hevc, self.width, self.height)?
                    },
                )?,
            ),
            (audio, base(2, Handler::Audio, self.audio_scale, a, 0, 0, audio_entry)?),
        ])
    }
}

/// The decode times of the video in decode order (see [`video_dts`]), one packet at a time.
struct VideoDts {
    buffer: Vec<Option<i64>>,
    estimate: Estimate,
    /// The next estimated decode time in microseconds, once the first packet has set its start.
    estimated: Option<i64>,
}

impl VideoDts {
    fn new(delay: usize, estimate: Estimate) -> Self {
        // The window holds `Option`s: `None` (the reference's `AV_NOPTS_VALUE`) sorts before every time.
        Self {
            buffer: vec![None; delay + 1],
            estimate,
            estimated: None,
        }
    }

    fn next(&mut self, p: i64) -> Result<i64> {
        let overflow = || Error::Unsupported("a timestamp that does not fit");
        let estimated = match self.estimated {
            Some(estimated) => estimated,
            None => {
                // `ist_dts_update`: the first packet's presentation time (in microseconds, rounded) is added to the
                // start once.
                let first_us = rescale_nearest(i128::from(p), i128::from(self.estimate.tick_ns), 1000);
                i64::try_from(first_us)
                    .ok()
                    .and_then(|first| self.estimate.start_us.checked_add(first))
                    .ok_or_else(overflow)?
            }
        };
        self.estimated = Some(estimated);
        self.buffer.remove(0);
        let at = self.buffer.partition_point(|&x| x < Some(p));
        self.buffer.insert(at, Some(p));
        match self.buffer.first().copied().flatten() {
            Some(dts) => Ok(dts),
            None => {
                let ticks = rescale_nearest(i128::from(estimated), 1000, i128::from(self.estimate.tick_ns));
                self.estimated = Some(estimated.checked_add(self.estimate.step_us).ok_or_else(overflow)?);
                i64::try_from(ticks).map_err(|_| overflow())
            }
        }
    }
}

/// One mapped stream's packets turned into the reference's output timeline, in decode (file) order.
struct Timeline {
    stream: usize,
    timescale: u64,
    tick_ns: u64,
    offset_ticks: i64,
    /// The decode times of a video stream; `None` for the audio.
    video: Option<VideoDts>,
    audio_ticks: i64,
    delta_samples: u32,
    opus: bool,
    flac: bool,
    sample_rate: u32,
    /// MP3: the samples of every frame.
    mp3: Option<u32>,
    last_delta: Option<i64>,
    last_dts: i64,
}

impl Timeline {
    fn set_mp3_frame(&mut self, samples: u32, tick_ns: u64) -> Result<()> {
        self.mp3 = Some(samples);
        self.delta_samples = samples;
        self.audio_ticks =
            i64::try_from(u128::from(samples) * 1_000_000_000 / u128::from(self.sample_rate) / u128::from(tick_ns))
                .map_err(|_| Error::Unsupported("a timestamp that does not fit"))?;
        Ok(())
    }

    /// The output packet of `p`, the next packet of this stream in file order.
    fn push(&mut self, source: &mut dyn ByteSource, p: &Packet) -> Result<Packet> {
        let overflow = || Error::Unsupported("a timestamp that does not fit");
        let (tick_ns, timescale) = (self.tick_ns, self.timescale);
        let pts_tick = p
            .pts
            .unwrap_or(p.dts)
            .checked_add(self.offset_ticks)
            .ok_or_else(overflow)?;
        let (dts, pts, duration) = if let Some(video) = self.video.as_mut() {
            let dts_tick = video.next(pts_tick)?;
            (
                rescale(dts_tick, tick_ns, timescale).ok_or_else(overflow)?,
                rescale(pts_tick, tick_ns, timescale).ok_or_else(overflow)?,
                rescale(i64::from(p.duration), tick_ns, timescale).ok_or_else(overflow)?,
            )
        } else {
            // MP3 goes through the demuxer's parser, which gives every packet the length of its frame whatever a block
            // states (measured: the last block of a file states a shorter one, the reference writes the full frame).
            let ticks = if let Some(frame_samples) = self.mp3 {
                let header = mpeg_header(source, p.data)?;
                if u32::from(header.samples_per_frame) != frame_samples {
                    return Err(Error::Unsupported("MP3 frames of different lengths"));
                }
                self.audio_ticks
            } else if p.duration != 0 {
                i64::from(p.duration)
            } else if self.opus {
                opus_packet_ticks(source, p.data, tick_ns)?
            } else if self.flac {
                flac_packet_ticks(source, p.data, self.sample_rate, tick_ns)?
            } else {
                self.audio_ticks
            };
            let dts = rescale_delta(
                pts_tick,
                tick_ns,
                timescale,
                i64::from(self.delta_samples),
                &mut self.last_delta,
            )
            .ok_or_else(overflow)?;
            (dts, dts, rescale(ticks, tick_ns, timescale).ok_or_else(overflow)?)
        };
        // `ffmpeg_mux.c`: a decode time not after the previous one is moved to one past it.
        let last_dts = self.last_dts;
        let (dts, pts) = if last_dts != i64::MIN && dts <= last_dts {
            (last_dts + 1, if pts >= dts { pts.max(last_dts + 1) } else { pts })
        } else {
            (dts, pts)
        };
        self.last_dts = dts;
        Ok(Packet {
            stream: self.stream,
            dts,
            pts: Some(pts),
            duration: u32::try_from(duration).map_err(|_| overflow())?,
            keyframe: p.keyframe,
            data: p.data,
        })
    }
}

/// The streaming remux: the packets of both streams in file order through their timelines, merged by
/// [`Gate::order_key`]. Each stream's output keys rise strictly (decode times rise, offsets rise), so taking the smaller
/// head of the two queues gives the batch path's sorted order without the whole file.
struct StreamingRemux {
    packets: SeekStream,
    /// Packets read but not yet through their timeline (the head read at open time first).
    queued: std::collections::VecDeque<Packet>,
    ended: bool,
    video: Timeline,
    audio: Timeline,
    out_video: std::collections::VecDeque<Packet>,
    out_audio: std::collections::VecDeque<Packet>,
}

impl StreamingRemux {
    /// Moves one more read packet through its timeline; false at the end of the file.
    fn advance(&mut self) -> Result<bool> {
        let packet = match self.queued.pop_front() {
            Some(p) => p,
            None if self.ended => return Ok(false),
            None => match self.packets.next_packet()? {
                Some(p) => p,
                None => {
                    self.ended = true;
                    return Ok(false);
                }
            },
        };
        let source = self.packets.packets.source_mut();
        if packet.stream == self.video.stream {
            let out = self.video.push(source, &packet)?;
            self.out_video.push_back(out);
        } else if packet.stream == self.audio.stream {
            let out = self.audio.push(source, &packet)?;
            self.out_audio.push_back(out);
        }
        let held = (self.out_video.len() + self.out_audio.len()) as u64;
        if held.saturating_mul(std::mem::size_of::<Packet>() as u64) > MAX_PROBE_MEMORY_PER_FILE {
            return Err(Malformed::new(packet.data.offset, "packets above the memory limit").into());
        }
        Ok(true)
    }

    fn key(&self, p: &Packet) -> (i128, u64) {
        let scale = if p.stream == self.video.stream {
            self.video.timescale
        } else {
            self.audio.timescale
        };
        (i128::from(p.dts) * 1_000_000_000 / i128::from(scale), p.data.offset)
    }
}

impl PacketSource for StreamingRemux {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        // Both heads are needed to choose, unless a stream has ended.
        while (self.out_video.is_empty() || self.out_audio.is_empty()) && self.advance()? {}
        let take_video = match (self.out_video.front(), self.out_audio.front()) {
            (Some(v), Some(a)) => self.key(v) < self.key(a),
            (Some(_), None) => true,
            (None, _) => false,
        };
        Ok(if take_video {
            self.out_video.pop_front()
        } else {
            self.out_audio.pop_front()
        })
    }
}

/// The samples at 48 kHz of the one Opus packet shape the reference was measured on (`corpus/golden/fixtures-hls/
/// README-opus-nobd.md`): a packet without `BlockDuration` gets 960 samples (20 ms) in the muxer's output. Read from the
/// packet's own table-of-contents bytes (RFC 6716 section 3.1), not assumed: 20 ms frames in one frame, two frames of
/// 10 ms or a code-3 packet whose frames add up to 20 ms. Any other length is `None`, so it is not served.
fn opus_packet_samples(head: &[u8]) -> Option<u32> {
    let toc = *head.first()?;
    let config = toc >> 3;
    // Frame length in tenths of a millisecond: SILK 10/20/40/60 ms, hybrid 10/20 ms, CELT 2.5/5/10/20 ms.
    let frame_tenths: u32 = match config {
        0..=11 => match config % 4 {
            0 => 100,
            1 => 200,
            2 => 400,
            _ => 600,
        },
        12..=15 => {
            if config % 2 == 0 {
                100
            } else {
                200
            }
        }
        _ => match config % 4 {
            0 => 25,
            1 => 50,
            2 => 100,
            _ => 200,
        },
    };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u32::from(*head.get(1)? & 0x3F),
    };
    let samples = frame_tenths.checked_mul(frames)?.checked_mul(48)? / 10;
    (samples == OPUS_MEASURED_SAMPLES).then_some(samples)
}

/// The MPEG audio header at the start of a packet.
fn mpeg_header(
    source: &mut dyn ByteSource,
    data: super::session::ByteRange,
) -> Result<crate::mpeg_audio_header::MpegAudioHeader> {
    let mut head = [0u8; 4];
    source.read_exact_at(data.offset, &mut head)?;
    crate::mpeg_audio_header::parse(&head).map_err(|_| Error::Unsupported("an MP3 packet without a frame header"))
}

/// The samples in a FLAC frame, from its header (`flac_parser`'s block size): the code in the top four bits of the third
/// byte, with the 8- or 16-bit size that follows the UTF-8 coded frame number for codes 6 and 7.
pub(super) fn flac_frame_samples(head: &[u8]) -> Option<u32> {
    if head.first() != Some(&0xFF) || !matches!(head.get(1), Some(0xF8 | 0xF9)) {
        return None;
    }
    let code = head.get(2)? >> 4;
    let number_len = match head.get(4)? {
        b if b & 0x80 == 0 => 1,
        b if b & 0xE0 == 0xC0 => 2,
        b if b & 0xF0 == 0xE0 => 3,
        b if b & 0xF8 == 0xF0 => 4,
        b if b & 0xFC == 0xF8 => 5,
        b if b & 0xFE == 0xFC => 6,
        0xFE => 7,
        _ => return None,
    };
    match code {
        1 => Some(192),
        2..=5 => Some(576 << (code - 2)),
        6 => Some(u32::from(*head.get(4 + number_len)?) + 1),
        7 => Some(
            u32::from(u16::from_be_bytes([
                *head.get(4 + number_len)?,
                *head.get(5 + number_len)?,
            ])) + 1,
        ),
        8..=15 => Some(256 << (code - 8)),
        _ => None,
    }
}

/// The duration in ticks of a FLAC packet, from its frame header.
fn flac_packet_ticks(
    source: &mut dyn ByteSource,
    data: super::session::ByteRange,
    rate: u32,
    tick_ns: u64,
) -> Result<i64> {
    let mut head = [0u8; 16];
    let len = usize::try_from(data.size)
        .map_err(|_| Error::Unsupported("packet size"))?
        .min(head.len());
    let (read, _) = head.split_at_mut(len);
    source.read_exact_at(data.offset, read)?;
    let samples = flac_frame_samples(read).ok_or(Error::Unsupported("a FLAC packet without a frame header"))?;
    i64::try_from(u128::from(samples) * 1_000_000_000 / u128::from(rate) / u128::from(tick_ns))
        .map_err(|_| Error::Unsupported("a timestamp that does not fit"))
}

/// The duration in ticks of an Opus packet that has no `BlockDuration`, read from its first two bytes.
fn opus_packet_ticks(source: &mut dyn ByteSource, data: super::session::ByteRange, tick_ns: u64) -> Result<i64> {
    let unmeasured = Error::Unsupported("an Opus packet without a duration that is not 20 ms");
    let mut head = [0u8; 2];
    let len = usize::try_from(data.size)
        .map_err(|_| Error::Unsupported("packet size"))?
        .min(head.len());
    let (read, _) = head.split_at_mut(len);
    source.read_exact_at(data.offset, read)?;
    let samples = opus_packet_samples(read).ok_or(unmeasured)?;
    i64::try_from(u128::from(samples) * 1_000_000_000 / 48_000 / u128::from(tick_ns.max(1)))
        .map_err(|_| Error::Unsupported("a timestamp that does not fit"))
}

/// The first AC-3 or E-AC-3 packets of stream `audio` in file order, as the sample entry looks at them; a packet larger
/// than one sync frame is [`Error::Unsupported`] before anything is allocated for it.
fn first_ac3_packets(
    source: &mut dyn ByteSource,
    raw: &[Packet],
    audio: usize,
    payloads: Option<&MatroskaPayloads>,
) -> Result<Vec<Vec<u8>>> {
    let mut first: Vec<&Packet> = raw.iter().filter(|p| p.stream == audio).collect();
    first.sort_by_key(|p| p.data.offset);
    let mut bytes = Vec::new();
    let no_prefix = MatroskaPayloads::default();
    let payloads = payloads.unwrap_or(&no_prefix);
    for p in first.into_iter().take(super::mkv_audio::AC3_PACKETS_SEEN) {
        let size = payloads.restored_size(p)?;
        if u64::from(size) > super::mkv_audio::MAX_AC3_PACKET_BYTES {
            return Err(Error::Unsupported("an AC-3 packet larger than one sync frame"));
        }
        bytes.push(payloads.read_frame(source, p)?);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn flac_frame_samples_reads_the_block_size_code() {
        // Block size codes 5 (576 << 3) and 12 (256 << 4), 1-byte frame number.
        assert_eq!(super::flac_frame_samples(&[0xFF, 0xF8, 0x59, 0x18, 0x00]), Some(4608));
        assert_eq!(super::flac_frame_samples(&[0xFF, 0xF8, 0xC9, 0x18, 0x00]), Some(4096));
        // Code 6: the 8-bit size after the frame number, minus one, plus one.
        assert_eq!(
            super::flac_frame_samples(&[0xFF, 0xF9, 0x69, 0x18, 0x00, 0x62]),
            Some(99)
        );
        // Code 7: 16 bits, a two-byte frame number.
        assert_eq!(
            super::flac_frame_samples(&[0xFF, 0xF8, 0x79, 0x18, 0xC2, 0x80, 0x01, 0x2B]),
            Some(300)
        );
        assert_eq!(super::flac_frame_samples(&[0xFF, 0xF8, 0x09, 0x18, 0x00]), None);
        assert_eq!(super::flac_frame_samples(&[0x00, 0xF8, 0xC9, 0x18, 0x00]), None);
        assert_eq!(super::flac_frame_samples(&[0xFF, 0xF8]), None);
    }

    use super::*;
    use crate::remux::session::ByteRange;

    fn packet(stream: usize, offset: u64, size: u32) -> Packet {
        Packet {
            stream,
            dts: 0,
            pts: None,
            duration: 0,
            keyframe: true,
            data: ByteRange { offset, size },
        }
    }

    #[test]
    fn first_ac3_packets_refuses_a_packet_larger_than_one_sync_frame_before_reading_it() {
        let data = vec![0x0Bu8; 8192];
        let mut source = crate::source::SliceSource::new(&data);
        let fits = [packet(1, 4, 4096), packet(0, 0, 2), packet(1, 0, 4)];
        let bytes = first_ac3_packets(&mut source, &fits, 1, None).expect("in the limit");
        assert_eq!(bytes.iter().map(Vec::len).collect::<Vec<_>>(), [4, 4096]);
        // u32::MAX would be a 4 GiB allocation without the limit.
        for size in [4097, u32::MAX] {
            assert!(matches!(
                first_ac3_packets(&mut source, &[packet(1, 0, size)], 1, None),
                Err(Error::Unsupported("an AC-3 packet larger than one sync frame"))
            ));
        }
    }

    /// The depth the decoder guesses from the picture order (presentation order here), with its three refusals.
    #[test]
    fn guessed_depth_follows_the_decoders_count_and_refuses_what_is_not_certain() {
        // I P B (x264 `-bf 1`): the B is displayed before one picture decoded earlier.
        let one = [0, 2, 1, 4, 3, 6, 5, 8, 7];
        assert_eq!(guessed_depth(&one, Some(9)).ok(), Some(1));
        // I P Bref b b with a pyramid: the second B comes after two pictures displayed later.
        let two = [0, 4, 2, 1, 3, 8, 6, 5, 7];
        assert_eq!(guessed_depth(&two, None).ok(), Some(2));
        // No reordering: the decoder may still choose 1 (a B slice, a gap in the picture order counts).
        assert!(guessed_depth(&[0, 1, 2, 3, 4, 5, 6, 7], Some(9)).is_err());
        // The deepest reordering comes after the 7 pictures the analysis is sure to decode.
        let late = [0, 2, 1, 4, 3, 6, 5, 11, 9, 8, 10];
        assert_eq!(guessed_depth(&late[..7], None).ok(), Some(1));
        assert!(guessed_depth(&late, None).is_err());
        // Deeper reordering only after the pictures the analysis can decode does not change the guess.
        let mut beyond: Vec<i64> = std::iter::once(0)
            .chain((0..40).flat_map(|k| [2 * k + 2, 2 * k + 1]))
            .collect();
        beyond.truncate(GUESS_READ_PICTURES);
        beyond.extend([1000, 1004, 1002, 1001, 1003]);
        assert_eq!(guessed_depth(&beyond, None).ok(), Some(1));
        // Deeper than the level's derived depth: the analysis stops at the derived one.
        assert!(guessed_depth(&two, Some(1)).is_err());
        // 16 earlier pictures displayed later: the decoder resets its count ("Invalid POC").
        let mut reset: Vec<i64> = (1..=16).collect();
        reset.push(0);
        assert!(guessed_depth(&reset, None).is_err());
    }

    /// An MPEG-1 Layer III frame header at 44.1 kHz, stereo: `index` 9 is 128 kb/s, 7 is 96 kb/s.
    fn mp3_header(index: u8) -> [u8; 4] {
        [0xFF, 0xFB, index << 4, 0x00]
    }

    /// only the frames in the first [`MP3_ANALYSIS_BYTES`] of the mapped streams' packets must agree; a frame
    /// with another rate after them is not read.
    #[test]
    fn mp3_analysis_rate_reads_only_the_frames_the_analysis_can_parse() {
        let mut data = Vec::new();
        for index in [9, 9, 7] {
            data.extend_from_slice(&mp3_header(index));
        }
        let mut source = crate::source::SliceSource::new(&data);
        let audio = |offset: u64| packet(1, offset, 4);
        let video = |offset: u64, size: u32| packet(0, offset, size);
        // 128 kb/s, 128 kb/s, then a video packet that fills the window, then 96 kb/s.
        let late = [
            audio(0),
            audio(4),
            video(100, u32::try_from(MP3_ANALYSIS_BYTES).expect("fits")),
            audio(8),
        ];
        assert_eq!(mp3_analysis_rate(&mut source, &late, 1).ok(), Some(Some(128_000)));
        // The same 96 kb/s frame inside the window.
        let early = [audio(0), audio(4), video(100, 1000), audio(8)];
        assert!(mp3_analysis_rate(&mut source, &early, 1).is_err());
        // No MP3 frame read: no rate.
        assert_eq!(mp3_analysis_rate(&mut source, &[video(100, 10)], 1).ok(), Some(None));
    }

    #[test]
    fn rescale_rounds_to_nearest_and_away_from_zero_on_a_half() {
        assert_eq!(rescale(100, 1_000_000, 16_000), Some(1_600));
        assert_eq!(rescale(1, 1_000_000, 44_100), Some(44)); // 44.1
        assert_eq!(rescale(-1, 1_000_000, 500), Some(-1)); // -0.5
        assert_eq!(rescale(1, 1_000_000, 500), Some(1));
        assert_eq!(rescale(i64::MAX, 1_000_000_000, 90_000), None);
    }

    #[test]
    fn rescale_delta_keeps_the_sample_count_while_the_tick_agrees() {
        // 44.1 kHz audio in 1 ms ticks, 1024 samples per packet: the reference's output for the first packets.
        let mut last = None;
        let out: Vec<i64> = [-23, 0, 23, 46, 70, 93]
            .iter()
            .map(|&t| rescale_delta(t, 1_000_000, 44_100, 1024, &mut last).expect("fits"))
            .collect();
        assert_eq!(out, [-1014, 10, 1034, 2051, 3075, 4099]);
    }

    #[test]
    fn video_timescale_doubles_until_it_reaches_ten_thousand() {
        assert_eq!(video_timescale(1_000_000), 16_000);
        assert_eq!(video_timescale(100_000), 10_000);
        assert_eq!(video_timescale(1_000), 1_000_000);
    }

    fn estimate(period_ms: i64, fps: (u64, u64), delay: usize) -> Estimate {
        Estimate {
            start_us: estimate_start_us(delay, fps.0, fps.1),
            step_us: period_ms * 1000,
            tick_ns: 1_000_000,
        }
    }

    fn dts(pts: &[i64], delay: usize, estimate: &Estimate) -> Vec<i64> {
        video_dts(pts, delay, estimate).expect("fits")
    }

    #[test]
    fn video_dts_without_reorder_equals_pts() {
        assert_eq!(dts(&[0, 40, 80], 0, &estimate(40, (25, 1), 0)), [0, 40, 80]);
    }

    #[test]
    fn video_dts_delays_by_the_reorder_depth() {
        // Two frames, depth 2, 100 ms each: the reference's golden for h264_aac.mkv.
        assert_eq!(dts(&[0, 100], 2, &estimate(100, (10, 1), 2)), [-200, -100]);
        // I P B decode order with pts 0, 80, 40 and depth 1.
        assert_eq!(dts(&[0, 80, 40], 1, &estimate(40, (25, 1), 1)), [-40, 0, 40]);
        // 30 fps in 1 ms ticks, depth 2: -67 and -34 (measured: ffmpeg_demux's estimate, packet duration 33 ms).
        assert_eq!(dts(&[0, 133, 67, 33], 2, &estimate(33, (30, 1), 2))[..3], [-67, -34, 0]);
        // 24/1.001 fps, depth 2: -83 and -42; depth 1 at 30 fps: -33.
        assert_eq!(
            dts(&[0, 167, 83, 42], 2, &estimate(41, (24_000, 1001), 2))[..3],
            [-83, -42, 0]
        );
        assert_eq!(dts(&[0, 67, 33], 1, &estimate(33, (30, 1), 1))[..2], [-33, 0]);
    }

    #[test]
    fn video_dts_overflow_is_an_error_not_zero() {
        let hostile = Estimate {
            start_us: i64::MAX,
            step_us: 1000,
            tick_ns: 1_000_000,
        };
        assert!(video_dts(&[0, 40], 2, &hostile).is_err());
        let first_far = Estimate {
            start_us: 0,
            step_us: 1000,
            tick_ns: 1_000_000,
        };
        assert!(video_dts(&[i64::MAX, 0], 1, &first_far).is_err());
        let wide_step = Estimate {
            start_us: 0,
            step_us: i64::MAX,
            tick_ns: 1_000_000,
        };
        assert!(video_dts(&[0, 40, 80], 2, &wide_step).is_err());
    }

    #[test]
    fn estimate_start_us_truncates_toward_zero() {
        assert_eq!(estimate_start_us(2, 24_000, 1001), -83_416);
        assert_eq!(estimate_start_us(1, 30, 1), -33_333);
        assert_eq!(estimate_start_us(0, 25, 1), 0);
    }

    #[test]
    fn estimate_step_us_takes_the_first_packet_with_a_duration() {
        assert_eq!(estimate_step_us([0, 0, 40], 1_000_000).expect("fits"), 40_000);
        assert_eq!(estimate_step_us([33, 40], 1_000_000).expect("fits"), 33_000);
        assert_eq!(estimate_step_us([0, 0], 1_000_000).expect("fits"), 0);
        assert_eq!(estimate_step_us([u32::MAX], u64::MAX).ok(), None);
    }

    #[test]
    fn opus_packet_samples_serves_only_the_measured_twenty_milliseconds() {
        // CELT 20 ms (config 19) in one frame, SILK 20 ms (config 1), hybrid 20 ms (config 13), CELT 10 ms twice.
        assert_eq!(opus_packet_samples(&[19 << 3]), Some(960));
        assert_eq!(opus_packet_samples(&[1 << 3]), Some(960));
        assert_eq!(opus_packet_samples(&[13 << 3]), Some(960));
        assert_eq!(opus_packet_samples(&[(18 << 3) | 1]), Some(960));
        // Code 3: two 10 ms frames; a missing count byte; other lengths.
        assert_eq!(opus_packet_samples(&[(18 << 3) | 3, 2]), Some(960));
        assert_eq!(opus_packet_samples(&[(18 << 3) | 3]), None);
        assert_eq!(opus_packet_samples(&[18 << 3]), None, "one 10 ms frame");
        assert_eq!(opus_packet_samples(&[3 << 3]), None, "one 60 ms frame");
        assert_eq!(opus_packet_samples(&[]), None);
    }

    #[test]
    fn opus_packet_ticks_reads_the_header_and_refuses_other_lengths() {
        let mut source = crate::source::SliceSource::new(&[0xFF, 19 << 3, 0, 0]);
        let at = |offset, size| super::super::session::ByteRange { offset, size };
        assert_eq!(opus_packet_ticks(&mut source, at(1, 3), 1_000_000).ok(), Some(20));
        assert!(
            opus_packet_ticks(&mut source, at(0, 0), 1_000_000).is_err(),
            "empty packet"
        );
        assert!(
            opus_packet_ticks(&mut source, at(0, 1), 1_000_000).is_err(),
            "0xFF: code 3 with no count"
        );
    }
}
