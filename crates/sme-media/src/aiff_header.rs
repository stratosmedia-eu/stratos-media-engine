// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Patrick Guimond
// Copyright (c) Stratos Contributors. Modified: parse bounded AIFF/AIFC headers, 2026-10-29.
// Derived from: ffmpeg/libavformat/aiffdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/aiff.c @ 1041abdc962f
//
//! Reads AIFF/AIFC COMM and SSND fields for common PCM formats.

use std::ops::Range;

use crate::malformed::Malformed;

// FFmpeg walks every chunk; real files carry a handful (COMM, SSND, metadata). A bound keeps hostile files linear.
const MAX_CHUNKS: usize = 4096;

/// Codec and sample fields derived from an AIFF/AIFC COMM chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiffHeader {
    /// Sample rate in hertz, after FFmpeg's 80-bit rounding order.
    pub sample_rate: u32,
    /// Channel count from COMM.
    pub channels: u16,
    /// Samples per channel declared by COMM.
    pub frame_count: u32,
    /// `bits_per_coded_sample` as FFmpeg sets it: the codec's width for AIFF, `NONE` and `twos`, else COMM's value.
    pub bits_per_coded_sample: u16,
    /// Codec name selected by the AIFF or AIFC compression type.
    pub codec_name: &'static str,
    /// Compression type bytes for AIFC; absent for AIFF.
    pub compression_type: Option<[u8; 4]>,
    /// Block alignment: the codec's bits per sample times channels, in bytes (FFmpeg's WAVE definition).
    pub block_align: u32,
    /// Sound data range after the SSND offset, in file offsets (it may extend past the bytes given).
    pub sound_data: Range<usize>,
}

struct Comm {
    channels: u16,
    frame_count: u32,
    bits: u16,
    sample_rate: u32,
    compression: Option<[u8; 4]>,
}

fn malformed(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}

fn read_be_u16(bytes: &[u8], offset: usize, reason: &'static str) -> Result<u16, Malformed> {
    let end = offset.checked_add(2).ok_or_else(|| malformed(offset, reason))?;
    let pair: [u8; 2] = bytes
        .get(offset..end)
        .ok_or_else(|| malformed(bytes.len(), reason))?
        .try_into()
        .map_err(|_| malformed(offset, reason))?;
    Ok(u16::from_be_bytes(pair))
}

fn read_be_u32(bytes: &[u8], offset: usize, reason: &'static str) -> Result<u32, Malformed> {
    let end = offset.checked_add(4).ok_or_else(|| malformed(offset, reason))?;
    let word: [u8; 4] = bytes
        .get(offset..end)
        .ok_or_else(|| malformed(bytes.len(), reason))?
        .try_into()
        .map_err(|_| malformed(offset, reason))?;
    Ok(u32::from_be_bytes(word))
}

fn sample_rate_extended(bytes: &[u8], offset: usize) -> Result<u32, Malformed> {
    let exponent_word = read_be_u16(bytes, offset, "truncated AIFF extended sample rate")?;
    let exponent = i32::from(exponent_word) - 16_383 - 63;
    let mantissa_start = offset
        .checked_add(2)
        .ok_or_else(|| malformed(offset, "AIFF sample rate offset overflow"))?;
    let mantissa_end = mantissa_start
        .checked_add(8)
        .ok_or_else(|| malformed(mantissa_start, "AIFF sample rate offset overflow"))?;
    let mantissa_bytes: [u8; 8] = bytes
        .get(mantissa_start..mantissa_end)
        .ok_or_else(|| malformed(bytes.len(), "truncated AIFF extended sample rate"))?
        .try_into()
        .map_err(|_| malformed(mantissa_start, "invalid AIFF extended sample rate"))?;
    let mantissa = u64::from_be_bytes(mantissa_bytes);
    if !(-63..=63).contains(&exponent) {
        return Err(malformed(offset, "AIFF sample-rate exponent is out of range"));
    }
    let sample_rate = if exponent >= 0 {
        mantissa
            .checked_shl(u32::try_from(exponent).map_err(|_| malformed(offset, "invalid AIFF sample-rate exponent"))?)
            .ok_or_else(|| malformed(offset, "AIFF sample rate overflow"))?
    } else {
        let shift = u32::try_from(-exponent).map_err(|_| malformed(offset, "invalid AIFF sample-rate exponent"))?;
        let rounding = 1_u64
            .checked_shl(shift - 1)
            .ok_or_else(|| malformed(offset, "AIFF sample rate rounding overflow"))?;
        mantissa
            .checked_add(rounding)
            .ok_or_else(|| malformed(offset, "AIFF sample rate rounding overflow"))?
            >> shift
    };
    // FFmpeg stores the result in an int and refuses values <= 0; anything above i32::MAX is refused here.
    let sample_rate = i32::try_from(sample_rate)
        .ok()
        .and_then(|rate| u32::try_from(rate).ok())
        .ok_or_else(|| malformed(offset, "AIFF sample rate does not fit an int"))?;
    if sample_rate == 0 {
        return Err(malformed(offset, "AIFF sample rate is zero"));
    }
    Ok(sample_rate)
}

/// FFmpeg's `aiff_codec_get_id`: the PCM codec for a COMM sample width, with its bits per sample.
fn pcm_by_depth(bits: u16) -> Result<(&'static str, u16), Malformed> {
    match bits {
        0..=8 => Ok(("pcm_s8", 8)),
        9..=16 => Ok(("pcm_s16be", 16)),
        17..=24 => Ok(("pcm_s24be", 24)),
        25..=32 => Ok(("pcm_s32be", 32)),
        _ => Err(malformed(0, "unsupported AIFF sample width")),
    }
}

/// Codec name, `bits_per_coded_sample` and the codec's own bits per sample, as `get_aiff_header` sets them.
fn codec(bits: u16, compression: Option<[u8; 4]>) -> Result<(&'static str, u16, u16), Malformed> {
    let tagged = match compression {
        // AIFF, and the AIFC tags that map to PCM_S16BE, take the sample width from COMM.
        None => None,
        Some(code) if code == *b"NONE" || code == *b"twos" => None,
        Some(code) if code == *b"raw " => Some(("pcm_u8", 8)),
        Some(code) if code == *b"sowt" => Some(("pcm_s16le", 16)),
        Some(code) if code == *b"in24" => Some(("pcm_s24be", 24)),
        Some(code) if code == *b"in32" => Some(("pcm_s32be", 32)),
        Some(code) if code == *b"fl32" => Some(("pcm_f32be", 32)),
        Some(code) if code == *b"fl64" => Some(("pcm_f64be", 64)),
        Some(code) if code == *b"alaw" => Some(("pcm_alaw", 8)),
        Some(code) if code == *b"ulaw" => Some(("pcm_mulaw", 8)),
        // Compressed AIFC codecs (IMA4, MACE, GSM, QDM2, ...) need block sizes this reader does not model.
        _ => return Err(malformed(0, "unsupported AIFC compression type")),
    };
    match tagged {
        None => pcm_by_depth(bits).map(|(name, width)| (name, width, width)),
        Some((name, width)) => Ok((name, bits, width)),
    }
}

/// Parse the COMM and SSND chunks of an AIFF or AIFC file, or of its first bytes.
///
/// Like `aiff_read_header`, the walk ends when the declared FORM size is used up, after a COMM that follows SSND,
/// or at the end of `bytes` once both chunks were seen (FFmpeg's "header parser hit EOF" case). FFmpeg requests
/// samples for unknown AIFC codecs and skips them; this parser returns `Malformed` for compression types it does not
/// model, as a fallback case.
pub fn parse(bytes: &[u8]) -> Result<AiffHeader, Malformed> {
    if bytes.len() < 12 || bytes.get(..4) != Some(b"FORM".as_slice()) {
        return Err(malformed(0, "invalid AIFF FORM header"));
    }
    let form_size = usize::try_from(read_be_u32(bytes, 4, "truncated AIFF FORM size")?)
        .map_err(|_| malformed(4, "invalid AIFF FORM size"))?;
    if form_size < 4 {
        return Err(malformed(4, "AIFF FORM size is too small"));
    }
    let form_type = bytes
        .get(8..12)
        .ok_or_else(|| malformed(bytes.len(), "truncated AIFF form type"))?;
    let aifc = match form_type {
        b"AIFF" => false,
        b"AIFC" => true,
        _ => return Err(malformed(8, "unsupported AIFF form type")),
    };
    // FFmpeg's `filesize`: what the FORM size leaves for chunks; it may go below zero, which ends the walk.
    let mut remaining = form_size - 4;
    let mut position = 12_usize;
    let mut comm: Option<Comm> = None;
    let mut sound: Option<Range<usize>> = None;
    let mut chunks = 0_usize;
    while remaining > 0 {
        chunks += 1;
        if chunks > MAX_CHUNKS {
            return Err(malformed(position, "too many AIFF chunks"));
        }
        let chunk_head_end = position
            .checked_add(8)
            .ok_or_else(|| malformed(position, "AIFF chunk offset overflow"))?;
        let Some(header) = bytes.get(position..chunk_head_end) else {
            if comm.is_some() && sound.is_some() {
                break;
            }
            return Err(malformed(position, "truncated AIFF chunk header"));
        };
        let tag = header
            .get(..4)
            .ok_or_else(|| malformed(position, "truncated AIFF chunk id"))?;
        let chunk_size = usize::try_from(read_be_u32(header, 4, "truncated AIFF chunk size")?)
            .map_err(|_| malformed(position + 4, "invalid AIFF chunk size"))?;
        let data_start = chunk_head_end;
        let data_end = data_start
            .checked_add(chunk_size)
            .ok_or_else(|| malformed(data_start, "AIFF chunk size overflow"))?;
        remaining = remaining.saturating_sub(chunk_size.saturating_add(8));
        if tag == b"COMM" {
            if chunk_size < 18 {
                return Err(malformed(data_start, "short AIFF COMM chunk"));
            }
            let channels = read_be_u16(bytes, data_start, "truncated AIFF channels")?;
            let frame_count = read_be_u32(bytes, data_start + 2, "truncated AIFF frame count")?;
            let bits = read_be_u16(bytes, data_start + 6, "truncated AIFF sample width")?;
            let sample_rate = sample_rate_extended(bytes, data_start + 8)?;
            // FFmpeg reads an AIFC chunk shorter than 22 bytes as plain AIFF.
            let compression = if aifc && chunk_size >= 22 {
                let start = data_start + 18;
                let code: [u8; 4] = bytes
                    .get(start..start + 4)
                    .ok_or_else(|| malformed(bytes.len(), "truncated AIFC compression type"))?
                    .try_into()
                    .map_err(|_| malformed(start, "invalid AIFC compression type"))?;
                Some(code)
            } else {
                None
            };
            if channels == 0 {
                return Err(malformed(data_start, "AIFF channel count is zero"));
            }
            comm = Some(Comm {
                channels,
                frame_count,
                bits,
                sample_rate,
                compression,
            });
            if sound.is_some() {
                break;
            }
        } else if tag == b"SSND" {
            if chunk_size < 8 {
                return Err(malformed(data_start, "short AIFF SSND chunk"));
            }
            let offset = usize::try_from(read_be_u32(bytes, data_start, "truncated AIFF sound offset")?)
                .map_err(|_| malformed(data_start, "invalid AIFF sound offset"))?;
            let payload_start = data_start
                .checked_add(8)
                .and_then(|value| value.checked_add(offset))
                .ok_or_else(|| malformed(data_start, "AIFF sound data offset overflow"))?;
            if payload_start > data_end {
                return Err(malformed(data_start, "AIFF sound offset exceeds SSND"));
            }
            sound = Some(payload_start..data_end);
        }
        let padded_size = chunk_size
            .checked_add(chunk_size & 1)
            .ok_or_else(|| malformed(position, "AIFF chunk padding overflow"))?;
        remaining = remaining.saturating_sub(chunk_size & 1);
        position = data_start
            .checked_add(padded_size)
            .ok_or_else(|| malformed(position, "AIFF chunk offset overflow"))?;
    }
    let Comm {
        channels,
        frame_count,
        bits,
        sample_rate,
        compression: compression_type,
    } = comm.ok_or_else(|| malformed(12, "AIFF COMM chunk is missing"))?;
    let sound_data = sound.ok_or_else(|| malformed(position, "AIFF SSND chunk is missing"))?;
    let (codec_name, bits_per_coded_sample, codec_bits) = codec(bits, compression_type)?;
    let block_align = u32::from(codec_bits)
        .checked_mul(u32::from(channels))
        .ok_or_else(|| malformed(0, "AIFF block alignment overflow"))?
        >> 3;
    Ok(AiffHeader {
        sample_rate,
        channels,
        frame_count,
        bits_per_coded_sample,
        codec_name,
        compression_type,
        block_align,
        sound_data,
    })
}

#[cfg(test)]
mod tests {
    use super::parse;
    use proptest::prelude::*;

    const S16: &[u8] = include_bytes!("../tests/fixtures/aiff/aiff_s16be.aiff");
    const S24: &[u8] = include_bytes!("../tests/fixtures/aiff/aiff_s24be.aiff");
    const AIFC: &[u8] = include_bytes!("../tests/fixtures/aiff/aifc_s16le.aifc");

    #[test]
    fn reference_comm_and_sound_fields_match_ffprobe() {
        for (bytes, name, width) in [(S16, "pcm_s16be", 16), (S24, "pcm_s24be", 24), (AIFC, "pcm_s16le", 16)] {
            let result = parse(bytes);
            assert!(result.is_ok(), "{result:?}");
            if let Ok(header) = result {
                assert_eq!(
                    (
                        header.codec_name,
                        header.bits_per_coded_sample,
                        header.sample_rate,
                        header.channels
                    ),
                    (name, width, 8000, 1)
                );
                assert_eq!(header.frame_count, 640);
                assert!(!header.sound_data.is_empty());
            }
        }
    }

    #[test]
    fn truncated_and_mutated_files_are_rejected() {
        assert!(S16.get(..40).is_some_and(|bytes| parse(bytes).is_err()));
        let mut changed = S16.to_vec();
        if let Some(byte) = changed.get_mut(0) {
            *byte = 0;
        }
        assert!(parse(&changed).is_err());
    }

    /// An AIFC file: COMM (8000 Hz, one channel) with `code` and `bits`, then an SSND chunk of four bytes.
    fn aifc(code: &[u8; 4], bits: u16) -> Vec<u8> {
        let mut comm = vec![0, 1, 0, 0, 0, 2];
        comm.extend_from_slice(&bits.to_be_bytes());
        // 8000 as an 80-bit extended float.
        comm.extend_from_slice(&[0x40, 0x0b, 0xfa, 0, 0, 0, 0, 0, 0, 0]);
        comm.extend_from_slice(code);
        comm.extend_from_slice(&[0, 0]);
        let mut body = b"AIFC".to_vec();
        body.extend_from_slice(b"COMM");
        body.extend_from_slice(&u32::try_from(comm.len()).unwrap_or(u32::MAX).to_be_bytes());
        body.extend_from_slice(&comm);
        body.extend_from_slice(b"SSND");
        body.extend_from_slice(&12_u32.to_be_bytes());
        body.extend_from_slice(&[0; 12]);
        let mut file = b"FORM".to_vec();
        file.extend_from_slice(&u32::try_from(body.len()).unwrap_or(u32::MAX).to_be_bytes());
        file.extend_from_slice(&body);
        file
    }

    #[test]
    fn twos_and_none_take_the_width_from_comm() {
        for code in [b"twos", b"NONE"] {
            let header = parse(&aifc(code, 8));
            assert_eq!(
                header.map(|h| (h.codec_name, h.bits_per_coded_sample)),
                Ok(("pcm_s8", 8))
            );
        }
        assert_eq!(parse(&aifc(b"twos", 24)).map(|h| h.codec_name), Ok("pcm_s24be"));
    }

    #[test]
    fn other_aifc_codes_keep_the_comm_width_and_align_on_the_codec() {
        let header = parse(&aifc(b"ulaw", 16));
        assert_eq!(
            header.map(|h| (h.codec_name, h.bits_per_coded_sample, h.block_align, h.sample_rate)),
            Ok(("pcm_mulaw", 16, 1, 8000))
        );
    }

    #[test]
    fn a_prefix_that_ends_after_comm_and_ssnd_is_enough() {
        let file = aifc(b"sowt", 16);
        let prefix = file.get(..file.len().saturating_sub(4)).unwrap_or_default();
        assert_eq!(parse(prefix).map(|h| h.codec_name), Ok("pcm_s16le"));
        let mut longer = S16.to_vec();
        longer.extend_from_slice(&[0; 70_000]);
        assert!(
            parse(&longer).is_ok(),
            "real files are larger than any fixed whole-file limit"
        );
    }

    #[test]
    fn compressed_aifc_codes_are_refused() {
        assert!(parse(&aifc(b"ima4", 16)).is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse(&bytes);
        }
    }
}
