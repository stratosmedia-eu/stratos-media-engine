// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Daniel Verkamp <daniel at drv.nu>
// Copyright (c) Stratos Contributors. Modified: ported the 8088flex TMV header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/tmv.c @ 1041abdc962f

//! The 8088flex TMV header: what `tmv_probe` and `tmv_read_header` (`libavformat/tmv.c`) make of a TMV file, a
//! palette video of character cells with 8-bit audio. **Not wired** into `sme probe` yet.
//!
//! The header is 12 bytes: the tag `TMAV` at 0, the sample rate (16-bit, little-endian) at 4, the audio chunk size (16-bit) at
//! 6, the compression method at 8 (zero), the character columns at 9 and rows at 10, and a feature byte at 11 (only bits 0,
//! padding, and 1, stereo, are known). The video is `tmv` with the palette format, 8 pixels per character cell in each
//! direction. Its chunk is `columns * rows * 2` bytes. The audio is `pcm_u8`, mono or stereo, at the sample rate, with a bit
//! rate of eight times it. The frame rate is the sample rate times the channels over the audio chunk size, reduced; the time
//! base is its inverse. With the padding bit, each video and audio pair is padded to a multiple of 512 bytes.
//!
//! The probe scores 100 for a 40 by 25 picture and 25 otherwise: it needs the tag, a sample rate of at least 5000, an audio
//! chunk of at least 41 bytes, a zero compression byte, and non-zero columns and rows.
//!
//! **Differences** from the reader:
//! - Only the feature bits the reader knows are accepted; any other bit is refused, as the reader refuses it (measured:
//!   "Operation not permitted" from the reference).
//! - A zero sample rate, a compression method other than zero, zero columns or rows, and a zero audio chunk size are refused
//!   (measured: the reference fails on each).
//! - The packets (video and audio chunks alternating) are not read.

use crate::malformed::Malformed;

/// The tag at 0: `TMAV`.
pub const TAG: [u8; 4] = *b"TMAV";
/// The header size; the chunks start here.
pub const HEADER_LEN: u64 = 12;
/// The lowest sample rate the probe accepts.
pub const PROBE_MIN_SAMPLE_RATE: u16 = 5000;
/// The highest frame rate the probe assumes: 120 (so the audio chunk is at least 5000 / 120 = 41 bytes).
pub const PROBE_MAX_FPS: u16 = 120;
/// The feature bit for padding.
pub const FEATURE_PADDING: u8 = 0x01;
/// The feature bit for stereo.
pub const FEATURE_STEREO: u8 = 0x02;

/// The audio stream as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TmvAudio {
    /// Channels: 2 with the stereo bit, else 1.
    pub channels: u32,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Bit rate: eight times the sample rate.
    pub bit_rate: u64,
}

/// The video stream as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TmvVideo {
    /// Width: 8 pixels per character column.
    pub width: u32,
    /// Height: 8 pixels per character row.
    pub height: u32,
    /// Frame rate numerator (the sample rate times the channels, reduced).
    pub frame_rate_num: u64,
    /// Frame rate denominator (the audio chunk size, reduced); the time base is `den / num`.
    pub frame_rate_den: u64,
    /// Bit rate: `(video chunk + padding) * num * 8 / den`.
    pub bit_rate: u64,
}

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmvHeader {
    /// The audio stream.
    pub audio: TmvAudio,
    /// The video stream (palette format).
    pub video: TmvVideo,
    /// The video chunk size: `columns * rows * 2`.
    pub video_chunk: u64,
    /// The audio chunk size.
    pub audio_chunk: u64,
    /// The padding after each audio chunk (0 without the padding bit).
    pub padding: u64,
    /// Where the chunks start: [`HEADER_LEN`].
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

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The probe score as the reader scores it (see the module docs); 0 when the tag or a field is not as the probe needs.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) != TAG {
        return 0;
    }
    let rate = le16(data, 4);
    let audio_chunk = le16(data, 6);
    let comp = read_bytes::<1>(data, 8)[0];
    let cols = read_bytes::<1>(data, 9)[0];
    let rows = read_bytes::<1>(data, 10)[0];
    let min_chunk = PROBE_MIN_SAMPLE_RATE / PROBE_MAX_FPS;
    if rate < PROBE_MIN_SAMPLE_RATE || audio_chunk < min_chunk || comp != 0 || cols == 0 || rows == 0 {
        return 0;
    }
    if cols == 40 && rows == 25 { 100 } else { 25 }
}

/// Parses the TMV header.
///
/// # Errors
///
/// [`Malformed`] when the sample rate or the audio chunk size is zero, the compression method is not zero, the columns or
/// rows are zero, the feature byte has a bit the reader does not know, or the padding would overflow the sizes.
pub fn parse(data: &[u8]) -> Result<TmvHeader, Malformed> {
    if read_bytes::<4>(data, 0) != TAG {
        return Err(Malformed::new(0, "TMV tag missing"));
    }
    let rate = u64::from(le16(data, 4));
    if rate == 0 {
        return Err(Malformed::new(4, "TMV sample rate is zero"));
    }
    let audio_chunk = u64::from(le16(data, 6));
    if audio_chunk == 0 {
        return Err(Malformed::new(6, "TMV audio chunk size is zero"));
    }
    let comp = read_bytes::<1>(data, 8)[0];
    if comp != 0 {
        return Err(Malformed::new(8, "TMV compression method not zero"));
    }
    let cols = u64::from(read_bytes::<1>(data, 9)[0]);
    let rows = u64::from(read_bytes::<1>(data, 10)[0]);
    let video_chunk = cols * rows * 2;
    if video_chunk == 0 {
        return Err(Malformed::new(9, "TMV video chunk size is zero"));
    }
    let features = read_bytes::<1>(data, 11)[0];
    if features & !(FEATURE_PADDING | FEATURE_STEREO) != 0 {
        return Err(Malformed::new(11, "TMV feature bit not known to the reader"));
    }
    let channels = if features & FEATURE_STEREO != 0 { 2u64 } else { 1 };
    let padding = if features & FEATURE_PADDING != 0 {
        ((video_chunk + audio_chunk + 511) & !511) - (video_chunk + audio_chunk)
    } else {
        0
    };
    let num0 = rate * channels;
    let g = gcd(num0, audio_chunk);
    let (num, den) = (num0 / g, audio_chunk / g);
    let bit_rate = (video_chunk + padding) * num * 8 / den;
    Ok(TmvHeader {
        audio: TmvAudio {
            channels: channels as u32,
            sample_rate: rate as u32,
            bit_rate: rate * 8,
        },
        video: TmvVideo {
            width: (cols * 8) as u32,
            height: (rows * 8) as u32,
            frame_rate_num: num,
            frame_rate_den: den,
            bit_rate,
        },
        video_chunk,
        audio_chunk,
        padding,
        data_offset: HEADER_LEN,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A TMV header with the given fields.
    fn file(rate: u16, audio_chunk: u16, comp: u8, cols: u8, rows: u8, features: u8) -> Vec<u8> {
        let mut out = TAG.to_vec();
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&audio_chunk.to_le_bytes());
        out.extend_from_slice(&[comp, cols, rows, features]);
        out.extend_from_slice(&[0x7A; 64]);
        out
    }

    #[test]
    fn mono_header_gives_the_picture_audio_and_frame_rate() {
        let header = parse(&file(8_000, 500, 0, 40, 25, 0)).expect("header");
        assert_eq!((header.video.width, header.video.height), (320, 200));
        assert_eq!((header.video.frame_rate_num, header.video.frame_rate_den), (16, 1));
        assert_eq!(header.video_chunk, 2_000);
        assert_eq!(
            header.audio,
            TmvAudio {
                channels: 1,
                sample_rate: 8_000,
                bit_rate: 64_000
            }
        );
        assert_eq!(header.padding, 0);
        assert_eq!(header.data_offset, 12);
    }

    #[test]
    fn stereo_with_padding_pads_each_pair_to_512_bytes() {
        let header = parse(&file(11_025, 368, 0, 40, 25, 0x03)).expect("header");
        assert_eq!(header.audio.channels, 2);
        assert_eq!(
            (header.video.frame_rate_num, header.video.frame_rate_den),
            (11_025, 184)
        );
        assert_eq!(header.padding, ((2_000 + 368 + 511) & !511) - (2_000 + 368));
    }

    #[test]
    fn unknown_features_compression_and_zero_fields_are_refused() {
        assert!(
            parse(&file(8_000, 500, 0, 40, 25, 0x04)).is_err(),
            "unknown feature bit"
        );
        assert!(parse(&file(8_000, 500, 1, 40, 25, 0)).is_err(), "compression one");
        assert!(parse(&file(0, 500, 0, 40, 25, 0)).is_err(), "rate zero");
        assert!(parse(&file(8_000, 0, 0, 40, 25, 0)).is_err(), "audio chunk zero");
        assert!(parse(&file(8_000, 500, 0, 0, 25, 0)).is_err(), "zero columns");
    }

    #[test]
    fn probe_scores_40_by_25_at_100_and_others_at_25() {
        assert_eq!(probe_score(&file(8_000, 500, 0, 40, 25, 0)), 100);
        assert_eq!(probe_score(&file(8_000, 500, 0, 30, 20, 0)), 25);
        assert_eq!(
            probe_score(&file(4_000, 500, 0, 40, 25, 0)),
            0,
            "sample rate under 5000"
        );
        assert_eq!(probe_score(&file(8_000, 40, 0, 40, 25, 0)), 0, "audio chunk under 41");
        assert_eq!(probe_score(&file(8_000, 500, 1, 40, 25, 0)), 0, "compression");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
