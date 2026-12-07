// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2005 Matthieu CASTET, Alex Beregszaszi
// Copyright (c) Stratos Contributors. Modified: ported Ogg Theora granule mapping, 2026-10-30.
// Derived from: ffmpeg/libavformat/oggparsetheora.c @ 1041abdc962f
//
// MIT license notice from oggparsetheora.c:
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
// documentation files (the "Software"), to deal in the Software without restriction, including without limitation
// the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and
// to permit persons to whom the Software is furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in all copies or substantial portions of
// the Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
// NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO
// EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN
// ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
// DEALINGS IN THE SOFTWARE.

//! Ogg Theora stream headers and granule-to-frame timestamp mapping.

use crate::{malformed::Malformed, tag_list::TagList, theora_header::TheoraHeader, vorbis_comment};

const IDENTIFICATION: &[u8; 7] = b"\x80theora";
const COMMENT: &[u8; 7] = b"\x81theora";
const SETUP: &[u8; 7] = b"\x82theora";
const THEORA_VERSION_3_2: u32 = 0x03_02_00;
const THEORA_VERSION_3_2_1: u32 = 0x03_02_01;
const THEORA_VERSION_3_4: u32 = 0x03_04_00;
/// `oggparsetheora.c` skips 2 more bits before the granule shift from `0x304000` (not `0x030400`); kept as FFmpeg
/// spells it so the shift matches ffprobe on every header.
const THEORA_GRANULE_SKIP_VERSION: u32 = 0x30_40_00;
const MAX_PAGE_PACKETS: usize = 255;

/// PTS, keyframe status, and granule components for an Ogg Theora granule position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TheoraGranule {
    /// Presentation timestamp in frame ticks.
    pub pts: i64,
    /// True when the granule's pframe component is zero.
    pub keyframe: bool,
    /// The iframe component after the version adjustment.
    pub iframe: u64,
    /// The pframe component.
    pub pframe: u64,
}

/// Packet timestamps assigned for one Ogg page of Theora frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TheoraPageTiming {
    /// One timestamp per complete frame packet on the page.
    pub packet_pts: Vec<i64>,
    /// Granule-derived final frame information for the page.
    pub granule: TheoraGranule,
    /// Stream start time, clamped to zero like `theora_packet`.
    pub start_time: Option<u64>,
}

/// Parsed Ogg Theora stream headers and page timestamp state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggTheoraHeaders {
    /// Identification-header video fields.
    pub identification: TheoraHeader,
    /// Normalized Vorbis-style metadata from the comment packet.
    pub tags: TagList,
    /// Keyframe granule shift stored in the identification header.
    pub granule_shift: u8,
    last_packet_pts: Option<i64>,
    start_time: Option<u64>,
    eos_seen: bool,
}

fn malformed(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}

fn skip_bits(bytes: &[u8], position: &mut usize, count: usize) -> Result<(), Malformed> {
    *position = position
        .checked_add(count)
        .filter(|end| *end <= bytes.len().saturating_mul(8))
        .ok_or_else(|| malformed(bytes.len(), "truncated Theora keyframe granule shift"))?;
    Ok(())
}

fn read_bits(bytes: &[u8], position: &mut usize, count: u8) -> Result<u8, Malformed> {
    let end = position
        .checked_add(usize::from(count))
        .filter(|end| *end <= bytes.len().saturating_mul(8))
        .ok_or_else(|| malformed(bytes.len(), "truncated Theora keyframe granule shift"))?;
    let mut value = 0_u8;
    for bit_position in *position..end {
        let byte = bytes
            .get(bit_position / 8)
            .copied()
            .ok_or_else(|| malformed(bytes.len(), "truncated Theora keyframe granule shift"))?;
        value = (value << 1) | ((byte >> (7 - bit_position % 8)) & 1);
    }
    *position = end;
    Ok(value)
}

fn granule_shift(bytes: &[u8], version: u32) -> Result<u8, Malformed> {
    let mut position = 7 * 8;
    skip_bits(bytes, &mut position, 24 + 16 + 16)?;
    if version >= THEORA_VERSION_3_4 {
        skip_bits(bytes, &mut position, 100)?;
    }
    if version >= THEORA_VERSION_3_2 {
        skip_bits(bytes, &mut position, 24 + 24 + 16)?;
    }
    skip_bits(bytes, &mut position, 32 + 32 + 24 + 24)?;
    if version >= THEORA_VERSION_3_2 {
        skip_bits(bytes, &mut position, 38)?;
    }
    if version >= THEORA_GRANULE_SKIP_VERSION {
        skip_bits(bytes, &mut position, 2)?;
    }
    read_bits(bytes, &mut position, 5)
}

impl OggTheoraHeaders {
    /// Parse the identification, comment, and setup packets for one Theora logical stream.
    pub fn parse(identification: &[u8], comment: &[u8], setup: &[u8]) -> Result<Self, Malformed> {
        if identification.get(..7) != Some(IDENTIFICATION.as_slice()) {
            return Err(Malformed::new(0, "invalid Ogg Theora identification packet"));
        }
        if comment.get(..7) != Some(COMMENT.as_slice()) {
            return Err(Malformed::new(0, "invalid Ogg Theora comment packet"));
        }
        if setup.get(..7) != Some(SETUP.as_slice()) {
            return Err(Malformed::new(0, "invalid Ogg Theora setup packet"));
        }
        let parsed_identification = crate::theora_header::parse(identification)?;
        let granule_shift = granule_shift(identification, parsed_identification.version)?;
        let comments = vorbis_comment::parse(comment.get(7..).ok_or(Malformed::new(7, "truncated Theora comment"))?)?;
        Ok(Self {
            identification: parsed_identification,
            tags: comments.tags,
            granule_shift,
            last_packet_pts: None,
            start_time: None,
            eos_seen: false,
        })
    }

    /// Convert one Ogg granule position to the PTS and keyframe marker FFmpeg assigns.
    pub fn granule_to_frame(&self, granule_position: u64) -> Result<TheoraGranule, Malformed> {
        if granule_position == u64::MAX {
            return Err(Malformed::new(0, "Ogg Theora page has no completed packet granule"));
        }
        let iframe = granule_position >> self.granule_shift;
        let mask = if self.granule_shift == 0 {
            0
        } else {
            (1_u64 << self.granule_shift) - 1
        };
        let pframe = granule_position & mask;
        let iframe = if self.identification.version < THEORA_VERSION_3_2_1 {
            iframe
                .checked_add(1)
                .ok_or(Malformed::new(0, "Theora iframe overflow"))?
        } else {
            iframe
        };
        let pts = iframe
            .checked_add(pframe)
            .ok_or(Malformed::new(0, "Theora PTS overflow"))?;
        Ok(TheoraGranule {
            pts: i64::try_from(pts).map_err(|_| Malformed::new(0, "Theora PTS exceeds signed timestamp range"))?,
            keyframe: pframe == 0,
            iframe,
            pframe,
        })
    }

    /// Map complete frame packets on an Ogg page to successive PTS values.
    ///
    /// The first non-EOS page seeds the packet timeline from its granule after subtracting the number of packet durations,
    /// matching `theora_packet`. Later pages continue from the previous packet PTS. Callers pass the count of complete
    /// frame packets after Ogg lacing reassembly.
    pub fn map_page(
        &mut self,
        packet_count: usize,
        granule_position: u64,
        eos: bool,
    ) -> Result<TheoraPageTiming, Malformed> {
        if self.eos_seen {
            return Err(Malformed::new(0, "Theora frame follows the EOS page"));
        }
        if packet_count == 0 || packet_count > MAX_PAGE_PACKETS {
            return Err(Malformed::new(0, "invalid number of Theora packets on Ogg page"));
        }
        let granule = self.granule_to_frame(granule_position)?;
        let first_pts = match self.last_packet_pts {
            Some(previous) => previous
                .checked_add(1)
                .ok_or(Malformed::new(0, "Theora packet PTS overflow"))?,
            None if !eos => granule
                .pts
                .checked_sub(i64::try_from(packet_count).map_err(|_| Malformed::new(0, "Theora page is too large"))?)
                .ok_or(Malformed::new(0, "Theora first-page PTS overflow"))?,
            None => return Err(Malformed::new(0, "Theora EOS page precedes timestamp initialization")),
        };
        let mut packet_pts = Vec::with_capacity(packet_count);
        for index in 0..packet_count {
            packet_pts.push(
                first_pts
                    .checked_add(i64::try_from(index).map_err(|_| Malformed::new(0, "Theora packet index overflow"))?)
                    .ok_or(Malformed::new(0, "Theora packet PTS overflow"))?,
            );
        }
        self.last_packet_pts = packet_pts.last().copied();
        self.eos_seen = eos;
        if self.start_time.is_none() {
            self.start_time = Some(u64::try_from(first_pts.max(0)).unwrap_or(u64::MAX));
        }
        Ok(TheoraPageTiming {
            packet_pts,
            granule,
            start_time: self.start_time,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ogg_page::parse_page;
    use proptest::prelude::*;

    const OGG_THEORA: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_theora.ogg");

    fn packets(bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut output = Vec::new();
        let mut partial = Vec::new();
        let mut offset = 0;
        while offset < bytes.len() {
            let page = parse_page(bytes.get(offset..).expect("bounded page offset")).expect("fixture page");
            let mut body_offset = 0;
            for &segment in &page.segments {
                let end = body_offset + usize::from(segment);
                partial.extend_from_slice(page.body.get(body_offset..end).expect("segment in page body"));
                body_offset = end;
                if segment < 255 {
                    output.push(std::mem::take(&mut partial));
                }
            }
            offset += page.page_len;
        }
        assert!(partial.is_empty(), "fixture has no incomplete final packet");
        output
    }

    fn headers(bytes: &[u8]) -> (Vec<Vec<u8>>, OggTheoraHeaders) {
        let packets = packets(bytes);
        let headers = OggTheoraHeaders::parse(
            packets.first().expect("identification packet"),
            packets.get(1).expect("comment packet"),
            packets.get(2).expect("setup packet"),
        )
        .expect("reference Theora headers");
        (packets, headers)
    }

    #[test]
    fn reference_headers_and_page_pts_match_ffprobe() {
        let (packets, mut stream) = headers(OGG_THEORA);
        assert_eq!((stream.identification.width, stream.identification.height), (64, 36));
        assert_eq!(stream.identification.frame_rate_num, 10);
        assert_eq!(stream.granule_shift, 6);
        assert_eq!(
            stream.tags.entries,
            vec![("encoder".to_owned(), "Lavc62.28.103 libtheora".to_owned())]
        );

        let first = stream.map_page(1, 64, false).expect("first video page");
        assert_eq!(first.packet_pts, [0]);
        assert_eq!(first.start_time, Some(0));
        assert_eq!(
            first.granule,
            TheoraGranule {
                pts: 1,
                keyframe: true,
                iframe: 1,
                pframe: 0
            }
        );
        let last = stream.map_page(1, 65, true).expect("EOS video page");
        assert_eq!(last.packet_pts, [1]);
        assert_eq!(
            last.granule,
            TheoraGranule {
                pts: 2,
                keyframe: false,
                iframe: 1,
                pframe: 1
            }
        );
        assert_eq!(packets.len(), 5);
    }

    #[test]
    fn pre_321_streams_apply_the_iframe_increment() {
        let (packets, _) = headers(OGG_THEORA);
        let mut ident = packets[0].clone();
        ident[7..10].copy_from_slice(&[3, 2, 0]);
        let stream = OggTheoraHeaders::parse(&ident, &packets[1], &packets[2]).expect("valid 3.2.0 header");
        let frame = stream.granule_to_frame(64).expect("granule conversion");
        assert_eq!(
            frame,
            TheoraGranule {
                pts: 2,
                keyframe: true,
                iframe: 2,
                pframe: 0
            }
        );
    }

    #[test]
    fn granule_shift_version_3_4_skips_no_extra_bits_like_ffmpeg() {
        // Identification 3.4.0: 56 + 56 + 100 + 64 + 112 + 38 bits come before the 5-bit shift (426), set to 31.
        let mut ident = vec![0_u8; 64];
        ident[..7].copy_from_slice(IDENTIFICATION);
        ident[7..10].copy_from_slice(&[3, 4, 0]);
        for bit in 426..431 {
            ident[bit / 8] |= 0x80 >> (bit % 8);
        }
        assert_eq!(granule_shift(&ident, 0x03_04_00).expect("long enough"), 31);
    }

    #[test]
    fn malformed_headers_and_page_states_are_refused() {
        let (packets, stream) = headers(OGG_THEORA);
        let mut stream = stream.clone();
        assert!(stream.map_page(0, 64, false).is_err());
        assert!(stream.map_page(1, u64::MAX, false).is_err());
        assert!(stream.map_page(1, 64, true).is_err());
        assert!(OggTheoraHeaders::parse(&packets[0], &packets[2], &packets[2]).is_err());
        assert!(OggTheoraHeaders::parse(&packets[0], &packets[1], &packets[1]).is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_header_packets_never_panic(
            ident in prop::collection::vec(any::<u8>(), 0..256),
            comment in prop::collection::vec(any::<u8>(), 0..4096),
            setup in prop::collection::vec(any::<u8>(), 0..256),
        ) {
            let _ = OggTheoraHeaders::parse(&ident, &comment, &setup);
        }
    }
}
