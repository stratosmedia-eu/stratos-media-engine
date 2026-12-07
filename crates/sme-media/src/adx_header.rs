// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001,2003 BERO
// Copyright (c) 2011 Justin Ruggles
// Copyright (c) Stratos Contributors. Modified: ported the CRI ADX probe, header and decoder header checks to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/adxdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/adxdec.c @ 1041abdc962f

//! The CRI ADX header: what `adx_probe` and `adx_read_header` (`libavformat/adxdec.c`) and the header checks of
//! `adx_decode_header` (`libavcodec/adxdec.c`) make of an `.adx` file. **Not wired** into `sme probe` yet.
//!
//! The file starts with 0x8000 and a big-endian 16-bit `n`. The header is `n + 4` bytes long (the reference's
//! `header_size`), and the copyright string `(c)CRI` ends it: its last six bytes are the bytes before `n + 4`, and the
//! probe looks for it at `n - 2`. Byte 4 is the encoding (3 is ADX ADPCM; 16 is AHX, refused here), byte 5 the block size
//! (18), byte 6 the sample size (4), byte 7 the channel count, and bytes 8 to 11 the sample rate, big-endian. The audio
//! follows the header.
//!
//! The reference holds the rate and the channel count in C `int`s: a rate with its top bit set reads as negative and is
//! refused. The decoder's checks run on the header bytes whatever their length: `adx_decode_init` only runs them for a
//! header of 24 bytes or more, which this port does not repeat (see the report).

use crate::malformed::{Error, Malformed, Result};

/// The first two bytes of every ADX file (`adx_read_header`, `adx_probe`).
const MAGIC: [u8; 2] = [0x80, 0x00];
/// The copyright string that ends the header (`adx_probe`, `adx_decode_header`).
const COPYRIGHT: &[u8; 6] = b"(c)CRI";
/// The smallest header offset the probe accepts (`adx_probe`): the header holds the fields the probe reads.
const PROBE_MIN_OFFSET: usize = 8;
/// The smallest header the demuxer accepts (`adx_read_header`: the extradata must hold at least 12 bytes).
const MIN_HEADER_SIZE: usize = 12;
/// Block size in bytes (`BLOCK_SIZE` in `adxdec.c`), and the samples a block holds (`BLOCK_SAMPLES`).
const BLOCK_SIZE: u64 = 18;
const BLOCK_SAMPLES: u64 = 32;
/// The block size byte the decoder accepts (`buf[5] == 18`, `adx_decode_header`).
const DECODER_BLOCK_SIZE: u8 = 18;
/// The sample size byte the decoder accepts (`buf[6] == 4`, `adx_decode_header`).
const DECODER_SAMPLE_SIZE: u8 = 4;
/// The most channels the decoder accepts (`MAX_CHANNELS` in `adx.h`).
const MAX_CHANNELS: u8 = 6;
/// Probe score of a file with the magic and the copyright in place: `AVPROBE_SCORE_MAX * 3 / 4`.
pub const PROBE_MAX: u8 = 75;
/// The encoding byte of ADX ADPCM.
const ENCODING_ADX: u8 = 3;
/// The encoding byte of AHX, which the reader does not serve.
const ENCODING_AHX: u8 = 16;

/// The ADX header of a file, as the reference's demuxer and decoder read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdxHeader {
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Channel count (1 to 6).
    pub channels: u32,
    /// The FFmpeg codec name: `adpcm_adx`.
    pub codec_name: &'static str,
    /// The bit rate the demuxer sets: `sample_rate * channels * 18 * 8 / 32`.
    pub bit_rate: u64,
    /// Offset of the first audio block in the file: the header size, `n + 4`.
    pub data_offset: u64,
}

/// The probe score of a file, as `adx_probe` gives it: 0 unless the magic is there, the offset points into the file and
/// the copyright string is at `offset - 2`; then [`PROBE_MAX`].
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..MAGIC.len()) != Some(&MAGIC[..]) {
        return 0;
    }
    let Ok(offset) = be16(data, 2).map(usize::from) else {
        return 0;
    };
    if offset < PROBE_MIN_OFFSET || data.len() < 4 || offset > data.len() - 4 {
        return 0;
    }
    match data.get(offset - 2..offset + 4) {
        Some(bytes) if bytes == COPYRIGHT.as_slice() => PROBE_MAX,
        _ => 0,
    }
}

/// Parses the header of an ADX file: the demuxer's checks (`adx_read_header`), then the decoder's (`adx_decode_header`).
///
/// # Errors
///
/// [`Error::Malformed`] when the magic is missing, the header is cut off or shorter than its fields, the channel count
/// or the sample rate is zero (or the rate has its top bit set), the encoding is neither 3 nor 16, the decoder would refuse
/// the channel count (above 6) or the rate for it, or the copyright string is missing.
/// [`Error::Unsupported`] for AHX (encoding 16), and a block size or sample size other than 18 and 4 (the reference's
/// `PATCHWELCOME`).
pub fn parse(data: &[u8]) -> Result<AdxHeader> {
    if data.get(..MAGIC.len()) != Some(&MAGIC[..]) {
        return Err(Malformed::new(0, "not an ADX file").into());
    }
    let header_size = usize::from(be16(data, 2)?) + 4;
    if header_size < MIN_HEADER_SIZE {
        return Err(Malformed::new(2, "ADX header too short for its fields").into());
    }
    let header = data
        .get(..header_size)
        .ok_or_else(|| Malformed::new(at(data.len()), "truncated ADX header"))?;
    let &[
        _,
        _,
        _,
        _,
        encoding,
        block_size,
        sample_size,
        channels,
        r0,
        r1,
        r2,
        r3,
        ..,
    ] = header
    else {
        return Err(Malformed::new(2, "ADX header too short for its fields").into());
    };

    // The demuxer (`adx_read_header`).
    if channels == 0 {
        return Err(Malformed::new(7, "ADX with no channels").into());
    }
    let rate = i32::from_be_bytes([r0, r1, r2, r3]);
    if rate <= 0 {
        return Err(Malformed::new(8, "ADX with no sample rate").into());
    }
    match encoding {
        ENCODING_ADX => {}
        ENCODING_AHX => return Err(Error::Unsupported("AHX in an ADX header")),
        _ => return Err(Malformed::new(4, "unknown ADX encoding").into()),
    }

    // The decoder (`adx_decode_header`): the block and sample sizes, the channel count, the rate for that channel count and
    // the copyright string, as the header bytes give them.
    if block_size != DECODER_BLOCK_SIZE || sample_size != DECODER_SAMPLE_SIZE {
        return Err(Error::Unsupported(
            "an ADX format other than block size 18, sample size 4",
        ));
    }
    if channels > MAX_CHANNELS {
        return Err(Malformed::new(7, "ADX with too many channels for the decoder").into());
    }
    if i64::from(rate) > i64::from(i32::MAX) / (i64::from(channels) * 144) {
        return Err(Malformed::new(8, "ADX sample rate too high for the decoder").into());
    }
    if header.get(header_size - COPYRIGHT.len()..) != Some(COPYRIGHT.as_slice()) {
        return Err(Malformed::new(at(header_size - COPYRIGHT.len()), "no (c)CRI copyright string").into());
    }

    let sample_rate = u32::try_from(rate).map_err(|_| Malformed::new(8, "ADX sample rate"))?;
    let bit_rate = u64::from(sample_rate)
        .checked_mul(u64::from(channels))
        .and_then(|v| v.checked_mul(BLOCK_SIZE * 8))
        .ok_or_else(|| Malformed::new(8, "ADX bit rate does not fit"))?
        / BLOCK_SAMPLES;
    Ok(AdxHeader {
        sample_rate,
        channels: u32::from(channels),
        codec_name: "adpcm_adx",
        bit_rate,
        data_offset: at(header_size),
    })
}

/// The big-endian 16-bit value at `at_offset`, or a malformed error when the file ends before it.
fn be16(data: &[u8], at_offset: usize) -> Result<u16> {
    data.get(at_offset..)
        .and_then(|rest| rest.first_chunk::<2>())
        .map(|bytes| u16::from_be_bytes(*bytes))
        .ok_or_else(|| Error::from(Malformed::new(at(at_offset), "truncated ADX header")))
}

fn at(offset: usize) -> u64 {
    u64::try_from(offset).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header of 36 bytes (`n` = 32) with the given encoding, block size, sample size, channel count and rate, then
    /// `audio` bytes. The copyright string ends the header at bytes 30 to 35.
    fn file(encoding: u8, block: u8, sample: u8, channels: u8, rate: u32, audio: &[u8]) -> Vec<u8> {
        let mut out = vec![0x80, 0x00, 0x00, 0x20, encoding, block, sample, channels];
        out.extend_from_slice(&rate.to_be_bytes());
        out.resize(30, 0);
        out.extend_from_slice(COPYRIGHT);
        out.extend_from_slice(audio);
        out
    }

    fn adx(channels: u8, rate: u32) -> Vec<u8> {
        file(3, 18, 4, channels, rate, &[0; 36])
    }

    #[test]
    fn mono_22050_gives_rate_channels_bit_rate_and_offset() {
        let header = parse(&adx(1, 22050)).unwrap();
        assert_eq!(header.sample_rate, 22050);
        assert_eq!(header.channels, 1);
        assert_eq!(header.codec_name, "adpcm_adx");
        assert_eq!(header.bit_rate, 99_225);
        assert_eq!(header.data_offset, 36);
    }

    #[test]
    fn stereo_44100_has_the_bit_rate_of_the_reference() {
        let header = parse(&adx(2, 44100)).unwrap();
        assert_eq!(header.channels, 2);
        assert_eq!(header.bit_rate, 396_900);
    }

    #[test]
    fn probe_scores_a_file_with_the_copyright_in_place() {
        assert_eq!(probe_score(&adx(1, 22050)), PROBE_MAX);
        assert_eq!(probe_score(&[]), 0);
        assert_eq!(probe_score(b"RIFF...."), 0);
    }

    #[test]
    fn probe_refuses_an_offset_below_eight_or_past_the_end_or_no_copyright() {
        let mut short_offset = adx(1, 22050);
        short_offset[3] = 0x02;
        assert_eq!(probe_score(&short_offset), 0);
        let mut past_end = adx(1, 22050);
        past_end.truncate(20);
        assert_eq!(probe_score(&past_end), 0);
        let mut no_copyright = adx(1, 22050);
        no_copyright[30] = b'x';
        assert_eq!(probe_score(&no_copyright), 0);
    }

    #[test]
    fn ahx_is_unsupported_and_other_encodings_are_malformed() {
        assert!(matches!(
            parse(&file(16, 18, 4, 1, 22050, &[])),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            parse(&file(7, 18, 4, 1, 22050, &[])),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn zero_channels_or_zero_or_negative_rate_are_malformed() {
        assert!(matches!(parse(&adx(0, 22050)), Err(Error::Malformed(_))));
        assert!(matches!(parse(&adx(1, 0)), Err(Error::Malformed(_))));
        assert!(matches!(parse(&adx(1, 0x8000_0000)), Err(Error::Malformed(_))));
    }

    #[test]
    fn block_or_sample_size_other_than_18_and_4_is_unsupported() {
        assert!(matches!(
            parse(&file(3, 17, 4, 1, 22050, &[])),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            parse(&file(3, 18, 2, 1, 22050, &[])),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn too_many_channels_for_the_decoder_is_malformed() {
        assert!(matches!(parse(&adx(7, 22050)), Err(Error::Malformed(_))));
    }

    #[test]
    fn a_missing_copyright_string_is_malformed() {
        let mut bytes = adx(1, 22050);
        bytes[33] = b'x';
        assert!(matches!(parse(&bytes), Err(Error::Malformed(_))));
    }

    #[test]
    fn every_prefix_shorter_than_the_header_is_an_error_not_a_panic() {
        let bytes = adx(2, 44100);
        for len in 0..36 {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }

        #[test]
        fn an_accepted_header_has_a_rate_and_channels_in_range(
            channels in 1u8..=6,
            rate in 1u32..=192_000,
        ) {
            let header = parse(&adx(channels, rate)).unwrap();
            assert_eq!(header.sample_rate, rate);
            assert_eq!(header.channels, u32::from(channels));
        }
    }
}
