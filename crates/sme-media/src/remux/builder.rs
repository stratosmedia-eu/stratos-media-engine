// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The fragment builder (PROBE-04d): the init segment from the tracks' sample entries, and the packets of one segment
//! turned into one `styp` + `moof` + `mdat` through the writers of [`crate::fmp4`]. Packets carry only a [`ByteRange`];
//! the sample bytes are read from the input here, track after track, in the order the `trun` boxes list them.
//!
//! Per track the samples are the packets of that stream in decode order: duration from the packet (when the container
//! gave none, the distance to the next decode time, the last sample taking the one before it), size from the byte range,
//! sync flag from the key flag, composition offset `pts − dts` (0 without a pts), `tfdt` the first decode time of the
//! track in the segment relative to the run's start (below). A negative decode time stays negative
//! (`-avoid_negative_ts disabled`, [`crate::fmp4::fragment`]).
//!
//! **The run's start.** The reference muxer (`movenc.c`, `frag_discont` with edit lists, read for this card) takes the first
//! packet of each track in the run and sets the track's start to `dts − pts`; every `tfdt` is the fragment's first decode time
//! minus that start, and the init segment's `elst` says `media_time = max(0, pts − dts)` of that first packet (segment
//! duration 0). A track whose first packet has `dts = pts` (audio, or video without reordering) is written as it is; a
//! video track whose first packet is `dts −1024, pts 0` is written from `tfdt 0` with composition offset 1024 and an edit
//! that skips 1024. [`RunTimeline`] keeps the start per track across the segments of a run.
//! Limits: at most [`MAX_INDEX_ENTRIES`] samples per track and segment, the payload within
//! [`MAX_PROBE_MEMORY_PER_FILE`] and 4 GiB, offsets and sums checked.

use super::session::Packet;
use crate::fmp4::fragment::{
    SAMPLE_FLAGS_NON_SYNC, SAMPLE_FLAGS_SYNC, SIDX_SIZE, Sample, SidxEntry, TrackFragment, write_mdat_header,
    write_moof, write_sidx,
};
use crate::fmp4::init::Edit;
use crate::fmp4::init::{InitConfig, TrackInit, write_init};
use crate::fmp4::{WriteError, write_styp};
use crate::limits::{MAX_INDEX_ENTRIES, MAX_PROBE_MEMORY_PER_FILE};
use crate::malformed::{Error, Malformed};
use crate::source::ByteSource;
use std::fmt;

/// `ftyp` of the init segment the reference muxer writes for HLS fMP4.
const INIT_BRANDS: [[u8; 4]; 3] = [*b"iso5", *b"iso6", *b"mp41"];
/// Movie time scale of the init segment (the reference writes 1000).
pub const MOVIE_TIMESCALE: u32 = 1000;

/// Why a segment or an init segment could not be built.
#[derive(Debug)]
pub enum BuildError {
    /// Reading the sample bytes failed or the input is malformed (a range outside the file).
    Source(Error),
    /// A value did not fit the writers (a size above 4 GiB, a track count).
    Write(WriteError),
    /// The packets cannot be built into a segment; a fixed reason.
    Invalid(&'static str),
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(e) => e.fmt(f),
            Self::Write(e) => e.fmt(f),
            Self::Invalid(reason) => write!(f, "cannot build the segment: {reason}"),
        }
    }
}

impl std::error::Error for BuildError {}

impl From<Error> for BuildError {
    fn from(value: Error) -> Self {
        Self::Source(value)
    }
}

impl From<Malformed> for BuildError {
    fn from(value: Malformed) -> Self {
        Self::Source(value.into())
    }
}

impl From<WriteError> for BuildError {
    fn from(value: WriteError) -> Self {
        Self::Write(value)
    }
}

/// Writes the init segment (`ftyp` + `moov`) for the tracks, with the brands and movie time scale of the reference run.
///
/// # Errors
///
/// [`BuildError::Write`] when the tracks do not fit the writer (none, too many, a zero ID or time scale, duplicates).
pub fn build_init_segment(tracks: &[TrackInit]) -> Result<Vec<u8>, BuildError> {
    // `movenc.c` adds the Dolby brand `dby1` before `mp41` for a file with AC-3 or E-AC-3.
    let dolby = tracks
        .iter()
        .any(|t| matches!(t.sample_entry.get(4..8), Some(b"ac-3" | b"ec-3")));
    let mut brands = INIT_BRANDS.to_vec();
    if dolby {
        brands.insert(2, *b"dby1");
    }
    // `av01` for AV1 video, before `mp41` (measured).
    if tracks
        .iter()
        .any(|t| t.sample_entry.get(4..8) == Some(b"av01".as_slice()))
    {
        brands.insert(brands.len() - 1, *b"av01");
    }
    Ok(write_init(&InitConfig {
        major_brand: INIT_BRANDS[0],
        minor_version: 512,
        compatible_brands: brands,
        movie_timescale: MOVIE_TIMESCALE,
        movie_duration: 0,
        tracks: tracks.to_vec(),
    })?)
}

/// How the reference muxer is told to fragment (its `movflags` for the HLS fMP4 segments).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FragmentMode {
    /// Jellyfin's `+frag_discont+skip_sidx`: every track starts at `dts − pts` of its first packet, `tfdt` counts from
    /// there, no `sidx` boxes.
    #[default]
    Discontinuous,
    /// The muxer's own `+frag_custom+dash+delay_moov` (no `-hls_segment_options`, Stratos's command): every track
    /// starts at the `dts` of its first packet, each fragment continues where the previous one ended (`start_dts +
    /// track_duration`), the init segment's `elst` carries the start delay, and each segment has one `sidx` per track.
    Continuous,
}

/// One track's clock in [`FragmentMode::Continuous`] (`movenc.c`: `start_dts`, `track_duration`, `end_pts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrackClock {
    stream: usize,
    start_dts: i64,
    track_duration: i64,
    end_pts: i64,
}

/// The starts of the tracks in one run: set by the first packet of each track, kept for all later segments so `tfdt` stays
/// continuous (R-16).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunTimeline {
    mode: FragmentMode,
    starts: Vec<(usize, i64)>,
    timescales: Vec<(usize, u32)>,
    clocks: Vec<TrackClock>,
    /// [`FragmentMode::Discontinuous`]: per stream, where its previous segment ended (`dts + duration` of its last packet;
    /// `movenc.c` clears `frag_discont` after the first packet, so later fragments start at `start_dts + track_duration`).
    ends: Vec<(usize, i64)>,
}

impl RunTimeline {
    /// An empty timeline (the start of a run) in [`FragmentMode::Discontinuous`].
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty timeline in [`FragmentMode::Continuous`]; `timescales` are `(stream index, media time scale)` of the
    /// mapped tracks (the `sidx` boxes name them).
    pub fn continuous(timescales: &[(usize, u32)]) -> Self {
        Self {
            mode: FragmentMode::Continuous,
            timescales: timescales.to_vec(),
            ..Self::default()
        }
    }

    /// The fragment mode of the run.
    pub fn mode(&self) -> FragmentMode {
        self.mode
    }

    fn end(&self, stream: usize) -> Option<i64> {
        self.ends.iter().find(|(s, _)| *s == stream).map(|(_, end)| *end)
    }

    fn set_end(&mut self, stream: usize, end: i64) {
        match self.ends.iter_mut().find(|(s, _)| *s == stream) {
            Some(entry) => entry.1 = end,
            None => self.ends.push((stream, end)),
        }
    }

    /// The start of `stream`'s track: `dts − pts` of the first packet seen (0 without a pts); set when first asked for.
    fn start(&mut self, stream: usize, first: &Packet) -> i64 {
        if let Some((_, start)) = self.starts.iter().find(|(s, _)| *s == stream) {
            return *start;
        }
        let start = first.pts.map_or(0, |pts| first.dts.saturating_sub(pts));
        self.starts.push((stream, start));
        start
    }
}

/// The edit the init segment carries for a track whose first packet of the run is `first`: it skips the composition delay
/// (`max(0, pts − dts)`, in the track's time scale) and has no duration (a fragmented file does not know its length).
pub fn init_edit(first: &Packet) -> Edit {
    let delay = first.pts.map_or(0, |pts| pts.saturating_sub(first.dts)).max(0);
    Edit {
        segment_duration: 0,
        media_time: delay,
        media_rate: 0x1_0000,
    }
}

fn composition(packet: &Packet) -> i64 {
    packet.pts.map_or(0, |pts| pts.saturating_sub(packet.dts))
}

/// The edit list of a track in [`FragmentMode::Continuous`] (`mov_write_edts_tag`, `movenc.c`), from the packets of the
/// track in the first fragment: `start_dts` is the first decode time, `start_cts` the smallest composition offset among
/// the packets with `dts <= 0` (the first one's otherwise). A start (`dts + cts`, the first presentation time) after zero
/// becomes an empty edit of that length in the movie time scale (rounded down) followed by an edit from `start_cts`;
/// otherwise one edit from `−min(dts, 0)`. No edit has a duration: the file's length is not known.
pub fn init_edits_continuous(first_fragment: &[&Packet], timescale: u32, movie_timescale: u32) -> Vec<Edit> {
    let Some(&first) = first_fragment.first() else {
        return Vec::new();
    };
    let start_dts = first.dts;
    let mut start_cts = composition(first);
    for packet in first_fragment {
        if packet.dts <= 0 && start_cts > composition(packet) {
            start_cts = composition(packet);
        }
    }
    // `track->cluster[0]` wins when the first packet is at or after zero and its offset is not the smallest.
    if first.dts >= 0 && start_cts != composition(first) {
        start_cts = composition(first);
    }
    let start = i128::from(start_dts) + i128::from(start_cts);
    let delay = (start * i128::from(movie_timescale)).div_euclid(i128::from(timescale.max(1)));
    let rate = 0x1_0000;
    if delay > 0 {
        vec![
            Edit {
                segment_duration: u64::try_from(delay).unwrap_or(u64::MAX),
                media_time: -1,
                media_rate: rate,
            },
            Edit {
                segment_duration: 0,
                media_time: start_cts,
                media_rate: rate,
            },
        ]
    } else {
        vec![Edit {
            segment_duration: 0,
            media_time: -start_dts.min(0),
            media_rate: rate,
        }]
    }
}

/// A built media segment, in the order it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltSegment {
    /// The `styp` box.
    pub styp: Vec<u8>,
    /// The `sidx` boxes, one per track ([`FragmentMode::Continuous`]); empty otherwise.
    pub sidx: Vec<u8>,
    /// The `moof` box.
    pub moof: Vec<u8>,
    /// The 8-byte `mdat` header.
    pub mdat_header: [u8; 8],
    /// The samples of all tracks, track after track.
    pub payload: Vec<u8>,
}

impl BuiltSegment {
    /// The five parts in file order, as `SegmentSink::write_segment` takes them.
    pub fn parts(&self) -> [&[u8]; 5] {
        [&self.styp, &self.sidx, &self.moof, &self.mdat_header, &self.payload]
    }

    /// The segment as one buffer.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.parts().concat()
    }
}

/// Builds one media segment from `packets` (decode order within each stream; streams may interleave).
///
/// `tracks` names the output tracks in `moof` order as `(stream index, track ID)`; a packet of any other stream is
/// refused. `sequence_number` is the `mfhd` number (1 for the first segment of a run); `timeline` is the run's [`RunTimeline`],
/// the same value for every segment of the run.
///
/// # Errors
///
/// [`BuildError::Invalid`] for no packets, a packet of a stream not in `tracks`, a decode time that goes backwards inside a
/// track or whose distance overflows; [`BuildError::Source`] when a byte range is outside the input; [`BuildError::Write`]
/// when a size does not fit.
pub fn build_segment(
    source: &mut dyn ByteSource,
    sequence_number: u32,
    tracks: &[(usize, u32)],
    timeline: &mut RunTimeline,
    packets: &[Packet],
) -> Result<BuiltSegment, BuildError> {
    if packets.is_empty() {
        return Err(BuildError::Invalid("no packets"));
    }
    if packets
        .iter()
        .any(|p| !tracks.iter().any(|(stream, _)| *stream == p.stream))
    {
        return Err(BuildError::Invalid("packet of a stream that is not mapped"));
    }
    let mut fragments = Vec::new();
    let mut ranges = Vec::new();
    let mut sidx_entries: Vec<SidxEntry> = Vec::new();
    let mut total = 0u64;
    for &(stream, track_id) in tracks {
        let own: Vec<&Packet> = packets.iter().filter(|p| p.stream == stream).collect();
        let Some(&first) = own.first() else {
            continue;
        };
        if own.len() as u64 > MAX_INDEX_ENTRIES {
            return Err(BuildError::Invalid("more samples than the limit in one segment"));
        }
        // Continuous mode: a fragment continues where the previous one of the track ended (`movenc.c`, the first packet
        // of a new fragment takes `dts = start_dts + track_duration` and `pts = end_pts`).
        let clock = timeline.clocks.iter().find(|c| c.stream == stream).copied();
        let continued = match (timeline.mode, clock) {
            (FragmentMode::Continuous, Some(c)) => {
                let dts = c
                    .start_dts
                    .checked_add(c.track_duration)
                    .ok_or(BuildError::Invalid("decode time overflows"))?;
                Some((dts, c.end_pts.saturating_sub(dts)))
            }
            _ => None,
        };
        // Discontinuous mode: the first sample of a later segment starts where the track's previous segment ended.
        let chained = match timeline.mode {
            FragmentMode::Discontinuous => timeline.end(stream),
            FragmentMode::Continuous => None,
        };
        let mut samples = Vec::with_capacity(own.len());
        for (i, packet) in own.iter().enumerate() {
            let duration = match (packet.duration, own.get(i + 1)) {
                // The muxer writes the distance to the next sample of the segment; a packet's own duration is only
                // for the last one (Matroska input has whole milliseconds, so the two differ).
                (_, Some(next)) => {
                    let from = match (i, continued, chained) {
                        (0, Some((dts, _)), _) | (0, None, Some(dts)) => dts,
                        _ => packet.dts,
                    };
                    let gap = next
                        .dts
                        .checked_sub(from)
                        .ok_or(BuildError::Invalid("decode time distance overflows"))?;
                    u32::try_from(gap).map_err(|_| BuildError::Invalid("decode times are not increasing"))?
                }
                (0, None) => samples.last().map_or(0, |s: &Sample| s.duration),
                (given, _) => given,
            };
            let composition_offset = match (i, continued, packet.pts) {
                (0, Some((_, offset)), _) => {
                    i32::try_from(offset).map_err(|_| BuildError::Invalid("composition offset does not fit 32 bits"))?
                }
                (_, _, Some(pts)) => i32::try_from(
                    pts.checked_sub(packet.dts)
                        .ok_or(BuildError::Invalid("composition offset overflows"))?,
                )
                .map_err(|_| BuildError::Invalid("composition offset does not fit 32 bits"))?,
                _ => 0,
            };
            total = total.saturating_add(u64::from(packet.data.size));
            samples.push(Sample {
                duration,
                size: packet.data.size,
                flags: if packet.keyframe {
                    SAMPLE_FLAGS_SYNC
                } else {
                    SAMPLE_FLAGS_NON_SYNC
                },
                composition_offset,
            });
            ranges.push(packet.data);
        }
        if timeline.mode == FragmentMode::Discontinuous
            && let (Some(last), Some(sample)) = (own.last(), samples.last())
        {
            let end = last
                .dts
                .checked_add(i64::from(sample.duration))
                .ok_or(BuildError::Invalid("decode time overflows"))?;
            timeline.set_end(stream, end);
        }
        let base_decode_time = match timeline.mode {
            FragmentMode::Discontinuous => chained
                .unwrap_or(first.dts)
                .checked_sub(timeline.start(stream, first))
                .ok_or(BuildError::Invalid("decode time overflows"))?,
            FragmentMode::Continuous => clock.map_or(0, |c| c.track_duration),
        };
        if timeline.mode == FragmentMode::Continuous {
            let first_dts = continued.map_or(first.dts, |(dts, _)| dts);
            let mut end_pts = clock.map_or(i64::MIN, |c| c.end_pts);
            for (i, (packet, sample)) in own.iter().zip(&samples).enumerate() {
                let dts = if i == 0 { first_dts } else { packet.dts };
                // `movenc.c` adds the packet's own duration (`pkt->duration`), not the distance to the next sample: the
                // two differ for Matroska input, whose durations are whole milliseconds.
                let own_duration = if packet.duration == 0 {
                    sample.duration
                } else {
                    packet.duration
                };
                end_pts = end_pts.max(
                    dts.saturating_add(i64::from(sample.composition_offset))
                        .saturating_add(i64::from(own_duration)),
                );
            }
            let start_dts = clock.map_or(first.dts, |c| c.start_dts);
            let (last, last_sample) = (own.last(), samples.last());
            let track_duration = match (last, last_sample) {
                (Some(last), Some(sample)) => last
                    .dts
                    .saturating_sub(start_dts)
                    .saturating_add(i64::from(sample.duration)),
                _ => 0,
            };
            // The `sidx` of the fragment, from its first sample (`mov_write_sidx_tag`).
            let presentation = first_dts.saturating_add(i64::from(samples.first().map_or(0, |s| s.composition_offset)));
            let mut duration = end_pts.saturating_sub(presentation);
            let mut earliest = presentation;
            if earliest < 0 {
                duration = duration.saturating_add(earliest);
                earliest = 0;
            }
            sidx_entries.push(SidxEntry {
                track_id,
                timescale: timeline
                    .timescales
                    .iter()
                    .find(|(s, _)| *s == stream)
                    .map_or(0, |(_, scale)| *scale),
                earliest_presentation_time: u64::try_from(earliest).unwrap_or(0),
                first_offset: 0,
                referenced_size: 0,
                duration: u32::try_from(duration.max(0)).unwrap_or(u32::MAX),
                starts_with_sap: first.keyframe,
            });
            let state = TrackClock {
                stream,
                start_dts,
                track_duration,
                end_pts,
            };
            match timeline.clocks.iter_mut().find(|c| c.stream == stream) {
                Some(slot) => *slot = state,
                None => timeline.clocks.push(state),
            }
        }
        fragments.push(TrackFragment {
            track_id,
            base_decode_time,
            samples,
        });
    }
    if total > MAX_PROBE_MEMORY_PER_FILE {
        return Err(BuildError::Invalid("segment larger than the in-memory limit"));
    }
    let mut payload = Vec::with_capacity(total as usize);
    for range in ranges {
        let start = payload.len();
        payload.resize(start + range.size as usize, 0);
        source.read_exact_at(range.offset, payload.get_mut(start..).unwrap_or_default())?;
    }
    let payload_len = u32::try_from(payload.len()).map_err(|_| WriteError::new("data larger than 4 GiB"))?;
    let moof = write_moof(sequence_number, &fragments)?;
    // One `sidx` per track, before the `moof`; each says how far the `moof` is (the `sidx` boxes after it) and the size
    // of `moof` + `mdat`.
    let referenced_size = u32::try_from(moof.len() as u64 + 8 + u64::from(payload_len))
        .map_err(|_| WriteError::new("fragment larger than 4 GiB"))?;
    let mut sidx = Vec::new();
    let count = sidx_entries.len();
    for (i, mut entry) in sidx_entries.into_iter().enumerate() {
        entry.first_offset = ((count - 1 - i) * SIDX_SIZE) as u64;
        entry.referenced_size = referenced_size;
        sidx.extend_from_slice(&write_sidx(&entry)?);
    }
    Ok(BuiltSegment {
        styp: write_styp(*b"msdh", 0, &[*b"msdh", *b"msix"])?,
        sidx,
        moof,
        mdat_header: write_mdat_header(payload_len)?,
        payload,
    })
}
