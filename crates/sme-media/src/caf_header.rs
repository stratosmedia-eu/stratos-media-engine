// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Justin Ruggles
// Copyright (c) 2009 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported CAF stream fields and chunk bounds, 2026-10-30.
// Derived from: ffmpeg/libavformat/cafdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/caf.c @ 1041abdc962f

use crate::limits::{MAX_INDEX_ENTRIES, MAX_METADATA_BOX_SIZE};
use crate::malformed::Malformed;

const MAX_CHUNKS: usize = 4096;

/// CAF audio fields selected by FFmpeg's description and chunk readers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CafHeader {
    /// Codec name selected from the CAF tag and LPCM flags.
    pub codec_name: &'static str,
    /// Sample rate after FFmpeg clips the description's IEEE-754 double to an int.
    pub sample_rate: u32,
    /// Channel count from the description chunk.
    pub channels: u32,
    /// Coded bit depth from the description chunk.
    pub bits_per_sample: u32,
    /// Bytes in a constant-size packet, or zero for variable packets.
    pub bytes_per_packet: u32,
    /// Frames in a constant-size packet, or zero when supplied by `pakt`.
    pub frames_per_packet: u32,
    /// Channel-layout tag from an optional `chan` chunk.
    pub channel_layout_tag: Option<u32>,
    /// Size of an optional bounded `kuki` chunk.
    pub cookie_size: Option<u64>,
    /// Packet-table count, if a `pakt` chunk was present.
    pub packet_count: Option<u64>,
    /// Data payload offset after the four-byte CAF edit count.
    pub data_offset: u64,
    /// Data payload size, or `None` when the chunk has an unknown size.
    pub data_size: Option<u64>,
}

/// FFmpeg's CAF probe: `caff`, version 1, and a 32-byte `desc` chunk first.
pub fn probe(data: &[u8]) -> bool {
    data.len() >= 20
        && data.get(..4) == Some(b"caff")
        && read_u16_at(data, 4) == Some(1)
        && data.get(8..12) == Some(b"desc")
        && read_u64_at(data, 12) == Some(32)
}

/// Parse bounded CAF chunks through `data`; audio prefixes return known fields; explicit channel descriptions are refused.
pub fn parse(data: &[u8]) -> Result<CafHeader, Malformed> {
    let mut cur = Cursor { data, position: 0 };
    if cur.take(4, "truncated CAF signature")? != b"caff" || cur.u16("truncated CAF version")? != 1 {
        return Err(cur.bad("invalid CAF signature or version"));
    }
    cur.u16("truncated CAF file flags")?;
    if cur.take(4, "truncated CAF desc tag")? != b"desc" || cur.u64("truncated CAF desc size")? != 32 {
        return Err(cur.bad("invalid CAF desc chunk"));
    }
    let sample_rate = sample_rate(f64::from_bits(cur.u64("truncated CAF sample rate")?))
        .ok_or_else(|| cur.bad("invalid CAF sample rate"))?;
    let tag: [u8; 4] = cur
        .take(4, "truncated CAF codec tag")?
        .try_into()
        .map_err(|_| cur.bad("invalid CAF codec tag"))?;
    let flags = cur.u32("truncated CAF format flags")?;
    let bytes_per_packet = signed_field(cur.u32("truncated CAF packet byte count")?, &cur)?;
    let frames_per_packet = signed_field(cur.u32("truncated CAF packet frame count")?, &cur)?;
    let channels = signed_field(cur.u32("truncated CAF channel count")?, &cur)?;
    let bits_per_sample = signed_field(cur.u32("truncated CAF sample width")?, &cur)?;
    if channels == 0 {
        return Err(cur.bad("CAF channel count is zero"));
    }
    let codec_name =
        codec_name(tag, flags, bits_per_sample).ok_or_else(|| cur.bad("unsupported CAF codec or sample format"))?;
    let mut header = CafHeader {
        codec_name,
        sample_rate,
        channels,
        bits_per_sample,
        bytes_per_packet,
        frames_per_packet,
        channel_layout_tag: None,
        cookie_size: None,
        packet_count: None,
        data_offset: 0,
        data_size: None,
    };
    let mut found_data = false;

    for _ in 0..MAX_CHUNKS {
        if cur.position == data.len() {
            break;
        }
        let chunk_tag: [u8; 4] = cur
            .take(4, "truncated CAF chunk tag")?
            .try_into()
            .map_err(|_| cur.bad("invalid CAF chunk tag"))?;
        let raw_size = cur.u64("truncated CAF chunk size")?;
        let size = i64::from_be_bytes(raw_size.to_be_bytes());
        if size < 0 {
            if chunk_tag == *b"data" {
                cur.u32("truncated CAF data edit count")?;
                header.data_offset =
                    u64::try_from(cur.position).map_err(|_| cur.bad("CAF data offset out of range"))?;
                found_data = true;
                break;
            }
            if found_data {
                break;
            }
            return Err(cur.bad("unknown-size CAF chunk before data"));
        }
        let size = u64::try_from(size).map_err(|_| cur.bad("CAF chunk size out of range"))?;
        if chunk_tag == *b"data" {
            if size < 4 {
                return Err(cur.bad("CAF data chunk is shorter than edit count"));
            }
            cur.u32("truncated CAF data edit count")?;
            header.data_offset = u64::try_from(cur.position).map_err(|_| cur.bad("CAF data offset out of range"))?;
            header.data_size = Some(size - 4);
            found_data = true;
            if !cur.skip_available(size - 4)? {
                break;
            }
        } else {
            if chunk_tag == *b"kuki" && size > MAX_METADATA_BOX_SIZE {
                return Err(cur.bad("CAF magic cookie exceeds limit"));
            }
            let payload = cur.chunk(size)?;
            match &chunk_tag {
                b"chan" => parse_chan(payload, &mut header)?,
                b"kuki" => {
                    validate_cookie(payload, codec_name, channels)?;
                    header.cookie_size = Some(size);
                }
                b"pakt" => {
                    header.packet_count = Some(parse_pakt(payload, bytes_per_packet, frames_per_packet)?);
                }
                _ => {}
            }
        }
    }
    if !found_data {
        return Err(cur.bad("CAF data chunk not found"));
    }
    Ok(header)
}

fn signed_field(value: u32, cur: &Cursor<'_>) -> Result<u32, Malformed> {
    i32::try_from(value).map_err(|_| cur.bad("CAF signed field is out of range"))?;
    Ok(value)
}

fn sample_rate(value: f64) -> Option<u32> {
    if value.is_nan() {
        return None;
    }
    let clipped = value.max(0.0).min(f64::from(i32::MAX));
    let bits = clipped.to_bits();
    let exponent = u16::try_from((bits >> 52) & 0x7ff).ok()?;
    if exponent == 0 {
        return Some(0);
    }
    let unbiased = i32::from(exponent) - 1023;
    if unbiased < 0 {
        return Some(0);
    }
    let mantissa = (1_u64 << 52) | (bits & ((1_u64 << 52) - 1));
    let integer = if unbiased <= 52 {
        mantissa >> u32::try_from(52 - unbiased).ok()?
    } else {
        mantissa.checked_shl(u32::try_from(unbiased - 52).ok()?)?
    };
    u32::try_from(integer).ok()
}

fn codec_name(tag: [u8; 4], flags: u32, bits: u32) -> Option<&'static str> {
    match &tag {
        b"lpcm" => crate::mp4::lpcm::codec(bits, (flags ^ 0x2) | 0x4).map(crate::mp4::lpcm::Codec::ffprobe_name),
        b"aac " | b"aacl" => Some("aac"),
        b"alac" => Some("alac"),
        b"opus" => Some("opus"),
        _ => None,
    }
}

fn parse_chan(payload: &[u8], header: &mut CafHeader) -> Result<(), Malformed> {
    if payload.len() < 12 {
        return Err(malformed(payload.len(), "truncated CAF chan chunk"));
    }
    let tag = be_u32(payload, 0)?;
    let descriptions = be_u32(payload, 8)?;
    if descriptions != 0 {
        return Err(malformed(8, "explicit CAF channel descriptions are unsupported"));
    }
    header.channel_layout_tag = Some(tag);
    Ok(())
}

fn validate_cookie(payload: &[u8], codec: &str, channels: u32) -> Result<(), Malformed> {
    match codec {
        "aac" if payload.len() < 4 => Err(malformed(payload.len(), "CAF AAC cookie is too short")),
        "alac" => {
            if payload.len() < 24 {
                return Err(malformed(payload.len(), "CAF ALAC cookie is too short"));
            }
            if payload.get(4..12) == Some(b"frmaalac") && payload.len() < 48 {
                return Err(malformed(payload.len(), "truncated CAF ALAC cookie"));
            }
            Ok(())
        }
        "opus" if channels > 2 => Err(malformed(0, "multichannel Opus in CAF is unsupported")),
        _ => Ok(()),
    }
}

fn parse_pakt(payload: &[u8], bytes_per_packet: u32, frames_per_packet: u32) -> Result<u64, Malformed> {
    let mut cur = Cursor {
        data: payload,
        position: 0,
    };
    let packets = cur.u64("truncated CAF packet count")?;
    cur.u64("truncated CAF valid frame count")?;
    cur.u32("truncated CAF priming count")?;
    cur.u32("truncated CAF remainder count")?;
    if packets > MAX_INDEX_ENTRIES || packets > u64::from(u32::try_from(i32::MAX / 16).unwrap_or(0)) {
        return Err(cur.bad("CAF packet count exceeds index limit"));
    }
    let entries_per_packet =
        (if bytes_per_packet == 0 { 1_u64 } else { 0 }) + (if frames_per_packet == 0 { 1_u64 } else { 0 });
    let minimum = packets
        .checked_mul(entries_per_packet)
        .ok_or_else(|| cur.bad("CAF packet table size overflow"))?;
    if minimum > u64::try_from(payload.len().saturating_sub(24)).unwrap_or(u64::MAX) {
        return Err(cur.bad("CAF packet table is truncated"));
    }
    Ok(packets)
}

fn be_u32(data: &[u8], offset: usize) -> Result<u32, Malformed> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| malformed(offset, "CAF field offset overflow"))?;
    let bytes: [u8; 4] = data
        .get(offset..end)
        .ok_or_else(|| malformed(data.len(), "truncated CAF channel field"))?
        .try_into()
        .map_err(|_| malformed(offset, "invalid CAF channel field"))?;
    Ok(u32::from_be_bytes(bytes))
}

fn read_u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    Some(u16::from_be_bytes(data.get(offset..end)?.try_into().ok()?))
}

fn read_u64_at(data: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    Some(u64::from_be_bytes(data.get(offset..end)?.try_into().ok()?))
}

fn malformed(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}

struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn take(&mut self, size: usize, reason: &'static str) -> Result<&[u8], Malformed> {
        let end = self.position.checked_add(size).ok_or_else(|| self.bad(reason))?;
        let bytes = self.data.get(self.position..end).ok_or_else(|| self.bad(reason))?;
        self.position = end;
        Ok(bytes)
    }
    fn u16(&mut self, reason: &'static str) -> Result<u16, Malformed> {
        Ok(u16::from_be_bytes(
            self.take(2, reason)?.try_into().map_err(|_| self.bad(reason))?,
        ))
    }
    fn u32(&mut self, reason: &'static str) -> Result<u32, Malformed> {
        Ok(u32::from_be_bytes(
            self.take(4, reason)?.try_into().map_err(|_| self.bad(reason))?,
        ))
    }
    fn u64(&mut self, reason: &'static str) -> Result<u64, Malformed> {
        Ok(u64::from_be_bytes(
            self.take(8, reason)?.try_into().map_err(|_| self.bad(reason))?,
        ))
    }
    fn chunk(&mut self, size: u64) -> Result<&[u8], Malformed> {
        let count = usize::try_from(size).map_err(|_| self.bad("CAF chunk size out of range"))?;
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| self.bad("CAF chunk end overflow"))?;
        let payload = self
            .data
            .get(self.position..end)
            .ok_or_else(|| self.bad("truncated CAF chunk"))?;
        self.position = end;
        Ok(payload)
    }
    fn skip_available(&mut self, size: u64) -> Result<bool, Malformed> {
        let count = usize::try_from(size).map_err(|_| self.bad("CAF data size out of range"))?;
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| self.bad("CAF data end overflow"))?;
        if end > self.data.len() {
            self.position = self.data.len();
            return Ok(false);
        }
        self.position = end;
        Ok(true)
    }
    fn bad(&self, reason: &'static str) -> Malformed {
        malformed(self.position, reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PCM: &[u8] = include_bytes!("../tests/fixtures/caf/pcm_44100.caf");
    const ALAC: &[u8] = include_bytes!("../tests/fixtures/caf/alac_48000.caf");
    const AAC: &[u8] = include_bytes!("../tests/fixtures/caf/aac_44100.caf");

    #[test]
    fn fixtures_match_codec_fields_and_chunk_bounds() {
        assert!(probe(PCM));
        let pcm = parse(PCM).expect("reference PCM CAF");
        assert_eq!(
            (pcm.codec_name, pcm.sample_rate, pcm.channels, pcm.bits_per_sample),
            ("pcm_s16le", 44_100, 1, 16)
        );
        assert_eq!(
            (pcm.bytes_per_packet, pcm.frames_per_packet, pcm.data_size),
            (2, 1, Some(8_820))
        );
        let alac = parse(ALAC).expect("reference ALAC CAF");
        assert_eq!((alac.codec_name, alac.sample_rate, alac.channels), ("alac", 48_000, 2));
        assert_eq!((alac.cookie_size, alac.packet_count), (Some(48), Some(3)));
        let aac = parse(AAC).expect("hand-built AAC CAF");
        assert_eq!((aac.codec_name, aac.sample_rate, aac.channels), ("aac", 44_100, 1));
        assert_eq!((aac.cookie_size, aac.packet_count), (Some(46), Some(1)));
    }

    #[test]
    fn malformed_headers_cookies_and_packet_tables_are_refused() {
        assert!(!probe(b"caff"));
        assert!(!probe(b"nope\0\x01\0\0desc\0\0\0\0\0\0\0\x20"));
        for end in [0, 7, 8, 19, 51, 52, 60, 75, 90] {
            assert!(parse(&PCM[..end]).is_err(), "accepted CAF prefix ending at {end}");
        }
        assert!(parse(&PCM[..130]).is_ok());
        let mut broken = AAC.to_vec();
        broken[60..64].copy_from_slice(&3_u32.to_be_bytes());
        assert!(parse(&broken).is_err());
        let mut broken = ALAC.to_vec();
        broken[84..88].copy_from_slice(&0_u32.to_be_bytes());
        assert!(parse(&broken).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = probe(&data);
            let _ = parse(&data);
        }
    }
}
