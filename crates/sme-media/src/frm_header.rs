// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2010 Peter Ross <pross@xvid.org>
// Copyright (c) Stratos Contributors. Modified: ported the Megalux Frame (FRM) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/frmdec.c @ 1041abdc962f

//! The Megalux Frame (FRM) header: what `frm_read_probe`, `frm_read_header` and `frm_read_packet` (`libavformat/frmdec.c`)
//! make of an FRM file: one uncompressed picture. **Not wired** into `sme probe` yet.
//!
//! The probe needs more than eight bytes, `FRM` at 0, and non-zero 16-bit values at 4 and 6; its score is 25. The header is
//! eight bytes: the tag, a format byte at 3 (1 to 5 pick the picture format), and the width and height (16 bits each, little-
//! endian) at 4 and 6. The formats are RGB555 (2 bytes a pixel), RGB0 (4), RGB24 (3), BGR0 (4) and BGRA (4). The stream is
//! one `rawvideo` packet of the picture's size, with no padding between rows. A BGRA picture has its alpha bytes inverted by
//! the reader; that changes the samples, not the header.
//!
//! **Differences** from the reader:
//! - The packet is the picture size: the bytes that are in the file (fewer at the end). A file with no picture bytes has no
//!   packet; the reference's packet count for that case was not measured.
//! - A picture size that does not fit in 64 bits is refused (the reader's `av_image_get_buffer_size` would fail).

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 4`.
pub const PROBE_SCORE: u8 = 25;
/// The shortest input the probe accepts (`buf_size > 8`).
pub const MIN_PROBE_LEN: usize = 9;
/// The header size; the picture starts here.
pub const HEADER_LEN: u64 = 8;

/// The picture formats the format byte picks: index 0 is byte 1.
pub const FORMATS: [PictureFormat; 5] = [
    PictureFormat {
        name: "rgb555le",
        bytes_per_pixel: 2,
    },
    PictureFormat {
        name: "rgb0",
        bytes_per_pixel: 4,
    },
    PictureFormat {
        name: "rgb24",
        bytes_per_pixel: 3,
    },
    PictureFormat {
        name: "bgr0",
        bytes_per_pixel: 4,
    },
    PictureFormat {
        name: "bgra",
        bytes_per_pixel: 4,
    },
];

/// One picture format: its `ffprobe` name and its bytes per pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureFormat {
    /// The pixel format name.
    pub name: &'static str,
    /// Bytes per pixel, packed (no padding).
    pub bytes_per_pixel: u64,
}

/// The stream and its one packet as the reader makes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrmHeader {
    /// The pixel format.
    pub format: PictureFormat,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The picture size in bytes: width times height times bytes per pixel.
    pub picture_size: u64,
    /// The bytes of the picture that are in the file (the packet size; 0 when there are none).
    pub packet_size: u64,
    /// Where the picture starts: [`HEADER_LEN`].
    pub data_offset: u64,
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

fn le16(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(read_bytes::<2>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the input is longer than eight bytes, starts with `FRM`, and has non-zero 16-bit
/// values at 4 and 6; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < MIN_PROBE_LEN || read_bytes::<3>(data, 0) != *b"FRM" {
        return 0;
    }
    if le16(data, 4) != 0 && le16(data, 6) != 0 {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the FRM header and describes its one packet.
///
/// # Errors
///
/// [`Malformed`] when the format byte is not 1 to 5, or the picture size does not fit in 64 bits.
pub fn parse(data: &[u8]) -> Result<FrmHeader, Malformed> {
    let format_byte = usize::from(read_bytes::<1>(data, 3)[0]);
    let format = format_byte
        .checked_sub(1)
        .and_then(|index| FORMATS.get(index))
        .copied()
        .ok_or(Malformed::new(3, "FRM format byte not 1 to 5"))?;
    let width = u32::from(le16(data, 4));
    let height = u32::from(le16(data, 6));
    let picture_size = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(format.bytes_per_pixel))
        .ok_or(Malformed::new(4, "FRM picture size overflows"))?;
    let remaining = (data.len() as u64).saturating_sub(HEADER_LEN);
    Ok(FrmHeader {
        format,
        width,
        height,
        picture_size,
        packet_size: picture_size.min(remaining),
        data_offset: HEADER_LEN,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An FRM file with the given format byte, width, height and `body` bytes after the header.
    fn file(format: u8, width: u16, height: u16, body: usize) -> Vec<u8> {
        let mut out = vec![0u8; 8];
        out[0..3].copy_from_slice(b"FRM");
        out[3] = format;
        out[4..6].copy_from_slice(&width.to_le_bytes());
        out[6..8].copy_from_slice(&height.to_le_bytes());
        out.extend(std::iter::repeat_n(0x40u8, body));
        out
    }

    #[test]
    fn each_format_byte_picks_its_format_and_pixel_size() {
        let rgb555 = parse(&file(1, 16, 8, 16 * 8 * 2)).expect("rgb555");
        assert_eq!((rgb555.format.name, rgb555.picture_size), ("rgb555le", 16 * 8 * 2));
        let rgb24 = parse(&file(3, 10, 6, 10 * 6 * 3)).expect("rgb24");
        assert_eq!((rgb24.format.name, rgb24.picture_size), ("rgb24", 180));
        let bgra = parse(&file(5, 32, 16, 32 * 16 * 4)).expect("bgra");
        assert_eq!(bgra.format.name, "bgra");
    }

    #[test]
    fn the_packet_is_the_picture_or_what_is_in_the_file() {
        let whole = parse(&file(2, 8, 4, 8 * 4 * 4)).expect("header");
        assert_eq!((whole.packet_size, whole.data_offset), (128, 8));
        let short = parse(&file(3, 10, 6, 20)).expect("header");
        assert_eq!((short.picture_size, short.packet_size), (180, 20));
    }

    #[test]
    fn a_format_byte_outside_one_to_five_is_refused() {
        assert!(parse(&file(0, 16, 8, 0)).is_err(), "byte zero");
        assert!(parse(&file(6, 16, 8, 0)).is_err(), "byte six");
    }

    #[test]
    fn probe_needs_the_tag_more_than_eight_bytes_and_non_zero_sizes() {
        assert_eq!(probe_score(&file(3, 10, 6, 1)), PROBE_SCORE);
        assert_eq!(probe_score(&file(3, 10, 6, 0)), 0, "eight bytes is not more than eight");
        assert_eq!(probe_score(&file(3, 0, 6, 1)), 0, "zero width");
        let mut no_tag = file(3, 10, 6, 1);
        no_tag[0] = b'X';
        assert_eq!(probe_score(&no_tag), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
