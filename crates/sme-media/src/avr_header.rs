// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Audio Visual Research (AVR) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/avr.c @ 1041abdc962f

//! The Audio Visual Research (AVR) header: what `avr_probe` and `avr_read_header` (`libavformat/avr.c`) make of an
//! AVR file, which holds big-endian PCM. **Not wired** into `sme probe` yet.
//!
//! The probe needs the tag `2BIT` (little-endian) at 0. The header is big-endian: the channel count at 12 (0 is mono,
//! `0xFFFF` is stereo, anything else is refused by the reader), the bit depth at 14, the sign field at 16, and the sample
//! rate as 24 bits at 23. The audio is big-endian PCM from `ff_get_pcm_codec_id(bps, 0, 1, sign)`: the byte count is
//! `(bps + 7) / 8`; a signed codec when bit `bytes - 1` of the sign field is set, else unsigned. Signed codecs exist for
//! 1, 2, 3, 4 and 8 bytes, unsigned for 1 to 4. The data starts at 128. The block align is `bps * channels / 8`.
//!
//! **Differences** from the reader:
//! - A sample rate of zero is refused: the reference's `ffprobe` 8.1.3 fails on it (measured).
//! - A channel count of three or more, and a bit depth whose codec the reader does not have, are refused as the reader
//!   refuses them. The reference also fails on a bit depth of zero (measured).
//! - The duration is not in the header; `ffprobe` derives it from the data size, so it is not reported.
//! - The probe's scores are the reader's; they are not measured against the reference (ffprobe does not print them).

use crate::malformed::Malformed;

/// The tag at 0 (little-endian `MKTAG('2','B','I','T')`): `2BIT`.
pub const MAGIC: [u8; 4] = *b"2BIT";
/// The data offset: the 128-byte header.
pub const DATA_OFFSET: u64 = 128;
/// The channel value for mono (`!chan`).
pub const CHAN_MONO: u16 = 0;
/// The channel value for stereo (`chan == 0xFFFF`).
pub const CHAN_STEREO: u16 = 0xFFFF;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvrHeader {
    /// Channels: 1 or 2.
    pub channels: u32,
    /// Sample rate in Hz (24 bits, not zero).
    pub sample_rate: u32,
    /// Bits per sample, as the file states it (1 to 64).
    pub bits: u32,
    /// The PCM codec name the reader picks (big-endian).
    pub codec_name: &'static str,
    /// Block align: `bits * channels / 8`.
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

fn be16(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(read_bytes::<2>(data, at))
}

fn be24(data: &[u8], at: usize) -> u32 {
    let [hi, mid, lo] = read_bytes::<3>(data, at);
    u32::from_be_bytes([0, hi, mid, lo])
}

/// The probe score as the reader scores it: 0 without the `2BIT` tag; 25 when the channel count is 0 or above 256 or the
/// bit depth is above 256; else 50.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) != MAGIC {
        return 0;
    }
    let chan = be16(data, 12);
    if chan == 0 || chan > 256 {
        return 25;
    }
    if be16(data, 14) > 256 {
        return 25;
    }
    50
}

/// The PCM codec for a bit depth and a sign field, as `ff_get_pcm_codec_id(bps, 0, 1, sign)` picks it.
fn pcm_codec(bps: u16, sign: u16) -> Option<&'static str> {
    if bps == 0 || bps > 64 {
        return None;
    }
    let bytes = (u32::from(bps) + 7) >> 3;
    let signed = u32::from(sign) & (1u32 << (bytes - 1)) != 0;
    if signed {
        match bytes {
            1 => Some("pcm_s8"),
            2 => Some("pcm_s16be"),
            3 => Some("pcm_s24be"),
            4 => Some("pcm_s32be"),
            8 => Some("pcm_s64be"),
            _ => None,
        }
    } else {
        match bytes {
            1 => Some("pcm_u8"),
            2 => Some("pcm_u16be"),
            3 => Some("pcm_u24be"),
            4 => Some("pcm_u32be"),
            _ => None,
        }
    }
}

/// Parses the AVR header.
///
/// # Errors
///
/// [`Malformed`] when the channel value is neither mono nor stereo, the sample rate is zero, or no PCM codec matches the
/// bit depth and the sign field.
pub fn parse(data: &[u8]) -> Result<AvrHeader, Malformed> {
    let channels = match be16(data, 12) {
        CHAN_MONO => 1,
        CHAN_STEREO => 2,
        _ => return Err(Malformed::new(12, "AVR channel value is neither mono nor stereo")),
    };
    let bps = be16(data, 14);
    let sign = be16(data, 16);
    let sample_rate = be24(data, 23);
    if sample_rate == 0 {
        return Err(Malformed::new(23, "AVR sample rate is zero"));
    }
    let codec_name =
        pcm_codec(bps, sign).ok_or_else(|| Malformed::new(14, "AVR bit depth and sign have no PCM codec"))?;
    Ok(AvrHeader {
        channels,
        sample_rate,
        bits: u32::from(bps),
        codec_name,
        block_align: u32::from(bps) * channels / 8,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An AVR header of 128 bytes with the given channels, bit depth, sign field and rate.
    fn file(chan: u16, bps: u16, sign: u16, rate: u32) -> Vec<u8> {
        let mut out = vec![0x33u8; 128 + 0x200];
        out[0..4].copy_from_slice(&MAGIC);
        out[12..14].copy_from_slice(&chan.to_be_bytes());
        out[14..16].copy_from_slice(&bps.to_be_bytes());
        out[16..18].copy_from_slice(&sign.to_be_bytes());
        out[23..26].copy_from_slice(&rate.to_be_bytes()[1..]);
        out
    }

    #[test]
    fn mono_signed_sixteen_bit_reads_rate_codec_and_block_align() {
        let header = parse(&file(CHAN_MONO, 16, 0xFFFF, 22_050)).expect("header");
        assert_eq!(header.channels, 1);
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.codec_name, "pcm_s16be");
        assert_eq!(header.block_align, 2);
        assert_eq!(header.data_offset, 128);
    }

    #[test]
    fn stereo_unsigned_eight_bit_and_signed_twenty_four_bit() {
        let u8s = parse(&file(CHAN_STEREO, 8, 0, 11_025)).expect("u8");
        assert_eq!((u8s.codec_name, u8s.channels, u8s.block_align), ("pcm_u8", 2, 2));
        let s24 = parse(&file(CHAN_STEREO, 24, 0xFFFF, 44_100)).expect("s24");
        assert_eq!((s24.codec_name, s24.block_align), ("pcm_s24be", 6));
    }

    #[test]
    fn the_sign_field_is_a_bit_test_on_the_byte_count() {
        assert_eq!(
            parse(&file(CHAN_MONO, 16, 1, 8_000)).expect("u16").codec_name,
            "pcm_u16be"
        );
        assert_eq!(
            parse(&file(CHAN_MONO, 16, 2, 8_000)).expect("s16").codec_name,
            "pcm_s16be"
        );
        assert_eq!(
            parse(&file(CHAN_MONO, 12, 0xFFFF, 8_000)).expect("12 bits").codec_name,
            "pcm_s16be"
        );
    }

    #[test]
    fn channel_rate_and_bit_refusals_follow_the_reader_and_the_reference() {
        assert!(parse(&file(3, 16, 0xFFFF, 22_050)).is_err(), "three channels");
        assert!(parse(&file(CHAN_MONO, 16, 0xFFFF, 0)).is_err(), "rate zero");
        assert!(parse(&file(CHAN_MONO, 0, 0xFFFF, 22_050)).is_err(), "bits zero");
        assert!(parse(&file(CHAN_MONO, 65, 0xFFFF, 22_050)).is_err(), "bits above 64");
    }

    #[test]
    fn probe_needs_the_tag_and_scores_as_the_reader_does() {
        assert_eq!(
            probe_score(&file(CHAN_MONO, 16, 0xFFFF, 22_050)),
            25,
            "channel zero scores 25"
        );
        assert_eq!(probe_score(&file(2, 16, 0xFFFF, 22_050)), 50);
        let mut no_tag = file(2, 16, 0xFFFF, 22_050);
        no_tag[0] = b'X';
        assert_eq!(probe_score(&no_tag), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
