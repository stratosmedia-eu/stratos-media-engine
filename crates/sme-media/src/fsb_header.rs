// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the FMOD Sample Bank (FSB) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/fsb.c @ 1041abdc962f

//! The FMOD Sample Bank (FSB) header: what `fsb_probe` and `fsb_read_header` (`libavformat/fsb.c`) make of an
//! FSB file, versions 3 and 4. **Not wired** into `sme probe` yet.
//!
//! The probe needs `FSB` at 0, a version digit from 1 to 5 at 3 and the number 1 at 4. The reader accepts versions 3
//! and 4 only. Version 3 has the data offset (the 32-bit value at 8, plus `0x18`), the duration at 56, the format
//! flags at 72, the sample rate at 76 and the channel count (16 bits) at 86. Version 4 has the offset at 8 (plus
//! `0x30`), the duration at 92, a big-endian format code at 96, the sample rate at 100 and the channels at 110.
//! Formats: PCM 16-bit, IMA WAV and PSX ADPCM and THP ADPCM (version 3), and XMA2 and THP ADPCM (version 4). THP streams
//! keep 32 bytes of coefficients per channel as extradata, read from `0x68` (version 3) or `0x80` (version 4) in steps
//! of 46 bytes.
//!
//! **Differences** from the reader:
//! - The offset sums are 32-bit in the reader (`avio_rl32() + 0x18` is unsigned), so they wrap; the port wraps too.
//! - Every read past the end of the input gives zero, as `avio_rl32` and `avio_read` do at end of file (the reader
//!   ignores the short count of its coefficient reads, and the zeros keep the buffer's zeroed padding).
//! - The XMA2 extradata is 34 zero bytes in the reader; the port does not store them, since they are always zero.
//! - Versions other than 3 and 4, and format codes other than the listed ones, are refused: the reader requests a
//!   sample there (`avpriv_request_sample`, patch welcome).
//! - The reference's `ffprobe` 8.1.3 fails to open some streams, so they are refused here too (measured): XMA2 at 1, 2,
//!   3, 4 and 8 channels (its decoder reports the layout is not set); IMA WAV above 2 channels; PSX above 8 channels;
//!   THP above 14 channels; 16-bit PCM above 512 channels.
//! - The reader's packet reading (the `FFMIN` loop, the THP channel interleave and the XMA2 duration) is not ported.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The tag at byte 0: `FSB`.
pub const MAGIC: [u8; 3] = *b"FSB";
/// The bytes of the coefficient block per channel (THP).
pub const THP_COEFFICIENTS: usize = 32;
/// The step from one channel's coefficients to the next (THP): 32 bytes read, 14 skipped.
pub const THP_STEP: usize = 46;
/// The coefficient block of version 3 starts at `0x68` (THP).
pub const THP_BASE_V3: usize = 0x68;
/// The coefficient block of version 4 starts at `0x80` (THP).
pub const THP_BASE_V4: usize = 0x80;
/// The block align of XMA2 streams (version 4).
pub const XMA2_BLOCK_ALIGN: u32 = 2048;
/// The most channels the reference opens for 16-bit PCM (`FF_SANE_NB_CHANNELS`; 512 opens, 513 fails).
pub const MAX_PCM_CHANNELS: u32 = 512;
/// The most channels the reference opens for IMA WAV (2 opens, 3 fails).
pub const MAX_IMA_CHANNELS: u32 = 2;
/// The most channels the reference opens for PSX ADPCM (8 opens, 9 fails).
pub const MAX_PSX_CHANNELS: u32 = 8;
/// The most channels the reference opens for THP ADPCM (14 opens, 15 fails).
pub const MAX_THP_CHANNELS: u32 = 14;

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsbHeader {
    /// The version: 3 or 4.
    pub version: u8,
    /// The codec name: `pcm_s16le`, `adpcm_ima_wav`, `adpcm_psx`, `adpcm_thp` or `xma2`.
    pub codec_name: &'static str,
    /// Channels, 1 to 65535 (zero is refused).
    pub channels: u32,
    /// Sample rate in Hz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// The duration in samples as the header states it (`st->duration`, no check).
    pub duration: u32,
    /// Block align: `4096`, `36`, `16` or `8` times the channels, or [`XMA2_BLOCK_ALIGN`].
    pub block_align: u32,
    /// Bits per coded sample: 4 for IMA WAV, 0 otherwise.
    pub bits_per_coded_sample: u32,
    /// Where the audio starts: the offset field plus `0x18` (version 3) or `0x30` (version 4), wrapped to 32 bits.
    pub data_offset: u64,
    /// THP coefficients, 32 bytes per channel in channel order (empty for other codecs and for XMA2).
    pub extradata: Vec<u8>,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_r8` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = data.get(at..) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn le16(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(read_bytes::<2>(data, at))
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when `FSB` is at 0, the byte at 3 is a digit from 1 to 5 and the number 1 is at 4;
/// else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<3>(data, 0) != MAGIC {
        return 0;
    }
    let digit = read_bytes::<1>(data, 3)[0];
    if !(b'1'..=b'5').contains(&digit) {
        return 0;
    }
    if le32(data, 4) == 1 { PROBE_SCORE } else { 0 }
}

/// Reads the THP coefficients: 32 bytes per channel from `base`, each channel 46 bytes after the last.
fn thp_coefficients(data: &[u8], base: usize, channels: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(THP_COEFFICIENTS * usize::from(channels));
    for channel in 0..usize::from(channels) {
        out.extend_from_slice(&read_bytes::<THP_COEFFICIENTS>(data, base + THP_STEP * channel));
    }
    out
}

/// Refuses a channel count the reference's `ffprobe` cannot open for the codec. XMA2 has no such count: its limit is 0.
fn check_channels(codec_name: &str, channels: u32, at: u64) -> Result<(), Malformed> {
    let limit = match codec_name {
        "pcm_s16le" => MAX_PCM_CHANNELS,
        "adpcm_ima_wav" => MAX_IMA_CHANNELS,
        "adpcm_psx" => MAX_PSX_CHANNELS,
        "adpcm_thp" => MAX_THP_CHANNELS,
        _ => 0,
    };
    if channels > limit {
        return Err(Malformed::new(
            at,
            "FSB channel count the reference cannot open for the codec",
        ));
    }
    Ok(())
}

/// A sample rate the reader keeps in a C `int` and requires to be positive: 1 to `i32::MAX`.
fn positive_rate(raw: u32) -> Option<u32> {
    i32::try_from(raw)
        .ok()
        .filter(|rate| *rate > 0)
        .map(|rate| rate.unsigned_abs())
}

/// Parses the FSB header.
///
/// # Errors
///
/// [`Malformed`] when the version is not 3 or 4, the sample rate is not 1 to `i32::MAX`, the channel count is zero, or
/// the format code is one the port does not read.
pub fn parse(data: &[u8]) -> Result<FsbHeader, Malformed> {
    let version = read_bytes::<1>(data, 3)[0].wrapping_sub(b'0');
    match version {
        3 => parse_v3(data),
        4 => parse_v4(data),
        _ => Err(Malformed::new(3, "FSB version other than 3 or 4")),
    }
}

fn parse_v3(data: &[u8]) -> Result<FsbHeader, Malformed> {
    let offset = le32(data, 8).wrapping_add(0x18);
    let duration = le32(data, 56);
    let format = le32(data, 72);
    let sample_rate = positive_rate(le32(data, 76)).ok_or(Malformed::new(76, "FSB sample rate not positive"))?;
    let channels = le16(data, 86);
    if channels == 0 {
        return Err(Malformed::new(86, "FSB channel count is zero"));
    }
    let channels_u32 = u32::from(channels);
    let (codec_name, block_align, bits, extradata) = if format & 0x0000_0100 != 0 {
        ("pcm_s16le", 4096 * channels_u32, 0, Vec::new())
    } else if format & 0x0040_0000 != 0 {
        ("adpcm_ima_wav", 36 * channels_u32, 4, Vec::new())
    } else if format & 0x0080_0000 != 0 {
        ("adpcm_psx", 16 * channels_u32, 0, Vec::new())
    } else if format & 0x0200_0000 != 0 {
        (
            "adpcm_thp",
            8 * channels_u32,
            0,
            thp_coefficients(data, THP_BASE_V3, channels),
        )
    } else {
        return Err(Malformed::new(72, "FSB format flags not one the port reads"));
    };
    check_channels(codec_name, channels_u32, 86)?;
    Ok(FsbHeader {
        version: 3,
        codec_name,
        channels: channels_u32,
        sample_rate,
        duration,
        block_align,
        bits_per_coded_sample: bits,
        data_offset: u64::from(offset),
        extradata,
    })
}

fn parse_v4(data: &[u8]) -> Result<FsbHeader, Malformed> {
    let offset = le32(data, 8).wrapping_add(0x30);
    let duration = le32(data, 92);
    let format = be32(data, 96);
    let codec_name = match format {
        0x4000_1001 | 0x0000_1005 | 0x4000_1081 | 0x4020_0001 => "xma2",
        0x4000_0802 => "adpcm_thp",
        _ => return Err(Malformed::new(96, "FSB format code not one the port reads")),
    };
    let sample_rate = positive_rate(le32(data, 100)).ok_or(Malformed::new(100, "FSB sample rate not positive"))?;
    let channels = le16(data, 110);
    if channels == 0 {
        return Err(Malformed::new(110, "FSB channel count is zero"));
    }
    let channels_u32 = u32::from(channels);
    check_channels(codec_name, channels_u32, 110)?;
    let (block_align, extradata) = if codec_name == "xma2" {
        (XMA2_BLOCK_ALIGN, Vec::new())
    } else {
        (8 * channels_u32, thp_coefficients(data, THP_BASE_V4, channels))
    };
    Ok(FsbHeader {
        version: 4,
        codec_name,
        channels: channels_u32,
        sample_rate,
        duration,
        block_align,
        bits_per_coded_sample: 0,
        data_offset: u64::from(offset),
        extradata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 3 header with the given format flags, rate and channels, and `len` bytes.
    fn v3(format: u32, rate: u32, channels: u16, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len.max(0x200)];
        out[0..3].copy_from_slice(&MAGIC);
        out[3] = b'3';
        out[4..8].copy_from_slice(&1u32.to_le_bytes());
        out[8..12].copy_from_slice(&0x80u32.to_le_bytes());
        out[56..60].copy_from_slice(&12_345u32.to_le_bytes());
        out[72..76].copy_from_slice(&format.to_le_bytes());
        out[76..80].copy_from_slice(&rate.to_le_bytes());
        out[86..88].copy_from_slice(&channels.to_le_bytes());
        out
    }

    /// A version 4 header with the given big-endian format code, rate and channels, and `len` bytes.
    fn v4(format: u32, rate: u32, channels: u16, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len.max(0x200)];
        out[0..3].copy_from_slice(&MAGIC);
        out[3] = b'4';
        out[4..8].copy_from_slice(&1u32.to_le_bytes());
        out[8..12].copy_from_slice(&0x80u32.to_le_bytes());
        out[92..96].copy_from_slice(&999u32.to_le_bytes());
        out[96..100].copy_from_slice(&format.to_be_bytes());
        out[100..104].copy_from_slice(&rate.to_le_bytes());
        out[110..112].copy_from_slice(&channels.to_le_bytes());
        out
    }

    #[test]
    fn probe_needs_the_tag_a_version_digit_and_the_number_one() {
        assert_eq!(probe_score(&v3(0x100, 22_050, 2, 0x200)), PROBE_SCORE);
        let mut bad_digit = v3(0x100, 22_050, 2, 0x200);
        bad_digit[3] = b'6';
        assert_eq!(probe_score(&bad_digit), 0, "version digit 6");
        let mut no_one = v3(0x100, 22_050, 2, 0x200);
        no_one[4] = 2;
        assert_eq!(probe_score(&no_one), 0, "number at 4 not one");
        assert_eq!(probe_score(b"FSB"), 0);
    }

    #[test]
    fn version_three_pcm_reads_every_field() {
        let header = parse(&v3(0x100, 22_050, 2, 0x200)).expect("header");
        assert_eq!(header.version, 3);
        assert_eq!(header.codec_name, "pcm_s16le");
        assert_eq!(
            (header.channels, header.sample_rate, header.duration),
            (2, 22_050, 12_345)
        );
        assert_eq!(header.block_align, 4096 * 2);
        assert_eq!(header.data_offset, 0x80 + 0x18);
        assert!(header.extradata.is_empty());
    }

    #[test]
    fn version_three_ima_psx_and_thp_have_their_block_aligns() {
        let ima = parse(&v3(0x0040_0000, 32_000, 1, 0x200)).expect("ima");
        assert_eq!(
            (ima.codec_name, ima.block_align, ima.bits_per_coded_sample),
            ("adpcm_ima_wav", 36, 4)
        );
        let psx = parse(&v3(0x0080_0000, 32_000, 2, 0x200)).expect("psx");
        assert_eq!((psx.codec_name, psx.block_align), ("adpcm_psx", 32));
        let thp = parse(&v3(0x0200_0000, 32_000, 2, 0x200)).expect("thp");
        assert_eq!((thp.codec_name, thp.block_align), ("adpcm_thp", 16));
        assert_eq!(thp.extradata.len(), 64);
    }

    #[test]
    fn thp_coefficients_are_read_in_steps_of_46_bytes() {
        let mut bytes = v3(0x0200_0000, 32_000, 2, 0x300);
        bytes[THP_BASE_V3 + THP_STEP] = 0xAB;
        let header = parse(&bytes).expect("thp");
        assert_eq!(header.extradata[32], 0xAB, "first byte of channel 1");
        assert_eq!(header.extradata[0], 0);
    }

    #[test]
    fn version_four_thp_reads_every_field() {
        let thp = parse(&v4(0x4000_0802, 44_100, 1, 0x200)).expect("thp");
        assert_eq!(thp.version, 4);
        assert_eq!((thp.codec_name, thp.block_align), ("adpcm_thp", 8));
        assert_eq!((thp.channels, thp.sample_rate, thp.duration), (1, 44_100, 999));
        assert_eq!(thp.data_offset, 0x80 + 0x30);
        assert_eq!(thp.extradata.len(), 32);
    }

    #[test]
    fn xma2_is_refused_at_every_channel_count_the_reference_was_run_on() {
        for channels in [1u16, 2, 3, 4, 8] {
            assert!(
                parse(&v4(0x4000_1001, 44_100, channels, 0x200)).is_err(),
                "{channels} channels"
            );
        }
    }

    #[test]
    fn channel_limits_follow_the_reference() {
        assert!(parse(&v3(0x0040_0000, 32_000, 2, 0x200)).is_ok(), "IMA 2 channels");
        assert!(parse(&v3(0x0040_0000, 32_000, 3, 0x200)).is_err(), "IMA 3 channels");
        assert!(parse(&v3(0x0080_0000, 32_000, 8, 0x200)).is_ok(), "PSX 8 channels");
        assert!(parse(&v3(0x0080_0000, 32_000, 9, 0x200)).is_err(), "PSX 9 channels");
        assert!(parse(&v3(0x0200_0000, 32_000, 14, 0x200)).is_ok(), "THP 14 channels");
        assert!(parse(&v3(0x0200_0000, 32_000, 15, 0x200)).is_err(), "THP 15 channels");
        assert!(parse(&v3(0x100, 22_050, 512, 0x200)).is_ok(), "PCM 512 channels");
        assert!(parse(&v3(0x100, 22_050, 513, 0x200)).is_err(), "PCM 513 channels");
    }

    #[test]
    fn unknown_versions_and_format_codes_are_refused() {
        let mut version_five = v3(0x100, 22_050, 2, 0x200);
        version_five[3] = b'5';
        assert!(parse(&version_five).is_err(), "version 5");
        assert!(parse(&v4(0x1234_5678, 22_050, 2, 0x200)).is_err(), "unknown v4 format");
        assert!(parse(&v3(0x0000_0001, 22_050, 2, 0x200)).is_err(), "unknown v3 flags");
    }

    #[test]
    fn rate_and_channel_refusals_follow_the_reader() {
        assert!(parse(&v3(0x100, 0, 2, 0x200)).is_err(), "rate zero");
        assert!(
            parse(&v3(0x100, 0x8000_0000, 2, 0x200)).is_err(),
            "rate negative as a C int"
        );
        assert!(parse(&v3(0x100, 22_050, 0, 0x200)).is_err(), "v3 channels zero");
        assert!(parse(&v4(0x4000_1001, 22_050, 0, 0x200)).is_err(), "v4 channels zero");
    }

    #[test]
    fn a_cut_header_is_refused() {
        let bytes = v3(0x100, 22_050, 2, 0x200);
        assert!(parse(&bytes[..80]).is_err(), "cut before the channels");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
