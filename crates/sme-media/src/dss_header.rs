// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2014 Oleksij Rempel <linux@rempel-privat.de>
// Copyright (c) Stratos Contributors. Modified: ported the DSS header reader to Rust, 2026-11-05.
// Derived from: ffmpeg/libavformat/dss.c @ 1041abdc962f

//! The DSS header: what `dss_probe` and `dss_read_header` (`libavformat/dss.c`) make of a Digital Speech Standard
//! file. **Not wired** into `sme probe` yet.
//!
//! The file starts with a version byte (2 or 3, then `dss`). The version times 512 is the size of the header; the audio
//! starts there. The header holds the author (16 bytes at 12), the end date (12 bytes at 50, `YYMMDDhhmmss`), the comment
//! (64 bytes at 798) and the codec byte at 676: 0 is DSS SP (11025 Hz, mono, a format bit rate of 13860), 2 is G.723.1
//! (8000 Hz, mono). Any other codec is refused with [`Error::Unsupported`], as the reader refuses it with
//! `AVERROR_PATCHWELCOME`.
//!
//! **Not ported:** the metadata values (author, date, comment) are read and checked for their lengths and the date's
//! format, but the header does not return them: the tag names and the two-digit year rule belong to the wiring job.
//!
//! **Differences** from the reader: the date check reproduces `sscanf("%2d%2d%2d%2d%2d%2d")` on the 12 bytes, which stops at
//! a NUL byte as a C string does.

use crate::malformed::{Error, Malformed};

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The tag after the version byte: `dss`.
pub const DSS_TAG: [u8; 3] = *b"dss";
/// Size of one header block: the header is `version * 512` bytes (`DSS_BLOCK_SIZE`).
pub const BLOCK_SIZE: u32 = 512;
/// Offset and size of the author string (`DSS_HEAD_OFFSET_AUTHOR`, `DSS_AUTHOR_SIZE`).
pub const AUTHOR_OFFSET: u64 = 0xc;
/// Size of the author string.
pub const AUTHOR_SIZE: usize = 16;
/// Offset of the end date (`DSS_HEAD_OFFSET_END_TIME`).
pub const END_TIME_OFFSET: u64 = 0x32;
/// Size of a date string (`DSS_TIME_SIZE`).
pub const TIME_SIZE: usize = 12;
/// Offset of the codec byte (`DSS_HEAD_OFFSET_ACODEC`).
pub const CODEC_OFFSET: u64 = 0x2a4;
/// Offset of the comment (`DSS_HEAD_OFFSET_COMMENT`).
pub const COMMENT_OFFSET: u64 = 0x31e;
/// Size of the comment (`DSS_COMMENT_SIZE`).
pub const COMMENT_SIZE: usize = 64;
/// Codec byte of DSS SP (`DSS_ACODEC_DSS_SP`).
pub const CODEC_DSS_SP: u8 = 0x0;
/// Codec byte of G.723.1 (`DSS_ACODEC_G723_1`).
pub const CODEC_G723_1: u8 = 0x2;
/// Sample rate of DSS SP.
pub const DSS_SP_SAMPLE_RATE: u32 = 11_025;
/// Sample rate of G.723.1.
pub const G723_1_SAMPLE_RATE: u32 = 8_000;
/// Format bit rate of DSS SP: `8 * (42 - 1) * 11025 * 512 / (506 * 264)`, computed in `int` by the reader.
pub const DSS_SP_BIT_RATE: u32 = 8 * 41 * DSS_SP_SAMPLE_RATE * 512 / (506 * 264);

/// The audio codec the header names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DssCodec {
    /// DSS SP (codec byte 0).
    DssSp,
    /// G.723.1 (codec byte 2).
    G723_1,
}

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DssHeader {
    /// The version byte (2 or 3 in a file the probe accepts; any value is read).
    pub version: u8,
    /// Size of the header in bytes, `version * 512`: where the audio starts.
    pub header_size: u32,
    /// The codec.
    pub codec: DssCodec,
    /// Sample rate of the stream.
    pub sample_rate: u32,
    /// The format bit rate the reader sets for DSS SP; `None` for G.723.1.
    pub format_bit_rate: Option<u32>,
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

/// The bytes `at..at + len`, or a malformed result when the file ends first (`avio_read` gives fewer bytes: `AVERROR_EOF`).
fn span<'a>(data: &'a [u8], at: u64, len: usize, reason: &'static str) -> Result<&'a [u8], Malformed> {
    let cut = || Malformed::new(at, reason);
    let start = usize::try_from(at).map_err(|_| cut())?;
    let end = start.checked_add(len).ok_or_else(cut)?;
    data.get(start..end).ok_or_else(cut)
}

/// The probe score: [`PROBE_SCORE`] when the first byte is 2 or 3 and `dss` follows; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let version = read_bytes::<1>(data, 0)[0];
    if (version == 2 || version == 3) && read_bytes::<3>(data, 1) == DSS_TAG {
        PROBE_SCORE
    } else {
        0
    }
}

/// C `isspace` in the C locale.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

/// How many of the six `%2d` conversions of `sscanf(text, "%2d%2d%2d%2d%2d%2d")` succeed on the 12 date bytes. A
/// conversion skips white space, takes an optional sign and up to two digits in total, and needs at least one digit. A NUL
/// byte ends the text, as it does for a C string.
fn date_conversions(text: &[u8; TIME_SIZE]) -> usize {
    let mut pos = 0usize;
    let mut done = 0usize;
    while done < 6 {
        while text.get(pos).is_some_and(|b| is_space(*b)) {
            pos += 1;
        }
        let field_start = pos;
        let mut digits = 0usize;
        if matches!(text.get(pos), Some(b'+' | b'-')) {
            pos += 1;
        }
        while pos - field_start < 2 && text.get(pos).is_some_and(u8::is_ascii_digit) {
            pos += 1;
            digits += 1;
        }
        if digits == 0 {
            break;
        }
        done += 1;
    }
    done
}

/// Parses the DSS header.
///
/// # Errors
///
/// [`Malformed`] when the author, the end date or the comment is cut short (the reader's `AVERROR_EOF`), or the end date does not
/// give six numbers. [`Error::Unsupported`] for a codec byte other than 0 or 2.
pub fn parse(data: &[u8]) -> Result<DssHeader, Error> {
    let version = read_bytes::<1>(data, 0)[0];
    let header_size = u32::from(version) * BLOCK_SIZE;
    span(data, AUTHOR_OFFSET, AUTHOR_SIZE, "DSS author cut short")?;
    let date = span(data, END_TIME_OFFSET, TIME_SIZE, "DSS end date cut short")?;
    let text: [u8; TIME_SIZE] = date
        .try_into()
        .map_err(|_| Malformed::new(END_TIME_OFFSET, "DSS end date cut short"))?;
    if date_conversions(&text) != 6 {
        return Err(Malformed::new(END_TIME_OFFSET, "DSS end date not six numbers").into());
    }
    span(data, COMMENT_OFFSET, COMMENT_SIZE, "DSS comment cut short")?;
    let codec_byte = read_bytes::<1>(data, usize::try_from(CODEC_OFFSET).unwrap_or(usize::MAX))[0];
    let (codec, sample_rate, format_bit_rate) = match codec_byte {
        CODEC_DSS_SP => (DssCodec::DssSp, DSS_SP_SAMPLE_RATE, Some(DSS_SP_BIT_RATE)),
        CODEC_G723_1 => (DssCodec::G723_1, G723_1_SAMPLE_RATE, None),
        _ => return Err(Error::Unsupported("DSS audio codec other than DSS SP and G.723.1")),
    };
    Ok(DssHeader {
        version,
        header_size,
        codec,
        sample_rate,
        format_bit_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header file: version, author, date at 50, comment, the codec byte at 676, and the audio after the header.
    fn file(version: u8, codec: u8, date: &[u8; 12]) -> Vec<u8> {
        let header = usize::from(version) * 512;
        let len = header.max(878) + 16;
        let mut out = vec![0u8; len];
        out[0] = version;
        out[1..4].copy_from_slice(&DSS_TAG);
        out[12..28].copy_from_slice(b"Author          ");
        out[50..62].copy_from_slice(date);
        out[798..862].fill(b' ');
        out[676] = codec;
        out
    }

    #[test]
    fn probe_needs_version_two_or_three_and_the_tag() {
        assert_eq!(probe_score(&file(2, 0, b"060102030405")), PROBE_SCORE);
        assert_eq!(probe_score(&file(3, 0, b"060102030405")), PROBE_SCORE);
        assert_eq!(probe_score(&file(4, 0, b"060102030405")), 0);
        let mut no_tag = file(2, 0, b"060102030405");
        no_tag[2] = b'x';
        assert_eq!(probe_score(&no_tag), 0);
    }

    #[test]
    fn dss_sp_header_has_the_reader_rate_and_bit_rate() {
        let header = parse(&file(2, 0, b"060102030405")).expect("header");
        assert_eq!(header.codec, DssCodec::DssSp);
        assert_eq!(header.sample_rate, 11_025);
        assert_eq!(header.format_bit_rate, Some(13_860));
        assert_eq!(header.header_size, 1024);
    }

    #[test]
    fn g723_header_is_eight_kilohertz_with_no_format_bit_rate() {
        let header = parse(&file(3, 2, b"060102030405")).expect("header");
        assert_eq!(header.codec, DssCodec::G723_1);
        assert_eq!(header.sample_rate, 8_000);
        assert_eq!(header.format_bit_rate, None);
        assert_eq!(header.header_size, 1536);
    }

    #[test]
    fn unknown_codec_is_unsupported() {
        assert!(matches!(
            parse(&file(2, 1, b"060102030405")),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn date_needs_six_numbers() {
        assert!(
            parse(&file(2, 0, b"0601020304 5")).is_ok(),
            "a space before the last field is skipped"
        );
        assert!(parse(&file(2, 0, b"0601020304xx")).is_err(), "five numbers");
        assert!(parse(&file(2, 0, b"            ")).is_err(), "no numbers");
        assert!(
            parse(&file(2, 0, b"-6+1-2+3-455")).is_ok(),
            "signed two-character fields"
        );
    }

    #[test]
    fn cut_fields_are_refused() {
        let full = file(2, 0, b"060102030405");
        assert!(parse(&full[..20]).is_err(), "author cut");
        assert!(parse(&full[..61]).is_err(), "date cut");
        assert!(parse(&full[..700]).is_err(), "comment cut");
    }

    #[test]
    fn date_conversions_follow_sscanf_widths() {
        assert_eq!(date_conversions(b"123456789012"), 6);
        assert_eq!(date_conversions(b"1 2 3 4 5 6 "), 6);
        assert_eq!(
            date_conversions(b"12345\x00789012"),
            3,
            "the NUL ends the text after three fields"
        );
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..1200)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
