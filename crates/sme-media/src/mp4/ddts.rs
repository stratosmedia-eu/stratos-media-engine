// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: ported DTS `ddts` audio metadata parsing, 2026-10-26.
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f

//! Parses the fixed-size DTS audio descriptor (`ddts`) payload used by MOV/MP4.

use crate::malformed::Malformed;

const DDTS_BYTES: usize = 20;
const FRONT_CENTER: u64 = 1 << 2;
const FRONT_LEFT: u64 = 1 << 0;
const FRONT_RIGHT: u64 = 1 << 1;
const SIDE_LEFT: u64 = 1 << 9;
const SIDE_RIGHT: u64 = 1 << 10;
const LOW_FREQUENCY: u64 = 1 << 3;

/// Fields MOV reads from a DTS `ddts` box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ddts {
    /// Stream sample rate in hertz.
    pub sample_rate: u32,
    /// Maximum bitrate from the descriptor, in bits per second.
    pub max_bit_rate: u32,
    /// Average bitrate from the descriptor, in bits per second.
    pub bit_rate: u32,
    /// Coded sample resolution in bits.
    pub bits_per_coded_sample: u8,
    /// PCM samples per DTS frame, selected from the two-bit duration code.
    pub frame_size: u16,
    /// Raw 16-bit DTS speaker layout code.
    pub channel_layout_code: u16,
    /// FFmpeg-compatible speaker mask for the recognized code bits.
    pub channel_mask: u64,
    /// Whether the layout code includes low frequency effects.
    pub lfe_present: bool,
}

/// Parse exactly the 20-byte payload read by FFmpeg's `mov_read_ddts`.
pub fn parse(bytes: &[u8]) -> Result<Ddts, Malformed> {
    if bytes.len() != DDTS_BYTES {
        return Err(Malformed::new(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "ddts payload must be 20 bytes",
        ));
    }
    let sample_rate = be_u32(bytes, 0)?;
    // `codecpar->sample_rate` is an `int`: zero, or a value above `i32::MAX` read as negative, is refused.
    if sample_rate == 0 || i32::try_from(sample_rate).is_err() {
        return Err(Malformed::new(0, "invalid DTS sample rate"));
    }
    let max_bit_rate = be_u32(bytes, 4)?;
    let bit_rate = be_u32(bytes, 8)?;
    let bits_per_coded_sample = *bytes.get(12).ok_or(Malformed::new(12, "truncated ddts payload"))?;
    let duration_code = bytes
        .get(13)
        .copied()
        .ok_or(Malformed::new(13, "truncated ddts payload"))?
        >> 6;
    let frame_size = match duration_code {
        0 => 512,
        1 => 1024,
        2 => 2048,
        _ => 4096,
    };
    // After sample rate, max and average bit rate (3 x 32 bits), PCM depth (8), frame duration (2) and 30 bits of other
    // fields, the layout is the 16 bits at bit 136: bytes 17 and 18 (`mov_read_ddts`).
    let channel_layout_code = u16::from_be_bytes([
        *bytes
            .get(17)
            .ok_or(Malformed::new(17, "truncated ddts channel layout"))?,
        *bytes
            .get(18)
            .ok_or(Malformed::new(18, "truncated ddts channel layout"))?,
    ]);
    let lfe_present = channel_layout_code & 8 != 0;
    let channel_mask = (if channel_layout_code & 1 != 0 { FRONT_CENTER } else { 0 })
        | (if channel_layout_code & 2 != 0 {
            FRONT_LEFT | FRONT_RIGHT
        } else {
            0
        })
        | (if channel_layout_code & 4 != 0 {
            SIDE_LEFT | SIDE_RIGHT
        } else {
            0
        })
        | (if lfe_present { LOW_FREQUENCY } else { 0 });
    Ok(Ddts {
        sample_rate,
        max_bit_rate,
        bit_rate,
        bits_per_coded_sample,
        frame_size,
        channel_layout_code,
        channel_mask,
        lfe_present,
    })
}

fn be_u32(bytes: &[u8], offset: usize) -> Result<u32, Malformed> {
    let slice = bytes.get(offset..offset + 4).ok_or(Malformed::new(
        u64::try_from(offset).unwrap_or(u64::MAX),
        "truncated ddts integer",
    ))?;
    let raw: [u8; 4] = slice
        .try_into()
        .map_err(|_| Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "truncated ddts integer"))?;
    Ok(u32::from_be_bytes(raw))
}

#[cfg(test)]
mod tests {
    use super::parse;

    fn descriptor(duration: u8, layout: u16) -> Vec<u8> {
        let mut bytes = vec![0; 20];
        bytes[0..4].copy_from_slice(&48_000_u32.to_be_bytes());
        bytes[4..8].copy_from_slice(&1_536_000_u32.to_be_bytes());
        bytes[8..12].copy_from_slice(&768_000_u32.to_be_bytes());
        bytes[12] = 24;
        bytes[13] = duration << 6;
        // ChannelLayout starts at bit 136 (byte 17); byte 19 holds the flags after it.
        bytes[17..19].copy_from_slice(&layout.to_be_bytes());
        bytes[19] = 0xff;
        bytes
    }

    #[test]
    fn reads_rates_frame_duration_and_dts_layout_bits() {
        for (code, frame_size) in [(0, 512), (1, 1024), (2, 2048), (3, 4096)] {
            let parsed = parse(&descriptor(code, 0xf)).expect("valid ddts");
            assert_eq!(parsed.frame_size, frame_size);
            assert_eq!(
                (parsed.sample_rate, parsed.max_bit_rate, parsed.bit_rate),
                (48_000, 1_536_000, 768_000)
            );
            assert_eq!(parsed.bits_per_coded_sample, 24);
            assert_eq!(parsed.channel_mask, 0x60f);
            assert!(parsed.lfe_present);
        }
    }

    #[test]
    fn dts_layout_code_zero_has_no_channels_or_lfe() {
        assert_eq!(parse(&descriptor(0, 0)).expect("valid ddts").channel_mask, 0);
        let parsed = parse(&descriptor(0, 0)).expect("valid ddts");
        assert!(!parsed.lfe_present);
        assert_eq!(parsed.channel_layout_code, 0);
    }

    #[test]
    fn rejects_wrong_size_and_zero_rate() {
        assert!(parse(&[]).is_err());
        assert!(parse(&descriptor(0, 0)[..19]).is_err());
        assert!(parse(&descriptor(0, 0)[..]).is_ok());
        let mut zero_rate = descriptor(0, 0);
        zero_rate[..4].fill(0);
        assert!(parse(&zero_rate).is_err());
    }

    #[test]
    fn a_sample_rate_ffmpeg_reads_as_negative_is_refused() {
        let mut bytes = descriptor(0, 0xf);
        bytes[0..4].copy_from_slice(&0x8000_0000_u32.to_be_bytes());
        assert!(parse(&bytes).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse(&bytes);
        }
    }
}
