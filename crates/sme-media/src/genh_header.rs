// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the GENH header reader to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/genh.c @ 1041abdc962f

//! The GENH header: what `genh_probe` and `genh_read_header` (`libavformat/genh.c`) make of a `GENH` file. **Not wired**
//! into `sme probe` yet.
//!
//! The fixed part is 60 little-endian 32-bit fields after the `GENH` magic: the channel count, the interleave size, the sample
//! rate, a skipped word, the duration, the codec number, the start offset, the header size, two coefficient offsets (ADPCM
//! THP), the DSP interleave type, the coefficient type and two split-coefficient words. The codec number selects the codec
//! (PSX, IMA WAV, DTK, PCM 16 and 8 bit, SDX2, IMA WS, AICA, THP, PCM U8 and IMA QT), and the data starts at the start offset.
//!
//! **Differences** from the reader, all conservative: a coefficient table that the reader reads past the end of the file is an
//! error here (the reader reads zeros through its I/O layer), and a channel count above [`MAX_CHANNELS`] is refused (the reader
//! accepts any positive `int`).

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// The largest channel count the header port accepts (the probe's own limit, `0xFFFF`).
pub const MAX_CHANNELS: u32 = 0xFFFF;
/// Bytes of an ADPCM THP coefficient table per channel.
pub const THP_COEF_BYTES: usize = 32;
/// The start offset the reader uses when the header size is zero.
pub const DEFAULT_START_OFFSET: u32 = 0x800;

/// The codec a GENH file names (the `codec` field, after the reader's mapping to FFmpeg codec ids).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenhCodec {
    /// `adpcm_psx` (code 0).
    AdpcmPsx,
    /// `adpcm_ima_wav` with 4 bits and 36-byte blocks per channel (codes 1 and 11).
    AdpcmImaWav,
    /// `adpcm_dtk` (code 2).
    AdpcmDtk,
    /// Big-endian 16-bit PCM, planar (code 3; a zero block align is refused, so it is always planar here).
    PcmS16Be,
    /// Little-endian 16-bit PCM, planar (code 4).
    PcmS16Le,
    /// Signed 8-bit PCM, planar (code 5).
    PcmS8,
    /// `sdx2_dpcm` (code 6).
    Sdx2Dpcm,
    /// `adpcm_ima_ws` with two extradata bytes equal to 3 (code 7).
    AdpcmImaWs,
    /// `adpcm_aica` (code 10).
    AdpcmAica,
    /// `adpcm_thp` (code 12), with a 32-byte coefficient table per channel in the extradata.
    AdpcmThp,
    /// Unsigned 8-bit PCM (code 13).
    PcmU8,
    /// `adpcm_ima_qt` (code 17).
    AdpcmImaQt,
}

/// The header of a GENH file, as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenhHeader {
    /// The channel count (1 to [`MAX_CHANNELS`]).
    pub channels: u32,
    /// The interleave size (`align`, the reader's `c->interleave_size`).
    pub interleave_size: u32,
    /// The sample rate in hertz (non-negative as a C `int`).
    pub sample_rate: u32,
    /// The stream duration in samples, as stored.
    pub duration: u32,
    /// The codec.
    pub codec: GenhCodec,
    /// The block align in bytes (the reader's `block_align`, always positive).
    pub block_align: u32,
    /// The start offset of the audio, with the zero-header-size default applied.
    pub start_offset: u32,
    /// The `dsp_int_type` field (used by ADPCM THP; kept for all codecs).
    pub dsp_int_type: u32,
    /// The ADPCM THP coefficient tables, one per channel (empty for other codecs).
    pub thp_coefficients: Vec<[u8; THP_COEF_BYTES]>,
}

/// The probe score of a file: [`PROBE_SCORE`] for `GENH` with a channel count of 1 to 0xFFFF at 4; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let Some(magic) = data.get(..4) else { return 0 };
    let Some(channels) = data.get(4..8).and_then(|bytes| <[u8; 4]>::try_from(bytes).ok()) else {
        return 0;
    };
    let channels = u32::from_le_bytes(channels);
    if magic == b"GENH" && channels > 0 && channels <= MAX_CHANNELS {
        PROBE_SCORE
    } else {
        0
    }
}

fn le32(data: &[u8], at: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Parse the GENH header of a file.
///
/// # Errors
///
/// [`Malformed`] at the offset of the first field the reader refuses: a file that does not start with `GENH`, a zero or
/// too large channel count, a negative interleave size or sample rate, a codec number the reader does not know, a header
/// size above the start offset, an ADPCM THP file with more than two channels, a coefficient type with bit 0 set, a
/// coefficient table that lies past the end of the file, an unknown DSP interleave for THP, or a zero block align.
pub fn parse(data: &[u8]) -> Result<GenhHeader, Malformed> {
    let short = |at: usize| Malformed::new(u64::try_from(at).unwrap_or(u64::MAX), "truncated GENH header");
    if probe_score(data) == 0 {
        return Err(Malformed::new(0, "not a GENH file with a valid channel count"));
    }
    let field = |index: usize| le32(data, 4 + 4 * index).ok_or_else(|| short(4 + 4 * index));
    let channels = field(0)?;
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Malformed::new(4, "GENH channel count out of range"));
    }
    let interleave_size = field(1)?;
    if i32::try_from(interleave_size).map_or(true, |value| value < 0) {
        return Err(Malformed::new(8, "GENH interleave size is negative"));
    }
    let channels_i = i32::try_from(channels).unwrap_or(i32::MAX);
    if interleave_size > i32::MAX as u32 / channels_i.max(1) as u32 {
        return Err(Malformed::new(8, "GENH interleave size overflows the block align"));
    }
    let sample_rate = field(2)?;
    if i32::try_from(sample_rate).map_or(true, |value| value < 0) {
        return Err(Malformed::new(12, "GENH sample rate is negative"));
    }
    let duration = field(4)?;
    let codec_number = field(5)?;
    let mut block_align = interleave_size.saturating_mul(channels);
    let codec = match codec_number {
        0 => GenhCodec::AdpcmPsx,
        1 | 11 => {
            if channels > u32::try_from(i32::MAX / 36).unwrap_or(0) {
                return Err(Malformed::new(20, "GENH channel count overflows the IMA block"));
            }
            block_align = 36 * channels;
            GenhCodec::AdpcmImaWav
        }
        2 => GenhCodec::AdpcmDtk,
        3 => GenhCodec::PcmS16Be,
        4 => GenhCodec::PcmS16Le,
        5 => GenhCodec::PcmS8,
        6 => {
            if block_align > u32::try_from(i32::MAX / 1024).unwrap_or(0) {
                return Err(Malformed::new(20, "GENH block align overflows the SDX2 block"));
            }
            GenhCodec::Sdx2Dpcm
        }
        7 => GenhCodec::AdpcmImaWs,
        10 => GenhCodec::AdpcmAica,
        12 => GenhCodec::AdpcmThp,
        13 => GenhCodec::PcmU8,
        17 => GenhCodec::AdpcmImaQt,
        _ => return Err(Malformed::new(20, "GENH codec number the reader does not know")),
    };
    let mut start_offset = field(6)?;
    let header_size = field(7)?;
    if header_size > start_offset {
        return Err(Malformed::new(32, "GENH header size above the start offset"));
    }
    if header_size == 0 {
        start_offset = DEFAULT_START_OFFSET;
    }
    let coef = [field(8)?, field(9)?];
    let dsp_int_type = field(10)?;
    let coef_type = field(11)?;
    let mut thp_coefficients = Vec::new();
    if codec == GenhCodec::AdpcmThp {
        if channels > 2 {
            return Err(Malformed::new(4, "GENH ADPCM THP with more than two channels"));
        }
        for ch in 0..usize::try_from(channels).unwrap_or(0) {
            if coef_type & 1 != 0 {
                return Err(Malformed::new(44, "GENH coefficient type with bit 0 set"));
            }
            let at = usize::try_from(coef.get(ch).copied().unwrap_or(0)).unwrap_or(usize::MAX);
            let table = data.get(at..at.saturating_add(THP_COEF_BYTES)).ok_or_else(|| {
                Malformed::new(
                    u64::try_from(at).unwrap_or(u64::MAX),
                    "GENH coefficient table past the end",
                )
            })?;
            let mut out = [0u8; THP_COEF_BYTES];
            out.copy_from_slice(table);
            thp_coefficients.push(out);
        }
        if dsp_int_type == 1 {
            block_align = 8 * channels;
            if !matches!(interleave_size, 1 | 2 | 4) {
                return Err(Malformed::new(
                    8,
                    "GENH THP interleave size with DSP type 1 is not 1, 2 or 4",
                ));
            }
        }
    }
    if block_align == 0 {
        return Err(Malformed::new(8, "GENH block align is zero"));
    }
    Ok(GenhHeader {
        channels,
        interleave_size,
        sample_rate,
        duration,
        codec,
        block_align,
        start_offset,
        dsp_int_type,
        thp_coefficients,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GENH header with the given fields (the 60 bytes after the magic are the reader's fixed fields).
    fn file(fields: &[u32], tail: &[u8]) -> Vec<u8> {
        let mut out = b"GENH".to_vec();
        for value in fields {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(tail);
        out
    }

    /// Fields: channels, interleave, rate, skipped, duration, codec, start, header size, coef0, coef1, dsp, coef type, split0, split1.
    fn fields(channels: u32, interleave: u32, codec: u32, start: u32, header: u32) -> Vec<u32> {
        vec![
            channels, interleave, 48_000, 0, 1_000, codec, start, header, 0, 0, 0, 0, 0, 0,
        ]
    }

    #[test]
    fn pcm16_big_endian_has_a_positive_block_align() {
        let header = parse(&file(&fields(2, 512, 3, 0x800, 0x40), &[])).expect("header");
        assert_eq!(header.codec, GenhCodec::PcmS16Be);
        assert_eq!(
            (header.channels, header.interleave_size, header.block_align),
            (2, 512, 1024)
        );
        assert_eq!(
            (header.sample_rate, header.duration, header.start_offset),
            (48_000, 1_000, 0x800)
        );
    }

    #[test]
    fn zero_interleave_is_refused_for_pcm() {
        assert!(
            parse(&file(&fields(2, 0, 4, 0x800, 0x40), &[])).is_err(),
            "block align zero is refused"
        );
    }

    #[test]
    fn imaadpcm_uses_36_byte_blocks_per_channel() {
        let header = parse(&file(&fields(2, 512, 11, 0x800, 0x40), &[])).expect("header");
        assert_eq!(header.codec, GenhCodec::AdpcmImaWav);
        assert_eq!(header.block_align, 72);
    }

    #[test]
    fn zero_header_size_takes_the_default_start() {
        let header = parse(&file(&fields(1, 4, 13, 0x100, 0), &[])).expect("header");
        assert_eq!(header.start_offset, DEFAULT_START_OFFSET);
        assert_eq!(header.codec, GenhCodec::PcmU8);
    }

    #[test]
    fn header_size_above_the_start_is_refused() {
        assert!(parse(&file(&fields(1, 4, 5, 0x40, 0x80), &[])).is_err());
    }

    #[test]
    fn unknown_codec_numbers_are_refused() {
        for codec in [8u32, 9, 14, 15, 16, 99] {
            assert!(
                parse(&file(&fields(1, 4, codec, 0x800, 0x40), &[])).is_err(),
                "codec {codec}"
            );
        }
    }

    #[test]
    fn thp_reads_one_coefficient_table_per_channel() {
        let mut f = fields(2, 4, 12, 0x800, 0x40);
        f[8] = 0x200; // coef[0]
        f[9] = 0x220; // coef[1]
        let mut bytes = file(&f, &[]);
        bytes.resize(0x240, 0);
        bytes[0x200..0x220].copy_from_slice(&[1; 32]);
        bytes[0x220..0x240].copy_from_slice(&[2; 32]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.codec, GenhCodec::AdpcmThp);
        assert_eq!(header.thp_coefficients, vec![[1u8; 32], [2u8; 32]]);
    }

    #[test]
    fn thp_refusals_follow_the_reader() {
        let mut three = fields(3, 4, 12, 0x800, 0x40);
        three[8] = 0x200;
        let mut bytes = file(&three, &[]);
        bytes.resize(0x300, 0);
        assert!(parse(&bytes).is_err(), "more than two channels");
        let mut odd = fields(1, 4, 12, 0x800, 0x40);
        odd[8] = 0x200;
        odd[11] = 1;
        let mut bytes = file(&odd, &[]);
        bytes.resize(0x300, 0);
        assert!(parse(&bytes).is_err(), "coefficient type bit 0");
        let mut past = fields(1, 4, 12, 0x800, 0x40);
        past[8] = 0x1000;
        assert!(parse(&file(&past, &[])).is_err(), "table past the end");
    }

    #[test]
    fn probe_needs_the_magic_and_a_channel_count() {
        assert_eq!(probe_score(&file(&fields(2, 4, 3, 0x800, 0x40), &[])), PROBE_SCORE);
        assert_eq!(probe_score(b"GENH\x00\x00\x00\x00"), 0);
        assert_eq!(probe_score(b"GEN\x00\x01\x00\x00\x00"), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
