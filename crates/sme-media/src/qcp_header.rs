// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Kenan Gillet
// Copyright (c) Stratos Contributors. Modified: ported the QCP probe and header to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/qcp.c @ 1041abdc962f

//! The QCP header: what `qcp_probe` and `qcp_read_header` (`libavformat/qcp.c`) make of a `.qcp` file, a RIFF file
//! with a `QLCMfmt ` chunk. Wired into `sme probe` by [`crate::qcp_probe`].
//!
//! The fixed part is 170 bytes: `RIFF`, the file size, `QLCMfmt ` and the chunk size, the major and minor version, a 16-byte
//! codec GUID (QCELP at 13k, EVRC, SMV or 4GV), the codec version and an 80-byte codec name, then the average bit rate, the
//! packet size, the block size (skipped), the sample rate (16-bit), the sample size (skipped), and the rate-map table: a
//! 32-bit count (at most 8 entries are read) and up to eight two-byte entries (size, then mode). Modes above 4 are not kept
//! (the reader warns and skips them). 36 - 2 * count reserved bytes follow, so the header is 170 bytes whatever the count.

use crate::malformed::{Malformed, Result};

/// `RIFF` and `QLCMfmt ` at the offsets the probe reads (`qcp_probe`).
const RIFF: [u8; 4] = *b"RIFF";
const QLCM_FMT: [u8; 8] = *b"QLCMfmt ";
/// The fixed header length in bytes (`qcp_read_header` reads to the end of the reserved bytes).
pub const HEADER_LEN: usize = 170;
/// The largest mode the rate map keeps (`QCP_MAX_MODE`, `qcp.c`).
const MAX_MODE: u8 = 4;
/// The most rate-map entries the reader reads (`FFMIN(nb_rates, 8)`).
const MAX_RATE_ENTRIES: u32 = 8;
/// Probe score of a file with `RIFF` and `QLCMfmt ` in place: `AVPROBE_SCORE_MAX`.
pub const PROBE_MAX: u8 = 100;

/// QCELP 13k GUID, first byte 0x41 or 0x42, then this 15-byte tail (`guid_qcelp_13k_part`).
const QCELP_13K_TAIL: [u8; 15] = [
    0x6d, 0x7f, 0x5e, 0x15, 0xb1, 0xd0, 0x11, 0xba, 0x91, 0x00, 0x80, 0x5f, 0xb4, 0xb9, 0x7e,
];
const GUID_EVRC: [u8; 16] = [
    0x8d, 0xd4, 0x89, 0xe6, 0x76, 0x90, 0xb5, 0x46, 0x91, 0xef, 0x73, 0x6a, 0x51, 0x00, 0xce, 0xb4,
];
const GUID_4GV: [u8; 16] = [
    0xca, 0x29, 0xfd, 0x3c, 0x53, 0xf6, 0xf5, 0x4e, 0x90, 0xe9, 0xf4, 0x23, 0x6d, 0x59, 0x9b, 0x61,
];
const GUID_SMV: [u8; 16] = [
    0x75, 0x2b, 0x7c, 0x8d, 0x97, 0xa7, 0x49, 0xed, 0x98, 0x5e, 0xd5, 0x3c, 0x8c, 0xc7, 0x5f, 0x84,
];

/// The QCP header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QcpHeader {
    /// The FFmpeg codec name: `qcelp`, `evrc`, `smv` or `4gv`.
    pub codec_name: &'static str,
    /// Average bit rate from the header.
    pub bit_rate: u16,
    /// Packet size from the header (the reader's `packet_size`).
    pub packet_size: u16,
    /// Sample rate from the header.
    pub sample_rate: u16,
    /// The rate map: the packet size for each mode 0 to 4, `None` where the table does not give one.
    pub rate_map: [Option<u8>; 5],
    /// Offset of the first packet: the header length.
    pub data_offset: u64,
}

/// The probe score of a file, as `qcp_probe` gives it: [`PROBE_MAX`] when the file starts with `RIFF` and has `QLCMfmt `
/// at offset 8, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..4) == Some(&RIFF[..]) && data.get(8..16) == Some(&QLCM_FMT[..]) {
        PROBE_MAX
    } else {
        0
    }
}

/// Parses the QCP header of a file.
///
/// # Errors
///
/// [`Malformed`](crate::malformed::Error::Malformed) when the file is shorter than the 170-byte header, it is not a `RIFF`
/// file with a `QLCMfmt ` chunk, or its codec GUID is none of the four the reader knows.
pub fn parse(data: &[u8]) -> Result<QcpHeader> {
    if probe_score(data) == 0 {
        return Err(Malformed::new(0, "not a QCP file").into());
    }
    let short = || Malformed::new(at(data.len()), "truncated QCP header");
    let guid: [u8; 16] = data
        .get(22..38)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(short)?;
    let codec_name = if (guid[0] == 0x41 || guid[0] == 0x42) && guid[1..] == QCELP_13K_TAIL {
        "qcelp"
    } else if guid == GUID_EVRC {
        "evrc"
    } else if guid == GUID_SMV {
        "smv"
    } else if guid == GUID_4GV {
        "4gv"
    } else {
        return Err(Malformed::new(22, "unknown QCP codec GUID").into());
    };
    if data.len() < HEADER_LEN {
        return Err(short().into());
    }
    let le16 = |at: usize| {
        data.get(at..)
            .and_then(|rest| rest.first_chunk::<2>())
            .map(|b| u16::from_le_bytes(*b))
    };
    let le32 = |at: usize| {
        data.get(at..)
            .and_then(|rest| rest.first_chunk::<4>())
            .map(|b| u32::from_le_bytes(*b))
    };
    let bit_rate = le16(120).ok_or_else(short)?;
    let packet_size = le16(122).ok_or_else(short)?;
    let sample_rate = le16(126).ok_or_else(short)?;
    let entries = le32(130).ok_or_else(short)?.min(MAX_RATE_ENTRIES);

    let mut rate_map = [None; 5];
    for i in 0..usize::try_from(entries).map_err(|_| short())? {
        let at = 134 + 2 * i;
        let (size, mode) = match (data.get(at), data.get(at + 1)) {
            (Some(&size), Some(&mode)) => (size, mode),
            _ => return Err(short().into()),
        };
        if let Some(slot) = rate_map.get_mut(usize::from(mode)).filter(|_| mode <= MAX_MODE) {
            // `rates_per_mode` is an int16 that takes an `int` read with `avio_r8`: 0 to 255, never negative.
            *slot = Some(size);
        }
    }
    Ok(QcpHeader {
        codec_name,
        bit_rate,
        packet_size,
        sample_rate,
        rate_map,
        data_offset: HEADER_LEN as u64,
    })
}

fn at(offset: usize) -> u64 {
    u64::try_from(offset).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::malformed::Error;

    /// A 170-byte QCP header with `guid` and `entries` rate-map pairs (size, mode).
    fn file(guid: [u8; 16], entries: &[(u8, u8)]) -> Vec<u8> {
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&QLCM_FMT);
        out.extend_from_slice(&[0; 6]); // chunk size, major and minor version
        out.extend_from_slice(&guid);
        out.resize(120, 0);
        out.extend_from_slice(&8800u16.to_le_bytes()); // bit rate
        out.extend_from_slice(&35u16.to_le_bytes()); // packet size
        out.extend_from_slice(&[0; 2]); // block size
        out.extend_from_slice(&8000u16.to_le_bytes()); // sample rate
        out.extend_from_slice(&[0; 2]); // sample size
        out.extend_from_slice(&u32::try_from(entries.len()).unwrap().to_le_bytes());
        for &(size, mode) in entries {
            out.extend_from_slice(&[size, mode]);
        }
        out.resize(HEADER_LEN, 0);
        out
    }

    fn guid_qcelp() -> [u8; 16] {
        let mut g = [0u8; 16];
        g[0] = 0x41;
        g[1..].copy_from_slice(&QCELP_13K_TAIL);
        g
    }

    #[test]
    fn qcelp_header_gives_codec_rate_and_rate_map() {
        let parsed = parse(&file(guid_qcelp(), &[(1, 1), (2, 2), (17, 4), (9, 7)])).unwrap();
        assert_eq!(parsed.codec_name, "qcelp");
        assert_eq!(
            (parsed.bit_rate, parsed.packet_size, parsed.sample_rate),
            (8800, 35, 8000)
        );
        assert_eq!(parsed.rate_map, [None, Some(1), Some(2), None, Some(17)]);
        assert_eq!(parsed.data_offset, 170);
    }

    #[test]
    fn each_known_guid_gives_its_codec() {
        assert_eq!(parse(&file(GUID_EVRC, &[])).unwrap().codec_name, "evrc");
        assert_eq!(parse(&file(GUID_SMV, &[])).unwrap().codec_name, "smv");
        assert_eq!(parse(&file(GUID_4GV, &[])).unwrap().codec_name, "4gv");
    }

    #[test]
    fn an_unknown_guid_is_malformed() {
        assert!(matches!(parse(&file([0; 16], &[])), Err(Error::Malformed(_))));
    }

    #[test]
    fn a_rate_size_above_127_is_kept_unsigned() {
        // The reader stores `avio_r8` in an int16: 0xFF is 255.
        let parsed = parse(&file(GUID_EVRC, &[(0xFF, 0)])).unwrap();
        assert_eq!(parsed.rate_map[0], Some(255));
    }

    #[test]
    fn the_probe_needs_riff_and_qlcm() {
        assert_eq!(probe_score(&file(GUID_EVRC, &[])), PROBE_MAX);
        assert_eq!(probe_score(b"RIFF\0\0\0\0WAVEfmt "), 0);
        assert_eq!(probe_score(&[]), 0);
    }

    #[test]
    fn every_prefix_shorter_than_the_header_is_an_error_not_a_panic() {
        let bytes = file(GUID_SMV, &[(1, 1)]);
        for len in 0..HEADER_LEN {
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
