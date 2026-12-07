// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Justin Ruggles
// Copyright (c) Stratos Contributors. Modified: parse Vorbis setup modes and packet durations, 2026-10-29.
// Derived from: ffmpeg/libavcodec/vorbis_parser.c @ 1041abdc962f
//
//! Reads Vorbis mode flags from setup packets and estimates audio packet durations.

use crate::{
    malformed::Malformed,
    vorbis_header::{self, VorbisHeader},
};

/// Maximum setup packet accepted by this bounded parser.
const MAX_SETUP_PACKET_BYTES: usize = 64 * 1024;
const SETUP_PREFIX: &[u8; 7] = b"\x05vorbis";

/// Parsed block-size flags for the modes in a Vorbis setup packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VorbisSetup {
    blocksize: [u16; 2],
    mode_blocksize: Vec<bool>,
    mode_mask: u8,
    previous_window_mask: u8,
}

/// Stateful packet duration calculator matching FFmpeg's Vorbis parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VorbisPacketParser {
    setup: VorbisSetup,
    previous_blocksize: u16,
}

fn malformed(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}

struct Bits<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Bits<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_mul(8).saturating_sub(self.position)
    }
    fn read(&mut self, count: usize) -> Option<u32> {
        if count > 32 || self.remaining() < count {
            return None;
        }
        let mut value = 0_u32;
        for _ in 0..count {
            let byte = *self.bytes.get(self.position / 8)?;
            value = (value << 1) | u32::from((byte >> (7 - self.position % 8)) & 1);
            self.position += 1;
        }
        Some(value)
    }
    fn skip(&mut self, count: usize) -> bool {
        if self.remaining() < count {
            return false;
        }
        self.position += count;
        true
    }
}

/// Mode mask and previous-window mask for `mode_count` modes (1 to 63), as FFmpeg's `parse_setup_header` sets them:
/// `((1 << (av_log2(mode_count - 1) + 1)) - 1) << 1`. `av_log2(0)` is 0, so one mode still takes one bit (masks 2
/// and 4), unlike the Vorbis spec's `ilog(0) = 0`.
fn masks(mode_count: usize) -> Option<(u8, u8)> {
    let highest = u32::try_from(mode_count.checked_sub(1)?).ok()?;
    let mode_bits = (u32::BITS - highest.leading_zeros()).max(1);
    let mode_mask = u8::try_from(((1_u32 << mode_bits) - 1) << 1).ok()?;
    Some((mode_mask, (mode_mask | 1).checked_add(1)?))
}

impl VorbisSetup {
    /// Parse the Vorbis identification and setup packets.
    ///
    /// The setup scan follows FFmpeg's reverse search for candidate modes; it is heuristic by design.
    pub fn parse(identification_packet: &[u8], setup_packet: &[u8]) -> Result<Self, Malformed> {
        let header = vorbis_header::parse(identification_packet)?;
        if setup_packet.len() < SETUP_PREFIX.len() || setup_packet.len() > MAX_SETUP_PACKET_BYTES {
            return Err(malformed(setup_packet.len(), "invalid Vorbis setup packet size"));
        }
        if setup_packet.get(..SETUP_PREFIX.len()) != Some(SETUP_PREFIX.as_slice()) {
            return Err(malformed(0, "invalid Vorbis setup signature"));
        }
        let mut reversed = setup_packet.to_vec();
        reversed.reverse();
        let mut bits = Bits::new(&reversed);
        let framing_position = loop {
            if bits.remaining() <= 97 {
                return Err(malformed(setup_packet.len(), "invalid Vorbis setup framing"));
            }
            if bits.read(1) == Some(1) {
                break bits.position;
            }
        };

        let mut mode_count = 0_usize;
        let mut found_count = 0_usize;
        while bits.remaining() >= 97 {
            if bits.read(8).is_none_or(|value| value > 63) || bits.read(16) != Some(0) || bits.read(16) != Some(0) {
                break;
            }
            if !bits.skip(1) {
                break;
            }
            mode_count += 1;
            if mode_count > 64 {
                break;
            }
            let mut lookahead = Bits {
                bytes: &reversed,
                position: bits.position,
            };
            if lookahead
                .read(6)
                .and_then(|v| usize::try_from(v).ok())
                .is_some_and(|v| v + 1 == mode_count)
            {
                found_count = mode_count;
            }
        }
        if found_count == 0 || found_count > 63 {
            return Err(malformed(setup_packet.len(), "unsupported Vorbis mode count"));
        }

        let (mode_mask, previous_window_mask) =
            masks(found_count).ok_or_else(|| malformed(setup_packet.len(), "Vorbis mode mask overflow"))?;
        let mut mode_flags = vec![false; found_count];
        bits = Bits::new(&reversed);
        if !bits.skip(framing_position) {
            return Err(malformed(setup_packet.len(), "invalid Vorbis setup framing position"));
        }
        for index in (0..found_count).rev() {
            if !bits.skip(40) {
                return Err(malformed(setup_packet.len(), "truncated Vorbis mode list"));
            }
            let block_flag = bits.read(1) == Some(1);
            let Some(mode_flag) = mode_flags.get_mut(index) else {
                return Err(malformed(setup_packet.len(), "invalid Vorbis mode index"));
            };
            *mode_flag = block_flag;
        }
        Ok(Self {
            blocksize: [header.blocksize_small, header.blocksize_large],
            mode_blocksize: mode_flags,
            mode_mask,
            previous_window_mask,
        })
    }

    /// Number of modes recognized in the setup packet.
    pub fn mode_count(&self) -> usize {
        self.mode_blocksize.len()
    }

    /// Start duration tracking with FFmpeg's initial previous block size.
    pub fn packet_parser(&self) -> VorbisPacketParser {
        let initial = usize::from(self.mode_blocksize.first().copied().unwrap_or(false));
        VorbisPacketParser {
            setup: self.clone(),
            previous_blocksize: self.blocksize.get(initial).copied().unwrap_or(0),
        }
    }
}

impl VorbisPacketParser {
    /// Forget the overlap state as `av_vorbis_parse_reset` does (vorbis_parser.c:274): the previous block is the small one,
    /// unlike [`VorbisSetup::packet_parser`], which starts from the first mode's block (`vorbis_parse_init`, line 211).
    pub fn reset(&mut self) {
        self.previous_blocksize = self.setup.blocksize.first().copied().unwrap_or(0);
    }

    /// Return this audio packet's duration in samples and update overlap state.
    ///
    /// FFmpeg's parser logs and carries on for some unknown special packet types. This API refuses them as
    /// malformed fallback cases because this parser accepts audio packets only.
    pub fn packet_duration(&mut self, packet: &[u8]) -> Result<u16, Malformed> {
        let first = packet
            .first()
            .copied()
            .ok_or_else(|| malformed(0, "empty Vorbis audio packet"))?;
        if first & 1 != 0 {
            return Err(malformed(0, "special Vorbis packet is not audio"));
        }
        let mode = if self.setup.mode_blocksize.len() == 1 {
            0
        } else {
            usize::from((first & self.setup.mode_mask) >> 1)
        };
        let large = *self
            .setup
            .mode_blocksize
            .get(mode)
            .ok_or_else(|| malformed(0, "Vorbis packet mode is out of range"))?;
        let previous = if large {
            let previous_flag = usize::from(first & self.setup.previous_window_mask != 0);
            self.setup
                .blocksize
                .get(previous_flag)
                .copied()
                .ok_or_else(|| malformed(0, "invalid Vorbis previous window flag"))?
        } else {
            self.previous_blocksize
        };
        let current = self
            .setup
            .blocksize
            .get(usize::from(large))
            .copied()
            .ok_or_else(|| malformed(0, "invalid Vorbis mode block size"))?;
        let duration = previous
            .checked_add(current)
            .ok_or_else(|| malformed(0, "Vorbis packet duration overflow"))?
            >> 2;
        self.previous_blocksize = current;
        Ok(duration)
    }
}

/// Extract a Vorbis identification header value without exposing setup parsing details.
pub fn identification_header(packet: &[u8]) -> Result<VorbisHeader, Malformed> {
    vorbis_header::parse(packet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const OGG_MONO_Q1: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_vorbis.ogg");
    const OGG_STEREO: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_vorbis_stereo.ogg");
    const OGG_51: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_vorbis_51.ogg");
    const OGG_MONO_Q5: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_vorbis_q5.ogg");

    fn packets(ogg: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut partial = Vec::new();
        let mut offset = 0;
        while offset < ogg.len() {
            let Some(page_bytes) = ogg.get(offset..) else { break };
            let Ok(page) = crate::ogg_page::parse_page(page_bytes) else {
                break;
            };
            let mut body = 0_usize;
            for segment in page.segments {
                let length = usize::from(segment);
                let Some(end) = body.checked_add(length) else { break };
                let Some(bytes) = page.body.get(body..end) else { break };
                partial.extend_from_slice(bytes);
                body += length;
                if segment < 255 {
                    out.push(std::mem::take(&mut partial));
                }
            }
            let Some(next) = offset.checked_add(page.page_len) else {
                break;
            };
            offset = next;
        }
        out
    }

    fn setup(ogg: &[u8]) -> Option<(VorbisSetup, Vec<Vec<u8>>)> {
        let packets = packets(ogg);
        let id = packets.first()?.as_slice();
        let setup_packet = packets.get(2)?.as_slice();
        let setup = VorbisSetup::parse(id, setup_packet).ok()?;
        Some((setup, packets))
    }

    #[test]
    fn masks_match_ffmpeg_including_one_mode() {
        assert_eq!(masks(1), Some((2, 4)));
        assert_eq!(masks(2), Some((2, 4)));
        assert_eq!(masks(3), Some((6, 8)));
        assert_eq!(masks(4), Some((6, 8)));
        assert_eq!(masks(63), Some((126, 128)));
        assert_eq!(masks(0), None);
    }

    #[test]
    fn reset_goes_back_to_the_small_block_as_av_vorbis_parse_reset_does() {
        let (setup, packets) = setup(OGG_STEREO).expect("fixture headers should parse");
        let audio: Vec<&Vec<u8>> = packets.iter().skip(3).collect();
        let mut parser = setup.packet_parser();
        let first = parser.packet_duration(audio[0]).expect("first packet");
        for packet in &audio[1..5] {
            parser.packet_duration(packet).expect("packet");
        }
        // Without a reset the first packet would now overlap the long block that came before it.
        assert_eq!(parser.clone().packet_duration(audio[0]).expect("overlap"), 576);
        parser.reset();
        assert_eq!(parser.packet_duration(audio[0]).expect("after reset"), first);
    }

    #[test]
    fn parses_fixture_modes_and_packet_durations() -> Result<(), &'static str> {
        for (ogg, mode_count, expected) in [
            (OGG_MONO_Q1, 1, &[256_u16, 256, 256, 256, 256, 256, 256][..]),
            (OGG_MONO_Q5, 1, &[256_u16, 256, 256][..]),
            (OGG_STEREO, 2, &[128_u16, 576, 1024, 1024, 1024][..]),
            (OGG_51, 2, &[128_u16, 576, 1024, 1024, 1024][..]),
        ] {
            let (setup, packets) = setup(ogg).ok_or("fixture headers should parse")?;
            assert_eq!(setup.mode_count(), mode_count);
            let mut parser = setup.packet_parser();
            let durations: Vec<u16> = packets
                .iter()
                .skip(3)
                .filter_map(|packet| parser.packet_duration(packet).ok())
                .collect();
            // The final Ogg packet's ffprobe duration is clipped to the page granule; codec overlap parsing
            // still reports one block-derived duration for it. Compare the preceding packets directly.
            assert_eq!(durations.len(), expected.len() + 1);
            assert_eq!(durations.get(..expected.len()), Some(expected));
        }
        Ok(())
    }

    #[test]
    fn truncated_or_mutated_setup_is_rejected() -> Result<(), &'static str> {
        let (setup, packets) = setup(OGG_MONO_Q1).ok_or("fixture headers should parse")?;
        let id = packets
            .first()
            .map(Vec::as_slice)
            .ok_or("fixture has an identification packet")?;
        let packet = packets.get(2).map(Vec::as_slice).ok_or("fixture has a setup packet")?;
        let truncated = packet.get(..6).ok_or("setup packet has at least six bytes")?;
        assert!(VorbisSetup::parse(id, truncated).is_err());
        let shorter = packet
            .get(..packet.len().saturating_sub(1))
            .ok_or("setup packet prefix exists")?;
        assert!(VorbisSetup::parse(id, shorter).is_err());
        let mut changed = packet.to_vec();
        if let Some(first) = changed.first_mut() {
            *first ^= 1;
        }
        assert!(VorbisSetup::parse(id, &changed).is_err());
        assert!(setup.packet_parser().packet_duration(&[]).is_err());
        Ok(())
    }

    proptest! {
        #[test]
        fn arbitrary_packets_never_panic(id in proptest::collection::vec(any::<u8>(), 0..128), setup in proptest::collection::vec(any::<u8>(), 0..4096), packet in proptest::collection::vec(any::<u8>(), 0..4096)) {
            if let Ok(mut parser) = VorbisSetup::parse(&id, &setup).map(|value| value.packet_parser()) {
                let _ = parser.packet_duration(&packet);
            }
        }
    }
}
