// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. Modified: the length-prefixed split check ported to Rust, 2026-10-26.
// Derived from: ffmpeg/libavcodec/h2645_parse.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/h2645_parse.h @ 1041abdc962f

//! Whether a length-prefixed H.264/HEVC packet splits into NAL units the way FFmpeg's decoders split it
//! (`ff_h2645_packet_split` with `get_nalsize`), and how `ff_h2645_extract_rbsp` and `get_bit_length` extract a single
//! NAL unit and find its bit length (`h2645_parse.c:37-150`, `348-376`). A packet the decoder cannot split ("Error
//! splitting the input into NAL units") is not decoded, and ffprobe then prints none of the fields the decoder sets
//! (profile, pixel format, level, `has_b_frames`): the probe must not answer them from the configuration record (
//! `hostile/h264_aac_moov_twice.mp4`).

use std::borrow::Cow;

/// The longest parameter-set NAL the HEVC reader extracts, in bytes. Real SPS and VPS NAL units are 10 to 100 bytes;
/// FFmpeg keeps 4 KiB of one. The H.264 reader reads an `avcC` entry whole (at most 65,535 bytes).
pub const MAX_SPS_BYTES: usize = 4096;

/// `ff_h2645_packet_split`'s loop runs while at least this many bytes remain.
const MIN_REMAINING: usize = 4;

/// `ff_h2645_extract_rbsp` with `small_padding` (`h2645_parse.c:37-150`) for the NAL of `length` bytes at the start of
/// `src`: `(data, size, raw_size)`.
///
/// The first scan looks for `00 00 03` (an escape) or `00 00 01` (a start code) only. Without either the NAL is used
/// where it is, whole: a `00 00 02` or `00 00 00` in it does not end it. A start code ends it there, still without a
/// copy. After the first escape the bytes are copied without the escapes, and there `00 00 01` and `00 00 02` end the
/// NAL (`h2645_parse.c:109-123`).
pub(crate) fn extract_nal(src: &[u8], length: usize) -> (Cow<'_, [u8]>, usize, usize) {
    let length = length.min(src.len());
    let at = |i: usize| src.get(i).copied().unwrap_or(0);
    let first = (0..length.saturating_sub(2)).find(|&i| at(i) == 0 && at(i + 1) == 0 && matches!(at(i + 2), 1 | 3));
    let Some(first) = first else {
        return (Cow::Borrowed(src), length, length);
    };
    if at(first + 2) == 1 {
        return (Cow::Borrowed(src), first, first);
    }
    let mut dst = Vec::with_capacity(length);
    dst.extend_from_slice(src.get(..first).unwrap_or_default());
    let mut si = first;
    while si + 2 < length {
        if at(si + 2) > 3 {
            dst.push(at(si));
            dst.push(at(si + 1));
            si += 2;
        } else if at(si) == 0 && at(si + 1) == 0 && at(si + 2) != 0 {
            if at(si + 2) == 3 {
                dst.extend_from_slice(&[0, 0]);
                si += 3;
                continue;
            }
            // The next start code.
            let size = dst.len();
            return (Cow::Owned(dst), size, si);
        }
        dst.push(at(si));
        si += 1;
    }
    while si < length {
        dst.push(at(si));
        si += 1;
    }
    let size = dst.len();
    (Cow::Owned(dst), size, si)
}

/// `get_bit_length` (`h2645_parse.c:348-376`) with `min_size` (1 for H.264, 2 for HEVC): the bits of the first `size`
/// bytes of `data` without the trailing zero bytes (when skipped), the stop bit and the zeros after it; `min_size * 8`
/// for a NAL of at least `min_size` bytes whose bytes after the header are all zero, and 0 when fewer than `min_size`
/// bytes exist or all bytes are zero.
pub(crate) fn nal_size_bits(data: &[u8], size: usize, min_size: usize, skip_trailing_zeros: bool) -> usize {
    let raw_size = size.min(data.len());
    if raw_size < min_size {
        return 0;
    }
    let mut size = raw_size;
    while skip_trailing_zeros && size > 0 && data.get(size - 1) == Some(&0) {
        size -= 1;
    }
    if size == 0 {
        return 0;
    }
    if size <= min_size {
        return min_size * 8;
    }
    let last = data.get(size - 1).copied().unwrap_or(0);
    let padding = if last == 0 {
        0
    } else {
        last.trailing_zeros() as usize + 1
    };
    size * 8 - padding
}

/// The NAL length prefix size a configuration record states: `lengthSizeMinusOne` + 1 from byte 4 of an `avcC`
/// (`AVCDecoderConfigurationRecord`) or byte 21 of an `hvcC` (`HEVCDecoderConfigurationRecord`); `None` for a short
/// record.
pub fn length_size(hevc: bool, record: &[u8]) -> Option<usize> {
    let byte = record.get(if hevc { 21 } else { 4 })?;
    Some(usize::from(byte & 0x03) + 1)
}

/// True when every NAL length prefix of `packet` (`length_size` bytes, 1 to 4) is greater than zero and fits in what
/// follows it, read as the source's loop reads them; false for anything `get_nalsize` refuses.
pub fn splits(packet: &[u8], length_size: usize) -> bool {
    if !(1..=4).contains(&length_size) {
        return false;
    }
    let mut at = 0_usize;
    while packet.len().saturating_sub(at) >= MIN_REMAINING {
        let remaining = packet.len() - at;
        // `*buf_index >= buf_size - nal_length_size`: no room for a prefix and a byte after it.
        if remaining <= length_size {
            return false;
        }
        let Some(prefix) = packet.get(at..at + length_size) else {
            return false;
        };
        let size = prefix
            .iter()
            .fold(0_usize, |size, byte| (size << 8) | usize::from(*byte));
        let after = remaining - length_size;
        if size == 0 || size > after {
            return false;
        }
        at += length_size + size;
    }
    true
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::{extract_nal, length_size, nal_size_bits, splits};

    /// `ff_h2645_extract_rbsp` (`h2645_parse.c:37-150`): `(copied, size, raw_size)` of the NAL at the start of `src`.
    fn extracted(src: &[u8]) -> (Option<Vec<u8>>, usize, usize) {
        let (data, size, raw_size) = extract_nal(src, src.len());
        let copied = match data {
            Cow::Borrowed(_) => None,
            Cow::Owned(copy) => Some(copy),
        };
        (copied, size, raw_size)
    }

    #[test]
    fn extract_nal_leaves_a_nal_without_escape_or_start_code_where_it_is() {
        // `00 00 02` and `00 00 00` end nothing in FFmpeg's first scan (`measured.tsv`'s flips that ffprobe drops).
        assert_eq!(extracted(&[0x67, 0x42, 0, 0, 2, 0x40, 0, 0, 0, 0x80]), (None, 10, 10));
    }

    #[test]
    fn extract_nal_ends_a_nal_at_a_start_code_without_a_copy() {
        assert_eq!(extracted(&[0x67, 0x42, 0, 0, 1, 0x68, 0xCE]), (None, 2, 2));
    }

    #[test]
    fn extract_nal_removes_escapes_and_then_ends_at_00_00_02() {
        let src = [0x67, 0, 0, 2, 0x11, 0, 0, 3, 1, 0x22, 0, 0, 2, 0x33];
        // The `00 00 02` before the first escape stays; the one after it ends the NAL.
        assert_eq!(extracted(&src), (Some(vec![0x67, 0, 0, 2, 0x11, 0, 0, 1, 0x22]), 9, 10));
        let src = [0x67, 0, 0, 3, 0, 0, 3, 0x44, 0x55];
        assert_eq!(extracted(&src), (Some(vec![0x67, 0, 0, 0, 0, 0x44, 0x55]), 7, 9));
    }

    #[test]
    fn nal_size_bits_follow_get_bit_length() {
        assert_eq!(nal_size_bits(&[0x67, 0xAB, 0x80, 0x00], 4, 1, true), 16);
        assert_eq!(nal_size_bits(&[0x67, 0xAB, 0x80, 0x00], 4, 1, false), 32);
        assert_eq!(nal_size_bits(&[0x67, 0xAB, 0x60], 3, 1, true), 16 + 2);
        assert_eq!(nal_size_bits(&[0x67], 1, 1, true), 8, "a NAL of its header only");
        assert_eq!(nal_size_bits(&[0x42], 1, 2, true), 0, "short for a 2-byte HEVC header");
        assert_eq!(nal_size_bits(&[0x42, 0x01, 0x00], 3, 2, true), 16, "HEVC header only");
        assert_eq!(nal_size_bits(&[0x00, 0x00], 2, 1, true), 0);
    }

    #[test]
    fn whole_nal_units_split() {
        let packet = [0, 0, 0, 2, 0x65, 0x88, 0, 0, 0, 3, 0x41, 0x9a, 0x01];
        assert!(splits(&packet, 4));
        assert!(splits(&[0, 2, 0x65, 0x88], 2));
    }

    #[test]
    fn a_length_past_the_end_or_zero_does_not_split() {
        assert!(!splits(&[0, 0, 0, 9, 0x65, 0x88], 4));
        assert!(!splits(&[0, 0, 0, 0, 0x65, 0x88], 4));
        assert!(!splits(&[0, 0, 0, 2, 0x65, 0x88, 0, 0, 0, 7, 0x41], 4));
    }

    #[test]
    fn a_tail_shorter_than_four_bytes_is_left_alone_as_the_source_leaves_it() {
        assert!(splits(&[0, 0, 0, 1, 0x65, 0xff, 0xff, 0xff], 4));
        assert!(splits(&[], 4));
    }

    #[test]
    fn length_sizes_come_from_the_records() {
        assert_eq!(length_size(false, &[1, 0x64, 0, 0x0a, 0xff]), Some(4));
        let mut hvcc = [0_u8; 23];
        hvcc[21] = 0x0f;
        assert_eq!(length_size(true, &hvcc), Some(4));
        assert_eq!(length_size(true, &hvcc[..21]), None);
    }

    #[test]
    fn invalid_prefix_sizes_are_refused() {
        assert!(!splits(&[0, 1, 0x65, 0], 0));
        assert!(!splits(&[0, 1, 0x65, 0], 5));
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64), size in 0_usize..6) {
            let _ = splits(&bytes, size);
        }
    }
}
