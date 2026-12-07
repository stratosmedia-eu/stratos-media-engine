// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 The FFmpeg project
// Copyright (c) Stratos Contributors. Modified: ported the Westwood AUD probe and header to Rust (H264), 2026-11-01.
// Derived from: ffmpeg/libavformat/westwood_aud.c @ 1041abdc962f

//! The Westwood Studios AUD header (H264): what `wsaud_probe` and `wsaud_read_header` (`libavformat/westwood_aud.c`) make of
//! an AUD file. **Not wired** into `sme probe` yet.
//!
//! AUD files have no signature. The 12-byte header has a 16-bit little-endian sample rate at 0, a flags byte at 10 (bit 0 is
//! the channel count minus one; the other bits are reserved) and a codec byte at 11: 1 is Westwood SND1 (mono only), 99 is
//! IMA ADPCM (`adpcm_ima_ws`, 4 bits per sample). The first chunk, at offset 12, starts with its size, then a second word and
//! the chunk signature `0x0000DEAF`; the probe reads that signature at offset 16.
//!
//! Differences to the reader:
//! - A file shorter than 12 bytes is malformed (the reader's I/O layer refuses it too: `ffio_read_size`).
//! - A sample rate of 0 is returned as the file has it. The probe refuses it, and the decoder refuses it later
//!   ("Invalid sample rate: 0"), as with the RSO header.
//! - SND1 leaves the bits per coded sample and the bit rate unset (0), as the reader does.

use crate::malformed::{Error, Malformed, Result};

/// Size of the file header in bytes (`AUD_HEADER_SIZE`).
pub const HEADER_SIZE: usize = 12;
/// Probe score: `AVPROBE_SCORE_EXTENSION`, the reader's certainty for this sanity-check probe.
pub const PROBE_SCORE: u8 = 50;
/// The chunk signature `0x0000DEAF` as its bytes in the file (`AUD_CHUNK_SIGNATURE`, little-endian).
const CHUNK_SIGNATURE: [u8; 4] = [0xaf, 0xde, 0x00, 0x00];
/// Byte offset of the first chunk's signature: the header plus the chunk's size and second word.
const FIRST_SIGNATURE_AT: usize = 16;
/// Codec byte of Westwood SND1 (`case 1`): mono only.
const CODEC_SND1: u8 = 1;
/// Codec byte of IMA ADPCM (`case 99`).
const CODEC_IMA_WS: u8 = 99;
/// The sample rates the probe accepts (`8000 <= sample rate <= 48000`).
const PROBE_RATE: std::ops::RangeInclusive<u16> = 8000..=48_000;

/// The Westwood AUD header of a file, as the reader's `wsaud_read_header` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WsaudHeader {
    /// The FFmpeg codec name: `westwood_snd1` or `adpcm_ima_ws`.
    pub codec_name: &'static str,
    /// Sample rate in hertz, as the file has it (0 is kept, see the module doc).
    pub sample_rate: u32,
    /// Channel count: 1 or 2 (bit 0 of the flags byte, plus one).
    pub channels: u32,
    /// Bits per coded sample: 4 for IMA ADPCM, 0 (not set) for SND1.
    pub bits_per_coded_sample: u32,
    /// Bit rate: channels times sample rate times 4 for IMA ADPCM, 0 (not set) for SND1.
    pub bit_rate: u64,
    /// Offset of the first chunk: [`HEADER_SIZE`].
    pub data_offset: u64,
}

/// The probe score of `wsaud_probe`: [`PROBE_SCORE`] when the sample rate, the reserved flag bits, the codec byte and the
/// first chunk signature pass its checks, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let Some(&[r0, r1, _, _, _, _, _, _, _, _, flags, codec]) = data.get(..HEADER_SIZE) else {
        return 0;
    };
    let rate = u16::from_le_bytes([r0, r1]);
    let signature_ok = data.get(FIRST_SIGNATURE_AT..FIRST_SIGNATURE_AT + 4) == Some(CHUNK_SIGNATURE.as_slice());
    if PROBE_RATE.contains(&rate) && flags & 0xFC == 0 && (codec == CODEC_SND1 || codec == CODEC_IMA_WS) && signature_ok
    {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the Westwood AUD header of a file. The probe's checks are not repeated here, as in the reader.
///
/// # Errors
///
/// [`Error::Malformed`] when the file is shorter than [`HEADER_SIZE`] bytes. [`Error::Unsupported`] for SND1 with two
/// channels (the reader asks for a sample) and for any codec byte other than 1 or 99.
pub fn parse(data: &[u8]) -> Result<WsaudHeader> {
    let Some(&[r0, r1, _, _, _, _, _, _, _, _, flags, codec]) = data.get(..HEADER_SIZE) else {
        return Err(Malformed::new(data.len() as u64, "AUD header cut by the end of the file").into());
    };
    let sample_rate = u32::from(u16::from_le_bytes([r0, r1]));
    let channels = u32::from(flags & 1) + 1;
    let (codec_name, bits_per_coded_sample, bit_rate) = match codec {
        CODEC_SND1 if channels == 1 => ("westwood_snd1", 0, 0),
        CODEC_SND1 => return Err(Error::Unsupported("stereo Westwood SND1")),
        CODEC_IMA_WS => ("adpcm_ima_ws", 4, u64::from(channels) * u64::from(sample_rate) * 4),
        _ => return Err(Error::Unsupported("Westwood AUD codec other than 1 or 99")),
    };

    Ok(WsaudHeader {
        codec_name,
        sample_rate,
        channels,
        bits_per_coded_sample,
        bit_rate,
        data_offset: HEADER_SIZE as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 12-byte AUD header followed by one chunk signature, as the probe reads them.
    fn file(rate: u16, flags: u8, codec: u8) -> Vec<u8> {
        let mut out = rate.to_le_bytes().to_vec();
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&[flags, codec]);
        out.extend_from_slice(&[8, 0, 0, 0]);
        out.extend_from_slice(&CHUNK_SIGNATURE);
        out
    }

    #[test]
    fn ima_mono_header_gives_the_reader_fields() {
        // ffprobe -f wsaud: codec_name=adpcm_ima_ws sample_rate=22050 channels=1 bit_rate=88200
        let header = parse(&file(22_050, 0, CODEC_IMA_WS)).unwrap();
        assert_eq!(header.codec_name, "adpcm_ima_ws");
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.channels, 1);
        assert_eq!(header.bits_per_coded_sample, 4);
        assert_eq!(header.bit_rate, 88_200);
        assert_eq!(header.data_offset, 12);
    }

    #[test]
    fn ima_stereo_bit_rate_follows_the_channels() {
        // ffprobe -f wsaud: channels=2 bit_rate=352800 at 44100 Hz
        let header = parse(&file(44_100, 1, CODEC_IMA_WS)).unwrap();
        assert_eq!(header.channels, 2);
        assert_eq!(header.bit_rate, 352_800);
    }

    #[test]
    fn snd1_mono_leaves_the_bit_rate_unset() {
        // ffprobe -f wsaud: codec_name=westwood_snd1 sample_rate=11025 channels=1 bit_rate=N/A
        let header = parse(&file(11_025, 0, CODEC_SND1)).unwrap();
        assert_eq!(header.codec_name, "westwood_snd1");
        assert_eq!(header.bits_per_coded_sample, 0);
        assert_eq!(header.bit_rate, 0);
    }

    #[test]
    fn stereo_snd1_and_other_codecs_are_unsupported() {
        // ffprobe: "Not yet implemented in FFmpeg, patches welcome" for stereo SND1 and for codec 2
        assert!(matches!(
            parse(&file(11_025, 1, CODEC_SND1)),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(parse(&file(22_050, 0, 2)), Err(Error::Unsupported(_))));
    }

    #[test]
    fn header_shorter_than_12_bytes_is_malformed() {
        let full = file(22_050, 0, CODEC_IMA_WS);
        for end in 0..HEADER_SIZE {
            assert!(
                matches!(parse(&full[..end]), Err(Error::Malformed(_))),
                "truncated at {end}"
            );
        }
    }

    #[test]
    fn zero_and_out_of_probe_rates_are_kept_by_the_header() {
        // ffprobe -f wsaud: rate 0 fails in the decoder; rate 7999 is accepted by the reader's header
        assert_eq!(parse(&file(0, 0, CODEC_IMA_WS)).unwrap().sample_rate, 0);
        assert_eq!(parse(&file(7_999, 0, CODEC_IMA_WS)).unwrap().sample_rate, 7_999);
    }

    #[test]
    fn probe_checks_rate_reserved_bits_codec_and_signature() {
        assert_eq!(probe_score(&file(22_050, 0, CODEC_IMA_WS)), PROBE_SCORE);
        assert_eq!(probe_score(&file(22_050, 0, CODEC_SND1)), PROBE_SCORE);
        assert_eq!(probe_score(&file(7_999, 0, CODEC_IMA_WS)), 0);
        assert_eq!(probe_score(&file(48_001, 0, CODEC_IMA_WS)), 0);
        assert_eq!(probe_score(&file(22_050, 4, CODEC_IMA_WS)), 0);
        assert_eq!(probe_score(&file(22_050, 0, 2)), 0);
        let mut no_signature = file(22_050, 0, CODEC_IMA_WS);
        no_signature[FIRST_SIGNATURE_AT] = 0;
        assert_eq!(probe_score(&no_signature), 0);
        assert_eq!(probe_score(&file(22_050, 0, CODEC_IMA_WS)[..19]), 0);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
