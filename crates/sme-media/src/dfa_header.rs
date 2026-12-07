// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2011 Konstantin Shishkov
// Copyright (c) Stratos Contributors. Modified: ported the Chronomaster DFA header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/dfa.c @ 1041abdc962f

//! The Chronomaster DFA header: what `dfa_probe` and `dfa_read_header` (`libavformat/dfa.c`) make of a DFA file, a
//! video stream of `dfa` frames. **Not wired** into `sme probe` yet.
//!
//! The header is little-endian: the tag `DFIA` at 0, the version (16 bits) at 4, the frame count (16 bits) at 6, the width
//! and height (16 bits each) at 8 and 10, and the milliseconds per frame (32 bits) at 12; the header is 128 bytes. The time
//! base is the milliseconds per frame over 1000, and a value of zero means 100 (10 frames a second). The duration is the
//! frame count in time base units. The version is kept as the two-byte extradata, and version 0x100 has a sample aspect
//! ratio of 2:1.
//!
//! The probe scores 100 when the value at 16 is 0x80, and 25 otherwise.
//!
//! **Differences** from the reader:
//! - The packets (chunks of frame data, each 12-byte header followed by its data) are not read.
//! - A zero width or height is kept as read (the reader does not check them; not measured against the reference).
//! - A file shorter than its 128-byte header is refused. The reader would read zeros past its end; this is a conservative
//!   refusal, not measured against the reference.

use crate::malformed::Malformed;

/// The tag at 0: `DFIA`.
pub const MAGIC: [u8; 4] = *b"DFIA";
/// Probe score when the value at 16 is 0x80: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// Probe score otherwise: `AVPROBE_SCORE_MAX / 4`.
pub const PROBE_SCORE_OTHER: u8 = 25;
/// The header size.
pub const HEADER_LEN: u64 = 128;
/// The milliseconds per frame the reader uses when the file states zero: 100 (10 frames a second).
pub const DEFAULT_MSPF: u32 = 100;
/// The version whose pixels are 2:1.
pub const SAR_VERSION: u16 = 0x100;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DfaHeader {
    /// The version (the two-byte extradata).
    pub version: u16,
    /// Frame count: the stream duration in time base units.
    pub frames: u16,
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
    /// Time base numerator (the milliseconds per frame, reduced with 1000).
    pub time_base_num: u32,
    /// Time base denominator (reduced with the numerator).
    pub time_base_den: u32,
    /// Sample aspect ratio, as (num, den): (2, 1) for version 0x100, else none.
    pub sample_aspect_ratio: Option<(u32, u32)>,
    /// Where the frames start: [`HEADER_LEN`].
    pub data_offset: u64,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_r8` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = data.get(at..) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn le16(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(read_bytes::<2>(data, at))
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The probe score: 0 without the `DFIA` tag or with fewer than four bytes; else [`PROBE_SCORE`] when the value at 16 is
/// 0x80 and [`PROBE_SCORE_OTHER`] otherwise.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < 4 || read_bytes::<4>(data, 0) != MAGIC {
        return 0;
    }
    if le32(data, 16) == 0x80 {
        PROBE_SCORE
    } else {
        PROBE_SCORE_OTHER
    }
}

/// Parses the DFA header.
///
/// # Errors
///
/// [`Malformed`] when the file does not start with `DFIA` or is shorter than the 128-byte header.
pub fn parse(data: &[u8]) -> Result<DfaHeader, Malformed> {
    if read_bytes::<4>(data, 0) != MAGIC {
        return Err(Malformed::new(0, "DFA magic missing"));
    }
    if (data.len() as u64) < HEADER_LEN {
        return Err(Malformed::new(
            data.len() as u64,
            "DFA file shorter than its 128-byte header",
        ));
    }
    let version = le16(data, 4);
    let mut mspf = le32(data, 12);
    if mspf == 0 {
        mspf = DEFAULT_MSPF;
    }
    let g = gcd(mspf, 1000);
    Ok(DfaHeader {
        version,
        frames: le16(data, 6),
        width: le16(data, 8),
        height: le16(data, 10),
        time_base_num: mspf / g,
        time_base_den: 1000 / g,
        sample_aspect_ratio: (version == SAR_VERSION).then_some((2, 1)),
        data_offset: HEADER_LEN,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DFA header of 128 bytes with the given fields.
    fn file(version: u16, frames: u16, width: u16, height: u16, mspf: u32, pad16: u32) -> Vec<u8> {
        let mut out = vec![0u8; 128];
        out[0..4].copy_from_slice(&MAGIC);
        out[4..6].copy_from_slice(&version.to_le_bytes());
        out[6..8].copy_from_slice(&frames.to_le_bytes());
        out[8..10].copy_from_slice(&width.to_le_bytes());
        out[10..12].copy_from_slice(&height.to_le_bytes());
        out[12..16].copy_from_slice(&mspf.to_le_bytes());
        out[16..20].copy_from_slice(&pad16.to_le_bytes());
        out
    }

    #[test]
    fn header_reads_the_size_frames_and_time_base() {
        let header = parse(&file(0x100, 10, 320, 200, 100, 0)).expect("header");
        assert_eq!((header.width, header.height, header.frames), (320, 200, 10));
        assert_eq!((header.time_base_num, header.time_base_den), (1, 10));
        assert_eq!(header.sample_aspect_ratio, Some((2, 1)));
        assert_eq!(header.data_offset, 128);
    }

    #[test]
    fn zero_milliseconds_per_frame_means_one_hundred() {
        let header = parse(&file(0x101, 3, 64, 48, 0, 0)).expect("header");
        assert_eq!((header.time_base_num, header.time_base_den), (1, 10));
        assert_eq!(header.sample_aspect_ratio, None);
    }

    #[test]
    fn forty_milliseconds_is_one_twenty_fifth() {
        let header = parse(&file(0x101, 25, 160, 120, 40, 0)).expect("header");
        assert_eq!((header.time_base_num, header.time_base_den), (1, 25));
    }

    #[test]
    fn a_short_or_untagged_file_is_refused() {
        assert!(
            parse(&file(0x100, 10, 320, 200, 100, 0)[..64]).is_err(),
            "shorter than the header"
        );
        let mut no_tag = file(0x100, 10, 320, 200, 100, 0);
        no_tag[0] = b'X';
        assert!(parse(&no_tag).is_err());
    }

    #[test]
    fn probe_scores_by_the_value_at_sixteen() {
        assert_eq!(probe_score(&file(0x100, 10, 320, 200, 100, 0x80)), PROBE_SCORE);
        assert_eq!(probe_score(&file(0x100, 10, 320, 200, 100, 0)), PROBE_SCORE_OTHER);
        assert_eq!(probe_score(b"DFI"), 0, "fewer than four bytes");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
