// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2013 Ronald S. Bultje <rsbultje gmail com>
// Copyright (C) 2013 Clément Bœsch <u pkh me>
// Copyright (c) Stratos Contributors. Modified: the key-frame header fields the probe needs, ported to Rust, 2026-10-26.
// Derived from: ffmpeg/libavcodec/vp9.c @ 1041abdc962f

//! The start of a VP9 key frame's uncompressed header (`decode_frame_header` up to the frame size, with
//! `read_colorspace_details`): what FFmpeg's decoder sets as profile, bit depth, colour space, range and subsampling.

use crate::malformed::{Error, Malformed, Result};

/// `VP9_SYNCCODE`.
const SYNC_CODE: u32 = 0x49_83_42;
/// The longest key-frame header part read here: 2 + 3 + 3 + 24 + 1 + 3 + 1 + 3 + 32 bits fit in 10 bytes.
pub const HEADER_BYTES: usize = 10;

/// `AVColorSpace` numbers of `read_colorspace_details`'s table, by the 3-bit `color_space` field; 3 is
/// `AVCOL_SPC_RESERVED` and 0 `AVCOL_SPC_RGB`.
const COLOR_SPACES: [u8; 8] = [2, 5, 1, 6, 7, 9, 3, 0];

/// What a VP9 key frame's header states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vp9KeyFrame {
    /// Profile 0–3.
    pub profile: u8,
    /// 8, 10 or 12.
    pub bit_depth: u8,
    /// `AVColorSpace` number (2 unspecified, 0 RGB, 3 reserved).
    pub color_space: u8,
    /// `color_range` is full (`AVCOL_RANGE_JPEG`).
    pub full_range: bool,
    /// Horizontal chroma subsampling.
    pub subsampling_x: bool,
    /// Vertical chroma subsampling.
    pub subsampling_y: bool,
    /// Coded width.
    pub width: u32,
    /// Coded height.
    pub height: u32,
}

/// Reads the header of a frame that starts at `bytes[0]` (the first frame of a sample or superframe). A frame that is
/// not a key frame, a shown existing frame or anything FFmpeg refuses is an error.
pub fn parse_key_frame(bytes: &[u8]) -> Result<Vp9KeyFrame> {
    let mut bits = Bits { bytes, bit: 0 };
    if bits.read(2)? != 2 {
        return Err(malformed(0, "VP9 frame marker"));
    }
    let mut profile = bits.read(1)? | (bits.read(1)? << 1);
    if profile == 3 {
        profile += bits.read(1)?;
    }
    if profile > 3 {
        return Err(malformed(0, "VP9 profile not supported"));
    }
    if bits.read(1)? != 0 {
        return Err(malformed(0, "VP9 shown existing frame"));
    }
    if bits.read(1)? != 0 {
        return Err(malformed(0, "VP9 frame is not a key frame"));
    }
    bits.read(2)?; // show_frame, error_resilient_mode
    if bits.read(24)? != SYNC_CODE {
        return Err(malformed(bits.offset(), "VP9 sync code"));
    }
    // read_colorspace_details
    let depth_index = if profile <= 1 { 0 } else { 1 + bits.read(1)? };
    let space_index = usize::try_from(bits.read(3)?).map_err(|_| malformed(bits.offset(), "VP9 colour space"))?;
    let color_space = COLOR_SPACES
        .get(space_index)
        .copied()
        .ok_or_else(|| malformed(bits.offset(), "VP9 colour space"))?;
    let (full_range, subsampling_x, subsampling_y) = if color_space == 0 {
        if profile & 1 == 0 || bits.read(1)? != 0 {
            return Err(malformed(bits.offset(), "VP9 RGB in this profile or reserved bit"));
        }
        (true, false, false)
    } else {
        let full_range = bits.read(1)? != 0;
        if profile & 1 == 1 {
            let x = bits.read(1)? != 0;
            let y = bits.read(1)? != 0;
            if (x && y) || bits.read(1)? != 0 {
                return Err(malformed(bits.offset(), "VP9 4:2:0 in this profile or reserved bit"));
            }
            (full_range, x, y)
        } else {
            (full_range, true, true)
        }
    };
    let width = bits.read(16)? + 1;
    let height = bits.read(16)? + 1;
    let bit_depth = u8::try_from(8 + depth_index * 2).map_err(|_| malformed(0, "VP9 bit depth"))?;
    Ok(Vp9KeyFrame {
        profile: u8::try_from(profile).map_err(|_| malformed(0, "VP9 profile"))?,
        bit_depth,
        color_space,
        full_range,
        subsampling_x,
        subsampling_y,
        width,
        height,
    })
}

struct Bits<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl Bits<'_> {
    /// Up to 24 bits, most significant first.
    fn read(&mut self, count: usize) -> Result<u32> {
        let mut value = 0u32;
        for _ in 0..count.min(24) {
            let byte = self
                .bytes
                .get(self.bit / 8)
                .copied()
                .ok_or_else(|| malformed(self.offset(), "truncated VP9 frame header"))?;
            value = (value << 1) | u32::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        Ok(value)
    }

    fn offset(&self) -> usize {
        self.bit / 8
    }
}

fn malformed(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first sample of `vp9/vp9_profile0_8bit_420.mp4` (a 64x36 key frame, colour space unknown, limited range).
    fn fixture_first_frame() -> Vec<u8> {
        let file = include_bytes!("../tests/fixtures/vp9/vp9_profile0_8bit_420.mp4");
        let mdat = file.windows(4).position(|w| w == b"mdat").unwrap_or(0);
        file.get(mdat + 4..mdat + 4 + HEADER_BYTES).unwrap_or_default().to_vec()
    }

    #[test]
    fn fixture_key_frame_matches_ffprobe() {
        let frame = parse_key_frame(&fixture_first_frame()).expect("key frame");
        assert_eq!(
            (frame.profile, frame.bit_depth, frame.width, frame.height),
            (0, 8, 64, 36)
        );
        assert_eq!((frame.color_space, frame.full_range), (2, false));
        assert!(frame.subsampling_x && frame.subsampling_y);
    }

    #[test]
    fn colour_space_range_and_depth_are_read() {
        // Marker 10, profile 2 (bits 0, 1), not existing, key frame, shown, not error resilient, sync code,
        // 10-bit (0), BT.2020 (5), full range, 320x180.
        let mut bits = String::from("10");
        bits += "01"; // profile low bit 0, high bit 1
        bits += "0"; // show_existing_frame
        bits += "0"; // frame_type key
        bits += "10"; // show_frame, error_resilient_mode
        bits += &format!("{SYNC_CODE:024b}");
        bits += "0"; // twelve-bit flag: 10 bit
        bits += "101"; // BT.2020
        bits += "1"; // full range
        bits += &format!("{:016b}{:016b}", 319, 179);
        while bits.len() % 8 != 0 {
            bits.push('0');
        }
        let bytes: Vec<u8> = bits
            .as_bytes()
            .chunks(8)
            .map(|c| c.iter().fold(0u8, |b, &d| (b << 1) | u8::from(d == b'1')))
            .collect();
        let frame = parse_key_frame(&bytes).expect("key frame");
        assert_eq!(
            (frame.profile, frame.bit_depth, frame.color_space, frame.full_range),
            (2, 10, 9, true)
        );
        assert_eq!((frame.width, frame.height), (320, 180));
        assert!(parse_key_frame(bytes.get(..5).unwrap_or_default()).is_err());
    }

    #[test]
    fn inter_frames_and_bad_markers_are_refused() {
        assert!(parse_key_frame(&[0b1000_0100, 0, 0, 0]).is_err()); // not a key frame
        assert!(parse_key_frame(&[0b0000_0000, 0, 0, 0]).is_err()); // frame marker
        assert!(parse_key_frame(&[]).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..32)) {
            let _ = parse_key_frame(&bytes);
        }
    }
}
