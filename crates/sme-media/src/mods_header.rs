// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015-2016 Florian Nouwt
// Copyright (c) 2017 Adib Surani
// Copyright (c) 2020 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the MobiClip MODS header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/mods.c @ 1041abdc962f

//! The MobiClip MODS header: what `mods_probe`, `mods_read_header` and `mods_read_packet` (`libavformat/mods.c`) make
//! of a MODS file, a `mobiclip` video stream. **Not wired** into `sme probe` yet.
//!
//! The probe needs the text `MODSN3\x0a\x00` at 0 and non-zero big-endian values at 8, 12 and 16; its score is 100. The
//! header is little-endian: the frame count at 8, the width at 12, the height at 16 and the frame rate numerator at 20. The
//! denominator is `0x1000000`, so the time base is `0x1000000 / rate`, and the frame rate is its inverse. The reader then
//! seeks to the offset found at `rl32(rl32(40) + 4)`; the frames are read from there. Each frame's size is the 32-bit word at
//! its start shifted right by 14, and the packet is that many bytes from the word.
//!
//! **Differences** from the reader:
//! - A zero frame rate is refused: the time base would be unusable (not measured against the reference).
//! - A zero width or height is refused: `ffprobe` 8.1.3 then shows the stream as 0 by 0 (measured).
//! - The frame list is not the reference's: after a zero-size word the reader's packet read repeats, and `ffprobe` counts
//!   34 packets for the three-frame test file where the port lists 1 (measured). The header fields are served; the packet
//!   list is not.
//! - The walk stops at a frame whose size is zero, which the reader would repeat without advancing; the port stops there
//!   rather than loop. The packets before it stand.
//! - The packets are listed as (offset, size) pairs; their bytes are not copied. A frame cut by the end of the file keeps
//!   the bytes that are there.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The tag at 0: `MODSN3\x0a\x00`.
pub const MAGIC: [u8; 8] = *b"MODSN3\x0a\x00";
/// The frame rate denominator the reader uses: `0x1000000`.
pub const RATE_DEN: u64 = 0x100_0000;
/// The packet size is the word shifted right by this many bits.
pub const SIZE_SHIFT: u32 = 14;

/// One frame packet: where its word starts and how many bytes it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModsPacket {
    /// The offset of the frame in the file.
    pub offset: u64,
    /// The frame's bytes that are in the file (its size, or less at the end).
    pub size: u64,
}

/// The header and the frames as the reader makes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModsHeader {
    /// The frame count.
    pub frames: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Time base numerator (`0x1000000` reduced with the rate).
    pub time_base_num: u64,
    /// Time base denominator (the rate, reduced).
    pub time_base_den: u64,
    /// The frame rate numerator.
    pub rate: u32,
    /// Where the frames table says the frames start.
    pub data_offset: u64,
    /// The frames, in order, up to the first zero-size frame or the end of the file.
    pub packets: Vec<ModsPacket>,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_rl32` returns at end of file.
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

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// A file offset as an index; one past any real buffer when it does not fit, so the read gives zeros.
fn at(offset: u64) -> usize {
    usize::try_from(offset).unwrap_or(usize::MAX)
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The probe score: [`PROBE_SCORE`] when the tag is at 0 and the big-endian values at 8, 12 and 16 are not zero; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<8>(data, 0) != MAGIC {
        return 0;
    }
    if be32(data, 8) == 0 || be32(data, 12) == 0 || be32(data, 16) == 0 {
        return 0;
    }
    PROBE_SCORE
}

/// Parses the MODS header and lists the frames.
///
/// # Errors
///
/// [`Malformed`] when the frame rate, the width or the height is zero (the reference shows a zero-sized stream then).
pub fn parse(data: &[u8]) -> Result<ModsHeader, Malformed> {
    let frames = le32(data, 8);
    let width = le32(data, 12);
    let height = le32(data, 16);
    let rate = le32(data, 20);
    if rate == 0 {
        return Err(Malformed::new(20, "MODS frame rate is zero"));
    }
    if width == 0 || height == 0 {
        return Err(Malformed::new(12, "MODS picture size has a zero"));
    }
    let g = gcd(RATE_DEN, u64::from(rate));
    let index = u64::from(le32(data, 40)).saturating_add(4);
    let data_offset = u64::from(le32(data, at(index)));
    let len = data.len() as u64;
    let mut packets = Vec::new();
    let mut pos = data_offset;
    while pos < len {
        let word = le32(data, at(pos));
        let size = u64::from(word >> SIZE_SHIFT);
        if size == 0 {
            break;
        }
        let left = len - pos;
        packets.push(ModsPacket {
            offset: pos,
            size: size.min(left),
        });
        pos = pos.saturating_add(size);
    }
    Ok(ModsHeader {
        frames,
        width,
        height,
        time_base_num: RATE_DEN / g,
        time_base_den: u64::from(rate) / g,
        rate,
        data_offset,
        packets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A MODS file with the given fields, an index at 0x40 pointing at a frame table, and `frames` (sizes) after it.
    fn file(rate: u32, frames: &[u32]) -> Vec<u8> {
        let mut out = vec![0u8; 0x80];
        out[0..8].copy_from_slice(&MAGIC);
        out[8..12].copy_from_slice(&3u32.to_le_bytes());
        out[12..16].copy_from_slice(&320u32.to_le_bytes());
        out[16..20].copy_from_slice(&240u32.to_le_bytes());
        out[20..24].copy_from_slice(&rate.to_le_bytes());
        out[40..44].copy_from_slice(&0x3Cu32.to_le_bytes());
        out[0x40..0x44].copy_from_slice(&0x80u32.to_le_bytes());
        for size in frames {
            let mut word = (size << SIZE_SHIFT).to_le_bytes().to_vec();
            word.extend(std::iter::repeat_n(0x33u8, (*size as usize).saturating_sub(4)));
            out.extend_from_slice(&word);
        }
        out
    }

    #[test]
    fn time_base_is_two_to_the_24_over_the_rate_reduced() {
        let header = parse(&file(15, &[0x100, 0x80])).expect("header");
        assert_eq!((header.time_base_num, header.time_base_den), (0x100_0000, 15));
        assert_eq!((header.frames, header.width, header.height), (3, 320, 240));
        let thirty = parse(&file(30, &[0x40])).expect("header");
        assert_eq!((thirty.time_base_num, thirty.time_base_den), (8_388_608, 15));
    }

    #[test]
    fn frames_are_listed_from_the_table_offset_until_a_zero_size() {
        let header = parse(&file(15, &[0x100, 0x80])).expect("header");
        assert_eq!(header.data_offset, 0x80);
        assert_eq!(
            header.packets,
            vec![
                ModsPacket {
                    offset: 0x80,
                    size: 0x100
                },
                ModsPacket {
                    offset: 0x180,
                    size: 0x80
                }
            ]
        );
    }

    #[test]
    fn a_zero_rate_is_refused_and_a_zero_word_ends_the_walk() {
        assert!(parse(&file(0, &[0x40])).is_err());
        let mut bytes = file(15, &[0x40]);
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(parse(&bytes).expect("header").packets.len(), 1);
    }

    #[test]
    fn probe_needs_the_tag_and_nonzero_fields() {
        assert_eq!(probe_score(&file(15, &[0x40])), PROBE_SCORE);
        let mut bad_tag = file(15, &[0x40]);
        bad_tag[6] = b'X';
        assert_eq!(probe_score(&bad_tag), 0);
        let mut zero_width = file(15, &[0x40]);
        zero_width[12..16].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(probe_score(&zero_width), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
