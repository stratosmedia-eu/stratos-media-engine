// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported the NIST SPHERE probe and text header to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/nistspheredec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/utils.c @ 1041abdc962f

//! The NIST SPHERE header: what `nist_probe` and `nist_read_header` (`libavformat/nistspheredec.c`) make of a file that
//! starts with `NIST_1A` and a newline. Wired into `sme probe` by `nist_probe.rs`.
//!
//! The header is text: `NIST_1A`, the header size (a decimal number on the second line), then `key type value` lines up to
//! `end_head`. The keys are read by their first bytes; the value is the third whitespace-separated field. The audio starts at
//! the header size. The reference reads lines with `ff_get_line` (at most 255 bytes kept, `\n`, `\r` or NUL ends a line) and
//! parses numbers with `sscanf`, which reads the longest numeric prefix and leaves the variable alone when there is none.
//!
//! Two limits of this port (not in the reference): [`MAX_HEADER_BYTES`] and [`MAX_LINES`], so that a file cannot make the
//! reader go on for long.

use crate::malformed::{Error, Malformed, Result};

/// The first eight bytes of every NIST SPHERE file (`nist_probe`: `AV_RL64("NIST_1A\n")`).
const MAGIC: &[u8; 8] = b"NIST_1A\n";
/// Probe score of a file with the magic: `AVPROBE_SCORE_MAX`.
pub const PROBE_MAX: u8 = 100;
/// Bytes kept per header line: `ff_get_line` into a 256-byte buffer keeps 255 (`maxlen - 1`).
const LINE_KEEP: usize = 255;
/// Largest header size this port accepts (not a limit of the reference): 1 MiB.
pub const MAX_HEADER_BYTES: i32 = 1 << 20;
/// Most header lines this port reads before `end_head` (not a limit of the reference).
pub const MAX_LINES: usize = 4096;
/// The largest channel count and bit count the reader accepts (`INT16_MAX`).
const INT16_MAX: i64 = i16::MAX as i64;

/// The NIST SPHERE header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NistHeader {
    /// The FFmpeg codec name: `pcm_*`, `pcm_alaw` or `pcm_mulaw`.
    pub codec_name: &'static str,
    /// Sample rate in hertz, as the reference's `int`: the header's value, 0 when the header does not give one.
    pub sample_rate: i32,
    /// Channel count from the header; 0 when the header does not give one (the reference does not check it at this point).
    pub channels: u32,
    /// Bits per sample: `sample_sig_bits`, or the sample size in bytes times 8 when that is missing.
    pub bits_per_sample: u32,
    /// Block align: `bits_per_sample * channels / 8`.
    pub block_align: u32,
    /// Offset of the first audio sample: the header size.
    pub data_offset: u64,
}

/// The probe score of a file, as `nist_probe` gives it: [`PROBE_MAX`] when the file starts with `NIST_1A` and a newline.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..MAGIC.len()) == Some(&MAGIC[..]) {
        PROBE_MAX
    } else {
        0
    }
}

/// Parses the NIST SPHERE header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the magic is missing, the header size is missing, not positive or above
/// [`MAX_HEADER_BYTES`], a line is past the header size, the header has more than [`MAX_LINES`] lines or no `end_head`,
/// the channel count, the byte size or the significant bits are out of range, or the header size is before the end of the
/// `end_head` line. [`Error::Unsupported`] for a sample coding the reader does not serve (`shorten`, an unknown name), a
/// sample byte format other than `01`, `10`, `1` or `mu-law`, and a sample size with no PCM codec.
pub fn parse(data: &[u8]) -> Result<NistHeader> {
    if probe_score(data) == 0 {
        return Err(Malformed::new(0, "not a NIST SPHERE file").into());
    }
    let mut lines = Lines {
        data,
        pos: 0,
        eof: false,
    };
    // The first line is `NIST_1A`, the second the header size.
    lines
        .next_line()
        .ok_or_else(|| Error::from(Malformed::new(0, "no NIST header size")))?;
    let size_line = lines
        .next_line()
        .ok_or_else(|| Error::from(Malformed::new(8, "no NIST header size")))?;
    let header_size = scan_int(size_line).and_then(|v| i32::try_from(v).ok()).unwrap_or(-1);
    if header_size <= 0 || header_size > MAX_HEADER_BYTES {
        return Err(Malformed::new(8, "invalid NIST header size").into());
    }

    let mut state = Fields::default();
    let mut lines_seen = 0usize;
    while let Some(line) = lines.next_line() {
        lines_seen += 1;
        if lines_seen > MAX_LINES {
            return Err(Malformed::new(lines.pos as u64, "too many NIST header lines").into());
        }
        if lines.pos >= usize::try_from(header_size).unwrap_or(usize::MAX) {
            return Err(Malformed::new(lines.pos as u64, "NIST header runs past its size").into());
        }
        if line.starts_with(b"end_head") {
            return state.finish(lines.pos, header_size);
        } else if line.starts_with(b"channel_count") {
            let channels = token_u32(line, 2).unwrap_or(0);
            if channels == 0 || i64::from(channels) > INT16_MAX {
                return Err(Malformed::new(lines.pos as u64, "invalid NIST channel count").into());
            }
            state.channels = channels;
        } else if line.starts_with(b"sample_byte_format") {
            let format = token(line, 2).unwrap_or(b"01");
            if format.eq_ignore_ascii_case(b"01") {
                state.big_endian = false;
            } else if format.eq_ignore_ascii_case(b"10") {
                state.big_endian = true;
            } else if format.eq_ignore_ascii_case(b"mu-law") {
                state.codec = Some("pcm_mulaw");
            } else if !format.eq_ignore_ascii_case(b"1") {
                return Err(Error::Unsupported(
                    "NIST sample byte format other than 01, 10, 1 or mu-law",
                ));
            }
        } else if line.starts_with(b"sample_coding") {
            state.coding = token(line, 2).unwrap_or(b"pcm").to_vec();
        } else if line.starts_with(b"sample_n_bytes") {
            let bytes = token_i64(line, 2).unwrap_or(0);
            if !(0..=INT16_MAX / 8).contains(&bytes) {
                return Err(Malformed::new(lines.pos as u64, "invalid NIST sample size").into());
            }
            state.bytes = bytes;
        } else if line.starts_with(b"sample_rate") {
            state.sample_rate = token_i64(line, 2)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(state.sample_rate);
        } else if line.starts_with(b"sample_sig_bits") {
            let bits = token_i64(line, 2).unwrap_or(0);
            if bits <= 0 || bits > INT16_MAX {
                return Err(Malformed::new(lines.pos as u64, "invalid NIST significant bits").into());
            }
            state.bits = bits;
        }
        // `sample_count` and the other keys carry no value the stream needs here.
    }
    Err(Malformed::new(lines.pos as u64, "NIST header has no end_head").into())
}

/// The state the keys fill in before `end_head`, with the reference's defaults.
#[derive(Debug)]
struct Fields {
    codec: Option<&'static str>,
    coding: Vec<u8>,
    big_endian: bool,
    bytes: i64,
    bits: i64,
    sample_rate: i32,
    channels: u32,
}

impl Default for Fields {
    fn default() -> Self {
        Self {
            codec: None,
            coding: b"pcm".to_vec(),
            big_endian: false,
            bytes: 0,
            bits: 0,
            sample_rate: 0,
            channels: 0,
        }
    }
}

impl Fields {
    /// What `end_head` does: fix the sample size and the codec, then the header ends at the header size.
    fn finish(&mut self, pos: usize, header_size: i32) -> Result<NistHeader> {
        let bits = if self.bits == 0 { self.bytes * 8 } else { self.bits };
        let codec = if self.coding.eq_ignore_ascii_case(b"pcm") {
            match self.codec {
                Some(codec) => codec,
                None => pcm_codec(bits, self.big_endian)
                    .ok_or(Error::Unsupported("NIST sample size without a PCM codec"))?,
            }
        } else if self.coding.eq_ignore_ascii_case(b"alaw") {
            "pcm_alaw"
        } else if self.coding.eq_ignore_ascii_case(b"ulaw") || self.coding.eq_ignore_ascii_case(b"mu-law") {
            "pcm_mulaw"
        } else if self
            .coding
            .get(..20)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"pcm,embedded-shorten"))
        {
            return Err(Error::Unsupported("NIST pcm,embedded-shorten (shorten)"));
        } else {
            return Err(Error::Unsupported("NIST sample coding this reader does not serve"));
        };
        let block_align = bits * i64::from(self.channels) / 8;
        if pos > usize::try_from(header_size).unwrap_or(usize::MAX) {
            return Err(Malformed::new(pos as u64, "NIST end_head is past the header size").into());
        }
        Ok(NistHeader {
            codec_name: codec,
            sample_rate: self.sample_rate,
            channels: self.channels,
            bits_per_sample: u32::try_from(bits).unwrap_or(0),
            block_align: u32::try_from(block_align).unwrap_or(0),
            data_offset: u64::try_from(header_size).unwrap_or(0),
        })
    }
}

/// The PCM codec for a bit count, as `ff_get_pcm_codec_id` gives it for signed integers (`sflags` 0xFFFF).
fn pcm_codec(bits: i64, big_endian: bool) -> Option<&'static str> {
    if !(1..=64).contains(&bits) {
        return None;
    }
    Some(match ((bits + 7) >> 3, big_endian) {
        (1, _) => "pcm_s8",
        (2, false) => "pcm_s16le",
        (2, true) => "pcm_s16be",
        (3, false) => "pcm_s24le",
        (3, true) => "pcm_s24be",
        (4, false) => "pcm_s32le",
        (4, true) => "pcm_s32be",
        (8, false) => "pcm_s64le",
        (8, true) => "pcm_s64be",
        _ => return None,
    })
}

/// The lines of the header, read as `ff_get_line` reads them.
struct Lines<'a> {
    data: &'a [u8],
    pos: usize,
    eof: bool,
}

impl<'a> Lines<'a> {
    /// The next line without its terminator (kept up to [`LINE_KEEP`] bytes), or `None` once the file ends.
    /// `pos` is left after the terminator, as `avio_tell` reports it.
    fn next_line(&mut self) -> Option<&'a [u8]> {
        if self.eof || self.pos >= self.data.len() {
            self.eof = true;
            return None;
        }
        let start = self.pos;
        let rest = self.data.get(start..)?;
        let end = rest.iter().position(|&b| b == b'\n' || b == b'\r' || b == 0);
        let (line_len, consumed) = match end {
            Some(i) => {
                let mut consumed = i + 1;
                // A `\r` followed by `\n` is one terminator.
                if rest.get(i) == Some(&b'\r') && rest.get(i + 1) == Some(&b'\n') {
                    consumed += 1;
                }
                (i, consumed)
            }
            None => {
                self.eof = true;
                (rest.len(), rest.len())
            }
        };
        self.pos = start + consumed;
        let kept = rest.get(..line_len.min(LINE_KEEP))?;
        Some(kept)
    }
}

/// The `n`th whitespace-separated field of a line (0-based), as `sscanf`'s `%s` gives it.
fn token(line: &[u8], n: usize) -> Option<&[u8]> {
    line.split(|b| b.is_ascii_whitespace()).filter(|t| !t.is_empty()).nth(n)
}

/// A signed integer at the start of a field, the way `sscanf("%d")` reads it: an optional sign, then digits; `None` when
/// there are none. Values outside the 64-bit range are refused.
fn scan_int(text: &[u8]) -> Option<i64> {
    let skipped = text.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(text.len());
    let text = text.get(skipped..)?;
    let (negative, digits) = match text.first() {
        Some(b'-') => (true, text.get(1..)?),
        Some(b'+') => (false, text.get(1..)?),
        _ => (false, text),
    };
    let len = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    if len == 0 {
        return None;
    }
    let value: i64 = std::str::from_utf8(digits.get(..len)?).ok()?.parse().ok()?;
    Some(if negative { -value } else { value })
}

/// The `n`th field of a line as a signed number (`%*s %*s %d` reads the third field).
fn token_i64(line: &[u8], n: usize) -> Option<i64> {
    token(line, n).and_then(scan_int)
}

/// The `n`th field of a line as an unsigned 32-bit number (`%u`): a negative value wraps, as `sscanf` does.
fn token_u32(line: &[u8], n: usize) -> Option<u32> {
    token_i64(line, n).map(|v| u32::try_from(v & 0xFFFF_FFFF).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAD: usize = 32;

    /// The header text plus audio bytes, with the header size equal to the text length (so the audio starts after it).
    fn file(keys: &[&str]) -> Vec<u8> {
        let mut lines: Vec<&str> = keys.to_vec();
        lines.push("end_head");
        let mut text = b"NIST_1A\n".to_vec();
        // The size line is padded to a fixed width, as NIST files are: its own length is part of the header size.
        let body: Vec<u8> = lines.iter().flat_map(|l| [l.as_bytes(), b"\n"].concat()).collect();
        // Real files pad the header after `end_head` (the reference refuses a header that ends at its size).
        let size = 8 + 11 + body.len() + PAD;
        text.extend_from_slice(format!("{size:>10}\n").as_bytes());
        text.extend_from_slice(&body);
        text.extend_from_slice(&[0; PAD]);
        text.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]);
        text
    }

    #[test]
    fn pcm_16_bit_little_endian_mono_8000() {
        let bytes = file(&[
            "sample_count -i 4",
            "sample_rate -i 8000",
            "sample_n_bytes -i 2",
            "channel_count -i 1",
            "sample_byte_format -s2 01",
            "sample_coding -s3 pcm",
        ]);
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed.codec_name, "pcm_s16le");
        assert_eq!(
            (
                parsed.sample_rate,
                parsed.channels,
                parsed.bits_per_sample,
                parsed.block_align
            ),
            (8000, 1, 16, 2)
        );
        assert_eq!(parsed.data_offset, bytes.len() as u64 - 4);
    }

    #[test]
    fn big_endian_format_and_alaw_coding() {
        let bytes = file(&[
            "sample_rate -i 8000",
            "sample_n_bytes -i 2",
            "channel_count -i 2",
            "sample_byte_format -s2 10",
            "sample_coding -s3 pcm",
        ]);
        assert_eq!(parse(&bytes).unwrap().codec_name, "pcm_s16be");
        let alaw = file(&[
            "sample_rate -i 8000",
            "sample_n_bytes -i 1",
            "channel_count -i 1",
            "sample_coding -s4 alaw",
        ]);
        assert_eq!(parse(&alaw).unwrap().codec_name, "pcm_alaw");
    }

    #[test]
    fn ulaw_coding_and_mu_law_format() {
        let ulaw = file(&[
            "sample_rate -i 8000",
            "sample_n_bytes -i 1",
            "channel_count -i 1",
            "sample_coding -s4 ulaw",
        ]);
        assert_eq!(parse(&ulaw).unwrap().codec_name, "pcm_mulaw");
        let format = file(&[
            "sample_rate -i 8000",
            "sample_n_bytes -i 1",
            "channel_count -i 1",
            "sample_byte_format -s6 mu-law",
        ]);
        assert_eq!(parse(&format).unwrap().codec_name, "pcm_mulaw");
    }

    #[test]
    fn significant_bits_override_the_byte_size() {
        let bytes = file(&[
            "sample_rate -i 8000",
            "sample_n_bytes -i 2",
            "sample_sig_bits -i 12",
            "channel_count -i 1",
        ]);
        let parsed = parse(&bytes).unwrap();
        assert_eq!((parsed.codec_name, parsed.bits_per_sample), ("pcm_s16le", 12));
    }

    #[test]
    fn a_byte_format_of_one_is_accepted_and_others_are_unsupported() {
        let one = file(&[
            "sample_rate -i 8000",
            "sample_n_bytes -i 1",
            "channel_count -i 1",
            "sample_byte_format -s1 1",
        ]);
        assert!(parse(&one).is_ok());
        let other = file(&[
            "sample_rate -i 8000",
            "sample_n_bytes -i 1",
            "channel_count -i 1",
            "sample_byte_format -s2 99",
        ]);
        assert!(matches!(parse(&other), Err(Error::Unsupported(_))));
    }

    #[test]
    fn shorten_and_unknown_codings_are_unsupported() {
        let shorten = file(&[
            "sample_rate -i 8000",
            "sample_n_bytes -i 2",
            "channel_count -i 1",
            "sample_coding -s20 pcm,embedded-shorten",
        ]);
        assert!(matches!(parse(&shorten), Err(Error::Unsupported(_))));
        let unknown = file(&[
            "sample_rate -i 8000",
            "sample_n_bytes -i 2",
            "channel_count -i 1",
            "sample_coding -s4 ieee",
        ]);
        assert!(matches!(parse(&unknown), Err(Error::Unsupported(_))));
    }

    #[test]
    fn a_missing_end_head_is_malformed() {
        let mut bytes = b"NIST_1A\n".to_vec();
        bytes.extend_from_slice(b"       200\nsample_rate -i 8000\n");
        assert!(matches!(parse(&bytes), Err(Error::Malformed(_))));
    }

    #[test]
    fn bad_numbers_are_malformed() {
        let zero_channels = file(&["sample_rate -i 8000", "sample_n_bytes -i 2", "channel_count -i 0"]);
        assert!(matches!(parse(&zero_channels), Err(Error::Malformed(_))));
        let huge_bytes = file(&["sample_rate -i 8000", "sample_n_bytes -i 9999", "channel_count -i 1"]);
        assert!(matches!(parse(&huge_bytes), Err(Error::Malformed(_))));
        let zero_bits = file(&["sample_rate -i 8000", "sample_sig_bits -i 0", "channel_count -i 1"]);
        assert!(matches!(parse(&zero_bits), Err(Error::Malformed(_))));
    }

    #[test]
    fn a_zero_or_missing_header_size_is_malformed() {
        let mut zero = b"NIST_1A\n".to_vec();
        zero.extend_from_slice(b"         0\nend_head\n");
        assert!(matches!(parse(&zero), Err(Error::Malformed(_))));
        let mut missing = b"NIST_1A\n".to_vec();
        missing.extend_from_slice(b"size\n");
        assert!(matches!(parse(&missing), Err(Error::Malformed(_))));
    }

    #[test]
    fn the_probe_needs_the_magic_line() {
        assert_eq!(probe_score(b"NIST_1A\nrest"), PROBE_MAX);
        assert_eq!(probe_score(b"NIST_1B\n"), 0);
        assert_eq!(probe_score(b"NIST"), 0);
    }

    #[test]
    fn every_prefix_shorter_than_the_header_is_an_error_not_a_panic() {
        let bytes = file(&["sample_rate -i 8000", "sample_n_bytes -i 2", "channel_count -i 1"]);
        let size = parse(&bytes).unwrap().data_offset as usize;
        // The header is complete at the newline of its `end_head` line (`ff_get_line` takes a line that ends at EOF too).
        for len in 0..size - PAD - 1 {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }
    }
}
