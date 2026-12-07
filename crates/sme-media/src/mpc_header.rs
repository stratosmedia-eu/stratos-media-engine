// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Konstantin Shishkov
// Copyright (c) Stratos Contributors. Modified: ported Musepack SV7 header fields, 2026-10-30.
// Derived from: ffmpeg/libavformat/mpc.c @ 1041abdc962f

//! Reads the Musepack SV7 stream header fields without parsing audio frames.

use crate::malformed::Malformed;

const HEADER_SIZE: usize = 24;
const FRAME_SIZE: u32 = 1152;
const FRAME_RECORD_SIZE: u64 = 16;
const SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 37_800, 32_000];

/// Header values selected by FFmpeg's Musepack demuxer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MpcHeader {
    /// Musepack stream version byte (`0x07` or `0x17`).
    pub version: u8,
    /// Number of 1152-sample frames; this is FFmpeg's stream `duration_ts`.
    pub frame_count: u32,
    /// FFmpeg's packet timestamp time base numerator (one Musepack frame).
    pub time_base_num: u32,
    /// FFmpeg's packet timestamp time base denominator (sample rate).
    pub time_base_den: u32,
    /// Samples represented by the declared frames.
    pub duration_samples: u64,
    /// Sample rate selected from the low two bits of extradata byte 2.
    pub sample_rate: u32,
    /// The complete 16-byte codec extradata read by FFmpeg.
    pub extradata: [u8; 16],
}

/// Check the four-byte signature accepted by `mpc_probe`.
pub fn probe(data: &[u8]) -> bool {
    let (Some(magic), Some(&version)) = (data.get(..3), data.get(3)) else {
        return false;
    };
    magic == b"MP+" && matches!(version, 0x07 | 0x17)
}

/// Parse the fixed Musepack SV7 header. Extra file data may follow the returned prefix.
pub fn parse(data: &[u8]) -> Result<MpcHeader, Malformed> {
    if data.len() < HEADER_SIZE {
        return Err(Malformed::new(
            u64::try_from(data.len()).unwrap_or(u64::MAX),
            "truncated Musepack SV7 header",
        ));
    }
    if !probe(data) {
        return Err(Malformed::new(0, "invalid Musepack signature or version"));
    }

    let count_bytes = data
        .get(4..8)
        .ok_or_else(|| Malformed::new(4, "truncated Musepack frame count"))?;
    let count_bytes =
        <[u8; 4]>::try_from(count_bytes).map_err(|_| Malformed::new(4, "invalid Musepack frame count"))?;
    let frame_count = u32::from_le_bytes(count_bytes);
    // MPCFrame has an i64 position and two i32 fields in FFmpeg's seek table.
    let frame_table_bytes = u64::from(frame_count)
        .checked_mul(FRAME_RECORD_SIZE)
        .ok_or_else(|| Malformed::new(4, "Musepack frame table size overflow"))?;
    if frame_table_bytes >= u64::from(u32::MAX) {
        return Err(Malformed::new(4, "Musepack frame table exceeds FFmpeg's limit"));
    }

    let mut extradata = [0; 16];
    let extradata_bytes = data
        .get(8..HEADER_SIZE)
        .ok_or_else(|| Malformed::new(8, "truncated Musepack codec extradata"))?;
    extradata.copy_from_slice(extradata_bytes);
    let sample_rate_index = extradata
        .get(2)
        .copied()
        .map(|rate| usize::from(rate & 3))
        .ok_or_else(|| Malformed::new(10, "missing Musepack sample rate"))?;
    let sample_rate = SAMPLE_RATES
        .get(sample_rate_index)
        .copied()
        .ok_or_else(|| Malformed::new(10, "invalid Musepack sample rate"))?;
    let version = data
        .get(3)
        .copied()
        .ok_or_else(|| Malformed::new(3, "missing Musepack version"))?;
    let duration_samples = u64::from(frame_count)
        .checked_mul(u64::from(FRAME_SIZE))
        .ok_or_else(|| Malformed::new(4, "Musepack duration overflow"))?;

    Ok(MpcHeader {
        version,
        frame_count,
        time_base_num: FRAME_SIZE,
        time_base_den: sample_rate,
        duration_samples,
        sample_rate,
        extradata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_headers_match_ffprobe_fields() {
        let cases: [(&[u8], u8, u32, u32); 4] = [
            (
                include_bytes!("../tests/fixtures/mpc/sv7_44100.mpc").as_slice(),
                0x07,
                10,
                44_100,
            ),
            (
                include_bytes!("../tests/fixtures/mpc/sv7_48000.mpc").as_slice(),
                0x07,
                1,
                48_000,
            ),
            (
                include_bytes!("../tests/fixtures/mpc/sv7_37800.mpc").as_slice(),
                0x07,
                5,
                37_800,
            ),
            (
                include_bytes!("../tests/fixtures/mpc/sv7_32000.mpc").as_slice(),
                0x17,
                25,
                32_000,
            ),
        ];
        for (bytes, version, frames, rate) in cases {
            assert!(parse(bytes).is_ok());
            let header = parse(bytes).expect("valid hand-built Musepack header");
            assert_eq!(header.version, version);
            assert_eq!(header.frame_count, frames);
            assert_eq!(header.sample_rate, rate);
            assert_eq!(header.time_base_num, 1152);
            assert_eq!(header.time_base_den, rate);
            assert_eq!(u64::from(header.frame_count), u64::from(frames));
            assert_eq!(header.duration_samples, u64::from(frames) * 1152);
        }
    }

    #[test]
    fn probe_requires_the_complete_signature_and_supported_version() {
        assert!(!probe(b"MP+"));
        assert!(probe(b"MP+\x07"));
        assert!(probe(b"MP+\x17"));
        assert!(!probe(b"MP+\x08"));
        assert!(!probe(b"MP-\x07"));
    }

    #[test]
    fn truncated_and_mutated_headers_return_without_panicking() {
        let bytes = include_bytes!("../tests/fixtures/mpc/sv7_44100.mpc");
        for end in 0..bytes.len() {
            assert!(parse(&bytes[..end]).is_err());
        }
        for index in 0..bytes.len() {
            let mut changed = bytes.to_vec();
            changed[index] ^= 0x80;
            let _ = parse(&changed);
        }
    }

    #[test]
    fn zero_frames_are_valid_but_excessive_frame_tables_are_refused() {
        let bytes = include_bytes!("../tests/fixtures/mpc/sv7_44100.mpc");
        let mut zero = bytes.to_vec();
        zero[4..8].fill(0);
        assert!(matches!(parse(&zero), Ok(header) if header.duration_samples == 0));

        let mut largest = bytes.to_vec();
        largest[4..8].copy_from_slice(&268_435_455_u32.to_le_bytes());
        assert!(parse(&largest).is_ok());
        largest[4..8].copy_from_slice(&268_435_456_u32.to_le_bytes());
        assert!(parse(&largest).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = parse(&data);
        }
    }
}
