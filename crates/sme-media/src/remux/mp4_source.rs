// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The MP4/MOV [`PacketSource`] (PROBE-04b): every sample of the mapped tracks as a [`Packet`] with the timestamps an
//! FFmpeg demuxer reports, in decode-time order across tracks. Progressive files come from the sample tables
//! ([`crate::mp4::samples`]: `stts`, `ctts`, `stsz`, `stsc`, `stco`/`co64`, `stss`), fragmented files from `moof`/`traf`/
//! `tfhd`/`tfdt`/`trun` with the `trex` defaults of `mvex`.
//!
//! **Timeline.** The edit list of a track is applied the way the reference demuxer does: empty edits at the start delay the
//! track (their length in the track's time scale, rounded to the nearest), the one media edit shifts the decode times by its
//! `media_time`, and the packet times are `dts = media dts − media_time + delay`, `pts = dts + composition offset`. The last
//! sample is shortened to where the edit ends and samples that start at or after the end are dropped. A second media edit
//! or a rate other than 1 is [`Error::Unsupported`]. Without an edit list, a progressive track with negative composition
//! offsets (`ctts`) shifts its decode times back by `dts_shift` (`mov_read_ctts`, `mov_build_index` and
//! `mov_finalize_packet` in `libavformat/mov.c:3718-3796, 4790-4793, 11382-11384`, VID-06): `dts = media dts − dts_shift`,
//! `pts = dts + dts_shift + composition offset = media dts + composition offset`, and `mov_seek_stream` (`mov.c:11685`)
//! subtracts `dts_shift` from the seek target. An edit list combined with negative composition offsets, or a negative
//! composition offset in the last two `ctts` entries that exceeds `dts_shift`, is [`Error::Unsupported`].
//!
//! **Limits.** All packets are held in memory: their number times their size must stay within
//! [`MAX_PROBE_MEMORY_PER_FILE`]; each table is bounded by [`MAX_INDEX_ENTRIES`] (in [`crate::mp4::samples`]); every sample
//! must lie inside the file; times are checked `i64` arithmetic.

use super::session::{ByteRange, Packet, PacketSource};
use crate::fmp4::init::{Edit, Handler, TrackInit};
use crate::limits::{MAX_INDEX_ENTRIES, MAX_PROBE_MEMORY_PER_FILE, MAX_TRACKS};
use crate::malformed::{Error, Malformed, Result};
use crate::mp4::boxes::{BoxNode, walk};
use crate::mp4::details::parse_edit_list;
use crate::mp4::samples::read_samples;
use crate::probe::{Payload, Rational};
use crate::source::{ByteSource, check_range, read_loadable};

/// Playback rate 1.0 in the 16.16 format of `elst`.
const RATE_ONE: u32 = 0x1_0000;
/// `trun`/`tfhd` flag bits (ISO/IEC 14496-12 section 8.8).
const TFHD_BASE_DATA_OFFSET: u32 = 0x1;
const TFHD_SAMPLE_DESCRIPTION: u32 = 0x2;
const TFHD_DEFAULT_DURATION: u32 = 0x8;
const TFHD_DEFAULT_SIZE: u32 = 0x10;
const TFHD_DEFAULT_FLAGS: u32 = 0x20;
const TRUN_DATA_OFFSET: u32 = 0x1;
const TRUN_FIRST_SAMPLE_FLAGS: u32 = 0x4;
const TRUN_SAMPLE_DURATION: u32 = 0x100;
const TRUN_SAMPLE_SIZE: u32 = 0x200;
const TRUN_SAMPLE_FLAGS: u32 = 0x400;
const TRUN_SAMPLE_COMPOSITION: u32 = 0x800;
/// Sample flag: the sample is not a sync sample.
const SAMPLE_IS_NON_SYNC: u32 = 0x1_0000;

/// One sample of a track before the edit list is applied.
#[derive(Clone, Copy)]
struct Raw {
    offset: u64,
    size: u32,
    dts: i64,
    duration: u32,
    composition_offset: i32,
    sync: bool,
}

/// What `moov` says about a track.
struct TrackInfo {
    stream: usize,
    track_id: u32,
    timescale: u32,
    samples: Vec<Raw>,
    /// `sc->dts_shift` of `mov_read_ctts` (`libavformat/mov.c:3718-3796`): minus the most negative composition offset of
    /// a progressive track's `ctts` box (excluding the last two entries, `i + 2 < entries`), 0 without one (VID-06).
    dts_shift: i64,
    /// The description for an init segment; `None` for tracks that are not video, audio or subtitles.
    setup: Option<TrackInit>,
    /// Decode time after the last fragment sample, where a fragment without `tfdt` continues.
    next_dts: i64,
}

/// The packets of an MP4/MOV file, sorted by decode time.
#[derive(Debug)]
pub struct Mp4PacketSource {
    packets: Vec<Packet>,
    next: usize,
    time_bases: Vec<Rational>,
    /// The stream index of each entry of `time_bases`.
    stream_ids: Vec<usize>,
    /// Per entry of `stream_ids`: what the seek subtracts from the target before it searches the decode times
    /// ([`seek_offset`]); `None` where the reference's offset is not known (negative composition offsets).
    seek_offsets: Vec<Option<i64>>,
    setups: Vec<(usize, TrackInit)>,
    /// Per video track: the decode times `mov_build_index` gives `ff_rfps_add_frame` while it reads the header (see
    /// [`Mp4PacketSource::header_times`]).
    header_times: Vec<(usize, Vec<i64>)>,
}

impl Mp4PacketSource {
    /// Reads the sample tables (and fragments) of the tracks in `streams` (indexes of the probe result's streams, which
    /// are the `trak` boxes in file order); an empty slice takes every track.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] for a broken file or a limit, [`Error::Unsupported`] for an edit list this does not apply
    /// (more than one media edit, a rate other than 1), a stream index the file does not have.
    pub fn open(source: &mut dyn ByteSource, streams: &[usize]) -> Result<Self> {
        let nodes = walk(source)?;
        let moov = nodes
            .iter()
            .position(|n| n.parent.is_none() && &n.header.fourcc == b"moov")
            .ok_or(Malformed::new(source.len(), "no moov box"))?;
        let traks: Vec<usize> = (0..nodes.len())
            .filter(|&i| {
                nodes
                    .get(i)
                    .is_some_and(|n| n.parent == Some(moov) && &n.header.fourcc == b"trak")
            })
            .collect();
        if traks.len() > MAX_TRACKS {
            return Err(Malformed::new(offset_of(&nodes, moov), "more tracks than the limit").into());
        }
        if streams.iter().any(|&s| s >= traks.len()) {
            return Err(Error::Unsupported("a mapped stream index the file does not have"));
        }
        let trex = read_trex(source, &nodes, moov)?;

        let mut tracks: Vec<TrackInfo> = Vec::new();
        let mut edits: Vec<EditWindow> = Vec::new();
        for (stream, &trak) in traks.iter().enumerate() {
            if !streams.is_empty() && !streams.contains(&stream) {
                continue;
            }
            let (info, window) = read_track(source, &nodes, trak, stream)?;
            tracks.push(info);
            edits.push(window);
        }
        // `mov_build_index` feeds the sample-table samples only; fragments are indexed elsewhere.
        let table_samples: Vec<usize> = tracks.iter().map(|t| t.samples.len()).collect();
        read_fragments(source, &nodes, &trex, &mut tracks)?;

        let total: usize = tracks.iter().map(|t| t.samples.len()).sum();
        if (total as u64).saturating_mul(std::mem::size_of::<Packet>() as u64) > MAX_PROBE_MEMORY_PER_FILE {
            return Err(Malformed::new(0, "packets above the memory limit").into());
        }
        let mut packets = Vec::with_capacity(total);
        let mut time_bases = Vec::new();
        let mut stream_ids = Vec::new();
        let mut seek_offsets = Vec::new();
        let mut setups = Vec::new();
        let mut header_times = Vec::new();
        for ((track, window), &in_table) in tracks.iter().zip(edits).zip(&table_samples) {
            if matches!(track.setup.as_ref().map(|s| &s.handler), Some(Handler::Video)) {
                header_times.push((
                    track.stream,
                    rfps_header_times(track.samples.get(..in_table).unwrap_or_default())?,
                ));
            }
            let EditWindow { shift, end, delay } = window;
            let first_packet = packets.len();
            if let Some(setup) = &track.setup {
                setups.push((track.stream, setup.clone()));
            }
            stream_ids.push(track.stream);
            time_bases.push(Rational {
                num: 1,
                den: u64::from(track.timescale),
            });
            for raw in &track.samples {
                let dts = raw
                    .dts
                    .checked_sub(shift)
                    .and_then(|d| d.checked_sub(track.dts_shift))
                    .ok_or(Malformed::new(raw.offset, "decode time overflows"))?;
                // A sample that starts inside the edit keeps its whole duration, also when it ends after the edit
                // (`mov_fix_index` stops after it and the demuxer gives the `stts` duration).
                if end.is_some_and(|end| dts >= end) {
                    continue;
                }
                let duration = raw.duration;
                let pts = dts
                    .checked_add(track.dts_shift)
                    .and_then(|p| p.checked_add(i64::from(raw.composition_offset)));
                packets.push(Packet {
                    stream: track.stream,
                    dts,
                    pts,
                    duration,
                    keyframe: raw.sync,
                    data: ByteRange {
                        offset: raw.offset,
                        size: raw.size,
                    },
                });
            }
            let audio = matches!(track.setup.as_ref().map(|s| &s.handler), Some(Handler::Audio));
            seek_offsets.push(seek_offset(
                packets.get(first_packet..).unwrap_or_default(),
                delay,
                track.dts_shift,
                audio,
            ));
        }
        // AC-3 and E-AC-3 are parsed by the reference's demuxer, which gives every packet the length of its sync frame
        // (`parse_packet`: `out_pkt->duration` comes from the parser), not the `stts` delta.
        for (stream, setup) in &setups {
            if matches!(setup.sample_entry.get(4..8), Some(b"ac-3" | b"ec-3")) {
                set_sync_frame_durations(source, &mut packets, *stream)?;
            }
        }
        let scales: Vec<(usize, u32)> = tracks.iter().map(|t| (t.stream, t.timescale)).collect();
        // MP3 is parsed too: every packet has the samples of its frame (1152, or 576 for MPEG-2 layer III), not the `stts`
        // delta, which the edit list may have shortened for the last one.
        for (stream, setup) in &setups {
            if setup.sample_entry.get(4..8) == Some(b"mp4a".as_slice())
                && matches!(
                    crate::fmp4::init::mp4a_object_type(&setup.sample_entry),
                    Some(0x6B | 0x69)
                )
                && let Some((_, timescale)) = scales.iter().find(|(s, _)| s == stream)
            {
                set_mpeg_audio_frame_durations(source, &mut packets, *stream, *timescale)?;
            }
        }
        let scale = |stream: usize| {
            scales
                .iter()
                .find(|(s, _)| *s == stream)
                .map_or(1, |(_, t)| u128::from(*t))
        };
        // Decode-time order across tracks: dts / timescale compared by cross-multiplication; ties by stream, then file
        // order (the sort is stable).
        packets.sort_by(|a, b| {
            let left = i128::from(a.dts) * scale(b.stream) as i128;
            let right = i128::from(b.dts) * scale(a.stream) as i128;
            left.cmp(&right).then(a.stream.cmp(&b.stream))
        });
        Ok(Self {
            packets,
            next: 0,
            time_bases,
            stream_ids,
            seek_offsets,
            setups,
            header_times,
        })
    }

    /// Seeks as FFmpeg's `-ss <time> -i` does for MP4 (`mov_read_seek` and `mov_seek_stream` in
    /// `libavformat/mov.c`, reached through `avformat_seek_file(.., INT64_MIN, ts, ts, 0)`): the packets before the
    /// start point are dropped. `video` is the default stream (the first video stream), seeked to the last sync sample
    /// whose decode time is not after `target_us` (microseconds, not negative) less the track's [`seek_offset`]
    ///; every other opened stream starts at its
    /// last sample whose decode time is not after the decode time of that sync sample (the sample before it if a
    /// stream has non-sync samples: its previous sync sample). A target before the first sample starts at the first.
    ///
    /// Call it once, before the first packet is taken.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for a stream that is not opened, a video stream with no sync sample at or before the
    /// target, or a target the arithmetic cannot hold (FFmpeg would report a failed seek; the caller falls back).
    pub fn seek(&mut self, video: usize, target_us: i64) -> Result<()> {
        const NOT_SEEKABLE: Error = Error::Unsupported("a seek the packet source cannot place");
        if self.next != 0 || target_us < 0 {
            return Err(NOT_SEEKABLE);
        }
        let base = |stream: usize| {
            self.stream_ids
                .iter()
                .position(|&s| s == stream)
                .and_then(|i| self.time_bases.get(i))
                .map(|r| r.den)
        };
        let video_den = base(video).ok_or(NOT_SEEKABLE)?;
        let offset_of = |stream: usize| {
            self.stream_ids
                .iter()
                .position(|&s| s == stream)
                .and_then(|i| self.seek_offsets.get(i).copied().flatten())
        };
        let offset = offset_of(video).ok_or(NOT_SEEKABLE)?;
        // `av_rescale_q(target, 1/1000000, 1/den)`: to the nearest, halves away from zero (the target is not negative).
        let scaled = (i128::from(target_us) * i128::from(video_den) + 500_000) / 1_000_000;
        // `mov_seek_stream`: the target is a presentation time, moved onto the decode timeline by
        // `min_corrected_pts + dts_shift`.
        let target = i64::try_from(scaled - i128::from(offset)).map_err(|_| NOT_SEEKABLE)?;
        // Per stream, in decode order: the decode time FFmpeg's index searches by, and whether the sample is a sync sample.
        let samples = |stream: usize| -> Vec<(i64, i64, bool)> {
            self.packets
                .iter()
                .filter(|p| p.stream == stream)
                .map(|p| (p.dts, p.dts, p.keyframe))
                .collect()
        };
        // `av_index_search_timestamp(.., AVSEEK_FLAG_BACKWARD)`: a binary search for the last sample whose time is not
        // after `wanted`, then back to a sync sample. A target before the first sample starts at the first
        // (`mov_seek_stream`).
        let place = |list: &[(i64, i64, bool)], wanted: i64| -> Option<usize> {
            let (mut below, mut above) = (-1_i64, i64::try_from(list.len()).ok()?);
            while above - below > 1 {
                let middle = below + (above - below) / 2;
                let at = usize::try_from(middle).ok()?;
                if list.get(at)?.0 <= wanted {
                    below = middle;
                } else {
                    above = middle;
                }
            }
            let mut at = usize::try_from(below).unwrap_or(0);
            while !list.get(at)?.2 {
                at = at.checked_sub(1)?;
            }
            Some(at)
        };
        let video_samples = samples(video);
        let video_at = place(&video_samples, target).ok_or(NOT_SEEKABLE)?;
        let key_dts = video_samples.get(video_at).ok_or(NOT_SEEKABLE)?.1;
        let mut first_kept: Vec<(usize, usize)> = vec![(video, video_at)];
        for &stream in &self.stream_ids {
            if stream == video {
                continue;
            }
            let den = base(stream).ok_or(NOT_SEEKABLE)?;
            // `av_rescale_q(key_dts, 1/video_den, 1/den)`: to the nearest, halves away from zero.
            let num = i128::from(key_dts) * i128::from(den);
            let half = i128::from(video_den) / 2;
            let wanted = if num >= 0 {
                (num + half) / i128::from(video_den)
            } else {
                (num - half) / i128::from(video_den)
            };
            // `mov_seek_stream` moves this stream's target by its own offset too.
            let wanted = i64::try_from(wanted)
                .ok()
                .and_then(|w| w.checked_sub(offset_of(stream)?))
                .ok_or(NOT_SEEKABLE)?;
            let at = place(&samples(stream), wanted).ok_or(NOT_SEEKABLE)?;
            first_kept.push((stream, at));
        }
        let mut seen: Vec<(usize, usize)> = first_kept.iter().map(|(s, _)| (*s, 0)).collect();
        self.packets.retain(|packet| {
            let Some(kept) = first_kept.iter().find(|(s, _)| *s == packet.stream).map(|(_, at)| *at) else {
                return true;
            };
            let Some(count) = seen.iter_mut().find(|(s, _)| *s == packet.stream).map(|(_, n)| n) else {
                return true;
            };
            *count += 1;
            *count > kept
        });
        Ok(())
    }

    /// The decode times of a video track's first sample-table samples as `mov_build_index` hands them to
    /// `ff_rfps_add_frame` while the header is read (at most [`RFPS_HEADER_SAMPLES`], from minus the `dts_shift`, before
    /// the edit list moves them): what `mov_read_header`'s real frame rate estimate sees (VID-04, `crate::rfps`).
    /// `None` for a stream that is not a video track of this source.
    pub fn header_times(&self, stream: usize) -> Option<&[i64]> {
        self.header_times
            .iter()
            .find(|(s, _)| *s == stream)
            .map(|(_, t)| t.as_slice())
    }

    /// The init-segment description of each opened video, audio or subtitle track as `(stream index, track)`: ID, handler,
    /// media time scale, language, picture size, the sample entry copied from the file, and the edit `0, 0, 1.0` the
    /// reference muxer writes (the fragments already carry the shifted times).
    pub fn track_setups(&self) -> &[(usize, TrackInit)] {
        &self.setups
    }

    /// The time base of each opened track, in the order of the tracks (the packets' `stream` indexes name them).
    pub fn time_bases(&self) -> &[Rational] {
        &self.time_bases
    }

    /// The number of packets.
    pub fn len(&self) -> usize {
        self.packets.len()
    }

    /// True when the file has no packets in the mapped tracks.
    pub fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }
}

impl PacketSource for Mp4PacketSource {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let packet = self.packets.get(self.next).copied();
        self.next += usize::from(packet.is_some());
        Ok(packet)
    }
}

/// Offset of `compressorname` (32 bytes) in a video sample entry: the box header (8), the sample entry fields (8), the
/// visual fields up to the frame count (16 + 4 + 12 + 2 = 34).
pub(super) const COMPRESSOR_NAME: usize = 50;

/// The box at `index` of the walked tree; a miss (which the callers' own searches cannot produce) is a malformed result.
fn node(nodes: &[BoxNode], index: usize) -> Result<&BoxNode> {
    nodes
        .get(index)
        .ok_or_else(|| Malformed::new(0, "box index outside the tree").into())
}

/// The file offset of the box at `index`, 0 for a miss (used only to position an error).
fn offset_of(nodes: &[BoxNode], index: usize) -> u64 {
    nodes.get(index).map_or(0, |n| n.header.offset)
}

fn child(nodes: &[BoxNode], parent: usize, fourcc: &[u8; 4]) -> Option<usize> {
    nodes
        .iter()
        .position(|n| n.parent == Some(parent) && &n.header.fourcc == fourcc)
}

fn load(source: &mut dyn ByteSource, node: &BoxNode) -> Result<(Vec<u8>, u64)> {
    let data = read_loadable(source, node.header.payload_offset(), node.header.payload_size())?;
    Ok((data, node.header.offset))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at.checked_add(4)?)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_be_bytes)
}

/// Default sample duration, size and flags of a track (`trex`, `tfhd`).
type Defaults = (u32, u32, u32);

/// `trex` defaults per track ID.
fn read_trex(source: &mut dyn ByteSource, nodes: &[BoxNode], moov: usize) -> Result<Vec<(u32, Defaults)>> {
    let mut out = Vec::new();
    if let Some(mvex) = child(nodes, moov, b"mvex") {
        for node in nodes
            .iter()
            .filter(|n| n.parent == Some(mvex) && &n.header.fourcc == b"trex")
        {
            let (data, at) = load(source, node)?;
            let bad = Malformed::new(at, "truncated trex");
            let id = be32(&data, 4).ok_or(bad)?;
            out.push((
                id,
                (
                    be32(&data, 12).ok_or(bad)?,
                    be32(&data, 16).ok_or(bad)?,
                    be32(&data, 20).ok_or(bad)?,
                ),
            ));
        }
    }
    Ok(out)
}

/// Reads the track description and its progressive samples; returns the [`EditWindow`] of the edit list:
/// `dts_out = dts − shift`, samples end at `end` (output ticks) when the edit says where.
fn read_track(
    source: &mut dyn ByteSource,
    nodes: &[BoxNode],
    trak: usize,
    stream: usize,
) -> Result<(TrackInfo, EditWindow)> {
    let mdia = child(nodes, trak, b"mdia").ok_or(Malformed::new(offset_of(nodes, trak), "trak without mdia"))?;
    let tkhd_node = child(nodes, trak, b"tkhd").ok_or(Malformed::new(offset_of(nodes, trak), "missing tkhd box"))?;
    let (tkhd, tkhd_at) = load(source, node(nodes, tkhd_node)?)?;
    let track_id =
        be32(&tkhd, if tkhd.first() == Some(&1) { 20 } else { 12 }).ok_or(Malformed::new(tkhd_at, "truncated tkhd"))?;
    let mdhd_node = child(nodes, mdia, b"mdhd").ok_or(Malformed::new(offset_of(nodes, mdia), "missing mdhd box"))?;
    let (mdhd, mdhd_at) = load(source, node(nodes, mdhd_node)?)?;
    let timescale =
        be32(&mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 }).ok_or(Malformed::new(mdhd_at, "truncated mdhd"))?;
    if timescale == 0 {
        return Err(Malformed::new(mdhd_at, "timescale is zero").into());
    }
    // Movie time scale for the edit durations.
    let moov = node(nodes, trak)?
        .parent
        .ok_or(Malformed::new(offset_of(nodes, trak), "trak outside moov"))?;
    let mvhd_node = child(nodes, moov, b"mvhd").ok_or(Malformed::new(offset_of(nodes, moov), "missing mvhd box"))?;
    let (mvhd, mvhd_at) = load(source, node(nodes, mvhd_node)?)?;
    let movie_timescale =
        be32(&mvhd, if mvhd.first() == Some(&1) { 20 } else { 12 }).ok_or(Malformed::new(mvhd_at, "truncated mvhd"))?;
    if movie_timescale == 0 {
        return Err(Malformed::new(mvhd_at, "timescale is zero").into());
    }

    let setup = track_setup(
        source,
        nodes,
        trak,
        mdia,
        &Headers {
            tkhd: &tkhd,
            mdhd: &mdhd,
            track_id,
            timescale,
        },
    )?;
    let samples = read_samples(source, nodes, trak)?
        .into_iter()
        .map(|s| {
            Ok(Raw {
                offset: s.offset,
                size: s.size,
                dts: i64::try_from(s.dts).map_err(|_| Malformed::new(mdhd_at, "decode time does not fit 63 bits"))?,
                duration: s.duration,
                composition_offset: s.composition_offset,
                sync: s.sync,
            })
        })
        .collect::<std::result::Result<Vec<_>, Malformed>>()?;
    let next_dts = samples
        .last()
        .map_or(0, |s| s.dts.saturating_add(i64::from(s.duration)));

    let stbl = child(nodes, mdia, b"minf")
        .and_then(|minf| child(nodes, minf, b"stbl"))
        .ok_or(Malformed::new(offset_of(nodes, mdia), "mdia without minf/stbl"))?;
    let ctts_shift = read_dts_shift(source, nodes, stbl)?;
    let (window, dts_shift) = match child(nodes, trak, b"edts").and_then(|edts| child(nodes, edts, b"elst")) {
        None => (
            EditWindow {
                shift: 0,
                end: None,
                delay: None,
            },
            ctts_shift,
        ),
        Some(elst) => {
            if ctts_shift > 0 {
                return Err(Error::Unsupported("edit list with negative composition offsets"));
            }
            let (data, at) = load(source, node(nodes, elst)?)?;
            (
                edit_window(&parse_edit_list(&data, at)?, timescale, movie_timescale)?,
                0,
            )
        }
    };
    Ok((
        TrackInfo {
            stream,
            track_id,
            timescale,
            samples,
            dts_shift,
            setup,
            next_dts,
        },
        window,
    ))
}

/// `sc->dts_shift` of `mov_read_ctts` (`libavformat/mov.c:3718-3796`): minus the most negative composition offset of the
/// `ctts` entries with `count > 0` and `i + 2 < entries` (with `i32::MIN` clamped to `i32::MAX` as `mov_update_dts_shift`
/// does), 0 without one (VID-06).
fn read_dts_shift(source: &mut dyn ByteSource, nodes: &[BoxNode], stbl: usize) -> Result<i64> {
    let Some(ctts) = child(nodes, stbl, b"ctts") else {
        return Ok(0);
    };
    let (data, at) = load(source, node(nodes, ctts)?)?;
    parse_ctts_dts_shift(&data, at)
}

fn parse_ctts_dts_shift(data: &[u8], at: u64) -> Result<i64> {
    let bad = Malformed::new(at, "truncated ctts");
    let mut p = Payload::new(data);
    p.skip(4).ok_or(bad)?;
    let entries = p.u32().ok_or(bad)?;
    let mut shift = 0i64;
    let mut max_neg = 0i64;
    for i in 0..entries {
        let count = i32::from_be_bytes(p.u32().ok_or(bad)?.to_be_bytes());
        let duration = i32::from_be_bytes(p.u32().ok_or(bad)?.to_be_bytes());
        if count <= 0 {
            continue;
        }
        if duration < 0 {
            let neg = if duration == i32::MIN {
                i64::from(i32::MAX)
            } else {
                -i64::from(duration)
            };
            max_neg = max_neg.max(neg);
            if u64::from(i) + 2 < u64::from(entries) {
                shift = shift.max(neg);
            }
        }
    }
    if max_neg > shift {
        return Err(Error::Unsupported(
            "negative composition offset in the last two ctts entries",
        ));
    }
    Ok(shift)
}

/// Gives every packet of `stream` the duration of its AC-3/E-AC-3 sync frame (`num_blocks` × 256 samples; the time scale
/// of these tracks is the sample rate). The first and the last packet's headers are read; a stream whose two differ is the
/// reference's to run, as is a packet that does not start with a sync header.
fn set_sync_frame_durations(source: &mut dyn ByteSource, packets: &mut [Packet], stream: usize) -> Result<()> {
    // The reference's parser gives every frame the length of its own sync frame, and E-AC-3 may change `numblkscod`
    // between frames: every packet's header is read, and the stream is served only when they all agree (D19 T44-b).
    // The loop is bounded by the sample tables (`limits::MAX_INDEX_ENTRIES`). Measured (2026-10-25, sme
    // 0.1.11 release, machine at load 60–80): a 2-hour AC-3 MP4 (225 000 packets) opens with 0.21 s of CPU, 1.9 s wall
    // with a warm page cache, 5.9 s cold, 23 MB peak; the limit allows about 4.4 times that.
    let mut agreed: Option<u32> = None;
    for packet in packets.iter().filter(|p| p.stream == stream) {
        // The sync header (7 bytes) plus the E-AC-3 BSI the parser checks (X03b): 16 bytes at most.
        let mut head = [0u8; 16];
        let wanted = usize::try_from(packet.data.size).unwrap_or(0).min(head.len());
        let slot = head
            .get_mut(..wanted)
            .ok_or(Error::Unsupported("an empty audio packet"))?;
        source.read_exact_at(packet.data.offset, slot)?;
        let header = crate::ac3_header::parse(head.get(..wanted).unwrap_or_default())
            .map_err(|_| Error::Unsupported("an AC-3 packet without a sync header"))?;
        let duration = header.num_blocks * 256;
        if agreed.is_some_and(|a| a != duration) {
            return Err(Error::Unsupported("AC-3 frames of different lengths"));
        }
        agreed = Some(duration);
    }
    let Some(duration) = agreed else { return Ok(()) };
    for packet in packets.iter_mut().filter(|p| p.stream == stream) {
        packet.duration = duration;
    }
    Ok(())
}

/// Gives every packet of `stream` the samples of its MPEG audio frame (`samples_per_frame` of the 4-byte header; the time
/// scale of the track must be the sample rate, or the stream is the reference's to run).
fn set_mpeg_audio_frame_durations(
    source: &mut dyn ByteSource,
    packets: &mut [Packet],
    stream: usize,
    timescale: u32,
) -> Result<()> {
    let mut durations = Vec::new();
    for packet in packets.iter().filter(|p| p.stream == stream) {
        let mut head = [0u8; 4];
        source.read_exact_at(packet.data.offset, &mut head)?;
        let header = crate::mpeg_audio_header::parse(&head)
            .map_err(|_| Error::Unsupported("an MP3 packet without a frame header"))?;
        if header.sample_rate != timescale {
            return Err(Error::Unsupported(
                "an MP3 track whose time scale is not its sample rate",
            ));
        }
        durations.push(u32::from(header.samples_per_frame));
    }
    let mut next = durations.into_iter();
    for packet in packets.iter_mut().filter(|p| p.stream == stream) {
        packet.duration = next.next().unwrap_or(packet.duration);
    }
    Ok(())
}

/// Ticks of the track time scale for `duration` ticks of the movie time scale, rounded to the nearest.
fn to_track_ticks(duration: u64, timescale: u32, movie_timescale: u32) -> Result<i64> {
    let ticks = (u128::from(duration) * u128::from(timescale) * 2 + u128::from(movie_timescale))
        / (u128::from(movie_timescale) * 2);
    i64::try_from(ticks).map_err(|_| Malformed::new(0, "edit duration does not fit 63 bits").into())
}

/// What the edit list of a track does to its packet times (see the module docs).
#[derive(Clone, Copy)]
struct EditWindow {
    /// `dts_out = dts − shift`.
    shift: i64,
    /// Samples end here (output ticks) when the edit says where.
    end: Option<i64>,
    /// The length of the leading empty edits in output ticks; `None` for a track without an edit list.
    delay: Option<i64>,
}

/// How many video samples `mov_build_index` hands to the real frame rate estimate (`nb_index_entries < 100`).
pub const RFPS_HEADER_SAMPLES: usize = 99;

/// The decode times the header's real frame rate estimate sees: the sample-table times from `-dts_shift` (the largest
/// negative composition offset, `mov_read_ctts`), the first [`RFPS_HEADER_SAMPLES`] of them.
fn rfps_header_times(samples: &[Raw]) -> Result<Vec<i64>> {
    let dts_shift = samples
        .iter()
        .map(|raw| i64::from(raw.composition_offset))
        .min()
        .map_or(0, |m| (-m).max(0));
    let first = samples.first().map_or(0, |raw| raw.dts);
    samples
        .iter()
        .take(RFPS_HEADER_SAMPLES)
        .map(|raw| {
            raw.dts
                .checked_sub(first)
                .and_then(|d| d.checked_sub(dts_shift))
                .ok_or_else(|| Malformed::new(raw.offset, "decode time overflows").into())
        })
        .collect()
}

/// What `mov_seek_stream` (`libavformat/mov.c:11685`) subtracts from a seek target, a presentation time, before it
/// searches the decode times of the index (VID-06): `min_corrected_pts + dts_shift`. `mov_fix_index` sets
/// `min_corrected_pts` to the smallest presentation time of the samples the edit shows (those not before its start), on
/// its timeline before it moves the first presentation time to the empty edits' length, minus that length; a track
/// without an edit list keeps `min_corrected_pts == 0`, so its offset is `dts_shift` (`0` when `ctts` has no negative
/// offsets). On the output timeline of a track with an edit list, `min_corrected_pts + dts_shift` is the smallest
/// presentation time of the shown samples minus the decode time of the first of them (`None` if `dts_shift != 0` with an
/// edit list).
///
/// An audio track's index is not moved (`mov_fix_index` offsets video only), so there the offset is the smallest shown
/// presentation time itself, less the empty edits: 0 when the edit starts on a frame boundary (AAC's 1024), the
/// second frame's time when the edit starts inside the first one (AC-3's 256, Opus's pre-skip), whose first frame is kept
/// with skipped samples and does not count.
fn seek_offset(packets: &[Packet], delay: Option<i64>, dts_shift: i64, audio: bool) -> Option<i64> {
    let Some(delay) = delay else {
        return Some(dts_shift);
    };
    if dts_shift != 0 {
        return None;
    }
    let mut shown = packets.iter().filter(|p| p.pts.unwrap_or(p.dts) >= delay);
    let Some(first) = shown.next() else {
        return Some(0);
    };
    let smallest = shown.fold(first.pts.unwrap_or(first.dts), |least, p| {
        least.min(p.pts.unwrap_or(p.dts))
    });
    if audio {
        smallest.checked_sub(delay)
    } else {
        smallest.checked_sub(first.dts)
    }
}

/// The edit list as an [`EditWindow`]: leading empty edits delay the track, one media edit selects the start in the
/// media (see the module docs).
fn edit_window(edits: &[crate::mp4::details::EditEntry], timescale: u32, movie_timescale: u32) -> Result<EditWindow> {
    let mut delay = 0i64;
    let mut window = None;
    for edit in edits {
        if edit.media_rate != RATE_ONE {
            return Err(Error::Unsupported("edit list with a playback rate other than 1"));
        }
        let length = to_track_ticks(edit.segment_duration, timescale, movie_timescale)?;
        if edit.media_time < 0 {
            if window.is_some() {
                return Err(Error::Unsupported("empty edit after the media edit"));
            }
            delay = delay
                .checked_add(length)
                .ok_or(Malformed::new(0, "edit delay overflows"))?;
        } else if window.is_some() {
            return Err(Error::Unsupported("edit list with more than one media edit"));
        } else {
            let shift = edit
                .media_time
                .checked_sub(delay)
                .ok_or(Malformed::new(0, "edit shift overflows"))?;
            // A segment duration of 0 means "to the end of the media".
            let end = (edit.segment_duration != 0).then(|| delay.saturating_add(length));
            window = Some((shift, end));
        }
    }
    let (shift, end) = window.unwrap_or((0, None));
    Ok(EditWindow {
        shift,
        end,
        delay: Some(delay),
    })
}

/// Appends the samples of every `moof` to the tracks they belong to.
fn read_fragments(
    source: &mut dyn ByteSource,
    nodes: &[BoxNode],
    trex: &[(u32, Defaults)],
    tracks: &mut [TrackInfo],
) -> Result<()> {
    for (moof, moof_node) in nodes.iter().enumerate() {
        if moof_node.parent.is_some() || &moof_node.header.fourcc != b"moof" {
            continue;
        }
        for traf in (0..nodes.len()).filter(|&i| {
            nodes
                .get(i)
                .is_some_and(|n| n.parent == Some(moof) && &n.header.fourcc == b"traf")
        }) {
            let tfhd_node =
                child(nodes, traf, b"tfhd").ok_or(Malformed::new(offset_of(nodes, traf), "traf without tfhd"))?;
            let (tfhd, tfhd_at) = load(source, node(nodes, tfhd_node)?)?;
            let bad = Malformed::new(tfhd_at, "truncated tfhd");
            let flags = be32(&tfhd, 0).ok_or(bad)? & 0x00FF_FFFF;
            let track_id = be32(&tfhd, 4).ok_or(bad)?;
            let mut p = Payload::new(&tfhd);
            p.skip(8).ok_or(bad)?;
            let base_data_offset = if flags & TFHD_BASE_DATA_OFFSET != 0 {
                Some(p.u64().ok_or(bad)?)
            } else {
                None
            };
            if flags & TFHD_SAMPLE_DESCRIPTION != 0 {
                p.skip(4).ok_or(bad)?;
            }
            let (trex_duration, trex_size, trex_flags) = trex
                .iter()
                .find(|(id, _)| *id == track_id)
                .map_or((0, 0, 0), |(_, d)| *d);
            let default_duration = if flags & TFHD_DEFAULT_DURATION != 0 {
                p.u32().ok_or(bad)?
            } else {
                trex_duration
            };
            let default_size = if flags & TFHD_DEFAULT_SIZE != 0 {
                p.u32().ok_or(bad)?
            } else {
                trex_size
            };
            let default_flags = if flags & TFHD_DEFAULT_FLAGS != 0 {
                p.u32().ok_or(bad)?
            } else {
                trex_flags
            };

            let Some(track) = tracks.iter_mut().find(|t| t.track_id == track_id) else {
                continue;
            };
            if let Some(tfdt) = child(nodes, traf, b"tfdt") {
                let (data, at) = load(source, node(nodes, tfdt)?)?;
                let bad = Malformed::new(at, "truncated tfdt");
                let mut p = Payload::new(&data);
                let version = p.u32().ok_or(bad)? >> 24;
                let time = if version == 1 {
                    p.u64().ok_or(bad)?
                } else {
                    u64::from(p.u32().ok_or(bad)?)
                };
                // Version 1 values are unsigned in the box; the reference writes a negative one as two's complement.
                track.next_dts = time as i64;
            }
            let base = base_data_offset.unwrap_or(moof_node.header.offset);
            let mut position = base;
            for trun in (0..nodes.len()).filter(|&i| {
                nodes
                    .get(i)
                    .is_some_and(|n| n.parent == Some(traf) && &n.header.fourcc == b"trun")
            }) {
                let (data, at) = load(source, node(nodes, trun)?)?;
                position = read_trun(
                    source,
                    &data,
                    at,
                    base,
                    position,
                    (default_duration, default_size, default_flags),
                    track,
                )?;
            }
        }
    }
    Ok(())
}

/// Appends the samples of one `trun`; returns where the next `trun` of the `traf` continues.
fn read_trun(
    source: &mut dyn ByteSource,
    data: &[u8],
    at: u64,
    base: u64,
    continues: u64,
    defaults: Defaults,
    track: &mut TrackInfo,
) -> Result<u64> {
    let bad = Malformed::new(at, "truncated trun");
    let mut p = Payload::new(data);
    let flags = p.u32().ok_or(bad)? & 0x00FF_FFFF;
    let count = u64::from(p.u32().ok_or(bad)?);
    let mut position = if flags & TRUN_DATA_OFFSET != 0 {
        let offset = i64::from(p.u32().ok_or(bad)? as i32);
        base.checked_add_signed(offset)
            .ok_or(Malformed::new(at, "trun data offset leaves the file"))?
    } else {
        continues
    };
    let first_flags = if flags & TRUN_FIRST_SAMPLE_FLAGS != 0 {
        Some(p.u32().ok_or(bad)?)
    } else {
        None
    };
    let per_sample = [
        TRUN_SAMPLE_DURATION,
        TRUN_SAMPLE_SIZE,
        TRUN_SAMPLE_FLAGS,
        TRUN_SAMPLE_COMPOSITION,
    ]
    .iter()
    .filter(|&&f| flags & f != 0)
    .count()
        * 4;
    if count > MAX_INDEX_ENTRIES || count.saturating_mul(per_sample as u64) > p.remaining() as u64 {
        return Err(Malformed::new(at, "trun sample count does not fit the box").into());
    }
    for index in 0..count {
        let duration = if flags & TRUN_SAMPLE_DURATION != 0 {
            p.u32().ok_or(bad)?
        } else {
            defaults.0
        };
        let size = if flags & TRUN_SAMPLE_SIZE != 0 {
            p.u32().ok_or(bad)?
        } else {
            defaults.1
        };
        let sample_flags = if flags & TRUN_SAMPLE_FLAGS != 0 {
            p.u32().ok_or(bad)?
        } else if index == 0 {
            first_flags.unwrap_or(defaults.2)
        } else {
            defaults.2
        };
        let composition_offset = if flags & TRUN_SAMPLE_COMPOSITION != 0 {
            let offset = i32::from_be_bytes(p.u32().ok_or(bad)?.to_be_bytes());
            if offset < 0 {
                return Err(Error::Unsupported("fragment trun with negative composition offsets"));
            }
            offset
        } else {
            0
        };
        check_range(source.len(), position, u64::from(size))?;
        track.samples.push(Raw {
            offset: position,
            size,
            dts: track.next_dts,
            duration,
            composition_offset,
            sync: sample_flags & SAMPLE_IS_NON_SYNC == 0,
        });
        position = position
            .checked_add(u64::from(size))
            .ok_or(Malformed::new(at, "sample offset overflows"))?;
        track.next_dts = track
            .next_dts
            .checked_add(i64::from(duration))
            .ok_or(Malformed::new(at, "decode time overflows"))?;
    }
    Ok(position)
}

/// The loaded `tkhd` and `mdhd` of a track and what was read from them.
struct Headers<'a> {
    tkhd: &'a [u8],
    mdhd: &'a [u8],
    track_id: u32,
    timescale: u32,
}

/// Builds the init-segment description of a track from `hdlr`, `tkhd`, `mdhd` and the first `stsd` entry.
fn track_setup(
    source: &mut dyn ByteSource,
    nodes: &[BoxNode],
    trak: usize,
    mdia: usize,
    headers: &Headers,
) -> Result<Option<TrackInit>> {
    let Headers {
        tkhd,
        mdhd,
        track_id,
        timescale,
    } = *headers;
    let at = offset_of(nodes, trak);
    let hdlr_node = child(nodes, mdia, b"hdlr").ok_or(Malformed::new(offset_of(nodes, mdia), "missing hdlr box"))?;
    let (hdlr, _) = load(source, node(nodes, hdlr_node)?)?;
    let handler = match hdlr.get(8..12) {
        Some(b"vide") => Handler::Video,
        Some(b"soun") => Handler::Audio,
        Some(b"subt" | b"text" | b"sbtl") => Handler::Subtitle,
        _ => return Ok(None),
    };
    let stbl = child(nodes, mdia, b"minf")
        .and_then(|minf| child(nodes, minf, b"stbl"))
        .ok_or(Malformed::new(offset_of(nodes, mdia), "mdia without minf/stbl"))?;
    let stsd_node = child(nodes, stbl, b"stsd").ok_or(Malformed::new(offset_of(nodes, stbl), "missing stsd box"))?;
    let (stsd, stsd_at) = load(source, node(nodes, stsd_node)?)?;
    let entry_size = be32(&stsd, 8).ok_or(Malformed::new(stsd_at, "truncated stsd"))? as usize;
    let mut sample_entry = stsd
        .get(8..8usize.saturating_add(entry_size))
        .filter(|_| entry_size >= 16)
        .ok_or(Malformed::new(stsd_at, "stsd entry does not fit its box"))?
        .to_vec();
    // The reference muxer writes the video sample entry's `compressorname` from the stream's `encoder` tag
    // (`find_compressor` in libavformat/movenc.c). The served command has `-map_metadata -1` (the route requires it), so
    // there is no tag and the 32-byte field is empty; the source's (`Lavc62.28.103 libx264`) is not copied.
    if handler == Handler::Video {
        if let Some(name) = sample_entry.get_mut(COMPRESSOR_NAME..COMPRESSOR_NAME + 32) {
            name.fill(0);
        }
    }
    // tkhd ends with the picture size in 16.16.
    let size_at = tkhd.len().checked_sub(8).ok_or(Malformed::new(at, "truncated tkhd"))?;
    let fixed = |pos: usize| be32(tkhd, pos).map_or(0, |v| u16::try_from(v >> 16).unwrap_or(0));
    // mdhd language: three 5-bit letters after the duration.
    let language_at = if mdhd.first() == Some(&1) { 32 } else { 20 };
    let packed = mdhd
        .get(language_at..language_at + 2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map_or(0, u16::from_be_bytes);
    let letters = [(packed >> 10) & 0x1F, (packed >> 5) & 0x1F, packed & 0x1F].map(|v| (v + 0x60) as u8);
    let language = if packed != 0 && letters.iter().all(u8::is_ascii_lowercase) {
        letters
    } else {
        *b"und"
    };
    Ok(Some(TrackInit {
        track_id,
        handler,
        timescale,
        duration: 0,
        language,
        width: if handler == Handler::Video { fixed(size_at) } else { 0 },
        height: if handler == Handler::Video {
            fixed(size_at + 4)
        } else {
            0
        },
        width_fraction: 0,
        sample_entry,
        edits: vec![Edit {
            segment_duration: 0,
            media_time: 0,
            media_rate: RATE_ONE,
        }],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfps_header_times_start_at_minus_the_dts_shift_and_stop_at_99() {
        let raw = |dts: i64, composition_offset: i32| Raw {
            offset: 0,
            size: 1,
            dts,
            duration: 25,
            composition_offset,
            sync: false,
        };
        let samples: Vec<Raw> = (0..150).map(|i| raw(i * 25, if i == 3 { -50 } else { 50 })).collect();
        let times = rfps_header_times(&samples).expect("times");
        assert_eq!(times.len(), RFPS_HEADER_SAMPLES);
        assert_eq!((times.first().copied(), times.get(1).copied()), (Some(-50), Some(-25)));
        // Without negative offsets the times start at 0.
        let plain: Vec<Raw> = (0..5).map(|i| raw(i * 25, 50)).collect();
        assert_eq!(rfps_header_times(&plain).expect("times"), vec![0, 25, 50, 75, 100]);
    }

    /// A 16-byte E-AC-3 frame start (48 kHz, 2/0, bsid 16) with the given `numblkscod`, followed by zeros.
    fn eac3_frame(numblkscod: u8) -> [u8; 16] {
        let mut frame = [0u8; 16];
        frame[..6].copy_from_slice(&[0x0B, 0x77, 0x00, 0x07, (numblkscod << 4) | 0x04, 0x80]);
        frame
    }

    fn packet_at(offset: u64) -> Packet {
        Packet {
            stream: 1,
            dts: 0,
            pts: Some(0),
            duration: 0,
            keyframe: true,
            data: crate::remux::session::ByteRange { offset, size: 16 },
        }
    }

    #[test]
    fn sync_frame_durations_come_from_every_frame_and_refuse_a_stream_whose_middle_frames_differ() {
        // Six-block frames at the ends, a one-block frame in the middle: D19 T44-b.
        let mut data = Vec::new();
        for numblkscod in [3, 0, 3] {
            data.extend_from_slice(&eac3_frame(numblkscod));
        }
        let mut packets = [packet_at(0), packet_at(16), packet_at(32)];
        let mut source = crate::source::SliceSource::new(&data);
        let result = set_sync_frame_durations(&mut source, &mut packets, 1);
        assert!(matches!(result, Err(Error::Unsupported(_))), "{result:?}");

        let uniform: Vec<u8> = [3, 3, 3].iter().flat_map(|&n| eac3_frame(n)).collect();
        let mut source = crate::source::SliceSource::new(&uniform);
        let mut packets = [packet_at(0), packet_at(16), packet_at(32)];
        set_sync_frame_durations(&mut source, &mut packets, 1).expect("all frames agree");
        assert!(packets.iter().all(|p| p.duration == 1536));
    }

    use crate::mp4::details::EditEntry;

    fn edit(segment_duration: u64, media_time: i64) -> EditEntry {
        EditEntry {
            segment_duration,
            media_time,
            media_rate: RATE_ONE,
        }
    }

    /// `edit_window` as `(shift, end, delay)`.
    fn window(edits: &[EditEntry], timescale: u32, movie_timescale: u32) -> (i64, Option<i64>, Option<i64>) {
        let w = edit_window(edits, timescale, movie_timescale).expect("ok");
        (w.shift, w.end, w.delay)
    }

    #[test]
    fn edit_window_without_edits_or_with_a_zero_start_changes_nothing() {
        assert_eq!(window(&[], 8000, 1000), (0, None, Some(0)));
        assert_eq!(window(&[edit(200, 0)], 8000, 1000), (0, Some(1600), Some(0)));
        assert_eq!(window(&[edit(0, 0)], 8000, 1000), (0, None, Some(0)));
    }

    #[test]
    fn edit_window_media_time_shifts_and_empty_edits_delay() {
        assert_eq!(window(&[edit(200, 1024)], 8000, 1000), (1024, Some(1600), Some(0)));
        // 128 ms of nothing at 10240 ticks per second is 1310.72, rounded to 1311; then the media from tick 1024.
        assert_eq!(
            window(&[edit(128, -1), edit(200, 1024)], 10240, 1000),
            (1024 - 1311, Some(1311 + 2048), Some(1311))
        );
    }

    /// VID-06: `min_corrected_pts + dts_shift` on the output timeline.
    #[test]
    fn seek_offset_follows_mov_fix_index() {
        let packet = |dts: i64, pts: i64| Packet {
            stream: 0,
            dts,
            pts: Some(pts),
            duration: 1024,
            keyframe: false,
            data: ByteRange { offset: 0, size: 1 },
        };
        // x264 with B-frames and an edit list: the first shown picture at pts 0, decode time −1024.
        let shown = [packet(-1024, 0), packet(0, 4096), packet(1024, 1024)];
        assert_eq!(seek_offset(&shown, Some(0), 0, false), Some(1024));
        // No edit list: `dts_shift` (0 without negative composition offsets).
        assert_eq!(seek_offset(&shown, None, 0, false), Some(0));
        assert_eq!(seek_offset(&shown, None, 1072, false), Some(1072));
        // Pictures before the edit's start (here before an empty edit of 2048) are not shown and do not count.
        let delayed = [packet(0, 1024), packet(1024, 3072), packet(2048, 2048)];
        assert_eq!(seek_offset(&delayed, Some(2048), 0, false), Some(2048 - 1024));
        // Edit list with negative composition offsets (`dts_shift`): not reproduced.
        assert_eq!(seek_offset(&shown, Some(0), 1024, false), None);
        // Audio: AAC's edit of 1024 starts on a frame boundary, the first shown frame is at 0.
        let aac = [packet(-1024, -1024), packet(0, 0), packet(1024, 1024)];
        assert_eq!(seek_offset(&aac, Some(0), 0, true), Some(0));
        // AC-3's edit of 256 starts inside the first frame (kept, with samples skipped): the second frame counts.
        let ac3 = [packet(-256, -256), packet(1280, 1280), packet(2816, 2816)];
        assert_eq!(seek_offset(&ac3, Some(0), 0, true), Some(1280));
        assert_eq!(seek_offset(&ac3, None, 0, true), Some(0));
    }

    #[test]
    fn edit_window_refuses_what_it_does_not_apply() {
        let fast = EditEntry {
            media_rate: 0x2_0000,
            ..edit(1, 0)
        };
        assert!(matches!(edit_window(&[fast], 1000, 1000), Err(Error::Unsupported(_))));
        assert!(matches!(
            edit_window(&[edit(1, 0), edit(1, 5)], 1000, 1000),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            edit_window(&[edit(1, 0), edit(1, -1)], 1000, 1000),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn to_track_ticks_rounds_to_the_nearest() {
        assert_eq!(to_track_ticks(128, 10240, 1000).expect("fits"), 1311);
        assert_eq!(to_track_ticks(1, 3, 2).expect("fits"), 2);
        assert!(to_track_ticks(u64::MAX, u32::MAX, 1).is_err());
    }

    #[test]
    fn ctts_dts_shift_follows_mov_read_ctts() {
        let ctts = |rows: &[(i32, i32)]| -> Vec<u8> {
            let mut out = vec![1, 0, 0, 0];
            out.extend_from_slice(&(rows.len() as u32).to_be_bytes());
            for &(count, duration) in rows {
                out.extend_from_slice(&count.to_be_bytes());
                out.extend_from_slice(&duration.to_be_bytes());
            }
            out
        };
        assert_eq!(
            parse_ctts_dts_shift(&ctts(&[(1, 0), (1, 1500), (1, -500), (1, -1000), (1, 500), (1, 0)]), 0).ok(),
            Some(1000)
        );
        assert_eq!(
            parse_ctts_dts_shift(&ctts(&[(1, 0), (1, i32::MIN), (1, 0), (1, 0)]), 0).ok(),
            Some(i64::from(i32::MAX))
        );
        assert!(matches!(
            parse_ctts_dts_shift(&ctts(&[(1, 0), (1, 512), (1, -512)]), 0),
            Err(Error::Unsupported(_))
        ));
    }
}
