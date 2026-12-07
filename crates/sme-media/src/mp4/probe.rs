// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2002 Francois Revol <revol@free.fr>
// Copyright (c) 2006, 2009 Baptiste Coudurier <baptiste.coudurier@free.fr>
// Copyright (c) Stratos Contributors. Modified: DVD subtitle track and object type mapping, SUB-04.
// Derived from: jellyfin-ffmpeg/libavformat/mov.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/isom.c @ 7250de8375a4

//! The probe of an MP4/MOV file from its boxes (ISO/IEC 14496-12): `mvhd`, per track `tkhd`, `mdhd`, `hdlr`, the first
//! `stsd` entry, and for fragmented files `trex`/`tfhd`/`trun` durations and sizes; the tags (`ftyp`, `udta`, `meta`/`ilst`,
//! handler and compressor names), the bit rate and the frame count. Chapters are not read. A broken file is [`Malformed`]; nothing here panics on file content.

use super::boxes::{BoxNode, walk};
use super::cover;
use super::details::{
    CodecConfig, EditEntry, ac3_config, codec_config, hdr_side_data, parse_edit_list, sample_entry_boxes,
};
use super::samples::read_samples;
use super::tags::{self, Source};
use crate::codec::CodecId;
use crate::frame_rate;
use crate::limits::MAX_INDEX_ENTRIES;
use crate::malformed::{Error, Malformed, Result};
use crate::probe::{
    Chapter, Container, Disposition, FormatInfo, Payload, ProbeResult, Rational, RetainedBytes, StreamExtra,
    StreamInfo, StreamKind, TimeValue, fourcc_string,
};
use crate::source::{ByteSource, read_loadable};
use crate::tag_list::TagList;
use std::collections::HashMap;

fn layout_name(channels: u32) -> Option<&'static str> {
    Some(match channels {
        1 => "mono",
        2 => "stereo",
        3 => "2.1",
        4 => "4.0",
        5 => "5.0",
        6 => "5.1",
        7 => "6.1",
        8 => "7.1",
        _ => return None,
    })
}

/// The indexes of the direct children of `parent`. The walk lists boxes in pre-order, so a box's descendants are the
/// boxes right after it with a greater depth: the scan stays inside the subtree, and every traf of a fragmented file
/// costs only its own boxes, not the whole list (the old scan of all boxes per traf was quadratic).
fn children<'a>(nodes: &'a [BoxNode], parent: usize) -> impl Iterator<Item = usize> + 'a {
    let depth = nodes.get(parent).map_or(usize::MAX, |n| n.depth);
    nodes
        .iter()
        .enumerate()
        .skip(parent + 1)
        .take_while(move |(_, n)| n.depth > depth)
        .filter(move |(_, n)| n.parent == Some(parent))
        .map(|(i, _)| i)
}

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
    children(nodes, parent).find(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == fourcc))
}

fn load(
    source: &mut dyn ByteSource,
    nodes: &[BoxNode],
    parent: usize,
    fourcc: &[u8; 4],
    what: &'static str,
) -> Result<(Vec<u8>, u64)> {
    let index = child(nodes, parent, fourcc).ok_or(Malformed::new(offset_of(nodes, parent), what))?;
    load_node(source, node(nodes, index)?)
}

fn load_node(source: &mut dyn ByteSource, node: &BoxNode) -> Result<(Vec<u8>, u64)> {
    let data = read_loadable(source, node.header.payload_offset(), node.header.payload_size())?;
    Ok((data, node.header.offset))
}

/// Version/flags, creation and modification times, timescale and duration (the layout `mvhd` and `mdhd` share).
fn timescale_duration(data: &[u8], offset: u64, what: &'static str) -> Result<(u32, u64)> {
    let bad = Malformed::new(offset, what);
    let mut p = Payload::new(data);
    let version = p.u32().ok_or(bad)? >> 24;
    if version > 1 {
        return Err(bad.into());
    }
    p.skip(if version == 1 { 16 } else { 8 }).ok_or(bad)?;
    let timescale = p.u32().ok_or(bad)?;
    let duration = if version == 1 {
        p.u64().ok_or(bad)?
    } else {
        match p.u32().ok_or(bad)? {
            u32::MAX => 0,
            d => u64::from(d),
        }
    };
    if timescale == 0 {
        return Err(Malformed::new(offset, "timescale is zero").into());
    }
    Ok((timescale, duration))
}

/// What the MP4 probe found beyond the common model: the brand, whether the file is fragmented, and per track the time
/// scale, the edit list and the codec configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp4Probe {
    /// The major brand of the `ftyp` box (`isom`, `mp42`, `qt  `), `None` when the file has no `ftyp`.
    pub major_brand: Option<[u8; 4]>,
    /// The `moov` box has an `mvex` box: the samples are in movie fragments.
    pub fragmented: bool,
    /// Ticks per second of the movie header (`mvhd`).
    pub movie_timescale: u32,
    /// The tracks, in file order, one per stream of `probe`.
    pub tracks: Vec<Mp4Track>,
    /// The common probe model.
    pub probe: ProbeResult,
}

/// MP4 details of one track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp4Track {
    /// `track_ID` of the `tkhd` box.
    pub track_id: u32,
    /// Ticks per second of the track's media (`mdhd`).
    pub timescale: u32,
    /// The sample entry type (`avc1`, `hvc1`, `mp4a`), `[0; 4]` if the track has none.
    pub sample_entry: [u8; 4],
    /// The entries of the `elst` box (empty without an edit list). Movie time scale for the durations, media time scale
    /// for the start times.
    pub edits: Vec<EditEntry>,
    /// The codec configuration record of the first sample entry with the profile and pixel format derived from it.
    pub codec: CodecConfig,
    /// The presentation time of the first sample (ffprobe's stream `start_time`) where it follows from the edit list and
    /// the first composition offset (no edit list and no offset, or one media edit that starts at the first sample, behind
    /// at most one empty edit); `None` for fragmented files and other edit lists.
    pub start: Option<TimeValue>,
}

/// Probes the file.
///
/// Fails with a [`Malformed`] result for a bad box tree, no `moov`, a missing or short mandatory box, a zero timescale.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    Ok(probe_detailed(source)?.probe)
}

/// Probes the file and keeps the MP4 details (see [`Mp4Probe`]); fails like [`probe`].
pub fn probe_detailed(source: &mut dyn ByteSource) -> Result<Mp4Probe> {
    let nodes = walk(source)?;
    let major_brand = match nodes.iter().find(|n| n.parent.is_none() && &n.header.fourcc == b"ftyp") {
        Some(ftyp) if ftyp.header.payload_size() >= 4 => {
            let mut brand = [0u8; 4];
            source.read_exact_at(ftyp.header.payload_offset(), &mut brand)?;
            Some(brand)
        }
        _ => None,
    };
    let moov = nodes
        .iter()
        .position(|n| n.parent.is_none() && &n.header.fourcc == b"moov")
        .ok_or(Malformed::new(source.len(), "no moov box"))?;
    let (mvhd, mvhd_at) = load(source, &nodes, moov, b"mvhd", "missing mvhd box")?;
    let (movie_timescale, movie_duration) = timescale_duration(&mvhd, mvhd_at, "unsupported or truncated mvhd")?;

    let fragmented = child(&nodes, moov, b"mvex").is_some();
    // A fragmented file whose `moov` still holds samples (`+frag_keyframe` without `empty_moov`): the fragment sums leave
    // those samples out, and ffprobe counts both: left to ffprobe.
    let moov_has_samples = fragmented
        && children(&nodes, moov)
            .filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"trak"))
            .collect::<Vec<_>>()
            .into_iter()
            .any(|trak| {
                read_samples(source, &nodes, trak)
                    .map(|s| !s.is_empty())
                    .unwrap_or(true)
            });
    let fragments = if fragmented {
        let trex = read_trex(source, &nodes, moov)?;
        sum_fragments(source, &nodes, &trex)?
    } else {
        HashMap::new()
    };

    // `isom`: FFmpeg's flag for a file with a `ftyp` box that is not QuickTime's.
    let isom = major_brand.is_some_and(|brand| &brand != b"qt  ");
    let mut file_tags = TagList::default();
    if let Some(ftyp) = nodes.iter().find(|n| n.parent.is_none() && &n.header.fourcc == b"ftyp") {
        let (data, _) = load_node(source, ftyp)?;
        tags::ftyp_tags(&data, &mut file_tags);
    }
    tags::creation_time(&mvhd, &mut file_tags);
    let mut stray = TagList::default();

    let mut streams = Vec::new();
    let mut tracks = Vec::new();
    let mut longest: Option<Timing> = None;
    let mut retained = RetainedBytes::default();
    for (i, node) in nodes.iter().enumerate() {
        if node.parent == Some(moov) && &node.header.fourcc == b"trak" {
            let context = TrackContext {
                fragments: &fragments,
                movie_timescale,
                isom,
                fragmented,
            };
            let (info, timing, details) = read_track(source, &nodes, i, streams.len(), &context, &mut stray)?;
            retained.add(info.codec_private.len(), node.header.offset)?;
            tracks.push(details);
            if longest.is_none_or(|l| {
                u128::from(timing.ticks) * u128::from(l.scale) > u128::from(l.ticks) * u128::from(timing.scale)
            }) {
                longest = Some(timing);
            }
            streams.push(info);
        }
    }
    // Average bit rate over the exact duration (not the millisecond-rounded one): bits * scale / ticks.
    let mut exact = if fragmented {
        longest
    } else {
        Some(Timing {
            ticks: movie_duration,
            scale: movie_timescale,
        })
    };
    // When every stream's start and duration are known the file's duration is the one ffprobe works out from them: the
    // latest end of a stream minus the earliest start, in microseconds (`estimate_timings_from_pts`).
    if moov_has_samples {
        for stream in &mut streams {
            stream.ffprobe_extra = None;
        }
    }
    if !streams.is_empty() && streams.iter().all(|s| s.ffprobe_extra.is_some()) {
        let micros = |ticks: u64, den: u64| {
            u64::try_from((u128::from(ticks) * 1_000_000 + u128::from(den) / 2) / u128::from(den.max(1))).ok()
        };
        let spans: Option<Vec<(u64, u64)>> = streams
            .iter()
            .map(|s| {
                let extra = s.ffprobe_extra.as_ref()?;
                Some((
                    micros(extra.start_pts, s.time_base.den)?,
                    micros(extra.start_pts.checked_add(extra.duration_ts?)?, s.time_base.den)?,
                ))
            })
            .collect();
        if let Some(spans) = spans {
            let first = spans.iter().map(|&(start, _)| start).min().unwrap_or(0);
            let last = spans.iter().map(|&(_, end)| end).max().unwrap_or(0);
            exact = Some(Timing {
                ticks: last.saturating_sub(first),
                scale: 1_000_000,
            });
        }
    }
    let bit_rate = exact
        .filter(|t| t.ticks > 0)
        .and_then(|t| u64::try_from(u128::from(source.len()) * 8 * u128::from(t.scale) / u128::from(t.ticks)).ok());
    for item in children(&nodes, moov) {
        match &node(&nodes, item)?.header.fourcc {
            b"udta" => read_user_data(source, &nodes, item, &mut file_tags, None)?,
            b"meta" => {
                let (data, _) = load_node(source, node(&nodes, item)?)?;
                tags::meta_items(&data, &mut file_tags, None);
            }
            _ => {}
        }
    }
    let duration = exact.map(|t| TimeValue::new(t.ticks, t.scale));
    // A cover picture (`covr` in an `ilst`, under `moov/meta` or `moov/udta/meta`) is a stream ffprobe lists.
    let cover_streams = cover::read_cover_streams(source, &nodes, moov, duration, streams.len())?;
    let has_cover = has_cover_art(source, &nodes, moov)?;
    let attachments_complete = match (&cover_streams, has_cover) {
        (Some(_), _) => true,
        (None, false) => true,
        (None, true) => false,
    };
    if let Some(covers) = cover_streams {
        streams.extend(covers);
    }
    for (key, value) in stray.entries {
        file_tags.set(&key, value);
    }
    file_tags.complete &= stray.complete;
    // The lowest start of the tracks, when every track's start is known.
    let start_time = tracks
        .iter()
        .map(|t| t.start)
        .try_fold(None::<TimeValue>, |lowest, start| {
            let start = start?;
            Some(match lowest {
                Some(l)
                    if u128::from(l.ticks) * u128::from(start.time_base.den) * u128::from(start.time_base.num)
                        <= u128::from(start.ticks) * u128::from(l.time_base.den) * u128::from(l.time_base.num) =>
                {
                    Some(l)
                }
                _ => Some(start),
            })
        })
        .flatten();
    // Chapters: the `chpl` box of `udta`; a chapter track (`tref` `chap`) is not listed, which makes the list incomplete.
    let mut chapters = Vec::new();
    let mut chapters_complete = true;
    for item in children(&nodes, moov).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"udta")) {
        for chpl in children(&nodes, item).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"chpl")) {
            let Some(node) = nodes.get(chpl) else { continue };
            let (data, _) = load_node(source, node)?;
            chapters_complete &= read_chpl(&data, &mut chapters);
        }
    }
    for trak in children(&nodes, moov).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"trak")) {
        for tref in children(&nodes, trak).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"tref")) {
            let Some(node) = nodes.get(tref) else { continue };
            let (data, _) = load_node(source, node)?;
            // The entries of `tref` are boxes: a `chap` entry names the chapter track.
            let mut rest = data.as_slice();
            while let (Some(size), Some(kind)) = (
                rest.get(..4)
                    .and_then(|b| <[u8; 4]>::try_from(b).ok())
                    .map(u32::from_be_bytes),
                rest.get(4..8),
            ) {
                if kind == b"chap" {
                    chapters_complete = false;
                }
                match rest.get(usize::try_from(size).unwrap_or(0).max(8)..) {
                    Some(next) => rest = next,
                    None => break,
                }
            }
        }
    }
    chapters_complete &= Chapter::fill_ends(&mut chapters, duration, start_time);
    Ok(Mp4Probe {
        major_brand,
        fragmented,
        movie_timescale,
        tracks,
        probe: ProbeResult {
            format: FormatInfo {
                container: Container::Mp4,
                attachments_complete,
                duration,
                bit_rate,
                // `mov_probe` scores a file with a `ftyp` box at the maximum.
                probe_score: major_brand.map(|_| 100),
                start_time,
                tags: file_tags.entries,
                tags_complete: file_tags.complete,
            },
            streams,
            chapters,
            chapters_complete,
            analysis_needed: None,
        },
    })
}

/// The chapters of a `chpl` box (`mov_read_chpl`): a version, a count of up to 255, and per chapter a start in units of
/// 100 ns and a title; the ids are the positions. Returns `false` for a title that is not UTF-8. A box too short for the
/// chapters it claims ends the list there, as in FFmpeg.
fn read_chpl(data: &[u8], out: &mut Vec<Chapter>) -> bool {
    let mut p = Payload::new(data);
    let (Some(version), Some(_flags)) = (p.u8(), p.bytes(3)) else {
        return true;
    };
    if version != 0 && p.skip(4).is_none() {
        return true;
    }
    let Some(count) = p.u8() else { return true };
    let mut complete = true;
    for position in 0..count {
        let (Some(start), Some(len)) = (p.u64(), p.u8()) else {
            break;
        };
        let Some(title) = p.bytes(usize::from(len)) else { break };
        let end_of_text = title.iter().position(|&b| b == 0).unwrap_or(title.len());
        let title = title.get(..end_of_text).and_then(|t| std::str::from_utf8(t).ok());
        if title.is_none() {
            complete = false;
        }
        let id = i64::from(position);
        let chapter = Chapter {
            id,
            time_base: Rational {
                num: 1,
                den: 10_000_000,
            },
            start,
            end: None,
            tags: title
                .map(|t| vec![("title".to_owned(), t.to_owned())])
                .unwrap_or_default(),
        };
        // The same id replaces (it cannot repeat inside one box, but a second `chpl` box can).
        match out.iter().position(|c| c.id == id) {
            Some(i) => {
                if let Some(slot) = out.get_mut(i) {
                    *slot = chapter;
                }
            }
            None => out.push(chapter),
        }
    }
    complete
}

/// The defaults of a `trex` box that the sums need: the duration and the size of a sample.
#[derive(Debug, Clone, Copy, Default)]
struct TrexDefaults {
    duration: u32,
    size: u32,
}

const MAX_PROBED_SAMPLES: usize = 32;

/// What the fragments of one track add up to and sample summary for probing.
#[derive(Debug, Clone, Default)]
struct FragmentTrackSummary {
    /// Sum of the sample durations, in the track's time scale.
    duration: u64,
    /// Number of samples.
    samples: u64,
    /// Sum of the sample sizes in bytes.
    bytes: u64,
    /// Up to `MAX_PROBED_SAMPLES` sample references for header / format probing.
    probed_samples: Vec<super::samples::SampleRef>,
    /// Whether all samples in all truns have the same duration.
    constant_duration: bool,
    /// The constant duration if known.
    first_duration: Option<u32>,
    /// Whether any sample has a non-zero composition time offset.
    has_ctts: bool,
}

fn read_trex(source: &mut dyn ByteSource, nodes: &[BoxNode], moov: usize) -> Result<HashMap<u32, TrexDefaults>> {
    let mut defaults = HashMap::new();
    let mvex = child(nodes, moov, b"mvex").unwrap_or(moov);
    for node in nodes
        .iter()
        .filter(|n| n.parent == Some(mvex) && &n.header.fourcc == b"trex")
    {
        let (data, _) = load_node(source, node)?;
        let mut p = Payload::new(&data);
        if p.skip(4).is_some() {
            if let (Some(track_id), Some(_), Some(duration), Some(size)) = (p.u32(), p.u32(), p.u32(), p.u32()) {
                defaults.insert(track_id, TrexDefaults { duration, size });
            }
        }
    }
    Ok(defaults)
}

/// Sum of the sample durations of every movie fragment per track id and probed samples.
fn sum_fragments(
    source: &mut dyn ByteSource,
    nodes: &[BoxNode],
    trex: &HashMap<u32, TrexDefaults>,
) -> Result<HashMap<u32, FragmentTrackSummary>> {
    let mut totals: HashMap<u32, FragmentTrackSummary> = HashMap::new();
    let mut track_dts: HashMap<u32, u64> = HashMap::new();
    let mut implicit_offset: u64 = 0;

    for (t, traf) in nodes.iter().enumerate() {
        if &traf.header.fourcc != b"traf"
            || traf
                .parent
                .is_none_or(|p| nodes.get(p).is_none_or(|n| &n.header.fourcc != b"moof"))
        {
            continue;
        }
        let moof_offset = traf
            .parent
            .and_then(|p| nodes.get(p))
            .map(|n| n.header.offset)
            .unwrap_or(0);
        let tfhd = child(nodes, t, b"tfhd").ok_or(Malformed::new(traf.header.offset, "traf without tfhd"))?;
        let (data, at) = load_node(source, node(nodes, tfhd)?)?;
        let bad = Malformed::new(at, "truncated tfhd");
        let mut p = Payload::new(&data);
        let flags = p.u32().ok_or(bad)?;
        let track_id = p.u32().ok_or(bad)?;
        let defaults = trex.get(&track_id).copied().unwrap_or_default();

        let mut base_data_offset = if flags & 0x01 != 0 {
            p.u64().ok_or(bad)?
        } else if flags & 0x02_0000 != 0 {
            moof_offset
        } else {
            implicit_offset
        };

        if flags & 0x02 != 0 {
            p.skip(4).ok_or(bad)?;
        }
        let default_duration = if flags & 0x08 != 0 {
            p.u32().ok_or(bad)?
        } else {
            defaults.duration
        };
        let default_size = if flags & 0x10 != 0 {
            p.u32().ok_or(bad)?
        } else {
            defaults.size
        };
        let default_flags = if flags & 0x20 != 0 { p.u32().ok_or(bad)? } else { 0 };

        if let Some(tfdt_idx) = child(nodes, t, b"tfdt") {
            let (tfdt_data, tfdt_at) = load_node(source, node(nodes, tfdt_idx)?)?;
            let bad_tfdt = Malformed::new(tfdt_at, "truncated tfdt");
            let mut tp = Payload::new(&tfdt_data);
            let tfdt_flags = tp.u32().ok_or(bad_tfdt)?;
            let decode_time = if tfdt_flags >> 24 == 1 {
                tp.u64().ok_or(bad_tfdt)?
            } else {
                u64::from(tp.u32().ok_or(bad_tfdt)?)
            };
            track_dts.insert(track_id, decode_time);
        }

        let mut current_dts = track_dts.get(&track_id).copied().unwrap_or(0);

        for i in children(nodes, t).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"trun")) {
            let (trun_data, trun_at) = load_node(source, node(nodes, i)?)?;
            let bad_trun = Malformed::new(trun_at, "truncated trun");
            let mut tp = Payload::new(&trun_data);
            let trun_flags = tp.u32().ok_or(bad_trun)?;
            let count = u64::from(tp.u32().ok_or(bad_trun)?);

            let data_offset = if trun_flags & 0x01 != 0 {
                tp.u32().ok_or(bad_trun)? as i32
            } else {
                0
            };
            let first_sample_flags = if trun_flags & 0x04 != 0 {
                Some(tp.u32().ok_or(bad_trun)?)
            } else {
                None
            };

            let per_sample: usize = [0x100u32, 0x200, 0x400, 0x800]
                .iter()
                .filter(|&&f| trun_flags & f != 0)
                .count()
                * 4;
            if count > MAX_INDEX_ENTRIES
                || (per_sample > 0 && count.saturating_mul(per_sample as u64) > tp.remaining() as u64)
            {
                return Err(Malformed::new(trun_at, "trun sample count does not fit the box").into());
            }

            let trun_data_start = if data_offset >= 0 {
                base_data_offset.checked_add(data_offset as u64)
            } else {
                base_data_offset.checked_sub(data_offset.unsigned_abs() as u64)
            }
            .ok_or(Malformed::new(trun_at, "data offset overflow"))?;

            let total = totals.entry(track_id).or_default();
            let overflow = Malformed::new(trun_at, "fragment durations overflow");

            let mut sample_offset = trun_data_start;

            if trun_flags & 0x300 == 0 {
                let dur = count.checked_mul(u64::from(default_duration)).ok_or(overflow)?;
                let bytes = count.checked_mul(u64::from(default_size)).ok_or(overflow)?;

                total.duration = total.duration.checked_add(dur).ok_or(overflow)?;
                total.samples = total.samples.saturating_add(count);
                total.bytes = total.bytes.checked_add(bytes).ok_or(overflow)?;

                if total.first_duration.is_none() {
                    total.first_duration = Some(default_duration);
                    total.constant_duration = true;
                } else if total.first_duration != Some(default_duration) {
                    total.constant_duration = false;
                }

                let to_probe = (MAX_PROBED_SAMPLES.saturating_sub(total.probed_samples.len()))
                    .min(usize::try_from(count).unwrap_or(usize::MAX));

                for s_idx in 0..to_probe {
                    let dts = current_dts.saturating_add(s_idx as u64 * u64::from(default_duration));
                    let off = sample_offset.saturating_add(s_idx as u64 * u64::from(default_size));
                    let sample_flags = if s_idx == 0 {
                        first_sample_flags.unwrap_or(default_flags)
                    } else {
                        default_flags
                    };
                    let sync = (sample_flags & 0x0001_0000 == 0) && (sample_flags & 0x0100_0000 == 0);
                    total.probed_samples.push(super::samples::SampleRef {
                        offset: off,
                        size: default_size,
                        dts,
                        duration: default_duration,
                        composition_offset: 0,
                        sync,
                    });
                }

                current_dts = current_dts.saturating_add(dur);
                sample_offset = sample_offset.saturating_add(bytes);
            } else {
                for s_idx in 0..count {
                    let mut duration = default_duration;
                    let mut size = default_size;
                    let mut sample_flags = if s_idx == 0 {
                        first_sample_flags.unwrap_or(default_flags)
                    } else {
                        default_flags
                    };
                    let mut comp_offset: i32 = 0;

                    if trun_flags & 0x100 != 0 {
                        duration = tp.u32().ok_or(bad_trun)?;
                    }
                    if trun_flags & 0x200 != 0 {
                        size = tp.u32().ok_or(bad_trun)?;
                    }
                    if trun_flags & 0x400 != 0 {
                        sample_flags = tp.u32().ok_or(bad_trun)?;
                    }
                    if trun_flags & 0x800 != 0 {
                        comp_offset = tp.u32().ok_or(bad_trun)? as i32;
                        if comp_offset != 0 {
                            total.has_ctts = true;
                        }
                    }

                    total.duration = total.duration.checked_add(u64::from(duration)).ok_or(overflow)?;
                    total.samples = total.samples.saturating_add(1);
                    total.bytes = total.bytes.checked_add(u64::from(size)).ok_or(overflow)?;

                    if total.first_duration.is_none() {
                        total.first_duration = Some(duration);
                        total.constant_duration = true;
                    } else if total.first_duration != Some(duration) {
                        total.constant_duration = false;
                    }

                    if total.probed_samples.len() < MAX_PROBED_SAMPLES {
                        let sync = (sample_flags & 0x0001_0000 == 0) && (sample_flags & 0x0100_0000 == 0);
                        total.probed_samples.push(super::samples::SampleRef {
                            offset: sample_offset,
                            size,
                            dts: current_dts,
                            duration,
                            composition_offset: comp_offset,
                            sync,
                        });
                    }

                    current_dts = current_dts.saturating_add(u64::from(duration));
                    sample_offset = sample_offset.saturating_add(u64::from(size));
                }
            }

            base_data_offset = sample_offset;
            implicit_offset = sample_offset;
            track_dts.insert(track_id, current_dts);
        }
    }
    Ok(totals)
}

fn read_track(
    source: &mut dyn ByteSource,
    nodes: &[BoxNode],
    trak: usize,
    index: usize,
    context: &TrackContext<'_>,
    file_tags: &mut TagList,
) -> Result<(StreamInfo, Timing, Mp4Track)> {
    let TrackContext {
        fragments,
        movie_timescale,
        isom,
        fragmented,
    } = *context;
    let (tkhd, tkhd_at) = load(source, nodes, trak, b"tkhd", "missing tkhd box")?;
    let mdia = child(nodes, trak, b"mdia").ok_or(Malformed::new(offset_of(nodes, trak), "trak without mdia"))?;
    let (mdhd, mdhd_at) = load(source, nodes, mdia, b"mdhd", "missing mdhd box")?;
    let (hdlr, _) = load(source, nodes, mdia, b"hdlr", "missing hdlr box")?;
    let stbl = child(nodes, mdia, b"minf")
        .and_then(|minf| child(nodes, minf, b"stbl"))
        .ok_or(Malformed::new(offset_of(nodes, mdia), "mdia without minf/stbl"))?;
    let (stsd, stsd_at) = load(source, nodes, stbl, b"stsd", "missing stsd box")?;

    let (timescale, duration) = timescale_duration(&mdhd, mdhd_at, "unsupported or truncated mdhd")?;
    let bad_tkhd = Malformed::new(tkhd_at, "truncated tkhd");
    let mut p = Payload::new(&tkhd);
    let version_flags = p.u32().ok_or(bad_tkhd)?;
    p.skip(if version_flags >> 24 == 1 { 16 } else { 8 }).ok_or(bad_tkhd)?;
    let track_id = p.u32().ok_or(bad_tkhd)?;
    p.skip(4).ok_or(bad_tkhd)?;
    let track_duration = if version_flags >> 24 == 1 {
        p.u64()
    } else {
        p.u32().map(u64::from)
    }
    .ok_or(bad_tkhd)?;
    let size = tkhd.len().checked_sub(8).ok_or(bad_tkhd)?;
    let mut tail = Payload::new(tkhd.get(size..).ok_or(bad_tkhd)?);
    let (width, height) = (tail.u32().ok_or(bad_tkhd)? >> 16, tail.u32().ok_or(bad_tkhd)? >> 16);

    let kind = match hdlr.get(8..12) {
        Some(b"vide") => StreamKind::Video,
        Some(b"soun") => StreamKind::Audio,
        Some(b"subt" | b"text" | b"sbtl" | b"subp") => StreamKind::Subtitle,
        _ => StreamKind::Data,
    };
    let mut entry = sample_entry(&stsd, stsd_at, kind)?;
    let codec_config = codec_config(&stsd, stsd_at, kind)?;
    if kind == StreamKind::Audio && entry.codec == CodecId::Aac && matches!(codec_config.object_type, Some(0x69 | 0x6B))
    {
        entry.codec = CodecId::Mp3;
    }
    // An `mp4v` entry names the codec by the object type of its `esds`: 0x6C is Motion JPEG.
    if kind == StreamKind::Video && entry.codec == CodecId::Mpeg4 && codec_config.object_type == Some(0x6C) {
        entry.codec = CodecId::Mjpeg;
    }
    // mov_read_hdlr and ff_mp4_obj_type: the `subp` handler carries DVD subtitles in `mp4s`/ESDS.
    let dvd_canvas = if kind == StreamKind::Subtitle
        && stsd.get(12..16) == Some(b"mp4s")
        && codec_config.object_type == Some(0xe0)
        && !fragmented
    {
        entry.codec = CodecId::DvdSubtitle;
        crate::subtitles::bitmap::vobsub_canvas(&codec_config.config)
            .ok_or(Error::Unsupported("MP4 DVD subtitle extradata"))?
    } else {
        None
    };
    if kind == StreamKind::Audio && crate::mp4::details::enda_little_endian(&stsd, stsd_at)? {
        entry.codec = match entry.codec {
            CodecId::PcmS16be => CodecId::PcmS16le,
            CodecId::PcmS24be => CodecId::PcmS24le,
            CodecId::PcmS32be => CodecId::PcmS32le,
            CodecId::PcmF32be => CodecId::PcmF32le,
            CodecId::PcmF64be => CodecId::PcmF64le,
            other => other,
        };
    }
    let entry_boxes = sample_entry_boxes(&stsd, stsd_at, kind)?;
    let lossless = lossless_facts(&entry, &codec_config, &entry_boxes);
    let is_pcm = pcm_format(&entry.codec).is_some();
    // The PCM decoder sets the raw depth of the 24- and 32-bit integer formats.
    let pcm_raw_bits = match entry.codec {
        CodecId::PcmS24le | CodecId::PcmS24be => Some(24),
        CodecId::PcmS32le | CodecId::PcmS32be => Some(32),
        _ => None,
    };
    let is_aac = entry.codec == CodecId::Aac;
    let is_opus = entry.codec == CodecId::Opus;
    let (chan_layout, chan_valid) = if kind == StreamKind::Audio {
        let declared = entry.channels.and_then(|c| u8::try_from(c).ok());
        match crate::mp4::details::chan_layout(&stsd, stsd_at, declared) {
            Ok(Some(layout)) => {
                let name = layout.ffprobe_name();
                (name, name.is_some())
            }
            Ok(None) => (None, !entry_boxes.contains(b"chan")),
            Err(_) => (None, false),
        }
    } else {
        (None, true)
    };
    let edits = match child(nodes, trak, b"edts").and_then(|edts| child(nodes, edts, b"elst")) {
        Some(elst) => {
            let (data, at) = load_node(source, node(nodes, elst)?)?;
            parse_edit_list(&data, at)?
        }
        None => Vec::new(),
    };
    // The presentation length of the track is the `tkhd` duration (movie time scale: it follows the edit list, which trims
    // the encoder delay of AAC); a track without one falls back to the media duration of `mdhd`.
    // With an edit list that has one media edit (behind at most one empty edit) FFmpeg's stream duration is that edit's
    // length in the media time scale, rounded to the nearest (`mov_fix_index`): the empty edit is a delay, not
    // part of the stream.
    let edited = match edits.as_slice() {
        [media] | [EditEntry { media_time: -1, .. }, media] if media.media_time >= 0 && !fragmented => Some(
            u64::try_from(
                (u128::from(media.segment_duration) * u128::from(timescale) + u128::from(movie_timescale) / 2)
                    / u128::from(movie_timescale.max(1)),
            )
            .unwrap_or(u64::MAX)
            // `st->duration = FFMIN(st->duration, edit_list_dts_entry_end - start_dts)`: an edit longer than the media (a
            // `elst` rounded up to the movie time scale, 301 ms for 300.05 ms) does not lengthen the stream.
            .min(duration),
        ),
        _ => None,
    };
    let summary = if fragmented { fragments.get(&track_id) } else { None };
    let timing = if fragmented {
        let total_dur = summary.map(|s| s.duration).unwrap_or(0);
        Timing {
            ticks: total_dur,
            scale: timescale,
        }
    } else if edited.is_some() {
        Timing {
            ticks: edited.unwrap_or(0),
            scale: timescale,
        }
    } else if edits.is_empty() {
        Timing {
            ticks: duration,
            scale: timescale,
        }
    } else if track_duration > 0 {
        Timing {
            ticks: track_duration,
            scale: movie_timescale,
        }
    } else {
        Timing {
            ticks: duration,
            scale: timescale,
        }
    };
    let sample_entry: [u8; 4] = stsd.get(12..16).and_then(|f| f.try_into().ok()).unwrap_or([0; 4]);
    let runs = read_stts(source, nodes, stbl)?;
    let (r_frame_rate, avg_frame_rate) = if kind == StreamKind::Video {
        let dts_shift = dts_shift(source, nodes, stbl)?;
        frame_rates(&runs, timescale, summary, dts_shift)
    } else {
        (Some(ZERO_RATE), Some(ZERO_RATE))
    };
    let (bit_rate, nb_frames) = if fragmented {
        if let Some(s) = summary {
            if s.duration > 0 {
                (
                    u64::try_from(
                        (u128::from(s.bytes) * u128::from(timescale) * 8 * 2 + u128::from(s.duration))
                            / (u128::from(s.duration) * 2),
                    )
                    .ok(),
                    None,
                )
            } else {
                (None, None)
            }
        } else {
            (None, None)
        }
    } else {
        let samples: u64 = runs.iter().map(|&(n, _)| u64::from(n)).sum();
        // The media duration of `mdhd` as FFmpeg reads it before it applies the edit list, cut to the total of the `stts`
        // durations when that is shorter (`mov_read_stts`: `st->duration = FFMIN(st->duration, duration)`,: an
        // MP4 muxer's edit-list padding makes `mdhd` longer); a PCM-like audio track (one tick per sample) has no bit
        // rate from the container.
        let uncompressed = kind == StreamKind::Audio && matches!(runs.as_slice(), [(_, 1)]);
        let stts_total: u64 = runs
            .iter()
            .map(|&(n, d)| u64::from(n).saturating_mul(u64::from(d)))
            .fold(0, u64::saturating_add);
        let rate_duration = if stts_total > 0 {
            duration.min(stts_total)
        } else {
            duration
        };
        let bit_rate = match sample_bytes(source, nodes, stbl)? {
            Some(bytes) if rate_duration > 0 && (!uncompressed || is_pcm) => {
                u64::try_from(u128::from(bytes) * 8 * u128::from(timescale) / u128::from(rate_duration)).ok()
            }
            _ => None,
        };
        (bit_rate, (!runs.is_empty()).then_some(samples))
    };
    let mut tags = TagList::default();
    tags::creation_time(&mdhd, &mut tags);
    tags::handler_name(&hdlr, isom, &mut tags);
    if matches!(kind, StreamKind::Video | StreamKind::Audio) {
        if !isom {
            if let Some(id) = stsd.get(28..32).and_then(|b| <[u8; 4]>::try_from(b).ok()) {
                tags.set("vendor_id", fourcc_string(u32::from_le_bytes(id)));
            }
        }
        if kind == StreamKind::Video {
            if let Some(field) = stsd.get(58..90).and_then(|b| <[u8; 32]>::try_from(b).ok()) {
                tags::compressor_name(&field, &mut tags);
            }
        }
    }
    for udta in children(nodes, trak).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"udta")) {
        read_user_data(source, nodes, udta, &mut tags, Some(&mut *file_tags))?;
    }
    let stbl_samples = if !fragmented
        && (matches!(
            entry.codec,
            CodecId::H264
                | CodecId::Hevc
                | CodecId::Vp9
                | CodecId::Mjpeg
                | CodecId::Mpeg4
                | CodecId::Ac3
                | CodecId::Eac3
                | CodecId::Mp3
        )) {
        read_samples(source, nodes, trak).ok()
    } else {
        None
    };
    let samples: &[super::samples::SampleRef] = if fragmented {
        summary.map(|s| s.probed_samples.as_slice()).unwrap_or(&[])
    } else {
        stbl_samples.as_deref().unwrap_or(&[])
    };
    // VP9: the decoder's colour space and range come from the first key frame's header.
    let vp9_frame = if entry.codec == CodecId::Vp9 && kind == StreamKind::Video {
        first_vp9_frame(source, samples)?
    } else {
        None
    };
    // MJPEG and MPEG-4 Part 2: the decoder's fields come from the first frame and the VOL header.
    let mjpeg_sof = if entry.codec == CodecId::Mjpeg && kind == StreamKind::Video {
        first_mjpeg_sof(source, samples)?
    } else {
        None
    };
    let mpeg4_vol = if entry.codec == CodecId::Mpeg4 && kind == StreamKind::Video {
        if first_sample_has_divx_marker(source, samples)? {
            None
        } else {
            mpeg4_vol_of(&codec_config, samples, (entry.width, entry.height))
        }
    } else {
        None
    };
    let signal = video_signal(
        kind,
        &entry.codec,
        &stsd,
        &codec_config,
        (entry.width, entry.height),
        (width, height),
        FirstFrame {
            vp9: vp9_frame,
            mjpeg: mjpeg_sof.as_ref(),
            mpeg4: mpeg4_vol.as_ref(),
        },
    );
    let (side_data, hdr_ok) = match hdr_side_data(&stsd, stsd_at, kind)? {
        Some(list) => (list, true),
        None => (Vec::new(), false),
    };
    let mut side_data = side_data;
    let mut unhandled_boxes = entry_boxes.iter().any(|b| UNHANDLED_SIDE_DATA_BOXES.contains(b));
    if kind == StreamKind::Video && entry_boxes.contains(b"clap") {
        match clap_of(&stsd, (entry.width.unwrap_or(width), entry.height.unwrap_or(height))) {
            Clap::None => {}
            // The order against the HDR entries is not measured: a crop beside another side data entry goes to ffprobe.
            Clap::Crop(crop) if side_data.is_empty() => side_data.push(crate::probe::SideData::FrameCropping(crop)),
            Clap::Crop(_) | Clap::Unhandled => unhandled_boxes = true,
        }
    }
    let side_data_absent = matrix_is_identity(&tkhd, size) && !unhandled_boxes && hdr_ok;
    let mut info = StreamInfo {
        index,
        side_data,
        side_data_absent,
        kind,
        codec: entry.codec,
        profile: codec_config
            .profile
            .map(str::to_owned)
            .or_else(|| mjpeg_sof.as_ref().map(|sof| sof.profile.to_owned()))
            .or_else(|| {
                mpeg4_vol
                    .as_ref()
                    .and_then(|vol| crate::mpeg4_vol::profile_name(vol.profile?).map(str::to_owned))
            }),
        width: dvd_canvas
            .map(|(w, _)| w)
            .or_else(|| (kind == StreamKind::Video).then_some(entry.width.unwrap_or(width))),
        height: dvd_canvas
            .map(|(_, h)| h)
            .or_else(|| (kind == StreamKind::Video).then_some(entry.height.unwrap_or(height))),
        pix_fmt: codec_config
            .pix_fmt
            .map(str::to_owned)
            .or_else(|| mjpeg_sof.as_ref().map(|sof| sof.pixel_format.to_owned()))
            .or_else(|| mpeg4_vol.as_ref().map(|_| "yuv420p".to_owned())),
        sample_rate: entry.sample_rate,
        channels: entry.channels,
        channel_layout: if is_pcm {
            chan_layout
        } else if is_opus {
            crate::opus_head::parse(
                Some(&codec_config.config),
                entry.channels.and_then(|c| u8::try_from(c).ok()).unwrap_or(2),
            )
            .ok()
            .and_then(|h| h.channel_layout)
        } else {
            chan_layout.or_else(|| {
                if is_aac {
                    // The AudioSpecificConfig's channel configuration names the layout.
                    crate::mpeg4audio::ffprobe_layout(&codec_config.config)
                } else {
                    entry.channels.and_then(layout_name)
                }
            })
        },
        // MJPEG states no level (ffprobe prints -99); MPEG-4 Part 2 has the visual object sequence's.
        level: codec_config
            .level
            .or_else(|| mjpeg_sof.as_ref().map(|_| -99))
            .or_else(|| mpeg4_vol.as_ref().and_then(|vol| vol.level.map(i32::from))),
        bits_per_raw_sample: pcm_raw_bits
            .or(codec_config.bits_per_raw_sample)
            .or_else(|| mjpeg_sof.as_ref().map(|sof| u32::from(sof.bits_per_sample))),
        nal_length_size: codec_config.nal_length_size,
        sample_aspect_ratio: signal.sample_aspect_ratio,
        display_aspect_ratio: signal.display_aspect_ratio,
        field_order: signal.field_order,
        color_range: signal.color_range,
        color_space: signal.color_space,
        color_transfer: signal.color_transfer,
        color_primaries: signal.color_primaries,
        video_signal_known: signal.known,
        codec_tag: u32::from_le_bytes(sample_entry),
        r_frame_rate,
        avg_frame_rate,
        time_base: Rational {
            num: 1,
            den: u64::from(timescale),
        },
        duration: Some(TimeValue::new(timing.ticks, timing.scale)),
        language: language(&mdhd),
        disposition: Disposition {
            default: version_flags & 1 != 0,
            ..Disposition::default()
        },
        bit_rate,
        nb_frames,
        tags: tags.entries,
        tags_complete: tags.complete,
        ffprobe_extra: None,
        codec_private: codec_config.config.clone(),
    };
    // FLAC and ALAC: the decoder takes rate, channels, layout and depth from the STREAMINFO or the cookie.
    if let Some(facts) = &lossless {
        info.sample_rate = Some(facts.sample_rate);
        info.channels = Some(facts.channels);
        info.channel_layout = Some(facts.layout);
        info.bits_per_raw_sample = Some(facts.bits);
    }
    // A full-range 8-bit stream is a `yuvj*` format; 4:4:4 with RGB matrix coefficients is not answered
    // (`decoder_pix_fmt`).
    if kind == StreamKind::Video
        && let (Some(coded_width), Some(coded_height)) = (entry.width, entry.height)
    {
        let container = container_video(&stsd, (coded_width, coded_height), (width, height));
        info.pix_fmt = crate::video_signal::decoder_pix_fmt(
            &info.codec,
            &container,
            &info.codec_private,
            info.pix_fmt.take(),
            &mut info.video_signal_known,
        );
    }
    let start = if fragmented {
        summary.and_then(|s| s.probed_samples.first()).and_then(|first| {
            let pts = i64::try_from(first.dts)
                .ok()?
                .checked_add(i64::from(first.composition_offset))?;
            let ticks = u64::try_from(pts).ok()?;
            Some(TimeValue::new(ticks, timescale))
        })
    } else {
        let first_cts = first_composition_offset(source, nodes, stbl)?;
        let has_ctts = child(nodes, stbl, b"ctts").is_some();
        // AC-3, E-AC-3 and MP3 audio: an edit that begins inside a sample cuts the decoder delay from that packet and keeps
        // it, shifting the timestamps so the first packet shows at the edit's delay (`mov_fix_index`).
        let cut_inside_sample = kind == StreamKind::Audio
            && matches!(
                info.codec,
                CodecId::Ac3 | CodecId::Eac3 | CodecId::Mp3 | CodecId::Opus | CodecId::Aac
            );
        track_start(
            &edits,
            first_cts,
            &runs,
            has_ctts,
            cut_inside_sample,
            movie_timescale,
            timescale,
        )
    };
    // The media duration in the media time scale when there is no edit list.
    let duration_ts = if fragmented {
        summary.map(|s| s.duration)
    } else if edits.is_empty() {
        Some(duration)
    } else {
        edited
    };
    // AC-3 and E-AC-3: the stream is answered when the `dac3`/`dec3` box and the first sample headers agree
    // with the sample entry; ffprobe's bit rate is the one in those headers, not the sample sizes over the duration.
    let ac3 = if kind == StreamKind::Audio && matches!(info.codec, CodecId::Ac3 | CodecId::Eac3) {
        ac3_facts(source, samples, &stsd, stsd_at, &info)?
    } else {
        None
    };
    if let Some(facts) = &ac3 {
        info.bit_rate = Some(facts.bit_rate);
        info.channel_layout = Some(facts.layout);
    }
    let mp3 = if kind == StreamKind::Audio && info.codec == CodecId::Mp3 {
        mp3_facts(source, samples, &info)?
    } else {
        None
    };
    if let Some(facts) = &mp3 {
        info.sample_rate = Some(facts.sample_rate);
        info.channels = Some(facts.channels);
        info.channel_layout = Some(facts.layout);
    }
    // H.264/HEVC: the decoder's fields need a first sample FFmpeg can split into NAL units; one that points at
    // other data (a moved `mdat`) or runs past the file is not decoded, and ffprobe prints none of them.
    if kind == StreamKind::Video
        && matches!(info.codec, CodecId::H264 | CodecId::Hevc)
        && !first_sample_splits(
            source,
            samples,
            crate::nal_split::length_size(info.codec == CodecId::Hevc, &codec_config.config),
        )?
    {
        info.video_signal_known = false;
    }
    if let (Some(start), Some(duration_ts)) = (start, duration_ts) {
        let audio_extra = AudioExtra {
            ac3: ac3.as_ref(),
            mp3: mp3.as_ref(),
            chan_valid,
            bits_per_sample: entry.bits_per_sample,
            lossless: lossless.as_ref(),
        };
        info.ffprobe_extra = ffprobe_extra(&info, track_id, start.ticks, duration_ts, &audio_extra);
    }
    let details = Mp4Track {
        track_id,
        timescale,
        sample_entry,
        edits,
        codec: codec_config,
        start,
    };
    Ok((info, timing, details))
}

/// The largest first video sample read to check its NAL units; a larger one is left to ffprobe.
const MAX_FIRST_SAMPLE_BYTES: u32 = 4 << 20;

/// Whether the first sample of an H.264/HEVC track lies inside the file and splits into NAL units as FFmpeg's decoder
/// splits it (`nal_split`); false for a missing length size, an empty track or a sample over the read limit.
fn first_sample_splits(
    source: &mut dyn ByteSource,
    samples: &[super::samples::SampleRef],
    length_size: Option<usize>,
) -> Result<bool> {
    let Some(length_size) = length_size else {
        return Ok(false);
    };
    let Some(sample) = samples.first() else {
        return Ok(false);
    };
    if sample.size > MAX_FIRST_SAMPLE_BYTES {
        return Ok(false);
    }
    let mut bytes = vec![0_u8; usize::try_from(sample.size).unwrap_or(0)];
    if source.read_exact_at(sample.offset, &mut bytes).is_err() {
        return Ok(false);
    }
    Ok(crate::nal_split::splits(&bytes, length_size))
}

/// The header of the first sample of a VP9 track, or `None` when it cannot be read or is not a key frame.
fn first_vp9_frame(
    source: &mut dyn ByteSource,
    samples: &[super::samples::SampleRef],
) -> Result<Option<crate::vp9_header::Vp9KeyFrame>> {
    let Some(sample) = samples.first() else {
        return Ok(None);
    };
    let len = usize::try_from(sample.size)
        .unwrap_or(0)
        .min(crate::vp9_header::HEADER_BYTES);
    let mut bytes = vec![0u8; len];
    if source.read_exact_at(sample.offset, &mut bytes).is_err() {
        return Ok(None);
    }
    Ok(crate::vp9_header::parse_key_frame(&bytes).ok())
}

/// What the `dac3`/`dec3` box and the first sample headers of an AC-3 or E-AC-3 track state.
struct Ac3Facts {
    /// ffprobe's `Audio Service Type`.
    service_type: u32,
    /// The bit rate of the sync headers, in bit/s.
    bit_rate: u64,
    /// ffprobe's `channel_layout`.
    layout: &'static str,
}

/// Samples whose sync headers must agree with each other (the decoder probes a handful of frames).
const AC3_PROBED_SAMPLES: usize = 8;

/// The AC-3 or E-AC-3 facts of track `trak`, or `None` when ffprobe's answer cannot be stated from them: no `dac3`/`dec3`
/// box, a sync header that is not a plain independent frame, headers that disagree with each other, with the box or with
/// the sample entry's rate and channel count, or a layout without a name.
fn ac3_facts(
    source: &mut dyn ByteSource,
    samples: &[super::samples::SampleRef],
    stsd: &[u8],
    stsd_at: u64,
    info: &StreamInfo,
) -> Result<Option<Ac3Facts>> {
    let eac3 = match info.codec {
        CodecId::Ac3 => false,
        CodecId::Eac3 => true,
        _ => return Ok(None),
    };
    let Some(config) = ac3_config(stsd, stsd_at, eac3)? else {
        return Ok(None);
    };
    let mut first: Option<crate::ac3_header::Ac3Header> = None;
    for sample in samples.iter().take(AC3_PROBED_SAMPLES) {
        let mut bytes = vec![0u8; usize::try_from(sample.size).unwrap_or(0).min(32)];
        if source.read_exact_at(sample.offset, &mut bytes).is_err() {
            return Ok(None);
        }
        let Ok(header) = crate::ac3_header::parse(&bytes) else {
            return Ok(None);
        };
        match &first {
            None => first = Some(header),
            Some(f)
                if f.sample_rate == header.sample_rate
                    && f.channels == header.channels
                    && f.channel_layout_mask == header.channel_layout_mask
                    && f.bit_rate == header.bit_rate
                    && f.bitstream_id == header.bitstream_id => {}
            Some(_) => return Ok(None),
        }
    }
    let Some(header) = first else { return Ok(None) };
    // E-AC-3 dependent substreams or an unnamed layout change what the decoder reports.
    let independent = header.frame_type.is_none_or(|t| t == 0) && header.substream_id.is_none_or(|s| s == 0);
    let agrees = independent
        && header.channel_mode == config.channel_mode
        && header.lfe == config.lfe
        && Some(header.sample_rate) == info.sample_rate
        && Some(header.channels) == info.channels;
    // The layout is the `dac3`/`dec3` one, which the sample entry's channel count alone does not give (6 is `5.1(side)`).
    let layout = header.channel_layout();
    Ok(agrees.then_some(layout).flatten().map(|layout| Ac3Facts {
        service_type: config.service_type,
        bit_rate: u64::from(header.bit_rate),
        layout,
    }))
}

/// What the first frame of an MP3 track states.
struct Mp3Facts {
    sample_rate: u32,
    channels: u32,
    layout: &'static str,
}

/// Reads the first frame of an MP3 track through `mpeg_audio_header::parse`.
fn mp3_facts(
    source: &mut dyn ByteSource,
    samples: &[super::samples::SampleRef],
    info: &StreamInfo,
) -> Result<Option<Mp3Facts>> {
    let Some(first) = samples.first() else {
        return Ok(None);
    };
    let mut bytes = vec![0u8; usize::try_from(first.size).unwrap_or(0).min(32)];
    if source.read_exact_at(first.offset, &mut bytes).is_err() {
        return Ok(None);
    }
    let Ok(header) = crate::mpeg_audio_header::parse(&bytes) else {
        return Ok(None);
    };
    if header.layer != 3 {
        return Ok(None);
    }
    let channels = u32::from(header.channels);
    let Some(layout) = layout_name(channels) else {
        return Ok(None);
    };
    if info.sample_rate.is_some_and(|r| r != header.sample_rate) || info.channels.is_some_and(|c| c != channels) {
        return Ok(None);
    }
    Ok(Some(Mp3Facts {
        sample_rate: header.sample_rate,
        channels,
        layout,
    }))
}

/// The text boxes of one `udta` box (and of the `meta` box in it) into `target`; `file` takes the numbers whose FFmpeg
/// helper writes to the file's tags whatever the place (`None` when `target` is the file's).
fn read_user_data(
    source: &mut dyn ByteSource,
    nodes: &[BoxNode],
    udta: usize,
    target: &mut TagList,
    mut file: Option<&mut TagList>,
) -> Result<()> {
    for item in children(nodes, udta) {
        let node = node(nodes, item)?;
        let (data, _) = load_node(source, node)?;
        match &node.header.fourcc {
            b"meta" => tags::meta_items(&data, target, file.as_deref_mut()),
            fourcc => tags::text_box(*fourcc, &data, Source::Udta, target, file.as_deref_mut()),
        }
    }
    Ok(())
}

/// The sample format ffprobe prints and the bits per sample for a PCM codec of a MOV sample entry.
fn pcm_format(codec: &CodecId) -> Option<(&'static str, u32)> {
    Some(match codec {
        CodecId::PcmU8 => ("u8", 8),
        CodecId::PcmS16le | CodecId::PcmS16be => ("s16", 16),
        CodecId::PcmS24le | CodecId::PcmS24be => ("s32", 24),
        CodecId::PcmS32le | CodecId::PcmS32be => ("s32", 32),
        CodecId::PcmF32le | CodecId::PcmF32be => ("flt", 32),
        CodecId::PcmF64le | CodecId::PcmF64be => ("dbl", 64),
        _ => return None,
    })
}

struct AudioExtra<'a> {
    ac3: Option<&'a Ac3Facts>,
    mp3: Option<&'a Mp3Facts>,
    chan_valid: bool,
    bits_per_sample: Option<u16>,
    lossless: Option<&'a LosslessFacts>,
}

/// What the FLAC STREAMINFO or the ALAC cookie of a sample entry states.
struct LosslessFacts {
    sample_rate: u32,
    channels: u32,
    layout: &'static str,
    sample_fmt: &'static str,
    bits: u32,
    extradata_size: usize,
}

/// The decoder's channel layouts by channel count: FLAC's `flac_channel_layouts` and ALAC's `ff_alac_ch_layouts`.
const FLAC_LAYOUTS: [&str; 8] = ["mono", "stereo", "3.0", "quad", "5.0(side)", "5.1(side)", "6.1", "7.1"];
const ALAC_LAYOUTS: [&str; 8] = ["mono", "stereo", "3.0", "4.0", "5.0", "5.1", "6.1(back)", "7.1(wide)"];
/// The length of FFmpeg's extradata for FLAC (the STREAMINFO) and for ALAC (the whole `alac` atom).
const FLAC_EXTRADATA_BYTES: usize = 34;
const ALAC_EXTRADATA_BYTES: usize = 36;

/// FLAC in MP4 and ALAC: answered only for the sample entries the reference was measured on, with the
/// configuration box agreeing with the entry. FLAC: a `dfLa` with the STREAMINFO alone (and `btrt`), 16 or 24 bits.
/// ALAC: an `alac` box (and `btrt`), 16 or 24 bits.
/// Any other box (`chan`, `wave`, ...) could change what the demuxer or decoder does, so the stream falls back.
fn lossless_facts(entry: &SampleEntry, config: &CodecConfig, boxes: &[[u8; 4]]) -> Option<LosslessFacts> {
    let (rate, channels, bits, layouts, extradata_size) = match entry.codec {
        CodecId::Flac => {
            if boxes != [*b"dfLa"] && boxes != [*b"dfLa", *b"btrt"] {
                return None;
            }
            let info = config.flac?;
            (
                info.sample_rate,
                u32::from(info.channels),
                u32::from(info.bits_per_sample),
                &FLAC_LAYOUTS,
                FLAC_EXTRADATA_BYTES,
            )
        }
        CodecId::Alac => {
            if boxes != [*b"alac"] && boxes != [*b"alac", *b"btrt"] {
                return None;
            }
            let cookie = config.alac?;
            // A cookie with zero channels is FFmpeg's "take the container's count" case; the reference measured on it
            // (`mut_alac_channels0.mp4`) prints no streams, so it falls back.
            if cookie.channels == 0 {
                return None;
            }
            let channels = u32::from(cookie.channels);
            (
                cookie.sample_rate,
                channels,
                u32::from(cookie.bit_depth),
                &ALAC_LAYOUTS,
                ALAC_EXTRADATA_BYTES,
            )
        }
        _ => return None,
    };
    // The entry must say what the configuration box says (the muxer writes a different rate in the entry above 65535 Hz:
    // such a file falls back).
    if entry.sample_rate != Some(rate) || entry.channels != Some(channels) {
        return None;
    }
    let sample_fmt = match (entry.codec == CodecId::Flac, bits) {
        (true, 16) => "s16",
        (true, 24) => "s32",
        (false, 16) => "s16p",
        (false, 24) => "s32p",
        _ => return None,
    };
    let layout = layouts.get(usize::try_from(channels).ok()?.checked_sub(1)?)?;
    Some(LosslessFacts {
        sample_rate: rate,
        channels,
        layout,
        sample_fmt,
        bits,
        extradata_size,
    })
}

/// The fields ffprobe prints beyond the model for an H.264 or AAC (LC) stream of a progressive file; `None` for
/// every other stream and for streams whose value for one of them cannot be stated from the container and the SPS (for
/// example an SPS without the bitstream restriction, whose `has_b_frames` the decoder works out from the pictures).
fn ffprobe_extra(
    info: &StreamInfo,
    track_id: u32,
    start_pts: u64,
    duration_ts: u64,
    audio: &AudioExtra<'_>,
) -> Option<StreamExtra> {
    use crate::codec_long_name::long_name;
    let codec_long_name = long_name(&info.codec)?;
    let extradata_size = info.codec_private.len();
    match (&info.codec, info.kind) {
        (CodecId::DvdSubtitle, StreamKind::Subtitle) => Some(StreamExtra {
            codec_long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: None,
            bits_per_sample: 0,
            initial_padding: 0,
            id: Some(track_id),
            start_pts,
            duration_ts: Some(duration_ts),
            extradata_size,
            audio_service_type: None,
        }),
        (CodecId::H264, StreamKind::Video) if info.video_signal_known => {
            let record = &info.codec_private;
            let sps = crate::h264_sps::sps_of_avcc(record).ok().flatten()?;
            let vui = sps.vui?;
            let mime = format!(
                "avc1.{:02x}{:02x}{:02x}",
                record.get(1)?,
                record.get(2)?,
                record.get(3)?
            );
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: mime,
                coded_size: Some((info.width?, info.height?)),
                has_b_frames: Some(vui.num_reorder_frames?),
                chroma_location: Some(
                    [
                        "unspecified",
                        "left",
                        "center",
                        "topleft",
                        "top",
                        "bottomleft",
                        "bottom",
                    ]
                    .get(usize::from(vui.chroma_location))
                    .copied()?,
                )
                // ffprobe leaves an unspecified location out (`print_str_opt`), as for HEVC.
                .filter(|&name| name != "unspecified"),
                sample_fmt: None,
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Hevc, StreamKind::Video) if info.video_signal_known => {
            let sps = crate::hevc_sps::sps_of_hvcc(&info.codec_private).ok().flatten()?;
            // Only 4:2:0 has a chroma location (`export_stream_params`): `left` unless the VUI states one.
            let chroma_location = (sps.chroma_format_idc == 1).then(|| {
                let code = sps.vui.map_or(1, |v| v.common.chroma_location);
                [
                    "unspecified",
                    "left",
                    "center",
                    "topleft",
                    "top",
                    "bottomleft",
                    "bottom",
                ]
                .get(usize::from(code))
                .copied()
            });
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: String::new(),
                coded_size: Some((sps.width, sps.height)),
                has_b_frames: Some(sps.num_reorder_pics),
                chroma_location: chroma_location.flatten().filter(|&n| n != "unspecified"),
                sample_fmt: None,
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Av1, StreamKind::Video) if info.video_signal_known => {
            // `ff_make_codec_str` (libavformat/codecstring.c): the sequence header's fields, the colour part only when
            // the header describes colours.
            let seq = crate::av1_config::parse_av1_config_record(&info.codec_private)
                .ok()?
                .sequence?;
            let mut mime = format!(
                "av01.{}.{:02}{}.{:02}",
                seq.profile,
                seq.level,
                if seq.tier != 0 { "H" } else { "M" },
                seq.bit_depth,
            );
            if seq.color_description_present {
                mime.push_str(&format!(
                    ".{}.{}{}{}.{:02}.{:02}.{:02}.{}",
                    u8::from(seq.monochrome),
                    u8::from(seq.chroma_subsampling_x),
                    u8::from(seq.chroma_subsampling_y),
                    seq.chroma_sample_position,
                    seq.color_primaries,
                    seq.transfer_characteristics,
                    seq.matrix_coefficients,
                    seq.color_range,
                ));
            }
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: mime,
                coded_size: Some((info.width?, info.height?)),
                has_b_frames: Some(0),
                chroma_location: None,
                sample_fmt: None,
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Mjpeg, StreamKind::Video) if info.video_signal_known => Some(StreamExtra {
            codec_long_name,
            mime_codec_string: String::new(),
            // The frame's size equals the entry's (`video_signal`).
            coded_size: Some((info.width?, info.height?)),
            has_b_frames: Some(0),
            chroma_location: Some("center"),
            sample_fmt: None,
            bits_per_sample: 0,
            initial_padding: 0,
            id: Some(track_id),
            start_pts,
            duration_ts: Some(duration_ts),
            extradata_size,
            audio_service_type: None,
        }),
        (CodecId::Mpeg4, StreamKind::Video) if info.video_signal_known => {
            // `avctx->has_b_frames = !low_delay` (h263dec.c); `mpeg4_vol_of` checked that the VOL states it.
            let vol = crate::mpeg4_vol::parse(&info.codec_private).ok()?;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: "mp4v.20".to_owned(),
                coded_size: Some((info.width?, info.height?)),
                has_b_frames: Some(u32::from(vol.low_delay == Some(false))),
                chroma_location: Some("left"),
                sample_fmt: None,
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Vp9, StreamKind::Video) if info.video_signal_known => {
            let record = &info.codec_private;
            let vpcc = crate::vpcc::parse_vpcc_record(record).ok()?;
            // `set_vp9_codec_str` (libavformat/codecstring.c): the decoder states no level, so FFmpeg derives it from
            // the size and ffprobe's `avg_frame_rate`; profile and bit depth agree with the key frame (`video_signal`).
            let rate = info.avg_frame_rate.map(|r| (r.num, r.den));
            let level = crate::vpcc::vp9_level(info.width?, info.height?, rate);
            let mime = format!("vp09.{:02}.{:02}.{:02}", vpcc.profile, level, vpcc.bit_depth);
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: mime,
                coded_size: Some((info.width?, info.height?)),
                has_b_frames: Some(0),
                chroma_location: None,
                sample_fmt: None,
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size: 0,
                audio_service_type: None,
            })
        }
        (CodecId::Aac, StreamKind::Audio) => {
            // AAC-LC only: the decoder fixes the object type of an SBR or PS stream while probing.
            let first = u16::from_be_bytes([*info.codec_private.first()?, *info.codec_private.get(1)?]);
            (first >> 11 == 2).then_some(())?;
            // A program config element (channel configuration 0) names the layout in the bitstream: left to ffprobe.
            crate::mpeg4audio::ffprobe_layout(&info.codec_private)?;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: "mp4a.40.2".to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some("fltp"),
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Ac3 | CodecId::Eac3, StreamKind::Audio) => {
            let facts = audio.ac3?;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: if info.codec == CodecId::Ac3 { "ac-3" } else { "ec-3" }.to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some("fltp"),
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size,
                audio_service_type: Some(facts.service_type),
            })
        }
        (CodecId::Opus, StreamKind::Audio) => {
            let head = crate::opus_head::parse(
                Some(&info.codec_private),
                info.channels.and_then(|c| u8::try_from(c).ok()).unwrap_or(2),
            )
            .ok()?;
            matches!(head.mapping_family, 0..=2).then_some(())?;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: "opus".to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some(crate::opus_head::SAMPLE_FMT),
                bits_per_sample: 0,
                initial_padding: u32::from(head.pre_skip),
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Mp3, StreamKind::Audio) => {
            let _facts = audio.mp3?;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: "mp4a.40.34".to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some("fltp"),
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size: 0,
                audio_service_type: None,
            })
        }
        (CodecId::Flac | CodecId::Alac, StreamKind::Audio) => {
            let facts = audio.lossless?;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: if info.codec == CodecId::Flac { "flac" } else { "" }.to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some(facts.sample_fmt),
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size: facts.extradata_size,
                audio_service_type: None,
            })
        }
        (codec, StreamKind::Audio) if pcm_format(codec).is_some() => {
            let (sample_fmt, bits) = pcm_format(codec)?;
            // The demuxer takes the codec's depth in the end (QuickTime writes 16 in the entry of `in24`, `fl32`, ...), but
            // re-types `sowt`, `twos` and `raw ` by the stated depth (8, 24, 32 or 16 bits): those must state their own.
            let by_stated_depth = matches!(codec, CodecId::PcmU8 | CodecId::PcmS16le | CodecId::PcmS16be);
            if !audio.chan_valid || (by_stated_depth && audio.bits_per_sample.is_some_and(|b| u32::from(b) != bits)) {
                return None;
            }
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: String::new(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some(sample_fmt),
                bits_per_sample: bits,
                initial_padding: 0,
                id: Some(track_id),
                start_pts,
                duration_ts: Some(duration_ts),
                extradata_size: 0,
                audio_service_type: None,
            })
        }
        _ => None,
    }
}

/// What the sample entry's boxes tell about the picture (`pasp`, `colr`, `fiel`) and the track header's size.
fn container_video(
    stsd: &[u8],
    (width, height): (u32, u32),
    track_size: (u32, u32),
) -> crate::video_signal::ContainerVideo {
    use crate::video_signal::ContainerVideo;
    let mut container = ContainerVideo::default();
    // The video sample entry has 78 bytes of fields after its header; the boxes follow.
    let entry_size = stsd
        .get(8..12)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_be_bytes);
    let boxes = usize::try_from(entry_size)
        .ok()
        .and_then(|n| stsd.get(8 + 86..8usize.saturating_add(n)));
    for (fourcc, payload) in tags::sub_boxes(boxes.unwrap_or_default()) {
        let be32 = |at: usize| {
            payload
                .get(at..at + 4)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map(u32::from_be_bytes)
        };
        match &fourcc {
            b"pasp" => {
                if let (Some(h), Some(v)) = (be32(0), be32(4)) {
                    if h != 0 && v != 0 {
                        container.sample_aspect_ratio = Some((u64::from(h), u64::from(v)));
                    }
                }
            }
            b"colr" if matches!(payload.get(..4), Some(b"nclx" | b"nclc")) => {
                {
                    let be16 = |at: usize| {
                        payload
                            .get(at..at + 2)
                            .and_then(|b| <[u8; 2]>::try_from(b).ok())
                            .map(u16::from_be_bytes)
                    };
                    // Numbers FFmpeg has no name for count as unspecified; `nclx` also carries the range.
                    let name = |v: Option<u16>, valid: &[u8]| {
                        v.and_then(|v| u8::try_from(v).ok())
                            .filter(|v| valid.contains(v))
                            .unwrap_or(2)
                    };
                    container.primaries = name(be16(4), &[1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 22]);
                    container.transfer = name(be16(6), &[1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18]);
                    container.matrix = name(be16(8), &[0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]);
                    if payload.get(..4) == Some(b"nclx") {
                        container.color_range = if payload.get(10).is_some_and(|b| b & 0x80 != 0) {
                            2
                        } else {
                            1
                        };
                    }
                }
            }
            // A `fiel` box with one field per frame says the pictures are progressive; two fields have an order not read.
            b"fiel" => {
                if payload.first() == Some(&1) {
                    container.progressive = true;
                } else {
                    container.unsupported = true;
                }
            }
            _ => {}
        }
    }
    // Without `pasp` the demuxer derives the ratio from the track header's size when it differs from the coded size.
    if container.sample_aspect_ratio.is_none()
        && track_size.0 != 0
        && track_size.1 != 0
        && (track_size.0 != width || track_size.1 != height)
    {
        container.sample_aspect_ratio = Some((
            u64::from(height) * u64::from(track_size.0),
            u64::from(width) * u64::from(track_size.1),
        ));
    }
    container
}

/// What the first frame and the codec configuration of a video track give the decoder's fields.
#[derive(Clone, Copy)]
struct FirstFrame<'a> {
    /// The first VP9 key frame header.
    vp9: Option<crate::vp9_header::Vp9KeyFrame>,
    /// The first MJPEG frame's Start Of Frame.
    mjpeg: Option<&'a crate::mjpeg_sof::MjpegSof>,
    /// The MPEG-4 Part 2 VOL header of the configuration.
    mpeg4: Option<&'a crate::mpeg4_vol::VolHeader>,
}

/// The Start Of Frame of the first sample of an MJPEG track, or `None` when it cannot be read or the parser does not model it.
fn first_mjpeg_sof(
    source: &mut dyn ByteSource,
    samples: &[super::samples::SampleRef],
) -> Result<Option<crate::mjpeg_sof::MjpegSof>> {
    let Some(sample) = samples.first() else {
        return Ok(None);
    };
    // The frame header is at the start; the parser takes at most 64 KiB.
    let len = usize::try_from(sample.size).unwrap_or(0).min(MJPEG_PREFIX_BYTES);
    let mut bytes = vec![0u8; len];
    if source.read_exact_at(sample.offset, &mut bytes).is_err() {
        return Ok(None);
    }
    Ok(crate::mjpeg_sof::parse(&bytes).ok())
}

/// Whether the first sample of an MPEG-4 Part 2 track carries a `DivX` marker. The decoder reads such user data to learn the
/// DivX version and packed B-frames (`decode_user_data`, mpeg4videodec.c:3028); the answer is not given for that case, nor
/// when the sample cannot be read.
fn first_sample_has_divx_marker(source: &mut dyn ByteSource, samples: &[super::samples::SampleRef]) -> Result<bool> {
    let Some(sample) = samples.first() else {
        return Ok(true);
    };
    let len = usize::try_from(sample.size).unwrap_or(0).min(MJPEG_PREFIX_BYTES);
    let mut bytes = vec![0u8; len];
    if source.read_exact_at(sample.offset, &mut bytes).is_err() {
        return Ok(true);
    }
    Ok(bytes.windows(4).any(|w| w == b"DivX"))
}

/// How much of the first MJPEG frame is read to find its header (the parser's own limit), and of the first MPEG-4 sample
/// to look for a DivX marker.
const MJPEG_PREFIX_BYTES: usize = 64 * 1024;

/// The VOL header of an MPEG-4 Part 2 track when the decoder's answer follows from it: the `esds` says MPEG-4 Visual (object
/// type 0x20, not MPEG-1/2 or MJPEG behind an `mp4v` entry), the visual object sequence states a profile and level, the VOL is
/// rectangular, 4:2:0 and as large as the entry, and `low_delay` is stated (`vol_control_parameters`) or implied by a simple
/// object type; a stream that says "low delay" but has composition offsets has B-frames, which the decoder finds only in
/// the pictures.
fn mpeg4_vol_of(
    config: &CodecConfig,
    samples: &[super::samples::SampleRef],
    coded: (Option<u32>, Option<u32>),
) -> Option<crate::mpeg4_vol::VolHeader> {
    if config.object_type != Some(0x20) || samples.is_empty() || config.config.windows(4).any(|w| w == b"DivX") {
        return None;
    }
    let vol = crate::mpeg4_vol::parse(&config.config).ok()?;
    let profile = vol.profile?;
    crate::mpeg4_vol::profile_name(profile)?;
    vol.level?;
    if vol.shape != 0
        || !(vol.vol_control_parameters || matches!(vol.vo_type, 1 | 17))
        || (vol.width.map(u32::from), vol.height.map(u32::from)) != coded
    {
        return None;
    }
    let b_frames_possible = samples.iter().any(|s| s.composition_offset != 0);
    (vol.low_delay == Some(false) || !b_frames_possible).then_some(vol)
}

/// The aspect ratio, field order and colour of a track: H.264 from the SPS in `avcC` and the sample entry's
/// `pasp`, `colr` and `fiel` boxes; other video codecs are not known; streams that are not video have none.
fn video_signal(
    kind: StreamKind,
    codec: &CodecId,
    stsd: &[u8],
    config: &CodecConfig,
    coded: (Option<u32>, Option<u32>),
    track_size: (u32, u32),
    first: FirstFrame<'_>,
) -> crate::video_signal::VideoSignal {
    use crate::video_signal::{VideoSignal, h264, hevc};
    if kind != StreamKind::Video {
        return VideoSignal {
            known: true,
            ..VideoSignal::default()
        };
    }
    let (
        CodecId::H264 | CodecId::Hevc | CodecId::Av1 | CodecId::Vp9 | CodecId::Mjpeg | CodecId::Mpeg4,
        (Some(width), Some(height)),
    ) = (codec, coded)
    else {
        return VideoSignal::default();
    };
    let container = container_video(stsd, (width, height), track_size);
    if *codec == CodecId::Hevc {
        let sps = crate::hevc_sps::sps_of_hvcc(&config.config).ok().flatten();
        return hevc(container, sps, width, height);
    }
    if *codec == CodecId::Av1 {
        let sequence = crate::av1_config::parse_av1_config_record(&config.config)
            .ok()
            .and_then(|c| c.sequence);
        return crate::video_signal::av1(container, sequence, width, height);
    }
    if *codec == CodecId::Vp9 {
        let record = crate::vpcc::parse_vpcc_record(&config.config).ok();
        return crate::video_signal::vp9(container, record, first.vp9, width, height);
    }
    if *codec == CodecId::Mjpeg {
        return crate::video_signal::mjpeg(container, first.mjpeg, width, height);
    }
    if *codec == CodecId::Mpeg4 {
        return crate::video_signal::mpeg4(container, first.mpeg4, width, height);
    }
    let sps = crate::h264_sps::sps_of_avcc(&config.config).ok().flatten();
    h264(container, sps, width, height)
}

/// What a track read needs to know about the file around it.
struct TrackContext<'a> {
    /// What the movie fragments add up to per track id.
    fragments: &'a HashMap<u32, FragmentTrackSummary>,
    /// Ticks per second of the movie header.
    movie_timescale: u32,
    /// FFmpeg's `isom` flag: the file has a `ftyp` box that is not QuickTime's.
    isom: bool,
    /// The movie has an `mvex` box.
    fragmented: bool,
}

/// The composition offset of the first sample (`ctts`), 0 for a track without one.
fn first_composition_offset(source: &mut dyn ByteSource, nodes: &[BoxNode], stbl: usize) -> Result<i64> {
    let Some(ctts) = child(nodes, stbl, b"ctts") else {
        return Ok(0);
    };
    let (data, at) = load_node(source, node(nodes, ctts)?)?;
    let mut p = Payload::new(&data);
    p.skip(4).ok_or(Malformed::new(at, "truncated ctts"))?;
    let count = p.u32().ok_or(Malformed::new(at, "truncated ctts"))?;
    if count == 0 {
        return Ok(0);
    }
    p.skip(4).ok_or(Malformed::new(at, "truncated ctts"))?;
    Ok(i64::from(p.u32().ok_or(Malformed::new(at, "truncated ctts"))? as i32))
}

/// The presentation time of a track's first sample where the edit list makes it certain (see [`Mp4Track::start`]): the
/// single media edit must begin at a sample of the media (`media_time` is the presentation time of the first sample, or,
/// for a track without composition offsets, any sample boundary: the encoder delay of AAC is cut that way), so the first
/// sample shows at the length of the empty edit in front of it, if any (`cut_inside_sample`: any media time within the
/// track will do, for the codecs whose decoder delay the demuxer cuts from inside a packet). Fragmented files and other edit lists give `None`.
fn track_start(
    edits: &[EditEntry],
    first_cts: i64,
    runs: &[(u32, u32)],
    has_ctts: bool,
    cut_inside_sample: bool,
    movie_timescale: u32,
    timescale: u32,
) -> Option<TimeValue> {
    let (delay, media) = match edits {
        [] => return (first_cts == 0).then(|| TimeValue::new(0, timescale)),
        [media] => (0, media),
        [empty, media] if empty.media_time == -1 => (empty.segment_duration, media),
        _ => return None,
    };
    let total: u64 = runs.iter().map(|&(n, d)| u64::from(n) * u64::from(d)).sum();
    let at_sample = media.media_time == first_cts
        || (!has_ctts
            && u64::try_from(media.media_time)
                .is_ok_and(|m| is_sample_boundary(runs, m) || (cut_inside_sample && m < total)));
    // The empty edit is in movie ticks; FFmpeg turns it into media ticks, rounding to the nearest (`av_rescale`).
    let delay = (u128::from(delay) * u128::from(timescale) + u128::from(movie_timescale) / 2)
        / u128::from(movie_timescale.max(1));
    (media.media_rate == 0x10000 && at_sample)
        .then(|| u64::try_from(delay).ok())
        .flatten()
        .map(|ticks| TimeValue::new(ticks, timescale))
}

/// Whether `time` (media time scale) is the decoding time of a sample according to the `stts` runs.
fn is_sample_boundary(runs: &[(u32, u32)], time: u64) -> bool {
    let mut start = 0u64;
    for &(count, duration) in runs {
        let span = u64::from(count) * u64::from(duration);
        if time < start + span {
            return duration > 0 && (time - start) % u64::from(duration) == 0;
        }
        start += span;
    }
    false
}

/// Sample entry child boxes for which ffprobe prints stream side data that are not yet handled by this reader:
/// clean aperture (cropping), stereo and spherical video, ambient viewing environment.
const UNHANDLED_SIDE_DATA_BOXES: [[u8; 4]; 3] = [*b"st3d", *b"sv3d", *b"amve"];

/// What a video sample entry's `clap` boxes make of the stream (`mov_read_clap`).
enum Clap {
    /// No `clap` box, or one that adds no side data (full frame, or a value FFmpeg rejects and ignores).
    None,
    /// The cropping side data.
    Crop(crate::mp4::clap::Crop),
    /// A box this reader does not follow exactly (the wrong size, more than one): left to ffprobe.
    Unhandled,
}

/// The `clap` box of a video sample entry. `size` is the entry's coded size, the one FFmpeg crops against.
fn clap_of(stsd: &[u8], (width, height): (u32, u32)) -> Clap {
    let entry_size = stsd
        .get(8..12)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_be_bytes);
    let boxes = usize::try_from(entry_size)
        .ok()
        .and_then(|n| stsd.get(8 + 86..8usize.saturating_add(n)))
        .unwrap_or_default();
    let mut claps = tags::sub_boxes(boxes).filter(|(fourcc, _)| fourcc == b"clap");
    let Some((_, payload)) = claps.next() else {
        return Clap::None;
    };
    if claps.next().is_some() || payload.len() != 32 {
        return Clap::Unhandled;
    }
    let mut whole = vec![0, 0, 0, 40];
    whole.extend(b"clap");
    whole.extend(payload);
    // A box FFmpeg finds invalid (a zero or oversized aperture) adds nothing: "Invalid clap box", then it carries on.
    match crate::mp4::clap::parse_box(&whole, width, height) {
        Ok(Some(crop)) => Clap::Crop(crop),
        Ok(None) => Clap::None,
        // An aperture that leaves no picture or exceeds the frame is dropped by FFmpeg. A boundary far outside the frame is
        // not rejected there (the crop wraps around 32 bits), which this reader does not reproduce: ffprobe prints it.
        Err(error) if error.reason == "MOV clap crop boundary exceeds coded frame" => Clap::Unhandled,
        Err(_) => Clap::None,
    }
}

/// The 3×3 identity matrix of `tkhd` (16.16 and 2.30 fixed point): anything else gives a "Display Matrix" side data.
const IDENTITY_MATRIX: [u8; 36] = [
    0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0x40, 0, 0, 0,
];

/// Whether the `tkhd` matrix (the 36 bytes before the 8 bytes of width and height, which end at `size + 8`) is the
/// identity.
fn matrix_is_identity(tkhd: &[u8], size: usize) -> bool {
    size.checked_sub(36).and_then(|start| tkhd.get(start..size)) == Some(IDENTITY_MATRIX.as_slice())
}

/// Whether an `ilst` of the movie's metadata (`moov/meta`, `moov/udta/meta`) has a `covr` item.
fn has_cover_art(source: &mut dyn ByteSource, nodes: &[BoxNode], moov: usize) -> Result<bool> {
    let mut metas: Vec<usize> = children(nodes, moov)
        .filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"meta"))
        .collect();
    for udta in children(nodes, moov).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"udta")) {
        metas.extend(children(nodes, udta).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"meta")));
    }
    for meta in metas {
        let Some(node) = nodes.get(meta) else { continue };
        let (data, _) = load_node(source, node)?;
        if tags::meta_has_item(&data, *b"covr") {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A duration as ticks of a time scale, kept exact for the bit rate.
#[derive(Debug, Clone, Copy)]
struct Timing {
    ticks: u64,
    scale: u32,
}

/// ffprobe prints `0/0` for the frame rates of a stream that is not video.
const ZERO_RATE: Rational = Rational { num: 0, den: 0 };

/// The `(sample count, sample duration)` runs of the `stts` box; empty when the track has none.
fn read_stts(source: &mut dyn ByteSource, nodes: &[BoxNode], stbl: usize) -> Result<Vec<(u32, u32)>> {
    let Some(stts) = child(nodes, stbl, b"stts") else {
        return Ok(Vec::new());
    };
    let (data, at) = load_node(source, node(nodes, stts)?)?;
    let bad = Malformed::new(at, "truncated stts");
    let mut p = Payload::new(&data);
    p.skip(4).ok_or(bad)?;
    let count = u64::from(p.u32().ok_or(bad)?);
    if count > MAX_INDEX_ENTRIES || count.saturating_mul(8) > p.remaining() as u64 {
        return Err(Malformed::new(at, "stts entry count does not fit the box").into());
    }
    let mut runs = Vec::with_capacity(count as usize);
    for _ in 0..count {
        runs.push((p.u32().ok_or(bad)?, p.u32().ok_or(bad)?));
    }
    Ok(runs)
}

/// The sum of the sample sizes of the `stsz` box in bytes; `None` when the track has no `stsz`. The table is summed in
/// place, not copied: its size is bounded by the box size limit, not by [`MAX_INDEX_ENTRIES`].
fn sample_bytes(source: &mut dyn ByteSource, nodes: &[BoxNode], stbl: usize) -> Result<Option<u64>> {
    let Some(stsz) = child(nodes, stbl, b"stsz") else {
        return Ok(None);
    };
    let (data, at) = load_node(source, node(nodes, stsz)?)?;
    let bad = Malformed::new(at, "truncated stsz");
    let mut p = Payload::new(&data);
    p.skip(4).ok_or(bad)?;
    let (size, count) = (u64::from(p.u32().ok_or(bad)?), u64::from(p.u32().ok_or(bad)?));
    if size > 0 {
        return Ok(Some(size * count));
    }
    let table = p
        .bytes(usize::try_from(count).ok().and_then(|c| c.checked_mul(4)).ok_or(bad)?)
        .ok_or(bad)?;
    Ok(Some(
        table
            .chunks_exact(4)
            .filter_map(|c| <[u8; 4]>::try_from(c).ok())
            .map(|c| u64::from(u32::from_be_bytes(c)))
            .sum(),
    ))
}

/// `msc->dts_shift` of `mov_read_ctts`: minus the most negative composition offset, 0 without one (VID-05).
fn dts_shift(source: &mut dyn ByteSource, nodes: &[BoxNode], stbl: usize) -> Result<i64> {
    let Some(ctts) = child(nodes, stbl, b"ctts") else {
        return Ok(0);
    };
    let (data, at) = load_node(source, node(nodes, ctts)?)?;
    let bad = Malformed::new(at, "truncated ctts");
    let mut p = Payload::new(&data);
    p.skip(4).ok_or(bad)?;
    let count = p.u32().ok_or(bad)?;
    let mut least = 0i64;
    for _ in 0..count {
        p.skip(4).ok_or(bad)?;
        // FFmpeg reads the offset as signed in both box versions.
        let offset = i32::from_be_bytes(p.u32().ok_or(bad)?.to_be_bytes());
        least = least.min(i64::from(offset));
    }
    Ok(-least)
}

/// The decode times `mov_build_index` feeds to `ff_rfps_add_frame` (VID-04, VID-05): the first
/// [`crate::remux::mp4_source::RFPS_HEADER_SAMPLES`] samples', from 0 less the `dts_shift`, from the `stts` runs.
fn rfps_times(runs: &[(u32, u32)], dts_shift: i64) -> Vec<i64> {
    let wanted = crate::remux::mp4_source::RFPS_HEADER_SAMPLES;
    let mut times = Vec::with_capacity(wanted);
    let mut dts = -dts_shift;
    'runs: for &(count, duration) in runs {
        for _ in 0..count {
            if times.len() == wanted {
                break 'runs;
            }
            times.push(dts);
            dts = dts.saturating_add(i64::from(duration));
        }
    }
    times
}

/// `r_frame_rate` and `avg_frame_rate` of a video track: from the `stts` runs of a progressive file, from the
/// durations of all `trun` samples of a fragmented one. A progressive file whose `stts` durations vary gets the real
/// rate `mov_read_header` estimates from its first samples ([`crate::rfps::header_estimate`], VID-05).
fn frame_rates(
    runs: &[(u32, u32)],
    timescale: u32,
    fragment: Option<&FragmentTrackSummary>,
    dts_shift: i64,
) -> (Option<Rational>, Option<Rational>) {
    if !runs.is_empty() {
        let samples: u64 = runs.iter().map(|&(n, _)| u64::from(n)).sum();
        // Each run fits 64 bits, their sum may not (two runs of 2^32 − 1 samples of 2^32 − 1 ticks): no average then.
        let duration = runs
            .iter()
            .try_fold(0u64, |sum, &(n, d)| sum.checked_add(u64::from(n) * u64::from(d)));
        let real = frame_rate::mp4_real(timescale, runs)
            .or_else(|| crate::rfps::header_estimate(&rfps_times(runs, dts_shift), 1, timescale));
        return (
            real,
            duration.and_then(|duration| frame_rate::mp4_average(timescale, samples, duration)),
        );
    }
    let Some(frag) = fragment else {
        return (None, None);
    };
    if frag.samples == 0 || frag.duration == 0 {
        return (None, None);
    }
    let average = frame_rate::mp4_average(timescale, frag.samples, frag.duration);
    let Some(first_dur) = frag.first_duration else {
        return (None, average);
    };
    if first_dur == 0 || !frag.constant_duration {
        return (None, average);
    }
    if frag.samples < 10 {
        return (None, average);
    }
    if !frag.has_ctts {
        let rate = Some(crate::frame_rate::reduce(
            u64::from(timescale),
            u64::from(first_dur),
            crate::frame_rate::MP4_MAX,
        ));
        (rate, rate)
    } else {
        let mut pts_list = Vec::with_capacity(frag.probed_samples.len());
        for s in &frag.probed_samples {
            let pts = i64::try_from(s.dts)
                .ok()
                .and_then(|d| d.checked_add(i64::from(s.composition_offset)));
            let Some(pts) = pts else {
                return (None, average);
            };
            pts_list.push(pts);
        }
        pts_list.sort_unstable();
        let constant_pts = pts_list
            .windows(2)
            .all(|w| w.get(1).and_then(|&b| b.checked_sub(*w.first()?)) == Some(i64::from(first_dur)));
        if constant_pts && frag.probed_samples.len() >= 10 {
            let rate = Some(crate::frame_rate::reduce(
                u64::from(timescale),
                u64::from(first_dur),
                crate::frame_rate::MP4_MAX,
            ));
            (rate, rate)
        } else {
            (None, average)
        }
    }
}

/// The `mdhd` language as ffprobe prints it, following FFmpeg's `ff_mov_lang_to_iso639`.
fn language(mdhd: &[u8]) -> Option<String> {
    let at = if mdhd.first() == Some(&1) {
        4 + 16 + 4 + 8
    } else {
        4 + 8 + 4 + 4
    };
    let bytes = mdhd.get(at..at + 2)?;
    let packed = u16::from_be_bytes(bytes.try_into().ok()?);
    super::mac_language::from_mdhd_code(packed)
}

struct SampleEntry {
    codec: CodecId,
    width: Option<u32>,
    height: Option<u32>,
    sample_rate: Option<u32>,
    channels: Option<u32>,
    bits_per_sample: Option<u16>,
}

/// The model's PCM codec for an `lpcm` sound version 2 entry (`mp4::lpcm::codec`); `None` for the formats it does not name
/// (unsigned 16 to 32 bits, 64-bit integers, signed 8 bits).
fn lpcm_codec(sample_size: u16, flags: u32) -> Option<CodecId> {
    use crate::mp4::lpcm::Codec;
    Some(match crate::mp4::lpcm::codec(u32::from(sample_size), flags)? {
        Codec::PcmU8 => CodecId::PcmU8,
        Codec::PcmS16le => CodecId::PcmS16le,
        Codec::PcmS16be => CodecId::PcmS16be,
        Codec::PcmS24le => CodecId::PcmS24le,
        Codec::PcmS24be => CodecId::PcmS24be,
        Codec::PcmS32le => CodecId::PcmS32le,
        Codec::PcmS32be => CodecId::PcmS32be,
        Codec::PcmF32le => CodecId::PcmF32le,
        Codec::PcmF32be => CodecId::PcmF32be,
        Codec::PcmF64le => CodecId::PcmF64le,
        Codec::PcmF64be => CodecId::PcmF64be,
        _ => return None,
    })
}

fn sample_entry(stsd: &[u8], offset: u64, kind: StreamKind) -> Result<SampleEntry> {
    let bad = Malformed::new(offset, "truncated sample entry");
    let mut p = Payload::new(stsd);
    p.skip(4).ok_or(Malformed::new(offset, "stsd without entries"))?;
    if p.u32().ok_or(Malformed::new(offset, "stsd without entries"))? == 0 {
        return Err(Malformed::new(offset, "stsd without entries").into());
    }
    let size = p.u32().ok_or(bad)?;
    let format = p.take_fourcc().ok_or(bad)?;
    if size < 16 || size as usize - 8 > p.remaining() {
        return Err(bad.into());
    }
    let codec = CodecId::from_mp4_fourcc(format);
    p.skip(8).ok_or(bad)?;
    let none = |codec: CodecId| SampleEntry {
        codec,
        width: None,
        height: None,
        sample_rate: None,
        channels: None,
        bits_per_sample: None,
    };
    match kind {
        StreamKind::Video => {
            p.skip(16).ok_or(bad)?;
            let (w, h) = (p.u16().ok_or(bad)?, p.u16().ok_or(bad)?);
            Ok(SampleEntry {
                width: Some(u32::from(w)),
                height: Some(u32::from(h)),
                ..none(codec)
            })
        }
        StreamKind::Audio => {
            let version = p.u16().ok_or(bad)?;
            p.skip(6).ok_or(bad)?;
            let mut channels = p.u16().ok_or(bad)?;
            let mut sample_size = p.u16().ok_or(bad)?;
            p.skip(4).ok_or(bad)?;
            let mut rate = p.u32().ok_or(bad)? >> 16;
            let mut codec = codec;
            if version == 2 {
                p.skip(4).ok_or(bad)?; // sizeof struct only
                let rate_double_bits = p.u64().ok_or(bad)?;
                rate = f64::from_bits(rate_double_bits) as u32;
                channels = p.u32().ok_or(bad)? as u16;
                p.skip(4).ok_or(bad)?; // always 0x7F000000
                sample_size = p.u32().ok_or(bad)? as u16;
                let flags = p.u32().ok_or(bad)?;
                p.skip(8).ok_or(bad)?; // bytes_per_frame, samples_per_frame
                // `ff_mov_get_lpcm_codec_id`: the PCM codec from the depth and the format flags. A format the model
                // has no codec for stays an unnamed `lpcm`, which leaves the stream to ffprobe.
                if format == *b"lpcm" {
                    codec = lpcm_codec(sample_size, flags).unwrap_or(codec);
                }
            }
            Ok(SampleEntry {
                codec,
                width: None,
                height: None,
                sample_rate: Some(rate),
                channels: Some(u32::from(channels)),
                bits_per_sample: Some(sample_size),
            })
        }
        _ => Ok(none(codec)),
    }
}

impl Payload<'_> {
    fn take_fourcc(&mut self) -> Option<[u8; 4]> {
        self.u32().map(u32::to_be_bytes)
    }
}

#[cfg(test)]
mod tests {
    /// the PCM codecs the `lpcm` sound description version 2 maps to (`ff_mov_get_lpcm_codec_id`), the packed and
    /// alignment flag bits do not matter; formats the model has no codec for stay unnamed.
    #[test]
    fn lpcm_entries_map_depth_and_flags_to_pcm_codecs() {
        assert_eq!(lpcm_codec(16, 0x4), Some(CodecId::PcmS16le));
        assert_eq!(lpcm_codec(16, 0x6 | 0x8), Some(CodecId::PcmS16be));
        assert_eq!(lpcm_codec(24, 0x4), Some(CodecId::PcmS24le));
        assert_eq!(lpcm_codec(32, 0x3), Some(CodecId::PcmF32be));
        assert_eq!(lpcm_codec(64, 0x1), Some(CodecId::PcmF64le));
        assert_eq!(lpcm_codec(8, 0), Some(CodecId::PcmU8));
        assert_eq!(lpcm_codec(16, 0), None);
        assert_eq!(lpcm_codec(64, 0x4), None);
    }

    use super::*;
    use crate::source::SliceSource;

    #[test]
    fn language_unpacks_iso_639_2_and_follows_ffmpeg_for_the_special_codes() {
        let mut mdhd = vec![0; 24];
        let mut with = |code: u16| {
            mdhd[20..22].copy_from_slice(&code.to_be_bytes());
            language(&mdhd)
        };
        assert_eq!(with(0x15C7).as_deref(), Some("eng"));
        assert_eq!(with(0x55C4).as_deref(), Some("und"));
        for (code, expected) in [
            (0, "eng"),
            (1, "fra"),
            (2, "ger"),
            (6, "spa"),
            (18, "hr "),
            (89, "swa"),
            (128, "wel"),
            (138, "jav"),
        ] {
            assert_eq!(with(code).as_deref(), Some(expected), "Macintosh code {code}");
        }
        assert_eq!(with(34), None, "unmapped Macintosh code");
        assert_eq!(with(0x7FFF), None, "unspecified");
        assert_eq!(language(&[0; 4]), None);
    }

    /// Two `stts` runs of 2^32 − 1 samples of 2^32 − 1 ticks overflow a 64-bit sum (a panic with overflow
    /// checks, a wrong rate without); the average is then unknown.
    #[test]
    fn frame_rates_stts_duration_overflow_gives_no_average() {
        let runs = [(u32::MAX, u32::MAX), (u32::MAX, u32::MAX)];
        let (real, average) = frame_rates(&runs, 90_000, None, 0);
        assert_eq!(real, frame_rate::mp4_real(90_000, &runs));
        assert_eq!(average, None);
    }

    #[test]
    fn rfps_times_follow_the_stts_runs_from_minus_the_dts_shift_up_to_99() {
        assert_eq!(
            rfps_times(&[(2, 667), (1, 668), (2, 667)], 0),
            vec![0, 667, 1334, 2002, 2669]
        );
        assert_eq!(rfps_times(&[(3, 100)], 50), vec![-50, 50, 150]);
        let times = rfps_times(&[(60, 667), (60, 668)], 0);
        assert_eq!((times.len(), times.last().copied()), (99, Some(60 * 667 + 38 * 668)));
    }

    /// VID-05: 23.976 fps at 16000 ticks (667, 667, 668 repeating) states no real rate in `mov_read_trak`; the header
    /// estimate finds it.
    #[test]
    fn frame_rates_estimate_a_real_rate_when_the_stts_varies() {
        let runs: Vec<(u32, u32)> = (0..80).map(|i| (1, if i % 3 == 2 { 668 } else { 667 })).collect();
        assert_eq!(frame_rate::mp4_real(16000, &runs), None);
        let (real, _) = frame_rates(&runs, 16000, None, 0);
        assert_eq!(real.map(|r| (r.num, r.den)), Some((24000, 1001)));
    }

    #[test]
    fn probe_without_moov_is_malformed() {
        let mut ftyp = 20u32.to_be_bytes().to_vec();
        ftyp.extend_from_slice(b"ftypisom\0\0\0\0isom");
        let m = probe(&mut SliceSource::new(&ftyp)).expect_err("no moov");
        assert!(m.to_string().contains("no moov"));
    }
}
