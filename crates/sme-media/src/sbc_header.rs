// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2017 Aurelien Jacobs <aurel@gnuage.org>
// Copyright (c) Stratos Contributors. Modified: ported the SBC frame header, the frame length and the mSBC frame of the parser to Rust, 2026-10-31.
// Derived from: ffmpeg/libavcodec/sbc_parser.c @ 1041abdc962f

//! The SBC frame header: what `sbc_parse_header` (`libavcodec/sbc_parser.c`) makes of the first three bytes of an
//! SBC frame, and of an mSBC frame. **Not wired** into `sme probe` yet.
//!
//! An SBC frame starts with the syncword 0x9C and three bytes: the sampling frequency (2 bits, 16, 32, 44.1 or 48 kHz),
//! the blocks (2 bits: 4, 8, 12 or 16), the channel mode (2 bits: mono, dual channel, stereo or joint stereo), the
//! subbands (1 bit: 4 or 8) and the bit pool. The frame's length follows from them: `4 + subbands * channels / 2 +
//! ceil((blocks * bitpool * (1 or 2 for dual channel) + subbands for joint stereo) / 8)` bytes, and it holds
//! `subbands * blocks` samples per channel. An mSBC frame (wideband speech, mono) starts with 0xAD 0x00 0x00, is 57 bytes
//! long and holds 120 samples.
//!
//! The reference's parser returns a negative value for a short or invalid header; here a short header is
//! [`Error::Malformed`] (the parser's "need more bytes" is the caller's business, not this function's).

use crate::malformed::{Malformed, Result};

/// The first byte of an SBC frame (`SBC_SYNCWORD`, `sbc.h`).
const SBC_SYNCWORD: u8 = 0x9C;
/// The first byte of an mSBC frame (`MSBC_SYNCWORD`, `sbc.h`); the next two bytes are zero.
const MSBC_SYNCWORD: u8 = 0xAD;
/// The sampling frequency of an mSBC frame (`sbc_parse_header`).
const MSBC_SAMPLE_RATE: u32 = 16_000;
/// The samples per channel an mSBC frame holds (`avctx->frame_size = 120`).
const MSBC_FRAME_SAMPLES: u32 = 120;
/// The length of an mSBC frame in bytes (`return 57`).
const MSBC_FRAME_LENGTH: usize = 57;
/// Channel mode values of the second byte (`SBC_MODE_*`, `sbc.h`).
const SBC_MODE_MONO: u8 = 0x00;
const SBC_MODE_DUAL_CHANNEL: u8 = 0x01;
const SBC_MODE_JOINT_STEREO: u8 = 0x03;
/// The fixed part of a frame's length: the frame's header bytes (`sbc_parse_header`, `length = 4 + ...`).
const FRAME_HEADER_BYTES: usize = 4;

/// The layout of an SBC or mSBC frame, as `sbc_parse_header` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SbcHeader {
    /// Sample rate in hertz: 16000, 32000, 44100 or 48000 (16000 for mSBC).
    pub sample_rate: u32,
    /// Channel count: 1 for mono and mSBC, 2 otherwise.
    pub channels: u32,
    /// Samples per channel in one frame: `subbands * blocks`, or 120 for mSBC (the reference's `frame_size`).
    pub frame_samples: u32,
    /// The frame's length in bytes, the header included.
    pub frame_length: usize,
    /// Whether the frame is an mSBC frame.
    pub msbc: bool,
}

/// Parses the layout of the SBC or mSBC frame that starts `data`.
///
/// # Errors
///
/// [`Error::Malformed`] when `data` holds fewer than three bytes, or the first byte is neither the SBC nor the mSBC syncword
/// (an mSBC syncword needs two zero bytes after it).
pub fn parse(data: &[u8]) -> Result<SbcHeader> {
    let &[sync, first, second, ..] = data else {
        return Err(Malformed::new(at(data.len()), "truncated SBC frame header").into());
    };
    if sync == MSBC_SYNCWORD && first == 0 && second == 0 {
        return Ok(SbcHeader {
            sample_rate: MSBC_SAMPLE_RATE,
            channels: 1,
            frame_samples: MSBC_FRAME_SAMPLES,
            frame_length: MSBC_FRAME_LENGTH,
            msbc: true,
        });
    }
    if sync != SBC_SYNCWORD {
        return Err(Malformed::new(0, "no SBC syncword").into());
    }

    let sample_rate = match (first >> 6) & 0x03 {
        0 => 16_000,
        1 => 32_000,
        2 => 44_100,
        _ => 48_000,
    };
    let blocks = (u32::from((first >> 4) & 0x03) + 1) * 4;
    let mode = (first >> 2) & 0x03;
    let subbands = (u32::from(first & 0x01) + 1) * 4;
    let bitpool = u32::from(second);
    let channels: u32 = if mode == SBC_MODE_MONO { 1 } else { 2 };
    let joint = mode == SBC_MODE_JOINT_STEREO;

    // The bit count of the audio data: blocks * bitpool, twice for dual channel, plus one scale-factor bit per subband for
    // joint stereo. Every factor is small (see the constants), but the product is checked like any count from a file.
    let copies: u32 = if mode == SBC_MODE_DUAL_CHANNEL { 2 } else { 1 };
    let bits = copies
        .checked_mul(blocks)
        .and_then(|v| v.checked_mul(bitpool))
        .and_then(|v| v.checked_add(if joint { subbands } else { 0 }))
        .ok_or_else(|| Malformed::new(1, "SBC bit count does not fit"))?;
    let frame_length = FRAME_HEADER_BYTES
        + usize::try_from(subbands * channels / 2 + bits.div_ceil(8))
            .map_err(|_| Malformed::new(1, "SBC frame length does not fit"))?;

    Ok(SbcHeader {
        sample_rate,
        channels,
        frame_samples: subbands * blocks,
        frame_length,
        msbc: false,
    })
}

fn at(offset: usize) -> u64 {
    u64::try_from(offset).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::malformed::Error;

    #[test]
    fn mono_16000_frame_is_128_bytes_of_128_samples() {
        // The reference encoder's first frame, 0x9c 0x31 0x3c (`sbc_mono_16000.sbc`, `ffprobe` packet size 128).
        let header = parse(&[0x9C, 0x31, 0x3C]).unwrap();
        assert_eq!(header.sample_rate, 16_000);
        assert_eq!(header.channels, 1);
        assert_eq!(header.frame_samples, 128);
        assert_eq!(header.frame_length, 128);
        assert!(!header.msbc);
    }

    #[test]
    fn mono_32000_frame_is_64_bytes() {
        let header = parse(&[0x9C, 0x71, 0x1C]).unwrap();
        assert_eq!(header.sample_rate, 32_000);
        assert_eq!(header.frame_length, 64);
    }

    #[test]
    fn stereo_joint_frames_at_44100_and_48000() {
        let joint_44100 = parse(&[0x9C, 0xBD, 0x11]).unwrap();
        assert_eq!((joint_44100.sample_rate, joint_44100.channels), (44_100, 2));
        assert_eq!((joint_44100.frame_samples, joint_44100.frame_length), (128, 47));
        let joint_48000 = parse(&[0x9C, 0xFD, 0x0F]).unwrap();
        assert_eq!((joint_48000.sample_rate, joint_48000.channels), (48_000, 2));
        assert_eq!((joint_48000.frame_samples, joint_48000.frame_length), (128, 43));
    }

    #[test]
    fn dual_channel_frame_counts_both_channels_hand_built() {
        // Not from the reference encoder (it does not write dual channel here): 44.1 kHz (0x80), 16 blocks (0x30), dual
        // channel (0x04), 4 subbands (0x00), bit pool 16. Bits = 2 * 16 * 16 = 512, 64 bytes; plus 4 + (4 * 2) / 2 = 8.
        let header = parse(&[0x9C, 0xB4, 0x10]).unwrap();
        assert_eq!((header.sample_rate, header.channels), (44_100, 2));
        assert_eq!(header.frame_samples, 64);
        assert_eq!(header.frame_length, 72);
    }

    #[test]
    fn msbc_frame_is_57_bytes_of_120_samples_at_16000() {
        // The reference encoder with `-msbc 1` writes 0xAD 0x00 0x00 and 57-byte packets.
        let header = parse(&[0xAD, 0x00, 0x00]).unwrap();
        assert!(header.msbc);
        assert_eq!((header.sample_rate, header.channels), (16_000, 1));
        assert_eq!((header.frame_samples, header.frame_length), (120, 57));
    }

    #[test]
    fn an_msbc_syncword_without_two_zero_bytes_is_malformed() {
        assert!(matches!(parse(&[0xAD, 0x01, 0x00]), Err(Error::Malformed(_))));
    }

    #[test]
    fn a_wrong_syncword_is_malformed() {
        assert!(matches!(parse(&[0x9D, 0x31, 0x3C]), Err(Error::Malformed(_))));
    }

    #[test]
    fn fewer_than_three_bytes_are_malformed_not_a_panic() {
        for len in 0..3 {
            assert!(
                matches!(parse(&[0x9C, 0x31, 0x3C][..len]), Err(Error::Malformed(_))),
                "len {len}"
            );
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = parse(&data);
        }

        #[test]
        fn an_sbc_header_has_a_frame_that_holds_its_own_bytes(first in proptest::num::u8::ANY, second in proptest::num::u8::ANY) {
            let header = parse(&[SBC_SYNCWORD, first, second]).unwrap();
            assert!(matches!(header.channels, 1 | 2));
            assert!(header.frame_length > FRAME_HEADER_BYTES);
            assert!(header.frame_samples >= 16);
        }
    }
}
