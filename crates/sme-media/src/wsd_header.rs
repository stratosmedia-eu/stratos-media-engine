// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2014 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported the Wideband Single-bit Data (WSD) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/wsddec.c @ 1041abdc962f

//! The Wideband Single-bit Data (WSD) header: what `wsd_probe` and `wsd_read_header` (`libavformat/wsddec.c`) make of a
//! WSD file, which holds DSD (most significant bit first) samples. **Not wired** into `sme probe` yet.
//!
//! The probe needs at least 45 bytes, `1bit` at 0, a non-zero big-endian value at 36 and a non-zero byte at 44; a file whose
//! first byte is 0x10 or more must also have values of at least 0x80 at 20 and 24. Its score is 100. The header is big-endian:
//! the version is the byte at 8. A version below 0x10 has the text at 0x80 and the audio at 0x800; otherwise the text and
//! audio offsets are the values at 20 and 24. The sample rate is the value at 36 divided by 8. The channel count is the low
//! nibble of the byte at 44. The channel assignment is the value at 48: when its bit 0 is clear, each set bit from 1 to 31
//! maps to a speaker (see [`speaker_mask`]), and the stream then has as many channels as the mapped mask has bits; when bit 0
//! is set, or the mask is empty, the channel count is the nibble and the layout is unknown. The stream is `dsd_msbf` with a
//! bit rate of `channels * sample rate * 8`.
//!
//! **Differences** from the reader:
//! - The ten text fields (title, composer, artist and the rest, with the playback time) are metadata. They are not read
//!   here; `ffprobe` shows them as tags. The port does not carry tags.
//! - A zero channel nibble is refused, as the reader refuses it; a zero sample rate is refused, as the reference's
//!   `ffprobe` 8.1.3 fails on it (measured).
//! - The emphasis word at 68 is read by the reader only to log a request; the port ignores it.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The shortest input the probe accepts (`buf_size < 45` is refused).
pub const MIN_PROBE_LEN: usize = 45;
/// The tag at 0: `1bit`.
pub const MAGIC: [u8; 4] = *b"1bit";
/// The text offset of a version below 0x10.
pub const TEXT_OFFSET_OLD: u64 = 0x80;
/// The audio offset of a version below 0x10.
pub const DATA_OFFSET_OLD: u64 = 0x800;

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsdHeader {
    /// Channels: the mask's bit count when the mask is not empty, else the header's nibble.
    pub channels: u32,
    /// Sample rate in Hz (the value at 36 divided by 8; not zero).
    pub sample_rate: u32,
    /// Bit rate: `channels * sample_rate * 8`.
    pub bit_rate: u64,
    /// The speaker mask (`AV_CH_*` bits), or 0 for an unknown layout.
    pub channel_mask: u64,
    /// Where the audio starts: the audio offset of the header.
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

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// The probe score as the reader makes it (see the module docs); 100 when it matches, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < MIN_PROBE_LEN || read_bytes::<4>(data, 0) != MAGIC {
        return 0;
    }
    let first = read_bytes::<1>(data, 0)[0];
    if be32(data, 36) == 0 || read_bytes::<1>(data, 44)[0] == 0 {
        return 0;
    }
    if first >= 0x10 && (be32(data, 20) < 0x80 || be32(data, 24) < 0x80) {
        return 0;
    }
    PROBE_SCORE
}

/// The `AV_CH_*` bit the reader's `wsd_to_av_channel_layout` gives a channel-assignment bit, or 0 for the bits it does not
/// map (3 and 5 are logged as unsupported, the rest as reserved).
pub fn speaker_mask(bit: u32) -> u64 {
    match bit {
        2 => 0x20,
        4 => 0x100,
        6 => 0x10,
        24 => 0x8,
        26 => 0x2,
        27 => 0x80,
        28 => 0x4,
        29 => 0x40,
        30 => 0x1,
        _ => 0,
    }
}

/// Parses the WSD header.
///
/// # Errors
///
/// [`Malformed`] when the channel nibble or the sample rate is zero.
pub fn parse(data: &[u8]) -> Result<WsdHeader, Malformed> {
    let version = read_bytes::<1>(data, 8)[0];
    let data_offset = if version < 0x10 {
        DATA_OFFSET_OLD
    } else {
        u64::from(be32(data, 24))
    };
    let sample_rate = be32(data, 36) / 8;
    if sample_rate == 0 {
        return Err(Malformed::new(36, "WSD sample rate is zero"));
    }
    let nibble = u32::from(read_bytes::<1>(data, 44)[0] & 0xF);
    if nibble == 0 {
        return Err(Malformed::new(44, "WSD channel count is zero"));
    }
    let assign = be32(data, 48);
    let (channels, channel_mask) = if assign & 1 == 0 {
        let mut mask = 0u64;
        for bit in 1..32u32 {
            if (assign >> bit) & 1 == 1 {
                mask |= speaker_mask(bit);
            }
        }
        if mask == 0 {
            (nibble, 0)
        } else {
            (mask.count_ones(), mask)
        }
    } else {
        (nibble, 0)
    };
    Ok(WsdHeader {
        channels,
        sample_rate,
        bit_rate: u64::from(channels) * u64::from(sample_rate) * 8,
        channel_mask,
        data_offset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WSD header with the given version, rate (the raw value at 36), channel nibble and assignment.
    fn file(version: u8, raw_rate: u32, nibble: u8, assign: u32) -> Vec<u8> {
        let mut out = vec![0x5Bu8; 0x1000];
        out[0..4].copy_from_slice(&MAGIC);
        out[8] = version;
        out[20..24].copy_from_slice(&0x80u32.to_be_bytes());
        out[24..28].copy_from_slice(&0x800u32.to_be_bytes());
        out[36..40].copy_from_slice(&raw_rate.to_be_bytes());
        out[44] = nibble;
        out[48..52].copy_from_slice(&assign.to_be_bytes());
        out
    }

    const STEREO: u32 = (1 << 30) | (1 << 26);

    #[test]
    fn stereo_mask_gives_two_channels_and_its_bit_rate() {
        let header = parse(&file(0x10, 2_822_400 * 8, 2, STEREO)).expect("header");
        assert_eq!(
            (header.channels, header.sample_rate, header.channel_mask),
            (2, 2_822_400, 0x3)
        );
        assert_eq!(header.bit_rate, 2 * 2_822_400 * 8);
        assert_eq!(header.data_offset, 0x800);
    }

    #[test]
    fn the_mask_bit_count_overrides_the_header_nibble() {
        assert_eq!(parse(&file(0x10, 352_800 * 8, 6, STEREO)).expect("header").channels, 2);
        assert_eq!(
            parse(&file(0x10, 352_800 * 8, 2, STEREO | (1 << 28)))
                .expect("header")
                .channels,
            3
        );
        let back_centre = parse(&file(0x10, 352_800 * 8, 2, 1 << 4)).expect("header");
        assert_eq!((back_centre.channels, back_centre.channel_mask), (1, 0x100));
    }

    #[test]
    fn an_empty_mask_or_bit_zero_keeps_the_nibble_and_an_unknown_layout() {
        for assign in [0u32, 1 << 3] {
            let header = parse(&file(0x10, 352_800 * 8, 2, assign)).expect("header");
            assert_eq!((header.channels, header.channel_mask), (2, 0), "assign {assign:#x}");
        }
        let bit_zero = parse(&file(0x10, 352_800 * 8, 2, STEREO | 1)).expect("header");
        assert_eq!((bit_zero.channels, bit_zero.channel_mask), (2, 0));
    }

    #[test]
    fn a_version_below_sixteen_uses_the_fixed_audio_offset() {
        assert_eq!(
            parse(&file(0x05, 2_822_400 * 8, 2, STEREO))
                .expect("header")
                .data_offset,
            0x800
        );
    }

    #[test]
    fn zero_channels_and_zero_rate_are_refused() {
        assert!(parse(&file(0x10, 2_822_400 * 8, 0, 0)).is_err(), "nibble zero");
        assert!(parse(&file(0x10, 0, 2, STEREO)).is_err(), "rate zero");
        assert!(parse(&file(0x10, 4, 2, STEREO)).is_err(), "rate 4 / 8 is zero");
    }

    #[test]
    fn probe_needs_the_tag_and_the_checked_fields() {
        assert_eq!(probe_score(&file(0x10, 2_822_400 * 8, 2, STEREO)), PROBE_SCORE);
        assert_eq!(probe_score(&file(0x10, 0, 2, STEREO)), 0, "rate field zero");
        let mut small_offset = file(0x10, 2_822_400 * 8, 2, STEREO);
        small_offset[20..24].copy_from_slice(&0x40u32.to_be_bytes());
        assert_eq!(
            probe_score(&small_offset),
            0,
            "text offset under 0x80 for a first byte of 0x31"
        );
        assert_eq!(
            probe_score(&file(0x10, 2_822_400 * 8, 2, STEREO)[..44]),
            0,
            "shorter than 45"
        );
    }

    #[test]
    fn speaker_mask_maps_the_reader_bits() {
        assert_eq!(speaker_mask(30), 0x1);
        assert_eq!(speaker_mask(26), 0x2);
        assert_eq!(speaker_mask(3), 0, "3 is a requested layout the reader does not map");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
