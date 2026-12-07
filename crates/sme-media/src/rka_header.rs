// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2023 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the RKA (RK Audio) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/rka.c @ 1041abdc962f

//! The RKA (RK Audio) header: what `rka_probe` and `rka_read_header` (`libavformat/rka.c`) make of an RKA file,
//! including the frame index the reader builds from the size table. **Not wired** into `sme probe` yet.
//!
//! The probe needs `RKA7` at 0, a non-zero 32-bit value at 4 and at 8, a channel byte of 1 or 2 at 12, a bit depth of 8
//! or 16 at 13 and bit 1 of the byte at 15 set; its score is `AVPROBE_SCORE_EXTENSION + 30` (80). The reader keeps the
//! first 16 bytes as extradata: the sample count (32 bits, at 4), the sample rate (32 bits, at 8), the channel count
//! (byte 12, not zero), the bit depth (byte 13, at least 8). The 32-bit value at 16 is the offset of a table of 24-bit
//! frame sizes, read from there one frame at a time. Frames hold 131072 samples; a size of 0 ends the table, and the
//! last frame then runs to the table's offset. The duration is `8 * samples / (channels * bits)`.
//!
//! **Differences** from the reader:
//! - A sample rate above `i32::MAX` is refused: the reader keeps it in a C `int`, and the reference's `ffprobe` 8.1.3
//!   fails on it ("Invalid sample rate", measured on 0x7FFFFFFF (opens), 0x80000000 (fails) and 0xFFFF (opens)). A rate
//!   of zero is accepted, as the reader and the reference accept it.
//! - The APE tag the reader reads at the end of a seekable file (`ff_ape_parse_tag`, metadata only) is not ported.
//! - The reader's packet reading and seeking are not ported; the frame index is.
//! - Every read past the end of the input gives zero, as `avio_rl24` does at end of file, and the end-of-file flag is
//!   kept as the reader's `avio_feof` keeps it: a read past the end sets it, and the next index step stops.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_EXTENSION + 30`.
pub const PROBE_SCORE: u8 = 80;
/// The tag at 0: `RKA7`.
pub const MAGIC: [u8; 4] = *b"RKA7";
/// The extradata the reader keeps: the first 16 bytes.
pub const EXTRADATA_LEN: usize = 16;
/// Samples per frame (`c->frame_size`).
pub const FRAME_SAMPLES: u64 = 131_072;
/// Where the packets start: after the 20-byte header (`framepos`).
pub const FIRST_FRAME: u64 = 20;

/// One frame of the index: where it is, its first sample, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RkaFrame {
    /// The byte position of the frame.
    pub pos: u64,
    /// The first sample's timestamp: `(frame * 131072) / (channels * bytes per sample)`.
    pub timestamp: u64,
    /// The frame's size in bytes.
    pub size: u64,
}

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RkaHeader {
    /// Channels: 1 or 2 (the probe), not zero here.
    pub channels: u32,
    /// Sample rate in Hz, 0 to `i32::MAX`.
    pub sample_rate: u32,
    /// Bits per sample: at least 8.
    pub bits: u32,
    /// The duration in samples: `8 * samples / (channels * bits)`.
    pub duration: u64,
    /// The number of frames the sample count gives: `ceil(samples / 131072)`.
    pub total_frames: u64,
    /// The samples in the last frame: `samples % 131072`.
    pub last_frame_samples: u64,
    /// The frame index the reader builds.
    pub frames: Vec<RkaFrame>,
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

/// The probe score: [`PROBE_SCORE`] when the tag is [`MAGIC`], the values at 4 and 8 are not zero, the channel byte is 1
/// or 2, the bit depth is 8 or 16, and bit 1 of byte 15 is set; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let channels = read_bytes::<1>(data, 12)[0];
    let bits = read_bytes::<1>(data, 13)[0];
    let flags = read_bytes::<1>(data, 15)[0];
    let matches = read_bytes::<4>(data, 0) == MAGIC
        && le32(data, 4) != 0
        && le32(data, 8) != 0
        && (1..=2).contains(&channels)
        && (bits == 8 || bits == 16)
        && flags & 2 != 0;
    if matches { PROBE_SCORE } else { 0 }
}

/// Parses the RKA header and builds the frame index.
///
/// # Errors
///
/// [`Malformed`] when the channel count is zero, the bit depth is below 8, or the sample rate is above `i32::MAX`.
pub fn parse(data: &[u8]) -> Result<RkaHeader, Malformed> {
    let samples = u64::from(le32(data, 4));
    let sample_rate = le32(data, 8);
    if sample_rate > i32::MAX as u32 {
        return Err(Malformed::new(8, "RKA sample rate above i32::MAX"));
    }
    let channels = read_bytes::<1>(data, 12)[0];
    if channels == 0 {
        return Err(Malformed::new(12, "RKA channel count is zero"));
    }
    let bits = read_bytes::<1>(data, 13)[0];
    if bits < 8 {
        return Err(Malformed::new(13, "RKA bit depth below 8"));
    }
    let size_offset = u64::from(le32(data, 16));
    let total_frames = samples.div_ceil(FRAME_SAMPLES);
    let last_frame_samples = samples % FRAME_SAMPLES;
    let bytes_per_sample = u64::from(channels) * (u64::from(bits) >> 3);

    let mut frames = Vec::new();
    let mut framepos = FIRST_FRAME;
    let mut table = size_offset;
    let mut eof = false;
    for i in 0..total_frames {
        if eof {
            break;
        }
        let entry = read_bytes::<3>(data, table as usize);
        if table.saturating_add(3) > data.len() as u64 {
            eof = true;
        }
        table = table.saturating_add(3);
        let mut size = u64::from(u32::from_le_bytes([entry[0], entry[1], entry[2], 0]));
        let mut end = false;
        if size == 0 {
            end = true;
            if size_offset <= framepos {
                break;
            }
            size = size_offset - framepos;
        }
        frames.push(RkaFrame {
            pos: framepos,
            timestamp: (i * FRAME_SAMPLES) / bytes_per_sample,
            size,
        });
        framepos = framepos.saturating_add(size);
        if end {
            break;
        }
    }

    Ok(RkaHeader {
        channels: u32::from(channels),
        sample_rate,
        bits: u32::from(bits),
        duration: 8 * samples / (u64::from(channels) * u64::from(bits)),
        total_frames,
        last_frame_samples,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An RKA header with the given samples, rate, channels and bit depth, and an offset of `size_offset`.
    fn header(samples: u32, rate: u32, channels: u8, bits: u8, size_offset: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len.max(20)];
        out[0..4].copy_from_slice(&MAGIC);
        out[4..8].copy_from_slice(&samples.to_le_bytes());
        out[8..12].copy_from_slice(&rate.to_le_bytes());
        out[12] = channels;
        out[13] = bits;
        out[15] = 0x02;
        out[16..20].copy_from_slice(&size_offset.to_le_bytes());
        out
    }

    #[test]
    fn header_reads_the_fields_and_the_duration() {
        let parsed = parse(&header(262_144 + 1000, 44_100, 2, 16, 20, 20)).expect("header");
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.sample_rate, 44_100);
        assert_eq!(parsed.bits, 16);
        assert_eq!(parsed.duration, 8 * 263_144 / 32);
        assert_eq!(parsed.total_frames, 3);
        assert_eq!(parsed.last_frame_samples, 1000);
    }

    #[test]
    fn the_index_walks_the_size_table_and_stops_at_the_zero_entry() {
        let mut bytes = header(
            FRAME_SAMPLES as u32 * 2,
            44_100,
            2,
            16,
            20 + 0x100 * 2,
            20 + 0x100 * 2 + 9,
        );
        bytes[20 + 0x100 * 2..20 + 0x100 * 2 + 3].copy_from_slice(&[0x00, 0x01, 0x00]);
        let parsed = parse(&bytes).expect("header");
        assert_eq!(parsed.frames.len(), 2);
        assert_eq!(
            parsed.frames[0],
            RkaFrame {
                pos: 20,
                timestamp: 0,
                size: 0x100
            }
        );
        assert_eq!(parsed.frames[1].pos, 20 + 0x100);
        assert_eq!(parsed.frames[1].timestamp, FRAME_SAMPLES / 4);
    }

    #[test]
    fn channel_bit_and_rate_refusals_follow_the_reader_and_the_reference() {
        assert!(parse(&header(5000, 44_100, 0, 16, 20, 20)).is_err(), "channels zero");
        assert!(parse(&header(5000, 44_100, 2, 4, 20, 20)).is_err(), "bits four");
        assert!(parse(&header(5000, 0, 2, 16, 20, 20)).is_ok(), "rate zero is accepted");
        assert!(
            parse(&header(5000, 0x8000_0000, 2, 16, 20, 20)).is_err(),
            "rate above i32::MAX"
        );
    }

    #[test]
    fn probe_needs_the_magic_the_values_and_the_flag() {
        assert_eq!(probe_score(&header(5000, 44_100, 2, 16, 20, 20)), PROBE_SCORE);
        assert_eq!(
            probe_score(&header(5000, 0, 2, 16, 20, 20)),
            0,
            "rate zero: the probe refuses it"
        );
        let mut no_flag = header(5000, 44_100, 2, 16, 20, 20);
        no_flag[15] = 0;
        assert_eq!(probe_score(&no_flag), 0, "flag bit 1 clear");
    }

    #[test]
    fn a_header_shorter_than_its_fields_reads_zeros_and_is_refused_by_the_checks() {
        let bytes = header(5000, 44_100, 2, 16, 20, 20);
        assert!(parse(&bytes[..12]).is_err(), "channel byte missing");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
