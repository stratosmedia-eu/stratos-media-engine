// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2003 Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: ported to Rust, own bit reader with bounds checks, typed errors, 2026-10-30.
// Derived from: ffmpeg/libavcodec/ac3_parser.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3_parser_internal.h @ 1041abdc962f
//! The complete AC-3 / E-AC-3 frame header: synchronisation information and bit stream information up to the fields
//! the decoder needs before the first audio block (`ff_ac3_parse_header`, `AC3HeaderInfo`). The probe's lighter
//! reader is `crate::ac3_header`; the two agree on every field they share (tested on the corpus).

use super::defs::{
    AC3_BLOCK_SIZE, AC3_MAX_BLOCKS, ChannelMode, DSURMOD_NOTINDICATED, EAC3_MAX_CHANNELS, EAC3_SR_CODE_REDUCED,
    Eac3FrameType,
};
use super::tab::{
    BITRATE_TAB, CHANNEL_LAYOUT_TAB, CHANNELS_TAB, EAC3_CUSTOM_CHANNEL_MAP_LOCATIONS, FRAME_SIZE_TAB, SAMPLE_RATE_TAB,
};
use std::fmt;

/// Smallest possible frame header in bytes (`AC3_HEADER_SIZE`).
pub const AC3_HEADER_SIZE: usize = 7;
/// Audio blocks per frame by the E-AC-3 `numblkscod` (`eac3_blocks`).
const EAC3_BLOCKS: [u8; 4] = [1, 2, 3, 6];
/// Center mix levels (index into the gain table) by `cmixlev` (A/52 section 5.4.2.4).
const CENTER_LEVELS: [u8; 4] = [4, 5, 6, 5];
/// Surround mix levels (index into the gain table) by `surmixlev` (A/52 section 5.4.2.5).
const SURROUND_LEVELS: [u8; 4] = [4, 6, 7, 6];
/// Bit stream ids up to this one are plain AC-3, above it E-AC-3.
const MAX_AC3_BSID: u8 = 10;
/// Highest bit stream id the parser accepts.
const MAX_BSID: u8 = 16;
/// Highest frame size code (A/52 Table 5.18 has 38 rows).
const MAX_FRAME_SIZE_CODE: u8 = 37;
/// The `bsid` that selects the alternate bit stream syntax of AC-3.
const BSID_ALTERNATE: u8 = 6;
/// The synchronisation word.
const SYNC_WORD: u16 = 0x0B77;

/// Why a frame header was refused (`AC3ParseError`, plus truncation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderError {
    /// No `0x0B77` synchronisation word (`AC3_PARSE_ERROR_SYNC`).
    Sync,
    /// Bit stream id above 16 (`AC3_PARSE_ERROR_BSID`).
    Bsid,
    /// Reserved sample rate code (`AC3_PARSE_ERROR_SAMPLE_RATE`).
    SampleRate,
    /// Frame size code or size not possible (`AC3_PARSE_ERROR_FRAME_SIZE`).
    FrameSize,
    /// Reserved frame type or a substream this parser does not handle (`AC3_PARSE_ERROR_FRAME_TYPE`).
    FrameType,
    /// More than 16 channels from the custom channel map (`AC3_PARSE_ERROR_CHANNEL_MAP`).
    ChannelMap,
    /// The data ends before the header does.
    Truncated,
}

impl HeaderError {
    /// FFmpeg's numeric code for the error (`AC3_PARSE_ERROR_*`); `Truncated` has none in FFmpeg and gives
    /// `AVERROR_INVALIDDATA` as FFmpeg's `init_get_bits8` caller would.
    pub const fn ffmpeg_code(self) -> i32 {
        match self {
            Self::Sync => -0x1030c0a,
            Self::Bsid => -0x2030c0a,
            Self::SampleRate => -0x3030c0a,
            Self::FrameSize => -0x4030c0a,
            Self::FrameType => -0x5030c0a,
            Self::ChannelMap => -0x7030c0a,
            Self::Truncated => -0x41444e49, // AVERROR_INVALIDDATA = FFERRTAG('I','N','D','A')
        }
    }
}

impl fmt::Display for HeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Sync => "missing AC-3 sync word",
            Self::Bsid => "bit stream id above 16",
            Self::SampleRate => "reserved sample rate code",
            Self::FrameSize => "frame size not possible",
            Self::FrameType => "reserved or unsupported E-AC-3 frame type",
            Self::ChannelMap => "custom channel map names more than 16 channels",
            Self::Truncated => "AC-3 header is truncated",
        })
    }
}

impl std::error::Error for HeaderError {}

/// Coded AC-3 or E-AC-3 header values and the values derived from them (`AC3HeaderInfo`). Defaults are the ones the C
/// code sets before parsing: six blocks, centre mix level 5 (-4.5 dB), surround mix level 6 (-6 dB), no bit rate code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameHeader {
    /// Synchronisation word, always `0x0B77` after a successful parse.
    pub sync_word: u16,
    /// First CRC word (zero for E-AC-3).
    pub crc1: u16,
    /// Sample rate code (`fscod`); 3 means the reduced E-AC-3 rates.
    pub sr_code: u8,
    /// Bit stream id: 0..=10 AC-3, 11..=16 E-AC-3.
    pub bitstream_id: u8,
    /// Bit stream mode (`bsmod`).
    pub bitstream_mode: u8,
    /// Audio coding mode (`acmod`).
    pub channel_mode: u8,
    /// Low-frequency effects channel present.
    pub lfe_on: bool,
    /// E-AC-3 frame type; plain AC-3 frames report [`Eac3FrameType::Ac3Convert`] like FFmpeg.
    pub frame_type: Eac3FrameType,
    /// Substream identification.
    pub substream_id: u8,
    /// Center mix level (index into [`super::tab::GAIN_LEVELS`]).
    pub center_mix_level: u8,
    /// Surround mix level (index into [`super::tab::GAIN_LEVELS`]).
    pub surround_mix_level: u8,
    /// A dependent substream carries a custom channel map.
    pub channel_map_present: bool,
    /// The 16-bit custom channel map of a dependent substream.
    pub channel_map: u16,
    /// Audio blocks in the frame (1, 2, 3 or 6).
    pub num_blocks: u8,
    /// Dolby Surround mode.
    pub dolby_surround_mode: u8,
    /// Shift of the sample rate and bit rate for low-rate bit stream ids (0..=2).
    pub sr_shift: u8,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Bit rate in bits per second.
    pub bit_rate: u32,
    /// Channel count including the LFE channel (without dependent channels).
    pub channels: u8,
    /// Frame size in bytes.
    pub frame_size: u16,
    /// Speaker mask (`AV_CH_*`) of the frame's channels.
    pub channel_layout: u64,
    /// AC-3 bit rate code (`frmsizecod >> 1`), -1 for E-AC-3.
    pub ac3_bit_rate_code: i8,
    /// Dialogue normalisation (negative dB), one per programme in dual mono.
    pub dialog_normalization: [i8; 2],
    /// Compression gain word present.
    pub compression_exists: [bool; 2],
    /// Heavy dynamic range compression word.
    pub heavy_dynamic_range: [u8; 2],
    /// Center mix level for Lt/Rt.
    pub center_mix_level_ltrt: u8,
    /// Surround mix level for Lt/Rt.
    pub surround_mix_level_ltrt: u8,
    /// Dolby Headphone mode.
    pub dolby_headphone_mode: u8,
    /// Dolby Surround EX mode.
    pub dolby_surround_ex_mode: u8,
    /// LFE mix level present.
    pub lfe_mix_level_exists: bool,
    /// LFE mix level.
    pub lfe_mix_level: u8,
    /// Preferred stereo downmix mode.
    pub preferred_downmix: u8,
    /// E-AC-3 extension type A flag (Atmos-capable stream).
    pub eac3_extension_type_a: bool,
    /// Complexity index of extension type A.
    pub complexity_index_type_a: u8,
    /// Bits of the frame the parse consumed (`get_bits_count`).
    pub bits_read: usize,
}

impl FrameHeader {
    /// The audio coding mode as an enum.
    pub fn mode(&self) -> Option<ChannelMode> {
        ChannelMode::from_code(self.channel_mode)
    }
}

/// MSB-first bit reader over a byte slice; every read is bounds-checked and failing gives [`HeaderError::Truncated`].
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// Reads up to 32 bits.
    fn bits(&mut self, count: usize) -> Result<u32, HeaderError> {
        let end = self.pos.checked_add(count).ok_or(HeaderError::Truncated)?;
        if count > 32 || end > self.data.len().saturating_mul(8) {
            return Err(HeaderError::Truncated);
        }
        let mut value = 0_u32;
        for bit in self.pos..end {
            let byte = self.data.get(bit / 8).ok_or(HeaderError::Truncated)?;
            value = (value << 1) | u32::from((byte >> (7 - bit % 8)) & 1);
        }
        self.pos = end;
        Ok(value)
    }

    /// Reads up to 8 bits as a byte.
    fn byte(&mut self, count: usize) -> Result<u8, HeaderError> {
        u8::try_from(self.bits(count)?).map_err(|_| HeaderError::Truncated)
    }

    fn flag(&mut self) -> Result<bool, HeaderError> {
        Ok(self.bits(1)? != 0)
    }

    fn skip(&mut self, count: usize) -> Result<(), HeaderError> {
        let end = self.pos.checked_add(count).ok_or(HeaderError::Truncated)?;
        if end > self.data.len().saturating_mul(8) {
            return Err(HeaderError::Truncated);
        }
        self.pos = end;
        Ok(())
    }

    /// The next `count` bits without consuming them.
    fn peek(&self, count: usize) -> Result<u32, HeaderError> {
        let mut copy = BitReader {
            data: self.data,
            pos: self.pos,
        };
        copy.bits(count)
    }
}

/// Finds the synchronisation word in a buffer that may be byte swapped (`ff_ac3_find_syncword`): the offset of the
/// first `0x0B77` or `0x770B` at an even-aligned pair, or `None`.
pub fn find_syncword(buf: &[u8]) -> Option<usize> {
    const XOR: u8 = 0x77 ^ 0x0B;
    let mut i = 1;
    while i < buf.len() {
        let here = *buf.get(i)?;
        if here == 0x77 || here == 0x0B {
            let before = buf.get(i - 1).copied()?;
            if here ^ before == XOR {
                return Some(i - 1);
            }
            if buf.get(i + 1).is_some_and(|&after| here ^ after == XOR) {
                return Some(i);
            }
        }
        i += 2;
    }
    None
}

/// Clips a 3-bit mix level code to 3..=7 like `av_clip(x, 3, 7)`.
fn clip_mix_level(code: u32) -> u8 {
    u8::try_from(code.clamp(3, 7)).unwrap_or(7)
}

/// Parses the frame header from the start of `data` (`ff_ac3_parse_header`).
///
/// # Errors
/// [`HeaderError`] for a missing sync word, a reserved code, an impossible size or too few bytes.
pub fn parse_header(data: &[u8]) -> Result<FrameHeader, HeaderError> {
    let mut r = BitReader::new(data);
    let mut hdr = FrameHeader {
        sync_word: 0,
        crc1: 0,
        sr_code: 0,
        bitstream_id: 0,
        bitstream_mode: 0,
        channel_mode: 0,
        lfe_on: false,
        frame_type: Eac3FrameType::Independent,
        substream_id: 0,
        center_mix_level: 5,
        surround_mix_level: 6,
        channel_map_present: false,
        channel_map: 0,
        num_blocks: 6,
        dolby_surround_mode: DSURMOD_NOTINDICATED,
        sr_shift: 0,
        sample_rate: 0,
        bit_rate: 0,
        channels: 0,
        frame_size: 0,
        channel_layout: 0,
        ac3_bit_rate_code: -1,
        dialog_normalization: [0; 2],
        compression_exists: [false; 2],
        heavy_dynamic_range: [0; 2],
        center_mix_level_ltrt: 0,
        surround_mix_level_ltrt: 0,
        dolby_headphone_mode: 0,
        dolby_surround_ex_mode: 0,
        lfe_mix_level_exists: false,
        lfe_mix_level: 0,
        preferred_downmix: 0,
        eac3_extension_type_a: false,
        complexity_index_type_a: 0,
        bits_read: 0,
    };

    hdr.sync_word = u16::try_from(r.bits(16)?).map_err(|_| HeaderError::Sync)?;
    if hdr.sync_word != SYNC_WORD {
        return Err(HeaderError::Sync);
    }

    // read ahead to bsid to distinguish between AC-3 and E-AC-3
    hdr.bitstream_id = u8::try_from(r.peek(29)? & 0x1F).map_err(|_| HeaderError::Bsid)?;
    if hdr.bitstream_id > MAX_BSID {
        return Err(HeaderError::Bsid);
    }

    if hdr.bitstream_id <= MAX_AC3_BSID {
        parse_ac3(&mut r, &mut hdr)?;
    } else {
        parse_eac3_syncinfo(&mut r, &mut hdr)?;
    }

    let layout = CHANNEL_LAYOUT_TAB
        .get(usize::from(hdr.channel_mode))
        .copied()
        .ok_or(HeaderError::Truncated)?;
    hdr.channel_layout = u64::from(layout) | if hdr.lfe_on { 1 << 3 } else { 0 };
    hdr.bits_read = r.pos;
    Ok(hdr)
}

fn channels_for(mode: u8, lfe: bool) -> Result<u8, HeaderError> {
    let base = CHANNELS_TAB
        .get(usize::from(mode))
        .copied()
        .ok_or(HeaderError::Truncated)?;
    Ok(base + u8::from(lfe))
}

/// The plain AC-3 branch of `ff_ac3_parse_header`, then `ac3_parse_header` (the rest of the BSI).
fn parse_ac3(r: &mut BitReader<'_>, hdr: &mut FrameHeader) -> Result<(), HeaderError> {
    hdr.crc1 = u16::try_from(r.bits(16)?).map_err(|_| HeaderError::Truncated)?;
    hdr.sr_code = r.byte(2)?;
    if hdr.sr_code == 3 {
        return Err(HeaderError::SampleRate);
    }

    let frame_size_code = r.byte(6)?;
    if frame_size_code > MAX_FRAME_SIZE_CODE {
        return Err(HeaderError::FrameSize);
    }
    let bit_rate_code = frame_size_code >> 1;
    hdr.ac3_bit_rate_code = i8::try_from(bit_rate_code).map_err(|_| HeaderError::FrameSize)?;

    r.skip(5)?; // bsid, already read
    hdr.bitstream_mode = r.byte(3)?;
    hdr.channel_mode = r.byte(3)?;
    if hdr.channel_mode == ChannelMode::Stereo.code() {
        hdr.dolby_surround_mode = r.byte(2)?;
    } else {
        if hdr.channel_mode & 1 != 0 && hdr.channel_mode != ChannelMode::Mono.code() {
            let code = usize::from(r.byte(2)?);
            hdr.center_mix_level = CENTER_LEVELS.get(code).copied().ok_or(HeaderError::Truncated)?;
        }
        if hdr.channel_mode & 4 != 0 {
            let code = usize::from(r.byte(2)?);
            hdr.surround_mix_level = SURROUND_LEVELS.get(code).copied().ok_or(HeaderError::Truncated)?;
        }
    }
    hdr.lfe_on = r.flag()?;

    hdr.sr_shift = hdr.bitstream_id.max(8) - 8;
    let rate = SAMPLE_RATE_TAB
        .get(usize::from(hdr.sr_code))
        .copied()
        .ok_or(HeaderError::SampleRate)?;
    hdr.sample_rate = rate >> hdr.sr_shift;
    let kbps = BITRATE_TAB
        .get(usize::from(bit_rate_code))
        .copied()
        .ok_or(HeaderError::FrameSize)?;
    hdr.bit_rate = (u32::from(kbps) * 1000) >> hdr.sr_shift;
    hdr.channels = channels_for(hdr.channel_mode, hdr.lfe_on)?;
    let words = FRAME_SIZE_TAB
        .get(usize::from(frame_size_code))
        .and_then(|row| row.get(usize::from(hdr.sr_code)))
        .copied()
        .ok_or(HeaderError::FrameSize)?;
    hdr.frame_size = words * 2;
    hdr.frame_type = Eac3FrameType::Ac3Convert;
    hdr.substream_id = 0;

    parse_ac3_bsi(r, hdr)
}

/// `ac3_parse_header`: the bit stream information of a plain AC-3 frame after the LFE flag.
fn parse_ac3_bsi(r: &mut BitReader<'_>, hdr: &mut FrameHeader) -> Result<(), HeaderError> {
    // read the rest of the bsi. read twice for dual mono mode.
    for i in 0..programmes(hdr.channel_mode) {
        set(
            &mut hdr.dialog_normalization,
            i,
            -i8::try_from(r.bits(5)?).map_err(|_| HeaderError::Truncated)?,
        )?;
        let compression = r.flag()?;
        set(&mut hdr.compression_exists, i, compression)?;
        if compression {
            set(&mut hdr.heavy_dynamic_range, i, r.byte(8)?)?;
        }
        if r.flag()? {
            r.skip(8)?; // language code
        }
        if r.flag()? {
            r.skip(7)?; // audio production information
        }
    }

    r.skip(2)?; // copyright bit and original bitstream bit

    // skip the timecodes or parse the Alternate Bit Stream Syntax
    if hdr.bitstream_id != BSID_ALTERNATE {
        if r.flag()? {
            r.skip(14)?; // timecode1
        }
        if r.flag()? {
            r.skip(14)?; // timecode2
        }
    } else {
        if r.flag()? {
            hdr.preferred_downmix = r.byte(2)?;
            hdr.center_mix_level_ltrt = r.byte(3)?;
            hdr.surround_mix_level_ltrt = clip_mix_level(r.bits(3)?);
            hdr.center_mix_level = r.byte(3)?;
            hdr.surround_mix_level = clip_mix_level(r.bits(3)?);
        }
        if r.flag()? {
            hdr.dolby_surround_ex_mode = r.byte(2)?;
            hdr.dolby_headphone_mode = r.byte(2)?;
            r.skip(10)?; // adconvtyp (1), xbsi2 (8), encinfo (1)
        }
    }

    // skip additional bitstream info
    if r.flag()? {
        let count = r.bits(6)?;
        r.skip((usize::try_from(count).map_err(|_| HeaderError::Truncated)? + 1) * 8)?;
    }
    Ok(())
}

/// Number of programmes coded in the BSI: two for dual mono, otherwise one.
fn programmes(channel_mode: u8) -> usize {
    if channel_mode == 0 { 2 } else { 1 }
}

fn set<T>(array: &mut [T; 2], index: usize, value: T) -> Result<(), HeaderError> {
    *array.get_mut(index).ok_or(HeaderError::Truncated)? = value;
    Ok(())
}

/// The E-AC-3 branch of `ff_ac3_parse_header`, then `eac3_parse_header`.
fn parse_eac3_syncinfo(r: &mut BitReader<'_>, hdr: &mut FrameHeader) -> Result<(), HeaderError> {
    hdr.crc1 = 0;
    hdr.frame_type = Eac3FrameType::from_code(r.byte(2)?).ok_or(HeaderError::FrameType)?;
    if hdr.frame_type == Eac3FrameType::Reserved {
        return Err(HeaderError::FrameType);
    }

    hdr.substream_id = r.byte(3)?;

    let frame_size = (r.bits(11)? + 1) << 1;
    if frame_size < AC3_HEADER_SIZE as u32 {
        return Err(HeaderError::FrameSize);
    }
    hdr.frame_size = u16::try_from(frame_size).map_err(|_| HeaderError::FrameSize)?;

    hdr.sr_code = r.byte(2)?;
    if hdr.sr_code == EAC3_SR_CODE_REDUCED {
        let sr_code2 = usize::from(r.byte(2)?);
        if sr_code2 == 3 {
            return Err(HeaderError::SampleRate);
        }
        hdr.sample_rate = SAMPLE_RATE_TAB.get(sr_code2).copied().ok_or(HeaderError::SampleRate)? / 2;
        hdr.sr_shift = 1;
    } else {
        let code = usize::from(r.byte(2)?);
        hdr.num_blocks = EAC3_BLOCKS.get(code).copied().ok_or(HeaderError::Truncated)?;
        hdr.sample_rate = SAMPLE_RATE_TAB
            .get(usize::from(hdr.sr_code))
            .copied()
            .ok_or(HeaderError::SampleRate)?;
        hdr.sr_shift = 0;
    }

    hdr.channel_mode = r.byte(3)?;
    hdr.lfe_on = r.flag()?;

    let samples = u64::from(hdr.num_blocks) * AC3_BLOCK_SIZE as u64;
    hdr.bit_rate = u32::try_from(8 * u64::from(hdr.frame_size) * u64::from(hdr.sample_rate) / samples)
        .map_err(|_| HeaderError::FrameSize)?;
    hdr.channels = channels_for(hdr.channel_mode, hdr.lfe_on)?;

    parse_eac3_bsi(r, hdr)
}

/// `eac3_parse_header`: the bit stream information of an E-AC-3 frame after the LFE flag.
fn parse_eac3_bsi(r: &mut BitReader<'_>, hdr: &mut FrameHeader) -> Result<(), HeaderError> {
    if hdr.frame_type == Eac3FrameType::Reserved || hdr.substream_id != 0 {
        return Err(HeaderError::FrameType);
    }

    r.skip(5)?; // bitstream id

    // volume control params
    for i in 0..programmes(hdr.channel_mode) {
        set(
            &mut hdr.dialog_normalization,
            i,
            -i8::try_from(r.bits(5)?).map_err(|_| HeaderError::Truncated)?,
        )?;
        let compression = r.flag()?;
        set(&mut hdr.compression_exists, i, compression)?;
        if compression {
            set(&mut hdr.heavy_dynamic_range, i, r.byte(8)?)?;
        }
    }

    // dependent stream channel map
    if hdr.frame_type == Eac3FrameType::Dependent {
        hdr.channel_map_present = r.flag()?;
        if hdr.channel_map_present {
            let channel_map = u16::try_from(r.bits(16)?).map_err(|_| HeaderError::ChannelMap)?;
            let mut layout = 0_u64;
            for (i, &(_, mask)) in EAC3_CUSTOM_CHANNEL_MAP_LOCATIONS.iter().enumerate() {
                if channel_map & (1 << (EAC3_MAX_CHANNELS - i - 1)) != 0 {
                    layout |= mask;
                }
            }
            if layout.count_ones() as usize > EAC3_MAX_CHANNELS {
                return Err(HeaderError::ChannelMap);
            }
            hdr.channel_map = channel_map;
        }
    }

    // mixing metadata
    if r.flag()? {
        // center and surround mix levels
        if hdr.channel_mode > ChannelMode::Stereo.code() {
            hdr.preferred_downmix = r.byte(2)?;
            if hdr.channel_mode & 1 != 0 {
                // if three front channels exist
                hdr.center_mix_level_ltrt = r.byte(3)?;
                hdr.center_mix_level = r.byte(3)?;
            }
            if hdr.channel_mode & 4 != 0 {
                // if a surround channel exists
                hdr.surround_mix_level_ltrt = clip_mix_level(r.bits(3)?);
                hdr.surround_mix_level = clip_mix_level(r.bits(3)?);
            }
        }

        // lfe mix level
        if hdr.lfe_on {
            hdr.lfe_mix_level_exists = r.flag()?;
            if hdr.lfe_mix_level_exists {
                hdr.lfe_mix_level = r.byte(5)?;
            }
        }

        // info for mixing with other streams and substreams
        if hdr.frame_type == Eac3FrameType::Independent {
            for _ in 0..programmes(hdr.channel_mode) {
                if r.flag()? {
                    r.skip(6)?; // program scale factor
                }
            }
            if r.flag()? {
                r.skip(6)?; // external program scale factor
            }
            // skip mixing parameter data
            match r.bits(2)? {
                1 => r.skip(5)?,
                2 => r.skip(12)?,
                3 => {
                    let mix_data_size = (usize::try_from(r.bits(5)?).map_err(|_| HeaderError::Truncated)? + 2) << 3;
                    r.skip(mix_data_size)?;
                }
                _ => {}
            }
            // skip pan information for mono or dual mono source
            if hdr.channel_mode < ChannelMode::Stereo.code() {
                for _ in 0..programmes(hdr.channel_mode) {
                    if r.flag()? {
                        // not in the ATSC A/52B specification; ETSI TS 102 366 V1.1.1 section E.1.3.1.25
                        r.skip(8)?; // pan mean direction index
                        r.skip(6)?; // reserved paninfo bits
                    }
                }
            }
            // skip mixing configuration information
            if r.flag()? {
                for _ in 0..hdr.num_blocks {
                    if hdr.num_blocks == 1 || r.flag()? {
                        r.skip(5)?;
                    }
                }
            }
        }
    }

    // informational metadata
    if r.flag()? {
        hdr.bitstream_mode = r.byte(3)?;
        r.skip(2)?; // copyright bit and original bitstream bit
        if hdr.channel_mode == ChannelMode::Stereo.code() {
            hdr.dolby_surround_mode = r.byte(2)?;
            hdr.dolby_headphone_mode = r.byte(2)?;
        }
        if hdr.channel_mode >= ChannelMode::TwoFrontTwoRear.code() {
            hdr.dolby_surround_ex_mode = r.byte(2)?;
        }
        for _ in 0..programmes(hdr.channel_mode) {
            if r.flag()? {
                r.skip(8)?; // mix level, room type, and A/D converter type
            }
        }
        if hdr.sr_code != EAC3_SR_CODE_REDUCED {
            r.skip(1)?; // source sample rate code
        }
    }

    // converter synchronization flag: with fewer than six blocks this bit should be on once every 6 blocks to
    // indicate the start of a frame set (RFC 4598, section 2.1.3)
    if hdr.frame_type == Eac3FrameType::Independent && usize::from(hdr.num_blocks) != AC3_MAX_BLOCKS {
        r.skip(1)?;
    }

    // original frame size code if this stream was converted from AC-3
    if hdr.frame_type == Eac3FrameType::Ac3Convert && (usize::from(hdr.num_blocks) == AC3_MAX_BLOCKS || r.flag()?) {
        r.skip(6)?; // frame size code
    }

    // additional bitstream info
    if r.flag()? {
        let addbsil = r.bits(6)?;
        let mut i = 0;
        while i < addbsil + 1 {
            if i == 0 {
                // In this 8 bit chunk, the LSB is equal to flag_ec3_extension_type_a which can be used to detect
                // Atmos presence
                r.skip(7)?;
                hdr.eac3_extension_type_a = r.flag()?;
                if hdr.eac3_extension_type_a {
                    hdr.complexity_index_type_a = r.byte(8)?;
                    i += 1;
                }
            } else {
                r.skip(8)?; // additional bit stream info
            }
            i += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_syncword_matches_the_c_loop() {
        assert_eq!(find_syncword(&[0x0b, 0x77, 0, 0]), Some(0));
        assert_eq!(find_syncword(&[0x77, 0x0b, 0, 0]), Some(0));
        assert_eq!(find_syncword(&[0, 0, 0x0b, 0x77, 0]), Some(2));
        assert_eq!(find_syncword(&[1, 2, 3, 4]), None);
        assert_eq!(find_syncword(&[]), None);
        assert_eq!(find_syncword(&[0x0b]), None);
    }

    #[test]
    fn parse_header_refuses_what_ffmpeg_refuses() {
        assert_eq!(parse_header(&[]), Err(HeaderError::Truncated));
        assert_eq!(parse_header(&[0x0b, 0x76, 0, 0, 0, 0, 0, 0]), Err(HeaderError::Sync));
        // bsid 17 (0b10001 << 3 in byte 5)
        assert_eq!(
            parse_header(&[0x0b, 0x77, 0, 0, 0, 17 << 3, 0, 0]),
            Err(HeaderError::Bsid)
        );
        // AC-3, fscod 3
        assert_eq!(
            parse_header(&[0x0b, 0x77, 0, 0, 0xc0, 8 << 3, 0, 0]),
            Err(HeaderError::SampleRate)
        );
        // AC-3, frmsizecod 38
        assert_eq!(
            parse_header(&[0x0b, 0x77, 0, 0, 38, 8 << 3, 0, 0]),
            Err(HeaderError::FrameSize)
        );
        // E-AC-3, strmtyp 3
        assert_eq!(
            parse_header(&[0x0b, 0x77, 0xc0, 0, 0, 16 << 3, 0, 0]),
            Err(HeaderError::FrameType)
        );
    }

    #[test]
    fn ffmpeg_error_codes_are_the_c_values() {
        assert_eq!(HeaderError::Sync.ffmpeg_code(), -0x1030c0a);
        assert_eq!(HeaderError::ChannelMap.ffmpeg_code(), -0x7030c0a);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..96)) {
            let _ = parse_header(&bytes);
            let mut synced = vec![0x0b, 0x77];
            synced.extend_from_slice(&bytes);
            let _ = parse_header(&synced);
        }
    }
}
