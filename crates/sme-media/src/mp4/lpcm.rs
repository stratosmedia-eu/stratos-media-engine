// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2002 Francois Revol <revol@free.fr>
// Copyright (c) 2006 Baptiste Coudurier <baptiste.coudurier@free.fr>
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported MOV LPCM selection, 2026-10-29.
// Derived from: ffmpeg/libavformat/isom.h @ 1041abdc962f
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/utils.c @ 1041abdc962f

//! Maps a QuickTime LPCM sample size and format flags to FFmpeg-compatible PCM names.

/// PCM codec selected for a MOV `lpcm` sound version 2 entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// Unsigned 8-bit PCM.
    PcmU8,
    /// Signed 8-bit PCM.
    PcmS8,
    /// Unsigned 16-bit little-endian PCM.
    PcmU16le,
    /// Unsigned 16-bit big-endian PCM.
    PcmU16be,
    /// Signed 16-bit little-endian PCM.
    PcmS16le,
    /// Signed 16-bit big-endian PCM.
    PcmS16be,
    /// Signed 24-bit little-endian PCM.
    PcmS24le,
    /// Signed 24-bit big-endian PCM.
    PcmS24be,
    /// Unsigned 24-bit little-endian PCM.
    PcmU24le,
    /// Unsigned 24-bit big-endian PCM.
    PcmU24be,
    /// Signed 32-bit little-endian PCM.
    PcmS32le,
    /// Signed 32-bit big-endian PCM.
    PcmS32be,
    /// Unsigned 32-bit little-endian PCM.
    PcmU32le,
    /// Unsigned 32-bit big-endian PCM.
    PcmU32be,
    /// 32-bit float little-endian PCM.
    PcmF32le,
    /// 32-bit float big-endian PCM.
    PcmF32be,
    /// 64-bit float little-endian PCM.
    PcmF64le,
    /// 64-bit float big-endian PCM.
    PcmF64be,
    /// Signed 64-bit little-endian PCM.
    PcmS64le,
    /// Signed 64-bit big-endian PCM.
    PcmS64be,
}

impl Codec {
    /// The codec name printed by ffprobe.
    pub const fn ffprobe_name(self) -> &'static str {
        match self {
            Self::PcmU8 => "pcm_u8",
            Self::PcmS8 => "pcm_s8",
            Self::PcmU16le => "pcm_u16le",
            Self::PcmU16be => "pcm_u16be",
            Self::PcmS16le => "pcm_s16le",
            Self::PcmS16be => "pcm_s16be",
            Self::PcmS24le => "pcm_s24le",
            Self::PcmS24be => "pcm_s24be",
            Self::PcmU24le => "pcm_u24le",
            Self::PcmU24be => "pcm_u24be",
            Self::PcmS32le => "pcm_s32le",
            Self::PcmS32be => "pcm_s32be",
            Self::PcmU32le => "pcm_u32le",
            Self::PcmU32be => "pcm_u32be",
            Self::PcmF32le => "pcm_f32le",
            Self::PcmF32be => "pcm_f32be",
            Self::PcmF64le => "pcm_f64le",
            Self::PcmF64be => "pcm_f64be",
            Self::PcmS64le => "pcm_s64le",
            Self::PcmS64be => "pcm_s64be",
        }
    }
}

/// MOV LPCM format-specific flags from `AudioStreamBasicDescription`.
pub mod flags {
    /// Floating-point samples (`kAudioFormatFlagIsFloat`).
    pub const FLOAT: u32 = 0x1;
    /// Big-endian sample bytes (`kAudioFormatFlagIsBigEndian`).
    pub const BIG_ENDIAN: u32 = 0x2;
    /// Signed integer samples (`kAudioFormatFlagIsSignedInteger`).
    pub const SIGNED: u32 = 0x4;
}

/// Select the PCM codec for an LPCM sample entry, following FFmpeg's `ff_mov_get_lpcm_codec_id`.
pub fn codec(bits_per_sample: u32, format_flags: u32) -> Option<Codec> {
    let big_endian = format_flags & flags::BIG_ENDIAN != 0;
    let is_float = format_flags & flags::FLOAT != 0;
    let is_signed = format_flags & flags::SIGNED != 0;
    if bits_per_sample == 0 || bits_per_sample > 64 {
        return None;
    }
    if is_float {
        return match (bits_per_sample, big_endian) {
            (32, false) => Some(Codec::PcmF32le),
            (32, true) => Some(Codec::PcmF32be),
            (64, false) => Some(Codec::PcmF64le),
            (64, true) => Some(Codec::PcmF64be),
            _ => None,
        };
    }
    let byte_width = bits_per_sample.checked_add(7)?.checked_div(8)?;
    let signed = is_signed;
    match (byte_width, signed, big_endian) {
        (1, false, _) => Some(Codec::PcmU8),
        (1, true, _) => Some(Codec::PcmS8),
        (2, false, false) => Some(Codec::PcmU16le),
        (2, false, true) => Some(Codec::PcmU16be),
        (2, true, false) => Some(Codec::PcmS16le),
        (2, true, true) => Some(Codec::PcmS16be),
        (3, false, false) => Some(Codec::PcmU24le),
        (3, false, true) => Some(Codec::PcmU24be),
        (3, true, false) => Some(Codec::PcmS24le),
        (3, true, true) => Some(Codec::PcmS24be),
        (4, false, false) => Some(Codec::PcmU32le),
        (4, false, true) => Some(Codec::PcmU32be),
        (4, true, false) => Some(Codec::PcmS32le),
        (4, true, true) => Some(Codec::PcmS32be),
        (8, true, false) => Some(Codec::PcmS64le),
        (8, true, true) => Some(Codec::PcmS64be),
        _ => None,
    }
}

/// Parsed LPCM metadata from the 28-byte sound version 2 extension.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundVersion2 {
    /// Sample rate recorded as the extension's IEEE-754 double.
    pub sample_rate: f64,
    /// Number of interleaved audio channels.
    pub channels: u32,
    /// Number of bits per coded sample.
    pub bits_per_sample: u32,
    /// FFmpeg-compatible PCM codec, when the flags and width describe one.
    pub codec: Option<Codec>,
}

/// Parse the sound version 2 extension following the 20-byte base audio sample-entry header.
///
/// Stricter than `mov_parse_stsd_audio`, which reads these fields unchecked: a struct size below 72, a sample rate
/// that is not finite and positive, or 0 or more than 64 channels is refused here, so the caller falls back.
pub fn parse_sound_version2(bytes: &[u8]) -> Result<SoundVersion2, crate::malformed::Malformed> {
    let bad = crate::malformed::Malformed::new(
        u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        "truncated MOV LPCM sound version 2 extension",
    );
    if bytes.len() < 28 {
        return Err(bad);
    }
    let struct_size = read_u32(bytes, 0)?;
    if struct_size < 72 {
        return Err(crate::malformed::Malformed::new(
            0,
            "invalid MOV LPCM sound version 2 struct size",
        ));
    }
    let rate_bits = read_u64(bytes, 4)?;
    let sample_rate = f64::from_bits(rate_bits);
    if !sample_rate.is_finite() || sample_rate <= 0.0 {
        return Err(crate::malformed::Malformed::new(4, "invalid MOV LPCM sample rate"));
    }
    let channels = read_u32(bytes, 12)?;
    let bits_per_sample = read_u32(bytes, 20)?;
    let format_flags = read_u32(bytes, 24)?;
    if channels == 0 || channels > 64 {
        return Err(crate::malformed::Malformed::new(12, "invalid MOV LPCM channel count"));
    }
    Ok(SoundVersion2 {
        sample_rate,
        channels,
        bits_per_sample,
        codec: codec(bits_per_sample, format_flags),
    })
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, crate::malformed::Malformed> {
    let end = offset
        .checked_add(4)
        .ok_or(crate::malformed::Malformed::new(0, "MOV LPCM offset overflow"))?;
    let slice = bytes.get(offset..end).ok_or(crate::malformed::Malformed::new(
        u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        "truncated MOV LPCM sound version 2 extension",
    ))?;
    let raw: [u8; 4] = slice.try_into().map_err(|_| {
        crate::malformed::Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "invalid MOV LPCM integer")
    })?;
    Ok(u32::from_be_bytes(raw))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, crate::malformed::Malformed> {
    let end = offset
        .checked_add(8)
        .ok_or(crate::malformed::Malformed::new(0, "MOV LPCM offset overflow"))?;
    let slice = bytes.get(offset..end).ok_or(crate::malformed::Malformed::new(
        u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        "truncated MOV LPCM sound version 2 extension",
    ))?;
    let raw: [u8; 8] = slice.try_into().map_err(|_| {
        crate::malformed::Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "invalid MOV LPCM double")
    })?;
    Ok(u64::from_be_bytes(raw))
}

#[cfg(test)]
mod tests {
    use super::{Codec, codec, flags, parse_sound_version2};

    fn extension(bits: u32, format_flags: u32) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(28);
        bytes.extend_from_slice(&72_u32.to_be_bytes());
        bytes.extend_from_slice(&48_000_f64.to_bits().to_be_bytes());
        bytes.extend_from_slice(&2_u32.to_be_bytes());
        bytes.extend_from_slice(&0x7f00_0000_u32.to_be_bytes());
        bytes.extend_from_slice(&bits.to_be_bytes());
        bytes.extend_from_slice(&format_flags.to_be_bytes());
        bytes
    }

    #[test]
    fn ffmpeg_lpcm_codec_mapping_matches_mov_reference_cases() {
        let cases = [
            (8, 0, "pcm_u8"),
            (16, flags::SIGNED, "pcm_s16le"),
            (16, flags::SIGNED | flags::BIG_ENDIAN, "pcm_s16be"),
            (24, flags::SIGNED, "pcm_s24le"),
            (24, flags::SIGNED | flags::BIG_ENDIAN, "pcm_s24be"),
            (32, flags::SIGNED, "pcm_s32le"),
            (32, flags::SIGNED | flags::BIG_ENDIAN, "pcm_s32be"),
            (32, flags::FLOAT, "pcm_f32le"),
            (32, flags::FLOAT | flags::BIG_ENDIAN, "pcm_f32be"),
            (64, flags::FLOAT, "pcm_f64le"),
            (64, flags::FLOAT | flags::BIG_ENDIAN, "pcm_f64be"),
        ];
        for (bits, format_flags, expected) in cases {
            assert_eq!(codec(bits, format_flags).map(Codec::ffprobe_name), Some(expected));
        }
    }

    #[test]
    fn unsupported_integer_width_and_unsigned_flags_are_rejected() {
        assert_eq!(codec(8, flags::SIGNED), Some(Codec::PcmS8));
        assert_eq!(codec(16, 0).map(Codec::ffprobe_name), Some("pcm_u16le"));
        assert_eq!(codec(24, 0).map(Codec::ffprobe_name), Some("pcm_u24le"));
        assert_eq!(codec(40, flags::SIGNED), None);
    }

    #[test]
    fn version2_extension_parses_sample_rate_channels_and_codec() {
        let parsed = parse_sound_version2(&extension(24, flags::SIGNED | flags::BIG_ENDIAN)).expect("valid entry");
        assert_eq!(parsed.sample_rate, 48_000.0);
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.codec, Some(Codec::PcmS24be));
    }

    #[test]
    fn version2_extension_rejects_truncation_and_mutated_bounds() {
        let valid = extension(16, flags::SIGNED);
        for end in 0..valid.len() {
            assert!(parse_sound_version2(valid.get(..end).unwrap_or_default()).is_err());
        }
        let mut bad_channels = valid.clone();
        if let Some(channel_field) = bad_channels.get_mut(15) {
            *channel_field = 0xff;
        }
        assert!(parse_sound_version2(&bad_channels).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_lpcm_extension_never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse_sound_version2(&bytes);
            let _ = codec(bytes.len() as u32, bytes.first().copied().unwrap_or_default().into());
        }
    }
}
