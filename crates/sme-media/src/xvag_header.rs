// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Sony PS3 XVAG header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/xvag.c @ 1041abdc962f

//! The Sony PS3 XVAG header: what `xvag_probe` and `xvag_read_header` (`libavformat/xvag.c`) make of an XVAG
//! file. **Not wired** into `sme probe` yet.
//!
//! The tag `XVAG` is at 0, and `fmat` at 32 is what the probe needs. The file's byte order is found from the data offset
//! at 4: if the value read little-endian is larger than its byte swap, the file is big-endian. The fields after the
//! offset are at 36 (codec), 40 (channels), 48 (duration) and 60 (sample rate), each in the file's byte order. Codec
//! `0x1c` is PlayStation ADPCM with a block align of 16 bytes per channel. An MP3 frame sync (`FF FB`, read big-endian)
//! at the data offset makes the stream MP3 with a block align of 0x1000 and full parsing.
//!
//! **Differences** from the reader:
//! - Every read past the end of the input gives zero, as `avio_rb32` does at end of file, and is refused by the same
//!   checks that refuse zeros. A data offset past the end reads zeros there, so no MP3 sync is found.
//! - The reader's `avpriv_request_sample` refusals (other codecs) are [`Malformed`] here.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The tag at bytes 0 to 4: `XVAG`.
pub const MAGIC: [u8; 4] = *b"XVAG";
/// The tag the probe checks at byte 32: `fmat`.
pub const FMAT_TAG: [u8; 4] = *b"fmat";
/// The codec value the reader takes as PlayStation ADPCM.
pub const CODEC_PSX: u32 = 0x1c;
/// The most channels the reader accepts (`FF_SANE_NB_CHANNELS`).
pub const SANE_CHANNELS: u32 = 512;
/// The block align of an MP3 stream in this file (`st->codecpar->block_align = 0x1000`).
pub const MP3_BLOCK_ALIGN: u32 = 0x1000;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XvagHeader {
    /// True when the file is big-endian (the data offset is stored byte-swapped).
    pub big_endian: bool,
    /// The codec name: `adpcm_psx`, or `mp3` when a frame sync is at the data offset.
    pub codec_name: &'static str,
    /// Channels, 1 to [`SANE_CHANNELS`].
    pub channels: u32,
    /// Sample rate in Hz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// The duration in samples as the header states it (`st->duration`, no check).
    pub duration: u32,
    /// Block align: `16 * channels` for PSX, [`MP3_BLOCK_ALIGN`] for MP3.
    pub block_align: u32,
    /// Where the data starts: the data offset of the header, byte-swapped when the file is big-endian.
    pub data_offset: u64,
    /// True for an MP3 stream, which the reader parses fully.
    pub needs_full_parsing: bool,
}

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

fn be16(data: &[u8], at: u64) -> u16 {
    u16::from_be_bytes(read_bytes::<2>(data, at))
}

/// A value the reader keeps in a C `int` and requires to be positive: 1 to `i32::MAX`.
fn positive_int(raw: u32) -> bool {
    i32::try_from(raw).is_ok_and(|value| value > 0)
}

/// The probe score: [`PROBE_SCORE`] when the tag is `XVAG` and `fmat` is at byte 32; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) == MAGIC && read_bytes::<4>(data, 32) == FMAT_TAG {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the XVAG header.
///
/// # Errors
///
/// [`Malformed`] when the sample rate is not 1 to `i32::MAX`, the channel count is not 1 to [`SANE_CHANNELS`], or the
/// codec is not `0x1c`. A file cut inside the header gives zeros for the cut fields, which the same checks refuse.
pub fn parse(data: &[u8]) -> Result<XvagHeader, Malformed> {
    let raw_offset = le32(data, 4);
    let big_endian = raw_offset > raw_offset.swap_bytes();
    let data_offset = u64::from(if big_endian {
        raw_offset.swap_bytes()
    } else {
        raw_offset
    });
    let field = |at: u64| {
        if big_endian { be32(data, at) } else { le32(data, at) }
    };

    let codec = field(36);
    let channels = field(40);
    let duration = field(48);
    let sample_rate = field(60);
    if !positive_int(sample_rate) {
        return Err(Malformed::new(60, "XVAG sample rate not positive"));
    }
    if !positive_int(channels) || channels > SANE_CHANNELS {
        return Err(Malformed::new(40, "XVAG channel count out of range"));
    }
    if codec != CODEC_PSX {
        return Err(Malformed::new(36, "XVAG codec other than 0x1c"));
    }
    let psx_block_align = 16u32
        .checked_mul(channels)
        .ok_or(Malformed::new(40, "XVAG block align overflows"))?;

    // The reader's `avio_rb16` is big-endian whatever the file's order.
    let (codec_name, block_align, needs_full_parsing) = if be16(data, data_offset) == 0xFFFB {
        ("mp3", MP3_BLOCK_ALIGN, true)
    } else {
        ("adpcm_psx", psx_block_align, false)
    };
    Ok(XvagHeader {
        big_endian,
        codec_name,
        channels,
        sample_rate,
        duration,
        block_align,
        data_offset,
        needs_full_parsing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An XVAG header of the given byte order with the given fields, the `fmat` tag at 32, and `tail` at the data offset.
    fn file(big: bool, offset: u32, codec: u32, channels: u32, duration: u32, rate: u32, tail: &[u8]) -> Vec<u8> {
        let word = |v: u32| if big { v.to_be_bytes() } else { v.to_le_bytes() };
        let mut out = vec![0u8; 0x100];
        out[0..4].copy_from_slice(&MAGIC);
        out[4..8].copy_from_slice(&word(offset));
        out[32..36].copy_from_slice(&FMAT_TAG);
        out[36..40].copy_from_slice(&word(codec));
        out[40..44].copy_from_slice(&word(channels));
        out[48..52].copy_from_slice(&word(duration));
        out[60..64].copy_from_slice(&word(rate));
        let at = usize::try_from(offset).unwrap_or(0);
        out.resize(at + tail.len().max(1), 0);
        out[at..at + tail.len()].copy_from_slice(tail);
        out
    }

    #[test]
    fn probe_needs_the_tag_and_fmat() {
        assert_eq!(probe_score(&file(false, 0x80, 0x1c, 2, 0, 32_000, &[])), PROBE_SCORE);
        let mut no_fmat = file(false, 0x80, 0x1c, 2, 0, 32_000, &[]);
        no_fmat[32] = b'x';
        assert_eq!(probe_score(&no_fmat), 0);
        assert_eq!(probe_score(b"XVAG"), 0);
    }

    #[test]
    fn little_endian_psx_reads_its_fields() {
        let header = parse(&file(false, 0x80, 0x1c, 2, 9_999, 32_000, &[1; 32])).expect("header");
        assert!(!header.big_endian);
        assert_eq!(header.codec_name, "adpcm_psx");
        assert_eq!(
            (header.channels, header.sample_rate, header.duration),
            (2, 32_000, 9_999)
        );
        assert_eq!(header.block_align, 16 * 2);
        assert_eq!(header.data_offset, 0x80);
        assert!(!header.needs_full_parsing);
    }

    #[test]
    fn big_endian_file_reads_the_same_fields() {
        let header = parse(&file(true, 0x80, 0x1c, 6, 1_000, 48_000, &[1; 32])).expect("header");
        assert!(header.big_endian);
        assert_eq!(
            (header.channels, header.sample_rate, header.duration),
            (6, 48_000, 1_000)
        );
        assert_eq!(header.block_align, 16 * 6);
        assert_eq!(header.data_offset, 0x80);
    }

    #[test]
    fn an_mp3_frame_sync_at_the_offset_makes_the_stream_mp3() {
        let header = parse(&file(false, 0x80, 0x1c, 2, 0, 44_100, &[0xFF, 0xFB, 0x90, 0x00])).expect("header");
        assert_eq!(header.codec_name, "mp3");
        assert_eq!(header.block_align, MP3_BLOCK_ALIGN);
        assert!(header.needs_full_parsing);
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&file(false, 0x80, 0x1c, 2, 0, 0, &[])).is_err(), "rate zero");
        assert!(
            parse(&file(false, 0x80, 0x1c, 2, 0, 0x8000_0000, &[])).is_err(),
            "rate negative as a C int"
        );
        assert!(
            parse(&file(false, 0x80, 0x1c, 0, 0, 32_000, &[])).is_err(),
            "channels zero"
        );
        assert!(
            parse(&file(false, 0x80, 0x1c, 513, 0, 32_000, &[])).is_err(),
            "channels above the sane limit"
        );
        assert!(
            parse(&file(false, 0x80, 0x1c, 512, 0, 32_000, &[])).is_ok(),
            "512 channels"
        );
        assert!(
            parse(&file(false, 0x80, 0x1d, 2, 0, 32_000, &[])).is_err(),
            "codec other than 0x1c"
        );
    }

    #[test]
    fn a_cut_header_is_refused() {
        let bytes = file(false, 0x80, 0x1c, 2, 0, 32_000, &[]);
        assert!(parse(&bytes[..44]).is_err(), "cut before the rate: zero rate refused");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
