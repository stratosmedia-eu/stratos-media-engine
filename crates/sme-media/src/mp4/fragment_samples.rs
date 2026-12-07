// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: parse fragmented MP4 sample tables, 2026-10-26.
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f

//! Fragmented MP4 sample tables (ISO/IEC 14496-12 sections 8.8.1 to 8.8.8).
//!
//! Turns movie fragments (`moof` boxes and their `traf` children) into [`SampleRef`] entries
//! matching the sample view read from `stbl` ([`crate::mp4::samples::read_samples`]).
//!
//! Track defaults from `mvex`/`trex` boxes guide sample duration, size, and flags when omitted in
//! `tfhd` or `trun`. Rules and flag definitions follow upstream FFmpeg `libavformat/mov.c`
//! (`mov_read_trex`, `mov_read_tfhd`, `mov_read_tfdt`, `mov_read_trun`, `mov_finalize_packet`).

use std::collections::HashMap;

use super::boxes::BoxNode;
use super::samples::SampleRef;
use crate::limits::MAX_INDEX_ENTRIES;
use crate::malformed::{Malformed, Result};
use crate::probe::Payload;
use crate::source::{ByteSource, check_range, read_loadable};

/// Maximum number of movie fragments (`moof` boxes) processed per file (security.md: named limits).
///
/// A 2-hour video fragmented every 1 second has 7,200 fragments; 50,000 bounds memory and run time
/// against hostile fragment loops while accommodating long fragmented presentations.
pub const MAX_FRAGMENTS: usize = 50_000;

/// Maximum number of samples in a single `trun` box (security.md: named limits).
///
/// A 60 fps stream with 10-second fragments has 600 samples per run; 65,536 bounds memory allocations
/// against hostile sample counts.
pub const MAX_SAMPLES_PER_TRUN: usize = 65_536;

/// Default sample attributes from a Track Extends Box (`trex`, ISO/IEC 14496-12 §8.8.8).
///
/// Rules from upstream FFmpeg `libavformat/mov.c` `mov_read_trex`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrexDefaults {
    /// 1-based track identifier.
    pub track_id: u32,
    /// Default sample description index (1-based index into `stsd`).
    pub default_sample_description_index: u32,
    /// Default sample duration in track time scale ticks.
    pub default_sample_duration: u32,
    /// Default sample size in bytes.
    pub default_sample_size: u32,
    /// Default sample flags.
    pub default_sample_flags: u32,
}

fn load_node(source: &mut dyn ByteSource, node: &BoxNode) -> Result<(Vec<u8>, u64)> {
    let data = read_loadable(source, node.header.payload_offset(), node.header.payload_size())?;
    Ok((data, node.header.offset))
}

fn node(nodes: &[BoxNode], index: usize) -> Result<&BoxNode> {
    nodes
        .get(index)
        .ok_or_else(|| Malformed::new(0, "box index outside the tree").into())
}

fn child(nodes: &[BoxNode], parent: usize, fourcc: &[u8; 4]) -> Option<usize> {
    nodes
        .iter()
        .position(|n| n.parent == Some(parent) && &n.header.fourcc == fourcc)
}

/// Reads all `trex` defaults from the `mvex` container inside `moov`.
///
/// Returns an empty map when `mvex` or `trex` is absent.
pub fn read_trex_defaults(source: &mut dyn ByteSource, nodes: &[BoxNode]) -> Result<HashMap<u32, TrexDefaults>> {
    let mut defaults = HashMap::new();
    let moov = nodes
        .iter()
        .position(|n| n.parent.is_none() && &n.header.fourcc == b"moov");
    let Some(moov_idx) = moov else {
        return Ok(defaults);
    };
    let Some(mvex_idx) = child(nodes, moov_idx, b"mvex") else {
        return Ok(defaults);
    };

    for node in nodes.iter() {
        if node.parent == Some(mvex_idx) && &node.header.fourcc == b"trex" {
            let (data, at) = load_node(source, node)?;
            let bad = Malformed::new(at, "truncated trex box");
            let mut p = Payload::new(&data);
            let _version_and_flags = p.u32().ok_or(bad)?;
            let track_id = p.u32().ok_or(bad)?;
            let default_sample_description_index = p.u32().ok_or(bad)?;
            let default_sample_duration = p.u32().ok_or(bad)?;
            let default_sample_size = p.u32().ok_or(bad)?;
            let default_sample_flags = p.u32().ok_or(bad)?;
            if track_id != 0 {
                defaults.insert(
                    track_id,
                    TrexDefaults {
                        track_id,
                        default_sample_description_index,
                        default_sample_duration,
                        default_sample_size,
                        default_sample_flags,
                    },
                );
            }
        }
    }

    Ok(defaults)
}

/// Reads the sample tables of all tracks from movie fragments (`moof` boxes).
///
/// Returns a map from track ID to its sample table.
pub fn read_all_fragment_samples(
    source: &mut dyn ByteSource,
    nodes: &[BoxNode],
) -> Result<HashMap<u32, Vec<SampleRef>>> {
    let trex_map = read_trex_defaults(source, nodes)?;

    let moof_indices: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.depth == 0 && &n.header.fourcc == b"moof")
        .map(|(i, _)| i)
        .collect();

    if moof_indices.len() > MAX_FRAGMENTS {
        let at = moof_indices
            .get(MAX_FRAGMENTS)
            .and_then(|&i| nodes.get(i))
            .map_or(0, |n| n.header.offset);
        return Err(Malformed::new(at, "fragment count exceeds MAX_FRAGMENTS limit").into());
    }

    let mut track_samples: HashMap<u32, Vec<SampleRef>> = HashMap::new();
    let mut track_dts: HashMap<u32, u64> = HashMap::new();
    let mut track_last_duration: HashMap<u32, u32> = HashMap::new();

    for &moof_idx in &moof_indices {
        let moof = node(nodes, moof_idx)?;
        let moof_offset = moof.header.offset;
        // Upstream mov.c line 1868: c->fragment.moof_offset = c->fragment.implicit_offset = moof_offset;
        let mut implicit_offset = moof_offset;

        let traf_indices: Vec<usize> = nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.parent == Some(moof_idx) && &n.header.fourcc == b"traf")
            .map(|(i, _)| i)
            .collect();

        for traf_idx in traf_indices {
            let traf = node(nodes, traf_idx)?;
            let tfhd_idx = child(nodes, traf_idx, b"tfhd")
                .ok_or_else(|| Malformed::new(traf.header.offset, "traf box without tfhd"))?;
            let (tfhd_data, tfhd_at) = load_node(source, node(nodes, tfhd_idx)?)?;
            let bad_tfhd = Malformed::new(tfhd_at, "truncated tfhd box");
            let mut p = Payload::new(&tfhd_data);
            let version_and_flags = p.u32().ok_or(bad_tfhd)?;
            let flags = version_and_flags & 0x00FF_FFFF;
            let track_id = p.u32().ok_or(bad_tfhd)?;
            if track_id == 0 {
                return Err(Malformed::new(tfhd_at, "invalid track id 0 in tfhd").into());
            }

            let trex = trex_map.get(&track_id).copied().unwrap_or_default();

            // Upstream mov.c lines 5715-5717:
            // frag->base_data_offset = flags & MOV_TFHD_BASE_DATA_OFFSET ?
            //                          avio_rb64(pb) : flags & MOV_TFHD_DEFAULT_BASE_IS_MOOF ?
            //                          frag->moof_offset : frag->implicit_offset;
            let base_data_offset = if flags & 0x01 != 0 {
                p.u64().ok_or(bad_tfhd)?
            } else if flags & 0x02_0000 != 0 {
                moof_offset
            } else {
                implicit_offset
            };

            let _sample_description_index = if flags & 0x02 != 0 {
                p.u32().ok_or(bad_tfhd)?
            } else {
                trex.default_sample_description_index
            };

            let mut default_sample_duration = if flags & 0x08 != 0 {
                p.u32().ok_or(bad_tfhd)?
            } else {
                trex.default_sample_duration
            };
            if default_sample_duration == 0 {
                if let Some(&last_dur) = track_last_duration.get(&track_id) {
                    default_sample_duration = last_dur;
                }
            } else {
                track_last_duration.insert(track_id, default_sample_duration);
            }

            let default_sample_size = if flags & 0x10 != 0 {
                p.u32().ok_or(bad_tfhd)?
            } else {
                trex.default_sample_size
            };

            let default_sample_flags = if flags & 0x20 != 0 {
                p.u32().ok_or(bad_tfhd)?
            } else {
                trex.default_sample_flags
            };

            // Upstream mov.c lines 5809-5817: tfdt baseMediaDecodeTime
            let mut current_dts = if let Some(tfdt_idx) = child(nodes, traf_idx, b"tfdt") {
                let (tfdt_data, tfdt_at) = load_node(source, node(nodes, tfdt_idx)?)?;
                let bad_tfdt = Malformed::new(tfdt_at, "truncated tfdt box");
                let mut tp = Payload::new(&tfdt_data);
                let tfdt_vf = tp.u32().ok_or(bad_tfdt)?;
                let tfdt_version = (tfdt_vf >> 24) as u8;
                if tfdt_version == 1 {
                    tp.u64().ok_or(bad_tfdt)?
                } else {
                    u64::from(tp.u32().ok_or(bad_tfdt)?)
                }
            } else {
                track_dts.get(&track_id).copied().unwrap_or(0)
            };

            let trun_indices: Vec<usize> = nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.parent == Some(traf_idx) && &n.header.fourcc == b"trun")
                .map(|(i, _)| i)
                .collect();

            for trun_idx in trun_indices {
                let trun_node = node(nodes, trun_idx)?;
                let (trun_data, trun_at) = load_node(source, trun_node)?;
                let bad_trun = Malformed::new(trun_at, "truncated trun box");
                let mut tp = Payload::new(&trun_data);
                let trun_vf = tp.u32().ok_or(bad_trun)?;
                let _trun_version = (trun_vf >> 24) as u8;
                let trun_flags = trun_vf & 0x00FF_FFFF;
                let sample_count = tp.u32().ok_or(bad_trun)?;

                if sample_count as usize > MAX_SAMPLES_PER_TRUN {
                    return Err(Malformed::new(trun_at, "trun sample count exceeds MAX_SAMPLES_PER_TRUN limit").into());
                }
                if u64::from(sample_count) > MAX_INDEX_ENTRIES {
                    return Err(Malformed::new(trun_at, "trun sample count exceeds MAX_INDEX_ENTRIES limit").into());
                }

                // Upstream mov.c line 5886: MOV_TRUN_DATA_OFFSET = 0x01
                let data_offset = if trun_flags & 0x01 != 0 {
                    tp.u32().ok_or(bad_trun)? as i32
                } else {
                    0i32
                };

                // Upstream mov.c line 5887: MOV_TRUN_FIRST_SAMPLE_FLAGS = 0x04
                let first_sample_flags = if trun_flags & 0x04 != 0 {
                    tp.u32().ok_or(bad_trun)?
                } else {
                    default_sample_flags
                };

                let mut sample_offset = if data_offset >= 0 {
                    base_data_offset.checked_add(data_offset as u64)
                } else {
                    base_data_offset.checked_sub(data_offset.unsigned_abs() as u64)
                }
                .ok_or_else(|| Malformed::new(trun_at, "sample data offset overflow"))?;

                let mut entry_bytes: usize = 0;
                if trun_flags & 0x0100 != 0 {
                    entry_bytes += 4;
                }
                if trun_flags & 0x0200 != 0 {
                    entry_bytes += 4;
                }
                if trun_flags & 0x0400 != 0 {
                    entry_bytes += 4;
                }
                if trun_flags & 0x0800 != 0 {
                    entry_bytes += 4;
                }

                let needed_bytes = (sample_count as usize)
                    .checked_mul(entry_bytes)
                    .ok_or_else(|| Malformed::new(trun_at, "trun table byte size overflow"))?;
                if tp.remaining() < needed_bytes {
                    return Err(Malformed::new(trun_at, "trun box payload too short for sample count").into());
                }

                let samples = track_samples.entry(track_id).or_default();
                if (samples.len() as u64).saturating_add(u64::from(sample_count)) > MAX_INDEX_ENTRIES {
                    return Err(Malformed::new(trun_at, "track samples exceed MAX_INDEX_ENTRIES").into());
                }
                samples.reserve(sample_count as usize);

                for i in 0..sample_count as usize {
                    let mut duration = if trun_flags & 0x0100 != 0 {
                        tp.u32().ok_or(bad_trun)?
                    } else {
                        default_sample_duration
                    };
                    if duration == 0 {
                        if let Some(&last_dur) = track_last_duration.get(&track_id) {
                            duration = last_dur;
                        }
                    } else {
                        track_last_duration.insert(track_id, duration);
                    }

                    let size = if trun_flags & 0x0200 != 0 {
                        tp.u32().ok_or(bad_trun)?
                    } else {
                        default_sample_size
                    };

                    let flags = if i == 0 && (trun_flags & 0x04) != 0 {
                        first_sample_flags
                    } else if trun_flags & 0x0400 != 0 {
                        tp.u32().ok_or(bad_trun)?
                    } else if i == 0 {
                        first_sample_flags
                    } else {
                        default_sample_flags
                    };

                    let composition_offset = if trun_flags & 0x0800 != 0 {
                        tp.u32().ok_or(bad_trun)? as i32
                    } else {
                        0i32
                    };

                    // Upstream FFmpeg libavformat/mov.c line 6059:
                    // keyframe = !(sample_flags & (MOV_FRAG_SAMPLE_FLAG_IS_NON_SYNC | MOV_FRAG_SAMPLE_FLAG_DEPENDS_YES));
                    // MOV_FRAG_SAMPLE_FLAG_IS_NON_SYNC: 0x00010000
                    // MOV_FRAG_SAMPLE_FLAG_DEPENDS_YES: 0x01000000
                    let sync = (flags & 0x0001_0000 == 0) && (flags & 0x0100_0000 == 0);

                    check_range(source.len(), sample_offset, u64::from(size))?;

                    samples.push(SampleRef {
                        offset: sample_offset,
                        size,
                        dts: current_dts,
                        duration,
                        composition_offset,
                        sync,
                    });

                    sample_offset = sample_offset
                        .checked_add(u64::from(size))
                        .ok_or_else(|| Malformed::new(trun_at, "sample offset overflow"))?;
                    current_dts = current_dts
                        .checked_add(u64::from(duration))
                        .ok_or_else(|| Malformed::new(trun_at, "decode time overflow"))?;
                }

                // Upstream mov.c line 6146: frag->implicit_offset = offset;
                implicit_offset = sample_offset;
            }

            track_dts.insert(track_id, current_dts);
        }
    }

    Ok(track_samples)
}

/// Reads the sample table of one track from movie fragments (`moof` boxes).
///
/// Returns an empty vector when the track has no fragment samples.
pub fn read_fragment_samples(source: &mut dyn ByteSource, nodes: &[BoxNode], track_id: u32) -> Result<Vec<SampleRef>> {
    let mut all = read_all_fragment_samples(source, nodes)?;
    Ok(all.remove(&track_id).unwrap_or_default())
}
