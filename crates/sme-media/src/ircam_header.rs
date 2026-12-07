// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the IRCAM probe, magic table and header to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/ircamdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/ircam.c @ 1041abdc962f

//! The IRCAM (Berkeley, IRCAM, CARL) header: what `ircam_probe` and `ircam_read_header` (`libavformat/ircamdec.c`) make
//! of a file. **Not wired** into `sme probe` yet.
//!
//! The header is 1024 bytes: a 32-bit magic that gives the byte order (the magic table of `ircamdec.c`), the sample rate as a
//! 32-bit float, the channel count, and a 32-bit codec tag (the little- or big-endian tag table of `ircam.c`). The rest is
//! padding; the audio starts at 1024.
//!
//! The reader rounds the rate with `lrintf` (round to nearest, ties to even). The channel count above 512 is refused
//! (`FF_SANE_NB_CHANNELS`), as the reader refuses it.

use crate::malformed::{Error, Malformed, Result};

/// The magic table of `ircamdec.c`: the magic as a little-endian 32-bit value, and whether the header is little-endian.
const MAGIC_TABLE: [(u32, bool); 7] = [
    (0x64A3_0100, false),
    (0x64A3_0200, true),
    (0x64A3_0300, false),
    (0x64A3_0400, true),
    (0x0001_A364, true),
    (0x0002_A364, false),
    (0x0003_A364, true),
];
/// The codec tags of `ircam.c`: the tag, the codec name and the bits per sample of the codec (`av_get_bits_per_sample`).
const TAGS_LE: [(u32, &str, u32); 8] = [
    (0x10001, "pcm_alaw", 8),
    (0x00004, "pcm_f32le", 32),
    (0x00008, "pcm_f64le", 64),
    (0x20001, "pcm_mulaw", 8),
    (0x00002, "pcm_s16le", 16),
    (0x00003, "pcm_s24le", 24),
    (0x40004, "pcm_s32le", 32),
    (0x00001, "pcm_s8", 8),
];
const TAGS_BE: [(u32, &str, u32); 8] = [
    (0x10001, "pcm_alaw", 8),
    (0x00004, "pcm_f32be", 32),
    (0x00008, "pcm_f64be", 64),
    (0x20001, "pcm_mulaw", 8),
    (0x00002, "pcm_s16be", 16),
    (0x00003, "pcm_s24be", 24),
    (0x40004, "pcm_s32be", 32),
    (0x00001, "pcm_s8", 8),
];
/// The header length: the fixed fields and 1008 bytes of padding (`avio_skip(pb, 1008)`).
pub const HEADER_LEN: u64 = 1024;
/// The most channels the reader accepts (`FF_SANE_NB_CHANNELS`, `libavcodec/internal.h`).
const SANE_CHANNELS: u32 = 512;
/// Probe score: `AVPROBE_SCORE_MAX / 4 * 3`.
pub const PROBE_SCORE: u8 = 75;

/// The IRCAM header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrcamHeader {
    /// The FFmpeg codec name, for example `pcm_s16le` or `pcm_s16be`.
    pub codec_name: &'static str,
    /// Sample rate in hertz (the float rounded to the nearest integer).
    pub sample_rate: u32,
    /// Channel count (1 to 512).
    pub channels: u32,
    /// Bits per sample of the codec.
    pub bits_per_sample: u32,
    /// Block align: `bits_per_sample * channels / 8`.
    pub block_align: u32,
    /// Offset of the first audio sample: 1024.
    pub data_offset: u64,
}

/// The probe score of a file, as `ircam_probe` gives it: [`PROBE_SCORE`] for the two byte patterns it looks for, when the
/// second pattern's two words are not zero; else 0. The reference's `||` and `&&` bind as written.
pub fn probe_score(data: &[u8]) -> u8 {
    let byte = |at: usize| data.get(at).copied();
    let first =
        byte(0) == Some(0x64) && byte(1) == Some(0xA3) && byte(3) == Some(0x00) && matches!(byte(2), Some(1..=4));
    let second =
        byte(3) == Some(0x64) && byte(2) == Some(0xA3) && byte(0) == Some(0x00) && matches!(byte(1), Some(1..=3));
    let nonzero = |at: usize| data.get(at..at + 4).is_some_and(|word| word != &[0u8; 4][..]);
    if first || (second && nonzero(4) && nonzero(8)) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the IRCAM header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file is shorter than the 16 header bytes, its magic is not in the table, the rate is zero or
/// not a finite number in `1..=u32::MAX`, the channel count is zero or above `i32::MAX`, or the tag is not in the tag table.
/// [`Error::Unsupported`] for more than 512 channels (the reader's `ENOSYS`).
pub fn parse(data: &[u8]) -> Result<IrcamHeader> {
    let word = |at: usize, little: bool| -> Option<u32> {
        let bytes: [u8; 4] = data.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let short = || Error::from(Malformed::new(data.len() as u64, "truncated IRCAM header"));
    let magic = word(0, true).ok_or_else(short)?;
    let little = MAGIC_TABLE
        .iter()
        .find(|(m, _)| *m == magic)
        .map(|&(_, little)| little)
        .ok_or_else(|| Error::from(Malformed::new(0, "not an IRCAM file")))?;

    let rate = f32::from_bits(word(4, little).ok_or_else(short)?);
    let channels = word(8, little).ok_or_else(short)?;
    let tag = word(12, little).ok_or_else(short)?;
    let rounded = rate.round_ties_even();
    if !rounded.is_finite() || rounded < 1.0 || rounded >= 4_294_967_296.0_f32 {
        return Err(Malformed::new(4, "invalid IRCAM sample rate").into());
    }
    if channels == 0 || channels > i32::MAX as u32 {
        return Err(Malformed::new(8, "invalid IRCAM channel count").into());
    }
    if channels > SANE_CHANNELS {
        return Err(Error::Unsupported("IRCAM with more than 512 channels"));
    }
    let tags = if little { &TAGS_LE } else { &TAGS_BE };
    let &(_, codec_name, bits) = tags
        .iter()
        .find(|(t, _, _)| *t == tag)
        .ok_or_else(|| Error::from(Malformed::new(12, "unknown IRCAM tag")))?;
    Ok(IrcamHeader {
        codec_name,
        sample_rate: rounded as u32,
        channels,
        bits_per_sample: bits,
        block_align: bits * channels / 8,
        data_offset: HEADER_LEN,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header with `magic` (as bytes), the rate and the tag in the given byte order, and the channel count.
    fn file(magic: [u8; 4], little: bool, rate: f32, channels: u32, tag: u32) -> Vec<u8> {
        let put = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
        let mut out = magic.to_vec();
        out.extend_from_slice(&if little { rate.to_le_bytes() } else { rate.to_be_bytes() });
        out.extend_from_slice(&put(channels));
        out.extend_from_slice(&put(tag));
        out.resize(HEADER_LEN as usize, 0);
        out
    }

    const LE_MAGIC: [u8; 4] = [0x64, 0xA3, 0x01, 0x00];
    const BE_MAGIC: [u8; 4] = [0x64, 0xA3, 0x02, 0x00];

    #[test]
    fn little_endian_s16_mono_8000() {
        let parsed = parse(&file(LE_MAGIC, true, 8000.0, 1, 0x2)).unwrap();
        assert_eq!(parsed.codec_name, "pcm_s16le");
        assert_eq!(
            (parsed.sample_rate, parsed.channels, parsed.bits_per_sample),
            (8000, 1, 16)
        );
        assert_eq!((parsed.block_align, parsed.data_offset), (2, 1024));
    }

    #[test]
    fn big_endian_s16_stereo_22050() {
        let parsed = parse(&file(BE_MAGIC, false, 22050.0, 2, 0x2)).unwrap();
        assert_eq!(parsed.codec_name, "pcm_s16be");
        assert_eq!((parsed.sample_rate, parsed.channels, parsed.block_align), (22050, 2, 4));
    }

    #[test]
    fn the_rate_is_rounded_to_the_nearest_even_integer() {
        assert_eq!(parse(&file(LE_MAGIC, true, 8000.5, 1, 0x2)).unwrap().sample_rate, 8000);
        assert_eq!(parse(&file(LE_MAGIC, true, 8001.5, 1, 0x2)).unwrap().sample_rate, 8002);
    }

    #[test]
    fn a_zero_or_non_finite_rate_is_malformed() {
        assert!(matches!(
            parse(&file(LE_MAGIC, true, 0.0, 1, 0x2)),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(LE_MAGIC, true, f32::NAN, 1, 0x2)),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(LE_MAGIC, true, f32::INFINITY, 1, 0x2)),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn channel_count_zero_or_too_large_for_int_is_malformed_and_above_512_unsupported() {
        assert!(matches!(
            parse(&file(LE_MAGIC, true, 8000.0, 0, 0x2)),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(LE_MAGIC, true, 8000.0, 0x8000_0000, 0x2)),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(LE_MAGIC, true, 8000.0, 513, 0x2)),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn an_unknown_magic_or_tag_is_malformed() {
        assert!(matches!(
            parse(&file([0; 4], true, 8000.0, 1, 0x2)),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(LE_MAGIC, true, 8000.0, 1, 0x99)),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn every_codec_tag_of_the_table_is_reached() {
        for (tag, name, bits) in TAGS_LE {
            let parsed = parse(&file(LE_MAGIC, true, 8000.0, 1, tag)).unwrap();
            assert_eq!((parsed.codec_name, parsed.bits_per_sample), (name, bits));
        }
    }

    #[test]
    fn the_probe_matches_the_reference_byte_patterns() {
        assert_eq!(probe_score(&file(LE_MAGIC, true, 8000.0, 1, 0x2)), PROBE_SCORE);
        assert_eq!(probe_score(&file(BE_MAGIC, false, 8000.0, 1, 0x2)), PROBE_SCORE);
        assert_eq!(probe_score(&[0u8; 16]), 0);
        assert_eq!(probe_score(&[]), 0);
    }

    #[test]
    fn every_prefix_shorter_than_the_fixed_fields_is_an_error_not_a_panic() {
        let bytes = file(BE_MAGIC, false, 22050.0, 2, 0x2);
        for len in 0..16 {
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
