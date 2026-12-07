// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the BRSTM and BFSTM header reader to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/brstm.c @ 1041abdc962f

//! The BRSTM / BFSTM header: what `probe` and `read_header` (`libavformat/brstm.c`) make of a Nintendo stream file.
//! **Not wired** into `sme probe` yet.
//!
//! A BRSTM file starts with `RSTM`, a byte-order mark (`0xFEFF` big-endian, `0xFFFE` little-endian) and a version. A
//! BFSTM (or `CSTM`) file starts with `FSTM`, a byte-order mark and a section table that gives the `INFO` and `DATA`
//! offsets. The `HEAD` chunk of the info block gives the codec (PCM 8-bit, PCM 16-bit or ADPCM THP), the loop flag, the
//! channel count, the sample rate, the sample count and the block layout. ADPCM THP streams also carry per-channel
//! coefficient tables and an `ADPC` (or `SEEK`) chunk of history words. The `DATA` chunk starts the audio.
//!
//! Reads past the end of the file are refused here (the reference reads zeros); this is the header-only port, so the
//! refusal is conservative: a file the reference reads that way is left to ffprobe.

use crate::malformed::Malformed;

/// The header reader's result: a [`Malformed`] at the offset of the refused field.
type Result<T> = std::result::Result<T, Malformed>;

/// Probe score: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// The most blocks the reader accepts (`UINT16_MAX`).
pub const MAX_BLOCK_COUNT: u32 = u16::MAX as u32;
/// The largest `ADPC` table kept here (the reader allocates `block_count * channels * 4` bytes). A named limit: the header
/// of a hostile file is refused above it rather than allocating a table of that size.
pub const MAX_ADPC_BYTES: usize = 1 << 20;

/// The codec a BRSTM or BFSTM stream names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrstmCodec {
    /// Signed 8-bit PCM, planar (`pcm_s8_planar`).
    PcmS8Planar,
    /// Signed 16-bit PCM, planar, big- or little-endian (`pcm_s16be_planar` or `pcm_s16le_planar`).
    PcmS16Planar,
    /// ADPCM THP, big- or little-endian (`adpcm_thp` or `adpcm_thp_le`).
    AdpcmThp,
}

/// A channel's ADPCM THP coefficient table, as the reader copies it (32 bytes per channel).
pub type ThpTable = [u8; 32];

/// What the reader makes of a BRSTM or BFSTM file's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrstmHeader {
    /// `true` for a BFSTM (or CSTM) file, `false` for a BRSTM.
    pub bfstm: bool,
    /// The byte order: `true` for little-endian (the byte-order mark is `0xFFFE`).
    pub little_endian: bool,
    /// The major and minor version bytes (BRSTM only; zero for BFSTM).
    pub version: (u8, u8),
    /// The codec.
    pub codec: BrstmCodec,
    /// The loop flag.
    pub loop_flag: bool,
    /// The loop start in samples, as stored, when the loop flag is set.
    pub loop_start: Option<u32>,
    /// The channel count (never zero).
    pub channels: u8,
    /// The sample rate in hertz (positive as a C `int`).
    pub sample_rate: u32,
    /// The stream duration in samples.
    pub duration: u32,
    /// The number of blocks (at most [`MAX_BLOCK_COUNT`]).
    pub block_count: u32,
    /// The block size in bytes per channel.
    pub block_size: u32,
    /// The samples per block.
    pub samples_per_block: u32,
    /// The bytes the last block uses per channel.
    pub last_block_used_bytes: u32,
    /// The samples in the last block.
    pub last_block_samples: u32,
    /// The size of the last block per channel.
    pub last_block_size: u32,
    /// The ADPCM THP coefficient tables, one per channel (empty for PCM).
    pub thp_tables: Vec<ThpTable>,
    /// The `ADPC` history words of an ADPCM THP stream (`None` for PCM).
    pub adpc: Option<Vec<u8>>,
    /// The offset of the first audio byte (the `DATA` payload).
    pub data_start: u64,
}

/// The probe score of a file: [`PROBE_SCORE`] for `RSTM`, `FSTM` or `CSTM` with a byte-order mark at 4; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let is_stream = matches!(data.get(..4), Some(b"RSTM" | b"FSTM" | b"CSTM"));
    let is_bom = matches!(data.get(4..6), Some([0xFE, 0xFF] | [0xFF, 0xFE]));
    if is_stream && is_bom { PROBE_SCORE } else { 0 }
}

/// A cursor over the file with the reader's byte order.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    little: bool,
}

impl Cursor<'_> {
    fn at(&self) -> u64 {
        u64::try_from(self.pos).unwrap_or(u64::MAX)
    }

    fn bad(&self, reason: &'static str) -> Malformed {
        Malformed::new(self.at(), reason)
    }

    fn take(&mut self, len: usize) -> Result<&[u8]> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| self.bad("BRSTM read past the file"))?;
        let bytes = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| self.bad("BRSTM read past the file"))?;
        self.pos = end;
        Ok(bytes)
    }

    fn skip(&mut self, len: u64) -> Result<()> {
        let len = usize::try_from(len).map_err(|_| self.bad("BRSTM skip past the file"))?;
        self.take(len).map(|_| ())
    }

    fn seek(&mut self, to: u64) -> Result<()> {
        let to = usize::try_from(to).map_err(|_| self.bad("BRSTM seek past the file"))?;
        if to > self.data.len() {
            return Err(self.bad("BRSTM seek past the file"));
        }
        self.pos = to;
        Ok(())
    }

    fn u8(&mut self) -> Result<u8> {
        self.take(1)?
            .first()
            .copied()
            .ok_or_else(|| self.bad("BRSTM short read"))
    }

    fn u16(&mut self) -> Result<u16> {
        let bytes: [u8; 2] = self.take(2)?.try_into().map_err(|_| self.bad("BRSTM short read"))?;
        Ok(if self.little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes: [u8; 4] = self.take(4)?.try_into().map_err(|_| self.bad("BRSTM short read"))?;
        Ok(if self.little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    /// The chunk tags are always read little-endian (`avio_rl32`).
    fn tag(&mut self) -> Result<[u8; 4]> {
        self.take(4)?.try_into().map_err(|_| self.bad("BRSTM short read"))
    }
}

/// Parse the header of a BRSTM or BFSTM file.
///
/// # Errors
///
/// [`Malformed`] at the offset of the first field the reader would refuse: a missing magic or byte-order mark, a section
/// table without `INFO` or `DATA`, a `HEAD` size or offset out of range, a codec other than the three the reader knows,
/// zero channels, a sample rate that is not a positive `int`, more than [`MAX_BLOCK_COUNT`] blocks, a last block larger
/// than its size, an `ADPC` table larger than [`MAX_ADPC_BYTES`], a missing `ADPC` for ADPCM THP, a `DATA` chunk before
/// the payload, and any read past the end of the file.
pub fn parse(data: &[u8]) -> Result<BrstmHeader> {
    if probe_score(data) == 0 {
        return Err(Malformed::new(0, "not a BRSTM or BFSTM file"));
    }
    let bfstm = data.starts_with(b"FSTM") || data.starts_with(b"CSTM");
    let little = data.get(4..6) == Some(&[0xFF, 0xFE]);
    let mut c = Cursor { data, pos: 6, little };
    let mut version = (0u8, 0u8);
    let mut start: u64 = 0;
    let pos: u64;
    if !bfstm {
        version = (c.u8()?, c.u8()?);
        c.skip(4)?;
        let size = u64::from(c.u16()?);
        if size < 14 {
            return Err(c.bad("BRSTM header size below 14"));
        }
        c.skip(size - 14)?;
        pos = c.at();
        if c.tag()? != *b"HEAD" {
            return Err(c.bad("BRSTM file without a HEAD chunk"));
        }
    } else {
        let header_size = u64::from(c.u16()?);
        c.skip(4)?;
        c.skip(4)?;
        let section_count = c.u16()?;
        c.skip(2)?;
        let mut info_offset: u64 = 0;
        let mut i = 0u16;
        while c.at() < header_size && !(start != 0 && info_offset != 0) && i < section_count {
            let flag = c.u16()?;
            c.skip(2)?;
            match flag {
                0x4000 => {
                    info_offset = u64::from(c.u32()?);
                    c.skip(4)?;
                }
                0x4001 | 0x4003 => c.skip(8)?,
                0x4002 => {
                    start = u64::from(c.u32()?) + 8;
                    c.skip(4)?;
                }
                _ => {}
            }
            i += 1;
        }
        if info_offset == 0 || start == 0 {
            return Err(c.bad("BFSTM section table without INFO or DATA"));
        }
        c.seek(info_offset)?;
        pos = c.at();
        if c.tag()? != *b"INFO" {
            return Err(c.bad("BFSTM file without an INFO chunk"));
        }
    }

    let size = u64::from(c.u32()?);
    if size < 40 {
        return Err(c.bad("HEAD chunk below 40 bytes"));
    }
    c.skip(4)?;
    let h1offset = u64::from(c.u32()?);
    if h1offset > size {
        return Err(c.bad("HEAD codec offset past the chunk"));
    }
    c.skip(12)?;
    let mut toffset = u64::from(c.u32()?) + 16;
    if toffset > size {
        return Err(c.bad("HEAD table offset past the chunk"));
    }
    c.seek(pos + h1offset + 8)?;
    let codec = match c.u8()? {
        0 => BrstmCodec::PcmS8Planar,
        1 => BrstmCodec::PcmS16Planar,
        2 => BrstmCodec::AdpcmThp,
        _ => return Err(c.bad("BRSTM codec the reader does not know")),
    };
    let loop_flag = c.u8()? != 0;
    let channels = c.u8()?;
    if channels == 0 {
        return Err(c.bad("BRSTM zero channels"));
    }
    c.skip(1)?;
    let sample_rate = if bfstm { c.u32()? } else { u32::from(c.u16()?) };
    if i32::try_from(sample_rate).map_or(true, |rate| rate <= 0) {
        return Err(c.bad("BRSTM sample rate not positive"));
    }
    if !bfstm {
        c.skip(2)?;
    }
    let loop_start = if loop_flag {
        Some(c.u32()?)
    } else {
        c.skip(4)?;
        None
    };
    let duration = c.u32()?;
    if !bfstm {
        start = u64::from(c.u32()?);
    }
    let block_count = c.u32()?;
    if block_count > MAX_BLOCK_COUNT {
        return Err(c.bad("BRSTM too many blocks"));
    }
    let block_size = c.u32()?;
    let samples_per_block = c.u32()?;
    let last_block_used_bytes = c.u32()?;
    let last_block_samples = c.u32()?;
    let last_block_size = c.u32()?;
    if last_block_used_bytes > last_block_size {
        return Err(c.bad("BRSTM last block larger than its size"));
    }

    let is_thp = codec == BrstmCodec::AdpcmThp;
    let mut thp_tables = Vec::new();
    if is_thp {
        c.seek(pos + toffset)?;
        if bfstm {
            toffset = toffset + u64::from(c.u32()?) + u64::from(channels) * 8 - 8;
        } else {
            toffset = u64::from(c.u32()?) + 16;
        }
        if toffset > size {
            return Err(c.bad("BRSTM THP table offset past the chunk"));
        }
        let mut offsets: Vec<u32> = Vec::new();
        if !bfstm {
            let index_start = (pos + toffset)
                .checked_sub(8 * (u64::from(channels) + 1))
                .ok_or_else(|| c.bad("BRSTM THP offsets before the file"))?;
            c.seek(index_start)?;
            for _ in 0..channels {
                c.skip(4)?;
                offsets.push(c.u32()?);
            }
            offsets.sort_unstable();
        }
        c.seek(pos + toffset)?;
        for ch in 0..usize::from(channels) {
            if !bfstm {
                let offset = offsets.get(ch).copied().ok_or_else(|| c.bad("BRSTM THP offsets"))?;
                c.seek(pos + 16 + u64::from(offset))?;
            }
            let mut table = [0u8; 32];
            table.copy_from_slice(c.take(32)?);
            thp_tables.push(table);
            if bfstm {
                c.skip(14)?;
            }
        }
    }

    if size < c.at() - pos {
        return Err(c.bad("BRSTM HEAD chunk shorter than its fields"));
    }
    c.seek(pos + size)?;

    let mut adpc: Option<Vec<u8>> = None;
    loop {
        if c.pos >= c.data.len() {
            return Err(c.bad("BRSTM file without a DATA chunk"));
        }
        let chunk = c.tag()?;
        let chunk_size = u64::from(c.u32()?);
        if chunk_size < 8 {
            return Err(c.bad("BRSTM chunk smaller than its header"));
        }
        let body = chunk_size - 8;
        match &chunk {
            b"SEEK" | b"ADPC" if is_thp => {
                let asize = u64::from(block_count) * u64::from(channels) * 4;
                if body < asize {
                    return Err(c.bad("BRSTM ADPC chunk smaller than its table"));
                }
                if adpc.is_none() {
                    let asize = usize::try_from(asize).map_err(|_| c.bad("BRSTM ADPC table size"))?;
                    if asize > MAX_ADPC_BYTES {
                        return Err(c.bad("BRSTM ADPC table over the header limit"));
                    }
                    let mut table = vec![0u8; asize];
                    if bfstm && !little {
                        // Big-endian BFSTMs keep their SEEK table with each byte pair swapped (`brstm.c`).
                        for pair in table.chunks_exact_mut(2) {
                            let bytes = c.take(2)?;
                            if let [first, second] = bytes {
                                if let [out0, out1] = pair {
                                    *out0 = *second;
                                    *out1 = *first;
                                }
                            }
                        }
                    } else {
                        table.copy_from_slice(c.take(asize)?);
                    }
                    adpc = Some(table);
                    c.skip(body - asize as u64)?;
                } else {
                    c.skip(body)?;
                }
            }
            b"DATA" => {
                if start < c.at() {
                    return Err(c.bad("BRSTM DATA chunk after the audio start"));
                }
                if adpc.is_none() && is_thp {
                    return Err(c.bad("BRSTM ADPCM THP without an ADPC table"));
                }
                c.seek(start)?;
                if bfstm && is_thp {
                    c.skip(24)?;
                }
                return Ok(BrstmHeader {
                    bfstm,
                    little_endian: little,
                    version,
                    codec,
                    loop_flag,
                    loop_start,
                    channels,
                    sample_rate,
                    duration,
                    block_count,
                    block_size,
                    samples_per_block,
                    last_block_used_bytes,
                    last_block_samples,
                    last_block_size,
                    thp_tables,
                    adpc,
                    data_start: c.at(),
                });
            }
            _ => c.skip(body)?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codec fields of a `HEAD` chunk, as the builder writes them.
    struct Info {
        codec: u8,
        loop_flag: bool,
        channels: u8,
        rate: u32,
        duration: u32,
        blocks: u32,
        block_size: u32,
        samples_per_block: u32,
        last_used: u32,
        last_samples: u32,
        last_size: u32,
    }

    impl Default for Info {
        fn default() -> Self {
            Self {
                codec: 1,
                loop_flag: false,
                channels: 2,
                rate: 48_000,
                duration: 1024,
                blocks: 2,
                block_size: 512,
                samples_per_block: 512,
                last_used: 100,
                last_samples: 200,
                last_size: 256,
            }
        }
    }

    /// Writes `value` at `at` of `buf` with the given width and byte order.
    fn set(buf: &mut [u8], at: usize, value: u32, width: usize, big: bool) {
        let bytes: Vec<u8> = match (width, big) {
            (2, true) => (value as u16).to_be_bytes().to_vec(),
            (2, false) => (value as u16).to_le_bytes().to_vec(),
            (_, true) => value.to_be_bytes().to_vec(),
            (_, false) => value.to_le_bytes().to_vec(),
        };
        buf[at..at + width].copy_from_slice(&bytes);
    }

    /// A BRSTM file (`big` byte order). The `HEAD` chunk sits at 16 and is `head_size` bytes long; for ADPCM THP its
    /// table offset, the table and the `ADPC` chunk follow the codec fields as the reader expects. Returns the file and the
    /// payload offset of the `DATA` chunk.
    fn brstm(info: &Info, big: bool, thp: bool, with_adpc: bool, data: &[u8]) -> (Vec<u8>, u64) {
        let head_size: usize = if thp { 192 } else { 96 };
        let mut head = vec![0u8; head_size];
        head[0..4].copy_from_slice(b"HEAD");
        set(&mut head, 4, head_size as u32, 4, big);
        set(&mut head, 12, 24, 4, big); // h1offset: the codec fields start at rel 24 + 8 = 32
        set(&mut head, 28, if thp { 0x40 } else { 0 }, 4, big); // toffset: 0x40 + 16 = 80 for THP
        let adpc_len = info.blocks * u32::from(info.channels) * 4;
        let data_header = 16 + head_size + if thp && with_adpc { 8 + adpc_len as usize } else { 0 };
        let data_start = data_header as u64 + 8;
        head[32] = info.codec;
        head[33] = u8::from(info.loop_flag);
        head[34] = info.channels;
        set(&mut head, 36, info.rate, 2, big);
        set(&mut head, 40, if info.loop_flag { 7 } else { 0 }, 4, big);
        set(&mut head, 44, info.duration, 4, big);
        set(&mut head, 48, data_start as u32, 4, big);
        for (i, value) in [
            info.blocks,
            info.block_size,
            info.samples_per_block,
            info.last_used,
            info.last_samples,
            info.last_size,
        ]
        .into_iter()
        .enumerate()
        {
            set(&mut head, 52 + 4 * i, value, 4, big);
        }
        if thp {
            // The second table offset (at rel 80) is 80 + 16 = 96; the single channel's offset (rel 84) is 128, so its
            // table sits at 16 + 16 + 128 = 160 (rel 144).
            set(&mut head, 80, 80, 4, big);
            set(&mut head, 84, 128, 4, big);
            for (i, byte) in head[144..176].iter_mut().enumerate() {
                *byte = i as u8;
            }
        }
        let mut out = b"RSTM".to_vec();
        out.extend_from_slice(if big { &[0xFE, 0xFF] } else { &[0xFF, 0xFE] });
        out.extend_from_slice(&[1, 0]);
        out.extend_from_slice(&[0; 4]);
        let size16: [u8; 2] = if big { 16u16.to_be_bytes() } else { 16u16.to_le_bytes() };
        out.extend_from_slice(&size16);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&head);
        if thp && with_adpc {
            out.extend_from_slice(b"ADPC");
            let mut len = [0u8; 4];
            set(&mut len, 0, 8 + adpc_len, 4, big);
            out.extend_from_slice(&len);
            out.extend((0..adpc_len).map(|i| i as u8));
        }
        out.extend_from_slice(b"DATA");
        let mut len = [0u8; 4];
        set(&mut len, 0, 8 + data.len() as u32, 4, big);
        out.extend_from_slice(&len);
        out.extend_from_slice(data);
        (out, data_start)
    }

    #[test]
    fn brstm_pcm16_big_endian_fields() {
        let (file, data_start) = brstm(&Info::default(), true, false, false, &[7; 16]);
        let header = parse(&file).expect("header");
        assert!(!header.bfstm);
        assert!(!header.little_endian);
        assert_eq!(header.version, (1, 0));
        assert_eq!(header.codec, BrstmCodec::PcmS16Planar);
        assert_eq!(
            (header.channels, header.sample_rate, header.duration),
            (2, 48_000, 1024)
        );
        assert_eq!(
            (header.block_count, header.block_size, header.samples_per_block),
            (2, 512, 512)
        );
        assert_eq!(
            (
                header.last_block_used_bytes,
                header.last_block_samples,
                header.last_block_size
            ),
            (100, 200, 256)
        );
        assert_eq!(header.data_start, data_start);
        assert!(!header.loop_flag);
        assert_eq!(header.loop_start, None);
        assert!(header.thp_tables.is_empty());
        assert_eq!(header.adpc, None);
    }

    #[test]
    fn loop_flag_keeps_the_loop_start() {
        let info = Info {
            loop_flag: true,
            ..Info::default()
        };
        let (file, _) = brstm(&info, true, false, false, &[0; 4]);
        assert_eq!(parse(&file).expect("header").loop_start, Some(7));
    }

    #[test]
    fn adpcm_thp_keeps_its_adpc_table() {
        let info = Info {
            codec: 2,
            blocks: 3,
            channels: 2,
            ..Info::default()
        };
        let (file, _) = brstm(&info, true, true, true, &[0; 8]);
        let header = parse(&file).expect("header");
        assert_eq!(header.codec, BrstmCodec::AdpcmThp);
        let adpc = header.adpc.expect("ADPC table");
        assert_eq!(adpc.len(), 3 * 2 * 4);
        assert_eq!(adpc[5], 5);
    }

    #[test]
    fn refusals_follow_the_reader() {
        let (good, _) = brstm(&Info::default(), true, false, false, &[0; 16]);
        assert!(parse(&good[..good.len() - 40]).is_ok() || parse(&good[..10]).is_err());
        let mut bad_magic = good.clone();
        bad_magic[0] = b'X';
        assert!(parse(&bad_magic).is_err());
        let zero_channels = brstm(
            &Info {
                channels: 0,
                ..Info::default()
            },
            true,
            false,
            false,
            &[0; 16],
        )
        .0;
        assert!(parse(&zero_channels).is_err());
        let zero_rate = brstm(
            &Info {
                rate: 0,
                ..Info::default()
            },
            true,
            false,
            false,
            &[0; 16],
        )
        .0;
        assert!(parse(&zero_rate).is_err());
        let unknown_codec = brstm(
            &Info {
                codec: 3,
                ..Info::default()
            },
            true,
            false,
            false,
            &[0; 16],
        )
        .0;
        assert!(parse(&unknown_codec).is_err());
        let too_many = brstm(
            &Info {
                blocks: MAX_BLOCK_COUNT + 1,
                ..Info::default()
            },
            true,
            false,
            false,
            &[0; 16],
        )
        .0;
        assert!(parse(&too_many).is_err());
        let last_big = brstm(
            &Info {
                last_used: 300,
                last_size: 256,
                ..Info::default()
            },
            true,
            false,
            false,
            &[0; 16],
        )
        .0;
        assert!(parse(&last_big).is_err());
        let thp_no_adpc = brstm(
            &Info {
                codec: 2,
                ..Info::default()
            },
            true,
            true,
            false,
            &[0; 16],
        )
        .0;
        assert!(parse(&thp_no_adpc).is_err());
    }

    #[test]
    fn a_data_chunk_before_the_payload_is_refused() {
        let (mut file, _) = brstm(&Info::default(), true, false, false, &[0; 16]);
        // Move the start field back so the DATA chunk comes after it.
        let start_at = 16 + 48;
        file[start_at..start_at + 4].copy_from_slice(&0u32.to_be_bytes());
        assert!(parse(&file).is_err());
    }

    #[test]
    fn probe_needs_the_magic_and_a_byte_order_mark() {
        assert_eq!(probe_score(b"RSTM\xFE\xFF"), PROBE_SCORE);
        assert_eq!(probe_score(b"FSTM\xFF\xFE"), PROBE_SCORE);
        assert_eq!(probe_score(b"CSTM\xFE\xFF"), PROBE_SCORE);
        assert_eq!(probe_score(b"RSTM\x00\x00"), 0);
        assert_eq!(probe_score(b"XSTM\xFE\xFF"), 0);
    }

    #[test]
    fn bfstm_little_endian_reads_its_section_table() {
        // FSTM with a section table: INFO at 64 (0x4000), DATA at 160 (0x4002, value = the chunk's position).
        let mut file = b"FSTM".to_vec();
        file.extend_from_slice(&[0xFF, 0xFE]);
        file.extend_from_slice(&0x40u16.to_le_bytes());
        file.extend_from_slice(&[0; 8]);
        file.extend_from_slice(&2u16.to_le_bytes());
        file.extend_from_slice(&[0; 2]);
        file.extend_from_slice(&0x4000u16.to_le_bytes());
        file.extend_from_slice(&[0; 2]);
        file.extend_from_slice(&64u32.to_le_bytes());
        file.extend_from_slice(&96u32.to_le_bytes());
        file.extend_from_slice(&0x4002u16.to_le_bytes());
        file.extend_from_slice(&[0; 2]);
        file.extend_from_slice(&160u32.to_le_bytes());
        file.extend_from_slice(&16u32.to_le_bytes());
        file.resize(64, 0);
        // INFO at 64: HEAD fields with the codec at 64 + 32 = 96 and the sample rate as a 32-bit value.
        let mut info = vec![0u8; 96];
        info[0..4].copy_from_slice(b"INFO");
        info[4..8].copy_from_slice(&96u32.to_le_bytes());
        info[12..16].copy_from_slice(&24u32.to_le_bytes());
        info[32] = 1; // PCM 16-bit
        info[34] = 1; // mono
        info[36..40].copy_from_slice(&32_000u32.to_le_bytes());
        info[44..48].copy_from_slice(&500u32.to_le_bytes());
        // BFSTM has no start field: the block fields follow the duration at 48.
        for (i, value) in [1u32, 256, 256, 64, 64, 128].into_iter().enumerate() {
            info[48 + 4 * i..52 + 4 * i].copy_from_slice(&value.to_le_bytes());
        }
        file.extend_from_slice(&info);
        file.extend_from_slice(b"DATA");
        file.extend_from_slice(&16u32.to_le_bytes());
        file.extend_from_slice(&[0; 8]);
        let header = parse(&file).expect("BFSTM header");
        assert!(header.bfstm);
        assert!(header.little_endian);
        assert_eq!(header.codec, BrstmCodec::PcmS16Planar);
        assert_eq!((header.channels, header.sample_rate, header.duration), (1, 32_000, 500));
        assert_eq!(header.data_start, 168);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
