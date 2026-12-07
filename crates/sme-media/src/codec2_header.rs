// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2017 Tomas Härdin
// Copyright (c) Stratos Contributors. Modified: ported the codec2 (.c2) probe and header and its mode tables to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/codec2.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/codec2utils.h @ 1041abdc962f

//! The codec2 `.c2` header: what `codec2_probe` and `codec2_read_header` (`libavformat/codec2.c`) make of a file, with the
//! mode helpers and the extradata layout of `libavcodec/codec2utils.h`. **Not wired** into `sme probe` yet.
//!
//! The first three bytes are the magic `C0 DE C2`; then four extradata bytes: the major version (must be 0), the minor version
//! (0.8 or later for the probe), the mode (0 to 8) and flags. The audio starts at byte 7. The mode gives the frame size and
//! block align, and the bit rate is `8 * 8000 * block_align / frame_size` (integer division), as the reader computes it.

use crate::malformed::{Error, Malformed, Result};

/// The magic at the start of every file (`CODEC2_MAGIC`).
const MAGIC: [u8; 3] = [0xC0, 0xDE, 0xC2];
/// The header length: the magic and the four extradata bytes (`CODEC2_HEADER_SIZE`).
pub const HEADER_LEN: u64 = 7;
/// The major version the reader accepts (`EXPECTED_CODEC2_MAJOR_VERSION`).
const MAJOR: u8 = 0;
/// The minor version the probe needs at least (`EXPECTED_CODEC2_MINOR_VERSION`).
const MINOR: u8 = 8;
/// The largest mode value (`CODEC2_MODE_MAX`, 700C).
const MODE_MAX: u8 = 8;
/// Probe score: `AVPROBE_SCORE_EXTENSION + 1`.
pub const PROBE_SCORE: u8 = 51;
/// Samples per second: the codec's fixed rate (`sample_rate = 8000`).
const SAMPLE_RATE: u64 = 8000;
/// Frame size in samples per mode, 3200 to 700C (`codec2_mode_frame_size`).
const FRAME_SIZE: [u32; 9] = [160, 160, 320, 320, 320, 320, 320, 320, 320];
/// Block align in bytes per mode (`codec2_mode_block_align`).
const BLOCK_ALIGN: [u32; 9] = [8, 6, 8, 7, 7, 6, 4, 4, 4];

/// The codec2 header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Codec2Header {
    /// The mode (0 for 3200 bit/s up to 8 for 700C).
    pub mode: u8,
    /// Bit rate: `8 * 8000 * block_align / frame_size`.
    pub bit_rate: u32,
    /// Frame size in samples.
    pub frame_size: u32,
    /// Block align in bytes.
    pub block_align: u32,
    /// Offset of the first frame: 7.
    pub data_offset: u64,
}

/// The probe score of a file, as `codec2_probe` gives it: [`PROBE_SCORE`] when the magic is there and the major version is 0 and
/// the minor version is at least 8; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..3) != Some(&MAGIC[..]) {
        return 0;
    }
    match (data.get(3), data.get(4)) {
        (Some(&major), Some(&minor)) if major == MAJOR && minor >= MINOR => PROBE_SCORE,
        _ => 0,
    }
}

/// Parses the codec2 header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file is shorter than the header, the magic is missing, the mode is above 8 (no frame size),
/// or the computed bit rate, frame size or block align is zero.
/// [`Error::Unsupported`] for a major version other than 0 (the reader's `PATCHWELCOME`).
pub fn parse(data: &[u8]) -> Result<Codec2Header> {
    if data.get(..3) != Some(&MAGIC[..]) {
        return Err(Malformed::new(0, "not a .c2 file").into());
    }
    let extradata = data
        .get(3..7)
        .ok_or_else(|| Malformed::new(data.len() as u64, "truncated codec2 header"))?;
    let (major, mode) = match extradata {
        [major, _, mode, _] => (*major, *mode),
        _ => return Err(Malformed::new(3, "truncated codec2 header").into()),
    };
    if major != MAJOR {
        return Err(Error::Unsupported("codec2 major version other than 0"));
    }
    if mode > MODE_MAX {
        return Err(Malformed::new(5, "unknown codec2 mode").into());
    }
    let frame_size = *FRAME_SIZE
        .get(usize::from(mode))
        .ok_or_else(|| Malformed::new(5, "unknown codec2 mode"))?;
    let block_align = *BLOCK_ALIGN
        .get(usize::from(mode))
        .ok_or_else(|| Malformed::new(5, "unknown codec2 mode"))?;
    let bit_rate = 8 * SAMPLE_RATE * u64::from(block_align) / u64::from(frame_size);
    if bit_rate == 0 || frame_size == 0 || block_align == 0 {
        return Err(Malformed::new(5, "codec2 mode with no rate").into());
    }
    Ok(Codec2Header {
        mode,
        bit_rate: u32::try_from(bit_rate).map_err(|_| Malformed::new(5, "codec2 bit rate does not fit"))?,
        frame_size,
        block_align,
        data_offset: HEADER_LEN,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(major: u8, minor: u8, mode: u8) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&[major, minor, mode, 0]);
        out.resize(HEADER_LEN as usize + 8, 0);
        out
    }

    #[test]
    fn mode_3200_bit_rate_and_frame() {
        let parsed = parse(&file(0, 8, 0)).unwrap();
        assert_eq!((parsed.bit_rate, parsed.frame_size, parsed.block_align), (3200, 160, 8));
        assert_eq!(parsed.data_offset, 7);
    }

    #[test]
    fn modes_1300_and_700c_match_the_reference_formula() {
        assert_eq!(parse(&file(0, 8, 4)).unwrap().bit_rate, 1400);
        assert_eq!(parse(&file(0, 8, 8)).unwrap().bit_rate, 800);
    }

    #[test]
    fn a_mode_above_eight_is_malformed() {
        assert!(matches!(parse(&file(0, 8, 9)), Err(Error::Malformed(_))));
    }

    #[test]
    fn a_major_version_other_than_zero_is_unsupported() {
        assert!(matches!(parse(&file(1, 8, 0)), Err(Error::Unsupported(_))));
    }

    #[test]
    fn the_probe_needs_the_magic_and_minor_eight() {
        assert_eq!(probe_score(&file(0, 8, 0)), PROBE_SCORE);
        assert_eq!(probe_score(&file(0, 7, 0)), 0);
        assert_eq!(probe_score(&file(1, 8, 0)), 0);
        assert_eq!(probe_score(b"RIFF"), 0);
    }

    #[test]
    fn every_prefix_shorter_than_the_header_is_an_error_not_a_panic() {
        let bytes = file(0, 8, 0);
        for len in 0..7 {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }
    }
}
