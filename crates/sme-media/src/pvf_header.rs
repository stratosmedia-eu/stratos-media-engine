// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the PVF probe and text header to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/pvfdec.c @ 1041abdc962f

//! The PVF header: what `pvf_probe` and `pvf_read_header` (`libavformat/pvfdec.c`) make of a file that starts with
//! `PVF1` and a newline, then one text line `channels rate bits`. **Not wired** into `sme probe` yet.
//!
//! The line is read as `ff_get_line` reads it into a 32-byte buffer (31 bytes kept, `\n`, `\r` or NUL ends it) and parsed
//! with `sscanf("%d %d %d")`, which needs all three numbers. The audio starts after the line. The sample format is big-endian
//! signed PCM of the bit count (`ff_get_pcm_codec_id` with `be = 1`).

use crate::malformed::{Error, Malformed, Result};

/// The magic: `PVF1` and a newline (`pvf_probe`).
const MAGIC: &[u8; 5] = b"PVF1\n";
/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_MAX: u8 = 100;
/// The header line's buffer: `ff_get_line` keeps 31 bytes (`char buffer[32]`).
const LINE_KEEP: usize = 31;
/// The most channels the reader accepts (`FF_SANE_NB_CHANNELS`).
const SANE_CHANNELS: i64 = 512;

/// The PVF header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PvfHeader {
    /// The FFmpeg codec name: big-endian signed PCM, for example `pcm_s16be`.
    pub codec_name: &'static str,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Channel count (1 to 512).
    pub channels: u32,
    /// Bits per sample from the header line.
    pub bits_per_sample: u32,
    /// Block align: `bits * channels / 8`.
    pub block_align: u32,
    /// Offset of the first audio sample: after the header line.
    pub data_offset: u64,
}

/// The probe score of a file, as `pvf_probe` gives it: [`PROBE_MAX`] when the file starts with `PVF1\n`, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..5) == Some(&MAGIC[..]) {
        PROBE_MAX
    } else {
        0
    }
}

/// Parses the PVF header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the header line does not hold three numbers, the channel count is not 1 to 512, the sample rate is
/// not positive, the bit count is not positive or too large for the reader's `int` check, or the bit count has no PCM codec.
pub fn parse(data: &[u8]) -> Result<PvfHeader> {
    if data.get(..5) != Some(&MAGIC[..]) {
        return Err(Malformed::new(0, "not a PVF file").into());
    }
    let rest = data.get(5..).unwrap_or_default();
    let end = rest
        .iter()
        .position(|&b| b == b'\n' || b == b'\r' || b == 0)
        .unwrap_or(rest.len());
    let line = rest.get(..end.min(LINE_KEEP)).unwrap_or_default();
    // The line ends after its terminator; a `\r\n` pair is one terminator.
    let mut consumed = end.saturating_add(1);
    if rest.get(end) == Some(&b'\r') && rest.get(end + 1) == Some(&b'\n') {
        consumed += 1;
    }
    let data_offset = 5u64 + u64::try_from(consumed.min(rest.len())).unwrap_or(0);

    let numbers: Vec<i64> = line
        .split(|b| b.is_ascii_whitespace())
        .filter(|t| !t.is_empty())
        .take(3)
        .map(|t| {
            let digits = t
                .iter()
                .take_while(|b| b.is_ascii_digit() || **b == b'-' || **b == b'+')
                .count();
            std::str::from_utf8(t.get(..digits).unwrap_or_default())
                .ok()
                .and_then(|s| s.parse::<i64>().ok())
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| Error::from(Malformed::new(5, "invalid PVF header line")))?;
    let [channels, sample_rate, bits] = numbers.as_slice() else {
        return Err(Malformed::new(5, "PVF header line needs three numbers").into());
    };
    if !(1..=SANE_CHANNELS).contains(channels)
        || *sample_rate <= 0
        || *bits <= 0
        || *bits > i64::from(i32::MAX) / SANE_CHANNELS
    {
        return Err(Malformed::new(5, "invalid PVF channels, rate or bits").into());
    }
    let codec_name = match (bits + 7) / 8 {
        1 => "pcm_s8",
        2 => "pcm_s16be",
        3 => "pcm_s24be",
        4 => "pcm_s32be",
        8 => "pcm_s64be",
        _ => return Err(Error::Unsupported("PVF sample size without a PCM codec")),
    };
    let channels = u32::try_from(*channels).map_err(|_| Malformed::new(5, "invalid PVF channels"))?;
    let bits = u32::try_from(*bits).map_err(|_| Malformed::new(5, "invalid PVF bits"))?;
    Ok(PvfHeader {
        codec_name,
        sample_rate: u32::try_from(*sample_rate).map_err(|_| Malformed::new(5, "invalid PVF rate"))?,
        channels,
        bits_per_sample: bits,
        block_align: bits * channels / 8,
        data_offset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(line: &str) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
        out.extend_from_slice(&[0x12, 0x34, 0x56, 0x78]);
        out
    }

    #[test]
    fn mono_16_bit_is_big_endian_s16() {
        let bytes = file("1 8000 16");
        let parsed = parse(&bytes).unwrap();
        assert_eq!(
            (parsed.codec_name, parsed.sample_rate, parsed.channels),
            ("pcm_s16be", 8000, 1)
        );
        assert_eq!((parsed.bits_per_sample, parsed.block_align), (16, 2));
        assert_eq!(parsed.data_offset, (5 + "1 8000 16".len() + 1) as u64);
    }

    #[test]
    fn stereo_24_bit_and_8_bit() {
        let s24 = parse(&file("2 48000 24")).unwrap();
        assert_eq!((s24.codec_name, s24.block_align), ("pcm_s24be", 6));
        assert_eq!(parse(&file("1 8000 8")).unwrap().codec_name, "pcm_s8");
    }

    #[test]
    fn a_crlf_line_end_is_one_terminator() {
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(b"1 8000 16\r\n");
        assert_eq!(parse(&bytes).unwrap().data_offset, 16);
    }

    #[test]
    fn a_line_without_three_numbers_is_malformed() {
        assert!(matches!(parse(&file("1 8000")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file("x y z")), Err(Error::Malformed(_))));
    }

    #[test]
    fn bad_channels_rate_or_bits_are_malformed() {
        assert!(matches!(parse(&file("0 8000 16")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file("513 8000 16")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file("1 0 16")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file("1 8000 0")), Err(Error::Malformed(_))));
    }

    #[test]
    fn bits_without_a_pcm_codec_are_unsupported() {
        assert!(matches!(parse(&file("1 8000 12345")), Err(Error::Unsupported(_))));
    }

    #[test]
    fn the_probe_needs_the_magic() {
        assert_eq!(probe_score(&file("1 8000 16")), PROBE_MAX);
        assert_eq!(probe_score(b"PVF2\n"), 0);
        assert_eq!(probe_score(&[]), 0);
    }

    #[test]
    fn every_prefix_shorter_than_the_line_is_an_error_not_a_panic() {
        let bytes = file("1 8000 16");
        for len in 0..13 {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }
    }
}
