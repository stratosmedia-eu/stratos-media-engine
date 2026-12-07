// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the NIST SPHERE probe rules (duration, sample sizes, metadata) to Rust, 2026-11-02.
// Derived from: ffmpeg/libavformat/nistspheredec.c @ 1041abdc962f

//! The NIST SPHERE probe: what `nist_probe` and `nist_read_header` make of a `NIST_1A` file with PCM, A-law or
//! μ-law.
//!
//! **Served:** a SPHERE file ([`nist_header::parse`]) with a channel count, a sample rate and a sample size of 8, 16, 24 or
//! 32 bits (or A-law or μ-law), with no `sample_count` key and audio after the header. The stream is at the header's rate,
//! its bit rate is `rate * channels * bits`, and it has no channel layout (ffprobe prints `unknown`). The duration is the
//! data bytes over the block align, rounded to the nearest whole frame with halves going up, in ticks of `1/rate` (the
//! reference estimates the duration from the file size and the bit rate, so every whole byte counts).
//! **Falls back** ([`Error::Unsupported`] with the reason): a `sample_count` key (the reference takes the duration from it),
//! no audio after the header, a sample size that is not 8, 16, 24 or 32 bits, a sample rate of zero, and every other coding
//! the header port refuses.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::nist_header::{self, NistHeader};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;
use crate::tag_list::TagList;

/// Most bytes of a tag key or value the reference reads (`char key[32]`, `%31s`).
const TAG_TOKEN_MAX: usize = 31;
/// The header keys the reader takes itself; every other line is a metadata entry (`key type value`).
const KNOWN_KEYS: &[&[u8]] = &[
    b"channel_count",
    b"sample_byte_format",
    b"sample_coding",
    b"sample_count",
    b"sample_n_bytes",
    b"sample_rate",
    b"sample_sig_bits",
];

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The codec of a NIST header name: codec, `sample_fmt`, bits of the codec.
fn codec_of(name: &str) -> Option<(CodecId, &'static str, u32)> {
    Some(match name {
        "pcm_s8" => (CodecId::PcmS8, "u8", 8),
        "pcm_s16le" => (CodecId::PcmS16le, "s16", 16),
        "pcm_s16be" => (CodecId::PcmS16be, "s16", 16),
        "pcm_s24le" => (CodecId::PcmS24le, "s32", 24),
        "pcm_s24be" => (CodecId::PcmS24be, "s32", 24),
        "pcm_s32le" => (CodecId::PcmS32le, "s32", 32),
        "pcm_s32be" => (CodecId::PcmS32be, "s32", 32),
        "pcm_alaw" => (CodecId::PcmAlaw, "s16", 8),
        "pcm_mulaw" => (CodecId::PcmMulaw, "s16", 8),
        _ => return None,
    })
}

/// Whether the header text (the bytes up to the header size) has a `sample_count` key: the reference then takes the
/// duration from that key, which this probe does not read.
fn has_sample_count(header_bytes: &[u8]) -> bool {
    header_bytes
        .split(|&byte| byte == b'\n')
        .any(|line| line.starts_with(b"sample_count"))
}

/// The metadata of the header (`nistspheredec.c`: every line the reader does not know is `key type value`, stored with
/// `av_dict_set`). Lines are read from the third line up to `end_head`.
///
/// **Falls back** ([`Error::Unsupported`]) for a line that is not three tokens of printable ASCII, a token longer than
/// the reader's 31 bytes, a key that repeats (the reference appends to it), a quote or backslash (the JSON escaping is not
/// reproduced here), and a list the tag list marks incomplete.
fn header_tags(header_bytes: &[u8]) -> Result<TagList> {
    let mut tags = TagList::default();
    for line in header_bytes.split(|&byte| byte == b'\n').skip(2) {
        if line.starts_with(b"end_head") {
            break;
        }
        if KNOWN_KEYS.iter().any(|key| line.starts_with(key)) {
            continue;
        }
        if !line
            .iter()
            .all(|&byte| byte == b' ' || byte == b'\t' || (byte.is_ascii_graphic() && byte != b'"' && byte != b'\\'))
        {
            return unsupported("a NIST metadata line with bytes this probe does not reproduce");
        }
        let mut tokens = line
            .split(|&byte| byte == b' ' || byte == b'\t')
            .filter(|token| !token.is_empty());
        let (Some(key), Some(_type), Some(value), None) = (tokens.next(), tokens.next(), tokens.next(), tokens.next())
        else {
            return unsupported("a NIST metadata line that is not key, type and value");
        };
        if key.len() > TAG_TOKEN_MAX || value.len() > TAG_TOKEN_MAX {
            return unsupported("a NIST metadata token longer than the reader keeps");
        }
        let (Ok(key), Ok(value)) = (std::str::from_utf8(key), std::str::from_utf8(value)) else {
            return unsupported("a NIST metadata line that is not text");
        };
        if tags.entries.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
            return unsupported("a NIST metadata key that repeats (the reference appends to it)");
        }
        tags.set(key, value.to_owned());
    }
    if !tags.complete {
        return unsupported("more NIST metadata than the tag list keeps");
    }
    Ok(tags)
}

/// Probes a NIST SPHERE file with PCM, A-law or μ-law.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`nist_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let max_header = usize::try_from(nist_header::MAX_HEADER_BYTES).unwrap_or(0);
    let read = usize::try_from(len).map_or(max_header, |len| len.min(max_header));
    let mut head = vec![0u8; read];
    source.read_exact_at(0, &mut head)?;
    let header: NistHeader = nist_header::parse(&head)?;
    let header_bytes = head
        .get(..usize::try_from(header.data_offset).unwrap_or(usize::MAX))
        .unwrap_or_default();
    if has_sample_count(header_bytes) {
        return unsupported("a NIST sample_count key: the reference takes the duration from it");
    }
    let Some((codec, sample_fmt, bits)) = codec_of(header.codec_name) else {
        return unsupported("a NIST sample coding without a served codec");
    };
    if header.bits_per_sample != bits {
        return unsupported("a NIST sample size that the codec does not take");
    }
    let Ok(rate) = u32::try_from(header.sample_rate) else {
        return unsupported("a NIST file without a sample rate");
    };
    if rate == 0 {
        return unsupported("a NIST file without a sample rate");
    }
    if header.data_offset >= len {
        return unsupported("no NIST data after the header");
    }
    let channels = u64::from(header.channels);
    let frame_bytes = u64::from(header.block_align);
    if channels == 0 || frame_bytes == 0 {
        return unsupported("a NIST block align of zero");
    }
    let data_bytes = len - header.data_offset;
    // ffprobe's duration: the data bytes over the block align, rounded to the nearest frame with halves going up
    // (measured: 4001 bytes of 4-byte frames give 1000, 4003 give 1001, 2001 bytes of 2-byte frames give 1001). Integer
    // form: (2 * bytes + frame) / (2 * frame).
    let ticks = (2 * data_bytes + frame_bytes) / (2 * frame_bytes);
    let time_base = Rational {
        num: 1,
        den: u64::from(rate),
    };
    let Some(duration_us) = TimeValue::new(ticks, rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    let bit_rate = u64::from(rate) * channels * u64::from(bits);
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let tags = header_tags(header_bytes)?;
    let long_name = crate::codec_long_name::long_name(&codec).unwrap_or_default();
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(rate),
        channels: Some(header.channels),
        channel_layout: None,
        level: None,
        // ffprobe prints the raw depth for 24 and 32 bits only (measured on the reference).
        bits_per_raw_sample: matches!(bits, 24 | 32).then_some(bits),
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue { ticks, time_base }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: Some(bit_rate),
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some(sample_fmt),
            bits_per_sample: bits,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(ticks),
            extradata_size: 0,
            audio_service_type: None,
        }),
        sample_aspect_ratio: None,
        display_aspect_ratio: None,
        field_order: None,
        color_range: None,
        color_space: None,
        color_transfer: None,
        color_primaries: None,
        video_signal_known: true,
        codec_private: Vec::new(),
    };
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Nist,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(nist_header::PROBE_MAX)),
            start_time: None,
            tags: tags.entries,
            tags_complete: tags.complete,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const MONO16: &[u8] = include_bytes!("../tests/fixtures/nist/mono16_1000.nist");
    const STEREO16: &[u8] = include_bytes!("../tests/fixtures/nist/stereo16_rem2.nist");
    const MONO24: &[u8] = include_bytes!("../tests/fixtures/nist/mono24_rem1.nist");
    const TAGS: &[u8] = include_bytes!("../tests/fixtures/nist/tags.nist");
    const SAMPLE_COUNT: &[u8] = include_bytes!("../tests/fixtures/nist/sample_count.nist");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    fn ticks(result: &ProbeResult) -> Option<u64> {
        result
            .streams
            .first()
            .and_then(|s| s.duration.as_ref())
            .map(|d| d.ticks)
    }

    #[test]
    fn whole_frames_give_the_frame_count() {
        // 1000 frames of 2 bytes.
        assert_eq!(ticks(&probed(MONO16)), Some(1000));
    }

    #[test]
    fn a_partial_frame_rounds_to_the_nearest_frame_with_halves_up() {
        // 4002 data bytes of 4-byte frames: 1000.5 frames, which the reference gives as 1001 (stereo16_rem2).
        assert_eq!(ticks(&probed(STEREO16)), Some(1001));
        // 3001 data bytes of 3-byte frames: 1000.33 frames, down to 1000 (mono24_rem1).
        assert_eq!(ticks(&probed(MONO24)), Some(1000));
    }

    #[test]
    fn the_24_bit_raw_depth_is_printed_and_the_16_bit_is_not() {
        let mono24 = probed(MONO24).streams.into_iter().next().expect("one stream");
        assert_eq!(mono24.bits_per_raw_sample, Some(24));
        let mono16 = probed(MONO16).streams.into_iter().next().expect("one stream");
        assert_eq!(mono16.bits_per_raw_sample, None);
    }

    #[test]
    fn metadata_lines_become_format_tags_in_file_order() {
        let tags = probed(TAGS).format.tags;
        assert_eq!(
            tags,
            vec![
                ("database_id".to_owned(), "abcd".to_owned()),
                ("sample_min".to_owned(), "-5".to_owned()),
            ]
        );
    }

    #[test]
    fn a_sample_count_key_is_left_to_ffprobe() {
        assert!(matches!(
            probe(&mut SliceSource::new(SAMPLE_COUNT)),
            Err(Error::Unsupported(text)) if text.contains("sample_count")
        ));
    }

    #[test]
    fn a_header_with_no_data_is_left_to_ffprobe() {
        let header_only = &MONO16[..1024];
        assert!(matches!(
            probe(&mut SliceSource::new(header_only)),
            Err(Error::Unsupported(text)) if text.contains("no NIST data")
        ));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..MONO16.len().min(1200) {
            let _ = probe(&mut SliceSource::new(MONO16.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_the_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MONO16[..1024].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
