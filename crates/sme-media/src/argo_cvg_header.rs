// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2021 Zane van Iperen (zane@zanevaniperen.com)
// Copyright (c) Stratos Contributors. Modified: ported the Argonaut CVG probe, header and known-file table to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/argo_cvg.c @ 1041abdc962f

//! The Argonaut CVG header: what `argo_cvg_probe`, `argo_cvg_read_checksum` and `argo_cvg_read_header`
//! (`libavformat/argo_cvg.c`) make of a `.CVG` file. **Not wired** into `sme probe` yet. The muxer is out of scope.
//!
//! A CVG file is PSX ADPCM in 16-byte blocks, wrapped in a 12-byte header of three little-endian words: the size (the file
//! size minus 8, so the size counts the trailing checksum), the loop flag and the reverb flag. The 32-bit checksum is the
//! last word of the file, at offset `size + 4`. The samples start at offset 12.
//!
//! The reader plays most files at 22050 Hz. A short list of known files (name, size, flags, checksum) is played at their own
//! rate; the name is matched without regard to case (`av_strcasecmp`). The probe cannot tell these files apart from the
//! header, so it needs the `.cvg` extension ([`probe_score`] takes it as an argument).
//!
//! Differences to the reader:
//! - A file shorter than 12 bytes, or without the checksum at `size + 4`, is malformed; the reader's `ffio_read_size` fails
//!   on both.
//! - The file name is given by the caller as its base name (`av_basename(s->url)` in the reader).
//! - The duration and frame count use the reader's 32-bit unsigned arithmetic (`wrapping_mul`).

use crate::malformed::{Error, Malformed, Result};

/// Size of the header in bytes (`ARGO_CVG_HEADER_SIZE`).
pub const HEADER_SIZE: usize = 12;
/// Block size of the ADPCM data (`ARGO_CVG_BLOCK_ALIGN`).
const BLOCK_ALIGN: u32 = 0x10;
/// Samples per block (`ARGO_CVG_SAMPLES_PER_BLOCK`).
const SAMPLES_PER_BLOCK: u32 = 28;
/// The sample rate of a file that is not on the known list (`par->sample_rate = 22050`).
const DEFAULT_SAMPLE_RATE: u32 = 22_050;
/// Bits per coded sample of PSX ADPCM (`par->bits_per_coded_sample = 4`).
const BITS_PER_CODED_SAMPLE: u32 = 4;
/// Probe score: `AVPROBE_SCORE_MAX / 4 + 1`.
pub const PROBE_SCORE: u8 = 26;

/// A file the reader plays at its own rate: name, the three header words, the checksum and the rate.
struct Override {
    name: &'static str,
    size: u32,
    loop_flag: u32,
    reverb: u32,
    checksum: u32,
    sample_rate: u32,
}

/// The known files (`OVERRIDE_FILES`, `argo_cvg.c`).
const OVERRIDES: [Override; 5] = [
    Override {
        name: "CRYS.CVG",
        size: 23_592,
        loop_flag: 0,
        reverb: 1,
        checksum: 2_495_499,
        sample_rate: 88_200,
    },
    Override {
        name: "REDCRY88.CVG",
        size: 38_280,
        loop_flag: 0,
        reverb: 1,
        checksum: 4_134_848,
        sample_rate: 88_200,
    },
    Override {
        name: "DANLOOP1.CVG",
        size: 54_744,
        loop_flag: 1,
        reverb: 0,
        checksum: 5_684_641,
        sample_rate: 37_800,
    },
    Override {
        name: "PICKUP88.CVG",
        size: 12_904,
        loop_flag: 0,
        reverb: 1,
        checksum: 1_348_091,
        sample_rate: 48_000,
    },
    Override {
        name: "SELECT1.CVG",
        size: 5_080,
        loop_flag: 0,
        reverb: 1,
        checksum: 549_987,
        sample_rate: 44_100,
    },
];

/// The CVG header of a file, as the reader's `argo_cvg_read_header` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArgoCvgHeader {
    /// The size word: the file size minus 8.
    pub size: u32,
    /// The loop flag (`loop` metadata). The reader does not check it in the header.
    pub loop_flag: u32,
    /// The reverb flag (`reverb` metadata). The reader does not check it in the header.
    pub reverb: u32,
    /// The checksum word from the end of the file (`checksum` metadata). The reader does not verify it.
    pub checksum: u32,
    /// Sample rate: 22050, or the known file's rate.
    pub sample_rate: u32,
    /// The FFmpeg codec name: always `adpcm_psx`.
    pub codec_name: &'static str,
    /// Channel count: always 1.
    pub channels: u32,
    /// Bits per coded sample: always 4.
    pub bits_per_coded_sample: u32,
    /// Block align: always 16.
    pub block_align: u32,
    /// Bit rate: sample rate times 4.
    pub bit_rate: u64,
    /// Number of 16-byte blocks: `(size - 8) / 16`.
    pub num_blocks: u32,
    /// Duration in samples: blocks times 28, in 32-bit unsigned arithmetic like the reader.
    pub duration_samples: u32,
    /// Offset of the first block: [`HEADER_SIZE`].
    pub data_offset: u64,
}

fn le32(data: &[u8], at: usize) -> u32 {
    match data.get(at..at + 4) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

/// The probe score of `argo_cvg_probe`: [`PROBE_SCORE`] when the name has the `.cvg` extension and the three header words
/// pass its checks (size at least 8, loop and reverb 0 or 1); else 0.
pub fn probe_score(data: &[u8], has_cvg_extension: bool) -> u8 {
    if !has_cvg_extension || data.len() < HEADER_SIZE {
        return 0;
    }
    let size = le32(data, 0);
    let loop_flag = le32(data, 4);
    let reverb = le32(data, 8);
    if size < 8 || loop_flag > 1 || reverb > 1 {
        return 0;
    }
    PROBE_SCORE
}

/// Parses the CVG header of a file. `file_name` is the base name of the file, used for the known-file table.
///
/// # Errors
///
/// [`Error::Malformed`] when the file is shorter than 12 bytes, the size word is below 8, or the file ends before the
/// checksum at `size + 4`.
pub fn parse(data: &[u8], file_name: &str) -> Result<ArgoCvgHeader> {
    if data.len() < HEADER_SIZE {
        return Err(Malformed::new(data.len() as u64, "CVG header cut by the end of the file").into());
    }
    let size = le32(data, 0);
    let loop_flag = le32(data, 4);
    let reverb = le32(data, 8);
    if size < 8 {
        return Err(Malformed::new(0, "CVG size below 8").into());
    }
    let checksum_at = u64::from(size) + 4;
    let checksum = usize::try_from(checksum_at)
        .ok()
        .and_then(|at| data.get(at..at.checked_add(4)?))
        .and_then(|word| match word {
            &[a, b, c, d] => Some(u32::from_le_bytes([a, b, c, d])),
            _ => None,
        })
        .ok_or_else(|| Error::from(Malformed::new(checksum_at, "CVG checksum cut by the end of the file")))?;

    let sample_rate = OVERRIDES
        .iter()
        .find(|o| {
            o.size == size
                && o.loop_flag == loop_flag
                && o.reverb == reverb
                && o.checksum == checksum
                && o.name.eq_ignore_ascii_case(file_name)
        })
        .map_or(DEFAULT_SAMPLE_RATE, |o| o.sample_rate);
    let num_blocks = (size - 8) / BLOCK_ALIGN;

    Ok(ArgoCvgHeader {
        size,
        loop_flag,
        reverb,
        checksum,
        sample_rate,
        codec_name: "adpcm_psx",
        channels: 1,
        bits_per_coded_sample: BITS_PER_CODED_SAMPLE,
        block_align: BLOCK_ALIGN,
        bit_rate: u64::from(sample_rate) * u64::from(BITS_PER_CODED_SAMPLE),
        num_blocks,
        duration_samples: num_blocks.wrapping_mul(SAMPLES_PER_BLOCK),
        data_offset: HEADER_SIZE as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A CVG file with the three header words, `blocks` 16-byte blocks and the checksum at the end.
    fn file(size: u32, loop_flag: u32, reverb: u32, checksum: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&loop_flag.to_le_bytes());
        out.extend_from_slice(&reverb.to_le_bytes());
        let blocks = size.saturating_sub(8) as usize;
        out.extend(std::iter::repeat_n(0u8, blocks));
        out.extend_from_slice(&checksum.to_le_bytes());
        out
    }

    #[test]
    fn generic_file_plays_at_22050_with_block_counts() {
        // ffprobe -f argo_cvg on a 328-byte file: sample_rate=22050 duration_ts=560 nb_frames=20 bit_rate=88200
        let header = parse(&file(328, 0, 1, 0x1234_5678), "music.cvg").unwrap();
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.num_blocks, 20);
        assert_eq!(header.duration_samples, 560);
        assert_eq!(header.bit_rate, 88_200);
        assert_eq!(header.checksum, 0x1234_5678);
        assert_eq!(header.codec_name, "adpcm_psx");
        assert_eq!(header.data_offset, 12);
    }

    #[test]
    fn known_file_plays_at_its_own_rate_only_with_all_fields_and_name() {
        // ffprobe on SELECT1.CVG (5088 bytes): sample_rate=44100 nb_frames=317 duration_ts=8876
        let known = file(5_080, 0, 1, 549_987);
        assert_eq!(parse(&known, "SELECT1.CVG").unwrap().sample_rate, 44_100);
        assert_eq!(parse(&known, "select1.cvg").unwrap().sample_rate, 44_100);
        // The reference plays a renamed copy at 22050 Hz.
        assert_eq!(parse(&known, "select1_lower.cvg").unwrap().sample_rate, 22_050);
        // The checksum must match too.
        assert_eq!(parse(&file(5_080, 0, 1, 1), "SELECT1.CVG").unwrap().sample_rate, 22_050);
    }

    #[test]
    fn loop_flag_is_kept_without_a_check_like_the_reader() {
        assert_eq!(parse(&file(328, 1, 1, 0), "x.cvg").unwrap().loop_flag, 1);
        assert_eq!(parse(&file(328, 7, 3, 0), "x.cvg").unwrap().loop_flag, 7);
    }

    #[test]
    fn size_below_8_and_missing_checksum_are_malformed() {
        assert!(matches!(parse(&file(7, 0, 0, 0), "x.cvg"), Err(Error::Malformed(_))));
        let mut short = file(328, 0, 1, 0);
        short.truncate(short.len() - 1);
        assert!(matches!(parse(&short, "x.cvg"), Err(Error::Malformed(_))));
        for end in 0..HEADER_SIZE {
            assert!(
                matches!(parse(&file(328, 0, 1, 0)[..end], "x.cvg"), Err(Error::Malformed(_))),
                "cut at {end}"
            );
        }
    }

    #[test]
    fn huge_size_word_is_malformed_without_allocating() {
        let mut huge = file(328, 0, 1, 0);
        huge[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(parse(&huge, "x.cvg"), Err(Error::Malformed(_))));
    }

    #[test]
    fn probe_needs_the_extension_and_plausible_words() {
        assert_eq!(probe_score(&file(328, 0, 1, 0), true), PROBE_SCORE);
        assert_eq!(probe_score(&file(328, 0, 1, 0), false), 0);
        assert_eq!(probe_score(&file(328, 2, 1, 0), true), 0);
        assert_eq!(probe_score(&file(328, 0, 5, 0), true), 0);
        assert_eq!(probe_score(&file(7, 0, 0, 0), true), 0);
        assert_eq!(probe_score(&[0; 11], true), 0);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&bytes, true);
            let _ = parse(&bytes, "x.cvg");
        }
    }
}
