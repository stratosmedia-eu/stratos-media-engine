// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2003 Michael Niedermayer
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2008 Peter Ross
// Derived from: ffmpeg/libavcodec/ac3_parser.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3_parser_internal.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3defs.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3tab.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3_channel_layout_tab.h @ 1041abdc962f
// Derived from: ffmpeg/libavutil/channel_layout.h @ 1041abdc962f
// Derived from: ffmpeg/libavutil/channel_layout.c @ 1041abdc962f
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2003 Michael Niedermayer
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2008 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported to Rust, checked sync header fields, 2026-10-23.
//! AC-3 and E-AC-3 sync headers through LFE, without decoding BSI metadata or frame payloads.
use crate::malformed::Malformed;
// Seven bytes cover every AC-3 coding mode; fixed input work also bounds the bit reader.
const HEADER_BYTES: usize = 7;

fn file_offset(offset: usize) -> u64 {
    u64::try_from(offset).unwrap_or(u64::MAX)
}
// E-AC-3 BSI through a dependent channel map needs at most five bytes beyond the sync header.
const BSI_BYTES: usize = 12;
// Derived from: ffmpeg/libavcodec/ac3tab.c @ 1041abdc962f
const FRAME_WORDS: [[u32; 3]; 38] = [
    [64, 69, 96],
    [64, 70, 96],
    [80, 87, 120],
    [80, 88, 120],
    [96, 104, 144],
    [96, 105, 144],
    [112, 121, 168],
    [112, 122, 168],
    [128, 139, 192],
    [128, 140, 192],
    [160, 174, 240],
    [160, 175, 240],
    [192, 208, 288],
    [192, 209, 288],
    [224, 243, 336],
    [224, 244, 336],
    [256, 278, 384],
    [256, 279, 384],
    [320, 348, 480],
    [320, 349, 480],
    [384, 417, 576],
    [384, 418, 576],
    [448, 487, 672],
    [448, 488, 672],
    [512, 557, 768],
    [512, 558, 768],
    [640, 696, 960],
    [640, 697, 960],
    [768, 835, 1152],
    [768, 836, 1152],
    [896, 975, 1344],
    [896, 976, 1344],
    [1024, 1114, 1536],
    [1024, 1115, 1536],
    [1152, 1253, 1728],
    [1152, 1254, 1728],
    [1280, 1393, 1920],
    [1280, 1394, 1920],
];
// Derived from: ffmpeg/libavcodec/ac3tab.c @ 1041abdc962f
const RATES: [u32; 3] = [48000, 44100, 32000];
// Derived from: ffmpeg/libavcodec/ac3tab.c @ 1041abdc962f
const BIT_RATES: [u32; 19] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
];
// Derived from: ffmpeg/libavcodec/ac3tab.c @ 1041abdc962f
const CHANNELS: [u32; 8] = [2, 1, 2, 3, 3, 4, 4, 5];
// Derived from: ffmpeg/libavcodec/ac3_parser.c @ 1041abdc962f
const BLOCKS: [u32; 4] = [1, 2, 3, 6];
// Derived from: ffmpeg/libavcodec/ac3_channel_layout_tab.h @ 1041abdc962f
// Derived from: ffmpeg/libavutil/channel_layout.h @ 1041abdc962f
const LAYOUTS: [u32; 8] = [3, 4, 3, 7, 0x103, 0x107, 0x603, 0x607];
/// Typed sync information. Frame metadata, dependent channel maps and CRC are not interpreted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ac3Header {
    /// Validated 0x0b77 sync word.
    pub sync_word: u32,
    /// AC-3 (0..=10) or E-AC-3 (11..=16) bitstream identifier.
    pub bitstream_id: u32,
    /// Sampling frequency in Hz.
    pub sample_rate: u32,
    /// Complete frame size in bytes, not a promise that the input contains its payload.
    pub frame_size: u32,
    /// Bit rate in bits per second.
    pub bit_rate: u32,
    /// Audio coding mode (acmod).
    pub channel_mode: u32,
    /// Low-frequency-effects channel present.
    pub lfe: bool,
    /// Channel count from acmod plus LFE (excluding dependent channel maps).
    pub channels: u32,
    /// Native speaker mask for the sync header's channels.
    pub channel_layout_mask: u32,
    /// E-AC-3 frame type; absent for AC-3.
    pub frame_type: Option<u32>,
    /// E-AC-3 substream identifier; absent for AC-3.
    pub substream_id: Option<u32>,
    /// Optional 16-bit custom channel map from a dependent E-AC-3 frame.
    pub channel_map: Option<u16>,
    /// Audio blocks in this sync frame.
    pub num_blocks: u32,
}
impl Ac3Header {
    /// FFprobe names for standard layouts; other masks remain available as channel_layout_mask.
    pub fn channel_layout(&self) -> Option<&'static str> {
        match self.channel_layout_mask {
            4 => Some("mono"),
            3 => Some("stereo"),
            0xb => Some("2.1"),
            7 => Some("3.0"),
            0xf => Some("3.1"),
            0x103 => Some("3.0(back)"),
            0x107 => Some("4.0"),
            0x10f => Some("4.1"),
            0x603 => Some("quad(side)"),
            0x607 => Some("5.0(side)"),
            0x60f => Some("5.1(side)"),
            _ => None,
        }
    }
}
struct Bits<'a> {
    bytes: &'a [u8],
    bit: usize,
}
impl Bits<'_> {
    fn read(&mut self, count: usize) -> Result<u32, Malformed> {
        let error = Malformed::new(file_offset(self.bytes.len()), "truncated sync header");
        let end = self.bit.checked_add(count).ok_or(error)?;
        if end > self.bytes.len() * 8 {
            return Err(error);
        }
        let mut value = 0;
        while self.bit < end {
            let byte = self.bytes.get(self.bit / 8).ok_or(error)?;
            value = (value << 1) | u32::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        Ok(value)
    }
}
fn table(values: &[u32], index: u32, offset: u64, reason: &'static str) -> Result<u32, Malformed> {
    values
        .get(index as usize)
        .copied()
        .ok_or(Malformed::new(offset, reason))
}
// The second column of FFmpeg's ff_eac3_custom_channel_map_locations, reduced to its bit masks.
fn eac3_channel_map_layout(channel_map: u32) -> u64 {
    const LOCATIONS: [u64; 16] = [
        1 << 0,
        1 << 2,
        1 << 1,
        1 << 9,
        1 << 10,
        (1 << 6) | (1 << 7),
        (1 << 4) | (1 << 5),
        1 << 8,
        1 << 11,
        (1 << 12) | (1 << 13),
        (1 << 14) | (1 << 15),
        (1 << 16) | (1 << 17),
        1 << 18,
        (1 << 19) | (1 << 20),
        1 << 21,
        1 << 3,
    ];
    let mut layout = 0u64;
    for (index, location) in LOCATIONS.iter().enumerate() {
        let mask = 1u32 << (15 - index);
        if channel_map & mask != 0 {
            layout |= location;
        }
    }
    layout
}

/// Reads the seven-byte sync header and bounded E-AC-3 BSI needed for the specified validation rules.
pub fn parse(bytes: &[u8]) -> Result<Ac3Header, Malformed> {
    if bytes.len() < HEADER_BYTES {
        return Err(Malformed::new(file_offset(bytes.len()), "truncated sync header"));
    }
    let bytes = bytes
        .get(..bytes.len().min(BSI_BYTES))
        .ok_or(Malformed::new(0, "truncated sync header"))?;
    let mut b = Bits { bytes, bit: 0 };
    let sync_word = b.read(16)?;
    if sync_word != 0x0b77 {
        return Err(Malformed::new(0, "missing AC-3 sync word"));
    }
    let bitstream_id = u32::from(*bytes.get(5).ok_or(Malformed::new(5, "truncated bitstream id"))? >> 3);
    if bitstream_id > 16 {
        return Err(Malformed::new(5, "reserved bitstream id"));
    }
    let mut h = Ac3Header {
        sync_word,
        bitstream_id,
        sample_rate: 0,
        frame_size: 0,
        bit_rate: 0,
        channel_mode: 0,
        lfe: false,
        channels: 0,
        channel_layout_mask: 0,
        frame_type: None,
        substream_id: None,
        channel_map: None,
        num_blocks: 6,
    };
    let arithmetic = Malformed::new(4, "sync header arithmetic overflow");
    if bitstream_id <= 10 {
        b.read(16)?; // CRC1 is present but not verified by a header inspector.
        let rate_code = b.read(2)?;
        let rate = table(&RATES, rate_code, 4, "reserved sample rate code")?;
        let size_code = b.read(6)?;
        let row = FRAME_WORDS
            .get(size_code as usize)
            .ok_or(Malformed::new(4, "reserved frame size code"))?;
        h.frame_size = table(row, rate_code, 4, "reserved sample rate code")?
            .checked_mul(2)
            .ok_or(arithmetic)?;
        let shift = bitstream_id.saturating_sub(8); // validated bsid bounds shift to 0..=2.
        h.sample_rate = rate >> shift;
        h.bit_rate = table(&BIT_RATES, size_code / 2, 4, "reserved bit rate code")?
            .checked_mul(1000)
            .ok_or(arithmetic)?
            >> shift;
        b.read(8)?; // bsid (already inspected) and bsmod.
        h.channel_mode = b.read(3)?;
        if h.channel_mode == 2 {
            b.read(2)?;
        } else {
            if h.channel_mode & 1 != 0 && h.channel_mode != 1 {
                b.read(2)?;
            }
            if h.channel_mode & 4 != 0 {
                b.read(2)?;
            }
        }
        h.lfe = b.read(1)? != 0;
    } else {
        let frame_type = b.read(2)?;
        if frame_type == 3 {
            return Err(Malformed::new(2, "reserved E-AC-3 frame type"));
        }
        h.frame_type = Some(frame_type);
        h.substream_id = Some(b.read(3)?);
        h.frame_size = b
            .read(11)?
            .checked_add(1)
            .and_then(|v| v.checked_mul(2))
            .ok_or(arithmetic)?;
        if h.frame_size < HEADER_BYTES as u32 {
            return Err(Malformed::new(2, "E-AC-3 frame smaller than header"));
        }
        let rate_code = b.read(2)?;
        if rate_code == 3 {
            h.sample_rate = table(&RATES, b.read(2)?, 4, "reserved reduced sample rate code")? / 2;
        } else {
            h.sample_rate = table(&RATES, rate_code, 4, "reserved sample rate code")?;
            h.num_blocks = table(&BLOCKS, b.read(2)?, 4, "invalid block count")?;
        }
        h.channel_mode = b.read(3)?;
        h.lfe = b.read(1)? != 0;
        if h.substream_id != Some(0) {
            return Err(Malformed::new(2, "nonzero E-AC-3 substream id"));
        }
        let samples = h.num_blocks.checked_mul(256).ok_or(arithmetic)?;
        h.bit_rate = h
            .frame_size
            .checked_mul(8)
            .and_then(|v| v.checked_mul(h.sample_rate))
            .and_then(|v| v.checked_div(samples))
            .ok_or(arithmetic)?;
    }
    if bitstream_id > 10 {
        b.read(5)?; // skip bitstream id, already read from the sync header
        for _ in 0..if h.channel_mode == 0 { 2 } else { 1 } {
            b.read(5)?; // dialog normalization
            if b.read(1)? != 0 {
                b.read(8)?; // compression gain
            }
        }
        if h.frame_type == Some(1) && b.read(1)? != 0 {
            let channel_map = b.read(16)?;
            h.channel_map = Some(
                u16::try_from(channel_map)
                    .map_err(|_| Malformed::new(file_offset(b.bit / 8), "invalid dependent channel map"))?,
            );
            let layout = eac3_channel_map_layout(channel_map);
            if layout.count_ones() > 16 {
                return Err(Malformed::new(
                    file_offset(b.bit / 8),
                    "dependent channel map exceeds 16 channels",
                ));
            }
        }
    }
    h.channels = table(&CHANNELS, h.channel_mode, 6, "invalid channel mode")? + u32::from(h.lfe);
    h.channel_layout_mask = table(&LAYOUTS, h.channel_mode, 6, "invalid channel mode")? | if h.lfe { 8 } else { 0 };
    Ok(h)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncated_header_errors_point_at_the_first_missing_byte() {
        let header = [0x0b, 0x77, 0, 0, 0, 0, 0];
        for length in 0..HEADER_BYTES {
            let error = parse(header.get(..length).expect("valid prefix")).expect_err("short sync header");
            assert_eq!(error.offset, file_offset(length), "input length {length}");
        }

        let mut bits = Bits { bytes: &[0], bit: 7 };
        let error = bits.read(2).expect_err("read crosses input boundary");
        assert_eq!(error.offset, 1);
    }

    #[test]
    fn layout_and_channel_tables_agree() {
        for (channels, mask) in CHANNELS.iter().zip(LAYOUTS) {
            assert_eq!(*channels, mask.count_ones());
        }
    }
    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let mut synced = vec![0x0b, 0x77];
            synced.extend_from_slice(&bytes);
            let _ = parse(&synced);
        }
    }
}
