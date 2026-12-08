// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The HLS run with MPEG-TS segments (TS-05): Jellyfin's `-hls_segment_type mpegts` line, copied H.264/HEVC video and
//! AAC/AC-3/E-AC-3 audio. Behaviour reference: `libavformat/hlsenc.c` (the segment cuts, `hls_start`, the playlist),
//! `fftools/ffmpeg_mux.c` (`mux_fixup_ts`), read for the rules; the muxer itself is [`crate::ts_mux`].
//!
//! Per packet, in the source's order:
//! 1. **The 90 kHz clock.** The HLS muxer's streams take the MPEG-TS muxer's time base, 1/90000, so the command line
//!    tool rescales every packet to it (`av_rescale_q`, to nearest): video pts, dts and duration; audio dts and
//!    duration, with pts set to the dts (`av_rescale_delta` for a copied audio stream, which for the sources served
//!    here, whose audio ticks are samples, is the plain rescale). Then `mux_fixup_ts`'s repairs: a dts above the pts
//!    takes the median of pts, dts and the last dts + 1, and a dts that does not increase becomes the last dts + 1.
//! 2. **The cut** ([`Segmenter`], the same rule as the fMP4 run) on the 90 kHz pts. At a cut the muxer writes the audio
//!    frames it still holds (`av_write_frame(oc, NULL)`), the bytes so far are the segment, and the next segment starts
//!    with the SDT, PAT and PMT again (`hls_start` sets `mpegts_flags resend_headers`; the table periods are
//!    `INT_MAX / 2 − 1` seconds, so no other retransmission happens).
//! 3. **The MPEG-TS muxer's own `avoid_negative_ts`.** `-avoid_negative_ts disabled` reaches only the HLS muxer; its
//!    MPEG-TS muxer keeps the default (`auto`, which is `make_non_negative` for a format without negative timestamps),
//!    so when the first packet it gets has a negative dts, every packet it gets is moved up by that much
//!    (`handle_avoid_negative_ts`, one 90 kHz offset for all streams). The cuts and `#EXTINF` see the times unmoved.
//! 4. **The bytes** of the packet, length-prefixed video turned into Annex B with the parameter sets
//!    ([`crate::mp4toannexb`], the filter the MPEG-TS muxer inserts by itself, or the one the command names), then
//!    [`TsMuxer::write_packet`].
//!
//! The PCR is carried by the video stream with a period of 1 (27 MHz): the HLS muxer does not copy the stream's
//! `avg_frame_rate` to its MPEG-TS muxer, so `enable_pcr_generation_for_stream` finds no frame period. The playlist is
//! version 3 without `#EXT-X-MAP`; durations as the fMP4 run computes them, in the 90 kHz time base.

use super::run::{PacketListener, RunError, RunOutcome, extinf_duration, listed_name, rescale_nearest};
use super::segmenter::{Decision, PacketInfo, Segmenter};
use super::session::{HlsConfig, Packet, PacketSource, PlaylistType, SegmentInfo, SegmentSink, segment_name};
use crate::hls_playlist::{MediaPlaylist, PlaylistKind, Segment, write_media_playlist};
use crate::limits::MAX_INDEX_ENTRIES;
use crate::malformed::Malformed;
use crate::mp4toannexb::{H264ToAnnexB, HevcToAnnexB, MAX_PACKET_BYTES};
use crate::probe::Rational;
use crate::source::ByteSource;
use crate::ts_mux::{AdtsConfig, TsCodec, TsMuxError, TsMuxer, TsStreamSetup};
use std::ops::ControlFlow;

/// `#EXT-X-VERSION` of an MPEG-TS playlist (the reference writes 3).
const TS_PLAYLIST_VERSION: u8 = 3;
/// The MPEG-TS muxer's time base.
const TS_TIME_BASE: Rational = Rational { num: 1, den: 90_000 };
/// The `pat_period` and `sdt_period` the HLS muxer gives its MPEG-TS muxer: `(INT_MAX / 2) - 1` seconds, in
/// microseconds.
const HLS_SI_PERIOD_US: i64 = ((i32::MAX as i64) / 2 - 1) * 1_000_000;

/// How a video stream's samples reach the muxer.
#[derive(Debug, Clone)]
pub enum VideoBytes {
    /// Length-prefixed H.264 through `h264_mp4toannexb`.
    H264(H264ToAnnexB),
    /// Length-prefixed HEVC through `hevc_mp4toannexb`.
    Hevc(HevcToAnnexB),
}

/// One mapped output stream of a TS run.
#[derive(Debug, Clone)]
pub struct TsTrack {
    /// The probe stream index the packets carry.
    pub stream: usize,
    /// The time base of the packets' timestamps.
    pub time_base: Rational,
    /// What the MPEG-TS muxer is told about the stream.
    pub setup: TsStreamSetup,
    /// The bitstream filter of a video stream.
    pub video: Option<VideoBytes>,
    /// The ADTS header fields of an AAC stream (its packets are raw frames).
    pub adts: Option<AdtsConfig>,
}

/// Why a sample entry cannot be muxed into MPEG-TS by the engine (the CLI then falls back).
pub type Unsupported = &'static str;

/// The payload of the first child box `name` of a sample entry whose child boxes start at `from`.
fn child_box<'a>(entry: &'a [u8], from: usize, name: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = from;
    for _ in 0..64 {
        let size = usize::try_from(u32::from_be_bytes(entry.get(at..at + 4)?.try_into().ok()?)).ok()?;
        if size < 8 {
            return None;
        }
        let end = at.checked_add(size)?;
        if entry.get(at + 4..at + 8)? == name {
            return entry.get(at + 8..end);
        }
        at = end;
    }
    None
}

/// The DecoderSpecificInfo (tag 5) inside an `esds` payload (version/flags, then ES → DecoderConfig descriptors).
fn esds_specific_info(esds: &[u8]) -> Option<&[u8]> {
    let mut at = 4usize;
    for _ in 0..16 {
        let tag = *esds.get(at)?;
        at += 1;
        let mut length = 0usize;
        for _ in 0..4 {
            let byte = *esds.get(at)?;
            at += 1;
            length = (length << 7) | usize::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                break;
            }
        }
        match tag {
            0x03 => {
                let flags = *esds.get(at + 2)?;
                at += 3;
                if flags & 0x80 != 0 {
                    at += 2;
                }
                if flags & 0x40 != 0 {
                    at += 1 + usize::from(*esds.get(at)?);
                }
                if flags & 0x20 != 0 {
                    at += 2;
                }
            }
            0x04 => at += 13,
            0x05 => return esds.get(at..at.checked_add(length)?),
            _ => at = at.checked_add(length)?,
        }
    }
    None
}

/// `adts_decode_extradata` for the configurations the engine writes: AAC Main, LC, SSR or LTP (object types 1–4)
/// with a channel configuration 1–7, a sampling index below 15 and no 960-sample frames, core coder or extension
/// flag. Anything else (a PCE, HE-AAC signalled explicitly, …) is left to the reference.
fn adts_config(asc: &[u8]) -> Result<AdtsConfig, Unsupported> {
    let [a, b, ..] = *asc else {
        return Err("an AAC configuration shorter than two bytes");
    };
    let bits = u16::from_be_bytes([a, b]);
    let object_type = u8::try_from(bits >> 11).unwrap_or(0);
    let sample_rate_index = u8::try_from((bits >> 7) & 0xf).unwrap_or(15);
    let channel_config = u8::try_from((bits >> 3) & 0xf).unwrap_or(0);
    if !(1..=4).contains(&object_type) || sample_rate_index == 15 || !(1..=7).contains(&channel_config) || bits & 7 != 0
    {
        return Err("an AAC configuration ADTS is not written for by the engine");
    }
    Ok(AdtsConfig {
        object_type,
        sample_rate_index,
        channel_config,
    })
}

impl TsTrack {
    /// The TS description of an output track from its sample entry (`avc1`/`avc3`, `hvc1`/`hev1`, `mp4a` with AAC,
    /// `ac-3`, `ec-3`). `explicit_bsf`: the command names `-bsf:v h264_mp4toannexb` / `hevc_mp4toannexb`, so the
    /// muxer's stream parameters hold the filter's Annex B extradata instead of the record.
    ///
    /// # Errors
    /// A codec or configuration the engine does not mux into MPEG-TS, or a malformed decoder configuration record.
    pub fn from_sample_entry(
        stream: usize,
        time_base: Rational,
        entry: &[u8],
        explicit_bsf: bool,
    ) -> Result<Self, Unsupported> {
        let kind = entry.get(4..8).ok_or("a sample entry without a name")?;
        let version = entry
            .get(16..18)
            .and_then(|v| v.try_into().ok())
            .map_or(0, u16::from_be_bytes);
        let (codec, video, adts, extradata) = match kind {
            b"avc1" | b"avc3" | b"hvc1" | b"hev1" => {
                let hevc = matches!(kind, b"hvc1" | b"hev1");
                let record = child_box(entry, 8 + 78, if hevc { b"hvcC" } else { b"avcC" })
                    .ok_or("a video sample entry without its decoder configuration")?;
                let (codec, filter) = if hevc {
                    let filter = HevcToAnnexB::new(record).map_err(|_| "a malformed hvcC")?;
                    (TsCodec::Hevc, filter.map(VideoBytes::Hevc))
                } else {
                    let filter = H264ToAnnexB::new(record).map_err(|_| "a malformed avcC")?;
                    (TsCodec::H264, filter.map(VideoBytes::H264))
                };
                let Some(filter) = filter else {
                    return Err("an Annex B decoder configuration");
                };
                let extradata = match (&filter, explicit_bsf) {
                    (VideoBytes::H264(f), true) => f.extradata().to_vec(),
                    (VideoBytes::Hevc(f), true) => f.extradata().to_vec(),
                    (_, false) => record.to_vec(),
                };
                (codec, Some(filter), None, extradata)
            }
            b"mp4a" | b"ac-3" | b"ec-3" => {
                // Sound sample entry: 28 bytes after the box header, 16 more for version 1, 36 more for version 2.
                let children = 8
                    + 28
                    + match version {
                        0 => 0,
                        1 => 16,
                        2 => 36,
                        _ => return Err("a sound sample entry version the engine does not read"),
                    };
                match kind {
                    b"mp4a" => {
                        let esds = child_box(entry, children, b"esds").ok_or("an mp4a entry without esds")?;
                        let asc = esds_specific_info(esds).ok_or("an esds without an AAC configuration")?;
                        (TsCodec::Aac, None, Some(adts_config(asc)?), asc.to_vec())
                    }
                    b"ac-3" => (TsCodec::Ac3, None, None, Vec::new()),
                    _ => (TsCodec::Eac3, None, None, Vec::new()),
                }
            }
            _ => return Err("a codec the engine does not mux into MPEG-TS"),
        };
        Ok(Self {
            stream,
            time_base,
            setup: TsStreamSetup {
                codec,
                // `-map_metadata -1`: no language tag reaches the muxer.
                language: None,
                pcr_period: None,
                extradata,
            },
            video,
            adts,
        })
    }
}

/// `av_rescale_q(value, base, 1/90000)` to nearest; `None` when the result leaves `i64`.
fn to_90k(value: i64, base: Rational) -> Option<i64> {
    let num = i128::from(base.num);
    let den = i128::from(base.den);
    if den == 0 {
        return None;
    }
    i64::try_from(rescale_nearest(
        i128::from(value),
        num,
        den,
        1,
        i128::from(TS_TIME_BASE.den),
    ))
    .ok()
}

/// `mux_fixup_ts` for one stream: the dts above pts repair and the strictly increasing dts.
fn fixup(pts: &mut i64, dts: &mut i64, last: Option<i64>) {
    let next = last.map_or(i128::from(i64::MIN) + 1, |l| i128::from(l) + 1);
    if *dts > *pts {
        let (p, d) = (i128::from(*pts), i128::from(*dts));
        let median = p + d + next - p.min(d).min(next) - p.max(d).max(next);
        let median = i64::try_from(median).unwrap_or(*pts);
        *pts = median;
        *dts = median;
    }
    if let Some(last) = last {
        let max = last.saturating_add(1);
        if *dts < max {
            if *pts >= *dts {
                *pts = (*pts).max(max);
            }
            *dts = max;
        }
    }
}

fn mux_error(error: TsMuxError) -> RunError {
    RunError::Source(
        Malformed::new(
            0,
            match error {
                TsMuxError::NoSuchStream => "a packet of a stream the muxer does not have",
                TsMuxError::MissingTimestamp => "a packet without timestamps",
                TsMuxError::BadAac => "an AAC frame ADTS cannot carry",
                TsMuxError::NoStartCode => "video that is not Annex B",
            },
        )
        .into(),
    )
}

/// The state of one TS run between packets.
struct TsRun<'a> {
    config: &'a HlsConfig,
    muxer: TsMuxer,
    listed: Vec<Segment>,
    segments: Vec<SegmentInfo>,
    dpp: Option<u64>,
    reference_stream: usize,
    /// The MPEG-TS muxer's `mux_ts_offset`, decided at its first packet.
    mux_offset: Option<i64>,
}

impl TsRun<'_> {
    fn finish_segment(
        &mut self,
        number: u64,
        packets: &[Packet],
        next: Option<&Packet>,
        sink: &mut dyn SegmentSink,
    ) -> Result<(), RunError> {
        self.muxer.flush();
        let bytes = self.muxer.take_output();
        let name = segment_name(&self.config.segment_pattern, number)
            .ok_or(RunError::Invalid("segment pattern without %d"))?;
        sink.write_segment(&name, &[&bytes]).map_err(RunError::Sink)?;
        if self.dpp.is_none() {
            self.dpp = packets.first().map(|p| u64::from(p.duration));
        }
        let duration = extinf_duration(packets, next, self.reference_stream, TS_TIME_BASE, self.dpp);
        self.listed.push(Segment::new(
            format!("{}{}", self.config.base_url, listed_name(&name)),
            duration.in_units(1_000_000).unwrap_or(u64::MAX),
        ));
        self.segments.push(SegmentInfo { number, duration });
        if self.config.playlist_type == PlaylistType::Event {
            let text = self.playlist(false)?;
            sink.write_playlist(&text).map_err(RunError::Sink)?;
        }
        Ok(())
    }

    fn playlist(&self, ended: bool) -> Result<String, RunError> {
        Ok(write_media_playlist(&MediaPlaylist {
            version: TS_PLAYLIST_VERSION,
            target_duration: None,
            media_sequence: self.config.start_number,
            kind: match self.config.playlist_type {
                PlaylistType::Vod => PlaylistKind::Vod,
                PlaylistType::Event => PlaylistKind::Event,
            },
            map: None,
            segments: self.listed.clone(),
            ended,
        })?)
    }
}

/// Runs one HLS remux into MPEG-TS segments: every packet of `packets` (which reads `input`) for the mapped `tracks`
/// (video first, then audio), the segments and the playlist written to `sink`; `listener` hears the count of video
/// packets so far. `max_delay_us` is the command's `-max_delay`.
///
/// # Errors
///
/// [`RunError::Invalid`] for no video track, settings this run does not reproduce (timestamps moved to zero, an
/// `-output_ts_offset`), a pattern without `%d`, an input without packets or a segment above the packet limit; a
/// malformed packet, the playlist's and the sink's errors as they come. Output already written stays as it is.
pub fn run_hls_ts(
    input: &mut dyn ByteSource,
    packets: &mut dyn PacketSource,
    tracks: Vec<TsTrack>,
    config: &HlsConfig,
    max_delay_us: i64,
    sink: &mut dyn SegmentSink,
    listener: &mut dyn FnMut(u64) -> Result<(), RunError>,
) -> Result<RunOutcome, RunError> {
    run_hls_ts_controlled(
        input,
        packets,
        tracks,
        config,
        max_delay_us,
        sink,
        &mut |count, _, _| listener(count).map(ControlFlow::Continue),
    )
}

/// Runs TS HLS with a listener that can stop before the current packet, then writes the ordinary trailer.
///
/// # Errors
///
/// As [`run_hls_ts`].
pub fn run_hls_ts_controlled(
    input: &mut dyn ByteSource,
    packets: &mut dyn PacketSource,
    tracks: Vec<TsTrack>,
    config: &HlsConfig,
    max_delay_us: i64,
    sink: &mut dyn SegmentSink,
    listener: &mut PacketListener<'_>,
) -> Result<RunOutcome, RunError> {
    let Some(video) = tracks.first().filter(|t| t.setup.codec.is_video()) else {
        return Err(RunError::Invalid("the first track is not video"));
    };
    if config.make_non_negative || config.output_ts_offset_us != 0 {
        return Err(RunError::Invalid("TS segments only with the timestamps kept"));
    }
    match segment_name(&config.segment_pattern, 0) {
        None => return Err(RunError::Invalid("segment pattern without %d")),
        Some(first) if crate::hls_playlist::check_uri(listed_name(&first)).is_err() => {
            return Err(RunError::Invalid("a segment name the playlist cannot list"));
        }
        Some(_) => {}
    }
    let reference_stream = video.stream;
    let mut tracks = tracks;
    let setups: Vec<TsStreamSetup> = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| TsStreamSetup {
            pcr_period: (i == 0).then_some(1),
            ..t.setup.clone()
        })
        .collect();
    let adts = tracks.iter().map(|t| t.adts).collect();
    let mut muxer = TsMuxer::new(setups, adts, max_delay_us);
    muxer.set_si_periods_us(HLS_SI_PERIOD_US, HLS_SI_PERIOD_US);
    // `hls_start` for the first segment.
    muxer.resend_headers();
    let mut run = TsRun {
        config,
        muxer,
        listed: Vec::new(),
        segments: Vec::new(),
        dpp: None,
        reference_stream,
        mux_offset: None,
    };
    let mut segmenter = Segmenter::new(config.hls_time_us, config.start_number, true);
    let mut last_dts: Vec<Option<i64>> = vec![None; tracks.len()];
    // The reference stream's packets of the segment in progress (for `#EXTINF`).
    let mut current: Vec<Packet> = Vec::new();
    let mut any = false;
    let mut video_packets = 0u64;
    let mut buf = Vec::new();
    while let Some(packet) = packets.next_packet()? {
        let Some(index) = tracks.iter().position(|t| t.stream == packet.stream) else {
            continue;
        };
        let Some(track) = tracks.get_mut(index) else {
            continue;
        };
        let is_video = track.setup.codec.is_video();
        let overflow = || RunError::Source(Malformed::new(0, "a timestamp beyond the 90 kHz clock").into());
        let mut dts = to_90k(packet.dts, track.time_base).ok_or_else(overflow)?;
        let mut pts = if is_video {
            to_90k(packet.pts.unwrap_or(packet.dts), track.time_base).ok_or_else(overflow)?
        } else {
            dts
        };
        let duration = to_90k(i64::from(packet.duration), track.time_base)
            .and_then(|d| u32::try_from(d).ok())
            .ok_or_else(overflow)?;
        let last = last_dts.get(index).copied().flatten();
        fixup(&mut pts, &mut dts, last);
        if let Some(slot) = last_dts.get_mut(index) {
            *slot = Some(dts);
        }
        let scaled = Packet {
            dts,
            pts: Some(pts),
            duration,
            ..packet
        };
        let next_count = video_packets + u64::from(is_video);
        if listener(next_count, packet, track.time_base)?.is_break() {
            break;
        }
        video_packets = next_count;
        let info = PacketInfo {
            is_video,
            keyframe: packet.keyframe,
            pts: Some(pts),
            time_base: TS_TIME_BASE,
        };
        if let Decision::Cut { finished } = segmenter.push(&info) {
            run.finish_segment(finished, &current, Some(&scaled), sink)?;
            current.clear();
            run.muxer.resend_headers();
        }
        if is_video {
            if current.len() as u64 >= MAX_INDEX_ENTRIES {
                return Err(RunError::Invalid("more packets than the limit in one segment"));
            }
            current.push(scaled);
        }
        let size = usize::try_from(packet.data.size).unwrap_or(usize::MAX);
        if size > MAX_PACKET_BYTES {
            return Err(RunError::Source(
                Malformed::new(packet.data.offset, "a packet above the limit").into(),
            ));
        }
        buf.resize(size, 0);
        input.read_exact_at(packet.data.offset, &mut buf)?;
        let filtered = match &mut track.video {
            Some(VideoBytes::H264(filter)) => Some(filter.filter(&buf).map_err(|e| RunError::Source(e.into()))?),
            Some(VideoBytes::Hevc(filter)) => Some(filter.filter(&buf).map_err(|e| RunError::Source(e.into()))?),
            None => None,
        };
        let bytes = filtered.as_deref().unwrap_or(&buf);
        let offset = *run
            .mux_offset
            .get_or_insert(if dts < 0 { dts.saturating_neg() } else { 0 });
        run.muxer
            .write_packet(
                index,
                bytes,
                Some(pts.saturating_add(offset)),
                Some(dts.saturating_add(offset)),
                packet.keyframe,
            )
            .map_err(mux_error)?;
        any = true;
    }
    if !any {
        return Err(RunError::Invalid("no packets in the mapped streams"));
    }
    let last = segmenter.current_number();
    run.finish_segment(last, &current, None, sink)?;
    let playlist = run.playlist(true)?;
    sink.write_playlist(&playlist).map_err(RunError::Sink)?;
    Ok(RunOutcome {
        segments: run.segments,
        playlist,
        video_packets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixup_repairs_like_mux_fixup_ts() {
        let (mut pts, mut dts) = (10, 10);
        fixup(&mut pts, &mut dts, Some(10));
        assert_eq!((pts, dts), (11, 11));
        let (mut pts, mut dts) = (5, 9);
        fixup(&mut pts, &mut dts, Some(6));
        assert_eq!((pts, dts), (7, 7));
        let (mut pts, mut dts) = (30, 12);
        fixup(&mut pts, &mut dts, Some(11));
        assert_eq!((pts, dts), (30, 12));
    }

    #[test]
    fn adts_config_takes_plain_aac_only() {
        assert_eq!(
            adts_config(&[0x11, 0x90]),
            Ok(AdtsConfig {
                object_type: 2,
                sample_rate_index: 3,
                channel_config: 2
            })
        );
        assert!(adts_config(&[0x2b, 0x92, 0x08, 0x00]).is_err()); // explicit SBR (object type 5)
        assert!(adts_config(&[0x11, 0x80]).is_err()); // channel configuration 0 (a PCE)
        assert!(adts_config(&[0x11]).is_err());
    }

    #[test]
    fn to_90k_rounds_to_nearest() {
        assert_eq!(to_90k(1001, Rational { num: 1, den: 24_000 }), Some(3754));
        assert_eq!(to_90k(1024, Rational { num: 1, den: 44_100 }), Some(2090));
        assert_eq!(to_90k(1, Rational { num: 1, den: 0 }), None);
    }
}
