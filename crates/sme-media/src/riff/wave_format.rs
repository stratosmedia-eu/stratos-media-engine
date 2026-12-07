// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000 Fabrice Bellard
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// copyright (c) 2000 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust with FFmpeg fmt parity corrections, 2026-10-24.
// Derived from: ffmpeg/libavformat/riffdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/riff.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/riff.h @ 1041abdc962f
// Derived from: ffmpeg/libavformat/utils.c @ 1041abdc962f

//! Little-endian WAVEFORMATEX and WAVEFORMATEXTENSIBLE payloads (without RIFF headers).
use crate::malformed::Malformed;

/// The parser receives one RIFF `fmt ` chunk payload; cap it at the shared 64 MiB metadata-chunk limit.
const MAX_FMT_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;

/// Parsed `fmt ` fields. Unknown tags/GUIDs retain their metadata with no codec name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveFormat<'a> {
    /// Original 16-bit format tag.
    pub format_tag: u16,
    /// Channel count as stored in the WAVEFORMAT fields.
    pub channels: u16,
    /// Sampling frequency in Hz, validated as nonzero.
    pub sample_rate: u32,
    /// Average bytes per second.
    pub byte_rate: u32,
    /// Bytes in an interleaved sample block.
    pub block_align: u16,
    /// Container sample width, before a valid-bit override.
    pub bits_per_sample: u16,
    /// Codec-specific bytes, excluding the extensible header.
    pub extra_data: &'a [u8],
    /// Extensible valid-bit count (zero means use the container width).
    pub valid_bits: Option<u16>,
    /// Extensible speaker mask, retained even when it disagrees with the channel count.
    pub channel_mask: Option<u32>,
    /// Raw wire-order extensible sub-format GUID.
    pub sub_format_guid: Option<[u8; 16]>,
    /// FFprobe codec name, when identified by the supported tag subset.
    pub codec_name: Option<&'static str>,
    /// FFprobe hexadecimal codec tag; extensible standard GUIDs supply this tag.
    pub codec_tag: String,
}
impl WaveFormat<'_> {
    /// Common mask names; a zero, unknown or count-mismatched mask is unresolved.
    pub fn channel_layout(&self) -> Option<&'static str> {
        let mask = self.channel_mask?;
        if mask.count_ones() != u32::from(self.channels) {
            return None;
        }
        match mask {
            4 => Some("mono"),
            3 => Some("stereo"),
            0x3f => Some("5.1"),
            0x60f => Some("5.1(side)"),
            _ => None,
        }
    }
}
fn field<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], Malformed> {
    let end = offset
        .checked_add(N)
        .ok_or(Malformed::new(offset as u64, "format offset overflow"))?;
    bytes
        .get(offset..end)
        .and_then(|v| v.try_into().ok())
        .ok_or(Malformed::new(offset as u64, "truncated wave format"))
}
fn word(bytes: &[u8], offset: usize) -> Result<u16, Malformed> {
    Ok(u16::from_le_bytes(field(bytes, offset)?))
}
fn dword(bytes: &[u8], offset: usize) -> Result<u32, Malformed> {
    Ok(u32::from_le_bytes(field(bytes, offset)?))
}
fn codec(tag: u32, bits: u16) -> Option<&'static str> {
    match tag {
        1 => match bits {
            1..=8 => Some("pcm_u8"),
            9..=16 => Some("pcm_s16le"),
            17..=24 => Some("pcm_s24le"),
            25..=32 => Some("pcm_s32le"),
            57..=64 => Some("pcm_s64le"),
            _ => None,
        },
        3 => match bits {
            32 => Some("pcm_f32le"),
            64 => Some("pcm_f64le"),
            _ => None,
        },
        0x55 => Some("mp3"),
        0xff | 0x1600 | 0x1601 => Some("aac"),
        0x2000 => Some("ac3"),
        0x2001 => Some("dts"),
        0xf1ac => Some("flac"),
        _ => None,
    }
}
// riff.h's three accepted base GUID tails; the leading DWORD is the format tag.
const BASES: [[u8; 12]; 3] = [
    [0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71],
    [0x21, 7, 0xd3, 0x11, 0x86, 0x44, 0xc8, 0xc1, 0xca, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa],
];
// riff.c ff_codec_wav_guids: the non-base AC-3 sub-format.
const AC3_GUID: [u8; 16] = [
    0x2c, 0x80, 0x6d, 0xe0, 0x46, 0xdb, 0xcf, 0x11, 0xb4, 0xd1, 0, 0x80, 0x5f, 0x6c, 0xbb, 0xea,
];
/// Parses a little-endian fmt payload, matching FFmpeg's accepted chunk sizes and cbSize clamping.
pub fn parse(bytes: &[u8]) -> Result<WaveFormat<'_>, Malformed> {
    if bytes.len() > MAX_FMT_PAYLOAD_BYTES {
        return Err(Malformed::new(0, "wave format exceeds the metadata chunk limit"));
    }
    if bytes.len() < 14 {
        return Err(Malformed::new(0, "wave format shorter than 14 bytes"));
    }
    let format_tag = word(bytes, 0)?;
    // riffdec.c:110-116 reads channels and block_align without rejecting zero; only sample_rate <= 0
    // is rejected (riffdec.c:196-200). A zero channel count sets par->ch_layout.nb_channels = 0
    // with order AV_CHANNEL_ORDER_UNSPEC (riffdec.c:211-216) and returns 0 (success).
    let channels = word(bytes, 2)?;
    let sample_rate = dword(bytes, 4)?;
    let byte_rate = dword(bytes, 8)?;
    let block_align = word(bytes, 12)?;
    // riffdec.c reads 16 bits whenever the chunk is not exactly 14 bytes; a 15-byte fmt payload has a zero RIFF pad byte.
    let bits_per_sample = if bytes.len() == 14 { 8 } else { word_or_zero(bytes, 14) };
    if sample_rate == 0 {
        return Err(Malformed::new(4, "zero sample rate"));
    }

    let mut tag = if format_tag == 0xfffe { 0 } else { u32::from(format_tag) };
    let (mut valid_bits, mut channel_mask, mut sub_format_guid) = (None, None, None);
    let mut codec_bits = bits_per_sample;
    let mut extra_start = bytes.len();
    let mut extra_end = bytes.len();

    // ff_get_wav_header: the 0x0165 tag bypasses the WAVEFORMATEX cbSize branch.
    if bytes.len() >= 18 && format_tag != 0x0165 {
        let declared = usize::from(word(bytes, 16)?);
        let available = bytes.len().saturating_sub(18);
        let cb_size = available.min(declared);
        extra_start = 18;
        extra_end = 18usize
            .checked_add(cb_size)
            .ok_or(Malformed::new(16, "extra size overflow"))?;

        // riffdec.c:146-151; the extension only exists when the clamped cbSize is large enough.
        if format_tag == 0xfffe && cb_size >= 22 {
            let valid = word(bytes, 18)?;
            valid_bits = Some(valid);
            if valid != 0 {
                codec_bits = valid;
            }
            channel_mask = Some(dword(bytes, 20)?);
            let guid = field::<16>(bytes, 24)?;
            tag = if BASES.iter().any(|base| guid.get(4..) == Some(base.as_slice())) {
                dword(&guid, 0)?
            } else {
                0
            };
            sub_format_guid = Some(guid);
            extra_start = 40;
        } else if format_tag == 0x1610 && cb_size >= 12 {
            // HEAACWAVEFORMAT's 12-byte prefix precedes codec extradata (riffdec.c:152-165).
            extra_start = 30;
        }
    }

    let extra_data = bytes
        .get(extra_start..extra_end)
        .ok_or(Malformed::new(extra_start as u64, "truncated extra data"))?;
    Ok(WaveFormat {
        format_tag,
        channels,
        sample_rate,
        byte_rate,
        block_align,
        bits_per_sample,
        extra_data,
        valid_bits,
        channel_mask,
        sub_format_guid,
        codec_name: if sub_format_guid == Some(AC3_GUID) {
            Some("ac3")
        } else {
            codec(tag, codec_bits)
        },
        codec_tag: format!("0x{tag:04x}"),
    })
}

fn word_or_zero(bytes: &[u8], offset: usize) -> u16 {
    let low = match bytes.get(offset) {
        Some(value) => *value,
        None => 0,
    };
    let high_offset = offset.saturating_add(1);
    let high = match bytes.get(high_offset) {
        Some(value) => *value,
        None => 0,
    };
    u16::from_le_bytes([low, high])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fifteen_byte_fmt_reads_bits_per_sample_with_zero_pad() {
        let payload = [1, 0, 1, 0, 0x40, 0x1f, 0, 0, 0x80, 0x3e, 0, 0, 2, 0, 16];
        assert_eq!(parse(&payload).expect("15-byte WAVEFORMAT").bits_per_sample, 16);
    }

    #[test]
    fn pcm_width_rule_and_requested_tags() {
        for (bits, name) in [
            (1, "pcm_u8"),
            (12, "pcm_s16le"),
            (20, "pcm_s24le"),
            (32, "pcm_s32le"),
            (64, "pcm_s64le"),
        ] {
            assert_eq!(codec(1, bits), Some(name));
        }
        for tag in [0xff, 0x1600, 0x1601] {
            assert_eq!(codec(tag, 0), Some("aac"));
        }
        for (tag, name) in [(0x55, "mp3"), (0x2000, "ac3"), (0x2001, "dts"), (0xf1ac, "flac")] {
            assert_eq!(codec(tag, 0), Some(name));
        }
        assert_eq!(codec(3, 64), Some("pcm_f64le"));
        assert_eq!(codec(1, 40), None);
        assert_eq!(codec(3, 16), None);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
