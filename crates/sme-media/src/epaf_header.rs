// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Ensoniq Paris Audio File probe and header to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/epafdec.c @ 1041abdc962f

//! The Ensoniq Paris Audio File (EPAF) header: what `epaf_probe` and `epaf_read_header` (`libavformat/epafdec.c`) make
//! of a file. **Not wired** into `sme probe` yet.
//!
//! The header is 2048 bytes: a four-byte tag (`fap ` for little-endian, ` paf` for big-endian), a zero word, a byte-order word
//! (0 or 1), then the sample rate, the codec (0 is 16-bit PCM, 2 is 8-bit PCM; 1 is a 24-bit format that is not served) and the
//! channel count, in the byte order that word gives. The reader does not check the tag: the probe does.

use crate::malformed::{Error, Malformed, Result};

/// The tag of a little-endian file, `fap ` in file order (`MKTAG('f','a','p',' ')` read little-endian).
const TAG_LE: [u8; 4] = *b"fap ";
/// The tag of a big-endian file, ` paf` in file order.
const TAG_BE: [u8; 4] = *b" paf";
/// The header length: the fields above and 2024 bytes that the reader skips (`avio_skip(s->pb, 2024)`).
pub const HEADER_LEN: u64 = 2048;
/// The most channels the reader accepts (`FF_SANE_NB_CHANNELS`).
const SANE_CHANNELS: i32 = 512;
/// Probe score: `AVPROBE_SCORE_MAX / 4 * 3`.
pub const PROBE_SCORE: u8 = 75;

/// The EPAF header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpafHeader {
    /// The FFmpeg codec name: `pcm_s16le`, `pcm_s16be` or `pcm_s8`.
    pub codec_name: &'static str,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Channel count (1 to 512).
    pub channels: u32,
    /// Bits per sample of the codec.
    pub bits_per_sample: u32,
    /// Block align: `bits_per_sample * channels / 8`.
    pub block_align: u32,
    /// Offset of the first audio sample: 2048.
    pub data_offset: u64,
}

/// The probe score of a file, as `epaf_probe` gives it: [`PROBE_SCORE`] when the tag is `fap ` with the word at 8 equal to 1,
/// or ` paf` with the word at 8 equal to 0; the word at 4 is zero; the words at 12 and 20 are not zero. Else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let word = |at: usize| {
        data.get(at..)
            .and_then(|rest| rest.first_chunk::<4>())
            .map(|b| u32::from_ne_bytes(*b))
    };
    // `fap ` reads its word at 8 as little-endian (`AV_RL32`); ` paf` only needs it to be zero (`AV_RN32`).
    let le_word = |at: usize| {
        data.get(at..)
            .and_then(|rest| rest.first_chunk::<4>())
            .map(|b| u32::from_le_bytes(*b))
    };
    let le_tag = data.get(..4) == Some(&TAG_LE[..]) && le_word(8) == Some(1);
    let be_tag = data.get(..4) == Some(&TAG_BE[..]) && word(8) == Some(0);
    if (le_tag || be_tag) && word(4) == Some(0) && word(12).is_some_and(|v| v != 0) && word(20).is_some_and(|v| v != 0)
    {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the EPAF header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file is shorter than the 24 fields, the word at 4 is not zero, the byte-order word is neither
/// 0 nor 1, the channel count is not 1 to 512 or the sample rate is not positive as a C `int`, or the codec is not 0 or 2.
/// [`Error::Unsupported`] for codec 1, the 24-bit Paris PCM format the reader does not serve.
pub fn parse(data: &[u8]) -> Result<EpafHeader> {
    let word = |at: usize, little: bool| -> Option<u32> {
        let bytes: [u8; 4] = data.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let short = || Error::from(Malformed::new(data.len() as u64, "truncated EPAF header"));
    if word(4, true).ok_or_else(short)? != 0 {
        return Err(Malformed::new(4, "EPAF word at 4 is not zero").into());
    }
    let le = match word(8, true).ok_or_else(short)? {
        0 => false,
        1 => true,
        _ => return Err(Malformed::new(8, "invalid EPAF byte order").into()),
    };
    let rate = word(12, le).ok_or_else(short)?;
    let codec = word(16, le).ok_or_else(short)?;
    let channels = word(20, le).ok_or_else(short)?;
    // The reader holds the rate and the channels as C `int`s.
    let channels_signed = i32::try_from(channels).unwrap_or(-1);
    let rate_signed = i32::try_from(rate).unwrap_or(-1);
    if !(1..=SANE_CHANNELS).contains(&channels_signed) || rate_signed <= 0 {
        return Err(Malformed::new(12, "invalid EPAF channels or sample rate").into());
    }
    let (codec_name, bits) = match codec {
        0 if le => ("pcm_s16le", 16),
        0 => ("pcm_s16be", 16),
        2 => ("pcm_s8", 8),
        1 => return Err(Error::Unsupported("EPAF 24-bit Paris PCM")),
        _ => return Err(Malformed::new(16, "unknown EPAF codec").into()),
    };
    Ok(EpafHeader {
        codec_name,
        sample_rate: rate,
        channels,
        bits_per_sample: bits,
        block_align: bits * channels / 8,
        data_offset: HEADER_LEN,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2048-byte header: the tag, the zero word, the byte order, then rate, codec and channels in that byte order.
    fn file(tag: [u8; 4], le: bool, rate: u32, codec: u32, channels: u32) -> Vec<u8> {
        let put = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let mut out = tag.to_vec();
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&u32::from(le).to_le_bytes());
        out.extend_from_slice(&put(rate));
        out.extend_from_slice(&put(codec));
        out.extend_from_slice(&put(channels));
        out.resize(HEADER_LEN as usize, 0);
        out
    }

    #[test]
    fn little_endian_s16_mono_8000() {
        let parsed = parse(&file(TAG_LE, true, 8000, 0, 1)).unwrap();
        assert_eq!(
            (parsed.codec_name, parsed.sample_rate, parsed.channels),
            ("pcm_s16le", 8000, 1)
        );
        assert_eq!(
            (parsed.bits_per_sample, parsed.block_align, parsed.data_offset),
            (16, 2, 2048)
        );
    }

    #[test]
    fn big_endian_s16_and_s8_codecs() {
        let s16 = parse(&file(TAG_BE, false, 11025, 0, 2)).unwrap();
        assert_eq!((s16.codec_name, s16.block_align), ("pcm_s16be", 4));
        let s8 = parse(&file(TAG_LE, true, 22050, 2, 2)).unwrap();
        assert_eq!((s8.codec_name, s8.bits_per_sample, s8.block_align), ("pcm_s8", 8, 2));
    }

    #[test]
    fn the_probe_needs_the_tag_and_its_words() {
        assert_eq!(probe_score(&file(TAG_LE, true, 8000, 0, 1)), PROBE_SCORE);
        assert_eq!(probe_score(&file(TAG_BE, false, 8000, 0, 1)), PROBE_SCORE);
        assert_eq!(probe_score(b"RIFF"), 0);
        let mut no_rate = file(TAG_LE, true, 8000, 0, 1);
        no_rate[12..16].fill(0);
        assert_eq!(probe_score(&no_rate), 0);
    }

    #[test]
    fn a_nonzero_word_at_four_or_a_bad_byte_order_is_malformed() {
        let mut word4 = file(TAG_LE, true, 8000, 0, 1);
        word4[4] = 1;
        assert!(matches!(parse(&word4), Err(Error::Malformed(_))));
        let mut order = file(TAG_LE, true, 8000, 0, 1);
        order[8] = 2;
        assert!(matches!(parse(&order), Err(Error::Malformed(_))));
    }

    #[test]
    fn bad_channels_rate_or_codec_are_malformed_and_codec_1_unsupported() {
        assert!(matches!(
            parse(&file(TAG_LE, true, 8000, 0, 0)),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(TAG_LE, true, 8000, 0, 513)),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(parse(&file(TAG_LE, true, 0, 0, 1)), Err(Error::Malformed(_))));
        assert!(matches!(
            parse(&file(TAG_LE, true, 0x8000_0000, 0, 1)),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(TAG_LE, true, 8000, 1, 1)),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            parse(&file(TAG_LE, true, 8000, 7, 1)),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn every_prefix_shorter_than_the_fields_is_an_error_not_a_panic() {
        let bytes = file(TAG_BE, false, 11025, 0, 2);
        for len in 0..24 {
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
