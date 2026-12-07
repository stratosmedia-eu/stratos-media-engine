// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2016 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the CRI AIX header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/aixdec.c @ 1041abdc962f

//! The CRI AIX header: what `aix_probe` and `aix_read_header` (`libavformat/aixdec.c`) make of an AIX file, whose
//! streams are ADX audio. **Not wired** into `sme probe` yet.
//!
//! The probe needs the tag `AIXF` at 0 (little-endian), `0x01000014` (big-endian) at 8 and `0x800` at 12; its score is
//! 100. The reader takes the first block offset from the 32-bit value at 4 (plus 8), the segment count (16 bits, at 24;
//! not zero), and a stream table after the segment list at `0x20 + 0x10 * segments + 0x10`, which must lie before the
//! first block. The table starts with the stream count (a byte, not zero) and then 8 bytes per stream: the rate (32 bits,
//! big-endian) and the channels (a byte). Each stream's first block is `AIXP` (little-endian), a big-endian size of more
//! than 8, eight unused bytes and `size - 8` bytes of ADX header, which the reader keeps as extradata. The blocks follow
//! one another from the first block offset.
//!
//! **Differences** from the reader, all because the reference's `ffprobe` 8.1.3 refuses the stream otherwise:
//! - The decoder is ADX: an extradata of at least 24 bytes must hold an ADX header (`0x8000` at 0, an offset at 2
//!   with `(c)CRI` before it, the encoding 3, 18, 4, channels 1 to 6 at 7, a rate from 1 to `INT_MAX / (channels * 144)`
//!   at 8). The port applies those checks. An extradata shorter than 24 bytes is refused too (not measured; the
//!   decoder's own path for it is not checked here).
//! - A stream with a rate of zero, a channel count of zero or above 6 (6 is the largest the reference opens, measured on
//!   1 to 9 channels), or a rate above `i32::MAX` is refused.
//! - The stream's rate and channels must match its ADX header (a conservative refusal: the decoder takes the ADX values,
//!   and that mismatch was not measured).
//! - Every read past the end of the input gives zero, as `avio_rb32` does at end of file; a stream block that runs past
//!   the input is refused, as `ff_get_extradata` fails.
//! - The reader's packet reading (`AIXE` skips and the per-stream packets) is not ported.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The tag at 0 (little-endian `MKTAG('A','I','X','F')`): `AIXF`.
pub const AIXF: [u8; 4] = *b"AIXF";
/// The tag of a stream block: `AIXP`.
pub const AIXP: [u8; 4] = *b"AIXP";
/// The value the probe checks at 8, big-endian.
pub const PROBE_ID: u32 = 0x0100_0014;
/// The value the probe checks at 12, big-endian.
pub const PROBE_BLOCK: u32 = 0x800;
/// The most channels the reference's ADX decoder opens (`MAX_CHANNELS` 6; 8 and 9 fail, measured).
pub const MAX_CHANNELS: u8 = 6;
/// The ADX header size the decoder needs before it checks the header (`bufsize < 24` skips the check).
pub const ADX_CHECK_MIN: usize = 24;

/// One stream of the AIX file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AixStream {
    /// Sample rate in Hz (1 to `i32::MAX`).
    pub sample_rate: u32,
    /// Channels (1 to 6).
    pub channels: u8,
    /// The stream block's ADX header, `size - 8` bytes.
    pub extradata: Vec<u8>,
}

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AixHeader {
    /// The streams, in table order.
    pub streams: Vec<AixStream>,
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

fn be16(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(read_bytes::<2>(data, at))
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when `AIXF` is at 0, [`PROBE_ID`] at 8 and [`PROBE_BLOCK`] at 12; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) == AIXF && be32(data, 8) == PROBE_ID && be32(data, 12) == PROBE_BLOCK {
        PROBE_SCORE
    } else {
        0
    }
}

/// Checks an ADX header the way the reference's decoder does (`adx_decode_header`, for an extradata of 24 bytes or
/// more), and returns its channels and rate.
fn check_adx(extra: &[u8]) -> Result<(u8, u32), Malformed> {
    if extra.len() < ADX_CHECK_MIN {
        return Err(Malformed::new(0, "AIX stream extradata shorter than 24 bytes"));
    }
    if be16(extra, 0) != 0x8000 {
        return Err(Malformed::new(0, "AIX ADX header marker missing"));
    }
    let offset = usize::from(be16(extra, 2)) + 4;
    if extra.len() >= offset && offset >= 6 && read_bytes::<6>(extra, offset - 6) != *b"(c)CRI" {
        return Err(Malformed::new(offset as u64, "AIX ADX copyright string missing"));
    }
    if read_bytes::<3>(extra, 4) != [3, 18, 4] {
        return Err(Malformed::new(4, "AIX ADX encoding is not 3, 18, 4"));
    }
    let channels = read_bytes::<1>(extra, 7)[0];
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Malformed::new(7, "AIX ADX channel count out of range 1 to 6"));
    }
    let rate = be32(extra, 8);
    let max_rate = i32::MAX as u32 / (u32::from(channels) * 18 * 8);
    if rate == 0 || rate > max_rate {
        return Err(Malformed::new(8, "AIX ADX sample rate out of range"));
    }
    Ok((channels, rate))
}

/// Parses the AIX header.
///
/// # Errors
///
/// [`Malformed`] when the segment count is zero, the stream table is not before the first block, the stream count is
/// zero, a stream's rate or channels are out of range, a block is not `AIXP`, its size is 8 or less or runs past the
/// input, or its ADX header fails the decoder's checks (see the module docs).
pub fn parse(data: &[u8]) -> Result<AixHeader, Malformed> {
    let first_offset = be32(data, 4).wrapping_add(8);
    let segments = be16(data, 24);
    if segments == 0 {
        return Err(Malformed::new(24, "AIX segment count is zero"));
    }
    let stream_list = 0x20u32 + 0x10 * u32::from(segments) + 0x10;
    if stream_list >= first_offset {
        return Err(Malformed::new(
            u64::from(stream_list),
            "AIX stream table after the first block",
        ));
    }
    let count = read_bytes::<1>(data, stream_list as usize)[0];
    if count == 0 {
        return Err(Malformed::new(u64::from(stream_list), "AIX stream count is zero"));
    }
    let mut params = Vec::with_capacity(usize::from(count));
    for i in 0..usize::from(count) {
        let at = stream_list as usize + 8 + 8 * i;
        let rate = be32(data, at);
        let channels = read_bytes::<1>(data, at + 4)[0];
        if rate == 0 || rate > i32::MAX as u32 {
            return Err(Malformed::new(at as u64, "AIX stream rate not usable"));
        }
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(Malformed::new(
                (at + 4) as u64,
                "AIX stream channel count out of range 1 to 6",
            ));
        }
        params.push((rate, channels));
    }

    let mut streams = Vec::with_capacity(usize::from(count));
    let mut block = first_offset as usize;
    for (rate, channels) in params {
        if read_bytes::<4>(data, block) != AIXP {
            return Err(Malformed::new(block as u64, "AIX stream block tag is not AIXP"));
        }
        let size = be32(data, block + 4);
        if size <= 8 {
            return Err(Malformed::new((block + 4) as u64, "AIX stream block size 8 or less"));
        }
        let body_len = (size - 8) as usize;
        let body_start = block + 16;
        let body_end = body_start
            .checked_add(body_len)
            .ok_or_else(|| Malformed::new(block as u64, "AIX stream block overflows"))?;
        if body_end > data.len() {
            return Err(Malformed::new(
                block as u64,
                "AIX stream block runs past the end of the file",
            ));
        }
        let extradata = data.get(body_start..body_end).unwrap_or(&[]).to_vec();
        let (adx_channels, adx_rate) = check_adx(&extradata)?;
        if adx_channels != channels || adx_rate != rate {
            return Err(Malformed::new(block as u64, "AIX stream table and ADX header disagree"));
        }
        streams.push(AixStream {
            sample_rate: rate,
            channels,
            extradata,
        });
        block = body_end;
    }
    Ok(AixHeader { streams })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid ADX header of 0x40 bytes for the given channels and rate.
    fn adx(channels: u8, rate: u32) -> Vec<u8> {
        let mut h = vec![0u8; 0x40];
        h[0..2].copy_from_slice(&[0x80, 0x00]);
        h[2..4].copy_from_slice(&(0x40u16 - 4).to_be_bytes());
        h[4] = 3;
        h[5] = 18;
        h[6] = 4;
        h[7] = channels;
        h[8..12].copy_from_slice(&rate.to_be_bytes());
        h[0x3A..0x40].copy_from_slice(b"(c)CRI");
        h
    }

    /// An AIX file with one segment and the given streams (rate, channels), each with a valid ADX header unless
    /// `tag` overrides the block tag of every stream.
    fn file(streams: &[(u32, u8)], tag: &[u8; 4]) -> Vec<u8> {
        let stream_list = 0x20 + 0x10 + 0x10usize;
        let first = stream_list + 8 + 8 * streams.len() + 0x10;
        let mut out = vec![0u8; first];
        out[0..4].copy_from_slice(b"AIXF");
        out[4..8].copy_from_slice(&((first as u32) - 8).to_be_bytes());
        out[8..12].copy_from_slice(&PROBE_ID.to_be_bytes());
        out[12..16].copy_from_slice(&PROBE_BLOCK.to_be_bytes());
        out[24..26].copy_from_slice(&1u16.to_be_bytes());
        out[stream_list] = streams.len() as u8;
        for (i, (rate, channels)) in streams.iter().enumerate() {
            let at = stream_list + 8 + 8 * i;
            out[at..at + 4].copy_from_slice(&rate.to_be_bytes());
            out[at + 4] = *channels;
        }
        for (rate, channels) in streams {
            let ext = adx(*channels, *rate);
            out.extend_from_slice(tag);
            out.extend_from_slice(&((8 + ext.len()) as u32).to_be_bytes());
            out.extend_from_slice(&[0u8; 8]);
            out.extend_from_slice(&ext);
        }
        out
    }

    #[test]
    fn one_stereo_stream_reads_rate_channels_and_its_adx_header() {
        let header = parse(&file(&[(44_100, 2)], b"AIXP")).expect("header");
        assert_eq!(header.streams.len(), 1);
        assert_eq!(header.streams[0].sample_rate, 44_100);
        assert_eq!(header.streams[0].channels, 2);
        assert_eq!(header.streams[0].extradata, adx(2, 44_100));
    }

    #[test]
    fn two_streams_are_read_in_table_order() {
        let header = parse(&file(&[(22_050, 1), (22_050, 1)], b"AIXP")).expect("header");
        assert_eq!(header.streams.len(), 2);
        assert_eq!(header.streams[1].channels, 1);
    }

    #[test]
    fn the_probe_needs_the_tags_and_the_two_values() {
        assert_eq!(probe_score(&file(&[(44_100, 2)], b"AIXP")), PROBE_SCORE);
        let mut no_id = file(&[(44_100, 2)], b"AIXP");
        no_id[8] = 0;
        assert_eq!(probe_score(&no_id), 0);
    }

    #[test]
    fn a_wrong_block_tag_is_refused() {
        assert!(parse(&file(&[(44_100, 2)], b"AIXQ")).is_err());
    }

    #[test]
    fn stream_and_adx_refusals_follow_the_reference() {
        assert!(parse(&file(&[(0, 2)], b"AIXP")).is_err(), "rate zero");
        assert!(parse(&file(&[(44_100, 0)], b"AIXP")).is_err(), "channels zero");
        assert!(parse(&file(&[(44_100, 7)], b"AIXP")).is_err(), "seven channels");
        assert!(parse(&file(&[(44_100, 6)], b"AIXP")).is_ok(), "six channels");
    }

    #[test]
    fn a_stream_table_that_disagrees_with_its_adx_header_is_refused() {
        let mut bytes = file(&[(44_100, 2)], b"AIXP");
        // The ADX channel byte of the stream block is 2; the table says 2. Change the table's channels to 1.
        let stream_list = 0x20 + 0x10 + 0x10usize;
        bytes[stream_list + 8 + 4] = 1;
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn a_missing_adx_copyright_string_is_refused() {
        let mut bytes = file(&[(44_100, 2)], b"AIXP");
        let body = bytes.len() - 0x40;
        bytes[body + 0x3A] = b'X';
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn a_cut_block_is_refused() {
        let bytes = file(&[(44_100, 2)], b"AIXP");
        assert!(parse(&bytes[..bytes.len() - 1]).is_err(), "block runs past the end");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
