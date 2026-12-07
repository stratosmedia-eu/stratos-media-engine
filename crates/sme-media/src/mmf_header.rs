// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005 Vidar Madsen
// Copyright (c) Stratos Contributors. Modified: ported the Yamaha SMAF probe and header to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/mmf.c @ 1041abdc962f

//! The Yamaha SMAF (MMF) header: what `mmf_probe` and `mmf_read_header` (`libavformat/mmf.c`) make of a file. **Not
//! wired** into `sme probe` yet.
//!
//! The file starts with `MMMD` and the file size; then come chunks (a four-byte tag and a big-endian size): `CNTI` and `OPDA`
//! are skipped, then the `ATR` track chunk gives the parameters byte (channel bit 7, rate code in the low four bits); after
//! `Atsq` and `AspI` chunks comes the `Awa` chunk, whose body is the ADPCM data. The reader trusts the sizes and does not
//! read past the `ATR` body's six bytes.

use crate::malformed::{Error, Malformed, Result};

/// The rates of the rate code (`mmf_rates`, `mmf.c`).
const RATES: [u32; 5] = [4000, 8000, 11025, 22050, 44100];
/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_MAX: u8 = 100;

/// The SMAF header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmafHeader {
    /// Sample rate in hertz, from the rate code.
    pub sample_rate: u32,
    /// Channel count: 1, or 2 when the channel bit is set (the reference's stereo is experimental).
    pub channels: u32,
    /// The bit rate the demuxer sets: `sample_rate * 4` (4 bits per sample).
    pub bit_rate: u64,
    /// Offset of the first ADPCM byte (the body of the `Awa` chunk).
    pub data_offset: u64,
    /// End of the `Awa` data: its body start plus its size.
    pub data_end: u64,
}

/// The probe score of a file, as `mmf_probe` gives it: [`PROBE_MAX`] when the file starts with `MMMD` and has `CNTI` at 8.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..4) == Some(&b"MMMD"[..]) && data.get(8..12) == Some(&b"CNTI"[..]) {
        PROBE_MAX
    } else {
        0
    }
}

/// A chunk header: the tag and the big-endian size, at `at`.
fn chunk(data: &[u8], at: usize) -> Result<([u8; 4], u64)> {
    let short = || Error::from(Malformed::new(at as u64, "truncated SMAF chunk header"));
    let tag: [u8; 4] = data.get(at..at + 4).and_then(|b| b.try_into().ok()).ok_or_else(short)?;
    let size: [u8; 4] = data
        .get(at + 4..at + 8)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(short)?;
    Ok((tag, u64::from(u32::from_be_bytes(size))))
}

/// Parses the SMAF header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file does not start with `MMMD`, a chunk header is cut off, the rate code is not 0 to 4, a
/// chunk after the `ATR` track is neither `Atsq`, `AspI` nor `Awa`, or a chunk size runs past the end of the file.
/// [`Error::Unsupported`] for a MIDI-like `MTR` track or any other track chunk (the reader's `PATCHWELCOME`).
pub fn parse(data: &[u8]) -> Result<SmafHeader> {
    if data.get(..4) != Some(&b"MMMD"[..]) {
        return Err(Malformed::new(0, "not a Yamaha SMAF file").into());
    }
    // The chunks after the file size: skip `CNTI` and `OPDA`, stop at the track.
    let mut at = 8usize;
    let (mut tag, mut size) = chunk(data, at)?;
    while tag == *b"CNTI" || tag == *b"OPDA" {
        at = skip(at, size)?;
        (tag, size) = chunk(data, at)?;
    }
    if tag[..3] == *b"MTR" {
        return Err(Error::Unsupported("SMAF MIDI-like track"));
    }
    if tag[..3] != *b"ATR" {
        return Err(Error::Unsupported("SMAF chunk other than ATR"));
    }
    // The track body: format type, sequence type, parameters, wave base, time base d and g (six bytes).
    let body = at + 8;
    let params = *data
        .get(body + 2)
        .ok_or_else(|| Malformed::new(body as u64, "truncated SMAF track"))?;
    let rate = *RATES
        .get(usize::from(params & 0x0F))
        .ok_or_else(|| Malformed::new(body as u64 + 2, "invalid SMAF sample rate"))?;
    let channels = u32::from(params >> 7) + 1;
    let mut at = body
        .checked_add(6)
        .ok_or_else(|| Malformed::new(body as u64, "SMAF offset overflows"))?;

    let (mut tag, mut size) = chunk(data, at)?;
    while tag == *b"Atsq" || tag == *b"AspI" {
        at = skip(at, size)?;
        (tag, size) = chunk(data, at)?;
    }
    if tag[..3] != *b"Awa" {
        return Err(Malformed::new(at as u64, "unexpected SMAF chunk").into());
    }
    let data_offset = at as u64 + 8;
    let data_end = data_offset
        .checked_add(size)
        .ok_or_else(|| Malformed::new(at as u64, "SMAF data size does not fit"))?;
    Ok(SmafHeader {
        sample_rate: rate,
        channels,
        bit_rate: u64::from(rate) * 4,
        data_offset,
        data_end,
    })
}

/// The position after a chunk whose header is at `at` and whose body is `size` bytes.
fn skip(at: usize, size: u64) -> Result<usize> {
    let next = at
        .checked_add(8)
        .and_then(|v| u64::try_from(v).ok().and_then(|v| v.checked_add(size)))
        .ok_or_else(|| Malformed::new(at as u64, "SMAF chunk size overflows"))?;
    usize::try_from(next).map_err(|_| Malformed::new(at as u64, "SMAF chunk size overflows").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header with the given parameters byte and an `Awa` chunk of `data_len` bytes; the first chunk after the file size is
    /// `CNTI` (14 bytes), then `ATR` with its six-byte body, then `Awa`.
    fn file(params: u8, data_len: u32) -> Vec<u8> {
        let mut out = b"MMMD".to_vec();
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"CNTI");
        out.extend_from_slice(&5u32.to_be_bytes());
        out.extend_from_slice(&[0; 5]);
        out.extend_from_slice(b"ATR\0");
        out.extend_from_slice(&6u32.to_be_bytes());
        out.extend_from_slice(&[0, 0, params, 0, 2, 2]);
        out.extend_from_slice(b"Awa\0");
        out.extend_from_slice(&data_len.to_be_bytes());
        out.extend_from_slice(&vec![0x55; data_len as usize]);
        out
    }

    #[test]
    fn mono_8000_track_gives_rate_and_data_offset() {
        let header = parse(&file(0x11, 16)).unwrap();
        assert_eq!(
            (header.sample_rate, header.channels, header.bit_rate),
            (8000, 1, 32_000)
        );
        assert_eq!(header.data_offset, 8 + 13 + 14 + 8);
        assert_eq!(header.data_end, header.data_offset + 16);
    }

    #[test]
    fn each_rate_code_and_the_channel_bit() {
        for (code, rate) in RATES.iter().enumerate() {
            assert_eq!(parse(&file(0x10 | code as u8, 4)).unwrap().sample_rate, *rate);
        }
        assert_eq!(parse(&file(0x90, 4)).unwrap().channels, 2);
    }

    #[test]
    fn a_rate_code_above_four_is_malformed() {
        assert!(matches!(parse(&file(0x15, 4)), Err(Error::Malformed(_))));
    }

    #[test]
    fn a_midi_track_or_another_chunk_is_unsupported() {
        let mut midi = file(0x11, 4);
        midi[22..26].copy_from_slice(b"MTR\0");
        assert!(matches!(parse(&midi), Err(Error::Unsupported(_))));
    }

    #[test]
    fn the_probe_needs_mmmd_and_cnti() {
        assert_eq!(probe_score(&file(0x11, 4)), PROBE_MAX);
        assert_eq!(probe_score(b"RIFF"), 0);
        assert_eq!(probe_score(&[]), 0);
    }

    #[test]
    fn every_prefix_shorter_than_the_track_is_an_error_not_a_panic() {
        let bytes = file(0x11, 4);
        for len in 0..22 {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }
    }
}
