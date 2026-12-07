// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2023 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the raw OSQ header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/osq.c @ 1041abdc962f

//! The raw OSQ header: what `osq_probe` and `osq_read_header` (`libavformat/osq.c`) make of an OSQ file. **Not
//! wired** into `sme probe` yet.
//!
//! The file starts with a 48-byte block tagged `OSQ ` (its size, 48, follows the tag). The reader keeps those 48 bytes
//! as the codec's extradata: the sample rate is at extradata byte 4, the channel count is extradata byte 3 and the
//! duration is at extradata byte 16. After it comes a RIFF header (`RIFF`, eight bytes, `WAVE`, a `fmt ` chunk) and
//! chunks until a `data` chunk; the audio starts after the `data` chunk's size.
//!
//! **Differences** from the reader:
//! - The reader's end-of-file check (`avio_feof`) inside the chunk walk is a flag set by any read past the end of the
//!   input. This port keeps the same flag: a read past the end sets it, a skip does not clear it (a skip cannot move the
//!   position back, so the flag stays set as the reader's does).
//! - Every read past the end gives zero, as `avio_rl32` does at end of file.
//! - The reader's `avpriv_request_sample` and `AVERROR_INVALIDDATA` refusals are all [`Malformed`] here.

use crate::malformed::Malformed;

/// The tag at bytes 0 to 4: `OSQ ` (the reader compares it as `MKTAG`, little-endian).
pub const TAG_OSQ: u32 = u32::from_le_bytes(*b"OSQ ");
/// The size the header block declares: 48.
pub const EXTRADATA_SIZE: usize = 48;
/// The codec name.
pub const CODEC_NAME: &str = "osq";
/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;

const TAG_RIFF: u32 = u32::from_le_bytes(*b"RIFF");
const TAG_FMT: u32 = u32::from_le_bytes(*b"fmt ");
const TAG_DATA: u32 = u32::from_le_bytes(*b"data");
/// Where the header block's payload starts (after the tag and the size).
const EXTRADATA_AT: u64 = 8;
/// Where the RIFF tag is: right after the 48 bytes.
const RIFF_AT: u64 = EXTRADATA_AT + EXTRADATA_SIZE as u64;

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsqHeader {
    /// Channels, 1 to 255 (one byte of extradata, zero refused).
    pub channels: u32,
    /// Sample rate in Hz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// The duration in samples as the extradata states it (`st->duration`, no check).
    pub duration: u32,
    /// Where the audio starts: the position after the `data` chunk's size.
    pub data_offset: u64,
    /// The 48 bytes of the header block, kept as the codec's extradata.
    pub extradata: [u8; EXTRADATA_SIZE],
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_r8` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: u64) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = usize::try_from(at).ok().and_then(|at| data.get(at..)) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn le16(data: &[u8], at: u64) -> u16 {
    u16::from_le_bytes(read_bytes::<2>(data, at))
}

fn le32(data: &[u8], at: u64) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

/// A reader over the file that remembers whether a read went past the end, as `avio_feof` reports it.
struct Cursor<'a> {
    data: &'a [u8],
    pos: u64,
    past_end: bool,
}

impl Cursor<'_> {
    /// The end of the file as a position.
    fn end(&self) -> u64 {
        u64::try_from(self.data.len()).unwrap_or(u64::MAX)
    }

    /// Reads a little-endian 32-bit value and advances by four bytes; a read past the end sets the flag.
    fn u32(&mut self) -> u32 {
        if self.pos.saturating_add(4) > self.end() {
            self.past_end = true;
        }
        let value = le32(self.data, self.pos);
        self.pos = self.pos.saturating_add(4);
        value
    }

    /// Advances by `count` bytes (a seek, which cannot fail here).
    fn skip(&mut self, count: u32) {
        self.pos = self.pos.saturating_add(u64::from(count));
    }
}

/// Parses the OSQ header.
///
/// # Errors
///
/// [`Malformed`] when the tag is not `OSQ ` or the size is not 48, the 48 bytes are cut, the RIFF or `fmt ` tag is missing,
/// the walk reaches the end before a `data` chunk, the sample rate is not 1 to `i32::MAX`, or the channel byte is zero.
pub fn parse(data: &[u8]) -> Result<OsqHeader, Malformed> {
    if le32(data, 0) != TAG_OSQ {
        return Err(Malformed::new(0, "OSQ tag missing"));
    }
    if le32(data, 4) != EXTRADATA_SIZE as u32 {
        return Err(Malformed::new(4, "OSQ header size other than 48"));
    }
    // `ff_get_extradata` reads all 48 bytes or fails: a short read is invalid data.
    let end = u64::try_from(data.len()).unwrap_or(u64::MAX);
    if end < RIFF_AT {
        return Err(Malformed::new(EXTRADATA_AT, "OSQ header block cut"));
    }
    let extradata: [u8; EXTRADATA_SIZE] = read_bytes(data, EXTRADATA_AT);

    let mut cursor = Cursor {
        data,
        pos: RIFF_AT,
        past_end: false,
    };
    if cursor.u32() != TAG_RIFF {
        return Err(Malformed::new(RIFF_AT, "OSQ RIFF tag missing"));
    }
    cursor.skip(8);
    if cursor.u32() != TAG_FMT {
        return Err(Malformed::new(cursor.pos.saturating_sub(4), "OSQ fmt tag missing"));
    }
    let fmt_size = cursor.u32();
    cursor.skip(fmt_size);

    let mut tag = cursor.u32();
    let mut size = cursor.u32();
    while tag != TAG_DATA {
        cursor.skip(size);
        tag = cursor.u32();
        size = cursor.u32();
        if cursor.past_end {
            return Err(Malformed::new(cursor.pos, "OSQ has no data chunk before the end"));
        }
    }

    // The reader keeps the rate in a C `int` and requires it positive.
    let sample_rate = le32(&extradata, 4);
    if !i32::try_from(sample_rate).is_ok_and(|rate| rate > 0) {
        return Err(Malformed::new(EXTRADATA_AT + 4, "OSQ sample rate not positive"));
    }
    let channels = u32::from(read_bytes::<1>(&extradata, 3)[0]);
    if channels == 0 {
        return Err(Malformed::new(EXTRADATA_AT + 3, "OSQ channel count is zero"));
    }
    Ok(OsqHeader {
        channels,
        sample_rate,
        duration: le32(&extradata, 16),
        data_offset: cursor.pos,
        extradata,
    })
}

/// The probe score: [`PROBE_SCORE`] when the tag is `OSQ `, the size is 48, the version (at 8) is 1, bytes 10 and 11 are
/// not zero, the value at 12 is not zero and the value at 16 is not zero; else 0. (The reader's `osq_probe`.)
pub fn probe_score(data: &[u8]) -> u8 {
    let checks = [
        le32(data, 0) == TAG_OSQ,
        le32(data, 4) == EXTRADATA_SIZE as u32,
        le16(data, 8) == 1,
        read_bytes::<1>(data, 10)[0] != 0,
        read_bytes::<1>(data, 11)[0] != 0,
        le32(data, 12) != 0,
        le16(data, 16) != 0,
    ];
    if checks.iter().all(|check| *check) {
        PROBE_SCORE
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 48-byte block: version 1 at byte 0, `channels` at byte 3, `rate` at byte 4, `duration` at byte 16.
    fn block(channels: u8, rate: u32, duration: u32) -> Vec<u8> {
        let mut out = vec![0u8; EXTRADATA_SIZE];
        out[0] = 1;
        out[2] = 1;
        out[3] = channels;
        out[8] = 1;
        out[4..8].copy_from_slice(&rate.to_le_bytes());
        out[16..20].copy_from_slice(&duration.to_le_bytes());
        out
    }

    /// A whole file: the header block, RIFF, a `fmt ` chunk, an optional `LIST` chunk, `data` and some audio.
    /// Returns the bytes and the offset where the audio starts.
    fn file(channels: u8, rate: u32, duration: u32, list: bool) -> (Vec<u8>, u64) {
        let mut out = Vec::new();
        out.extend_from_slice(b"OSQ ");
        out.extend_from_slice(&48u32.to_le_bytes());
        out.extend_from_slice(&block(channels, rate, duration));
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        if list {
            out.extend_from_slice(b"LIST");
            out.extend_from_slice(&4u32.to_le_bytes());
            out.extend_from_slice(b"INFO");
        }
        out.extend_from_slice(b"data");
        out.extend_from_slice(&8u32.to_le_bytes());
        let audio_at = u64::try_from(out.len()).unwrap_or(0);
        out.extend_from_slice(&[7u8; 8]);
        (out, audio_at)
    }

    #[test]
    fn probe_needs_the_tag_size_version_and_sane_fields() {
        let mut ok = vec![0u8; 20];
        ok[0..4].copy_from_slice(b"OSQ ");
        ok[4..8].copy_from_slice(&48u32.to_le_bytes());
        ok[8] = 1;
        ok[10] = 2;
        ok[11] = 2;
        ok[12] = 1;
        ok[16] = 1;
        assert_eq!(probe_score(&ok), 100);
        let mut bad_size = ok.clone();
        bad_size[4] = 47;
        assert_eq!(probe_score(&bad_size), 0);
        let mut zero_channels = ok.clone();
        zero_channels[11] = 0;
        assert_eq!(probe_score(&zero_channels), 0);
        assert_eq!(probe_score(&ok[..16]), 0, "cut before the probed fields");
    }

    #[test]
    fn a_plain_file_reads_the_block_and_points_at_the_audio() {
        let (bytes, audio_at) = file(2, 44_100, 1_234, false);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.duration, 1_234);
        assert_eq!(header.data_offset, audio_at);
        assert_eq!(header.extradata.as_slice(), block(2, 44_100, 1_234).as_slice());
    }

    #[test]
    fn a_list_chunk_before_data_is_walked_over() {
        let (bytes, audio_at) = file(1, 22_050, 5, true);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.data_offset, audio_at);
        assert_eq!(header.channels, 1);
    }

    #[test]
    fn refusals_follow_the_reader() {
        let (bytes, _) = file(2, 44_100, 0, false);
        let mut wrong_tag = bytes.clone();
        wrong_tag[0] = b'X';
        assert!(parse(&wrong_tag).is_err(), "no OSQ tag");
        let mut wrong_size = bytes.clone();
        wrong_size[4] = 40;
        assert!(parse(&wrong_size).is_err(), "block size other than 48");
        let mut no_riff = bytes.clone();
        no_riff[56] = b'X';
        assert!(parse(&no_riff).is_err(), "no RIFF tag");
        assert!(parse(&file(2, 0, 0, false).0).is_err(), "rate zero");
        assert!(parse(&file(0, 44_100, 0, false).0).is_err(), "channels zero");
        assert!(
            parse(&file(2, 0x8000_0000, 0, false).0).is_err(),
            "rate negative as a C int"
        );
    }

    #[test]
    fn a_file_with_no_data_chunk_is_refused() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"OSQ ");
        bytes.extend_from_slice(&48u32.to_le_bytes());
        bytes.extend_from_slice(&block(2, 44_100, 0));
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        assert!(parse(&bytes).is_err(), "the walk reaches the end before a data chunk");
    }

    #[test]
    fn a_cut_block_or_a_cut_chunk_walk_is_refused() {
        let (bytes, _) = file(2, 44_100, 0, false);
        assert!(parse(&bytes[..40]).is_err(), "the 48-byte block is cut");
        assert!(parse(&bytes[..60]).is_err(), "the RIFF chunk is cut");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
