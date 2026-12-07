// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2005 Michael Ahlberg, Måns Rullgård
// Copyright (c) Stratos Contributors. Modified: ported Ogg Vorbis header and granule mapping, 2026-10-30.
// Derived from: ffmpeg/libavformat/oggparsevorbis.c @ 1041abdc962f
//
// MIT license notice from oggparsevorbis.c:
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

//! Ogg Vorbis packet headers, page granule timing, and EOS trimming.

use crate::{malformed::Malformed, vorbis_comment, vorbis_header::VorbisHeader, vorbis_setup};

const IDENTIFICATION: &[u8; 7] = b"\x01vorbis";
const COMMENT: &[u8; 7] = b"\x03vorbis";
const SETUP: &[u8; 7] = b"\x05vorbis";
const MAX_PAGE_PACKETS: usize = 255;
const MAX_PACKET_BYTES: usize = 65_025;

/// Parsed Ogg Vorbis stream headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggVorbisHeaders {
    /// Identification-header fields, including sample rate, channel count, bitrates, and block sizes.
    pub identification: VorbisHeader,
    /// Vendor string and normalized comment tags.
    pub comments: vorbis_comment::VorbisComments,
    /// Number of modes found in the setup packet.
    pub mode_count: usize,
    packet_parser: vorbis_setup::VorbisPacketParser,
    previous_granule: Option<i64>,
    start_time: Option<u64>,
    eos_seen: bool,
}

/// Timestamps and effective durations assigned to the completed audio packets on one Ogg page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VorbisPageTiming {
    /// Packet presentation timestamps in sample ticks. Unknown first-page timestamps are `None`.
    pub packet_pts: Vec<Option<i64>>,
    /// Packet durations in samples; the last duration is clipped to the EOS granule when needed.
    pub packet_durations: Vec<u64>,
    /// Page granule position, in samples.
    pub granule_position: i64,
    /// Stream start time, clamped to zero like `vorbis_packet`.
    pub start_time: Option<u64>,
    /// Samples trimmed from the nominal last-packet duration on an EOS page.
    pub end_trimming: u64,
}

impl OggVorbisHeaders {
    /// Parse the three Vorbis header packets in an Ogg logical stream.
    pub fn parse(identification: &[u8], comment: &[u8], setup: &[u8]) -> Result<Self, Malformed> {
        if identification.get(..7) != Some(IDENTIFICATION.as_slice()) {
            return Err(Malformed::new(0, "invalid Ogg Vorbis identification packet"));
        }
        if comment.get(..7) != Some(COMMENT.as_slice()) {
            return Err(Malformed::new(0, "invalid Ogg Vorbis comment packet"));
        }
        if comment.len() <= 8 || comment.last() != Some(&1) {
            return Err(Malformed::new(
                u64::try_from(comment.len()).unwrap_or(u64::MAX),
                "invalid Ogg Vorbis comment framing",
            ));
        }
        if setup.get(..7) != Some(SETUP.as_slice()) {
            return Err(Malformed::new(0, "invalid Ogg Vorbis setup packet"));
        }

        let parsed_identification = crate::vorbis_header::parse(identification)?;
        let comment_body = comment
            .get(7..comment.len() - 1)
            .ok_or(Malformed::new(7, "truncated Ogg Vorbis comment packet"))?;
        let comments = vorbis_comment::parse(comment_body)?;
        let parsed_setup = vorbis_setup::VorbisSetup::parse(identification, setup)?;
        let mode_count = parsed_setup.mode_count();
        let packet_parser = parsed_setup.packet_parser();
        Ok(Self {
            identification: parsed_identification,
            comments,
            mode_count,
            packet_parser,
            previous_granule: None,
            start_time: None,
            eos_seen: false,
        })
    }

    /// Decode durations and map completed packets to timestamps using the page granule.
    ///
    /// `granule_position` is the unsigned Ogg field; `u64::MAX` (no completed packet) is refused. Callers should pass
    /// packets only after Ogg lacing has reassembled them and only after the three header packets.
    pub fn map_audio_page(
        &mut self,
        packets: &[&[u8]],
        granule_position: u64,
        eos: bool,
    ) -> Result<VorbisPageTiming, Malformed> {
        if self.eos_seen {
            return Err(Malformed::new(0, "Vorbis packet follows the EOS page"));
        }
        if packets.is_empty() || packets.len() > MAX_PAGE_PACKETS {
            return Err(Malformed::new(0, "invalid number of Vorbis packets on Ogg page"));
        }
        if packets.iter().any(|packet| packet.len() > MAX_PACKET_BYTES) {
            return Err(Malformed::new(0, "Vorbis audio packet exceeds Ogg page limit"));
        }
        let granule_position = i64::try_from(granule_position)
            .map_err(|_| Malformed::new(0, "Ogg Vorbis granule is not a signed timestamp"))?;
        if self
            .previous_granule
            .is_some_and(|previous| granule_position < previous)
        {
            return Err(Malformed::new(0, "Ogg Vorbis granule moved backwards"));
        }

        let mut parser = self.packet_parser.clone();
        let mut nominal_durations = Vec::with_capacity(packets.len());
        for packet in packets {
            let duration = parser.packet_duration(packet)?;
            nominal_durations.push(u64::from(duration));
        }
        let duration_sum = nominal_durations
            .iter()
            .try_fold(0_u64, |sum, duration| sum.checked_add(*duration))
            .ok_or(Malformed::new(0, "Ogg Vorbis page duration overflow"))?;

        // FFmpeg finds the first-page delay by subtracting all its packet durations from the granule. A first page that is
        // also EOS has no later page to establish that offset; its first packet starts at sample zero.
        let first_pts = match self.previous_granule {
            Some(previous) => previous,
            None if eos => 0,
            None => granule_position
                .checked_sub(
                    i64::try_from(duration_sum).map_err(|_| Malformed::new(0, "Vorbis page duration is too large"))?,
                )
                .ok_or(Malformed::new(0, "Vorbis first-page timestamp overflow"))?,
        };
        let first_page_zero_granule =
            self.previous_granule.is_none() && !eos && granule_position == 0 && duration_sum > 0;
        let mut packet_pts = Vec::with_capacity(packets.len());
        let mut packet_durations = nominal_durations.clone();
        let mut offset = 0_u64;
        for duration in &nominal_durations {
            let pts = first_pts
                .checked_add(i64::try_from(offset).map_err(|_| Malformed::new(0, "Vorbis packet timestamp overflow"))?)
                .ok_or(Malformed::new(0, "Vorbis packet timestamp overflow"))?;
            packet_pts.push((!first_page_zero_granule).then_some(pts));
            offset = offset
                .checked_add(*duration)
                .ok_or(Malformed::new(0, "Vorbis packet timestamp overflow"))?;
        }

        let mut end_trimming = 0;
        if eos {
            let last = packet_pts
                .last()
                .copied()
                .flatten()
                .ok_or(Malformed::new(0, "EOS page has no packet timestamp"))?;
            let actual_last_duration = granule_position
                .checked_sub(last)
                .filter(|duration| *duration >= 0)
                .and_then(|duration| u64::try_from(duration).ok())
                .ok_or(Malformed::new(0, "EOS granule precedes the last Vorbis packet"))?;
            let nominal_last = nominal_durations.last().copied().unwrap_or(0);
            end_trimming = nominal_last.saturating_sub(actual_last_duration);
            if let Some(duration) = packet_durations.last_mut() {
                *duration = actual_last_duration;
            }
        }

        self.packet_parser = parser;
        self.previous_granule = Some(granule_position);
        self.eos_seen = eos;
        if self.start_time.is_none() {
            self.start_time = Some(u64::try_from(first_pts.max(0)).unwrap_or(u64::MAX));
        }
        Ok(VorbisPageTiming {
            packet_pts,
            packet_durations,
            granule_position,
            start_time: self.start_time,
            end_trimming,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ogg_page::parse_page;
    use proptest::prelude::*;

    const TAGGED_VORBIS: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_vorbis_tags.ogg");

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

    fn header_packets(bytes: &[u8]) -> (Vec<Vec<u8>>, OggVorbisHeaders) {
        let packets = packets(bytes);
        let headers = OggVorbisHeaders::parse(
            packets.first().expect("identification header"),
            packets.get(1).expect("comment header"),
            packets.get(2).expect("setup header"),
        )
        .expect("valid reference Vorbis headers");
        (packets, headers)
    }

    #[test]
    fn reference_vorbis_headers_and_tags_match_ffprobe() {
        let (_, headers) = header_packets(TAGGED_VORBIS);
        assert_eq!(
            (headers.identification.sample_rate, headers.identification.channels),
            (44_100, 2)
        );
        assert_eq!(headers.mode_count, 2);
        assert_eq!(
            headers.comments.tags.entries,
            vec![
                ("encoder".to_owned(), "Lavc62.28.103 libvorbis".to_owned()),
                ("title".to_owned(), "Song".to_owned()),
                ("artist".to_owned(), "Artist A".to_owned()),
                ("album".to_owned(), "Alb".to_owned()),
                ("date".to_owned(), "2020".to_owned()),
                ("comment".to_owned(), "c".to_owned()),
            ]
        );
    }

    #[test]
    fn eos_page_packet_pts_and_trim_match_ffprobe() {
        let (packets, mut headers) = header_packets(TAGGED_VORBIS);
        let audio: Vec<&[u8]> = packets.iter().skip(3).map(Vec::as_slice).collect();
        assert_eq!(audio.len(), 45);
        let page = headers
            .map_audio_page(&audio, 44_100, true)
            .expect("reference EOS page");
        assert_eq!(page.packet_pts.first(), Some(&Some(0)));
        assert_eq!(page.packet_durations.get(..3), Some(&[128, 576, 1024][..]));
        assert_eq!(page.packet_pts.get(..3), Some(&[Some(0), Some(128), Some(704)][..]));
        assert_eq!(page.packet_pts.last(), Some(&Some(43_712)));
        assert_eq!(page.packet_durations.last(), Some(&388));
        assert_eq!(page.end_trimming, 636);
        assert_eq!(page.packet_durations.iter().sum::<u64>(), 44_100);
        assert_eq!(page.start_time, Some(0));
    }

    #[test]
    fn malformed_headers_pages_and_granules_are_rejected() {
        let (packets, headers) = header_packets(TAGGED_VORBIS);
        let mut stream = headers.clone();
        assert!(stream.map_audio_page(&[], 44_100, true).is_err());
        assert!(stream.map_audio_page(&[&[]], 44_100, true).is_err());
        assert!(
            stream
                .map_audio_page(&[packets[3].as_slice()], u64::MAX, false)
                .is_err()
        );

        let mut bad_comment = packets[1].clone();
        if let Some(last) = bad_comment.last_mut() {
            *last = 0;
        }
        assert!(OggVorbisHeaders::parse(&packets[0], &bad_comment, &packets[2]).is_err());
        assert!(OggVorbisHeaders::parse(&packets[0], &packets[2], &packets[2]).is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_header_packets_never_panic(
            ident in prop::collection::vec(any::<u8>(), 0..128),
            comment in prop::collection::vec(any::<u8>(), 0..256),
            setup in prop::collection::vec(any::<u8>(), 0..1024),
        ) {
            let _ = OggVorbisHeaders::parse(&ident, &comment, &setup);
        }
    }
}
