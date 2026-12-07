// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Ian Caulfield
// Copyright (c) 2007-2008 Ian Caulfield
// Copyright (c) 2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2008 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported TrueHD major-sync metadata parsing.
// Derived from: ffmpeg/libavcodec/mlp_parse.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mlp_parse.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mlp.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mlpdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/channel_layout.h @ 1041abdc962f

//! Parses the checked TrueHD major-sync header used for sample rate and channel layout discovery.

use crate::malformed::Malformed;

const TRUEHD_SYNC_WORD: u32 = 0xf872_6fba;
const TRUEHD_STREAM_TYPE: u32 = 0xba;
const MIN_MAJOR_SYNC_BYTES: usize = 28;
/// At most 15 extension words add 2 + 2*15 bytes to the 28-byte base header.
const MAX_MAJOR_SYNC_BYTES: usize = MIN_MAJOR_SYNC_BYTES + 2 + 2 * 15;
const THD_CHANNEL_COUNTS: [u8; 13] = [2, 1, 1, 2, 2, 2, 2, 1, 1, 2, 2, 1, 1];
const THD_CHANNEL_LAYOUTS: [u64; 13] = [
    (1 << 0) | (1 << 1),
    1 << 2,
    1 << 3,
    (1 << 9) | (1 << 10),
    (1 << 12) | (1 << 14),
    (1 << 6) | (1 << 7),
    (1 << 4) | (1 << 5),
    1 << 8,
    1 << 11,
    (1 << 33) | (1 << 34),
    (1 << 30) | (1 << 31),
    1 << 13,
    1 << 35,
];
const AV_CH_LAYOUT_MONO: u64 = 1 << 2;

/// TrueHD fields from a validated major-sync header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MlpHeader {
    /// TrueHD major-sync sample rate in hertz.
    pub sample_rate: u32,
    /// Number of channels in the reported presentation.
    pub channels: u8,
    /// FFmpeg-compatible channel-layout mask for the reported presentation.
    pub channel_layout: u64,
    /// TrueHD stream-1 channel count and layout from the major-sync arrangement.
    pub stream1_channels: u8,
    /// TrueHD stream-1 layout mask.
    pub stream1_layout: u64,
    /// TrueHD stream-2 channel count and layout from the major-sync arrangement.
    pub stream2_channels: u8,
    /// TrueHD stream-2 layout mask.
    pub stream2_layout: u64,
    /// Number of substreams signalled in the major-sync header.
    pub num_substreams: u8,
    /// Major-sync header size including optional extension words.
    pub header_size: usize,
}

fn malformed(offset: u64, reason: &'static str) -> Malformed {
    Malformed::new(offset, reason)
}

fn read_bits(bytes: &[u8], cursor: &mut usize, count: u8) -> Result<u32, Malformed> {
    let start = *cursor;
    let end = start.checked_add(usize::from(count)).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "TrueHD bit offset overflow",
        )
    })?;
    let total_bits = bytes.len().checked_mul(8).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "TrueHD header size overflow",
        )
    })?;
    if end > total_bits {
        return Err(malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated TrueHD major-sync header",
        ));
    }
    let mut value = 0_u32;
    for bit_position in start..end {
        let byte_index = bit_position / 8;
        let bit_index = 7 - (bit_position % 8);
        let bit = bytes.get(byte_index).copied().ok_or_else(|| {
            malformed(
                u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                "truncated TrueHD header",
            )
        })? >> bit_index
            & 1;
        value = (value << 1) | u32::from(bit);
    }
    *cursor = end;
    Ok(value)
}

fn skip_bits(bytes: &[u8], cursor: &mut usize, count: usize) -> Result<(), Malformed> {
    let end = cursor.checked_add(count).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "TrueHD bit offset overflow",
        )
    })?;
    let total_bits = bytes.len().checked_mul(8).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "TrueHD header size overflow",
        )
    })?;
    if end > total_bits {
        return Err(malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated TrueHD major-sync header",
        ));
    }
    *cursor = end;
    Ok(())
}

fn crc16_mlp(bytes: &[u8]) -> u16 {
    let mut crc = 0_u16;
    for byte in bytes {
        let lookup = usize::from(crc & 0x00ff) ^ usize::from(*byte);
        let mut table_entry = u32::try_from(lookup).unwrap_or(0) << 24;
        for _ in 0..8 {
            table_entry = (table_entry << 1) ^ (0x002d_0000 & 0_u32.wrapping_sub(table_entry >> 31));
        }
        let table_value = u16::try_from(table_entry.swap_bytes() & 0xffff).unwrap_or(0);
        crc = table_value ^ (crc >> 8);
    }
    crc
}

fn checksum_valid(bytes: &[u8], header_size: usize) -> Result<bool, Malformed> {
    let crc_len = header_size
        .checked_sub(4)
        .ok_or_else(|| malformed(0, "invalid TrueHD major-sync size"))?;
    let crc_bytes = bytes.get(..crc_len).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated TrueHD checksum",
        )
    })?;
    let stored_partial = u16::from_le_bytes(
        bytes
            .get(crc_len..crc_len + 2)
            .ok_or_else(|| {
                malformed(
                    u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                    "truncated TrueHD checksum",
                )
            })?
            .try_into()
            .map_err(|_| {
                malformed(
                    u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                    "truncated TrueHD checksum",
                )
            })?,
    );
    let checksum_offset = header_size
        .checked_sub(2)
        .ok_or_else(|| malformed(0, "invalid TrueHD major-sync size"))?;
    let stored_checksum = u16::from_le_bytes(
        bytes
            .get(checksum_offset..header_size)
            .ok_or_else(|| {
                malformed(
                    u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                    "truncated TrueHD checksum",
                )
            })?
            .try_into()
            .map_err(|_| {
                malformed(
                    u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                    "truncated TrueHD checksum",
                )
            })?,
    );
    Ok(crc16_mlp(crc_bytes) ^ stored_partial == stored_checksum)
}

fn truehd_channels(channel_map: u32) -> u8 {
    THD_CHANNEL_COUNTS
        .iter()
        .enumerate()
        .fold(0_u8, |count, (index, channels)| {
            if channel_map & (1_u32 << index) != 0 {
                count.saturating_add(*channels)
            } else {
                count
            }
        })
}

fn truehd_layout(channel_map: u32) -> u64 {
    THD_CHANNEL_LAYOUTS
        .iter()
        .enumerate()
        .fold(0_u64, |layout, (index, channel)| {
            if channel_map & (1_u32 << index) != 0 {
                layout | *channel
            } else {
                layout
            }
        })
}

/// Parse and checksum one TrueHD major-sync header.
pub fn parse(bytes: &[u8]) -> Result<MlpHeader, Malformed> {
    let base = bytes.get(..MIN_MAJOR_SYNC_BYTES).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated TrueHD major-sync header",
        )
    })?;
    let sync_word = u32::from_be_bytes(
        base.get(..4)
            .ok_or_else(|| malformed(0, "truncated TrueHD sync word"))?
            .try_into()
            .map_err(|_| malformed(0, "truncated TrueHD sync word"))?,
    );
    if sync_word != TRUEHD_SYNC_WORD {
        return Err(malformed(0, "invalid TrueHD major-sync sync word"));
    }
    let has_extension = base.get(25).copied().unwrap_or(0) & 1 != 0;
    let extension_words = if has_extension {
        usize::from(base.get(26).copied().unwrap_or(0) >> 4)
    } else {
        0
    };
    let extension_bytes = extension_words
        .checked_mul(2)
        .and_then(|bytes| bytes.checked_add(if has_extension { 2 } else { 0 }))
        .ok_or_else(|| malformed(25, "TrueHD extension size overflow"))?;
    let header_size = MIN_MAJOR_SYNC_BYTES
        .checked_add(extension_bytes)
        .ok_or_else(|| malformed(25, "TrueHD major-sync size overflow"))?;
    if header_size > MAX_MAJOR_SYNC_BYTES {
        return Err(malformed(25, "TrueHD major-sync header exceeds the format limit"));
    }
    let header = bytes.get(..header_size).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated TrueHD major-sync extension",
        )
    })?;
    if !checksum_valid(header, header_size)? {
        return Err(malformed(
            u64::try_from(header_size - 2).unwrap_or(u64::MAX),
            "TrueHD major-sync checksum mismatch",
        ));
    }

    let mut cursor = 0_usize;
    let signature = read_bits(header, &mut cursor, 24)?;
    let stream_type = read_bits(header, &mut cursor, 8)?;
    if signature != 0x00f8_726f || stream_type != TRUEHD_STREAM_TYPE {
        return Err(malformed(0, "invalid TrueHD major-sync signature"));
    }
    let rate_code = read_bits(header, &mut cursor, 4)?;
    let sample_rate = if rate_code == 0x0f {
        0
    } else {
        let base_rate = if rate_code & 8 != 0 { 44_100_u32 } else { 48_000_u32 };
        base_rate
            .checked_shl(rate_code & 7)
            .ok_or_else(|| malformed(4, "TrueHD sample rate overflow"))?
    };
    if sample_rate == 0 {
        return Err(malformed(4, "invalid TrueHD sample rate"));
    }
    skip_bits(header, &mut cursor, 4)?;
    let _modifier_stream0 = read_bits(header, &mut cursor, 2)?;
    let _modifier_stream1 = read_bits(header, &mut cursor, 2)?;
    let arrangement_stream1 = read_bits(header, &mut cursor, 5)?;
    let stream1_channels = truehd_channels(arrangement_stream1);
    let stream1_layout = truehd_layout(arrangement_stream1);
    let _modifier_stream2 = read_bits(header, &mut cursor, 2)?;
    let arrangement_stream2 = read_bits(header, &mut cursor, 13)?;
    let stream2_channels = truehd_channels(arrangement_stream2);
    let stream2_layout = truehd_layout(arrangement_stream2);
    skip_bits(header, &mut cursor, 48)?;
    let _is_vbr = read_bits(header, &mut cursor, 1)?;
    let _peak_bitrate = read_bits(header, &mut cursor, 15)?;
    let num_substreams = u8::try_from(read_bits(header, &mut cursor, 4)?)
        .map_err(|_| malformed(15, "invalid TrueHD substream count"))?;
    if num_substreams == 0 {
        return Err(malformed(15, "invalid TrueHD substream count"));
    }

    let (channels, channel_layout) = if num_substreams == 1 && stream1_channels == 1 && stream2_channels == 1 {
        (1, AV_CH_LAYOUT_MONO)
    } else if num_substreams == 2 || (num_substreams > 2 && stream2_layout != 0) {
        (stream2_channels, stream2_layout)
    } else {
        (stream1_channels, stream1_layout)
    };

    Ok(MlpHeader {
        sample_rate,
        channels,
        channel_layout,
        stream1_channels,
        stream1_layout,
        stream2_channels,
        stream2_layout,
        num_substreams,
        header_size,
    })
}

impl MlpHeader {
    /// ffprobe's `channel_layout` for the presentation FFmpeg's TrueHD decoder reports, for the masks measured against
    /// the reference (2026-10-26: mono, stereo, 5.0(side), 5.1(side)); `None` for any other mask.
    pub fn ffprobe_layout(&self) -> Option<&'static str> {
        match self.channel_layout {
            0x4 => Some("mono"),
            0x3 => Some("stereo"),
            0x607 => Some("5.0(side)"),
            0x60f => Some("5.1(side)"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MIN_MAJOR_SYNC_BYTES, MlpHeader, TRUEHD_SYNC_WORD, parse};

    const TRUEHD_MKV: &[u8] = include_bytes!("../tests/fixtures/h264_truehd.mkv");

    fn first_major_sync(bytes: &[u8]) -> &[u8] {
        let signature = TRUEHD_SYNC_WORD.to_be_bytes();
        let offset = bytes
            .windows(signature.len())
            .position(|window| window == signature)
            .expect("fixture contains a TrueHD major-sync header");
        bytes.get(offset..).expect("major sync begins within fixture")
    }

    #[test]
    fn truehd_major_sync_matches_ffprobe_fields() {
        assert_eq!(
            parse(first_major_sync(TRUEHD_MKV)).expect("valid TrueHD major sync"),
            MlpHeader {
                sample_rate: 48_000,
                channels: 1,
                channel_layout: 1 << 2,
                stream1_channels: 1,
                stream1_layout: 1 << 2,
                stream2_channels: 1,
                stream2_layout: 1 << 2,
                num_substreams: 1,
                header_size: MIN_MAJOR_SYNC_BYTES,
            }
        );
    }

    #[test]
    fn truncated_mutated_and_bad_checksum_headers_are_rejected() {
        let header = first_major_sync(TRUEHD_MKV)
            .get(..MIN_MAJOR_SYNC_BYTES)
            .expect("fixture has a complete major sync");
        for length in 0..MIN_MAJOR_SYNC_BYTES {
            assert!(parse(header.get(..length).expect("valid prefix")).is_err());
        }
        for offset in [0, 3] {
            let mut mutated = header.to_vec();
            if let Some(byte) = mutated.get_mut(offset) {
                *byte ^= 1;
            }
            assert!(parse(&mutated).is_err());
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse(&bytes);
        }
    }
}
