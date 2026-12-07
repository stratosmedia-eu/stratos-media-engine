// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright Konstantin Shishkov
// Copyright (c) Stratos Contributors. Modified: ported the Sierra SOL probe and header reader to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/sol.c @ 1041abdc962f

//! The Sierra SOL header: what `sol_probe` and `sol_read_header` (`libavformat/sol.c`) make of a file, with the
//! codec, channel and tag rules (`sol_codec_id`, `sol_codec_type`, `sol_channels`). **Not wired** into `sme probe` yet.
//!
//! A SOL file starts with a 16-bit magic (`0x0B8D`, `0x0C0D` or `0x0C8D`), `SOL` and a zero byte, a 16-bit rate, a type byte
//! whose bits give DPCM (1), 16-bit (4) and stereo (16), and a 32-bit size that is not used. Every magic except `0x0B8D` adds
//! one padding byte, so the first sample is at byte 13 or 14. The codec is `sol_dpcm` for the DPCM bit, else `pcm_u8`, or
//! `pcm_s16le` for the 16-bit bit; the magic `0x0B8D` is always `pcm_u8` mono. The codec tag of `sol_dpcm` gives its variant.
//!
//! Differences to the reader: the magic is checked only by the probe (as in the reader); the reader does not refuse a zero
//! rate, and this port does not either. A header cut by the end of the file is malformed.

use crate::malformed::{Malformed, Result};

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The magic of an 8-bit mono file (`sol_codec_id`, `sol_channels`).
const MAGIC_MONO_U8: u16 = 0x0B8D;
/// The magics the probe accepts.
const MAGICS: [u16; 3] = [0x0B8D, 0x0C0D, 0x0C8D];
/// The type bit for DPCM (`SOL_DPCM`).
const TYPE_DPCM: u8 = 1;
/// The type bit for 16-bit samples (`SOL_16BIT`).
const TYPE_16BIT: u8 = 4;
/// The type bit for stereo (`SOL_STEREO`).
const TYPE_STEREO: u8 = 16;
/// Bytes of the header before the padding byte: magic, `SOL\0`, rate, type and size.
const HEADER_BYTES: usize = 13;

/// The codec the reader picks for a SOL file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolCodec {
    /// `pcm_u8`.
    PcmU8,
    /// `pcm_s16le`.
    PcmS16le,
    /// `sol_dpcm`, the Sierra DPCM codec, whose codec tag selects the variant.
    SolDpcm,
}

impl SolCodec {
    /// The FFprobe codec name.
    pub fn name(self) -> &'static str {
        match self {
            Self::PcmU8 => "pcm_u8",
            Self::PcmS16le => "pcm_s16le",
            Self::SolDpcm => "sol_dpcm",
        }
    }
}

/// What the reader makes of a SOL header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SolHeader {
    /// The 16-bit magic as stored.
    pub magic: u16,
    /// The codec (`sol_codec_id`).
    pub codec: SolCodec,
    /// The codec tag (`sol_codec_type` for `sol_dpcm`, zero otherwise).
    pub codec_tag: u32,
    /// Channel count: 1 or 2.
    pub channels: u32,
    /// Sample rate in Hz, as stored (may be zero).
    pub sample_rate: u32,
    /// Offset of the first sample: 13, or 14 when the magic has a padding byte.
    pub data_offset: u64,
}

/// The probe score: [`PROBE_SCORE`] for a known magic followed by `SOL` and a zero byte, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let Some(magic) = le16(data, 0) else {
        return 0;
    };
    if MAGICS.contains(&magic) && data.get(2..6) == Some(&b"SOL\0"[..]) {
        PROBE_SCORE
    } else {
        0
    }
}

/// The little-endian 16-bit word at `at`, if the buffer holds it.
fn le16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

/// `sol_codec_id`.
fn codec_for(magic: u16, typ: u8) -> SolCodec {
    if typ & TYPE_DPCM != 0 {
        SolCodec::SolDpcm
    } else if magic == MAGIC_MONO_U8 {
        SolCodec::PcmU8
    } else if typ & TYPE_16BIT != 0 {
        SolCodec::PcmS16le
    } else {
        SolCodec::PcmU8
    }
}

/// `sol_codec_type`: the `sol_dpcm` variant, 1 to 3 (zero for other codecs, where the reader keeps no tag).
fn dpcm_variant(magic: u16, typ: u8) -> u32 {
    if magic == MAGIC_MONO_U8 {
        1
    } else if typ & TYPE_DPCM != 0 {
        if typ & TYPE_16BIT != 0 {
            3
        } else if magic == 0x0C8D {
            1
        } else {
            2
        }
    } else {
        0
    }
}

/// `sol_channels`: mono for `0x0B8D` or without the stereo bit, else stereo.
fn channels_for(magic: u16, typ: u8) -> u32 {
    if magic == MAGIC_MONO_U8 || typ & TYPE_STEREO == 0 {
        1
    } else {
        2
    }
}

/// Parses the SOL header of a file.
///
/// # Errors
///
/// [`Malformed`] when the header is shorter than 13 bytes (14 for a magic other than `0x0B8D`) or the `SOL\0` tag is missing.
pub fn parse(data: &[u8]) -> Result<SolHeader> {
    let len = data.len() as u64;
    let bad = |at: u64, why: &'static str| Malformed::new(at.min(len), why);
    let head = data
        .get(..HEADER_BYTES)
        .ok_or_else(|| bad(len, "SOL header cut by the end of the file"))?;
    if head.get(2..6) != Some(&b"SOL\0"[..]) {
        return Err(bad(2, "SOL tag missing").into());
    }
    let magic = le16(head, 0).ok_or_else(|| bad(0, "SOL header cut by the end of the file"))?;
    let sample_rate = le16(head, 6).ok_or_else(|| bad(6, "SOL header cut by the end of the file"))?;
    let typ = head
        .get(8)
        .copied()
        .ok_or_else(|| bad(8, "SOL header cut by the end of the file"))?;
    let padding = usize::from(magic != MAGIC_MONO_U8);
    if data.len() < HEADER_BYTES + padding {
        return Err(bad(len, "SOL header cut by the end of the file").into());
    }
    let codec = codec_for(magic, typ);
    let codec_tag = if codec == SolCodec::SolDpcm {
        dpcm_variant(magic, typ)
    } else {
        0
    };
    Ok(SolHeader {
        magic,
        codec,
        codec_tag,
        channels: channels_for(magic, typ),
        sample_rate: u32::from(sample_rate),
        data_offset: (HEADER_BYTES + padding) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A SOL file with the given magic, type byte and rate.
    fn file(magic: u16, typ: u8, rate: u16) -> Vec<u8> {
        let mut out = magic.to_le_bytes().to_vec();
        out.extend_from_slice(b"SOL\0");
        out.extend_from_slice(&rate.to_le_bytes());
        out.push(typ);
        out.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        if magic != MAGIC_MONO_U8 {
            out.push(0);
        }
        out.extend_from_slice(&[0x80; 64]);
        out
    }

    /// Every magic and flag combination, with the codec name, codec tag and channels that ffprobe prints for the same bytes
    /// (22050 Hz in all cases).
    const REFERENCE: [(u16, u8, &str, u32, u32); 24] = [
        (0x0B8D, 0, "pcm_u8", 0, 1),
        (0x0B8D, 1, "sol_dpcm", 1, 1),
        (0x0B8D, 4, "pcm_u8", 0, 1),
        (0x0B8D, 5, "sol_dpcm", 1, 1),
        (0x0B8D, 16, "pcm_u8", 0, 1),
        (0x0B8D, 17, "sol_dpcm", 1, 1),
        (0x0B8D, 20, "pcm_u8", 0, 1),
        (0x0B8D, 21, "sol_dpcm", 1, 1),
        (0x0C0D, 0, "pcm_u8", 0, 1),
        (0x0C0D, 1, "sol_dpcm", 2, 1),
        (0x0C0D, 4, "pcm_s16le", 0, 1),
        (0x0C0D, 5, "sol_dpcm", 3, 1),
        (0x0C0D, 16, "pcm_u8", 0, 2),
        (0x0C0D, 17, "sol_dpcm", 2, 2),
        (0x0C0D, 20, "pcm_s16le", 0, 2),
        (0x0C0D, 21, "sol_dpcm", 3, 2),
        (0x0C8D, 0, "pcm_u8", 0, 1),
        (0x0C8D, 1, "sol_dpcm", 1, 1),
        (0x0C8D, 4, "pcm_s16le", 0, 1),
        (0x0C8D, 5, "sol_dpcm", 3, 1),
        (0x0C8D, 16, "pcm_u8", 0, 2),
        (0x0C8D, 17, "sol_dpcm", 1, 2),
        (0x0C8D, 20, "pcm_s16le", 0, 2),
        (0x0C8D, 21, "sol_dpcm", 3, 2),
    ];

    #[test]
    fn every_magic_and_flag_combination_matches_the_reference() {
        for (magic, typ, name, tag, channels) in REFERENCE {
            let header = parse(&file(magic, typ, 22050)).unwrap();
            assert_eq!(header.codec.name(), name, "magic {magic:#06x} type {typ}");
            assert_eq!(header.codec_tag, tag, "magic {magic:#06x} type {typ}");
            assert_eq!(header.channels, channels, "magic {magic:#06x} type {typ}");
            assert_eq!(header.sample_rate, 22050);
            let expected_offset = if magic == MAGIC_MONO_U8 { 13 } else { 14 };
            assert_eq!(header.data_offset, expected_offset);
        }
    }

    #[test]
    fn probe_needs_a_known_magic_and_the_sol_tag() {
        assert_eq!(probe_score(&file(0x0C0D, 0, 8000)), PROBE_SCORE);
        assert_eq!(probe_score(&file(0x1234, 0, 8000)), 0);
        let mut bad_tag = file(0x0C0D, 0, 8000);
        bad_tag[2] = b'X';
        assert_eq!(probe_score(&bad_tag), 0);
    }

    #[test]
    fn short_headers_are_malformed() {
        let full = file(0x0C0D, 4, 8000);
        for end in 0..14 {
            assert!(parse(&full[..end]).is_err(), "truncated at {end} must fail");
        }
        assert!(parse(&file(0x0B8D, 0, 8000)[..13]).is_ok());
    }

    #[test]
    fn missing_tag_is_malformed() {
        let mut bytes = file(0x0C0D, 0, 8000);
        bytes[2] = b'Z';
        assert!(parse(&bytes).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
