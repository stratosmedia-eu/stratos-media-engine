// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) 2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: ported the TAK header, STREAMINFO, frame header and CRC to Rust (B1), 2026-10-31.
// Derived from: ffmpeg/libavcodec/tak.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/tak.h @ 1041abdc962f
// Derived from: ffmpeg/libavformat/takdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/crc.c @ 1041abdc962f

//! The TAK (Tom's lossless Audio Kompressor) header (B1): what `tak_probe` and `tak_read_header` (`libavformat/takdec.c`)
//! make of the start of a `.tak` file, plus the shared helpers of `libavcodec/tak.c`: the CRC-24 (`ff_tak_check_crc`), the
//! STREAMINFO block (`tak_parse_streaminfo`, `avpriv_tak_parse_streaminfo`) and the frame header
//! (`ff_tak_decode_frame_header`). **Not wired** into `sme probe` yet.
//!
//! A TAK file starts with the tag `tBaK`, then metadata blocks: one type byte (the low seven bits), a 24-bit little-endian
//! size, the payload and a 24-bit big-endian CRC (the size counts the CRC). The list ends with an END block, whose size is
//! ignored; the audio frames follow. The block fields are read like the reference reads them: bit fields are packed
//! least significant bit first, a field that runs past the end of its buffer reads as zero bits, and a read past the end of
//! the file returns zero bytes (so a file that stops where a block would start reads as an END block there).
//!
//! **Where this differs from the reference** (the report lists the measured cases):
//! - A block whose size runs past the end of the file is an error here. The reference fails the same way for a skipped
//!   block unless the skip lands more than 4 KiB beyond the end of its read buffer; then its seek succeeds and the
//!   header "ends" beyond the file (a result that depends on I/O buffering, not on the file).
//! - A file without the `tBaK` tag is read by the reference as a headerless raw stream; here it is a header with
//!   [`TakHeader::has_tag`] false and nothing else set.
//! - A wrong CRC is not an error (the reference logs it and goes on): the block types are listed in
//!   [`TakHeader::bad_crc_blocks`].
//! - The reference's decoder refuses a stream whose bits per sample are not 8, 16 or 24 when the stream is opened; the
//!   header itself accepts them ([`TakStreamInfo::decoder_supported`]).

use std::ops::Range;

use crate::apetag::{self, ApeTag};
use crate::malformed::{Malformed, Result};

/// The tag at the start of a TAK file (`MKTAG('t', 'B', 'a', 'K')`, `tak_probe`).
const TAG: [u8; 4] = *b"tBaK";
/// Probe score of a file with the tag: `AVPROBE_SCORE_EXTENSION`.
pub const PROBE_EXTENSION: u8 = 50;

const BLOCK_END: u8 = 0;
const BLOCK_STREAMINFO: u8 = 1;
const BLOCK_ENCODER: u8 = 4;
const BLOCK_MD5: u8 = 6;
const BLOCK_LAST_FRAME: u8 = 7;
/// The bytes of a block's CRC, counted in the block size.
const CRC_BYTES: u32 = 3;
/// The size of an MD5 block: 16 bytes of digest and the CRC.
const MD5_BLOCK_SIZE: u32 = 19;
/// The size of a LAST_FRAME block: 40-bit position, 24-bit size and the CRC.
const LAST_FRAME_BLOCK_SIZE: u32 = 11;
/// Metadata blocks read before the header is refused. The reference has no limit (every block costs at least four bytes of
/// file); real files have three to six blocks, so this is far above any file and stops a file of padding blocks.
const MAX_BLOCKS: usize = 1024;
/// Initial value of the block CRC (`0xCE04B7U` in `takdec.c` and `tak.c`).
const CRC_INIT: u32 = 0x00CE_04B7;

const SAMPLE_RATE_MIN: u32 = 6000;
const BPS_MIN: u32 = 8;
/// The frame header's sync word (`TAK_FRAME_HEADER_SYNC_ID`), as the 16 bits are read: `FF A0` in file order.
const FRAME_SYNC_ID: u64 = 0xA0FF;
const FRAME_FLAG_IS_LAST: u64 = 0x1;
const FRAME_FLAG_HAS_INFO: u64 = 0x2;
const FRAME_FLAG_HAS_METADATA: u64 = 0x4;
/// The frame duration quanta of `frame_duration_type_quants`: types 0 to 3 are in 1/32 s, 4 and up in samples.
const FRAME_DURATION_QUANTS: [u32; 10] = [3, 4, 6, 8, 4096, 8192, 16384, 512, 1024, 2048];
/// `TAK_FRAME_DURATION_QUANT_SHIFT`.
const FRAME_DURATION_SHIFT: u32 = 5;
/// The largest frame of the four duration types (`max_nb_samples` of `tak_get_nb_samples`).
const MAX_FRAME_SAMPLES: u32 = 16384;
/// The frame duration type of 250 ms (`TAK_FST_250ms`): the last of the types given in time.
const FST_250MS: u64 = 3;
/// Channel layout values 1 to 18 are the bits 0 to 17 of the FFmpeg channel mask (`tak_channel_layouts`: front left,
/// front right, front centre, LFE, back left, back right, front left/right of centre, back centre, side left/right, top
/// centre, top front left/centre/right, top back left/centre/right); 0 and anything above 18 add nothing.
const MAX_LAYOUT_VALUE: u64 = 18;

/// One entry of the 24-bit CRC table of `av_crc` for `AV_CRC_24_IEEE` (polynomial `0x864CFB`), computed as `av_crc_init`
/// builds the table of a big-endian CRC: shift the byte up, eight times xor the shifted polynomial when the top bit is set,
/// then swap the bytes of the 32-bit result.
fn crc_table_entry(index: u8) -> u32 {
    let mut c = u32::from(index) << 24;
    for _ in 0..8 {
        let top = c & 0x8000_0000 != 0;
        c <<= 1;
        if top {
            c ^= 0x0086_4CFB << 8;
        }
    }
    c.swap_bytes()
}

/// `av_crc`: the running CRC-24 value after `data`, starting from `crc`.
fn crc24(data: &[u8], mut crc: u32) -> u32 {
    for &byte in data {
        crc = crc_table_entry((crc & 0xFF) as u8 ^ byte) ^ (crc >> 8);
    }
    crc
}

/// `ff_tak_check_crc`: whether the last three bytes of `buf` (big-endian) are the CRC-24 of the bytes before them. False
/// for fewer than four bytes.
pub fn check_crc(buf: &[u8]) -> bool {
    let Some(split) = buf.len().checked_sub(3).filter(|&at| at > 0) else {
        return false;
    };
    let (body, crc) = buf.split_at(split);
    let &[a, b, c] = crc else {
        return false;
    };
    let stored = (u32::from(a) << 16) | (u32::from(b) << 8) | u32::from(c);
    crc24(body, CRC_INIT) == stored
}

/// A least-significant-bit-first bit reader (`BITSTREAM_READER_LE`). Bits past the end of the buffer read as zero and the
/// position keeps counting, as the reference's reader does with its zero padding.
struct LeBits<'a> {
    data: &'a [u8],
    /// The position in bits.
    pos: usize,
}

impl<'a> LeBits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// `get_bits` / `get_bits64` for `count` up to 64 bits.
    fn get(&mut self, count: u32) -> u64 {
        let mut value = 0u64;
        for i in 0..count.min(64) {
            let byte = self.data.get(self.pos / 8).copied().unwrap_or(0);
            let bit = (byte >> (self.pos % 8)) & 1;
            value |= u64::from(bit) << i;
            self.pos = self.pos.saturating_add(1);
        }
        value
    }

    /// `get_bits` for fields of at most 32 bits.
    fn get32(&mut self, count: u32) -> u32 {
        u32::try_from(self.get(count)).unwrap_or(u32::MAX)
    }

    fn skip(&mut self, count: usize) {
        self.pos = self.pos.saturating_add(count);
    }

    fn align(&mut self) {
        self.pos = self.pos.saturating_add(7) & !7;
    }

    /// `get_bits_left`: the bits not yet read, zero when the reader ran past the end.
    fn bits_left(&self) -> usize {
        self.data.len().saturating_mul(8).saturating_sub(self.pos)
    }

    fn byte_offset(&self) -> u64 {
        u64::try_from(self.pos / 8).unwrap_or(u64::MAX)
    }
}

/// The stream parameters of a TAK STREAMINFO block (`TAKStreamInfo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakStreamInfo {
    /// The codec type (`TAKCodecType`: 2 mono/stereo, 4 multichannel; any 6-bit value is read).
    pub codec: u8,
    /// The data type (3 bits).
    pub data_type: u8,
    /// Sample rate in hertz (6000 to 268143).
    pub sample_rate: u32,
    /// Channel count from the format field (1 to 16).
    pub channels: u32,
    /// Bits per sample (8 to 39).
    pub bits_per_sample: u32,
    /// Samples in a normal frame, from the frame duration type and the sample rate.
    pub frame_samples: u32,
    /// Total samples of the stream (35 bits); 0 when the encoder did not know.
    pub samples: u64,
    /// The FFmpeg channel mask built from the channel layout values; 0 when the block has no layout.
    pub channel_mask: u32,
}

impl TakStreamInfo {
    /// The channel count the reference reports: the channels of the mask when there is one
    /// (`av_channel_layout_from_mask`), else the format field's count.
    pub fn output_channels(&self) -> u32 {
        if self.channel_mask != 0 {
            self.channel_mask.count_ones()
        } else {
            self.channels
        }
    }

    /// Whether the reference's decoder opens this stream: it supports 8, 16 and 24 bits per sample (`set_bps_params`).
    pub fn decoder_supported(&self) -> bool {
        matches!(self.bits_per_sample, 8 | 16 | 24)
    }
}

/// `tak_get_nb_samples`: the samples of a frame of the given duration type, or `None` when the type is unknown or the count
/// is outside what the reference accepts.
fn frame_samples(sample_rate: u32, frame_type: u64) -> Option<u32> {
    let index = usize::try_from(frame_type).ok()?;
    let quant = *FRAME_DURATION_QUANTS.get(index)?;
    let (samples, max_samples) = if frame_type <= FST_250MS {
        (
            sample_rate.checked_mul(quant)? >> FRAME_DURATION_SHIFT,
            MAX_FRAME_SAMPLES,
        )
    } else {
        let quarter = FRAME_DURATION_QUANTS.get(usize::try_from(FST_250MS).ok()?)?;
        (quant, sample_rate.checked_mul(*quarter)? >> FRAME_DURATION_SHIFT)
    };
    (samples > 0 && samples <= max_samples).then_some(samples)
}

/// `tak_parse_streaminfo`: reads the STREAMINFO fields from the reader's current position.
fn read_streaminfo(bits: &mut LeBits<'_>, start: u64) -> std::result::Result<TakStreamInfo, Malformed> {
    let codec = u8::try_from(bits.get(6)).unwrap_or(u8::MAX);
    bits.skip(4); // profile
    let frame_type = bits.get(4);
    let samples = bits.get(35);
    let data_type = u8::try_from(bits.get(3)).unwrap_or(u8::MAX);
    let sample_rate = bits.get32(18).saturating_add(SAMPLE_RATE_MIN);
    let bits_per_sample = bits.get32(5).saturating_add(BPS_MIN);
    let channels = bits.get32(4).saturating_add(1);
    let mut channel_mask = 0u32;
    if bits.get(1) != 0 {
        bits.skip(5); // valid bits
        if bits.get(1) != 0 {
            for _ in 0..channels {
                let value = bits.get(6);
                if (1..=MAX_LAYOUT_VALUE).contains(&value) {
                    channel_mask |= 1 << (value - 1);
                }
            }
        }
    }
    let frame_samples =
        frame_samples(sample_rate, frame_type).ok_or(Malformed::new(start, "TAK frame duration out of range"))?;
    Ok(TakStreamInfo {
        codec,
        data_type,
        sample_rate,
        channels,
        bits_per_sample,
        frame_samples,
        samples,
        channel_mask,
    })
}

/// `avpriv_tak_parse_streaminfo`: parses a STREAMINFO payload (the block without its CRC).
///
/// # Errors
///
/// [`Malformed`] when the frame duration type is unknown or its sample count is out of range for the sample rate.
pub fn parse_streaminfo(payload: &[u8]) -> std::result::Result<TakStreamInfo, Malformed> {
    read_streaminfo(&mut LeBits::new(payload), 0)
}

/// A TAK frame header (`ff_tak_decode_frame_header`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakFrameHeader {
    /// The frame flags (bit 0 last frame, bit 1 has stream info, bit 2 has metadata).
    pub flags: u8,
    /// The frame number (21 bits).
    pub frame_num: u32,
    /// The samples of the last frame (the header's count plus one); 0 when this is not the last frame.
    pub last_frame_samples: u32,
    /// The stream info repeated in the header, when the flags say so.
    pub info: Option<TakStreamInfo>,
    /// The header's length in bytes including its CRC; what the reference passes to `ff_tak_check_crc` as the size.
    pub len: usize,
}

/// `ff_tak_decode_frame_header`: decodes the frame header at the start of `data`. The CRC is not checked here (the
/// reference's parser checks it with [`check_crc`] on the first [`TakFrameHeader::len`] bytes).
///
/// # Errors
///
/// [`Malformed`] when the sync word is missing, the stream info is out of range, the frame carries metadata (not supported
/// by the reference either), or the data ends before the header's 24-bit CRC.
pub fn decode_frame_header(data: &[u8]) -> std::result::Result<TakFrameHeader, Malformed> {
    let mut bits = LeBits::new(data);
    if bits.get(16) != FRAME_SYNC_ID {
        return Err(Malformed::new(0, "TAK frame without its sync id"));
    }
    let flags = bits.get(3);
    let frame_num = bits.get32(21);
    let mut last_frame_samples = 0u32;
    if flags & FRAME_FLAG_IS_LAST != 0 {
        last_frame_samples = bits.get32(14).saturating_add(1);
        bits.skip(2);
    }
    let mut info = None;
    if flags & FRAME_FLAG_HAS_INFO != 0 {
        let at = bits.byte_offset();
        info = Some(read_streaminfo(&mut bits, at)?);
        if bits.get(6) != 0 {
            bits.skip(25);
        }
        bits.align();
    }
    if flags & FRAME_FLAG_HAS_METADATA != 0 {
        return Err(Malformed::new(bits.byte_offset(), "TAK frame with metadata"));
    }
    if bits.bits_left() < 24 {
        return Err(Malformed::new(bits.byte_offset(), "truncated TAK frame header"));
    }
    bits.skip(24);
    Ok(TakFrameHeader {
        flags: u8::try_from(flags).unwrap_or(u8::MAX),
        frame_num,
        last_frame_samples,
        info,
        len: bits.pos / 8,
    })
}

/// The position and size of the last frame, from a LAST_FRAME block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakLastFrame {
    /// The position field (40 bits), as the reference adds it to the end of the data.
    pub position: u64,
    /// The size field (24 bits).
    pub size: u32,
}

/// What `tak_read_header` reads from the start of a TAK file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TakHeader {
    /// Whether the file starts with `tBaK`. When it does not, every other field is empty.
    pub has_tag: bool,
    /// The STREAMINFO block (the stream's codec parameters), when the file has one.
    pub stream_info: Option<TakStreamInfo>,
    /// Where the STREAMINFO payload (the codec's extradata, without the CRC) lies in the file; empty without one.
    pub extradata: Range<usize>,
    /// The three-byte encoder version of an ENCODER block (little-endian; bytes missing from a short block read as zero).
    pub encoder_version: Option<u32>,
    /// The digest of an MD5 block.
    pub md5: Option<[u8; 16]>,
    /// The LAST_FRAME block, when the file has one.
    pub last_frame: Option<TakLastFrame>,
    /// The types of the blocks whose CRC did not match, in file order. The reference logs these and goes on.
    pub bad_crc_blocks: Vec<u8>,
    /// The offset just after the END block's header: where the audio frames start.
    pub data_start: u64,
    /// The reference's `data_end`: the LAST_FRAME block's position plus size (0 without one) plus [`Self::data_start`]. The
    /// reference reads up to it in 1024-byte packets when there is a LAST_FRAME block.
    pub data_end: u64,
    /// The APEv2 tag at the end of the file (`ff_ape_parse_tag`), read when the END block is reached.
    pub ape_tag: Option<ApeTag>,
    /// Why the APE tag was not read, when [`apetag::parse`] refused it (the reference logs and ignores such a tag).
    pub ape_tag_error: Option<Malformed>,
}

/// The probe score of a file, as `tak_probe` gives it: [`PROBE_EXTENSION`] when it starts with `tBaK`, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.starts_with(&TAG) { PROBE_EXTENSION } else { 0 }
}

/// A byte cursor with the reference's end-of-file behaviour: a read past the end returns zero and flags the end.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    eof: bool,
}

impl<'a> Cursor<'a> {
    fn u8(&mut self) -> u8 {
        match self.data.get(self.pos) {
            Some(&byte) => {
                self.pos += 1;
                byte
            }
            None => {
                self.eof = true;
                0
            }
        }
    }

    fn le24(&mut self) -> u32 {
        let (a, b, c) = (self.u8(), self.u8(), self.u8());
        u32::from(a) | (u32::from(b) << 8) | (u32::from(c) << 16)
    }

    fn be24(&mut self) -> u32 {
        let (a, b, c) = (self.u8(), self.u8(), self.u8());
        (u32::from(a) << 16) | (u32::from(b) << 8) | u32::from(c)
    }

    fn offset(&self) -> u64 {
        u64::try_from(self.pos).unwrap_or(u64::MAX)
    }

    /// The next `len` bytes with their range, or `None` when the file ends first (the reference's read fails).
    fn take(&mut self, len: usize) -> Option<(Range<usize>, &'a [u8])> {
        let end = self.pos.checked_add(len)?;
        let bytes = self.data.get(self.pos..end)?;
        let range = self.pos..end;
        self.pos = end;
        Some((range, bytes))
    }

    /// `avio_skip`: moves past `len` bytes; false when that is beyond the end of the file.
    fn skip(&mut self, len: usize) -> bool {
        match self.pos.checked_add(len) {
            Some(end) if end <= self.data.len() => {
                self.pos = end;
                true
            }
            _ => false,
        }
    }
}

/// Parses the TAK header of a file: the tag and the metadata blocks up to the END block, then the APE tag at the end of
/// the file. `data` is the whole file (the APE tag is read from its end).
///
/// # Errors
///
/// [`Error::Malformed`](crate::malformed::Error::Malformed) as the reference fails: a second STREAMINFO block, a block
/// that is too small or whose payload is cut off by the end of the file, an MD5 block that is not 19 bytes, a LAST_FRAME
/// block that is not 11 bytes, a STREAMINFO frame duration that is out of range, a skipped block that runs past the end of
/// the file, the file ending before an END block was read, or more than [`MAX_BLOCKS`] blocks.
pub fn parse(data: &[u8]) -> Result<TakHeader> {
    let mut header = TakHeader::default();
    if !data.starts_with(&TAG) {
        return Ok(header);
    }
    header.has_tag = true;
    let mut cursor = Cursor {
        data,
        pos: TAG.len(),
        eof: false,
    };
    let mut last_frame_end = 0u64;
    for _ in 0..MAX_BLOCKS {
        if cursor.eof {
            return Err(Malformed::new(cursor.offset(), "TAK header ends before its END block").into());
        }
        let block_start = cursor.offset();
        let block_type = cursor.u8() & 0x7F;
        let size = cursor.le24();
        match block_type {
            BLOCK_STREAMINFO | BLOCK_LAST_FRAME | BLOCK_ENCODER => {
                if block_type == BLOCK_STREAMINFO && header.stream_info.is_some() {
                    return Err(Malformed::new(block_start, "second TAK STREAMINFO block").into());
                }
                let payload_len = size
                    .checked_sub(CRC_BYTES)
                    .filter(|&len| len > 0)
                    .ok_or(Malformed::new(block_start, "TAK metadata block too small"))?;
                let payload_len = usize::try_from(payload_len)
                    .map_err(|_| Malformed::new(block_start, "TAK metadata block size out of range"))?;
                let (range, payload) = cursor.take(payload_len).ok_or(Malformed::new(
                    block_start,
                    "TAK metadata block cut off by the end of the file",
                ))?;
                let stored = cursor.be24();
                if crc24(payload, CRC_INIT) != stored {
                    header.bad_crc_blocks.push(block_type);
                }
                match block_type {
                    BLOCK_STREAMINFO => {
                        let info = read_streaminfo(&mut LeBits::new(payload), block_start)?;
                        header.stream_info = Some(info);
                        header.extradata = range;
                    }
                    BLOCK_LAST_FRAME => {
                        if size != LAST_FRAME_BLOCK_SIZE {
                            return Err(Malformed::new(block_start, "TAK LAST_FRAME block is not 11 bytes").into());
                        }
                        let mut bits = LeBits::new(payload);
                        let position = bits.get(40);
                        let frame_size = bits.get32(24);
                        last_frame_end = position.saturating_add(u64::from(frame_size));
                        header.last_frame = Some(TakLastFrame {
                            position,
                            size: frame_size,
                        });
                    }
                    _ => {
                        header.encoder_version = Some(LeBits::new(payload).get32(24));
                    }
                }
            }
            BLOCK_MD5 => {
                if size != MD5_BLOCK_SIZE {
                    return Err(Malformed::new(block_start, "TAK MD5 block is not 19 bytes").into());
                }
                let (_, digest) = cursor.take(16).ok_or(Malformed::new(
                    block_start,
                    "TAK MD5 block cut off by the end of the file",
                ))?;
                let stored = cursor.be24();
                if crc24(digest, CRC_INIT) != stored {
                    header.bad_crc_blocks.push(block_type);
                }
                header.md5 = <[u8; 16]>::try_from(digest).ok();
            }
            BLOCK_END => {
                header.data_start = cursor.offset();
                header.data_end = last_frame_end.saturating_add(header.data_start);
                match apetag::parse(data) {
                    Ok(tag) => header.ape_tag = tag,
                    Err(error) => header.ape_tag_error = Some(error),
                }
                return Ok(header);
            }
            _ => {
                let skip = usize::try_from(size).unwrap_or(usize::MAX);
                if !cursor.skip(skip) {
                    return Err(Malformed::new(block_start, "TAK block runs past the end of the file").into());
                }
            }
        }
    }
    Err(Malformed::new(cursor.offset(), "too many TAK metadata blocks").into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::malformed::Error;

    /// Packs `(width, value)` fields least significant bit first, as the reference reads them.
    fn pack(fields: &[(u32, u64)]) -> Vec<u8> {
        let mut bits: Vec<bool> = Vec::new();
        for &(width, value) in fields {
            for i in 0..width {
                bits.push((value >> i) & 1 != 0);
            }
        }
        bits.chunks(8)
            .map(|chunk| {
                chunk
                    .iter()
                    .enumerate()
                    .fold(0u8, |acc, (i, &bit)| acc | (u8::from(bit) << i))
            })
            .collect()
    }

    fn streaminfo_fields(rate: u32, bps: u32, channels: u32, samples: u64, frame_type: u64) -> Vec<(u32, u64)> {
        vec![
            (6, 2),
            (4, 0),
            (4, frame_type),
            (35, samples),
            (3, 0),
            (18, u64::from(rate - 6000)),
            (5, u64::from(bps - 8)),
            (4, u64::from(channels - 1)),
            (1, 0),
        ]
    }

    fn block(block_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![block_type];
        out.extend_from_slice(&u32::try_from(payload.len() + 3).unwrap().to_le_bytes()[..3]);
        out.extend_from_slice(payload);
        out.extend_from_slice(&crc24(payload, CRC_INIT).to_be_bytes()[1..]);
        out
    }

    fn file(blocks: &[Vec<u8>]) -> Vec<u8> {
        let mut out = TAG.to_vec();
        for b in blocks {
            out.extend_from_slice(b);
        }
        out
    }

    const END: [u8; 4] = [0; 4];

    fn standard_info() -> Vec<u8> {
        pack(&streaminfo_fields(44100, 16, 2, 441_000, 3))
    }

    #[test]
    fn crc_matches_values_the_reference_accepted() {
        // From the fixture builder (the generator script), whose checksums the reference ffprobe accepted
        // without a CRC error on every good block.
        assert_eq!((crc_table_entry(1), crc_table_entry(255)), (0x00FB_4C86, 0x0038_85DD));
        assert_eq!(crc24(b"123456789", CRC_INIT), 0x0002_CF21);
    }

    #[test]
    fn check_crc_accepts_a_good_checksum_and_rejects_a_bad_one() {
        let mut buf = vec![1, 2, 3, 4, 5];
        let crc = crc24(&buf, CRC_INIT).to_be_bytes();
        buf.extend_from_slice(&crc[1..]);
        assert!(check_crc(&buf));
        let last = buf.len() - 1;
        buf[last] ^= 1;
        assert!(!check_crc(&buf));
        assert!(!check_crc(&[1, 2, 3]));
        assert!(!check_crc(&[]));
    }

    #[test]
    fn probe_needs_the_tag() {
        assert_eq!(probe_score(b"tBaK\0\0\0\0"), PROBE_EXTENSION);
        assert_eq!(probe_score(b"tBa"), 0);
        assert_eq!(probe_score(b"RIFF"), 0);
    }

    #[test]
    fn streaminfo_fields_are_read_least_significant_bit_first() {
        let info = parse_streaminfo(&standard_info()).unwrap();
        assert_eq!(info.codec, 2);
        assert_eq!((info.sample_rate, info.channels, info.bits_per_sample), (44100, 2, 16));
        assert_eq!(
            (info.samples, info.frame_samples, info.channel_mask),
            (441_000, 11025, 0)
        );
        assert_eq!(info.output_channels(), 2);
    }

    #[test]
    fn a_short_streaminfo_reads_zero_bits_past_its_end() {
        let info = parse_streaminfo(&[2]).unwrap();
        assert_eq!(
            (info.sample_rate, info.channels, info.bits_per_sample, info.samples),
            (6000, 1, 8, 0)
        );
        assert_eq!(info.frame_samples, 562);
    }

    #[test]
    fn the_layout_values_become_a_channel_mask() {
        let mut fields = streaminfo_fields(48000, 24, 3, 10, 4);
        fields.pop();
        fields.extend([(1, 1), (5, 0), (1, 1), (6, 1), (6, 18), (6, 19)]);
        let info = parse_streaminfo(&pack(&fields)).unwrap();
        assert_eq!(info.channel_mask, 1 | (1 << 17));
        assert_eq!(info.output_channels(), 2);
    }

    #[test]
    fn frame_duration_types_follow_the_reference_limits() {
        assert_eq!(frame_samples(44100, 3), Some(11025));
        assert_eq!(frame_samples(96000, 3), None);
        assert_eq!(frame_samples(8000, 8), Some(1024));
        assert_eq!(frame_samples(8000, 9), None);
        assert_eq!(frame_samples(6000, 6), None);
        assert_eq!(frame_samples(48000, 10), None);
    }

    #[test]
    fn a_plain_file_gives_its_stream_info_and_ends_at_the_end_block() {
        let data = file(&[block(1, &standard_info()), block(4, &[0x20, 0x01, 0x00]), END.to_vec()]);
        let header = parse(&data).unwrap();
        assert!(header.has_tag);
        assert_eq!(header.stream_info.unwrap().sample_rate, 44100);
        assert_eq!(header.encoder_version, Some(0x120));
        assert_eq!(header.data_start, u64::try_from(data.len()).unwrap());
        assert_eq!(header.extradata, 8..18);
        assert!(header.bad_crc_blocks.is_empty());
    }

    #[test]
    fn a_wrong_crc_is_listed_not_refused() {
        let mut stream_block = block(1, &standard_info());
        let last = stream_block.len() - 1;
        stream_block[last] ^= 0xFF;
        let header = parse(&file(&[stream_block, END.to_vec()])).unwrap();
        assert_eq!(header.bad_crc_blocks, vec![BLOCK_STREAMINFO]);
        assert!(header.stream_info.is_some());
    }

    #[test]
    fn last_frame_sets_data_end_with_the_reference_quirk() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&100u64.to_le_bytes()[..5]);
        payload.extend_from_slice(&900u32.to_le_bytes()[..3]);
        let data = file(&[block(7, &payload), block(1, &standard_info()), END.to_vec()]);
        let header = parse(&data).unwrap();
        assert_eq!(
            header.last_frame,
            Some(TakLastFrame {
                position: 100,
                size: 900
            })
        );
        assert_eq!(header.data_end, 1000 + header.data_start);
    }

    #[test]
    fn md5_block_is_read_and_a_wrong_size_is_refused() {
        let digest: Vec<u8> = (0..16).collect();
        let header = parse(&file(&[block(1, &standard_info()), block(6, &digest), END.to_vec()])).unwrap();
        assert_eq!(header.md5.unwrap().to_vec(), digest);
        let bad = file(&[block(1, &standard_info()), block(6, &[0; 15]), END.to_vec()]);
        assert!(matches!(parse(&bad), Err(Error::Malformed(_))));
    }

    #[test]
    fn the_type_byte_loses_its_high_bit_and_unknown_blocks_are_skipped() {
        let mut high = block(1, &standard_info());
        high[0] = 0x81;
        let mut skipped = vec![5, 3, 0, 0, 1, 2, 3];
        skipped.extend_from_slice(&[0x7F, 0, 0, 0]);
        let header = parse(&file(&[skipped, high, vec![0x80, 9, 9, 9]])).unwrap();
        assert!(header.stream_info.is_some());
    }

    #[test]
    fn a_file_that_stops_between_blocks_reads_an_end_block_there() {
        let data = file(&[block(1, &standard_info())]);
        let header = parse(&data).unwrap();
        assert_eq!(header.data_start, u64::try_from(data.len()).unwrap());
    }

    #[test]
    fn errors_follow_the_reference() {
        let info = standard_info();
        let cases: [(&str, Vec<u8>); 7] = [
            (
                "two STREAMINFO",
                file(&[block(1, &info), block(1, &info), END.to_vec()]),
            ),
            ("size 3", file(&[vec![1, 3, 0, 0, 0, 0, 0], END.to_vec()])),
            ("cut payload", file(&[block(1, &info)])[..12].to_vec()),
            ("skip past the end", file(&[block(1, &info), vec![5, 100, 0, 0, 0]])),
            (
                "LAST_FRAME size",
                file(&[block(1, &info), block(7, &[0; 7]), END.to_vec()]),
            ),
            (
                "bad duration type",
                file(&[block(1, &pack(&streaminfo_fields(44100, 16, 2, 1, 10))), END.to_vec()]),
            ),
            ("cut after a block header", file(&[block(1, &info), vec![0x55]])),
        ];
        for (name, data) in cases {
            assert!(matches!(parse(&data), Err(Error::Malformed(_))), "{name}");
        }
    }

    #[test]
    fn a_file_without_the_tag_has_no_header_fields() {
        let header = parse(&file(&[block(1, &standard_info())])[1..]).unwrap();
        assert!(!header.has_tag);
        assert!(header.stream_info.is_none());
    }

    #[test]
    fn a_file_of_padding_blocks_hits_the_block_limit() {
        let mut data = TAG.to_vec();
        for _ in 0..=MAX_BLOCKS {
            data.extend_from_slice(&[5, 0, 0, 0]);
        }
        assert!(matches!(parse(&data), Err(Error::Malformed(_))));
    }

    #[test]
    fn frame_header_reads_flags_samples_and_info() {
        let mut fields = vec![(16, FRAME_SYNC_ID), (3, 3), (21, 7), (14, 999), (2, 0)];
        fields.extend(streaminfo_fields(44100, 16, 2, 1, 4));
        fields.push((6, 0));
        let mut bytes = pack(&fields);
        let crc = crc24(&bytes, CRC_INIT).to_be_bytes();
        bytes.extend_from_slice(&crc[1..]);
        let header = decode_frame_header(&bytes).unwrap();
        assert_eq!(
            (header.flags, header.frame_num, header.last_frame_samples),
            (3, 7, 1000)
        );
        assert_eq!(header.info.unwrap().frame_samples, 4096);
        assert_eq!(header.len, bytes.len());
        assert!(check_crc(&bytes[..header.len]));
    }

    #[test]
    fn frame_header_refuses_the_cases_the_reference_refuses() {
        let plain = |flags: u64| pack(&[(16, FRAME_SYNC_ID), (3, flags), (21, 0), (24, 0)]);
        assert!(decode_frame_header(&plain(0)).is_ok());
        assert!(decode_frame_header(&plain(FRAME_FLAG_HAS_METADATA)).is_err());
        assert!(decode_frame_header(&pack(&[(16, 0x1234), (24, 0)])).is_err());
        let ok = plain(0);
        for len in 0..ok.len() {
            assert!(decode_frame_header(&ok[..len]).is_err(), "prefix {len}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = parse(&data);
            let _ = parse_streaminfo(&data);
            let _ = decode_frame_header(&data);
            let _ = check_crc(&data);
            let mut tagged = TAG.to_vec();
            tagged.extend_from_slice(&data);
            let _ = parse(&tagged);
        }

        #[test]
        fn a_parsed_header_stays_inside_the_file(data in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let mut tagged = TAG.to_vec();
            tagged.extend_from_slice(&data);
            if let Ok(header) = parse(&tagged) {
                assert!(header.extradata.end <= tagged.len());
                assert!(header.data_start <= u64::try_from(tagged.len()).unwrap());
            }
        }
    }
}
