// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2008 Gregory Montoir (cyx@users.sourceforge.net)
// Copyright (c) Stratos Contributors. Modified: ported the Motion Pixels MVI header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/mvi.c @ 1041abdc962f

//! The Motion Pixels MVI header: what `read_header` (`libavformat/mvi.c`) makes of an MVI file, a motionpixels video
//! stream with an 8-bit mono audio stream. **Not wired** into `sme probe` yet; the file has no probe (`.mvi` extension only).
//!
//! The header is 30 bytes, little-endian. The version is the byte at 0 and must be 7. Two extradata bytes follow (1 and 2).
//! The frame count is the 32-bit value at 3 and the milliseconds per frame the one at 7. The width and height are 16-bit at
//! 11 and 13, the audio rate is 16-bit at 16, the audio data size is 32-bit at 18 (positive as a C `int`), and the player
//! version is 32-bit at 23 (at most 213). The frames start at 30.
//!
//! The video time base is the milliseconds per frame over 1000000, reduced; the average frame rate is its inverse. The audio
//! is `pcm_u8`, mono, at the audio rate, with a bit rate of eight times the rate. The audio frame size (the data size over the
//! frame count, in 1/1024 units) must exceed 512, as the reader requires.
//!
//! **Differences** from the reader:
//! - A zero milliseconds-per-frame or a zero audio rate is refused (no usable time base; not measured against the reference).
//! - The packets (their size field is 16 bits when the picture is under 65536 pixels, else 24) are not read.

use crate::malformed::Malformed;

/// The version the reader accepts.
pub const VERSION: u8 = 7;
/// The highest player version the reader accepts.
pub const MAX_PLAYER_VERSION: u32 = 213;
/// The header size; the frames start here.
pub const HEADER_LEN: u64 = 30;
/// The fractional bits of the audio frame size.
pub const FRAC_BITS: u32 = 10;

/// The video stream as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MviVideo {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Time base numerator (the milliseconds per frame, reduced with 1000000).
    pub time_base_num: u32,
    /// Time base denominator.
    pub time_base_den: u32,
    /// The two extradata bytes at 1 and 2.
    pub extradata: [u8; 2],
    /// Whether the packet size field is 16 bits (the picture is under 65536 pixels); else 24 bits.
    pub size_field_16_bit: bool,
}

/// The audio stream as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MviAudio {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Bit rate: eight times the sample rate.
    pub bit_rate: u64,
}

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MviHeader {
    /// The audio stream (`pcm_u8`, mono).
    pub audio: MviAudio,
    /// The video stream (`motionpixels`).
    pub video: MviVideo,
    /// The frame count.
    pub frames: u32,
    /// Where the frames start: [`HEADER_LEN`].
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

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Parses the MVI header.
///
/// # Errors
///
/// [`Malformed`] when the frame count is zero, the audio data size is not positive as a C `int`, the version is not 7, the
/// player version is above 213, the audio frame size is 512 or less, or the milliseconds per frame or the audio rate is
/// zero.
pub fn parse(data: &[u8]) -> Result<MviHeader, Malformed> {
    let version = read_bytes::<1>(data, 0)[0];
    let extradata = [read_bytes::<1>(data, 1)[0], read_bytes::<1>(data, 2)[0]];
    let frames = le32(data, 3);
    let msecs = le32(data, 7);
    let width = u32::from(le16(data, 11));
    let height = u32::from(le16(data, 13));
    let sample_rate = u32::from(le16(data, 16));
    let audio_size = le32(data, 18);
    let player = le32(data, 23);
    if frames == 0 {
        return Err(Malformed::new(3, "MVI frame count is zero"));
    }
    if !i32::try_from(audio_size).is_ok_and(|size| size > 0) {
        return Err(Malformed::new(18, "MVI audio data size not positive"));
    }
    if version != VERSION {
        return Err(Malformed::new(0, "MVI version is not 7"));
    }
    if player > MAX_PLAYER_VERSION {
        return Err(Malformed::new(23, "MVI player version above 213"));
    }
    let audio_frame_size = (u64::from(audio_size) << FRAC_BITS) / u64::from(frames);
    if audio_frame_size <= 1 << (FRAC_BITS - 1) {
        return Err(Malformed::new(18, "MVI audio frame size too small"));
    }
    if msecs == 0 {
        return Err(Malformed::new(7, "MVI milliseconds per frame is zero"));
    }
    if sample_rate == 0 {
        return Err(Malformed::new(16, "MVI audio rate is zero"));
    }
    let g = gcd(msecs, 1_000_000);
    Ok(MviHeader {
        audio: MviAudio {
            sample_rate,
            bit_rate: u64::from(sample_rate) * 8,
        },
        video: MviVideo {
            width,
            height,
            time_base_num: msecs / g,
            time_base_den: 1_000_000 / g,
            extradata,
            size_field_16_bit: width * height < 65_536,
        },
        frames,
        data_offset: HEADER_LEN,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MVI header of 30 bytes with the given fields.
    fn file(version: u8, frames: u32, msecs: u32, size: (u16, u16), rate: u16, audio: u32, player: u32) -> Vec<u8> {
        let mut out = vec![0u8; 30];
        out[0] = version;
        out[1] = 0x10;
        out[2] = 0x20;
        out[3..7].copy_from_slice(&frames.to_le_bytes());
        out[7..11].copy_from_slice(&msecs.to_le_bytes());
        out[11..13].copy_from_slice(&size.0.to_le_bytes());
        out[13..15].copy_from_slice(&size.1.to_le_bytes());
        out[16..18].copy_from_slice(&rate.to_le_bytes());
        out[18..22].copy_from_slice(&audio.to_le_bytes());
        out[23..27].copy_from_slice(&player.to_le_bytes());
        out
    }

    #[test]
    fn video_and_audio_fields_follow_the_reader() {
        let header = parse(&file(7, 100, 40, (320, 200), 22_050, 4_000, 100)).expect("header");
        assert_eq!((header.video.width, header.video.height), (320, 200));
        assert_eq!((header.video.time_base_num, header.video.time_base_den), (1, 25_000));
        assert_eq!(header.video.extradata, [0x10, 0x20]);
        assert!(header.video.size_field_16_bit);
        assert_eq!(
            header.audio,
            MviAudio {
                sample_rate: 22_050,
                bit_rate: 22_050 * 8
            }
        );
        assert_eq!(header.data_offset, 30);
    }

    #[test]
    fn a_wide_picture_uses_the_24_bit_size_field_and_33_ms_stays_unreduced() {
        let header = parse(&file(7, 50, 33, (640, 480), 11_025, 2_000, 100)).expect("header");
        assert!(!header.video.size_field_16_bit);
        assert_eq!(
            (header.video.time_base_num, header.video.time_base_den),
            (33, 1_000_000)
        );
    }

    #[test]
    fn each_refusal_follows_the_reader() {
        assert!(
            parse(&file(7, 0, 40, (320, 200), 22_050, 4_000, 100)).is_err(),
            "zero frames"
        );
        assert!(
            parse(&file(6, 100, 40, (320, 200), 22_050, 4_000, 100)).is_err(),
            "version six"
        );
        assert!(
            parse(&file(7, 100, 40, (320, 200), 22_050, 4_000, 214)).is_err(),
            "player 214"
        );
        assert!(
            parse(&file(7, 100, 40, (320, 200), 22_050, 20, 100)).is_err(),
            "audio frame size too small"
        );
        assert!(
            parse(&file(7, 100, 40, (320, 200), 22_050, 0x8000_0000, 100)).is_err(),
            "audio size negative"
        );
    }

    #[test]
    fn a_zero_rate_or_zero_milliseconds_is_refused() {
        assert!(parse(&file(7, 100, 0, (320, 200), 22_050, 4_000, 100)).is_err());
        assert!(parse(&file(7, 100, 40, (320, 200), 0, 4_000, 100)).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
