// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003-2008 The FFmpeg Project
// Copyright (c) Stratos Contributors. Modified: matroska_probe ported to Rust, 2026-10-26.
// Derived from: ffmpeg/libavformat/matroskadec.c @ 1041abdc962f

//! The score `matroska_probe` gives a file's first bytes: ffprobe's `probe_score` for Matroska and WebM.

/// `PROBE_BUF_MIN` (`libavformat/internal.h`): the first probe buffer. A score above `AVPROBE_SCORE_RETRY` ends probing
/// with it, so this is the buffer the score is computed on.
pub const PROBE_BYTES: usize = 2048;
/// `matroska_doctypes`.
const DOCTYPES: [&[u8]; 2] = [b"matroska", b"webm"];
/// `AVPROBE_SCORE_MAX`: the header holds a known DocType.
const SCORE_MAX: u32 = 100;
/// `AVPROBE_SCORE_EXTENSION`: an EBML header without a recognised DocType inside its stated length.
const SCORE_EXTENSION: u32 = 50;

/// `matroska_probe` on `head` (the file's first [`PROBE_BYTES`] bytes, or all of a shorter file); `None` where the
/// source returns 0 (no EBML header, a length over 8 bytes, or a header longer than the buffer: FFmpeg then probes a
/// larger buffer or another demuxer, which this does not follow).
pub fn score(head: &[u8]) -> Option<u32> {
    if head.get(..4)? != [0x1A, 0x45, 0xDF, 0xA3] {
        return None;
    }
    let first = *head.get(4)?;
    let mut size = 1_usize;
    let mut len_mask = 0x80_u8;
    while size <= 8 && first & len_mask == 0 {
        size += 1;
        len_mask >>= 1;
    }
    if size > 8 {
        return None;
    }
    let mut total = u64::from(first & (len_mask - 1));
    for n in 1..size {
        total = (total << 8) | u64::from(*head.get(4 + n)?);
    }
    let start = 4 + size;
    let total = if total + 1 == 1_u64 << (7 * size) {
        // Unknown-length header: the whole buffer is searched.
        head.len().checked_sub(start)?
    } else {
        let total = usize::try_from(total).ok()?;
        if head.len() < start.checked_add(total)? {
            return None;
        }
        total
    };
    let header = head.get(start..start.checked_add(total)?)?;
    let known = DOCTYPES
        .iter()
        .any(|doctype| header.windows(doctype.len()).any(|window| window == *doctype));
    Some(if known { SCORE_MAX } else { SCORE_EXTENSION })
}

#[cfg(test)]
mod tests {
    use super::score;

    const EBML: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];

    fn header(len_byte: u8, body: &[u8]) -> Vec<u8> {
        let mut bytes = EBML.to_vec();
        bytes.push(len_byte);
        bytes.extend_from_slice(body);
        bytes
    }

    #[test]
    fn a_doctype_inside_the_header_is_the_full_score() {
        let body = b"\x42\x82\x88matroska";
        assert_eq!(score(&header(0x80 | 11, body)), Some(100));
        assert_eq!(score(&header(0x80 | 7, b"\x42\x82\x84webm")), Some(100));
    }

    #[test]
    fn a_zero_length_header_is_the_extension_score() {
        // `hostile/h264_aac_ebml_len_zero.mkv`: the DocType follows the header the length says is empty.
        let file = include_bytes!("../../tests/fixtures/hostile/h264_aac_ebml_len_zero.mkv");
        assert_eq!(score(file), Some(50));
    }

    #[test]
    fn an_unknown_length_header_searches_the_buffer() {
        let mut bytes = header(0xFF, b"\x42\x82\x88matroska");
        bytes.resize(64, 0);
        assert_eq!(score(&bytes), Some(100));
    }

    #[test]
    fn what_the_source_refuses_has_no_score() {
        assert_eq!(score(b"RIFF"), None);
        assert_eq!(score(&header(0x00, &[0; 8])), None); // a length over 8 bytes
        assert_eq!(score(&header(0x80 | 40, b"\x42\x82")), None); // header longer than the buffer
        assert_eq!(score(&EBML), None);
    }

    #[test]
    fn the_fixtures_score_as_ffprobe_says() {
        let file = include_bytes!("../../tests/fixtures/h264_aac.mkv");
        assert_eq!(score(file.get(..2048).unwrap_or(file)), Some(100));
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = score(&bytes);
        }
    }
}
