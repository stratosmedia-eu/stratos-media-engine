// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2005 Michael Ahlberg, Måns Rullgård
// Copyright (c) Stratos Contributors. Modified: ported Ogg page header and lacing parsing.
// Derived from: ffmpeg/libavformat/oggdec.c @ 1041abdc962f

// MIT license notice from oggdec.c:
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

//! Parses one Ogg page's fixed header, lacing table, and bounded body slice.

use crate::malformed::Malformed;

const FIXED_HEADER_BYTES: usize = 27;
/// Ogg stores the lacing-segment count in one byte.
const MAX_OGG_SEGMENTS: usize = 255;
/// Each of the at most 255 lacing values can represent at most 255 body bytes.
const MAX_OGG_BODY_BYTES: usize = 65_025;
/// The largest Ogg page: fixed header, full lacing table, and maximum body.
const MAX_OGG_PAGE_BYTES: usize = FIXED_HEADER_BYTES + MAX_OGG_SEGMENTS + MAX_OGG_BODY_BYTES;

/// One parsed Ogg page, with its borrowed body and copied lacing table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggPage<'a> {
    /// Header flags: continuation bit 0, beginning-of-stream bit 1, end-of-stream bit 2.
    pub header_type: u8,
    /// Granule position; `u64::MAX` means no completed packet on this page.
    pub granule_position: u64,
    /// Logical stream serial number.
    pub serial_number: u32,
    /// Page sequence number within the logical stream.
    pub sequence_number: u32,
    /// Stored Ogg CRC checksum; this parser reports but does not verify it.
    pub checksum: u32,
    /// Lacing values; a value below 255 terminates a packet.
    pub segments: Vec<u8>,
    /// Page body, whose length is the sum of `segments`.
    pub body: &'a [u8],
    /// Total bytes consumed by this page, including its header and body.
    pub page_len: usize,
}

fn malformed(offset: u64, reason: &'static str) -> Malformed {
    Malformed::new(offset, reason)
}

fn field<const N: usize>(bytes: &[u8], offset: usize, reason: &'static str) -> Result<[u8; N], Malformed> {
    let end = offset
        .checked_add(N)
        .ok_or_else(|| malformed(u64::try_from(offset).unwrap_or(u64::MAX), reason))?;
    bytes
        .get(offset..end)
        .ok_or_else(|| malformed(u64::try_from(bytes.len()).unwrap_or(u64::MAX), reason))?
        .try_into()
        .map_err(|_| malformed(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

/// Whether the checksum stored in `page` (the bytes of exactly one page, as [`parse_page`] consumed them) is the one its
/// content gives, with the checksum field read as zero. FFmpeg drops a page that fails this (`ogg_read_page`).
pub fn checksum_ok(page: &[u8]) -> bool {
    let Some(stored) = page.get(22..26).and_then(|b| <[u8; 4]>::try_from(b).ok()) else {
        return false;
    };
    // CRC-32 with the polynomial 0x04C11DB7, most significant bit first, no reflection and no final inversion
    // (`ff_crc04C11DB7_update`).
    let mut crc = 0u32;
    for (index, &byte) in page.iter().enumerate() {
        let byte = if (22..26).contains(&index) { 0 } else { byte };
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc == u32::from_le_bytes(stored)
}

/// Parse one Ogg page from the start of `bytes`, leaving any following page unconsumed.
pub fn parse_page(bytes: &[u8]) -> Result<OggPage<'_>, Malformed> {
    if bytes.get(..4) != Some(b"OggS".as_slice()) {
        return Err(malformed(0, "invalid Ogg capture pattern"));
    }
    let version = bytes
        .get(4)
        .copied()
        .ok_or_else(|| malformed(u64::try_from(bytes.len()).unwrap_or(u64::MAX), "truncated Ogg version"))?;
    if version != 0 {
        return Err(malformed(4, "unsupported Ogg bitstream version"));
    }
    let header_type = bytes.get(5).copied().ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated Ogg header flags",
        )
    })?;
    if header_type & !0x07 != 0 {
        return Err(malformed(5, "reserved Ogg header flags are set"));
    }
    let granule_position = u64::from_le_bytes(field::<8>(bytes, 6, "truncated Ogg granule position")?);
    let serial_number = u32::from_le_bytes(field::<4>(bytes, 14, "truncated Ogg serial number")?);
    let sequence_number = u32::from_le_bytes(field::<4>(bytes, 18, "truncated Ogg sequence number")?);
    let checksum = u32::from_le_bytes(field::<4>(bytes, 22, "truncated Ogg checksum")?);
    let segment_count = usize::from(bytes.get(26).copied().ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated Ogg segment count",
        )
    })?);
    let segment_end = FIXED_HEADER_BYTES
        .checked_add(segment_count)
        .ok_or_else(|| malformed(26, "Ogg segment table size overflow"))?;
    let segments = bytes
        .get(FIXED_HEADER_BYTES..segment_end)
        .ok_or_else(|| {
            malformed(
                u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                "truncated Ogg segment table",
            )
        })?
        .to_vec();
    let body_len = segments.iter().try_fold(0_usize, |size, segment| {
        size.checked_add(usize::from(*segment))
            .ok_or_else(|| malformed(26, "Ogg page body size overflow"))
    })?;
    if body_len > MAX_OGG_BODY_BYTES {
        return Err(malformed(26, "Ogg page body exceeds the format limit"));
    }
    let page_len = segment_end
        .checked_add(body_len)
        .ok_or_else(|| malformed(26, "Ogg page size overflow"))?;
    if page_len > MAX_OGG_PAGE_BYTES {
        return Err(malformed(26, "Ogg page exceeds the format limit"));
    }
    let body = bytes.get(segment_end..page_len).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated Ogg page body",
        )
    })?;

    Ok(OggPage {
        header_type,
        granule_position,
        serial_number,
        sequence_number,
        checksum,
        segments,
        body,
        page_len,
    })
}

#[cfg(test)]
mod tests {
    use super::{checksum_ok, parse_page};

    const OPUS: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_opus.ogg");
    const VORBIS: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_vorbis.ogg");
    const FLAC: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_flac.ogg");
    const THEORA: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_theora.ogg");

    fn packet_sizes(bytes: &[u8]) -> Vec<usize> {
        let mut offset = 0_usize;
        let mut packet_size = 0_usize;
        let mut packets = Vec::new();
        while offset < bytes.len() {
            let page = parse_page(bytes.get(offset..).expect("page offset is within fixture")).expect("valid Ogg page");
            assert_eq!(page.page_len, 27 + page.segments.len() + page.body.len());
            for lace in page.segments {
                packet_size = packet_size
                    .checked_add(usize::from(lace))
                    .expect("fixture packet size is bounded");
                if lace < u8::MAX {
                    packets.push(packet_size);
                    packet_size = 0;
                }
            }
            offset = offset
                .checked_add(page.page_len)
                .expect("fixture page offset is bounded");
        }
        assert_eq!(offset, bytes.len());
        assert_eq!(packet_size, 0, "fixture ends on a completed packet");
        packets
    }

    fn compare_media_packets(bytes: &[u8], header_packets: usize, expected: &[usize]) {
        let packets = packet_sizes(bytes);
        assert_eq!(packets.get(header_packets..), Some(expected));
    }

    #[test]
    fn fixture_pages_split_media_packets_as_ffprobe_reports() {
        compare_media_packets(OPUS, 2, &[43, 22, 26, 21, 23, 26, 26, 17, 26, 26, 16]);
        compare_media_packets(VORBIS, 3, &[20, 18, 17, 18, 18, 17, 20, 22]);
        compare_media_packets(FLAC, 2, &[266, 267, 224]);
        compare_media_packets(THEORA, 3, &[746, 0]);
    }

    #[test]
    fn checksums_of_the_reference_pages_hold_and_a_flipped_bit_breaks_them() {
        for file in [OPUS, VORBIS, FLAC, THEORA] {
            let mut offset = 0;
            while offset < file.len() {
                let page = parse_page(file.get(offset..).expect("offset")).expect("page");
                let bytes = file.get(offset..offset + page.page_len).expect("page bytes");
                assert!(checksum_ok(bytes));
                let mut flipped = bytes.to_vec();
                if let Some(last) = flipped.last_mut() {
                    *last ^= 1;
                }
                assert!(!checksum_ok(&flipped));
                offset += page.page_len;
            }
        }
        assert!(!checksum_ok(&[0; 10]));
    }

    #[test]
    fn truncation_and_mutated_page_headers_are_rejected() {
        let bytes = OPUS.get(..47).expect("first fixture page exists");
        for length in 0..47 {
            assert!(parse_page(bytes.get(..length).expect("valid prefix")).is_err());
        }
        for (offset, value) in [(0, 0), (4, 1), (5, 0x80), (26, 255)] {
            let mut mutated = bytes.to_vec();
            if let Some(byte) = mutated.get_mut(offset) {
                *byte = value;
            }
            assert!(parse_page(&mutated).is_err());
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse_page(&bytes);
        }
    }
}
