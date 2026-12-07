// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2020 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the FWSE header reader to Rust, 2026-11-05.
// Derived from: ffmpeg/libavformat/fwse.c @ 1041abdc962f

//! The FWSE header: what `fwse_probe` and `fwse_read_header` (`libavformat/fwse.c`) make of a Capcom MT Framework
//! sound file. **Not wired** into `sme probe` yet.
//!
//! The header is 28 little-endian bytes: the tag `FWSE`, a version (2 or 3), a value not used, the start offset of the
//! audio, the channel count (1 or 2), the duration in samples and the sample rate. The audio is IMA MTF ADPCM with one
//! block align sample; the reader seeks to the start offset.
//!
//! **Differences** from the reader: every read past the end of the input gives zero, as `avio_r8` does at end of file, so
//! a cut header is refused by the same checks that refuse the zeros. The reader's seek to the start offset is a plain
//! position (a backward seek is possible when the offset is below 28); no error is possible for it here.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 4 * 3`.
pub const PROBE_SCORE: u8 = 75;
/// The magic at bytes 0 to 4: `FWSE`.
pub const MAGIC: [u8; 4] = *b"FWSE";

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FwseHeader {
    /// The version, 2 or 3.
    pub version: u32,
    /// Where the audio starts (the reader's `start_offset`).
    pub data_offset: u64,
    /// Channels, 1 or 2.
    pub channels: u32,
    /// The duration in samples as the header states it (`st->duration`, no check).
    pub duration: u32,
    /// Sample rate in Hz, 1 to `i32::MAX` (a C `int`, so a larger value is negative and refused).
    pub sample_rate: u32,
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

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the magic is `FWSE`, the value at 4 is 2 or 3 and the value at 16 is 1 or 2; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) != MAGIC {
        return 0;
    }
    let version = le32(data, 4);
    let channels = le32(data, 16);
    if (version == 2 || version == 3) && (channels == 1 || channels == 2) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the FWSE header.
///
/// # Errors
///
/// [`Malformed`] when the version is not 2 or 3, the channel count is not 1 or 2, or the sample rate is zero or above
/// `i32::MAX`. A file cut inside the header gives zeros for the cut fields and is refused by the same checks.
pub fn parse(data: &[u8]) -> Result<FwseHeader, Malformed> {
    let version = le32(data, 4);
    if version != 2 && version != 3 {
        return Err(Malformed::new(4, "FWSE version other than 2 or 3"));
    }
    let start_offset = le32(data, 12);
    let channels = le32(data, 16);
    if channels != 1 && channels != 2 {
        return Err(Malformed::new(16, "FWSE channel count other than 1 or 2"));
    }
    let duration = le32(data, 20);
    let sample_rate = le32(data, 24);
    // The reader keeps the rate in a C `int`: a value above `i32::MAX` is negative and refused by `<= 0`.
    if sample_rate == 0 || i32::try_from(sample_rate).is_err() {
        return Err(Malformed::new(24, "FWSE sample rate out of range"));
    }
    Ok(FwseHeader {
        version,
        data_offset: u64::from(start_offset),
        channels,
        duration,
        sample_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 28-byte header with the given fields, then `audio` bytes after the start offset.
    fn file(version: u32, start: u32, channels: u32, duration: u32, rate: u32, audio: &[u8]) -> Vec<u8> {
        let mut out = b"FWSE".to_vec();
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&duration.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.resize(usize::try_from(start).unwrap_or(0), 0);
        out.extend_from_slice(audio);
        out
    }

    #[test]
    fn header_reads_every_field() {
        let bytes = file(3, 32, 2, 12_345, 22_050, &[1; 8]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.version, 3);
        assert_eq!(header.data_offset, 32);
        assert_eq!(header.channels, 2);
        assert_eq!(header.duration, 12_345);
        assert_eq!(header.sample_rate, 22_050);
    }

    #[test]
    fn probe_needs_the_magic_version_and_channels() {
        assert_eq!(probe_score(&file(2, 28, 1, 0, 8_000, &[])), PROBE_SCORE);
        assert_eq!(probe_score(&file(4, 28, 1, 0, 8_000, &[])), 0);
        assert_eq!(probe_score(&file(2, 28, 3, 0, 8_000, &[])), 0);
        let mut no_magic = file(2, 28, 1, 0, 8_000, &[]);
        no_magic[0] = b'X';
        assert_eq!(probe_score(&no_magic), 0);
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&file(4, 28, 1, 0, 8_000, &[])).is_err(), "version 4");
        assert!(parse(&file(2, 28, 0, 0, 8_000, &[])).is_err(), "no channels");
        assert!(parse(&file(2, 28, 2, 0, 0, &[])).is_err(), "rate zero");
        assert!(
            parse(&file(2, 28, 2, 0, 0x8000_0000, &[])).is_err(),
            "rate above i32::MAX"
        );
        assert!(parse(&file(2, 28, 2, 0, 0x7fff_ffff, &[])).is_ok(), "rate i32::MAX");
        assert!(
            parse(&file(2, 28, 1, 0, 8_000, &[])[..20]).is_err(),
            "cut before the rate"
        );
    }

    #[test]
    fn duration_is_the_header_value_even_when_it_is_large() {
        let header = parse(&file(2, 28, 1, u32::MAX, 8_000, &[])).expect("header");
        assert_eq!(header.duration, u32::MAX);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
