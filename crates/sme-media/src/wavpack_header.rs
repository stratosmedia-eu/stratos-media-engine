// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006,2011 Konstantin Shishkov
// Copyright (c) Stratos Contributors. Modified: ported to Rust over byte slices, 2026-10-30.
// Derived from: ffmpeg/libavformat/wvdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/wv.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/wv.h @ 1041abdc962f

//! WavPack block headers and the stream parameters of the first block (`ff_wv_parse_header` and `wv_read_block_header`).

use crate::malformed::Malformed;

/// `WV_HEADER_SIZE`: the bytes of a block header.
pub const HEADER_SIZE: usize = 32;
/// `WV_BLOCK_LIMIT`: the specification's largest block (1 MiB).
pub const BLOCK_LIMIT: u32 = 1_048_576;
/// The block versions FFmpeg reads.
pub const VERSIONS: std::ops::RangeInclusive<u16> = 0x402..=0x410;

const FLAG_MONO: u32 = 0x4;
const FLAG_INITIAL_BLOCK: u32 = 1 << 11;
const FLAG_FINAL_BLOCK: u32 = 1 << 12;
const FLAG_DSD: u32 = 0x8000_0000;
/// `wv_rates`; the last entry (-1) is the "custom rate" index.
const RATES: [i32; 16] = [
    6000, 8000, 9600, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000, 192_000, -1,
];

/// A parsed block header (`WvHeader`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockHeader {
    /// Size of the block data without the header.
    pub blocksize: u32,
    /// Bitstream version.
    pub version: u16,
    /// Total samples of the stream; `0xFFFFFFFF` when unknown.
    pub total_samples: u32,
    /// Index of the first sample of this block.
    pub block_idx: u32,
    /// Samples in this block.
    pub samples: u32,
    /// The block flags.
    pub flags: u32,
    /// Initial block of its sequence.
    pub initial: bool,
    /// Final block of its sequence.
    pub final_block: bool,
}

/// What the first block with samples says about the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamParams {
    /// Sample rate in Hz.
    pub rate: u32,
    /// Bits per sample of the blocks (8, 16, 24 or 32).
    pub bits: u32,
    /// Channel mask the demuxer hands to `av_channel_layout_from_mask`.
    pub channel_mask: u32,
    /// The samples are floating point.
    pub float: bool,
    /// The bitstream version, which is the stream's two bytes of extradata.
    pub version: u16,
}

fn le32(bytes: &[u8], at: usize) -> Result<u32, Malformed> {
    let end = at
        .checked_add(4)
        .ok_or(Malformed::new(at as u64, "WavPack header offset overflow"))?;
    bytes
        .get(at..end)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
        .ok_or(Malformed::new(at as u64, "truncated WavPack block header"))
}

/// `ff_wv_parse_header`: the 32 bytes of a block header.
pub fn parse_header(data: &[u8]) -> Result<BlockHeader, Malformed> {
    if data.get(..4) != Some(b"wvpk".as_slice()) {
        return Err(Malformed::new(0, "no WavPack block marker"));
    }
    let blocksize = le32(data, 4)?;
    if !(24..=BLOCK_LIMIT).contains(&blocksize) {
        return Err(Malformed::new(4, "WavPack block size out of range"));
    }
    let version = data
        .get(8..10)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
        .ok_or(Malformed::new(8, "truncated WavPack block header"))?;
    let flags = le32(data, 24)?;
    Ok(BlockHeader {
        blocksize: blocksize - 24,
        version,
        total_samples: le32(data, 12)?,
        block_idx: le32(data, 16)?,
        samples: le32(data, 20)?,
        flags,
        initial: flags & FLAG_INITIAL_BLOCK != 0,
        final_block: flags & FLAG_FINAL_BLOCK != 0,
    })
}

/// A little-endian cursor over a block's data; reading past it is an error (FFmpeg would read the next block).
struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], Malformed> {
        let end = self
            .at
            .checked_add(count)
            .ok_or(Malformed::new(self.at as u64, "WavPack cursor overflow"))?;
        let bytes = self
            .data
            .get(self.at..end)
            .ok_or(Malformed::new(self.at as u64, "WavPack sub-block runs past its block"))?;
        self.at = end;
        Ok(bytes)
    }
    fn u8(&mut self) -> Result<u32, Malformed> {
        Ok(u32::from(self.take(1)?.first().copied().unwrap_or(0)))
    }
    fn le(&mut self, count: usize) -> Result<u32, Malformed> {
        Ok(self
            .take(count)?
            .iter()
            .rev()
            .fold(0u32, |acc, &b| (acc << 8) | u32::from(b)))
    }
}

/// `wv_read_block_header` for the first block with samples: the rate, depth and channels from its flags, and, when the flags
/// leave the rate custom or the stream is multichannel, from the sub-blocks of `block` (the data after the header). DSD is
/// refused.
pub fn stream_params(header: &BlockHeader, block: &[u8]) -> Result<StreamParams, Malformed> {
    let flags = header.flags;
    if flags & FLAG_DSD != 0 {
        return Err(Malformed::new(24, "WavPack DSD is not modelled"));
    }
    let bits = ((flags & 3) + 1) << 3;
    let mut chan = 1 + u32::from(flags & FLAG_MONO == 0);
    let mut chmask: u32 = if flags & FLAG_MONO != 0 { 0x4 } else { 0x3 };
    let mut rate = RATES.get(((flags >> 23) & 0xf) as usize).copied().unwrap_or(-1);
    let multichannel = !(header.initial && header.final_block);
    if multichannel {
        // The demuxer's context is empty at the first block: zero channels and no mask until the sub-blocks say.
        chan = 0;
        chmask = 0;
    }
    if rate == -1 || chan == 0 {
        let mut cursor = Cursor { data: block, at: 0 };
        while cursor.at < block.len() {
            let id = cursor.u8()?;
            let mut size = if id & 0x80 != 0 { cursor.le(3)? } else { cursor.u8()? };
            size <<= 1;
            if id & 0x40 != 0 {
                size = size.wrapping_sub(1);
            }
            match id & 0x3f {
                0xd => {
                    if size <= 1 {
                        return Err(Malformed::new(
                            cursor.at as u64,
                            "insufficient WavPack channel information",
                        ));
                    }
                    chan = cursor.u8()?;
                    match size - 2 {
                        0 => chmask = cursor.u8()?,
                        1 => chmask = cursor.le(2)?,
                        2 => chmask = cursor.le(3)?,
                        3 => chmask = cursor.le(4)?,
                        4 => {
                            cursor.take(1)?;
                            chan |= (cursor.u8()? & 0xf) << 8;
                            chan += 1;
                            chmask = cursor.le(3)?;
                        }
                        5 => {
                            cursor.take(1)?;
                            chan |= (cursor.u8()? & 0xf) << 8;
                            chan += 1;
                            chmask = cursor.le(4)?;
                        }
                        _ => return Err(Malformed::new(cursor.at as u64, "invalid WavPack channel info size")),
                    }
                }
                0xe => return Err(Malformed::new(cursor.at as u64, "WavPack DSD block is not modelled")),
                0x27 => rate = i32::try_from(cursor.le(3)?).unwrap_or(-1),
                _ => {
                    cursor.take(usize::try_from(size).unwrap_or(usize::MAX))?;
                }
            }
            if id & 0x40 != 0 {
                cursor.take(1)?;
            }
        }
        if rate == -1 {
            return Err(Malformed::new(0, "WavPack custom sampling rate not found"));
        }
    }
    let rate = u32::try_from(rate).map_err(|_| Malformed::new(0, "WavPack sample rate out of range"))?;
    if chan == 0 || chmask == 0 {
        return Err(Malformed::new(0, "WavPack channel layout not found"));
    }
    Ok(StreamParams {
        rate,
        bits,
        channel_mask: chmask,
        float: flags & 0x80 != 0,
        version: header.version,
    })
}

/// Whether the sub-blocks of a first block fit its header flags the way the decoder needs: the walk ends exactly at the end of
/// the block, a bitstream sub-block (0xA) and the entropy variables (0x5; 6 bytes for mono, 12 for stereo) are there, and the
/// float information (0x8) is there exactly when the flags say float. The decoder refuses a block that does not (and ffprobe
/// then prints no sample format), a case the demuxer's own checks do not catch.
pub fn first_block_is_consistent(header: &BlockHeader, block: &[u8]) -> bool {
    let mut at = 0usize;
    let (mut bitstream, mut entropy_ok, mut float_info) = (false, false, false);
    while at < block.len() {
        let Some(&id) = block.get(at) else { return false };
        at += 1;
        let size = if id & 0x80 != 0 {
            let Some(bytes) = block.get(at..at + 3) else {
                return false;
            };
            at += 3;
            bytes.iter().rev().fold(0usize, |acc, &b| (acc << 8) | usize::from(b))
        } else {
            let Some(&byte) = block.get(at) else { return false };
            at += 1;
            usize::from(byte)
        };
        let mut bytes = size << 1;
        if id & 0x40 != 0 {
            let Some(odd) = bytes.checked_sub(1) else { return false };
            bytes = odd;
        }
        let padded = size << 1;
        let Some(end) = at.checked_add(padded) else {
            return false;
        };
        if end > block.len() {
            return false;
        }
        match id & 0x3f {
            0xa => bitstream = true,
            0x8 => float_info = true,
            0x5 => entropy_ok = bytes == if header.flags & FLAG_MONO != 0 { 6 } else { 12 },
            _ => {}
        }
        at = end;
    }
    bitstream && entropy_ok && float_info == (header.flags & 0x80 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEREO: &[u8] = include_bytes!("../tests/fixtures/wavpack/wavpack_st_16.wv");
    const SURROUND: &[u8] = include_bytes!("../tests/fixtures/wavpack/wavpack_51_24.wv");

    fn first(bytes: &[u8]) -> (BlockHeader, StreamParams) {
        let header = parse_header(&bytes[..HEADER_SIZE]).expect("a header");
        let block = &bytes[HEADER_SIZE..HEADER_SIZE + header.blocksize as usize];
        (header, stream_params(&header, block).expect("parameters"))
    }

    #[test]
    fn reference_files_give_rate_depth_and_mask() {
        let (header, params) = first(STEREO);
        assert_eq!(
            (header.version, header.total_samples, header.initial, header.final_block),
            (0x410, 9600, true, true)
        );
        assert_eq!(
            (params.rate, params.bits, params.channel_mask, params.float),
            (48_000, 16, 0x3, false)
        );
        let (_, params) = first(SURROUND);
        assert_eq!((params.rate, params.bits, params.channel_mask), (48_000, 24, 0x3f));
    }

    #[test]
    fn the_reference_blocks_are_consistent_and_a_flag_that_disagrees_is_not() {
        for bytes in [STEREO, SURROUND] {
            let header = parse_header(&bytes[..HEADER_SIZE]).expect("a header");
            let block = &bytes[HEADER_SIZE..HEADER_SIZE + header.blocksize as usize];
            assert!(first_block_is_consistent(&header, block));
            for flag in [0x80, 0x4] {
                let flipped = BlockHeader {
                    flags: header.flags ^ flag,
                    ..header
                };
                assert!(!first_block_is_consistent(&flipped, block), "flag {flag:#x}");
            }
            assert!(!first_block_is_consistent(&header, &block[..block.len() - 1]));
        }
    }

    #[test]
    fn a_bad_marker_size_or_truncation_is_an_error() {
        let mut bad = STEREO[..HEADER_SIZE].to_vec();
        bad[0] = b'x';
        assert!(parse_header(&bad).is_err());
        let mut small = STEREO[..HEADER_SIZE].to_vec();
        small[4..8].copy_from_slice(&23u32.to_le_bytes());
        assert!(parse_header(&small).is_err());
        let mut big = STEREO[..HEADER_SIZE].to_vec();
        big[4..8].copy_from_slice(&(BLOCK_LIMIT + 1).to_le_bytes());
        assert!(parse_header(&big).is_err());
        assert!(parse_header(&STEREO[..20]).is_err());
    }

    #[test]
    fn dsd_and_a_custom_rate_without_a_rate_block_are_refused() {
        let mut header = parse_header(&STEREO[..HEADER_SIZE]).expect("a header");
        header.flags |= FLAG_DSD;
        assert!(stream_params(&header, &[]).is_err());
        let mut header = parse_header(&STEREO[..HEADER_SIZE]).expect("a header");
        header.flags |= 0xf << 23;
        assert!(stream_params(&header, &[]).is_err());
        // The rate sub-block (id 0x27 with the odd-size flag 0x40, three bytes and a pad byte) names it.
        let params = stream_params(&header, &[0x67, 2, 0x58, 0x20, 0x00, 0]).expect("a custom rate");
        assert_eq!(params.rate, 0x2058);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..200), flags in proptest::num::u32::ANY) {
            let mut head = STEREO[..HEADER_SIZE].to_vec();
            head[24..28].copy_from_slice(&flags.to_le_bytes());
            if let Ok(header) = parse_header(&head) {
                let _ = stream_params(&header, &bytes);
            }
            let _ = parse_header(&bytes);
        }
    }
}
