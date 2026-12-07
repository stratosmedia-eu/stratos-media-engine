// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Matroska `Cues` index: where a seek restarts. Read as FFmpeg's demuxer reads it for its seek index
//! (`matroska_parse_cues` and `matroska_add_index_entries` in `libavformat/matroskadec.c`): the `Cues` element is found
//! before the first cluster or through a `SeekHead` before it, each `CuePoint` gives a time (`CueTime`, segment ticks)
//! and per track a cluster position (`CueTrack`, `CueClusterPosition`, relative to the segment's data). This module
//! only reads; [`crate::remux::mkv_remux`] decides whether the index may be trusted for a seek.
//!
//! Every field is file data: sizes are checked against the element, the number of cue points is capped, and an element
//! of unknown size inside the `Cues` is malformed (the seek then reads the whole file, as before).

use super::ebml::{ElementHeader, decode_vint, read_header_clamped, read_payload};
use crate::limits::{MAX_ELEMENT_ID_BYTES, MAX_INDEX_ENTRIES, MAX_METADATA_BOX_SIZE, MAX_VINT_BYTES};
use crate::malformed::{Malformed, Result};
use crate::source::ByteSource;

const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const CLUSTER: u32 = 0x1F43_B675;
/// The `Cues` element.
pub const CUES: u32 = 0x1C53_BB6B;
const CUE_POINT: u32 = 0xBB;
const CUE_TIME: u32 = 0xB3;
const CUE_TRACK_POSITIONS: u32 = 0xB7;
const CUE_TRACK: u32 = 0xF7;
const CUE_CLUSTER_POSITION: u32 = 0xF1;

/// The most `SeekHead` entries looked at: a real file has a handful; the `SeekHead` is read whole, so this bounds the
/// work on a hostile one.
const MAX_SEEK_ENTRIES: usize = 1024;

/// The most top-level elements walked before the first cluster: EBML void padding, `SeekHead`, `Info`, `Tracks`,
/// `Chapters`, `Tags`, `Attachments`, `Cues` are a dozen in a real file.
const MAX_ELEMENTS_BEFORE_CLUSTER: usize = 4096;

/// One `CueTrackPositions` of a cue point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CueEntry {
    /// `CueTime`, in segment ticks.
    pub time: u64,
    /// `CueTrack`: the track number.
    pub track: u64,
    /// `CueClusterPosition`: the cluster's offset from the segment's data.
    pub cluster_position: u64,
}

/// The parsed `Cues`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cues {
    /// The number of `CuePoint` elements (FFmpeg uses no index from fewer than 2).
    pub points: usize,
    /// The second cue point's time (FFmpeg drops an index whose second time is above `1e14 / TimestampScale`).
    pub second_time: Option<u64>,
    /// Every track position of every cue point, in file order.
    pub entries: Vec<CueEntry>,
}

/// An element header inside an in-memory payload: (id, data start, data end), all relative to `data`.
fn header_in(data: &[u8], at: usize, base: u64) -> std::result::Result<(u32, usize, usize), Malformed> {
    let offset = base.saturating_add(at as u64);
    let rest = data
        .get(at..)
        .ok_or(Malformed::new(offset, "element outside its parent"))?;
    let id = decode_vint(rest, offset, MAX_ELEMENT_ID_BYTES)?;
    let id_len = usize::from(id.length);
    let size = decode_vint(rest.get(id_len..).unwrap_or_default(), offset, MAX_VINT_BYTES)?;
    if size.is_unknown() {
        return Err(Malformed::new(offset, "an index element of unknown size"));
    }
    let start = at + id_len + usize::from(size.length);
    let len = usize::try_from(size.value).map_err(|_| Malformed::new(offset, "index element too large"))?;
    let end = start
        .checked_add(len)
        .filter(|&e| e <= data.len())
        .ok_or(Malformed::new(offset, "index element runs past its parent"))?;
    let id = u32::try_from(id.raw).map_err(|_| Malformed::new(offset, "element ID longer than 4 bytes"))?;
    Ok((id, start, end))
}

fn uint_in(data: &[u8], start: usize, end: usize, base: u64) -> std::result::Result<u64, Malformed> {
    let offset = base.saturating_add(start as u64);
    let bytes = data
        .get(start..end)
        .ok_or(Malformed::new(offset, "integer outside its element"))?;
    if bytes.len() > 8 {
        return Err(Malformed::new(offset, "integer longer than 8 bytes"));
    }
    Ok(bytes.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)))
}

/// Parses the payload of a `Cues` element (`data`, which starts at file offset `base`). A cue point without a time, or a
/// track position without a track or a cluster position, is malformed: FFmpeg would take the default 0 there, which this
/// reader does not reproduce, so such an index is not used.
///
/// # Errors
///
/// [`Malformed`] with the offset for a broken element or more entries than [`MAX_INDEX_ENTRIES`].
pub fn parse_cues(data: &[u8], base: u64) -> std::result::Result<Cues, Malformed> {
    let mut cues = Cues::default();
    let mut at = 0;
    while at < data.len() {
        let (id, start, end) = header_in(data, at, base)?;
        at = end;
        if id != CUE_POINT {
            continue;
        }
        cues.points += 1;
        let mut time = None;
        let mut positions: Vec<(Option<u64>, Option<u64>)> = Vec::new();
        let mut inner = start;
        while inner < end {
            let (id, s, e) = header_in(data.get(..end).unwrap_or_default(), inner, base)?;
            inner = e;
            match id {
                CUE_TIME => time = Some(uint_in(data, s, e, base)?),
                CUE_TRACK_POSITIONS => {
                    let (mut track, mut cluster) = (None, None);
                    let mut p = s;
                    while p < e {
                        let (id, ps, pe) = header_in(data.get(..e).unwrap_or_default(), p, base)?;
                        p = pe;
                        match id {
                            CUE_TRACK => track = Some(uint_in(data, ps, pe, base)?),
                            CUE_CLUSTER_POSITION => cluster = Some(uint_in(data, ps, pe, base)?),
                            _ => {}
                        }
                    }
                    positions.push((track, cluster));
                }
                _ => {}
            }
        }
        let point_offset = base.saturating_add(start as u64);
        let time = time.ok_or(Malformed::new(point_offset, "a cue point without a time"))?;
        if cues.points == 2 {
            cues.second_time = Some(time);
        }
        for (track, cluster) in positions {
            let (Some(track), Some(cluster_position)) = (track, cluster) else {
                return Err(Malformed::new(
                    point_offset,
                    "a cue position without its track or cluster",
                ));
            };
            if cues.entries.len() as u64 >= MAX_INDEX_ENTRIES {
                return Err(Malformed::new(point_offset, "more cue entries than the limit"));
            }
            cues.entries.push(CueEntry {
                time,
                track,
                cluster_position,
            });
        }
    }
    Ok(cues)
}

/// The `Cues` of the segment `segment`, found as FFmpeg finds them for a seek: a `Cues` element before the first cluster,
/// or the one a `SeekHead` before the first cluster names. `None` when there is none (or the `SeekHead` names something
/// that is not a `Cues` element).
///
/// # Errors
///
/// [`crate::malformed::Error`] for a broken element on the way or a `Cues` element larger than
/// [`MAX_METADATA_BOX_SIZE`].
pub fn read_cues(source: &mut dyn ByteSource, segment: &ElementHeader) -> Result<Option<Cues>> {
    let data = segment.data_offset();
    let end = segment.end();
    let mut at = data;
    let mut named: Option<u64> = None;
    let mut found: Option<ElementHeader> = None;
    for _ in 0..MAX_ELEMENTS_BEFORE_CLUSTER {
        if at >= end {
            break;
        }
        let header = read_header_clamped(source, at, end)?;
        match header.id {
            CLUSTER => break,
            CUES => {
                found = Some(header);
                break;
            }
            SEEK_HEAD if named.is_none() => named = seek_head_cues(source, &header, data)?,
            _ => {}
        }
        if header.unknown_size {
            break;
        }
        at = header.end();
    }
    let header = match (found, named) {
        (Some(h), _) => h,
        (None, Some(position)) => {
            let header = read_header_clamped(source, position, end)?;
            if header.id != CUES {
                return Ok(None);
            }
            header
        }
        (None, None) => return Ok(None),
    };
    if header.unknown_size || header.data_size > MAX_METADATA_BOX_SIZE {
        return Err(Malformed::new(header.offset, "a Cues element of unknown or too large size").into());
    }
    let payload = read_payload(source, &header)?;
    Ok(Some(parse_cues(&payload, header.data_offset())?))
}

/// The file offset of the `Cues` element a `SeekHead` names, if any.
fn seek_head_cues(source: &mut dyn ByteSource, header: &ElementHeader, segment_data: u64) -> Result<Option<u64>> {
    if header.unknown_size || header.data_size > MAX_METADATA_BOX_SIZE {
        return Ok(None);
    }
    let payload = read_payload(source, header)?;
    let base = header.data_offset();
    let mut at = 0;
    let mut seen = 0;
    while at < payload.len() && seen < MAX_SEEK_ENTRIES {
        seen += 1;
        let (id, start, end) = header_in(&payload, at, base)?;
        at = end;
        if id != SEEK {
            continue;
        }
        let (mut wanted, mut position) = (false, None);
        let mut p = start;
        while p < end {
            let (id, s, e) = header_in(payload.get(..end).unwrap_or_default(), p, base)?;
            p = e;
            match id {
                SEEK_ID => wanted = payload.get(s..e) == Some(&[0x1C, 0x53, 0xBB, 0x6B][..]),
                SEEK_POSITION => position = Some(uint_in(&payload, s, e, base)?),
                _ => {}
            }
        }
        if wanted && let Some(position) = position {
            return Ok(segment_data.checked_add(position));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An element with a one-byte size (payloads under 127 bytes) and an ID of 1 to 4 bytes.
    fn el(id: u32, body: &[u8]) -> Vec<u8> {
        let id_bytes = id.to_be_bytes();
        let skip = id_bytes.iter().take_while(|&&b| b == 0).count();
        let mut out = id_bytes.get(skip..).unwrap_or_default().to_vec();
        out.push(0x80 | u8::try_from(body.len()).expect("small test element"));
        out.extend_from_slice(body);
        out
    }

    fn point(time: u8, track: u8, cluster: u8) -> Vec<u8> {
        let positions = [el(CUE_TRACK, &[track]), el(CUE_CLUSTER_POSITION, &[cluster])].concat();
        el(
            CUE_POINT,
            &[el(CUE_TIME, &[time]), el(CUE_TRACK_POSITIONS, &positions)].concat(),
        )
    }

    #[test]
    fn parse_cues_reads_points_in_order() {
        let data = [point(0, 1, 10), point(40, 1, 90), point(80, 2, 200)].concat();
        let cues = parse_cues(&data, 100).expect("valid");
        assert_eq!(cues.points, 3);
        assert_eq!(cues.second_time, Some(40));
        assert_eq!(
            cues.entries,
            vec![
                CueEntry {
                    time: 0,
                    track: 1,
                    cluster_position: 10
                },
                CueEntry {
                    time: 40,
                    track: 1,
                    cluster_position: 90
                },
                CueEntry {
                    time: 80,
                    track: 2,
                    cluster_position: 200
                },
            ]
        );
    }

    #[test]
    fn parse_cues_refuses_a_point_without_time() {
        let positions = [el(CUE_TRACK, &[1]), el(CUE_CLUSTER_POSITION, &[5])].concat();
        let data = el(CUE_POINT, &el(CUE_TRACK_POSITIONS, &positions));
        assert!(parse_cues(&data, 0).is_err());
    }

    #[test]
    fn parse_cues_refuses_a_position_without_cluster() {
        let data = el(
            CUE_POINT,
            &[el(CUE_TIME, &[1]), el(CUE_TRACK_POSITIONS, &el(CUE_TRACK, &[1]))].concat(),
        );
        assert!(parse_cues(&data, 0).is_err());
    }

    #[test]
    fn parse_cues_refuses_truncated_and_unknown_sizes() {
        let data = [point(0, 1, 10), point(40, 1, 90)].concat();
        for cut in 1..data.len() {
            // Every cut that ends inside an element is malformed, never a panic.
            let _ = parse_cues(data.get(..cut).unwrap_or_default(), 0);
        }
        assert!(parse_cues(data.get(..data.len() - 1).unwrap_or_default(), 0).is_err());
        assert!(parse_cues(&[0xBB, 0xFF], 0).is_err());
    }

    proptest::proptest! {
        #[test]
        fn parse_cues_never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse_cues(&bytes, 0);
        }
    }
}
