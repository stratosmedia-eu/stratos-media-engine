// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Sega DC STR header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/dcstr.c @ 1041abdc962f

//! The Sega DC STR header: what `dcstr_probe` and `dcstr_read_header` (`libavformat/dcstr.c`) make of a STR
//! file. **Not wired** into `sme probe` yet.
//!
//! The probe needs at least 224 bytes and the text `Sega Stream` at 213. The header is little-endian: channels at 0,
//! sample rate at 4, codec at 8 (4 is ADPCM AICA, 16 is 16-bit planar PCM), block size at 12, duration at 20 and a
//! channel multiplier at 24. The total channel count is the channels times the multiplier, the block align is the block
//! size times the total, and the audio starts at `0x800`.
//!
//! **Differences** from the reader:
//! - The channels, sample rate and multiplier are C `int`s in the reader, so the values from 2^31 up are negative and
//!   refused, as the reader refuses them. Every read past the end of the input gives zero, as `avio_rl32` does at end
//!   of file, and is refused by the same checks.
//! - The total channel count is refused above what the reference's `ffprobe` 8.1.3 opens: at most 2 for AICA
//!   (channels 3 to 16 fail to open, measured), and at most 512 for 16-bit PCM (513 fails, measured).
//! - The reader's `avpriv_request_sample` refusal for other codecs is [`Malformed`] here.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The shortest input the probe accepts (`buf_size < 224` is refused).
pub const MIN_PROBE_LEN: usize = 224;
/// Where the signature is (`buf + 213`).
pub const SIGNATURE_AT: usize = 213;
/// The signature the probe checks: `Sega Stream`.
pub const SIGNATURE: &[u8; 11] = b"Sega Stream";
/// The data offset (`avio_skip(pb, 0x800 - avio_tell(pb))`).
pub const DATA_OFFSET: u64 = 0x800;
/// The codec value the reader takes as ADPCM AICA.
pub const CODEC_AICA: u32 = 4;
/// The codec value the reader takes as 16-bit planar PCM.
pub const CODEC_PCM16: u32 = 16;
/// The most channels the reference's AICA decoder opens (measured on 1 to 16 channels).
pub const MAX_AICA_CHANNELS: i32 = 2;
/// The most channels the reference opens for 16-bit PCM (`FF_SANE_NB_CHANNELS`; 512 opens, 513 fails).
pub const MAX_PCM_CHANNELS: i32 = 512;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DcstrHeader {
    /// `adpcm_aica` or `pcm_s16le_planar`.
    pub codec_name: &'static str,
    /// Total channels: channels times the multiplier.
    pub channels: u32,
    /// Sample rate in Hz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// The duration in samples as the header states it (`st->duration`, no check).
    pub duration: u32,
    /// Block align: the block size times the total channels.
    pub block_align: u32,
    /// Where the audio starts: [`DATA_OFFSET`].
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

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

/// A little-endian 32-bit field read as a C `int`: values from 2^31 are negative.
fn int32(data: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the input is at least [`MIN_PROBE_LEN`] bytes and [`SIGNATURE`] is at 213; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < MIN_PROBE_LEN {
        return 0;
    }
    if read_bytes::<11>(data, SIGNATURE_AT) == *SIGNATURE {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the DCSTR header.
///
/// # Errors
///
/// [`Malformed`] when the sample rate is not 1 to `i32::MAX`, the channels or the multiplier is not positive, the total
/// channel count overflows the reader's limit for the codec, the block size is zero or too large for the block align,
/// the codec is neither 4 nor 16, or the total channel count is above what the reference opens for the codec.
pub fn parse(data: &[u8]) -> Result<DcstrHeader, Malformed> {
    let channels = int32(data, 0);
    let sample_rate = int32(data, 4);
    if sample_rate <= 0 {
        return Err(Malformed::new(4, "DCSTR sample rate not positive"));
    }
    let codec = le32(data, 8);
    let block_size = le32(data, 12);
    let duration = le32(data, 20);
    let multiplier = int32(data, 24);
    if channels <= 0 || multiplier <= 0 || multiplier > i32::MAX / channels {
        return Err(Malformed::new(24, "DCSTR channel count or multiplier out of range"));
    }
    let total = channels * multiplier;
    if block_size == 0 || i64::from(block_size) > i64::from(i32::MAX) / i64::from(total) {
        return Err(Malformed::new(12, "DCSTR block size zero or too large"));
    }
    let block_align = u32::try_from(i64::from(block_size) * i64::from(total))
        .map_err(|_| Malformed::new(12, "DCSTR block align overflows"))?;
    let (codec_name, limit) = match codec {
        CODEC_AICA => ("adpcm_aica", MAX_AICA_CHANNELS),
        CODEC_PCM16 => ("pcm_s16le_planar", MAX_PCM_CHANNELS),
        _ => return Err(Malformed::new(8, "DCSTR codec other than 4 or 16")),
    };
    if total > limit {
        return Err(Malformed::new(
            0,
            "DCSTR total channel count above what the reference opens for the codec",
        ));
    }
    Ok(DcstrHeader {
        codec_name,
        channels: u32::try_from(total).unwrap_or(0),
        sample_rate: u32::try_from(sample_rate).unwrap_or(0),
        duration,
        block_align,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DCSTR header with the given fields, the signature at 213 and a file of `len` bytes.
    fn file(channels: i32, rate: i32, codec: u32, block: u32, duration: u32, mult: i32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len.max(0x800)];
        out[0..4].copy_from_slice(&channels.to_le_bytes());
        out[4..8].copy_from_slice(&rate.to_le_bytes());
        out[8..12].copy_from_slice(&codec.to_le_bytes());
        out[12..16].copy_from_slice(&block.to_le_bytes());
        out[20..24].copy_from_slice(&duration.to_le_bytes());
        out[24..28].copy_from_slice(&mult.to_le_bytes());
        out[SIGNATURE_AT..SIGNATURE_AT + 11].copy_from_slice(SIGNATURE);
        out
    }

    #[test]
    fn aica_header_reads_every_field() {
        let header = parse(&file(2, 22_050, CODEC_AICA, 0x80, 44_100, 1, 0x900)).expect("header");
        assert_eq!(header.codec_name, "adpcm_aica");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.duration, 44_100);
        assert_eq!(header.block_align, 0x80 * 2);
        assert_eq!(header.data_offset, 0x800);
    }

    #[test]
    fn multiplier_scales_the_total_channels_and_the_block_align() {
        let header = parse(&file(1, 32_000, CODEC_PCM16, 1024, 16_000, 2, 0x900)).expect("header");
        assert_eq!(header.codec_name, "pcm_s16le_planar");
        assert_eq!(header.channels, 2);
        assert_eq!(header.block_align, 1024 * 2);
    }

    #[test]
    fn probe_needs_the_signature_and_the_minimum_length() {
        assert_eq!(
            probe_score(&file(2, 22_050, CODEC_AICA, 0x80, 0, 1, 0x900)),
            PROBE_SCORE
        );
        assert_eq!(
            probe_score(&file(2, 22_050, CODEC_AICA, 0x80, 0, 1, 0x900)[..223]),
            0,
            "shorter than 224"
        );
        let mut no_sig = file(2, 22_050, CODEC_AICA, 0x80, 0, 1, 0x900);
        no_sig[SIGNATURE_AT] = b'X';
        assert_eq!(probe_score(&no_sig), 0, "signature missing");
    }

    #[test]
    fn rate_and_multiplier_refusals_follow_the_reader() {
        assert!(parse(&file(2, 0, CODEC_AICA, 0x80, 0, 1, 0x900)).is_err(), "rate zero");
        assert!(
            parse(&file(2, i32::MIN, CODEC_AICA, 0x80, 0, 1, 0x900)).is_err(),
            "rate negative as a C int"
        );
        assert!(
            parse(&file(2, 22_050, CODEC_AICA, 0x80, 0, 0, 0x900)).is_err(),
            "multiplier zero"
        );
        assert!(
            parse(&file(2, 22_050, CODEC_AICA, 0x80, 0, -1, 0x900)).is_err(),
            "multiplier negative"
        );
        assert!(
            parse(&file(0, 22_050, CODEC_AICA, 0x80, 0, 1, 0x900)).is_err(),
            "channels zero"
        );
    }

    #[test]
    fn block_size_zero_is_refused() {
        assert!(parse(&file(2, 22_050, CODEC_PCM16, 0, 0, 1, 0x900)).is_err());
    }

    #[test]
    fn codecs_other_than_4_and_16_are_refused() {
        assert!(parse(&file(2, 22_050, 7, 0x80, 0, 1, 0x900)).is_err());
    }

    #[test]
    fn channel_limits_follow_the_reference() {
        assert!(
            parse(&file(3, 22_050, CODEC_AICA, 0x80, 0, 1, 0x900)).is_err(),
            "AICA with 3 channels"
        );
        assert!(
            parse(&file(2, 22_050, CODEC_AICA, 0x80, 0, 2, 0x900)).is_err(),
            "AICA with 2 x 2 channels"
        );
        assert!(
            parse(&file(1, 22_050, CODEC_AICA, 0x80, 0, 2, 0x900)).is_ok(),
            "AICA with 1 x 2 channels"
        );
        assert!(
            parse(&file(2, 22_050, CODEC_PCM16, 4, 0, 256, 0x900)).is_ok(),
            "512 channels of PCM"
        );
        assert!(
            parse(&file(1, 22_050, CODEC_PCM16, 4, 0, 513, 0x900)).is_err(),
            "513 channels of PCM"
        );
    }

    #[test]
    fn a_cut_header_is_refused() {
        let bytes = file(2, 22_050, CODEC_AICA, 0x80, 0, 1, 0x900);
        assert!(parse(&bytes[..4]).is_err(), "rate read as zero");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
