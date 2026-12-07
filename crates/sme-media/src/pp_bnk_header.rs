// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2020 Zane van Iperen (zane@zanevaniperen.com)
// Copyright (c) Stratos Contributors. Modified: ported the Pro Pinball BNK header reader to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/pp_bnk.c @ 1041abdc962f

//! The Pro Pinball BNK header: what `pp_bnk_probe` and `pp_bnk_read_header` (`libavformat/pp_bnk.c`) make of a bank
//! file. **Not wired** into `sme probe` yet.
//!
//! The file header is 20 little-endian bytes: the bank id, the sample rate, a value that must be 1, the track count and the
//! flags (`PERSIST` and `MUSIC`, nothing else). Each track has a 20-byte header (id, size, sample rate, and two values that must
//! be 1) followed by its data. A track whose header is cut short ends the list; a track whose data runs past the end ends it
//! after that track. Two equal-sized tracks in a `MUSIC` bank are one stereo stream; otherwise each track is one mono stream.
//! The streams are IMA CUNNING ADPCM at the bank's sample rate, with a duration of twice the track's size (in samples).
//!
//! **Differences** from the reader: a track count above the header's own count is never read; the reader's `avio_skip` end test
//! is modelled by the data size against the file length (the same answer for a complete file).

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 4 + 1`.
pub const PROBE_SCORE: u8 = 65;
/// Bytes of the file header.
pub const FILE_HEADER_BYTES: usize = 20;
/// Bytes of each track header.
pub const TRACK_HEADER_BYTES: usize = 20;
/// The flag bit for a large file kept in memory (`PP_BNK_FLAG_PERSIST`).
pub const FLAG_PERSIST: u32 = 1 << 0;
/// The flag bit for music (`PP_BNK_FLAG_MUSIC`).
pub const FLAG_MUSIC: u32 = 1 << 1;
/// The flags the reader accepts.
pub const FLAG_MASK: u32 = FLAG_PERSIST | FLAG_MUSIC;

/// One track of the bank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PpBnkTrack {
    /// The track id.
    pub id: u32,
    /// The data size in bytes (as stored, even when the data runs past the file).
    pub size: u32,
    /// The offset of the track's data.
    pub data_offset: u64,
}

impl PpBnkTrack {
    /// The stream duration in samples, as the reader computes it: `data_size * 2` in a `uint32_t`, which wraps for a
    /// track of 2 GiB or more.
    pub fn duration(&self) -> u32 {
        self.size.wrapping_mul(2)
    }
}

/// The bank as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PpBnkHeader {
    /// The bank id (not used by the reader).
    pub bank_id: u32,
    /// The sample rate of the bank and of every track.
    pub sample_rate: u32,
    /// The flags (a subset of [`FLAG_MASK`]).
    pub flags: u32,
    /// The tracks the reader keeps (the count after truncation).
    pub tracks: Vec<PpBnkTrack>,
    /// Whether the bank is one stereo stream: music, two tracks of equal size.
    pub is_music: bool,
}

impl PpBnkHeader {
    /// The number of streams the reader builds: one for a music bank, else one per track.
    pub fn stream_count(&self) -> usize {
        if self.is_music { 1 } else { self.tracks.len() }
    }
}

fn le32(data: &[u8], at: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// The probe score: [`PROBE_SCORE`] for a plausible bank: a track count from 1 to `i32::MAX`, a standard rate (5512, 11025,
/// 22050 or 44100), the first track's rate equal to it, and only known flags; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let (Some(sample_rate), Some(track_count), Some(flags), Some(first_rate)) =
        (le32(data, 4), le32(data, 12), le32(data, 16), le32(data, 28))
    else {
        return 0;
    };
    let rate_ok = matches!(sample_rate, 5512 | 11025 | 22050 | 44100);
    let count_ok = track_count != 0 && i32::try_from(track_count).is_ok();
    if count_ok && rate_ok && first_rate == sample_rate && flags & !FLAG_MASK == 0 {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parse the bank header and its track headers.
///
/// # Errors
///
/// [`Malformed`] when the file header is shorter than 20 bytes, the track count or the sample rate is zero or above `i32::MAX`,
/// the header value that must be 1 is not 1, a track's sample rate differs from the bank's, a track's values that must be 1 are
/// not 1, or the file ends with no track at all.
pub fn parse(data: &[u8]) -> Result<PpBnkHeader, Malformed> {
    let len = u64::try_from(data.len()).unwrap_or(u64::MAX);
    let short = |at: usize| {
        Malformed::new(
            u64::try_from(at).unwrap_or(u64::MAX),
            "truncated Pro Pinball BNK header",
        )
    };
    let bank_id = le32(data, 0).ok_or_else(|| short(0))?;
    let sample_rate = le32(data, 4).ok_or_else(|| short(4))?;
    let always_one = le32(data, 8).ok_or_else(|| short(8))?;
    let track_count = le32(data, 12).ok_or_else(|| short(12))?;
    let flags = le32(data, 16).ok_or_else(|| short(16))?;
    if track_count == 0 || i32::try_from(track_count).is_err() {
        return Err(Malformed::new(12, "Pro Pinball BNK track count out of range"));
    }
    if sample_rate == 0 || i32::try_from(sample_rate).is_err() {
        return Err(Malformed::new(4, "Pro Pinball BNK sample rate out of range"));
    }
    if always_one != 1 {
        return Err(Malformed::new(8, "Pro Pinball BNK header value other than 1"));
    }

    let mut tracks = Vec::new();
    // Each track header follows the previous track's data (the reader skips the data with `avio_skip`).
    let mut pos = FILE_HEADER_BYTES as u64;
    for _ in 0..track_count {
        let Some(at) = usize::try_from(pos)
            .ok()
            .filter(|&at| at.checked_add(TRACK_HEADER_BYTES).is_some_and(|end| end <= data.len()))
        else {
            break; // a truncated track header ends the list
        };
        let id = le32(data, at).ok_or_else(|| short(at))?;
        let size = le32(data, at + 4).ok_or_else(|| short(at))?;
        let track_rate = le32(data, at + 8).ok_or_else(|| short(at))?;
        let first_one = le32(data, at + 12).ok_or_else(|| short(at))?;
        let second_one = le32(data, at + 16).ok_or_else(|| short(at))?;
        if track_rate != sample_rate {
            return Err(Malformed::new(
                u64::try_from(at + 8).unwrap_or(u64::MAX),
                "Pro Pinball BNK track rate differs",
            ));
        }
        if first_one != 1 || second_one != 1 {
            return Err(Malformed::new(
                u64::try_from(at + 12).unwrap_or(u64::MAX),
                "Pro Pinball BNK track value other than 1",
            ));
        }
        let data_offset = pos + TRACK_HEADER_BYTES as u64;
        tracks.push(PpBnkTrack { id, size, data_offset });
        let end = data_offset + u64::from(size);
        if end > len {
            break; // the data runs past the file: the track count stops here
        }
        pos = end;
    }
    if tracks.is_empty() {
        return Err(Malformed::new(12, "Pro Pinball BNK file with no track"));
    }
    let is_music = flags & FLAG_MUSIC != 0 && matches!(tracks.as_slice(), [first, second] if first.size == second.size);
    Ok(PpBnkHeader {
        bank_id,
        sample_rate,
        flags,
        tracks,
        is_music,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: u32, size: u32, rate: u32) -> Vec<u8> {
        let mut out = id.to_le_bytes().to_vec();
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out
    }

    /// A bank with the given flags and tracks, and `size` bytes of data behind each track.
    fn bank(rate: u32, flags: u32, tracks: &[(u32, u32)]) -> Vec<u8> {
        let mut out = 7u32.to_le_bytes().to_vec();
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(tracks.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        // Each track header is followed by its data (the reader skips the data to reach the next header).
        for &(id, size) in tracks {
            out.extend(track(id, size, rate));
            out.extend(std::iter::repeat_n(0x55u8, size as usize));
        }
        out
    }

    #[test]
    fn duration_wraps_like_the_reader() {
        let track = |size| PpBnkTrack {
            id: 0,
            size,
            data_offset: 0,
        };
        assert_eq!(track(16).duration(), 32);
        assert_eq!(track(0x8000_0001).duration(), 2);
    }

    #[test]
    fn two_tracks_are_two_streams() {
        let header = parse(&bank(22_050, 0, &[(1, 8), (2, 16)])).expect("header");
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.tracks.len(), 2);
        assert_eq!(
            header.tracks[1].data_offset,
            20 + 20 + 8 + 20,
            "the second header follows the first data"
        );
        assert!(!header.is_music);
        assert_eq!(header.stream_count(), 2);
    }

    #[test]
    fn equal_tracks_in_a_music_bank_are_one_stream() {
        let header = parse(&bank(44_100, FLAG_MUSIC, &[(1, 8), (2, 8)])).expect("header");
        assert!(header.is_music);
        assert_eq!(header.stream_count(), 1);
    }

    #[test]
    fn a_track_past_the_end_ends_the_list() {
        let mut bytes = bank(11_025, 0, &[(1, 8), (2, 16)]);
        bytes.truncate(bytes.len() - 4);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.tracks.len(), 2, "the second track is kept; its data is short");
    }

    #[test]
    fn a_cut_track_header_ends_the_list() {
        let mut bytes = bank(11_025, 0, &[(1, 0), (2, 0)]);
        bytes.truncate(20 + 20 + 10);
        let header = parse(&bytes).expect("header");
        assert_eq!(
            header.tracks.len(),
            1,
            "the first track is complete; the second header is cut"
        );
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&bank(22_050, 0, &[(1, 8)])[..10]).is_err(), "short file header");
        let mut zero_count = bank(22_050, 0, &[(1, 8)]);
        zero_count[12..16].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse(&zero_count).is_err(), "no tracks");
        let mut not_one = bank(22_050, 0, &[(1, 8)]);
        not_one[8..12].copy_from_slice(&2u32.to_le_bytes());
        assert!(parse(&not_one).is_err(), "header value other than 1");
        let mut other_rate = bank(22_050, 0, &[(1, 8)]);
        other_rate[20 + 8..20 + 12].copy_from_slice(&44_100u32.to_le_bytes());
        assert!(parse(&other_rate).is_err(), "track rate differs");
        let mut track_one = bank(22_050, 0, &[(1, 8)]);
        track_one[20 + 12..20 + 16].copy_from_slice(&2u32.to_le_bytes());
        assert!(parse(&track_one).is_err(), "track value other than 1");
    }

    #[test]
    fn probe_needs_a_standard_rate_matching_track_one_and_known_flags() {
        assert_eq!(probe_score(&bank(22_050, 0, &[(1, 8)])), PROBE_SCORE);
        assert_eq!(probe_score(&bank(12_345, 0, &[(1, 8)])), 0);
        assert_eq!(probe_score(&bank(22_050, 4, &[(1, 8)])), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
