// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Konstantin Shishkov
// Copyright (c) Stratos Contributors. Modified: ported the SIFF (Beam Software) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/siff.c @ 1041abdc962f

//! The SIFF header: what `siff_probe` and `siff_read_header` (`libavformat/siff.c`) make of a SIFF file, for the
//! stream parameters `ffprobe` shows. **Not wired** into `sme probe` yet.
//!
//! The file starts with `SIFF`, a size that is ignored, and a tag at 8: `VBV1` (video, with audio when the rate is not
//! zero) or `SOUN` (audio only).
//! - `VBV1`: a `VBHD` chunk at 12 with the size 32 (big-endian) at 16, the version 1 at 20, the width at 22, the height
//!   at 24, the frame count at 30 (not zero) and the audio rate at 34. The video is `vb` (palette 8-bit, `nb_frames` the
//!   frame count). Audio is `pcm_u8` mono at the rate, when the rate is not zero. A `BODY` tag at 52 starts the data
//!   at 60.
//! - `SOUN`: a `SHDR` chunk at 12 with the size 8 at 16, the rate at 24 (not zero) and the bit count at 26 (not used:
//!   the stream is always `pcm_u8`). A `BODY` tag at 28 starts the data at 36.
//!
//! **Differences** from the reader:
//! - A zero width or height is refused: the reference's `ffprobe` 8.1.3 opens the file but prints `get_buffer() failed`
//!   on stderr (measured); the port keeps to the files that open without a warning.
//! - The reader's packet reading (the video packets and the audio split) is not ported.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The tag at 0: `SIFF`.
pub const SIFF: [u8; 4] = *b"SIFF";
/// The tag at 8 for a video file: `VBV1`.
pub const VBV1: [u8; 4] = *b"VBV1";
/// The tag at 8 for an audio-only file: `SOUN`.
pub const SOUN: [u8; 4] = *b"SOUN";
/// The chunk tag of the video header: `VBHD`.
pub const VBHD: [u8; 4] = *b"VBHD";
/// The chunk tag of the audio header: `SHDR`.
pub const SHDR: [u8; 4] = *b"SHDR";
/// The data tag: `BODY`.
pub const BODY: [u8; 4] = *b"BODY";

/// The video stream parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiffVideo {
    /// Width in pixels (not zero).
    pub width: u32,
    /// Height in pixels (not zero).
    pub height: u32,
    /// The frame count (`nb_frames` and the stream duration, not zero).
    pub frames: u32,
}

/// The audio stream parameters: always `pcm_u8`, mono.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiffAudio {
    /// Sample rate in Hz (not zero).
    pub sample_rate: u32,
}

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiffHeader {
    /// The video stream, for a `VBV1` file.
    pub video: Option<SiffVideo>,
    /// The audio stream: for `SOUN` always, for `VBV1` when the rate is not zero.
    pub audio: Option<SiffAudio>,
    /// Where the data starts: 60 for `VBV1`, 36 for `SOUN`.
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

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when `SIFF` is at 0 and `VBV1` or `SOUN` at 8; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let tag = read_bytes::<4>(data, 8);
    if read_bytes::<4>(data, 0) == SIFF && (tag == VBV1 || tag == SOUN) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the SIFF header.
///
/// # Errors
///
/// [`Malformed`] when a tag or chunk size is wrong, the version is not 1, the frame count of a `VBV1` file is zero, the
/// width or height is zero, the rate of a `SOUN` file is zero, or the `BODY` chunk is missing.
pub fn parse(data: &[u8]) -> Result<SiffHeader, Malformed> {
    if read_bytes::<4>(data, 0) != SIFF {
        return Err(Malformed::new(0, "SIFF tag missing"));
    }
    let tag = read_bytes::<4>(data, 8);
    if tag == VBV1 {
        parse_vbv1(data)
    } else if tag == SOUN {
        parse_soun(data)
    } else {
        Err(Malformed::new(8, "SIFF tag is neither VBV1 nor SOUN"))
    }
}

fn parse_vbv1(data: &[u8]) -> Result<SiffHeader, Malformed> {
    if read_bytes::<4>(data, 12) != VBHD {
        return Err(Malformed::new(12, "SIFF VBHD chunk missing"));
    }
    if be32(data, 16) != 32 {
        return Err(Malformed::new(16, "SIFF VBHD chunk size is not 32"));
    }
    if le16(data, 20) != 1 {
        return Err(Malformed::new(20, "SIFF header version is not 1"));
    }
    let width = u32::from(le16(data, 22));
    let height = u32::from(le16(data, 24));
    if width == 0 || height == 0 {
        return Err(Malformed::new(22, "SIFF width or height is zero"));
    }
    let frames = u32::from(le16(data, 30));
    if frames == 0 {
        return Err(Malformed::new(30, "SIFF file has no frames"));
    }
    let rate = u32::from(le16(data, 34));
    if read_bytes::<4>(data, 52) != BODY {
        return Err(Malformed::new(52, "SIFF BODY chunk missing"));
    }
    Ok(SiffHeader {
        video: Some(SiffVideo { width, height, frames }),
        audio: (rate != 0).then_some(SiffAudio { sample_rate: rate }),
        data_offset: 60,
    })
}

fn parse_soun(data: &[u8]) -> Result<SiffHeader, Malformed> {
    if read_bytes::<4>(data, 12) != SHDR {
        return Err(Malformed::new(12, "SIFF SHDR chunk missing"));
    }
    if be32(data, 16) != 8 {
        return Err(Malformed::new(16, "SIFF SHDR chunk size is not 8"));
    }
    let rate = u32::from(le16(data, 24));
    if rate == 0 {
        return Err(Malformed::new(24, "SIFF audio rate is zero"));
    }
    if read_bytes::<4>(data, 28) != BODY {
        return Err(Malformed::new(28, "SIFF BODY chunk missing"));
    }
    Ok(SiffHeader {
        video: None,
        audio: Some(SiffAudio { sample_rate: rate }),
        data_offset: 36,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A VBV1 header with the given width, height, frames and audio rate.
    fn vbv1(width: u16, height: u16, frames: u16, rate: u16) -> Vec<u8> {
        let mut out = vec![0x2Au8; 0x100];
        out[0..4].copy_from_slice(&SIFF);
        out[8..12].copy_from_slice(&VBV1);
        out[12..16].copy_from_slice(&VBHD);
        out[16..20].copy_from_slice(&32u32.to_be_bytes());
        out[20..22].copy_from_slice(&1u16.to_le_bytes());
        out[22..24].copy_from_slice(&width.to_le_bytes());
        out[24..26].copy_from_slice(&height.to_le_bytes());
        out[30..32].copy_from_slice(&frames.to_le_bytes());
        out[32..34].copy_from_slice(&8u16.to_le_bytes());
        out[34..36].copy_from_slice(&rate.to_le_bytes());
        out[52..56].copy_from_slice(&BODY);
        out
    }

    /// A SOUN header with the given rate.
    fn soun(rate: u16) -> Vec<u8> {
        let mut out = vec![0x80u8; 0x100];
        out[0..4].copy_from_slice(&SIFF);
        out[8..12].copy_from_slice(&SOUN);
        out[12..16].copy_from_slice(&SHDR);
        out[16..20].copy_from_slice(&8u32.to_be_bytes());
        out[24..26].copy_from_slice(&rate.to_le_bytes());
        out[26..28].copy_from_slice(&16u16.to_le_bytes());
        out[28..32].copy_from_slice(&BODY);
        out
    }

    #[test]
    fn video_file_with_audio_reads_both_streams() {
        let header = parse(&vbv1(320, 200, 10, 22_050)).expect("header");
        assert_eq!(
            header.video,
            Some(SiffVideo {
                width: 320,
                height: 200,
                frames: 10
            })
        );
        assert_eq!(header.audio, Some(SiffAudio { sample_rate: 22_050 }));
        assert_eq!(header.data_offset, 60);
    }

    #[test]
    fn video_file_with_rate_zero_has_no_audio() {
        let header = parse(&vbv1(160, 120, 25, 0)).expect("header");
        assert_eq!(header.audio, None);
    }

    #[test]
    fn audio_only_file_reads_its_rate() {
        let header = parse(&soun(22_050)).expect("header");
        assert_eq!(header.video, None);
        assert_eq!(header.audio, Some(SiffAudio { sample_rate: 22_050 }));
        assert_eq!(header.data_offset, 36);
    }

    #[test]
    fn probe_needs_the_siff_tag_and_a_known_kind() {
        assert_eq!(probe_score(&vbv1(320, 200, 10, 22_050)), PROBE_SCORE);
        assert_eq!(probe_score(&soun(22_050)), PROBE_SCORE);
        let mut other = vbv1(320, 200, 10, 22_050);
        other[8..12].copy_from_slice(b"JUNK");
        assert_eq!(probe_score(&other), 0, "neither VBV1 nor SOUN");
        let mut no_siff = soun(22_050);
        no_siff[0] = b'X';
        assert_eq!(probe_score(&no_siff), 0, "SIFF missing");
    }

    #[test]
    fn refusals_follow_the_reader_and_the_reference() {
        assert!(parse(&vbv1(320, 200, 0, 22_050)).is_err(), "zero frames");
        assert!(parse(&vbv1(0, 200, 10, 22_050)).is_err(), "zero width");
        assert!(parse(&vbv1(320, 0, 10, 22_050)).is_err(), "zero height");
        assert!(parse(&soun(0)).is_err(), "SOUN rate zero");
        let mut version = vbv1(320, 200, 10, 22_050);
        version[20] = 2;
        assert!(parse(&version).is_err(), "version 2");
        let mut no_body = vbv1(320, 200, 10, 22_050);
        no_body[52] = b'J';
        assert!(parse(&no_body).is_err(), "BODY missing");
    }

    #[test]
    fn a_cut_file_is_refused() {
        let bytes = vbv1(320, 200, 10, 22_050);
        assert!(parse(&bytes[..30]).is_err(), "cut before the frame count");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
