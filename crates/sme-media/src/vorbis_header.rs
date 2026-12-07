// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2005 Michael Ahlberg, Måns Rullgård
// Copyright (c) 2012 Justin Ruggles
// Copyright (c) Stratos Contributors. Modified: ported Vorbis identification metadata parsing.
// Derived from: ffmpeg/libavformat/oggparsevorbis.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/vorbis_parser.c @ 1041abdc962f

// MIT license notice from libavformat/oggparsevorbis.c:
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
// documentation files (the "Software"), to deal in the Software without restriction, including without limitation
// the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and
// to permit persons to whom the Software is furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in all copies or substantial portions
// of the Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
// BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
// IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
// IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE
// OR OTHER DEALINGS IN THE SOFTWARE.

//! Reads the metadata and framing fields from a Vorbis identification header.

use crate::malformed::Malformed;

/// Identification packet size required by the Ogg Vorbis demuxer.
const IDENTIFICATION_HEADER_BYTES: usize = 30;
const VORBIS_ID_PREFIX: &[u8; 7] = b"\x01vorbis";

/// Metadata carried by the Vorbis identification header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VorbisHeader {
    /// Number of audio channels.
    pub channels: u8,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Maximum bitrate in bits per second; -1 means unspecified.
    pub bitrate_maximum: i32,
    /// Nominal bitrate in bits per second; -1 means unspecified.
    pub bitrate_nominal: i32,
    /// Minimum bitrate in bits per second; -1 means unspecified.
    pub bitrate_minimum: i32,
    /// Smallest block size in samples.
    pub blocksize_small: u16,
    /// Largest block size in samples.
    pub blocksize_large: u16,
}

fn malformed(offset: u64, reason: &'static str) -> Malformed {
    Malformed::new(offset, reason)
}

fn read_u32_le(bytes: &[u8], offset: usize, reason: &'static str) -> Result<u32, Malformed> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| malformed(u64::try_from(offset).unwrap_or(u64::MAX), reason))?;
    let field: [u8; 4] = bytes
        .get(offset..end)
        .ok_or_else(|| malformed(u64::try_from(bytes.len()).unwrap_or(u64::MAX), reason))?
        .try_into()
        .map_err(|_| malformed(u64::try_from(offset).unwrap_or(u64::MAX), reason))?;
    Ok(u32::from_le_bytes(field))
}

/// Parse one 30-byte Vorbis identification header.
pub fn parse(bytes: &[u8]) -> Result<VorbisHeader, Malformed> {
    if bytes.len() != IDENTIFICATION_HEADER_BYTES {
        return Err(malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "invalid Vorbis identification header size",
        ));
    }
    if bytes.get(..7) != Some(VORBIS_ID_PREFIX.as_slice()) {
        return Err(malformed(0, "invalid Vorbis identification signature"));
    }
    if read_u32_le(bytes, 7, "truncated Vorbis version")? != 0 {
        return Err(malformed(7, "unsupported Vorbis version"));
    }
    let channels = bytes
        .get(11)
        .copied()
        .ok_or_else(|| malformed(11, "truncated Vorbis channel count"))?;
    let sample_rate = read_u32_le(bytes, 12, "truncated Vorbis sample rate")?;
    let bitrate_maximum = i32::from_le_bytes(read_u32_le(bytes, 16, "truncated Vorbis maximum bitrate")?.to_le_bytes());
    let bitrate_nominal = i32::from_le_bytes(read_u32_le(bytes, 20, "truncated Vorbis nominal bitrate")?.to_le_bytes());
    let bitrate_minimum = i32::from_le_bytes(read_u32_le(bytes, 24, "truncated Vorbis minimum bitrate")?.to_le_bytes());
    let blocksize = bytes
        .get(28)
        .copied()
        .ok_or_else(|| malformed(28, "truncated Vorbis block sizes"))?;
    let small_exp = blocksize & 0x0f;
    let large_exp = blocksize >> 4;
    if small_exp > large_exp || small_exp < 6 || large_exp > 13 {
        return Err(malformed(28, "invalid Vorbis block sizes"));
    }
    if bytes.get(29).copied() != Some(1) {
        return Err(malformed(29, "invalid Vorbis framing bit"));
    }

    Ok(VorbisHeader {
        channels,
        sample_rate,
        bitrate_maximum,
        bitrate_nominal,
        bitrate_minimum,
        blocksize_small: 1_u16 << small_exp,
        blocksize_large: 1_u16 << large_exp,
    })
}

#[cfg(test)]
mod tests {
    use super::{IDENTIFICATION_HEADER_BYTES, VORBIS_ID_PREFIX, VorbisHeader, parse};

    const OGG_VORBIS: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_vorbis.ogg");

    fn identification_header(bytes: &[u8]) -> &[u8] {
        let offset = bytes
            .windows(VORBIS_ID_PREFIX.len())
            .position(|window| window == VORBIS_ID_PREFIX)
            .expect("Vorbis identification packet exists");
        let end = offset
            .checked_add(IDENTIFICATION_HEADER_BYTES)
            .expect("fixture offset is bounded");
        bytes.get(offset..end).expect("complete Vorbis identification packet")
    }

    #[test]
    fn fixture_fields_match_ffprobe() {
        assert_eq!(
            parse(identification_header(OGG_VORBIS)).expect("valid fixture header"),
            VorbisHeader {
                channels: 1,
                sample_rate: 8_000,
                bitrate_maximum: 0,
                bitrate_nominal: 16_800,
                bitrate_minimum: 0,
                blocksize_small: 512,
                blocksize_large: 512,
            }
        );
    }

    #[test]
    fn truncated_and_mutated_headers_are_rejected() {
        let header = identification_header(OGG_VORBIS);
        for length in 0..IDENTIFICATION_HEADER_BYTES {
            assert_eq!(
                parse(header.get(..length).expect("valid prefix"))
                    .expect_err("short header")
                    .offset,
                u64::try_from(length).unwrap_or(u64::MAX)
            );
        }
        for (offset, value) in [(0, 2), (7, 1), (28, 0x95), (29, 0)] {
            let mut mutated = header.to_vec();
            if let Some(byte) = mutated.get_mut(offset) {
                *byte = value;
            }
            assert!(parse(&mutated).is_err());
        }
        let mut bad_signature = header.to_vec();
        if let Some(byte) = bad_signature.get_mut(3) {
            *byte = b'X';
        }
        assert!(parse(&bad_signature).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse(&bytes);
        }
    }
}
