// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2010 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported the Adobe Filmstrip header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/filmstripdec.c @ 1041abdc962f

//! The Adobe Filmstrip header: what `read_header` and `read_packet` (`libavformat/filmstripdec.c`) make of a Filmstrip
//! file: a run of RGBA frames with a trailer of 36 bytes at the end. **Not wired** into `sme probe` yet; the file has no probe
//! (the `.flm` extension only).
//!
//! The trailer is read from 36 bytes before the end: the tag `Rand` (big-endian) at 0, the frame count (32 bits) at 4, the
//! packing method (16 bits) at 8, which must be zero, the width and height (16 bits) at 12 and 14, the leading lines (16 bits)
//! at 16, and the time base denominator (16 bits) at 18. The stream is `rawvideo` in RGBA. A frame is `width * height * 4`
//! bytes, followed by `leading * width * 4` bytes that the reader skips. The time base is `1 / rate`, and a rate of zero gives
//! the default 1/90000 (measured).
//!
//! The packets are read from the start while the position is inside the file, so the trailer's bytes at the end form a short
//! last packet: the reference counts 4 packets for a three-frame file (measured).
//!
//! **Differences** from the reader:
//! - A file under 36 bytes is refused: the reader's seek to a negative position fails.
//! - A zero width is refused (the reference fails on it, measured); a zero height is refused the same way (not measured).
//! - A non-zero packing method is refused: the reference reports it as not implemented (measured).

use crate::malformed::Malformed;

/// The trailer size; it is read from this many bytes before the end.
pub const TRAILER_LEN: usize = 36;
/// The trailer's magic: `Rand` (big-endian).
pub const RAND: [u8; 4] = *b"Rand";
/// The time base denominator the reader uses when the file states zero: 90000.
pub const DEFAULT_TIME_BASE_DEN: u64 = 90_000;
/// Bytes per RGBA pixel.
pub const BYTES_PER_PIXEL: u64 = 4;

/// The stream and its packets as the reader makes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmstripHeader {
    /// Width in pixels (not zero).
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The frame count the trailer states.
    pub frames: u32,
    /// Leading lines skipped after each frame.
    pub leading: u32,
    /// Time base numerator: 1.
    pub time_base_num: u64,
    /// Time base denominator: the rate from the trailer, or 90000 for zero.
    pub time_base_den: u64,
    /// The packets: (offset, size), the last possibly short, up to the end of the file.
    pub packets: Vec<(u64, u64)>,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_rb32` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = data.get(at..) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn be16(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(read_bytes::<2>(data, at))
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// Parses the Filmstrip trailer and lists the packets.
///
/// # Errors
///
/// [`Malformed`] when the file is shorter than its trailer, the tag is not `Rand`, the packing method is not zero, or the
/// width is zero.
pub fn parse(data: &[u8]) -> Result<FilmstripHeader, Malformed> {
    if data.len() < TRAILER_LEN {
        return Err(Malformed::new(0, "Filmstrip file shorter than its trailer"));
    }
    let t = data.len() - TRAILER_LEN;
    if read_bytes::<4>(data, t) != RAND {
        return Err(Malformed::new(t as u64, "Filmstrip magic number not found"));
    }
    let frames = be32(data, t + 4);
    if be16(data, t + 8) != 0 {
        return Err(Malformed::new((t + 8) as u64, "Filmstrip packing method not zero"));
    }
    let width = u32::from(be16(data, t + 12));
    let height = u32::from(be16(data, t + 14));
    let leading = u32::from(be16(data, t + 16));
    let rate = u64::from(be16(data, t + 18));
    if width == 0 {
        return Err(Malformed::new((t + 12) as u64, "Filmstrip width is zero"));
    }
    if height == 0 {
        return Err(Malformed::new((t + 14) as u64, "Filmstrip height is zero"));
    }
    let frame_bytes = u64::from(width) * u64::from(height) * BYTES_PER_PIXEL;
    let skip = u64::from(width) * u64::from(leading) * BYTES_PER_PIXEL;
    let step = frame_bytes.saturating_add(skip);
    let len = data.len() as u64;
    let mut packets = Vec::new();
    let mut pos: u64 = 0;
    while pos < len {
        let size = frame_bytes.min(len - pos);
        packets.push((pos, size));
        pos = pos.saturating_add(step);
    }
    let (num, den) = if rate == 0 {
        (1, DEFAULT_TIME_BASE_DEN)
    } else {
        (1, rate)
    };
    Ok(FilmstripHeader {
        width,
        height,
        frames,
        leading,
        time_base_num: num,
        time_base_den: den,
        packets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Filmstrip file with the given frames of `frame_bytes` each, the trailer fields, and no leading skip.
    fn file(width: u16, height: u16, leading: u16, frames: u32, packing: u16, rate: u16, body: usize) -> Vec<u8> {
        let mut out = vec![0x2Du8; body];
        let mut trailer = vec![0u8; TRAILER_LEN];
        trailer[0..4].copy_from_slice(&RAND);
        trailer[4..8].copy_from_slice(&frames.to_be_bytes());
        trailer[8..10].copy_from_slice(&packing.to_be_bytes());
        trailer[12..14].copy_from_slice(&width.to_be_bytes());
        trailer[14..16].copy_from_slice(&height.to_be_bytes());
        trailer[16..18].copy_from_slice(&leading.to_be_bytes());
        trailer[18..20].copy_from_slice(&rate.to_be_bytes());
        out.extend_from_slice(&trailer);
        out
    }

    #[test]
    fn packets_are_frames_and_a_short_trailer_packet() {
        let header = parse(&file(16, 8, 0, 3, 0, 25, 3 * 16 * 8 * 4)).expect("header");
        assert_eq!((header.width, header.height, header.frames), (16, 8, 3));
        assert_eq!((header.time_base_num, header.time_base_den), (1, 25));
        assert_eq!(
            header.packets.len(),
            4,
            "three frames and the trailer read as a short packet"
        );
        assert_eq!(header.packets[3], (1536, 36));
    }

    #[test]
    fn leading_lines_are_skipped_between_frames() {
        let header = parse(&file(8, 4, 2, 2, 0, 25, 2 * 6 * 8 * 4)).expect("header");
        assert_eq!(header.packets.len(), 3);
        assert_eq!(header.packets[1].0, 192);
    }

    #[test]
    fn a_zero_rate_gives_the_default_time_base() {
        let header = parse(&file(16, 8, 0, 1, 0, 0, 16 * 8 * 4)).expect("header");
        assert_eq!((header.time_base_num, header.time_base_den), (1, 90_000));
    }

    #[test]
    fn refusals_follow_the_reader_and_the_reference() {
        assert!(parse(&file(16, 8, 0, 1, 1, 25, 0)).is_err(), "packing not zero");
        assert!(parse(&file(0, 8, 0, 1, 0, 25, 0)).is_err(), "width zero");
        assert!(parse(&file(16, 0, 0, 1, 0, 25, 0)).is_err(), "height zero");
        let mut no_tag = file(16, 8, 0, 1, 0, 25, 0);
        let at = no_tag.len() - TRAILER_LEN;
        no_tag[at] = b'X';
        assert!(parse(&no_tag).is_err(), "no Rand tag");
        assert!(parse(&[0u8; 35]).is_err(), "shorter than the trailer");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
