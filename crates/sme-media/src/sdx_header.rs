// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2017 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Sample Dump eXchange (SDX) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/sdxdec.c @ 1041abdc962f

//! The Sample Dump eXchange (SDX) header: what `sdx_probe` and `sdx_read_header` (`libavformat/sdxdec.c`) make of an
//! SDX file, which holds mono unsigned PCM. **Not wired** into `sme probe` yet.
//!
//! The probe needs the big-endian tag `SDX:` at 0; its score is `AVPROBE_SCORE_EXTENSION` (50). The reader skips the 4-byte
//! tag, then reads bytes until a `0x1A` (the end of the text). The byte after it must be 1 (the version), the next is a
//! length `L` and the `L` bytes after it are skipped, then 4 more bytes. The bit depth (8, 16, 24 or 32) is the next byte
//! and the sample rate the 32 bits after it, little-endian. 16 more bytes are skipped, and the audio starts there. The
//! codec is unsigned PCM, little-endian for the depths above 8, mono, with a block align of depth / 8.
//!
//! **Differences** from the reader:
//! - A sample rate of zero is refused: the reference's `ffprobe` 8.1.3 fails on it (measured).
//! - A rate of 2^31 or more is refused: the reader keeps it in a C `int`. Not measured against the reference.
//! - A file with no `0x1A` after the tag is refused (the reader reads zero there and refuses the version).

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_EXTENSION`.
pub const PROBE_SCORE: u8 = 50;
/// The tag at 0 (big-endian): `SDX:`.
pub const MAGIC: [u8; 4] = *b"SDX:";
/// The byte that ends the text.
pub const TEXT_END: u8 = 0x1A;
/// The version byte the reader requires.
pub const VERSION: u8 = 1;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdxHeader {
    /// Bits per sample: 8, 16, 24 or 32.
    pub bit_depth: u32,
    /// Sample rate in Hz (1 to `i32::MAX`).
    pub sample_rate: u32,
    /// The codec name: `pcm_u8`, `pcm_u16le`, `pcm_u24le` or `pcm_u32le`.
    pub codec_name: &'static str,
    /// Block align: the depth in bytes.
    pub block_align: u32,
    /// Where the audio starts (after the 16 bytes that follow the rate).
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

/// The probe score: [`PROBE_SCORE`] when `SDX:` is at 0; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) == MAGIC {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the SDX header.
///
/// # Errors
///
/// [`Malformed`] when there is no `0x1A` after the tag, the version is not 1, the bit depth is not 8, 16, 24 or 32,
/// the rate is zero, or the rate is 2^31 or more.
pub fn parse(data: &[u8]) -> Result<SdxHeader, Malformed> {
    let end = data
        .iter()
        .skip(4)
        .position(|b| *b == TEXT_END)
        .map(|rel| rel + 4)
        .ok_or(Malformed::new(4, "SDX text end (0x1A) not found"))?;
    let version_at = end + 1;
    if read_bytes::<1>(data, version_at)[0] != VERSION {
        return Err(Malformed::new(version_at as u64, "SDX version is not 1"));
    }
    let length = usize::from(read_bytes::<1>(data, version_at + 1)[0]);
    let depth_at = version_at + 2 + length + 4;
    let depth = read_bytes::<1>(data, depth_at)[0];
    let codec_name = match depth {
        8 => "pcm_u8",
        16 => "pcm_u16le",
        24 => "pcm_u24le",
        32 => "pcm_u32le",
        _ => return Err(Malformed::new(depth_at as u64, "SDX bit depth not 8, 16, 24 or 32")),
    };
    let rate_at = depth_at + 1;
    let rate = u32::from_le_bytes(read_bytes::<4>(data, rate_at));
    if rate == 0 {
        return Err(Malformed::new(rate_at as u64, "SDX sample rate is zero"));
    }
    if rate > i32::MAX as u32 {
        return Err(Malformed::new(rate_at as u64, "SDX sample rate of 2^31 or more"));
    }
    Ok(SdxHeader {
        bit_depth: u32::from(depth),
        sample_rate: rate,
        codec_name,
        block_align: u32::from(depth) / 8,
        data_offset: (rate_at + 4 + 16) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An SDX header with the given text length, depth, rate and version, and the 0x1A at 8 when `marker` is set.
    fn file(depth: u8, rate: u32, text_len: u8, version: u8, marker: bool) -> Vec<u8> {
        let mut out = b"SDX:".to_vec();
        out.extend_from_slice(&[0, 0, 0, 0]);
        if marker {
            out.push(TEXT_END);
        }
        out.push(version);
        out.push(text_len);
        out.extend(std::iter::repeat_n(b'a', usize::from(text_len)));
        out.extend_from_slice(&[0u8; 4]);
        out.push(depth);
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(&[0x55u8; 0x40]);
        out
    }

    #[test]
    fn header_reads_depth_rate_codec_and_the_data_offset() {
        let header = parse(&file(16, 22_050, 2, VERSION, true)).expect("header");
        assert_eq!(header.bit_depth, 16);
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.codec_name, "pcm_u16le");
        assert_eq!(header.block_align, 2);
        assert_eq!(header.data_offset, 9 + 27 + 2);
    }

    #[test]
    fn every_depth_maps_to_its_codec() {
        for (depth, codec) in [(8u8, "pcm_u8"), (16, "pcm_u16le"), (24, "pcm_u24le"), (32, "pcm_u32le")] {
            assert_eq!(
                parse(&file(depth, 8_000, 0, VERSION, true)).expect("depth").codec_name,
                codec
            );
        }
    }

    #[test]
    fn refusals_follow_the_reader_and_the_reference() {
        assert!(parse(&file(12, 22_050, 2, VERSION, true)).is_err(), "depth 12");
        assert!(parse(&file(16, 22_050, 2, 2, true)).is_err(), "version 2");
        assert!(parse(&file(16, 22_050, 2, VERSION, false)).is_err(), "no 0x1A");
        assert!(parse(&file(16, 0, 2, VERSION, true)).is_err(), "rate zero");
        assert!(
            parse(&file(16, 0x8000_0000, 2, VERSION, true)).is_err(),
            "rate of 2^31 or more"
        );
    }

    #[test]
    fn probe_needs_the_tag() {
        assert_eq!(probe_score(&file(16, 22_050, 2, VERSION, true)), PROBE_SCORE);
        assert_eq!(probe_score(b"SDX"), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
