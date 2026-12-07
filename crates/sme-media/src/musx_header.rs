// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2016 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the MUSX header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/musx.c @ 1041abdc962f

//! The MUSX header: what `musx_probe` and `musx_read_header` (`libavformat/musx.c`) make of a Eurocom MUSX
//! file. **Not wired** into `sme probe` yet.
//!
//! The header holds the tag `MUSX` (big-endian in the reader's probe), a little-endian version at byte 8 (4, 5, 6, 10 or
//! 201) and, for version 10 and 6 to 4, a four-letter type at byte 16. Each type fixes the codec (IMA DAT4 or PSX ADPCM),
//! the channel count and the sample rate, or reads them from the header; the audio starts at a data offset the header
//! gives (0x800 for version 10 types that do not state one). Versions 6 to 4 read the offset big-endian for `GC__`.
//!
//! **Differences** from the reader: a refusal the reader reports as "patch welcome" (an unsupported version or type) is a
//! [`Malformed`] here. Every read past the end of the input gives zero, as `avio_rl32` does at end of file. The reader
//! keeps the sample rate in a C `int` and does not check it; it is stored here as read, so a value above `i32::MAX` is
//! not refused (the reader would store a negative rate; see the report).

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 5 * 2`.
pub const PROBE_SCORE: u8 = 40;
/// The magic at bytes 0 to 4: `MUSX`.
pub const MAGIC: [u8; 4] = *b"MUSX";
/// The versions the reader accepts.
pub const SUPPORTED_VERSIONS: [u32; 5] = [10, 6, 5, 4, 201];
/// The data offset of version 10 types that do not give one (`offset = 0x800`).
pub const DEFAULT_OFFSET: u64 = 0x800;
/// The largest channel count: `INT_MAX / 0x20`, so that `0x20 * channels` fits a C `int`.
pub const MAX_CHANNELS: i32 = i32::MAX / 0x20;

/// The codec name of IMA DAT4 ADPCM.
pub const CODEC_IMA_DAT4: &str = "adpcm_ima_dat4";
/// The codec name of PlayStation ADPCM.
pub const CODEC_PSX: &str = "adpcm_psx";

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MusxHeader {
    /// The version, one of [`SUPPORTED_VERSIONS`].
    pub version: u32,
    /// The codec name: [`CODEC_IMA_DAT4`] or [`CODEC_PSX`].
    pub codec_name: &'static str,
    /// Channels.
    pub channels: u32,
    /// Sample rate in Hz, as the header states it (not checked, see the module notes).
    pub sample_rate: u32,
    /// Block align: the codec's unit (`0x20` or `0x80`) times the channels.
    pub block_align: u32,
    /// Where the audio starts (the reader's `avio_seek` target).
    pub data_offset: u64,
}

/// Type tags, as `MKTAG` stores them: the bytes read little-endian.
const TAG_PS3: u32 = u32::from_le_bytes(*b"PS3_");
const TAG_WII: u32 = u32::from_le_bytes(*b"WII_");
const TAG_XE: u32 = u32::from_le_bytes(*b"XE__");
const TAG_PSP: u32 = u32::from_le_bytes(*b"PSP_");
const TAG_PS2: u32 = u32::from_le_bytes(*b"PS2_");
const TAG_GC: u32 = u32::from_le_bytes(*b"GC__");
const TAG_XB: u32 = u32::from_le_bytes(*b"XB__");
const TAG_DAT4: u32 = u32::from_le_bytes(*b"DAT4");
const TAG_DAT8: u32 = u32::from_le_bytes(*b"DAT8");

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_r8` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: u64) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = usize::try_from(at).ok().and_then(|at| data.get(at..)) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn le32(data: &[u8], at: u64) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

fn be32(data: &[u8], at: u64) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the magic is `MUSX` and the version is one the reader accepts; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) != MAGIC {
        return 0;
    }
    if SUPPORTED_VERSIONS.contains(&le32(data, 8)) {
        PROBE_SCORE
    } else {
        0
    }
}

/// A channel count the reader keeps in a C `int`: 1 to [`MAX_CHANNELS`].
fn file_channels(raw: u32, at: u64) -> Result<u32, Malformed> {
    match i32::try_from(raw) {
        Ok(count) if (1..=MAX_CHANNELS).contains(&count) => Ok(raw),
        _ => Err(Malformed::new(at, "MUSX channel count out of range")),
    }
}

/// `unit * channels`, refused when it does not fit (cannot happen for the channel range above, but the product is
/// checked anyway).
fn block_align(unit: u32, channels: u32) -> Result<u32, Malformed> {
    unit.checked_mul(channels)
        .ok_or(Malformed::new(0, "MUSX block align overflows"))
}

/// Parses the MUSX header.
///
/// # Errors
///
/// [`Malformed`] when the version is not one of [`SUPPORTED_VERSIONS`], the type is not one the reader knows, a channel
/// count is out of range, or the coding of a `WII_` file is not DAT4 or DAT8. A file cut inside the header gives zeros
/// for the cut fields, which the same checks refuse where the reader refuses them.
pub fn parse(data: &[u8]) -> Result<MusxHeader, Malformed> {
    let version = le32(data, 8);
    if !SUPPORTED_VERSIONS.contains(&version) {
        return Err(Malformed::new(8, "MUSX version other than 4, 5, 6, 10 or 201"));
    }
    // The reader skips four bytes after the version (to byte 16) before it reads the type.
    let (codec_name, channels, sample_rate, unit, data_offset) = match version {
        201 => (CODEC_PSX, 2, 32_000, 0x80, u64::from(le32(data, 24))),
        10 => match le32(data, 16) {
            TAG_PS3 => {
                let coding = le32(data, 64);
                let (channels, rate) = if coding == TAG_DAT4 || coding == TAG_DAT8 {
                    (file_channels(le32(data, 72), 72)?, le32(data, 76))
                } else {
                    (2, 44_100)
                };
                (CODEC_IMA_DAT4, channels, rate, 0x20, DEFAULT_OFFSET)
            }
            TAG_WII => {
                let coding = le32(data, 64);
                if coding != TAG_DAT4 && coding != TAG_DAT8 {
                    return Err(Malformed::new(64, "MUSX WII coding other than DAT4 or DAT8"));
                }
                (
                    CODEC_IMA_DAT4,
                    file_channels(le32(data, 72), 72)?,
                    le32(data, 76),
                    0x20,
                    DEFAULT_OFFSET,
                )
            }
            TAG_XE => (CODEC_IMA_DAT4, 2, 32_000, 0x20, DEFAULT_OFFSET),
            TAG_PSP => (CODEC_PSX, 2, 32_768, 0x80, DEFAULT_OFFSET),
            TAG_PS2 => (CODEC_PSX, 2, 32_000, 0x80, DEFAULT_OFFSET),
            _ => return Err(Malformed::new(16, "MUSX type not supported for version 10")),
        },
        // Versions 6, 5 and 4: the type at 16, twenty bytes skipped, then the offset at 40.
        _ => match le32(data, 16) {
            TAG_GC => (CODEC_IMA_DAT4, 2, 32_000, 0x20, u64::from(be32(data, 40))),
            TAG_PS2 => (CODEC_PSX, 2, 32_000, 0x80, u64::from(le32(data, 40))),
            TAG_XB => (CODEC_IMA_DAT4, 2, 44_100, 0x20, u64::from(le32(data, 40))),
            _ => return Err(Malformed::new(16, "MUSX type not supported")),
        },
    };
    Ok(MusxHeader {
        version,
        codec_name,
        channels,
        sample_rate,
        block_align: block_align(unit, channels)?,
        data_offset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A MUSX header: the magic, the version at 8, a type at 16 and the given bytes from 20 on (zero where not given).
    fn file(version: u32, kind: &[u8; 4], rest: &[(usize, &[u8])]) -> Vec<u8> {
        let mut out = vec![0u8; 0x100];
        out[0..4].copy_from_slice(&MAGIC);
        out[8..12].copy_from_slice(&version.to_le_bytes());
        out[16..20].copy_from_slice(kind);
        for (at, bytes) in rest {
            out[*at..*at + bytes.len()].copy_from_slice(bytes);
        }
        out
    }

    fn le(v: u32) -> [u8; 4] {
        v.to_le_bytes()
    }

    #[test]
    fn probe_needs_the_magic_and_a_known_version() {
        assert_eq!(probe_score(&file(10, b"PS2_", &[])), PROBE_SCORE);
        assert_eq!(probe_score(&file(201, b"\0\0\0\0", &[])), PROBE_SCORE);
        assert_eq!(probe_score(&file(7, b"PS2_", &[])), 0);
        let mut wrong_magic = file(10, b"PS2_", &[]);
        wrong_magic[0] = b'X';
        assert_eq!(probe_score(&wrong_magic), 0);
        assert_eq!(probe_score(&[]), 0);
    }

    #[test]
    fn version_10_ps2_is_psx_at_32_khz_stereo_with_the_default_offset() {
        let header = parse(&file(10, b"PS2_", &[])).expect("header");
        assert_eq!(header.codec_name, CODEC_PSX);
        assert_eq!((header.channels, header.sample_rate), (2, 32_000));
        assert_eq!(header.block_align, 0x80 * 2);
        assert_eq!(header.data_offset, 0x800);
    }

    #[test]
    fn version_10_ps3_with_dat4_reads_channels_and_rate() {
        let bytes = file(10, b"PS3_", &[(64, b"DAT4"), (72, &le(6)), (76, &le(48_000))]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.codec_name, CODEC_IMA_DAT4);
        assert_eq!((header.channels, header.sample_rate), (6, 48_000));
        assert_eq!(header.block_align, 0x20 * 6);
    }

    #[test]
    fn version_10_ps3_without_dat_keeps_the_stereo_defaults() {
        let header = parse(&file(10, b"PS3_", &[])).expect("header");
        assert_eq!((header.channels, header.sample_rate), (2, 44_100));
        assert_eq!(header.block_align, 0x20 * 2);
    }

    #[test]
    fn version_10_wii_needs_dat_coding() {
        let bytes = file(10, b"WII_", &[(64, b"DAT8"), (72, &le(2)), (76, &le(22_050))]);
        let header = parse(&bytes).expect("header");
        assert_eq!((header.channels, header.sample_rate), (2, 22_050));
        assert!(parse(&file(10, b"WII_", &[(64, b"XXXX"), (72, &le(2))])).is_err());
    }

    #[test]
    fn version_201_reads_its_offset_at_24() {
        let header = parse(&file(201, b"\0\0\0\0", &[(24, &le(0x1000))])).expect("header");
        assert_eq!(header.codec_name, CODEC_PSX);
        assert_eq!((header.channels, header.sample_rate), (2, 32_000));
        assert_eq!(header.data_offset, 0x1000);
    }

    #[test]
    fn version_6_gc_reads_its_offset_big_endian_at_40() {
        let header = parse(&file(6, b"GC__", &[(40, &0x0200u32.to_be_bytes())])).expect("header");
        assert_eq!(header.codec_name, CODEC_IMA_DAT4);
        assert_eq!(header.data_offset, 0x200);
        assert_eq!(header.sample_rate, 32_000);
    }

    #[test]
    fn version_5_xb_reads_its_offset_little_endian_at_40() {
        let header = parse(&file(5, b"XB__", &[(40, &le(0x300))])).expect("header");
        assert_eq!((header.sample_rate, header.data_offset), (44_100, 0x300));
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&file(7, b"PS2_", &[])).is_err(), "unknown version");
        assert!(parse(&file(10, b"ZZZZ", &[])).is_err(), "unknown type");
        assert!(parse(&file(6, b"ZZZZ", &[])).is_err(), "unknown type, version 6");
        // A channel count of zero, and one above INT_MAX / 0x20 (the reader refuses both).
        assert!(
            parse(&file(10, b"PS3_", &[(64, b"DAT4"), (72, &le(0))])).is_err(),
            "zero channels"
        );
        assert!(
            parse(&file(10, b"PS3_", &[(64, b"DAT4"), (72, &le(MAX_CHANNELS as u32 + 1))])).is_err(),
            "channels above the limit"
        );
        assert!(
            parse(&file(10, b"PS3_", &[(64, b"DAT4"), (72, &le(0x8000_0001))])).is_err(),
            "channels negative as a C int"
        );
        assert!(
            parse(&file(10, b"PS3_", &[(64, b"DAT4"), (72, &le(MAX_CHANNELS as u32))])).is_ok(),
            "the largest allowed channel count"
        );
    }

    #[test]
    fn a_cut_header_reads_zeros_and_is_refused_where_the_reader_refuses() {
        // Cut before the channel field of a DAT4 PS3 file: the zeros give zero channels.
        let bytes = file(10, b"PS3_", &[(64, b"DAT4")]);
        assert!(parse(&bytes[..70]).is_err());
        // A PS2 file cut after its type still parses: the reader reads nothing more.
        assert!(parse(&file(10, b"PS2_", &[])[..20]).is_ok());
    }

    #[test]
    fn ps2_version_6_offset_is_little_endian() {
        let header = parse(&file(4, b"PS2_", &[(40, &le(0x400))])).expect("header");
        assert_eq!((header.codec_name, header.data_offset), (CODEC_PSX, 0x400));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
