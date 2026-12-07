// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2017 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Computerized Speech Lab NSP header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/nspdec.c @ 1041abdc962f

//! The Computerized Speech Lab NSP header: what `nsp_probe` and `nsp_read_header` (`libavformat/nspdec.c`) make of an
//! NSP file, which holds 16-bit little-endian PCM. **Not wired** into `sme probe` yet.
//!
//! The probe needs `FORM` (big-endian) at 0 and `DS16` at 4. The reader skips 12 bytes and then walks chunks: a big-endian
//! tag and a little-endian size, 8 bytes in all. `HEDR` (or `HDR8`, size at least 32) gives the rate: the 32-bit value
//! 20 bytes into its body, little-endian. `NOTE` is a comment (kept as the `Comment` tag, up to its NUL). `SDAB` makes
//! two channels; `SDA_` and `SD_A` one; `SD_2` to `SD_8` also one (with a warning). The walk stops at the first channel
//! chunk. The audio starts right after that chunk's 8-byte header, and the block align is `2 * channels`.
//!
//! **Differences** from the reader:
//! - A walk that finds no channel chunk, a rate of zero, or a rate of 2^31 or more is refused: the reference fails on
//!   each (measured: no channel chunk, and rate zero; a rate of 2^31 or more is a negative C int, not measured).
//! - A header chunk shorter than 32 bytes is refused, as the reader refuses it.
//! - Chunks other than these are not skipped: the reader reads the next header from the body bytes, and so does the port.
//! - The comment is truncated to 1023 bytes, the reader's buffer size.

use crate::malformed::Malformed;

/// The tag at 0 (big-endian): `FORM`.
pub const FORM: [u8; 4] = *b"FORM";
/// The tag at 4 (big-endian): `DS16`.
pub const DS16: [u8; 4] = *b"DS16";
/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// Where the chunk walk starts (`avio_skip(s->pb, 12)`).
pub const WALK_START: usize = 12;
/// The shortest header chunk body the reader accepts.
pub const HEADER_MIN: u32 = 32;
/// The comment's maximum length in bytes (the reader's `value[1024]` buffer, less one).
pub const COMMENT_MAX: usize = 1023;

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NspHeader {
    /// Channels: 1 or 2.
    pub channels: u32,
    /// Sample rate in Hz (1 to `i32::MAX`).
    pub sample_rate: u32,
    /// The comment (the `Comment` tag), if a `NOTE` chunk came before the channel chunk.
    pub comment: Option<Vec<u8>>,
    /// Where the audio starts: after the channel chunk's 8-byte header.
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

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when `FORM` is at 0 and `DS16` at 4; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) == FORM && read_bytes::<4>(data, 4) == DS16 {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the NSP header by walking its chunks as the reader does.
///
/// # Errors
///
/// [`Malformed`] when a header chunk is shorter than 32 bytes, the walk finds no channel chunk, the rate is zero, or the
/// rate is 2^31 or more.
pub fn parse(data: &[u8]) -> Result<NspHeader, Malformed> {
    let mut pos = WALK_START;
    let mut rate = 0u32;
    let mut comment: Option<Vec<u8>> = None;
    let mut channels = 0u32;
    let mut eof = false;
    while !eof {
        if pos + 8 > data.len() {
            eof = true;
        }
        let tag = read_bytes::<4>(data, pos);
        let size = le32(data, pos + 4);
        pos += 8;
        let body = pos;
        match &tag {
            b"HEDR" | b"HDR8" => {
                if size < HEADER_MIN {
                    return Err(Malformed::new(body as u64, "NSP header chunk shorter than 32 bytes"));
                }
                if body + 24 > data.len() {
                    eof = true;
                }
                rate = le32(data, body + 20);
                pos = body.saturating_add(size as usize);
            }
            b"NOTE" => {
                let window_end = body.saturating_add(size as usize).min(data.len());
                let window = data.get(body..window_end).unwrap_or(&[]);
                let (text, consumed) = match window.iter().position(|b| *b == 0) {
                    Some(nul) => (window.get(..nul).unwrap_or(&[]), nul + 1),
                    None => (window, window.len()),
                };
                let kept = text.get(..text.len().min(COMMENT_MAX)).unwrap_or(&[]);
                comment = Some(kept.to_vec());
                // avio_get_str reads at most `size` bytes, stopping after a NUL; the reader skips `size & 1` after it.
                let read = consumed.min(size as usize);
                pos = body + read + (size & 1) as usize;
            }
            b"SDAB" => {
                channels = 2;
            }
            b"SDA_" | b"SD_A" | b"SD_2" | b"SD_3" | b"SD_4" | b"SD_5" | b"SD_6" | b"SD_7" | b"SD_8" => {
                channels = 1;
            }
            _ => {}
        }
        if channels != 0 {
            break;
        }
    }
    if channels == 0 {
        return Err(Malformed::new(pos as u64, "NSP walk finds no channel chunk"));
    }
    if rate == 0 {
        return Err(Malformed::new(0, "NSP sample rate is zero"));
    }
    if rate > i32::MAX as u32 {
        return Err(Malformed::new(0, "NSP sample rate of 2^31 or more"));
    }
    Ok(NspHeader {
        channels,
        sample_rate: rate,
        comment,
        data_offset: pos as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `FORM`/`DS16` file with the given chunks after the 12-byte preamble.
    fn file(chunks: &[u8]) -> Vec<u8> {
        let mut out = b"FORM".to_vec();
        out.extend_from_slice(b"DS16");
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(chunks);
        out
    }

    /// A chunk with a big-endian tag, a little-endian size and the body.
    fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    /// A `HEDR` body of 32 bytes with the given rate 20 bytes in.
    fn hedr_body(rate: u32) -> Vec<u8> {
        let mut body = vec![0u8; 32];
        body[20..24].copy_from_slice(&rate.to_le_bytes());
        body
    }

    #[test]
    fn header_then_stereo_chunk_gives_the_rate_and_the_packet_start() {
        let mut chunks = chunk(b"HEDR", &hedr_body(22_050));
        chunks.extend_from_slice(&chunk(b"SDAB", &[]));
        let header = parse(&file(&chunks)).expect("header");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.data_offset, 12 + 8 + 32 + 8);
        assert!(header.comment.is_none());
    }

    #[test]
    fn a_note_before_the_header_is_kept_and_the_walk_continues_after_it() {
        let mut chunks = chunk(b"NOTE", b"hello\0");
        chunks.extend_from_slice(&chunk(b"HEDR", &hedr_body(44_100)));
        chunks.extend_from_slice(&chunk(b"SDAB", &[]));
        let header = parse(&file(&chunks)).expect("header");
        assert_eq!(header.comment.as_deref(), Some(&b"hello"[..]));
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.data_offset, 12 + 8 + 6 + 8 + 32 + 8);
    }

    #[test]
    fn mono_chunks_all_make_one_channel() {
        for tag in [b"SDA_", b"SD_A", b"SD_3"] {
            let mut chunks = chunk(b"HDR8", &hedr_body(8_000));
            chunks.extend_from_slice(&chunk(tag, &[]));
            assert_eq!(parse(&file(&chunks)).expect("header").channels, 1, "{tag:?}");
        }
    }

    #[test]
    fn refusals_follow_the_reader_and_the_reference() {
        let mut no_channels = chunk(b"HEDR", &hedr_body(22_050));
        assert!(parse(&file(&no_channels)).is_err(), "no channel chunk");
        no_channels.extend_from_slice(&chunk(b"SDA_", &[]));
        assert!(parse(&file(&no_channels)).is_ok());
        let zero_rate = [chunk(b"HEDR", &hedr_body(0)), chunk(b"SDA_", &[])].concat();
        assert!(parse(&file(&zero_rate)).is_err(), "rate zero");
        let big_rate = [chunk(b"HEDR", &hedr_body(0x8000_0000)), chunk(b"SDA_", &[])].concat();
        assert!(parse(&file(&big_rate)).is_err(), "rate of 2^31 or more");
        let short = [chunk(b"HEDR", &[0u8; 16]), chunk(b"SDA_", &[])].concat();
        assert!(parse(&file(&short)).is_err(), "header chunk shorter than 32");
    }

    #[test]
    fn a_cut_walk_is_refused() {
        let mut chunks = chunk(b"HEDR", &hedr_body(22_050));
        chunks.extend_from_slice(&chunk(b"SDAB", &[]));
        let bytes = file(&chunks);
        assert!(
            parse(&bytes[..bytes.len() - 8]).is_err(),
            "the SDAB chunk is gone: no channel chunk"
        );
        assert!(
            parse(&bytes[..bytes.len() - 6]).is_err(),
            "the SDAB tag is cut: no channel chunk"
        );
        assert!(
            parse(&bytes[..bytes.len() - 4]).is_ok(),
            "the whole SDAB tag: the size is not needed"
        );
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
