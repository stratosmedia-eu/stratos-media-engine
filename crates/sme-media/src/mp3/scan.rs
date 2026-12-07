// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the MP3 format score of ffprobe, 2026-10-29.
// Derived from: ffmpeg/libavformat/mp3dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/format.c @ 1041abdc962f

//! How ffprobe scores a file as MP3 (`mp3_read_probe`, the ID3 skipping of `av_probe_input_format3` and the growing
//! window of `av_probe_input_buffer2`), so the `probe_score` it prints can be reproduced.

use crate::mpeg_audio_header::{MpegAudioHeader, parse};
use crate::source::ByteSource;

/// `MP3_MASK`: the header bits two frames of one stream share.
pub const MP3_MASK: u32 = 0xFFFE_0CCF;
/// `AVPROBE_SCORE_EXTENSION`.
const SCORE_EXTENSION: u32 = 50;
/// `AVPROBE_SCORE_RETRY`: a window scoring this or less is read again with a larger one.
const SCORE_RETRY: u32 = 25;
/// `PROBE_BUF_MIN`: the first window.
const WINDOW_MIN: usize = 2048;
/// ffprobe's default `-probesize`, the last window.
pub const DEFAULT_PROBESIZE: usize = 5_000_000;
/// The ID3v2 header size.
const ID3_HEADER: usize = 10;

fn be32(buf: &[u8], at: usize) -> Option<u32> {
    let raw: [u8; 4] = buf.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(raw))
}

/// The header at `at` when `avpriv_mpegaudio_decode_header` returns 0 for it: valid and not free format.
pub fn frame_header(buf: &[u8], at: usize) -> Option<(MpegAudioHeader, u32, usize)> {
    let word = be32(buf, at)?;
    let header = parse(buf.get(at..)?).ok()?;
    let size = usize::try_from(header.frame_size?).ok()?;
    Some((header, word, size))
}

/// `mp3_read_probe` over `buf`.
pub fn read_probe(buf: &[u8]) -> u32 {
    let end = buf.len().saturating_sub(4);
    let mut first_start = 0;
    while first_start < end && buf.get(first_start) == Some(&0) {
        first_start += 1;
    }
    let (mut max_frames, mut max_sizes, mut first_frames, mut whole_used) = (0usize, 0usize, 0usize, false);
    let mut start = first_start;
    while start < end {
        let (mut frames, mut sizes, mut at) = (0usize, 0usize, start);
        while at < end {
            let Some((_, word, size)) = frame_header(buf, at) else {
                break;
            };
            let available = size.min(end - at);
            let mut emulated = 0;
            for probe in at + 4..at + available {
                if be32(buf, probe).is_some_and(|next| next & MP3_MASK == word & MP3_MASK) {
                    emulated += 1;
                }
            }
            if emulated > 2 {
                break;
            }
            sizes += size;
            if available < size {
                frames += 1;
                break;
            }
            at += size;
            frames += 1;
        }
        max_frames = max_frames.max(frames);
        max_sizes = max_sizes.max(sizes);
        if start == first_start {
            first_frames = frames;
            whole_used = at == buf.len();
        }
        start = at + 1;
    }
    let size = buf.len();
    if first_frames >= 7 {
        SCORE_EXTENSION + 1
    } else if max_frames > 200 && size < 2 * max_sizes {
        SCORE_EXTENSION
    } else if max_frames >= 4 && size < 2 * max_sizes {
        SCORE_EXTENSION / 2
    } else if first_frames > 1 && whole_used {
        5
    } else if max_frames >= 1 && size < 10 * max_sizes {
        1
    } else {
        0
    }
}

/// The score `av_probe_input_format3` gives a window, `None` when it depends on the file name (an ID3v2 tag filling
/// the window) and so cannot be told from the bytes.
fn window_score(window: &[u8]) -> Option<u32> {
    let mut rest = window;
    let mut almost = false;
    while rest.len() > ID3_HEADER && id3_match(rest) {
        let id3_len = id3_tag_len(rest);
        if rest.len() > id3_len + 16 {
            almost |= rest.len() < 2 * id3_len + 16;
            rest = rest.get(id3_len..)?;
        } else {
            return None;
        }
    }
    let score = read_probe(rest);
    // With the file name's extension an ID3 tag over half the window lifts a lower score to 24.
    if almost && score < SCORE_EXTENSION / 2 {
        return None;
    }
    Some(score)
}

fn id3_match(buf: &[u8]) -> bool {
    let byte = |i: usize| buf.get(i).copied().unwrap_or(0xff);
    buf.get(..3) == Some(b"ID3".as_slice())
        && byte(3) != 0xff
        && byte(4) != 0xff
        && (6..10).all(|i| byte(i) & 0x80 == 0)
}

fn id3_tag_len(buf: &[u8]) -> usize {
    let size = buf
        .get(6..10)
        .map_or(0, |b| b.iter().fold(0usize, |v, &x| (v << 7) | usize::from(x & 0x7f)));
    ID3_HEADER
        + size
        + if buf.get(5).is_some_and(|f| f & 0x10 != 0) {
            ID3_HEADER
        } else {
            0
        }
}

/// What ffprobe's format detection says about the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Detected {
    /// `probe_score`.
    pub score: u32,
    /// The size of the window that settled it, in bytes.
    pub window: usize,
}

/// `av_probe_input_buffer2` with MP3 as the only candidate: reads growing windows from the start of `source` until one
/// scores above the retry threshold (or the last one, `probesize`, scores at all). `None` when no window does or the
/// score depends on the file name.
///
/// # Errors
///
/// As [`ByteSource::read_exact_at`].
pub fn detect(source: &mut dyn ByteSource) -> crate::malformed::Result<Option<Detected>> {
    let len = usize::try_from(source.len()).unwrap_or(usize::MAX);
    let mut window = WINDOW_MIN;
    let mut previous = 0usize;
    loop {
        let eof = previous >= len && previous != 0;
        let floor = if window < DEFAULT_PROBESIZE && !eof {
            SCORE_RETRY
        } else {
            0
        };
        let take = window.min(len);
        let mut data = vec![0u8; take];
        source.read_exact_at(0, &mut data)?;
        let Some(score) = window_score(&data) else {
            return Ok(None);
        };
        if score > floor {
            return Ok(Some(Detected { score, window }));
        }
        if eof || window >= DEFAULT_PROBESIZE {
            return Ok(None);
        }
        previous = window;
        window = (window << 1).min(DEFAULT_PROBESIZE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    #[test]
    fn small_files_score_as_the_reference_does() {
        for (bytes, score) in [
            (include_bytes!("../../tests/fixtures/mp3/mp3_stereo.mp3").as_slice(), 51),
            (
                include_bytes!("../../tests/fixtures/mp3/mp3_mono_22050.mp3").as_slice(),
                51,
            ),
            (
                include_bytes!("../../tests/fixtures/mp3/mp3_vbr_lame_stereo.mp3").as_slice(),
                51,
            ),
            (include_bytes!("../../tests/fixtures/audio_mp3.mp3").as_slice(), 25),
            (include_bytes!("../../tests/fixtures/id3v2_3.mp3").as_slice(), 25),
        ] {
            let found = detect(&mut SliceSource::new(bytes)).unwrap().unwrap();
            assert_eq!(found.score, score);
        }
    }

    #[test]
    fn noise_and_short_input_do_not_score() {
        assert_eq!(read_probe(&[]), 0);
        assert_eq!(read_probe(&[0xff, 0xfb, 0x90]), 0);
        assert!(detect(&mut SliceSource::new(&[7u8; 5000])).unwrap().is_none());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = read_probe(&bytes);
            let _ = detect(&mut SliceSource::new(&bytes));
        }
    }
}
