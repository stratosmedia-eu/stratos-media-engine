// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Nicolas George
// Copyright (c) Stratos Contributors. Modified: ported Ogg Opus header and granule timing, 2026-10-26.
// Derived from: ffmpeg/libavformat/oggparseopus.c @ 1041abdc962f

//! Parses Ogg Opus headers, packet durations, and the final granule-based trimming metadata.

use crate::malformed::Malformed;
use crate::ogg_page::parse_page;
use crate::opus_head;

/// Maximum bytes consumed from one logical Ogg Opus stream by this metadata parser.
pub const MAX_OGG_OPUS_BYTES: usize = 64 * 1024 * 1024;
/// Maximum completed packets walked in one Ogg Opus stream.
pub const MAX_OPUS_PACKETS: usize = 1_000_000;
const OPUS_GRANULE_LIMIT: u64 = 1 << 62;

/// Timing and header metadata reported by FFmpeg's Ogg Opus demuxer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OggOpusInfo {
    /// Output channel count from OpusHead.
    pub channels: u8,
    /// Pre-skip in 48 kHz samples from OpusHead.
    pub pre_skip: u16,
    /// FFmpeg's fixed Opus output sample rate.
    pub sample_rate: u32,
    /// Start PTS in the 1/48000 time base.
    pub start_pts: i64,
    /// Final duration in samples, equal to the final EOS granule for the supported single stream.
    pub duration_samples: u64,
    /// Granule position on the last completed page.
    pub last_granule: u64,
    /// Sum of uncropped Opus packet durations.
    pub packet_samples: u64,
    /// Duration of the last audio packet after final-page trimming.
    pub last_packet_duration: u32,
}

/// Parse a complete, single-stream Ogg Opus file.
pub fn parse(data: &[u8]) -> Result<OggOpusInfo, Malformed> {
    if data.len() > MAX_OGG_OPUS_BYTES {
        return Err(Malformed::new(0, "Ogg Opus input exceeds limit"));
    }
    let mut offset = 0usize;
    let mut pending = Vec::new();
    let mut packet_count = 0usize;
    let mut head: Option<(u8, u16)> = None;
    let mut tags_seen = false;
    let mut packet_samples = 0u64;
    let mut last_audio_duration = 0u32;
    let mut first_audio_page_seen = false;
    let mut start_pts = None;
    let mut last_granule = None;
    let mut eos_seen = false;

    while offset < data.len() {
        let page = parse_page(
            data.get(offset..)
                .ok_or(Malformed::new(offset as u64, "invalid Ogg page offset"))?,
        )?;
        if eos_seen {
            return Err(Malformed::new(offset as u64, "data follows Ogg Opus EOS page"));
        }
        let mut body_offset = 0usize;
        let mut page_audio_samples = 0u64;
        for lace in &page.segments {
            let length = usize::from(*lace);
            let end = body_offset
                .checked_add(length)
                .ok_or(Malformed::new(offset as u64, "Ogg packet length overflow"))?;
            let part = page
                .body
                .get(body_offset..end)
                .ok_or(Malformed::new(offset as u64, "truncated Ogg Opus packet"))?;
            pending.extend_from_slice(part);
            body_offset = end;
            if *lace < u8::MAX {
                packet_count = packet_count
                    .checked_add(1)
                    .ok_or(Malformed::new(offset as u64, "Ogg Opus packet count overflow"))?;
                if packet_count > MAX_OPUS_PACKETS {
                    return Err(Malformed::new(offset as u64, "Ogg Opus packet count exceeds limit"));
                }
                if head.is_none() {
                    let parsed = opus_head::parse(Some(&pending), 0)?;
                    if pending.get(..8) != Some(b"OpusHead".as_slice()) {
                        return Err(Malformed::new(
                            offset as u64,
                            "Ogg Opus stream does not start with OpusHead",
                        ));
                    }
                    head = Some((parsed.channels, parsed.pre_skip));
                } else if !tags_seen {
                    if pending.get(..8) != Some(b"OpusTags".as_slice()) {
                        return Err(Malformed::new(offset as u64, "missing OpusTags packet"));
                    }
                    tags_seen = true;
                } else {
                    let duration = packet_duration(&pending)?;
                    packet_samples = packet_samples
                        .checked_add(u64::from(duration))
                        .ok_or(Malformed::new(offset as u64, "Opus duration overflow"))?;
                    page_audio_samples = page_audio_samples
                        .checked_add(u64::from(duration))
                        .ok_or(Malformed::new(offset as u64, "Ogg page Opus duration overflow"))?;
                    last_audio_duration = duration;
                }
                pending.clear();
            }
        }
        if page_audio_samples > 0 && !first_audio_page_seen {
            first_audio_page_seen = true;
            if page.header_type & 0x04 == 0 {
                let granule = page.granule_position;
                if granule > OPUS_GRANULE_LIMIT {
                    return Err(Malformed::new(offset as u64, "unsupported huge Opus granule position"));
                }
                start_pts = Some(
                    i64::try_from(granule.checked_sub(page_audio_samples).ok_or(Malformed::new(
                        offset as u64,
                        "Opus page granule precedes its packet durations",
                    ))?)
                    .map_err(|_| Malformed::new(offset as u64, "Opus start PTS out of range"))?,
                );
            }
        }
        if page.header_type & 0x04 != 0 {
            if !pending.is_empty() {
                return Err(Malformed::new(offset as u64, "Ogg Opus EOS ends within a packet"));
            }
            let granule = page.granule_position;
            if granule > OPUS_GRANULE_LIMIT {
                return Err(Malformed::new(offset as u64, "unsupported huge Opus granule position"));
            }
            last_granule = Some(granule);
            eos_seen = true;
        }
        offset = offset
            .checked_add(page.page_len)
            .ok_or(Malformed::new(offset as u64, "Ogg Opus input offset overflow"))?;
    }
    if !pending.is_empty() {
        return Err(Malformed::new(offset as u64, "truncated Ogg Opus packet"));
    }
    let (channels, pre_skip) = head.ok_or(Malformed::new(0, "missing OpusHead packet"))?;
    if !tags_seen {
        return Err(Malformed::new(0, "missing OpusTags packet"));
    }
    if !first_audio_page_seen {
        return Err(Malformed::new(0, "missing Ogg Opus audio packets"));
    }
    let last_granule = last_granule.ok_or(Malformed::new(offset as u64, "missing Ogg Opus EOS granule"))?;
    let start_pts = start_pts.unwrap_or(0);
    let trim = i64::try_from(packet_samples)
        .unwrap_or(i64::MAX)
        .saturating_add(start_pts)
        .saturating_sub(i64::try_from(last_granule).unwrap_or(i64::MAX));
    let last_packet_duration = if trim > 0 {
        let duration = i64::from(last_audio_duration);
        if trim < duration {
            u32::try_from(duration - trim).unwrap_or(1)
        } else {
            1
        }
    } else {
        last_audio_duration
    };
    Ok(OggOpusInfo {
        channels,
        pre_skip,
        sample_rate: 48_000,
        start_pts,
        duration_samples: last_granule,
        last_granule,
        packet_samples,
        last_packet_duration,
    })
}

/// Packet duration in 48 kHz samples, using FFmpeg's `opus_duration` TOC mapping.
pub fn packet_duration(packet: &[u8]) -> Result<u32, Malformed> {
    let toc = *packet.first().ok_or(Malformed::new(0, "empty Opus audio packet"))?;
    let config = toc >> 3;
    let count_code = toc & 3;
    let frame_samples = if config < 12 {
        960u32.checked_mul(u32::from(config & 3)).unwrap_or(0).max(480)
    } else if config < 16 {
        480u32 << (config & 1)
    } else {
        120u32 << (config & 3)
    };
    let frame_count = match count_code {
        0 => 1,
        1 | 2 => 2,
        _ => {
            let count = *packet.get(1).ok_or(Malformed::new(1, "truncated Opus frame count"))? & 0x3f;
            if count == 0 {
                return Err(Malformed::new(1, "zero Opus frame count"));
            }
            u32::from(count)
        }
    };
    frame_samples
        .checked_mul(frame_count)
        .ok_or(Malformed::new(0, "Opus packet duration overflow"))
}

#[cfg(test)]
mod tests {
    use super::{packet_duration, parse};

    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_opus.ogg");

    #[test]
    fn ogg_opus_fixture_matches_ffprobe_timing() {
        let parsed = parse(FIXTURE).expect("valid Ogg Opus fixture");
        assert_eq!(parsed.channels, 1);
        assert_eq!(parsed.pre_skip, 312);
        assert_eq!(parsed.sample_rate, 48_000);
        assert_eq!(parsed.start_pts, 0);
        assert_eq!(parsed.last_granule, 9_912);
        assert_eq!(parsed.duration_samples, 9_912);
        assert_eq!(parsed.packet_samples, 10_560);
        assert_eq!(parsed.last_packet_duration, 312);
        // ffprobe time_base=1/48000 and duration=0.206500, so last-page granule 9912 is the duration.
    }

    #[test]
    fn packet_duration_follows_toc_configuration_and_count() {
        assert_eq!(packet_duration(&[8]).expect("20ms packet"), 960);
        assert_eq!(packet_duration(&[11, 3]).expect("three frames"), 2_880);
        assert!(packet_duration(&[3]).is_err());
    }

    #[test]
    fn arbitrary_bytes_never_panic() {
        for length in 0..FIXTURE.len() {
            let _ = parse(FIXTURE.get(..length).unwrap_or_default());
        }
    }

    proptest::proptest! {
        #[test]
        fn random_packets_never_panic(packet in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = packet_duration(&packet);
        }

        #[test]
        fn arbitrary_ogg_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = parse(&bytes);
        }
    }
}
