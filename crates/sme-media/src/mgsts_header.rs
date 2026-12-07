// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Metal Gear Solid: The Twin Snakes (MGSTS) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/mgsts.c @ 1041abdc962f

//! The Metal Gear Solid: The Twin Snakes (MGSTS) header: what `read_probe`, `read_header` and `read_packet`
//! (`libavformat/mgsts.c`) make of an MGSTS file. **Not wired** into `sme probe` yet, and **not served**: the reference's
//! `ffprobe` 8.1.3 fails on every MGSTS file the port could produce from the tags tried (MJPG, XVID and H264 all end in
//! "Invalid pixel format" from the rawvideo fallback; measured), so no answer is served from this header.
//!
//! The probe needs big-endian `0x0E` at 0, `0x50` at 4 and `0x34` at 12; its score is 100. The header is 72 bytes: the chunk
//! size at 4 (must be 80), the frame count (32 bits, big-endian) at 28, the frame rate as an IEEE float (32 bits, big-endian)
//! at 32, the width and height at 36 and 40, and the codec tag at 52. The reader converts the float to a rational with
//! `av_d2q`; this port converts only the values whose reduced rational fits in 32 bits, and refuses the others. The time base
//! is the denominator over the numerator. Packets start at 72: each chunk is a 16-byte header (the chunk size at 4, the
//! payload size at 12) and its payload; the chunk size must cover the payload and its header.
//!
//! **Differences** from the reader:
//! - A float rate whose reduced rational does not fit in 32 bits, or is zero, is refused: `av_d2q` approximates such a rate,
//!   and the port does not reproduce the approximation (not measured).
//! - The codec is not named: the reader takes it from FFmpeg's bitmap tag table, which the port does not carry.
//! - The packets are listed as (offset, payload size); a chunk whose size does not cover its payload ends the list, as
//!   the reader's error does.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The chunk size the reader requires at 4.
pub const CHUNK_SIZE: u32 = 80;
/// The header size; the packets start here.
pub const HEADER_LEN: usize = 72;
/// The chunk header size.
pub const CHUNK_HEADER: u64 = 16;

/// One packet: the chunk's offset and its payload size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MgstsPacket {
    /// The offset of the chunk in the file.
    pub offset: u64,
    /// The payload bytes that are in the file.
    pub size: u64,
}

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MgstsHeader {
    /// The frame count.
    pub frames: u32,
    /// Frame rate numerator (the rational from the float).
    pub frame_rate_num: u32,
    /// Frame rate denominator (the rational from the float, reduced).
    pub frame_rate_den: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The codec tag (a bitmap tag, not resolved to a codec here).
    pub codec_tag: u32,
    /// The packets, in file order.
    pub packets: Vec<MgstsPacket>,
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

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The probe score: [`PROBE_SCORE`] when the three big-endian values at 0, 4 and 12 are `0x0E`, `0x50` and `0x34`; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if be32(data, 0) == 0x0E && be32(data, 4) == 0x50 && be32(data, 12) == 0x34 {
        PROBE_SCORE
    } else {
        0
    }
}

/// Converts an IEEE single to a reduced rational, exactly, when it fits in 32 bits; `None` otherwise (including zero, NaN
/// and infinity).
pub fn exact_rational(bits: u32) -> Option<(u32, u32)> {
    let value = f32::from_bits(bits);
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    // value = mantissa * 2^exponent exactly; scale so the denominator is a power of two.
    let raw = bits & 0x007F_FFFF;
    let exp_field = (bits >> 23) & 0xFF;
    let (mantissa, exponent) = if exp_field == 0 {
        (u64::from(raw), -149i32)
    } else {
        (u64::from(raw | 0x0080_0000), i32::try_from(exp_field).ok()? - 150)
    };
    let (num, den) = if exponent >= 0 {
        (mantissa.checked_shl(u32::try_from(exponent).ok()?)?, 1u64)
    } else {
        (mantissa, 1u64.checked_shl(u32::try_from(-exponent).ok()?)?)
    };
    let g = gcd(num, den);
    let (num, den) = (num / g, den / g);
    let num = u32::try_from(num).ok()?;
    let den = u32::try_from(den).ok()?;
    if num == 0 || den == 0 { None } else { Some((num, den)) }
}

/// Parses the MGSTS header and lists the packets.
///
/// # Errors
///
/// [`Malformed`] when the chunk size is not 80, or the frame rate has no exact rational within 32 bits.
pub fn parse(data: &[u8]) -> Result<MgstsHeader, Malformed> {
    if be32(data, 4) != CHUNK_SIZE {
        return Err(Malformed::new(4, "MGSTS chunk size not 80"));
    }
    let frames = be32(data, 28);
    let (frame_rate_num, frame_rate_den) = exact_rational(be32(data, 32)).ok_or(Malformed::new(
        32,
        "MGSTS frame rate has no exact rational within 32 bits",
    ))?;
    let width = be32(data, 36);
    let height = be32(data, 40);
    let codec_tag = be32(data, 52);
    let len = data.len() as u64;
    let mut packets = Vec::new();
    let mut pos: u64 = HEADER_LEN as u64;
    while pos < len {
        let at = pos as usize;
        let chunk_size = u64::from(be32(data, at + 4));
        let payload = u64::from(be32(data, at + 12));
        if chunk_size < payload + CHUNK_HEADER {
            break;
        }
        let left = len.saturating_sub(pos + CHUNK_HEADER);
        packets.push(MgstsPacket {
            offset: pos,
            size: payload.min(left),
        });
        pos = pos.saturating_add(chunk_size);
    }
    Ok(MgstsHeader {
        frames,
        frame_rate_num,
        frame_rate_den,
        width,
        height,
        codec_tag,
        packets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MGSTS header with the given rate bits and chunk size, and `chunks` chunks of `payload` bytes each.
    fn file(rate_bits: u32, chunk_size: u32, chunks: usize, payload: u32) -> Vec<u8> {
        let mut out = vec![0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&0x0Eu32.to_be_bytes());
        out[4..8].copy_from_slice(&chunk_size.to_be_bytes());
        out[12..16].copy_from_slice(&0x34u32.to_be_bytes());
        out[28..32].copy_from_slice(&(chunks as u32).to_be_bytes());
        out[32..36].copy_from_slice(&rate_bits.to_be_bytes());
        out[36..40].copy_from_slice(&320u32.to_be_bytes());
        out[40..44].copy_from_slice(&240u32.to_be_bytes());
        out[52..56].copy_from_slice(b"MJPG");
        for _ in 0..chunks {
            let mut chunk = vec![0u8; 16];
            chunk[4..8].copy_from_slice(&(16 + payload).to_be_bytes());
            chunk[12..16].copy_from_slice(&payload.to_be_bytes());
            out.extend_from_slice(&chunk);
            out.extend(std::iter::repeat_n(0x5Au8, payload as usize));
        }
        out
    }

    #[test]
    fn exact_rates_reduce_and_inexact_ones_are_refused() {
        assert_eq!(exact_rational(25.0f32.to_bits()), Some((25, 1)));
        assert_eq!(exact_rational(15.0f32.to_bits()), Some((15, 1)));
        assert_eq!(exact_rational(0.5f32.to_bits()), Some((1, 2)));
        assert_eq!(exact_rational(0.0f32.to_bits()), None);
        let (n, d) = exact_rational(29.97f32.to_bits()).expect("a float is an exact dyadic rational");
        assert_eq!(f64::from(n) / f64::from(d), f64::from(29.97f32));
        assert_eq!(
            exact_rational(0.001f32.to_bits()),
            None,
            "its denominator passes 32 bits"
        );
    }

    #[test]
    fn header_reads_the_frame_rate_size_and_packets() {
        let header = parse(&file(25.0f32.to_bits(), 80, 3, 0x40)).expect("header");
        assert_eq!((header.frame_rate_num, header.frame_rate_den), (25, 1));
        assert_eq!((header.width, header.height, header.frames), (320, 240, 3));
        assert_eq!(header.codec_tag, u32::from_be_bytes(*b"MJPG"));
        assert_eq!(header.packets.len(), 3);
        assert_eq!(
            header.packets[1],
            MgstsPacket {
                offset: 72 + 16 + 0x40,
                size: 0x40
            }
        );
    }

    #[test]
    fn chunk_size_and_frame_rate_refusals_follow_the_reader() {
        assert!(
            parse(&file(25.0f32.to_bits(), 96, 1, 0x40)).is_err(),
            "chunk size not 80"
        );
        assert!(
            parse(&file(0.001f32.to_bits(), 80, 1, 0x40)).is_err(),
            "rate whose denominator passes 32 bits"
        );
    }

    #[test]
    fn a_chunk_too_small_for_its_payload_ends_the_list() {
        let mut bytes = file(25.0f32.to_bits(), 80, 1, 0x40);
        let at = HEADER_LEN + 12;
        bytes[at..at + 4].copy_from_slice(&0x80u32.to_be_bytes());
        assert!(parse(&bytes).expect("header").packets.is_empty());
    }

    #[test]
    fn probe_needs_the_three_values() {
        let bytes = file(25.0f32.to_bits(), 80, 1, 0x40);
        assert_eq!(probe_score(&bytes), PROBE_SCORE);
        let mut bad = bytes;
        bad[15] = 0x30;
        assert_eq!(probe_score(&bad), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
