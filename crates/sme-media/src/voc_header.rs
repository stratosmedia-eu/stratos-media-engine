// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Aurelien Jacobs <aurel@gnuage.org>
// Copyright (c) Stratos Contributors. Modified: ported the Creative Voice header and its first audio block to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/vocdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/voc_packet.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/voc.c @ 1041abdc962f

//! The Creative Voice File header: what `voc_probe`, `voc_read_header` and the first audio block read by
//! `ff_voc_get_packet` make of a `.voc` file. **Not wired** into `sme probe` yet.
//!
//! The file starts with the 20-byte magic `Creative Voice File` and 0x1A, the header size (which must be 26), the version
//! and a check word (`~version + 0x1234`). Blocks follow: a type byte, a 24-bit little-endian length and the body. The
//! reader skips the blocks that carry no audio (silence, markers, text, repetitions) and takes the first audio block:
//!
//! - type 0x01 (voice data): the rate byte `1000000 / (256 - byte)` and the codec byte;
//! - type 0x08 (extended): a 16-bit rate `256000000 / (channels * (65536 - rate))`, a codec byte and the channel count
//!   minus one, which applies to the voice data block that follows;
//! - type 0x09 (new voice data): a 32-bit rate, the bits per sample, the channel count and a 16-bit codec tag.
//!
//! The codec tags are PCM only: unsigned 8-bit (0x00), signed 16-bit little-endian (0x04), A-law (0x06) and µ-law
//! (0x07). The ADPCM tags (0x01 to 0x03, and 0x0200) fall back ([`Error::Unsupported`]), as does a header size other than
//! 26, as the reference refuses it.

use crate::malformed::{Error, Malformed, Result};

/// The magic at the start of every file (`ff_voc_magic`, `voc.c`): `Creative Voice File` and 0x1A.
const MAGIC: &[u8; 20] = b"Creative Voice File\x1A";
/// The header size the reader accepts (`voc_read_header`, `vocdec.c`): the magic, the size, the version and the check word.
const HEADER_SIZE: u16 = 26;
/// Offset of the first block: right after the 26-byte header.
const BLOCKS_START: usize = 26;
/// Offset of the version field (the probe reads it, and the check word after it).
const VERSION_OFFSET: usize = 22;
/// Offset of the check word.
const CHECK_OFFSET: usize = 24;
/// Non-audio blocks read before the first audio block. A file with more is malformed (security.md "limits on everything"):
/// the reference would read on, this reader stops, so that no file makes it loop for long.
const MAX_BLOCKS_BEFORE_AUDIO: usize = 1024;
/// Probe score for a file whose version and check word do not agree (`voc_probe` returns 10).
pub const PROBE_WEAK: u8 = 10;
/// Probe score for a file with the magic and a consistent version and check word (`AVPROBE_SCORE_MAX`).
pub const PROBE_MAX: u8 = 100;

const BLOCK_EOF: u8 = 0x00;
const BLOCK_VOICE_DATA: u8 = 0x01;
const BLOCK_VOICE_DATA_CONT: u8 = 0x02;
const BLOCK_EXTENDED: u8 = 0x08;
const BLOCK_NEW_VOICE_DATA: u8 = 0x09;

/// Rate numerator of the voice data rate byte (`voc_packet.c`): `1000000 / (256 - byte)`.
const VOICE_RATE_NUMERATOR: u32 = 1_000_000;
/// Rate numerator of the extended block (`voc_packet.c`): `256000000 / (channels * (65536 - rate))`.
const EXTENDED_RATE_NUMERATOR: u32 = 256_000_000;
/// The 16-bit rate field of the extended block counts down from this (`65536`).
const EXTENDED_RATE_BASE: u32 = 65_536;

/// The first audio block of a VOC file, as the reference's packet reader sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VocHeader {
    /// The file's version field (`0x010A` for version 1.10, the usual value).
    pub version: u16,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Channel count (at least 1).
    pub channels: u32,
    /// The FFmpeg codec name: `pcm_u8`, `pcm_s16le`, `pcm_alaw` or `pcm_mulaw`.
    pub codec_name: &'static str,
    /// Bits per sample: from the codec for a voice data block, from the block itself for a new voice data block.
    pub bits_per_sample: u32,
    /// Offset of the first audio sample in the file.
    pub data_offset: u64,
}

/// The probe score of a file, as `voc_probe` gives it: 0 when the magic is not there, [`PROBE_WEAK`] when the magic is there
/// but the version and check word disagree, [`PROBE_MAX`] otherwise. A file shorter than the version field scores
/// [`PROBE_WEAK`] when the magic is there (the reference reads the padding of its probe buffer; not checked).
pub fn probe_score(data: &[u8]) -> u8 {
    if !data.starts_with(MAGIC) {
        return 0;
    }
    match (le_bytes::<2>(data, VERSION_OFFSET), le_bytes::<2>(data, CHECK_OFFSET)) {
        (Some(version), Some(check))
            if expected_check(u16::from_le_bytes(version)) == i32::from(u16::from_le_bytes(check)) =>
        {
            PROBE_MAX
        }
        _ => PROBE_WEAK,
    }
}

/// `~version + 0x1234` in the reference's `int` arithmetic, which is negative for versions above 0x1233.
fn expected_check(version: u16) -> i32 {
    !i32::from(version) + 0x1234
}

/// Parses the header and the first audio block of a VOC file.
///
/// # Errors
///
/// [`Error::Malformed`] when the magic is missing, a block is cut off, a block the reader needs has a body too short for
/// its fields, the rate or the channel count is zero, the first audio block is a continuation (no voice data before it),
/// the file has no audio block, or more than [`MAX_BLOCKS_BEFORE_AUDIO`] blocks come first.
/// [`Error::Unsupported`] for a header size other than 26, an ADPCM codec, or a codec tag the table does not name.
pub fn parse(data: &[u8]) -> Result<VocHeader> {
    if !data.starts_with(MAGIC) {
        return Err(Malformed::new(0, "not a Creative Voice file").into());
    }
    let version = u16::from_le_bytes(read::<2>(data, VERSION_OFFSET, "truncated header")?);
    let size = u16::from_le_bytes(read::<2>(data, MAGIC.len(), "truncated header")?);
    if size != HEADER_SIZE {
        return Err(Error::Unsupported("VOC header size other than 26"));
    }

    let mut pending_rate: Option<u32> = None;
    let mut pending_channels: u32 = 1;
    let mut pos = BLOCKS_START;
    for _ in 0..MAX_BLOCKS_BEFORE_AUDIO {
        let kind = *data
            .get(pos)
            .ok_or_else(|| Malformed::new(at(pos), "truncated before the first audio block"))?;
        if kind == BLOCK_EOF {
            return Err(Malformed::new(at(pos), "no audio block before the end of the file").into());
        }
        let declared = u24(read::<3>(data, pos + 1, "truncated block header")?);
        let body = pos + 4;
        // A zero length means "to the end of the file" (the reference's seekable case).
        let len = if declared == 0 {
            data.len().saturating_sub(body)
        } else {
            declared
        };
        let end = body
            .checked_add(len)
            .ok_or_else(|| Malformed::new(at(body), "block length overflows"))?;
        match kind {
            BLOCK_VOICE_DATA => {
                if len < 2 {
                    return Err(Malformed::new(at(body), "voice data block shorter than its fields").into());
                }
                let fields = read::<2>(data, body, "truncated voice data block")?;
                let rate = pending_rate.unwrap_or(VOICE_RATE_NUMERATOR / (256 - u32::from(fields[0])));
                let (codec_name, bits) = pcm_codec(u16::from(fields[1]))?;
                check_fixed_fields(data, body + 2)?;
                return finish(version, rate, pending_channels, codec_name, bits, body + 2);
            }
            BLOCK_NEW_VOICE_DATA => {
                if len < 12 {
                    return Err(Malformed::new(at(body), "new voice data block shorter than its fields").into());
                }
                let rate = u32::from_le_bytes(read::<4>(data, body, "truncated voice data block")?);
                let bits = u32::from(read::<1>(data, body + 4, "truncated voice data block")?[0]);
                let channels = u32::from(read::<1>(data, body + 5, "truncated voice data block")?[0]);
                let tag = u16::from_le_bytes(read::<2>(data, body + 6, "truncated voice data block")?);
                let (codec_name, _) = pcm_codec(tag)?;
                check_fixed_fields(data, body + 12)?;
                return finish(version, rate, channels, codec_name, bits, body + 12);
            }
            BLOCK_EXTENDED => {
                // The reference reads four bytes and then continues at the next block, whatever the declared length.
                let fields = read::<4>(data, body, "truncated extended block")?;
                let channels = u32::from(fields[3]) + 1;
                let rate_field = u32::from(u16::from_le_bytes([fields[0], fields[1]]));
                let divisor = channels * (EXTENDED_RATE_BASE - rate_field);
                pending_rate = Some(EXTENDED_RATE_NUMERATOR / divisor);
                pending_channels = channels;
                pos = body + 4;
            }
            BLOCK_VOICE_DATA_CONT => {
                return Err(Malformed::new(at(pos), "continuation block before any voice data").into());
            }
            _ => {
                // Silence, markers, text, repetitions and unknown types carry nothing the header needs.
                if end > data.len() {
                    return Err(Malformed::new(at(body), "block runs past the end of the file").into());
                }
                pos = end;
            }
        }
    }
    Err(Malformed::new(at(pos), "too many blocks before the first audio block").into())
}

/// The reference skips the rest of the fixed fields of a block with the audio; those bytes must be in the file.
fn check_fixed_fields(data: &[u8], end: usize) -> Result<()> {
    if end > data.len() {
        return Err(Malformed::new(at(data.len()), "truncated voice data block").into());
    }
    Ok(())
}

/// Builds the result once the first audio block is known; zero channels or a zero rate are malformed.
fn finish(
    version: u16,
    sample_rate: u32,
    channels: u32,
    codec_name: &'static str,
    bits_per_sample: u32,
    data_offset: usize,
) -> Result<VocHeader> {
    if sample_rate == 0 {
        return Err(Malformed::new(at(data_offset), "zero sample rate").into());
    }
    if channels == 0 {
        return Err(Malformed::new(at(data_offset), "zero channels").into());
    }
    Ok(VocHeader {
        version,
        sample_rate,
        channels,
        codec_name,
        bits_per_sample,
        data_offset: at(data_offset),
    })
}

/// The PCM codec of a codec tag and its bits per sample (`ff_voc_codec_tags`, `voc.c`).
fn pcm_codec(tag: u16) -> Result<(&'static str, u32)> {
    match tag {
        0x00 => Ok(("pcm_u8", 8)),
        0x04 => Ok(("pcm_s16le", 16)),
        0x06 => Ok(("pcm_alaw", 8)),
        0x07 => Ok(("pcm_mulaw", 8)),
        0x01..=0x03 | 0x0200 => Err(Error::Unsupported("VOC ADPCM codec")),
        _ => Err(Error::Unsupported("VOC codec tag not in the table")),
    }
}

/// `N` bytes at `at`, or a malformed error naming the reason.
fn read<const N: usize>(data: &[u8], at_offset: usize, reason: &'static str) -> Result<[u8; N]> {
    data.get(at_offset..)
        .and_then(|rest| rest.first_chunk::<N>().copied())
        .ok_or_else(|| Error::from(Malformed::new(at(at_offset), reason)))
}

/// `N` bytes at `at`, when they are there.
fn le_bytes<const N: usize>(data: &[u8], at_offset: usize) -> Option<[u8; N]> {
    data.get(at_offset..)?.first_chunk::<N>().copied()
}

/// A 24-bit little-endian value.
fn u24(bytes: [u8; 3]) -> usize {
    let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]);
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// An offset as the `u64` the errors carry.
fn at(offset: usize) -> u64 {
    u64::try_from(offset).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The header followed by `blocks`.
    fn file(blocks: &[u8]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&HEADER_SIZE.to_le_bytes());
        out.extend_from_slice(&0x010Au16.to_le_bytes());
        out.extend_from_slice(&(!0x010Au16).wrapping_add(0x1234).to_le_bytes());
        out.extend_from_slice(blocks);
        out
    }

    fn u24_bytes(value: usize) -> [u8; 3] {
        let v = u32::try_from(value).unwrap_or(0).to_le_bytes();
        [v[0], v[1], v[2]]
    }

    /// A voice data block: type 1, length, rate byte, codec byte, samples.
    fn voice(rate_byte: u8, tag: u8, samples: &[u8]) -> Vec<u8> {
        let mut block = vec![BLOCK_VOICE_DATA];
        block.extend_from_slice(&u24_bytes(samples.len() + 2));
        block.extend_from_slice(&[rate_byte, tag]);
        block.extend_from_slice(samples);
        block
    }

    /// A block of type `kind` with `body` bytes.
    fn block(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![kind];
        out.extend_from_slice(&u24_bytes(body.len()));
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn voice_data_block_gives_rate_codec_and_offset() {
        let header = parse(&file(&voice(131, 0x00, &[0x80; 4]))).unwrap();
        assert_eq!(header.sample_rate, 8000);
        assert_eq!(header.channels, 1);
        assert_eq!(header.codec_name, "pcm_u8");
        assert_eq!(header.bits_per_sample, 8);
        assert_eq!(header.data_offset, 26 + 4 + 2);
        assert_eq!(header.version, 0x010A);
    }

    #[test]
    fn extended_block_sets_rate_and_channels_for_the_voice_data_after_it() {
        // The rate field the reference's muxer writes for 11025 Hz stereo: 65536 - 11610.
        let mut body = 53_926u16.to_le_bytes().to_vec();
        body.extend_from_slice(&[0x00, 1]);
        let mut blocks = block(BLOCK_EXTENDED, &body);
        blocks.extend(voice(0x83, 0x00, &[0x80; 2]));
        let header = parse(&file(&blocks)).unwrap();
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 11_024);
    }

    #[test]
    fn skipped_blocks_come_before_the_audio() {
        let mut blocks = block(0x03, &[0xAA, 0xBB]); // silence
        blocks.extend(block(0x04, b"x")); // marker
        blocks.extend(voice(0x83, 0x04, &[0; 4]));
        let header = parse(&file(&blocks)).unwrap();
        assert_eq!(header.codec_name, "pcm_s16le");
        assert_eq!(header.bits_per_sample, 16);
        assert_eq!(header.data_offset, (26 + 6 + 5 + 4 + 2) as u64);
    }

    #[test]
    fn new_voice_data_block_reads_its_own_fields() {
        let mut body = 16_000u32.to_le_bytes().to_vec();
        body.extend_from_slice(&[16, 2]);
        body.extend_from_slice(&0x0004u16.to_le_bytes());
        body.extend_from_slice(&[0; 4]);
        let header = parse(&file(&block(BLOCK_NEW_VOICE_DATA, &body))).unwrap();
        assert_eq!(
            (header.sample_rate, header.channels, header.bits_per_sample),
            (16_000, 2, 16)
        );
        assert_eq!(header.codec_name, "pcm_s16le");
        assert_eq!(header.data_offset, 26 + 4 + 12);
    }

    #[test]
    fn probe_scores_magic_and_check_word() {
        assert_eq!(probe_score(&file(&[])), PROBE_MAX);
        let mut bad = file(&[]);
        bad[24] ^= 1;
        assert_eq!(probe_score(&bad), PROBE_WEAK);
        assert_eq!(probe_score(b"RIFF...."), 0);
    }

    #[test]
    fn probe_check_word_uses_the_reference_int_arithmetic() {
        // ~0x5000 + 0x1234 in int is -15821: a 16-bit check word of 0xC2B3 (49843) does not match it.
        assert_eq!(expected_check(0x5000), -15_821);
        let mut data = file(&[]);
        data[22..24].copy_from_slice(&0x5000u16.to_le_bytes());
        data[24..26].copy_from_slice(&0xC2B3u16.to_le_bytes());
        assert_eq!(probe_score(&data), PROBE_WEAK);
    }

    #[test]
    fn malformed_and_truncated_files_are_errors_with_an_offset() {
        assert!(matches!(parse(b"not voc"), Err(Error::Malformed(m)) if m.offset == 0));
        let full = file(&voice(131, 0, &[0x80; 4]));
        for len in 0..full.len() {
            assert!(parse(&full[..len]).is_err() || len >= 26 + 6, "prefix {len}");
        }
        assert!(matches!(parse(&file(&[])), Err(Error::Malformed(m)) if m.reason.contains("truncated")));
        assert!(matches!(parse(&file(&[BLOCK_EOF])), Err(Error::Malformed(_))));
        assert!(matches!(
            parse(&file(&block(BLOCK_VOICE_DATA_CONT, &[0]))),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(&block(BLOCK_VOICE_DATA, &[0x80]))),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(&block(BLOCK_NEW_VOICE_DATA, &[0; 4]))),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(parse(&file(&[0x03, 200, 0, 0])), Err(Error::Malformed(_))));
    }

    #[test]
    fn zero_rate_and_zero_channels_are_malformed() {
        let mut body = 0u32.to_le_bytes().to_vec();
        body.extend_from_slice(&[8, 1, 0, 0, 0, 0, 0, 0]);
        assert!(matches!(
            parse(&file(&block(BLOCK_NEW_VOICE_DATA, &body))),
            Err(Error::Malformed(_))
        ));
        let mut body = 8000u32.to_le_bytes().to_vec();
        body.extend_from_slice(&[8, 0, 0, 0, 0, 0, 0, 0]);
        assert!(matches!(
            parse(&file(&block(BLOCK_NEW_VOICE_DATA, &body))),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn unsupported_inputs_fall_back() {
        let mut data = file(&[]);
        data[20..22].copy_from_slice(&30u16.to_le_bytes());
        assert!(matches!(parse(&data), Err(Error::Unsupported(_))));
        assert!(matches!(
            parse(&file(&voice(131, 0x01, &[0; 2]))),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            parse(&file(&voice(131, 0x0A, &[0; 2]))),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn block_count_is_limited() {
        let mut blocks = Vec::new();
        for _ in 0..=MAX_BLOCKS_BEFORE_AUDIO {
            blocks.extend_from_slice(&[0x03, 1, 0, 0, 0]);
        }
        assert!(matches!(parse(&file(&blocks)), Err(Error::Malformed(m)) if m.reason.contains("too many")));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }
    }
}
