// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005 David Hammerton
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: ported ALAC cookie field parsing and decoder checks.
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/alac.c @ 1041abdc962f

//! Reads the ALAC magic cookie carried by QuickTime/MP4 audio entries.

use crate::malformed::Malformed;

/// Size of the cookie without the 12-byte QuickTime atom header.
const CONFIG_BYTES: usize = 24;
/// Size of the full `alac` QuickTime atom used as decoder extradata.
const ATOM_BYTES: usize = 36;
/// FFmpeg's ALAC decoder rejects frame lengths above this bound.
const MAX_FRAME_LENGTH: u32 = 4096 * 4096;
/// The decoder's channel layout table contains eight entries.
const MAX_CHANNELS: u8 = 8;

/// ALAC stream configuration fields from the 24-byte payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlacConfig {
    /// Maximum samples per encoded frame.
    pub frame_length: u32,
    /// Encoded sample depth in bits.
    pub bit_depth: u8,
    /// Number of channels declared by the cookie (zero may use a container layout).
    pub channels: u8,
    /// Maximum coded frame size in bytes; zero means unknown.
    pub max_frame_bytes: u32,
    /// Average encoded bitrate in bits per second; zero means unknown.
    pub average_bit_rate: u32,
    /// Sampling rate in hertz.
    pub sample_rate: u32,
}

fn malformed(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}

fn be_u32(bytes: &[u8], offset: usize) -> Result<u32, Malformed> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| malformed(offset, "ALAC field offset overflow"))?;
    let field = bytes
        .get(offset..end)
        .ok_or_else(|| malformed(bytes.len(), "truncated ALAC cookie"))?;
    let array: [u8; 4] = field
        .try_into()
        .map_err(|_| malformed(offset, "truncated ALAC cookie"))?;
    Ok(u32::from_be_bytes(array))
}

/// Parse either a bare 24-byte ALAC configuration or its 36-byte `alac` atom.
///
/// The decoder accepts sample depths 16, 20, 24 and 32, and frame lengths in
/// `1..=4096*4096`. A zero channel count is retained because FFmpeg can fill it
/// from the enclosing codec context's channel layout.
pub fn parse(bytes: &[u8]) -> Result<AlacConfig, Malformed> {
    let start = match bytes.len() {
        CONFIG_BYTES => 0,
        ATOM_BYTES => {
            if be_u32(bytes, 0)? != ATOM_BYTES as u32 {
                return Err(malformed(0, "invalid ALAC atom size"));
            }
            if bytes.get(4..8) != Some(b"alac") {
                return Err(malformed(4, "invalid ALAC atom tag"));
            }
            12
        }
        _ => return Err(malformed(bytes.len(), "ALAC cookie must be 24 or 36 bytes")),
    };

    let frame_length = be_u32(bytes, start)?;
    if frame_length == 0 || frame_length > MAX_FRAME_LENGTH {
        return Err(malformed(start, "invalid ALAC frame length"));
    }
    let bit_depth_offset = start
        .checked_add(5)
        .ok_or_else(|| malformed(start, "ALAC field offset overflow"))?;
    let bit_depth = bytes
        .get(bit_depth_offset)
        .copied()
        .ok_or_else(|| malformed(bytes.len(), "truncated ALAC cookie"))?;
    if !matches!(bit_depth, 16 | 20 | 24 | 32) {
        return Err(malformed(bit_depth_offset, "unsupported ALAC sample depth"));
    }
    let channels_offset = start
        .checked_add(9)
        .ok_or_else(|| malformed(start, "ALAC field offset overflow"))?;
    let channels = bytes
        .get(channels_offset)
        .copied()
        .ok_or_else(|| malformed(bytes.len(), "truncated ALAC cookie"))?;
    if channels > MAX_CHANNELS {
        return Err(malformed(channels_offset, "unsupported ALAC channel count"));
    }
    let max_frame_bytes = be_u32(bytes, start + 12)?;
    let average_bit_rate = be_u32(bytes, start + 16)?;
    let sample_rate = be_u32(bytes, start + 20)?;
    Ok(AlacConfig {
        frame_length,
        bit_depth,
        channels,
        max_frame_bytes,
        average_bit_rate,
        sample_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(depth: u8, channels: u8) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(ATOM_BYTES);
        bytes.extend_from_slice(&36_u32.to_be_bytes());
        bytes.extend_from_slice(b"alac");
        bytes.extend_from_slice(&0_u32.to_be_bytes());
        bytes.extend_from_slice(&4096_u32.to_be_bytes());
        bytes.extend_from_slice(&[0, depth, 40, 10, 14, channels]);
        bytes.extend_from_slice(&255_u16.to_be_bytes());
        bytes.extend_from_slice(&8192_u32.to_be_bytes());
        bytes.extend_from_slice(&256_000_u32.to_be_bytes());
        bytes.extend_from_slice(&48_000_u32.to_be_bytes());
        bytes
    }

    #[test]
    fn parses_full_atom_and_bare_configuration() {
        let full = cookie(24, 2);
        let parsed = parse(&full).expect("valid atom");
        assert_eq!(parsed.frame_length, 4096);
        assert_eq!(parsed.bit_depth, 24);
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.max_frame_bytes, 8192);
        assert_eq!(parsed.average_bit_rate, 256_000);
        assert_eq!(parsed.sample_rate, 48_000);
        assert_eq!(parse(&full[12..]).expect("bare payload"), parsed);
    }

    #[test]
    fn parses_cookie_from_generated_alac_m4a() {
        // `ffmpeg 6.1.1 -f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.1 -c:a alac`;
        // the cookie is ffprobe's `extradata` for the generated 2,766-byte M4A.
        let cookie = [
            0, 0, 0, 36, b'a', b'l', b'a', b'c', 0, 0, 0, 0, 0, 0, 16, 0, 0, 16, 40, 10, 14, 1, 0, 0, 0, 0, 32, 4, 0,
            11, 184, 0, 0, 0, 187, 128,
        ];
        let parsed = parse(&cookie).expect("generated M4A cookie");
        assert_eq!(parsed.frame_length, 4096);
        assert_eq!(parsed.bit_depth, 16);
        assert_eq!(parsed.channels, 1);
        assert_eq!(parsed.max_frame_bytes, 8196);
        assert_eq!(parsed.average_bit_rate, 768_000);
        assert_eq!(parsed.sample_rate, 48_000);
    }

    #[test]
    fn rejects_decoder_invalid_fields_and_bad_atom() {
        for depth in [0, 8, 17, 31, 33] {
            assert!(parse(&cookie(depth, 2)).is_err());
        }
        assert!(parse(&cookie(16, 9)).is_err());
        let mut bad_length = cookie(16, 2);
        bad_length[15..19].copy_from_slice(&0_u32.to_be_bytes());
        assert!(parse(&bad_length).is_err());
        let mut bad_tag = cookie(16, 2);
        bad_tag[4] = b'x';
        assert!(parse(&bad_tag).is_err());
    }

    #[test]
    fn rejects_truncated_and_wrong_sized_inputs() {
        let full = cookie(16, 2);
        for length in 0..full.len() {
            assert!(parse(&full[..length]).is_err());
        }
        let mut extra = full;
        extra.push(0);
        assert!(parse(&extra).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse(&bytes);
        }
    }
}
