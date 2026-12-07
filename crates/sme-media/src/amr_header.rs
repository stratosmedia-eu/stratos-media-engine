// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 FFmpeg project
// Copyright (c) Stratos Contributors. Modified: ported AMR headers, probe rules and frame sizes, 2026-10-30.
// Derived from: ffmpeg/libavformat/amr.c @ 1041abdc962f

//! AMR-NB/WB storage headers and raw-probe frame-size rules.

use crate::malformed::Malformed;

const NB_HEADER: &[u8] = b"#!AMR\n";
const NB_MC_HEADER: &[u8] = b"#!AMR_MC1.0\n";
const WB_HEADER: &[u8] = b"#!AMR-WB\n";
const WB_MC_HEADER: &[u8] = b"#!AMR-WB_MC1.0\n";
const NB_SIZES: [u8; 16] = [13, 14, 16, 18, 20, 21, 27, 32, 6, 1, 1, 1, 1, 1, 1, 1];
const WB_SIZES: [u8; 16] = [18, 24, 33, 37, 41, 47, 51, 59, 61, 6, 1, 1, 1, 1, 1, 1];

/// AMR codec family selected from its storage header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmrBand {
    /// AMR narrowband at 8 kHz.
    Narrowband,
    /// AMR wideband at 16 kHz.
    Wideband,
}

/// Stream fields selected by FFmpeg's AMR storage-header reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmrHeader {
    /// AMR-NB or AMR-WB.
    pub band: AmrBand,
    /// Sample rate and PTS time-base denominator (8000 or 16000).
    pub sample_rate: u32,
    /// Channel count; simple headers are mono.
    pub channels: u32,
    /// First byte after the storage header and optional channel count.
    pub data_offset: usize,
}

/// `amr_probe` checks only the five-byte `#!AMR` signature.
pub fn probe(data: &[u8]) -> bool {
    data.get(..5) == Some(b"#!AMR")
}

/// Parse a standard or multichannel AMR storage header.
pub fn parse(data: &[u8]) -> Result<AmrHeader, Malformed> {
    let (band, channels, header_end) = if data.get(..WB_MC_HEADER.len()) == Some(WB_MC_HEADER) {
        (
            AmrBand::Wideband,
            channels(data, WB_MC_HEADER.len())?,
            WB_MC_HEADER.len() + 4,
        )
    } else if data.get(..NB_MC_HEADER.len()) == Some(NB_MC_HEADER) {
        (
            AmrBand::Narrowband,
            channels(data, NB_MC_HEADER.len())?,
            NB_MC_HEADER.len() + 4,
        )
    } else if data.get(..WB_HEADER.len()) == Some(WB_HEADER) {
        (AmrBand::Wideband, 1, WB_HEADER.len())
    } else if data.get(..NB_HEADER.len()) == Some(NB_HEADER) {
        (AmrBand::Narrowband, 1, NB_HEADER.len())
    } else {
        return Err(Malformed::new(0, "invalid or truncated AMR storage header"));
    };
    let data_offset = data.len().min(19).min(header_end);
    Ok(AmrHeader {
        band,
        sample_rate: if band == AmrBand::Wideband { 16_000 } else { 8_000 },
        channels,
        data_offset,
    })
}

/// Compressed frame size in bytes for a valid speech or SID frame type.
pub fn frame_size(band: AmrBand, frame_type: u8) -> Option<usize> {
    let sizes = match band {
        AmrBand::Narrowband => &NB_SIZES,
        AmrBand::Wideband => &WB_SIZES,
    };
    let limit = if band == AmrBand::Narrowband { 9 } else { 10 };
    if frame_type >= limit {
        return None;
    }
    sizes.get(usize::from(frame_type)).copied().map(usize::from)
}

/// `amrnb_probe` for headerless raw AMR-NB data.
pub fn probe_raw_nb(data: &[u8]) -> bool {
    probe_raw(data, AmrBand::Narrowband)
}

/// `amrwb_probe` for headerless raw AMR-WB data.
pub fn probe_raw_wb(data: &[u8]) -> bool {
    probe_raw(data, AmrBand::Wideband)
}

fn probe_raw(data: &[u8], band: AmrBand) -> bool {
    let (sizes, limit) = match band {
        AmrBand::Narrowband => (&NB_SIZES, 9),
        AmrBand::Wideband => (&WB_SIZES, 10),
    };
    let mut i = 0_usize;
    let mut valid = 0_usize;
    let mut invalid = 0_usize;
    while i < data.len() {
        let Some(first) = data.get(i).copied() else { break };
        let mode = usize::from((first >> 3) & 0x0f);
        if mode < limit && first & 0x04 == 0x04 && first & 0x03 == 0 {
            let Some(size) = sizes.get(mode).copied() else {
                return false;
            };
            let mut remaining = usize::from(size);
            while remaining > 0 {
                i = i.saturating_add(1);
                remaining -= 1;
                // AVProbeData supplies zero padding beyond buf_size; model that without indexing past the slice.
                if data.get(i).copied().unwrap_or(0) != first {
                    break;
                }
            }
            if remaining > 0 {
                valid += 1;
                i = i.saturating_add(remaining);
            }
        } else {
            valid = 0;
            invalid += 1;
            i = i.saturating_add(1);
        }
    }
    valid > 100 && valid >> 4 > invalid
}

fn channels(data: &[u8], offset: usize) -> Result<u32, Malformed> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| Malformed::new(0, "AMR channel count offset overflow"))?;
    let mut bytes = [0; 4];
    // FFmpeg zero-initializes its fixed header buffer before a short read.
    if let Some(count) = data.get(offset..end.min(data.len())) {
        let destination = bytes
            .get_mut(..count.len())
            .ok_or_else(|| Malformed::new(0, "invalid AMR channel count"))?;
        destination.copy_from_slice(count);
    }
    let count = u32::from_le_bytes(bytes);
    let error_offset = |position: usize| u64::try_from(position).unwrap_or(u64::MAX);
    if count == 0 || i32::try_from(count).is_err() {
        return Err(Malformed::new(error_offset(offset), "invalid AMR channel count"));
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_match_ffmpeg_storage_fields() {
        for (bytes, band, channels, rate, offset) in [
            (b"#!AMR\n".as_slice(), AmrBand::Narrowband, 1, 8_000, 6),
            (b"#!AMR-WB\n".as_slice(), AmrBand::Wideband, 1, 16_000, 9),
            (b"#!AMR_MC1.0\n\x02\0\0\0".as_slice(), AmrBand::Narrowband, 2, 8_000, 16),
            (
                b"#!AMR-WB_MC1.0\n\x03\0\0\0".as_slice(),
                AmrBand::Wideband,
                3,
                16_000,
                19,
            ),
        ] {
            assert!(probe(bytes));
            let header = parse(bytes).expect("valid AMR header");
            assert_eq!(
                (header.band, header.channels, header.sample_rate, header.data_offset),
                (band, channels, rate, offset)
            );
        }
    }

    #[test]
    fn frame_size_tables_match_every_upstream_mode() {
        let tables: [(AmrBand, &[u8], u8); 2] = [
            (AmrBand::Narrowband, &[13, 14, 16, 18, 20, 21, 27, 32, 6], 9),
            (AmrBand::Wideband, &[18, 24, 33, 37, 41, 47, 51, 59, 61, 6], 10),
        ];
        for (band, expected, invalid) in tables {
            for (mode, size) in expected.iter().copied().enumerate() {
                assert_eq!(
                    frame_size(band, u8::try_from(mode).expect("small mode")),
                    Some(usize::from(size))
                );
            }
            assert_eq!(frame_size(band, invalid), None);
        }
    }

    #[test]
    fn raw_probe_obeys_frame_threshold_and_toc_bits() {
        fn frames(band: AmrBand, mode: u8, count: usize) -> Vec<u8> {
            let size = frame_size(band, mode).expect("valid mode");
            let toc = (mode << 3) | 0x04;
            let mut data = vec![0; size * count];
            for frame in data.chunks_exact_mut(size) {
                frame[0] = toc;
            }
            data
        }
        assert!(!probe_raw_nb(&frames(AmrBand::Narrowband, 0, 100)));
        assert!(probe_raw_nb(&frames(AmrBand::Narrowband, 0, 101)));
        assert!(probe_raw_wb(&frames(AmrBand::Wideband, 9, 101)));
        let mut noisy = vec![0; 16];
        noisy.extend(frames(AmrBand::Narrowband, 0, 101));
        assert!(!probe_raw_nb(&noisy));
        let mut bad = frames(AmrBand::Narrowband, 0, 101);
        bad[0] |= 1;
        assert!(!probe_raw_nb(&bad));
    }

    #[test]
    fn malformed_headers_and_channel_counts_are_refused() {
        assert!(probe(b"#!AMR"));
        assert!(!probe(b"#!AM"));
        for bytes in [
            b"#!AMR".as_slice(),
            b"#!AMR\0",
            b"#!AMR_MC1.0\n\0\0\0\0",
            b"#!AMR-WB_MC1.0\n\xff\xff\xff\xff",
        ] {
            assert!(parse(bytes).is_err());
        }
        assert!(parse(b"#!AMR\n").is_ok());
        let short_multichannel = parse(b"#!AMR_MC1.0\n\x02").expect("FFmpeg accepts nonzero short count");
        assert_eq!((short_multichannel.channels, short_multichannel.data_offset), (2, 13));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = probe(&data);
            let _ = parse(&data);
            let _ = probe_raw_nb(&data);
            let _ = probe_raw_wb(&data);
        }
    }
}
