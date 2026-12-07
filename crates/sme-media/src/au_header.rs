// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported the Sun AU header, its annotation and its codec table to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/au.c @ 1041abdc962f

//! The Sun AU header: what `au_probe` and `au_read_header` make of a `.au`/`.snd` file. **Not wired** into
//! `sme probe` yet.
//!
//! The header is six big-endian 32-bit words after the `.snd` magic: the header size (24 plus the annotation), the data size
//! (`0xFFFFFFFF` when unknown), the encoding, the sample rate and the channel count. An annotation of `size - 24` bytes
//! follows; its `title=`, `artist=`, `album=`, `track=` and `genre=` lines (case-insensitive) become metadata, as the
//! reference reads them. The samples start at the header size.
//!
//! **Served by the reader:** the PCM encodings 1 (µ-law), 2 (signed 8-bit), 3 (16-bit), 4 (24-bit), 5 (32-bit), 6 (32-bit
//! float), 7 (64-bit float) and 27 (A-law). **Falls back** ([`Error::Unsupported`]): the ADPCM encodings (23 to 26 and the
//! `726 ` tag). The `bit_rate` is computed in 64 bits; the reference wraps it at 32 bits, which differs only for files
//! with more than 4 GB/s of sound (not checked on a real file).

use crate::malformed::{Error, Malformed, Result};

/// The magic: `.snd`, as the bytes are in the file.
const MAGIC: &[u8; 4] = b".snd";
/// The fixed part of the header: the magic and five words.
const FIXED_SIZE: usize = 24;
/// Data size written when the length is not known (`AU_UNKNOWN_SIZE`).
const UNKNOWN_DATA_SIZE: u32 = u32::MAX;
/// Largest annotation read. The reference reads any length; this reader refuses more than 64 KiB of annotation, so that a
/// file cannot make it read or keep an unbounded amount of text (security.md "limits on everything").
const MAX_ANNOTATION_BYTES: usize = 64 * 1024;
/// The reference's block size for the channel check (`BLOCK_SIZE`, `au.c`).
const BLOCK_SIZE: u32 = 1024;
/// The metadata keys the reference keeps, in the order it lists them (`au_read_annotation`).
const KEYS: [&str; 5] = ["title", "artist", "album", "track", "genre"];
/// The four ADPCM G.726 tags of the reference table (23 to 26) and the `726 ` tag, which are not served.
const ADPCM_TAGS: [u32; 5] = [23, 24, 25, 26, 0x3732_3632];

/// A probe score of 100 (`AVPROBE_SCORE_MAX`) for a file with the magic and five non-zero words; 0 otherwise.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < FIXED_SIZE || data.get(..4) != Some(MAGIC.as_slice()) {
        return 0;
    }
    if (4..FIXED_SIZE)
        .step_by(4)
        .all(|at| word(data, at).is_some_and(|v| v != 0))
    {
        100
    } else {
        0
    }
}

/// The AU header and the metadata of its annotation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuHeader {
    /// Sample rate in hertz (1 to `i32::MAX`).
    pub sample_rate: u32,
    /// Channel count.
    pub channels: u32,
    /// The FFmpeg codec name, for example `pcm_s16be`.
    pub codec_name: &'static str,
    /// Bits per sample.
    pub bits_per_sample: u32,
    /// Bytes per block: `bits * channels / 8`, at least 1.
    pub block_align: u32,
    /// Bits per second: `channels * sample_rate * bits_per_sample`.
    pub bit_rate: u64,
    /// The data size from the header, or `None` when it is `0xFFFFFFFF` (unknown).
    pub data_size: Option<u32>,
    /// Length in samples per channel, when the data size is known.
    pub duration_samples: Option<u64>,
    /// Offset of the first sample: the header size, or 24 when the header size is not above 24.
    pub data_offset: u64,
    /// The annotation keys the reference keeps (`title`, `artist`, `album`, `track`, `genre`), with their values; a
    /// key that appears twice keeps its last value at its first position.
    pub metadata: Vec<(&'static str, String)>,
}

/// Parses the AU header and its annotation.
///
/// # Errors
///
/// [`Error::Malformed`] when the magic is missing, the data size is negative and not unknown, the annotation is longer than
/// [`MAX_ANNOTATION_BYTES`] or cut off, the channel count or the sample rate is zero or too large for the reference's checks.
/// [`Error::Unsupported`] for an ADPCM encoding or an encoding the table does not name.
pub fn parse(data: &[u8]) -> Result<AuHeader> {
    if data.get(..4) != Some(MAGIC.as_slice()) {
        return Err(Malformed::new(0, "not a Sun AU file").into());
    }
    let header_size = word_or(data, 4, "truncated header")?;
    let data_size = word_or(data, 8, "truncated header")?;
    let encoding = word_or(data, 12, "truncated header")?;
    let sample_rate = word_or(data, 16, "truncated header")?;
    let channels = word_or(data, 20, "truncated header")?;

    // The reference holds the data size in an `int`: a negative value that is not "unknown" is malformed.
    if data_size >= 0x8000_0000 && data_size != UNKNOWN_DATA_SIZE {
        return Err(Malformed::new(8, "negative data size").into());
    }
    let max_int = u32::try_from(i32::MAX).unwrap_or(u32::MAX);
    let annotation_len = match usize::try_from(header_size) {
        Ok(size) if header_size > 24 && header_size <= max_int => size - FIXED_SIZE,
        _ => 0,
    };
    let metadata = if annotation_len > 0 {
        if annotation_len > MAX_ANNOTATION_BYTES {
            return Err(Malformed::new(FIXED_SIZE as u64, "annotation longer than 64 KiB").into());
        }
        let bytes = data
            .get(FIXED_SIZE..FIXED_SIZE + annotation_len)
            .ok_or_else(|| Error::from(Malformed::new(FIXED_SIZE as u64, "truncated annotation")))?;
        read_annotation(bytes)
    } else {
        Vec::new()
    };

    let (codec_name, bits) = codec(encoding)?;
    if channels == 0 || channels >= max_int / (BLOCK_SIZE * bits / 8) {
        return Err(Malformed::new(20, "invalid number of channels").into());
    }
    if sample_rate == 0 || sample_rate > max_int {
        return Err(Malformed::new(16, "invalid sample rate").into());
    }
    let bits64 = u64::from(bits);
    let block_align = (bits64 * u64::from(channels) / 8).max(1);
    let data_offset = if annotation_len > 0 {
        u64::from(header_size)
    } else {
        FIXED_SIZE as u64
    };
    Ok(AuHeader {
        sample_rate,
        channels,
        codec_name,
        bits_per_sample: bits,
        block_align: u32::try_from(block_align).unwrap_or(u32::MAX),
        bit_rate: u64::from(channels) * u64::from(sample_rate) * bits64,
        data_size: (data_size != UNKNOWN_DATA_SIZE).then_some(data_size),
        duration_samples: (data_size != UNKNOWN_DATA_SIZE)
            .then(|| u64::from(data_size) * 8 / (u64::from(channels) * bits64)),
        data_offset,
        metadata,
    })
}

/// The PCM codec of an encoding number and its bits per sample (`codec_au_tags`, `au.c`).
fn codec(encoding: u32) -> Result<(&'static str, u32)> {
    match encoding {
        1 => Ok(("pcm_mulaw", 8)),
        2 => Ok(("pcm_s8", 8)),
        3 => Ok(("pcm_s16be", 16)),
        4 => Ok(("pcm_s24be", 24)),
        5 => Ok(("pcm_s32be", 32)),
        6 => Ok(("pcm_f32be", 32)),
        7 => Ok(("pcm_f64be", 64)),
        27 => Ok(("pcm_alaw", 8)),
        tag if ADPCM_TAGS.contains(&tag) => Err(Error::Unsupported("AU ADPCM encoding")),
        _ => Err(Error::Unsupported("AU encoding not in the table")),
    }
}

/// Reads the annotation the way `au_read_annotation` does: `key=value` pairs separated by newlines, ended by a NUL.
fn read_annotation(bytes: &[u8]) -> Vec<(&'static str, String)> {
    let mut metadata: Vec<(&'static str, String)> = Vec::new();
    let mut key: Vec<u8> = Vec::new();
    let mut value: Vec<u8> = Vec::new();
    let mut in_value = false;
    for &byte in bytes {
        if in_value {
            if byte == 0 || byte == b'\n' {
                store(&mut metadata, &key, &value);
                key.clear();
                value.clear();
                in_value = false;
                if byte == 0 {
                    break;
                }
            } else {
                value.push(byte);
            }
        } else if byte == 0 {
            break;
        } else if byte == b'=' {
            in_value = true;
        } else {
            key.push(byte);
        }
    }
    if in_value {
        store(&mut metadata, &key, &value);
    }
    metadata
}

/// Keeps a key from [`KEYS`] (compared without case); a repeated key replaces its value in place.
fn store(metadata: &mut Vec<(&'static str, String)>, key: &[u8], value: &[u8]) {
    let Some(&name) = KEYS.iter().find(|name| name.as_bytes().eq_ignore_ascii_case(key)) else {
        return;
    };
    let text = String::from_utf8_lossy(value).into_owned();
    match metadata.iter_mut().find(|entry| entry.0 == name) {
        Some(entry) => entry.1 = text,
        None => metadata.push((name, text)),
    }
}

/// The big-endian word at `at`, when it is there.
fn word(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..)?
        .first_chunk::<4>()
        .map(|bytes| u32::from_be_bytes(*bytes))
}

/// The big-endian word at `at`, or a malformed error naming the reason.
fn word_or(data: &[u8], at: usize, reason: &'static str) -> Result<u32> {
    word(data, at).ok_or_else(|| Malformed::new(u64::try_from(at).unwrap_or(u64::MAX), reason).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header with the given words and annotation bytes.
    fn file(size: u32, data_size: u32, encoding: u32, rate: u32, channels: u32, annotation: &[u8]) -> Vec<u8> {
        let mut out = b".snd".to_vec();
        for word in [size, data_size, encoding, rate, channels] {
            out.extend_from_slice(&word.to_be_bytes());
        }
        out.extend_from_slice(annotation);
        out
    }

    #[test]
    fn pcm_header_gives_codec_rate_channels_and_duration() {
        let header = parse(&file(24, 800, 3, 8000, 1, &[])).unwrap();
        assert_eq!((header.sample_rate, header.channels), (8000, 1));
        assert_eq!((header.codec_name, header.bits_per_sample), ("pcm_s16be", 16));
        assert_eq!((header.block_align, header.bit_rate), (2, 128_000));
        assert_eq!(header.duration_samples, Some(400));
        assert_eq!(header.data_offset, 24);
        assert!(header.metadata.is_empty());
    }

    #[test]
    fn unknown_data_size_has_no_duration() {
        let header = parse(&file(24, u32::MAX, 2, 16_000, 1, &[])).unwrap();
        assert_eq!((header.data_size, header.duration_samples), (None, None));
        assert_eq!(header.codec_name, "pcm_s8");
    }

    #[test]
    fn annotation_gives_the_five_reference_keys_case_insensitively() {
        let annotation = b"Title=Tone\nARTIST=Artist\ncomment=x\ntrack=3\nTitle=Again\0junk";
        let header = parse(&file(24 + annotation.len() as u32, 0, 3, 8000, 2, annotation)).unwrap();
        assert_eq!(
            header.metadata,
            vec![
                ("title", "Again".to_owned()),
                ("artist", "Artist".to_owned()),
                ("track", "3".to_owned())
            ]
        );
        assert_eq!(header.data_offset, 24 + annotation.len() as u64);
    }

    #[test]
    fn annotation_without_nul_keeps_the_last_value() {
        let annotation = b"genre=Jazz";
        let header = parse(&file(24 + annotation.len() as u32, 0, 1, 8000, 1, annotation)).unwrap();
        assert_eq!(header.metadata, vec![("genre", "Jazz".to_owned())]);
    }

    #[test]
    fn size_at_or_below_24_has_no_annotation() {
        let header = parse(&file(20, 0, 1, 8000, 1, &[])).unwrap();
        assert_eq!(header.data_offset, 24);
        assert_eq!(header.codec_name, "pcm_mulaw");
    }

    #[test]
    fn probe_needs_magic_and_five_non_zero_words() {
        assert_eq!(probe_score(&file(24, 1, 3, 8000, 1, &[])), 100);
        assert_eq!(probe_score(&file(24, 0, 3, 8000, 1, &[])), 0);
        assert_eq!(probe_score(&file(24, 1, 3, 8000, 1, &[])[..23]), 0);
        assert_eq!(probe_score(b"RIFF"), 0);
    }

    #[test]
    fn malformed_inputs_are_errors_with_an_offset() {
        assert!(matches!(parse(b"RIFF...."), Err(Error::Malformed(m)) if m.offset == 0));
        assert!(matches!(parse(&file(24, 0x8000_0000, 3, 8000, 1, &[])), Err(Error::Malformed(m)) if m.offset == 8));
        assert!(matches!(parse(&file(24, 0, 3, 0, 1, &[])), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file(24, 0, 3, 8000, 0, &[])), Err(Error::Malformed(_))));
        assert!(matches!(
            parse(&file(24, 0, 3, 8000, u32::MAX, &[])),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(24, 0, 3, u32::MAX, 1, &[])),
            Err(Error::Malformed(_))
        ));
        // The annotation is cut off: 10 bytes are declared, 4 are there.
        assert!(matches!(
            parse(&file(34, 0, 3, 8000, 1, b"abcd")),
            Err(Error::Malformed(_))
        ));
        let too_long = vec![b'a'; MAX_ANNOTATION_BYTES + 1];
        assert!(matches!(
            parse(&file((24 + too_long.len()) as u32, 0, 3, 8000, 1, &too_long)),
            Err(Error::Malformed(_))
        ));
        for len in 0..24 {
            assert!(parse(&file(24, 1, 3, 8000, 1, &[])[..len]).is_err(), "prefix {len}");
        }
    }

    #[test]
    fn adpcm_and_unknown_encodings_fall_back() {
        assert!(matches!(
            parse(&file(24, 0, 23, 8000, 1, &[])),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            parse(&file(24, 0, 0x3732_3632, 8000, 1, &[])),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            parse(&file(24, 0, 99, 8000, 1, &[])),
            Err(Error::Unsupported(_))
        ));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }
    }
}
