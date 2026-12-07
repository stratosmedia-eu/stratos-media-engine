// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (C) 2004 Gildas Bazin
// Copyright (C) 2004 Benjamin Zores
// Copyright (C) 2006 Benjamin Larsson
// Copyright (C) 2007 Konstantin Shishkov
// Copyright (C) 2016 foo86
// Copyright (c) Stratos Contributors. Modified: ported the DTS-HD chunk loop to Rust (S32), 2026-10-31.
// Derived from: ffmpeg/libavformat/dtshddec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dca.h @ 1041abdc962f

//! The DTS-HD container header (S32): what `dtshd_probe` and `dtshd_read_header` (`libavformat/dtshddec.c`) make of a
//! seekable file. **Not wired** into `sme probe` yet.
//!
//! The file is a list of chunks, each a 64-bit big-endian type and a 64-bit size. `AUPR-HDR` carries the sample rate, the
//! number of frames and samples per frame, the original sample count, the speaker mask and the initial padding;
//! `FILEINFO` is a text; `STRMDATA` holds the DTS stream. Every other chunk is skipped. The loop stops at the end of the
//! file; reads past the end give zeros and set the end flag, as the reader's I/O layer does, so a chunk cut short by the
//! end is read as far as the file goes and its remainder is zero.

use crate::malformed::{Error, Malformed, Result};

/// The chunk type of the first chunk; the probe's whole test (`DTSHDHDR`).
const DTSHDHDR: u64 = 0x4454_5348_4448_4452;
const AUPR_HDR: u64 = 0x4155_5052_2D48_4452;
const FILEINFO: u64 = 0x4649_4C45_494E_464F;
const STRMDATA: u64 = 0x5354_524D_4441_5441;
/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The largest chunk size the reader accepts (`1 << 61`).
const MAX_CHUNK: u64 = 1 << 61;
/// The shortest `AUPR-HDR` chunk.
const AUPR_MIN: u64 = 21;
/// The reader keeps a `FILEINFO` text only up to `INT_MAX` bytes (`chunk_size > INT_MAX` is skipped).
const MAX_FILEINFO: u64 = i32::MAX as u64;

/// What the reader makes of a DTS-HD file's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DtshdHeader {
    /// Sample rate in hertz from `AUPR-HDR` (0 when the chunk is missing).
    pub sample_rate: u32,
    /// Channel count from the speaker mask (`ff_dca_count_chs_for_mask`; 0 when `AUPR-HDR` is missing).
    pub channels: u32,
    /// Duration in samples: frames times samples per frame (`None` when `AUPR-HDR` is missing).
    pub duration: Option<i64>,
    /// The initial padding in samples (also the start time).
    pub initial_padding: u32,
    /// The trailing padding: `max(duration - original samples - initial padding, 0)`.
    pub trailing_padding: i64,
    /// First sample to discard at the end: original samples plus the initial padding.
    pub first_discard_sample: i64,
    /// The `fileinfo` tag: the text up to its first NUL byte, the last `FILEINFO` chunk's.
    pub fileinfo: Option<Vec<u8>>,
    /// Offset of the DTS stream (`STRMDATA`'s data).
    pub data_offset: u64,
    /// Offset just past the DTS stream, as the reader computes it (may lie beyond the file).
    pub data_end: u64,
}

/// The probe score: [`PROBE_SCORE`] when the first eight bytes are `DTSHDHDR`, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    match data.get(..8).and_then(|b| <[u8; 8]>::try_from(b).ok()) {
        Some(bytes) if u64::from_be_bytes(bytes) == DTSHDHDR => PROBE_SCORE,
        _ => 0,
    }
}

/// The reader's I/O: big-endian reads that give zero past the end and remember that they did.
struct Cursor<'a> {
    data: &'a [u8],
    pos: u64,
    eof: bool,
}

impl Cursor<'_> {
    fn byte(&mut self) -> u64 {
        let b = usize::try_from(self.pos).ok().and_then(|at| self.data.get(at));
        match b {
            Some(&b) => {
                self.pos += 1;
                u64::from(b)
            }
            None => {
                self.eof = true;
                0
            }
        }
    }

    fn be(&mut self, bytes: u32) -> u64 {
        (0..bytes).fold(0, |value, _| (value << 8) | self.byte())
    }

    /// `avio_skip`: moves the position, also past the end (the next read then sets the end flag).
    fn skip(&mut self, count: u64) {
        self.pos = self.pos.saturating_add(count);
    }
}

/// `ff_dca_count_chs_for_mask`.
fn count_channels(mask: u64) -> u32 {
    (((mask & 0xffff) | ((mask & 0xae66) << 16)) as u32).count_ones()
}

/// Parses the chunk list of a DTS-HD file (the bytes up to and including the `STRMDATA` chunk's header are enough, but
/// the loop reads on as the reader does when the data follows its header; give it the whole file for exact results).
///
/// # Errors
///
/// [`Error::Malformed`] for a chunk size below 4 or above 2^61, an `AUPR-HDR` shorter than 21 bytes or with sample rate 0,
/// a `STRMDATA` whose end overflows, and a file without `STRMDATA` (the reader's `AVERROR_EOF`).
pub fn parse(data: &[u8]) -> Result<DtshdHeader> {
    let mut io = Cursor {
        data,
        pos: 0,
        eof: false,
    };
    let mut out = DtshdHeader {
        sample_rate: 0,
        channels: 0,
        duration: None,
        initial_padding: 0,
        trailing_padding: 0,
        first_discard_sample: 0,
        fileinfo: None,
        data_offset: 0,
        data_end: 0,
    };
    loop {
        let at = io.pos;
        let chunk_type = io.be(8);
        let chunk_size = io.be(8);
        if io.eof {
            break;
        }
        if chunk_size < 4 {
            return Err(Malformed::new(at, "DTS-HD chunk size too small").into());
        }
        if chunk_size > MAX_CHUNK {
            return Err(Malformed::new(at, "DTS-HD chunk size too big").into());
        }
        match chunk_type {
            STRMDATA => {
                out.data_offset = io.pos;
                out.data_end = io.pos + chunk_size;
                io.skip(chunk_size);
            }
            AUPR_HDR => {
                if chunk_size < AUPR_MIN {
                    return Err(Malformed::new(at, "DTS-HD AUPR-HDR too short").into());
                }
                io.skip(3);
                out.sample_rate = io.be(3) as u32;
                if out.sample_rate == 0 {
                    return Err(Malformed::new(at, "DTS-HD sample rate zero").into());
                }
                let frames = io.be(4);
                let per_frame = io.be(2);
                let duration = (frames * per_frame) as i64;
                out.duration = Some(duration);
                let original = ((io.be(4) << 8) | io.be(1)) as i64;
                out.channels = count_channels(io.be(2));
                out.initial_padding = io.be(2) as u32;
                let padding = i64::from(out.initial_padding);
                out.trailing_padding = (duration - original - padding).max(0);
                out.first_discard_sample = original + padding;
                io.skip(chunk_size - AUPR_MIN);
            }
            FILEINFO if chunk_size <= MAX_FILEINFO => {
                let start = io.pos;
                let end = start.saturating_add(chunk_size);
                let text = usize::try_from(start)
                    .ok()
                    .zip(usize::try_from(end).ok())
                    .and_then(|(s, e)| data.get(s..e));
                match text {
                    Some(text) => {
                        io.pos = end;
                        // `value[chunk_size - 1] = 0`: the last byte ends the string, and so does an earlier NUL.
                        let cut = text.split_last().map_or(text, |(_, rest)| rest);
                        out.fileinfo = Some(cut.split(|&b| b == 0).next().unwrap_or(cut).to_vec());
                    }
                    // A short read is skipped over: the position moves past the end.
                    None => io.skip(chunk_size),
                }
            }
            _ => io.skip(chunk_size),
        }
    }
    if out.data_end == 0 {
        return Err(Error::from(Malformed::new(
            io.pos.min(data.len() as u64),
            "DTS-HD file without STRMDATA",
        )));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: u64, body: &[u8]) -> Vec<u8> {
        let mut out = kind.to_be_bytes().to_vec();
        out.extend_from_slice(&(body.len() as u64).to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    fn aupr(rate: u32, frames: u32, per_frame: u16, original: u64, mask: u16, padding: u16) -> Vec<u8> {
        let mut b = vec![0, 0, 0];
        b.extend_from_slice(&rate.to_be_bytes()[1..]);
        b.extend_from_slice(&frames.to_be_bytes());
        b.extend_from_slice(&per_frame.to_be_bytes());
        b.extend_from_slice(&original.to_be_bytes()[3..]);
        b.extend_from_slice(&mask.to_be_bytes());
        b.extend_from_slice(&padding.to_be_bytes());
        chunk(AUPR_HDR, &b)
    }

    fn file(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.concat()
    }

    #[test]
    fn full_header_is_read() {
        let bytes = file(&[
            chunk(DTSHDHDR, &[0; 8]),
            chunk(FILEINFO, b"made by hand\0xx"),
            aupr(48000, 10, 512, 4000, 0x0007, 100),
            chunk(STRMDATA, &[1, 2, 3, 4]),
        ]);
        let h = parse(&bytes).unwrap();
        assert_eq!((h.sample_rate, h.channels, h.duration), (48000, 5, Some(5120)));
        assert_eq!(
            (h.initial_padding, h.trailing_padding, h.first_discard_sample),
            (100, 1020, 4100)
        );
        assert_eq!(h.fileinfo.as_deref(), Some(&b"made by hand"[..]));
        assert_eq!(h.data_end, h.data_offset + 4);
        assert_eq!(probe_score(&bytes), PROBE_SCORE);
    }

    #[test]
    fn lfe_and_extension_bits_count_as_channels() {
        // 0x0007 = C, LR and LsRs: 1 + 2 + 2 channels (the mask bits 1 and 2 are pairs).
        assert_eq!(count_channels(0x0007), 5);
        assert_eq!(count_channels(0x0008), 1);
    }

    #[test]
    fn missing_strmdata_is_malformed() {
        assert!(matches!(parse(&chunk(DTSHDHDR, &[0; 8])), Err(Error::Malformed(_))));
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn chunk_sizes_are_checked() {
        assert!(parse(&chunk(DTSHDHDR, &[0; 3])).is_err());
        let mut big = DTSHDHDR.to_be_bytes().to_vec();
        big.extend_from_slice(&((1u64 << 61) + 1).to_be_bytes());
        assert!(parse(&big).is_err());
        assert!(parse(&chunk(AUPR_HDR, &[0; 20])).is_err());
        assert!(parse(&aupr(0, 1, 1, 1, 1, 1)).is_err());
    }

    #[test]
    fn strmdata_chunk_end_may_lie_beyond_the_file() {
        let mut bytes = STRMDATA.to_be_bytes().to_vec();
        bytes.extend_from_slice(&1000u64.to_be_bytes());
        bytes.extend_from_slice(&[0; 10]);
        let h = parse(&bytes).unwrap();
        assert_eq!((h.data_offset, h.data_end), (16, 1016));
    }

    #[test]
    fn a_truncated_aupr_header_reads_zeros() {
        let mut bytes = aupr(48000, 10, 512, 4000, 7, 100);
        bytes.truncate(16 + 12);
        // sample rate is read (bytes 3..6), the rest is zero; no STRMDATA follows
        assert!(parse(&bytes).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }

        #[test]
        fn a_header_prefix_of_a_good_file_never_panics(cut in 0usize..200) {
            let bytes = file(&[
                chunk(DTSHDHDR, &[0; 8]),
                chunk(FILEINFO, b"abc"),
                aupr(48000, 10, 512, 4000, 7, 100),
                chunk(STRMDATA, &[1, 2, 3, 4]),
            ]);
            let _ = parse(&bytes[..cut.min(bytes.len())]);
        }
    }
}
