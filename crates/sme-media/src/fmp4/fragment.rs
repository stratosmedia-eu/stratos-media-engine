// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Movie fragments: `moof` (`mfhd` and one `traf` per track with `tfhd`, `tfdt` and `trun`) and the `mdat` header. The
//! `trun` data offsets point into the `mdat` that follows the `moof` directly, whose payload is the samples of the tracks
//! one track after the other, in the order of the `traf` boxes.
//!
//! Like the reference muxer, `tfhd` carries default duration, size and flags (taken from the first sample, the flags
//! from the second when there is one), and a `trun` repeats a value per sample only when a sample differs from the
//! default; a first sample whose flags differ is written as `first_sample_flags`.

use super::write::{BoxBuf, Result, WriteError};
use crate::limits::{MAX_INDEX_ENTRIES, MAX_TRACKS};

/// Sample flags of a sync sample (depends on no other sample), as the reference muxer writes them.
pub const SAMPLE_FLAGS_SYNC: u32 = 0x0200_0000;
/// Sample flags of a sample that depends on others and is not a sync sample.
pub const SAMPLE_FLAGS_NON_SYNC: u32 = 0x0101_0000;

/// `tfhd` flags: the three defaults.
const TFHD_DEFAULTS: u32 = 0x08 | 0x10 | 0x20;
/// `tfhd` flag: the data offsets count from the start of the `moof` (HLS segments).
const TFHD_DEFAULT_BASE_IS_MOOF: u32 = 0x02_0000;
/// `tfhd` flag: a 64-bit base data offset follows the track ID (a progressive fragmented file).
const TFHD_BASE_DATA_OFFSET: u32 = 0x1;
const TRUN_DATA_OFFSET: u32 = 0x1;
const TRUN_FIRST_SAMPLE_FLAGS: u32 = 0x4;
const TRUN_SAMPLE_DURATION: u32 = 0x100;
const TRUN_SAMPLE_SIZE: u32 = 0x200;
const TRUN_SAMPLE_FLAGS: u32 = 0x400;
const TRUN_SAMPLE_COMPOSITION: u32 = 0x800;
/// Bytes of the `mdat` header the data offsets assume (a 32-bit size).
const MDAT_HEADER_SIZE: u32 = 8;

/// One sample of a fragment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// Duration in the track's time scale.
    pub duration: u32,
    /// Size in bytes.
    pub size: u32,
    /// Sample flags ([`SAMPLE_FLAGS_SYNC`], [`SAMPLE_FLAGS_NON_SYNC`]).
    pub flags: u32,
    /// Composition time offset (pts minus dts) in the track's time scale; may be negative.
    pub composition_offset: i32,
}

/// The samples of one track in a fragment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackFragment {
    /// `track_ID` of the initialisation segment.
    pub track_id: u32,
    /// Decode time of the first sample in the track's time scale (`tfdt`); a negative value is the encoder delay
    /// before time zero and is written as a two's complement 64-bit value, as the reference muxer does.
    pub base_decode_time: i64,
    /// The samples, at least one.
    pub samples: Vec<Sample>,
}

/// Writes the `moof` box of an HLS segment (`tfhd` says default-base-is-moof). The `mdat` header
/// ([`write_mdat_header`]) must follow it directly.
///
/// Fails for no tracks or too many, a track without samples or with more than the sample limit, a zero track ID, and
/// sizes that overflow a 32-bit offset.
pub fn write_moof(sequence_number: u32, tracks: &[TrackFragment]) -> Result<Vec<u8>> {
    write_moof_with_base(sequence_number, tracks, None)
}

/// Writes the `moof` box; with `base_data_offset` (the file position of this `moof`) every `tfhd` states it, as the
/// reference muxer writes a progressive fragmented file (`-movflags frag_keyframe+empty_moov`); without it the `tfhd`
/// boxes say default-base-is-moof. The `trun` data offsets count from the `moof` either way.
///
/// # Errors
///
/// As [`write_moof`].
pub fn write_moof_with_base(
    sequence_number: u32,
    tracks: &[TrackFragment],
    base_data_offset: Option<u64>,
) -> Result<Vec<u8>> {
    if tracks.is_empty() || tracks.len() > MAX_TRACKS {
        return Err(WriteError::new("fragment track count is zero or above the limit"));
    }
    let mut buf = BoxBuf::new();
    buf.begin(b"moof");
    buf.begin_full(b"mfhd", 0, 0);
    buf.u32(sequence_number);
    buf.end()?;
    // Positions of the data offset fields, patched once the moof size is known.
    let mut slots: Vec<usize> = Vec::with_capacity(tracks.len());
    for track in tracks {
        slots.push(write_traf(&mut buf, track, base_data_offset)?);
    }
    buf.end()?;
    let moof_size = u32::try_from(buf.len()).map_err(|_| WriteError::new("moof larger than 4 GiB"))?;
    let mut offset = moof_size
        .checked_add(MDAT_HEADER_SIZE)
        .ok_or(WriteError::new("data offset overflows"))?;
    for (track, slot) in tracks.iter().zip(slots) {
        buf.patch_u32(slot, offset)?;
        for sample in &track.samples {
            offset = offset
                .checked_add(sample.size)
                .ok_or(WriteError::new("fragment larger than 4 GiB"))?;
        }
    }
    buf.finish()
}

/// Returns the position of the `trun` data offset field.
fn write_traf(buf: &mut BoxBuf, track: &TrackFragment, base_data_offset: Option<u64>) -> Result<usize> {
    let (first, rest) = track
        .samples
        .split_first()
        .ok_or(WriteError::new("track fragment without samples"))?;
    if track.track_id == 0 {
        return Err(WriteError::new("track ID is zero"));
    }
    if track.samples.len() as u64 > MAX_INDEX_ENTRIES {
        return Err(WriteError::new("sample count above the limit"));
    }
    let default_flags = rest.first().map_or(first.flags, |s| s.flags);
    let (default_duration, default_size) = (first.duration, first.size);

    buf.begin(b"traf");
    match base_data_offset {
        Some(base) => {
            buf.begin_full(b"tfhd", 0, TFHD_DEFAULTS | TFHD_BASE_DATA_OFFSET);
            buf.u32(track.track_id);
            buf.u64(base);
        }
        None => {
            buf.begin_full(b"tfhd", 0, TFHD_DEFAULTS | TFHD_DEFAULT_BASE_IS_MOOF);
            buf.u32(track.track_id);
        }
    }
    buf.u32(default_duration);
    buf.u32(default_size);
    buf.u32(default_flags);
    buf.end()?;
    buf.begin_full(b"tfdt", 1, 0);
    buf.u64(track.base_decode_time as u64);
    buf.end()?;

    let per_duration = track.samples.iter().any(|s| s.duration != default_duration);
    let per_size = track.samples.iter().any(|s| s.size != default_size);
    let per_flags = rest.iter().any(|s| s.flags != default_flags);
    let first_flags = first.flags != default_flags;
    let composition = track.samples.iter().any(|s| s.composition_offset != 0);
    let negative = track.samples.iter().any(|s| s.composition_offset < 0);
    let mut flags = TRUN_DATA_OFFSET;
    for (set, bit) in [
        (first_flags && !per_flags, TRUN_FIRST_SAMPLE_FLAGS),
        (per_duration, TRUN_SAMPLE_DURATION),
        (per_size, TRUN_SAMPLE_SIZE),
        (per_flags, TRUN_SAMPLE_FLAGS),
        (composition, TRUN_SAMPLE_COMPOSITION),
    ] {
        if set {
            flags |= bit;
        }
    }
    buf.begin_full(b"trun", u8::from(negative), flags);
    buf.u32(track.samples.len() as u32); // at most MAX_INDEX_ENTRIES
    let slot = buf.len();
    buf.u32(0);
    if flags & TRUN_FIRST_SAMPLE_FLAGS != 0 {
        buf.u32(first.flags);
    }
    for sample in &track.samples {
        if per_duration {
            buf.u32(sample.duration);
        }
        if per_size {
            buf.u32(sample.size);
        }
        if per_flags {
            buf.u32(sample.flags);
        }
        if composition {
            buf.u32(sample.composition_offset as u32);
        }
    }
    buf.end()?;
    buf.end()?;
    Ok(slot)
}

/// What a `sidx` box says about the fragment that follows it (the reference muxer writes one per track, before the `moof`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidxEntry {
    /// `track_ID` of the track the index is for.
    pub track_id: u32,
    /// The track's media time scale.
    pub timescale: u32,
    /// Presentation time of the fragment's first sample, never negative.
    pub earliest_presentation_time: u64,
    /// Bytes from the end of this box to the `moof` (the sizes of the `sidx` boxes after it).
    pub first_offset: u64,
    /// Size of the referenced `moof` + `mdat` in bytes.
    pub referenced_size: u32,
    /// Duration of the fragment in the track's time scale (written as 32 bits, as the reference does).
    pub duration: u32,
    /// The first sample is a sync sample.
    pub starts_with_sap: bool,
}

/// Size of the `sidx` box [`write_sidx`] writes: version 1 with one reference.
pub const SIDX_SIZE: usize = 52;

/// Writes a version 1 `sidx` with one media reference.
///
/// # Errors
///
/// Never in practice (the box is a fixed 52 bytes); the writer's error type is shared.
pub fn write_sidx(entry: &SidxEntry) -> Result<Vec<u8>> {
    let mut buf = BoxBuf::new();
    buf.begin_full(b"sidx", 1, 0);
    buf.u32(entry.track_id);
    buf.u32(entry.timescale);
    buf.u64(entry.earliest_presentation_time);
    buf.u64(entry.first_offset);
    buf.u16(0); // reserved
    buf.u16(1); // reference_count
    buf.u32(entry.referenced_size & 0x7fff_ffff); // reference_type 0 = media
    buf.u32(entry.duration);
    buf.u32(u32::from(entry.starts_with_sap) << 31); // SAP_type 0, SAP_delta_time 0
    buf.end()?;
    buf.finish()
}

/// The 8-byte `mdat` header for a payload of `payload_len` bytes.
pub fn write_mdat_header(payload_len: u32) -> Result<[u8; 8]> {
    let size = payload_len
        .checked_add(MDAT_HEADER_SIZE)
        .ok_or(WriteError::new("mdat larger than 4 GiB"))?;
    let mut out = [0u8; 8];
    out[..4].copy_from_slice(&size.to_be_bytes());
    out[4..].copy_from_slice(b"mdat");
    Ok(out)
}

/// Where one movie fragment of a track starts, for the `tfra` box of the `mfra` index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FragmentStart {
    /// Presentation time of the fragment's first sample of the track (its decode time plus composition offset) in the
    /// track's time scale; a negative time (cut away by the edit list) is written as 0.
    pub time: i64,
    /// File position of the fragment's `moof`.
    pub moof_offset: u64,
}

/// Writes the `mfra` box that ends a progressive fragmented file: per track with fragments a version 1 `tfra` (one
/// entry per fragment, `traf`, `trun` and sample number 1, each one byte), then `mfro` with the size of the `mfra`.
///
/// # Errors
///
/// For more tracks or entries than the limits, and sizes that do not fit 32 bits.
pub fn write_mfra(tracks: &[(u32, Vec<FragmentStart>)]) -> Result<Vec<u8>> {
    if tracks.len() > MAX_TRACKS {
        return Err(WriteError::new("mfra track count above the limit"));
    }
    let mut buf = BoxBuf::new();
    buf.begin(b"mfra");
    for (track_id, starts) in tracks {
        if starts.is_empty() {
            continue;
        }
        if starts.len() as u64 > MAX_INDEX_ENTRIES {
            return Err(WriteError::new("tfra entry count above the limit"));
        }
        buf.begin_full(b"tfra", 1, 0);
        buf.u32(*track_id);
        buf.u32(0); // reserved, and one byte each for the traf, trun and sample numbers
        buf.u32(starts.len() as u32); // at most MAX_INDEX_ENTRIES
        for start in starts {
            buf.u64(u64::try_from(start.time).unwrap_or(0));
            buf.u64(start.moof_offset);
            buf.bytes(&[1, 1, 1]); // traf, trun and sample number
        }
        buf.end()?;
    }
    let size = u32::try_from(buf.len() + MFRO_SIZE).map_err(|_| WriteError::new("mfra larger than 4 GiB"))?;
    buf.begin_full(b"mfro", 0, 0);
    buf.u32(size);
    buf.end()?;
    buf.end()?;
    buf.finish()
}

/// Size of the `mfro` box: header, version and flags, the `mfra` size.
const MFRO_SIZE: usize = 16;

#[cfg(test)]
mod tests {
    use super::*;

    fn be32(b: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(b[at..at + 4].try_into().expect("4 bytes"))
    }

    #[test]
    fn mfra_lists_each_tracks_fragments_and_ends_with_its_size() {
        let starts = |t: i64, o: u64| FragmentStart {
            time: t,
            moof_offset: o,
        };
        let out = write_mfra(&[
            (1, vec![starts(0, 100), starts(32000, 5000)]),
            (2, vec![]),
            (3, vec![starts(-5, 100)]),
        ])
        .expect("mfra");
        assert_eq!(&out[4..8], b"mfra");
        assert_eq!(be32(&out, 0) as usize, out.len());
        // First `tfra`: version 1, track 1, two entries of 19 bytes.
        assert_eq!(&out[12..16], b"tfra");
        assert_eq!(out[16], 1);
        assert_eq!(be32(&out, 20), 1);
        assert_eq!(be32(&out, 28), 2);
        assert_eq!(&out[32..40], &0u64.to_be_bytes());
        assert_eq!(&out[40..48], &100u64.to_be_bytes());
        assert_eq!(&out[48..51], &[1, 1, 1]);
        assert_eq!(&out[51..59], &32000u64.to_be_bytes());
        // Track 2 has no fragments and no `tfra`; track 3's negative time is written as 0.
        let second = 8 + be32(&out, 8) as usize;
        assert_eq!(&out[second + 4..second + 8], b"tfra");
        assert_eq!(be32(&out, second + 12), 3);
        assert_eq!(&out[second + 24..second + 32], &0u64.to_be_bytes());
        assert_eq!(&out[out.len() - 12..out.len() - 8], b"mfro");
        assert_eq!(be32(&out, out.len() - 4) as usize, out.len());
    }

    #[test]
    fn moof_with_a_base_states_it_in_every_tfhd() {
        let fragment = |id| TrackFragment {
            track_id: id,
            base_decode_time: 0,
            samples: vec![Sample {
                duration: 10,
                size: 3,
                flags: SAMPLE_FLAGS_SYNC,
                composition_offset: 0,
            }],
        };
        let plain = write_moof(1, &[fragment(1)]).expect("moof");
        let based = write_moof_with_base(1, &[fragment(1)], Some(0x0102_0304_0506)).expect("moof");
        assert_eq!(based.len(), plain.len() + 8);
        let tfhd = based.windows(4).position(|w| w == b"tfhd").expect("tfhd") - 4;
        assert_eq!(be32(&based, tfhd + 8), 0x39, "base data offset and the three defaults");
        assert_eq!(&based[tfhd + 16..tfhd + 24], &0x0102_0304_0506u64.to_be_bytes());
        let tfhd = plain.windows(4).position(|w| w == b"tfhd").expect("tfhd") - 4;
        assert_eq!(be32(&plain, tfhd + 8), 0x02_0038);
    }
}
