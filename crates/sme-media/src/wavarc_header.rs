// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2023 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Waveform Archiver header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/wavarc.c @ 1041abdc962f

//! The Waveform Archiver header: what `wavarc_probe` and `wavarc_read_header` (`libavformat/wavarc.c`) make of a
//! WavArc file. **Not wired** into `sme probe` yet.
//!
//! The file starts with a name: one length byte, the name, a zero byte, then the codec tag (32 bits, little-endian). A
//! 36-byte block follows; its size field (at 4 within the block) gives the length of the archived data. The fmt
//! payload (at least 12 bytes, its length in the block at 32) follows the block and is kept with it as extradata. The
//! extradata must hold `RIFF` at 16, `WAVE` at 24 and `fmt ` at 28. The channel count (16 bits) is at 38 and the
//! sample rate at 40, both in the fmt payload. After the fmt payload comes a chunk walk to the `data` chunk; the audio
//! starts after its size field.
//!
//! **Differences** from the reader:
//! - The reader accepts a file whose chunk walk finds no `data` chunk and starts the packets wherever the walk stopped.
//!   The port refuses it, so no served answer depends on that position: a wrong answer is worse than a fallback.
//! - A zero or negative sample rate is refused. The reader passes it on to the timebase, which is not a usable stream.
//! - A channel count other than 1 or 2 is refused. The reader sets the default layout, which has none for those counts,
//!   and the reference's decoder then fails to open the stream (measured with `ffprobe` 8.1.3 on 3, 4, 5, 6 and 8
//!   channels; channels 0 and a zero rate fail the same way).
//! - The reader's packet size (`FFMIN(left, 1024)`) and end position are not part of the header and are not ported.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// The codec name.
pub const CODEC_NAME: &str = "wavarc";
/// The fixed block after the codec tag: 36 bytes the reader copies into the extradata before the fmt payload.
pub const BLOCK_LEN: usize = 36;
/// The shortest fmt payload the reader accepts (`fmt_len < 12` is invalid).
pub const MIN_FMT_LEN: u32 = 12;
/// The codec tags the probe accepts (`0CPY`, `1DIF`, `2SLP`, `3NLP`, `4ALP`, `5ELP`, little-endian).
pub const CODEC_TAGS: [[u8; 4]; 6] = [*b"0CPY", *b"1DIF", *b"2SLP", *b"3NLP", *b"4ALP", *b"5ELP"];

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavArcHeader {
    /// The codec tag as a little-endian 32-bit value (`par->codec_tag`).
    pub codec_tag: u32,
    /// Channels: 1 or 2 (the field at 38 of the extradata, checked as described in the module docs).
    pub channels: u32,
    /// Sample rate in Hz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// Where the audio starts: the byte after the `data` chunk's size field.
    pub data_offset: u64,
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

/// The probe score: [`PROBE_SCORE`] when the name length is not zero or too long for the probe buffer, the zero byte
/// after the name is zero, and the codec tag is one of [`CODEC_TAGS`]; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let len = usize::from(read_bytes::<1>(data, 0)[0]);
    if len == 0 || len + 6 >= data.len() {
        return 0;
    }
    if read_bytes::<1>(data, len + 1)[0] != 0 {
        return 0;
    }
    let tag = read_bytes::<4>(data, len + 2);
    if CODEC_TAGS.contains(&tag) { PROBE_SCORE } else { 0 }
}

/// Parses the WavArc header.
///
/// # Errors
///
/// [`Malformed`] when the name length is zero, the byte after the name is not zero, the file ends inside the block or the
/// fmt payload, the fmt payload is shorter than [`MIN_FMT_LEN`], the RIFF, WAVE or fmt tags are wrong, the channel count
/// is not 1 or 2, the sample rate is not 1 to `i32::MAX`, or the chunk walk finds no `data` chunk inside the file.
pub fn parse(data: &[u8]) -> Result<WavArcHeader, Malformed> {
    let name_len = usize::from(read_bytes::<1>(data, 0)[0]);
    if name_len == 0 {
        return Err(Malformed::new(0, "WavArc name length is zero"));
    }
    let zero_at = 1 + name_len;
    if read_bytes::<1>(data, zero_at)[0] != 0 {
        return Err(Malformed::new(zero_at as u64, "WavArc byte after the name is not zero"));
    }
    let codec_tag = le32(data, zero_at + 1);
    let block_at = zero_at + 5;
    let block_end = block_at
        .checked_add(BLOCK_LEN)
        .ok_or_else(|| Malformed::new(block_at as u64, "WavArc block offset overflows"))?;
    if block_end > data.len() {
        return Err(Malformed::new(block_at as u64, "WavArc block cut short"));
    }
    let fmt_len = le32(data, block_at + 32);
    if fmt_len < MIN_FMT_LEN {
        return Err(Malformed::new(
            (block_at + 32) as u64,
            "WavArc fmt payload shorter than 12 bytes",
        ));
    }
    let fmt_len = usize::try_from(fmt_len).map_err(|_| Malformed::new((block_at + 32) as u64, "WavArc fmt length"))?;
    let fmt_end = block_end
        .checked_add(fmt_len)
        .ok_or_else(|| Malformed::new(block_end as u64, "WavArc fmt offset overflows"))?;
    if fmt_end > data.len() {
        return Err(Malformed::new(block_end as u64, "WavArc fmt payload cut short"));
    }
    // The extradata: the block followed by the fmt payload, as the reader copies it.
    let block = data.get(block_at..fmt_end).unwrap_or(&[]);

    if read_bytes::<4>(block, 16) != *b"RIFF" {
        return Err(Malformed::new(block_at as u64 + 16, "WavArc RIFF tag missing"));
    }
    if read_bytes::<4>(block, 24) != *b"WAVE" {
        return Err(Malformed::new(block_at as u64 + 24, "WavArc WAVE tag missing"));
    }
    if read_bytes::<4>(block, 28) != *b"fmt " {
        return Err(Malformed::new(block_at as u64 + 28, "WavArc fmt tag missing"));
    }
    let channels = u32::from(le16(block, 38));
    if !(1..=2).contains(&channels) {
        return Err(Malformed::new(
            block_at as u64 + 38,
            "WavArc channel count other than 1 or 2",
        ));
    }
    let sample_rate = le32(block, 40);
    if !i32::try_from(sample_rate).is_ok_and(|rate| rate > 0) {
        return Err(Malformed::new(block_at as u64 + 40, "WavArc sample rate not positive"));
    }

    // The chunk walk from the end of the fmt payload to the `data` chunk. Each step moves at least 8 bytes forward.
    let mut pos = fmt_end;
    let data_offset = loop {
        if pos.checked_add(8).is_none_or(|end| end > data.len()) {
            return Err(Malformed::new(
                pos as u64,
                "WavArc chunk walk finds no data chunk in the file",
            ));
        }
        if read_bytes::<4>(data, pos) == *b"data" {
            break pos + 8;
        }
        let size = usize::try_from(le32(data, pos + 4)).unwrap_or(usize::MAX);
        pos = pos
            .checked_add(8)
            .and_then(|next| next.checked_add(size))
            .ok_or_else(|| Malformed::new(pos as u64, "WavArc chunk size overflows"))?;
    };

    Ok(WavArcHeader {
        codec_tag,
        channels,
        sample_rate,
        data_offset: data_offset as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WavArc file: the name, the zero byte, the codec tag, the block with the given data size, the fmt payload of the
    /// given length with the given channels and rate, and a `data` chunk header.
    fn file(name: &[u8], tag: &[u8; 4], channels: u16, rate: u32, fmt_len: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(name.len() as u8);
        out.extend_from_slice(name);
        out.push(0);
        out.extend_from_slice(tag);
        let mut block = vec![0u8; BLOCK_LEN];
        block[0..4].copy_from_slice(b"WAVC");
        block[4..8].copy_from_slice(&1_000u32.to_le_bytes());
        block[16..20].copy_from_slice(b"RIFF");
        block[20..24].copy_from_slice(&1_000u32.to_le_bytes());
        block[24..28].copy_from_slice(b"WAVE");
        block[28..32].copy_from_slice(b"fmt ");
        block[32..36].copy_from_slice(&fmt_len.to_le_bytes());
        out.extend_from_slice(&block);
        let mut fmt = vec![0u8; fmt_len as usize];
        if fmt.len() >= 4 {
            fmt[0..2].copy_from_slice(&1u16.to_le_bytes());
        }
        if fmt.len() >= 4 {
            fmt[2..4].copy_from_slice(&channels.to_le_bytes());
        }
        if fmt.len() >= 8 {
            fmt[4..8].copy_from_slice(&rate.to_le_bytes());
        }
        out.extend_from_slice(&fmt);
        out.extend_from_slice(b"data");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&[0x55; 64]);
        out
    }

    #[test]
    fn header_reads_the_tag_channels_rate_and_data_offset() {
        let bytes = file(b"ab", b"1DIF", 2, 22_050, 16);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.codec_tag, u32::from_le_bytes(*b"1DIF"));
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 22_050);
        // Name 1 + 2, zero 1, tag 4, block 36, fmt 16, then the 8-byte `data` header.
        assert_eq!(header.data_offset, (1 + 2 + 1 + 4 + 36 + 16 + 8) as u64);
    }

    #[test]
    fn probe_needs_the_zero_byte_and_a_known_tag() {
        assert_eq!(probe_score(&file(b"ab", b"0CPY", 1, 8_000, 16)), PROBE_SCORE);
        assert_eq!(probe_score(&file(b"ab", b"5ELP", 1, 8_000, 16)), PROBE_SCORE);
        assert_eq!(probe_score(&file(b"ab", b"6ELP", 1, 8_000, 16)), 0, "unknown tag");
        let mut no_zero = file(b"ab", b"0CPY", 1, 8_000, 16);
        no_zero[3] = 1;
        assert_eq!(probe_score(&no_zero), 0, "byte after the name not zero");
        assert_eq!(probe_score(&[0]), 0, "name length zero");
        assert_eq!(probe_score(&[]), 0);
    }

    #[test]
    fn name_length_zero_and_nonzero_zero_byte_are_refused() {
        let mut no_name = file(b"ab", b"0CPY", 1, 8_000, 16);
        no_name[0] = 0;
        assert!(parse(&no_name).is_err());
        let mut no_zero = file(b"ab", b"0CPY", 1, 8_000, 16);
        no_zero[3] = 7;
        assert!(parse(&no_zero).is_err());
    }

    #[test]
    fn fmt_payload_below_twelve_bytes_is_refused() {
        assert!(parse(&file(b"ab", b"0CPY", 1, 8_000, 11)).is_err());
        assert!(parse(&file(b"ab", b"0CPY", 1, 8_000, 12)).is_ok());
    }

    #[test]
    fn wrong_riff_wave_or_fmt_tags_are_refused() {
        for at in [16usize, 24, 28] {
            let mut bytes = file(b"ab", b"0CPY", 1, 8_000, 16);
            let pos = 1 + 2 + 1 + 4 + at;
            bytes[pos] = b'X';
            assert!(parse(&bytes).is_err(), "tag at {at}");
        }
    }

    #[test]
    fn channel_counts_other_than_one_or_two_are_refused() {
        for channels in [0u16, 3, 6, 8] {
            assert!(
                parse(&file(b"ab", b"0CPY", channels, 8_000, 16)).is_err(),
                "{channels} channels"
            );
        }
        assert!(parse(&file(b"ab", b"0CPY", 1, 8_000, 16)).is_ok(), "mono");
        assert!(parse(&file(b"ab", b"0CPY", 2, 8_000, 16)).is_ok(), "stereo");
    }

    #[test]
    fn zero_and_out_of_range_rates_are_refused() {
        assert!(parse(&file(b"ab", b"0CPY", 1, 0, 16)).is_err());
        assert!(parse(&file(b"ab", b"0CPY", 1, 0x8000_0000, 16)).is_err());
        assert!(parse(&file(b"ab", b"0CPY", 1, 0x7FFF_FFFF, 16)).is_ok());
    }

    #[test]
    fn a_file_with_no_data_chunk_is_refused() {
        let mut bytes = file(b"ab", b"0CPY", 1, 8_000, 16);
        let at = bytes.len() - 64 - 8;
        bytes[at..at + 4].copy_from_slice(b"LIST");
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn a_cut_file_is_refused() {
        let bytes = file(b"ab", b"0CPY", 1, 8_000, 16);
        for cut in [0usize, 3, 10, 40, 50] {
            assert!(parse(&bytes[..cut]).is_err(), "cut at {cut}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
