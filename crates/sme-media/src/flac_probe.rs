// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Daniel Verkamp
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the FLAC probe, 2026-10-29.
// Derived from: ffmpeg/libavformat/flacdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/demux.c @ 1041abdc962f

//! The FLAC probe (card D1 of the wiring plan): what `flac_read_header`, `flac_probe` and the stream analysis make
//! of a native FLAC file (`fLaC`, the metadata blocks, the frames).
//!
//! **Served:** a `STREAMINFO` with a sample count, 16 or 24 bits (the depths the reference encoder writes and the decoder
//! names `s16` and `s32`), 1 to 8 channels, an optional single `VORBIS_COMMENT` block (the format's tags, in file order),
//! and any `SEEKTABLE`, `PADDING` or `APPLICATION` blocks. **Falls back** ([`Error::Unsupported`] with the reason): pictures
//! (an attached-picture stream), cue sheets (chapters), a second comment block, comments FFmpeg acts on (`CHAPTERxxx`,
//! `METADATA_BLOCK_PICTURE`, ReplayGain, `WAVEFORMATEXTENSIBLE_CHANNEL_MASK`), ID3v2 tags in front, a file without a sample
//! count, other bit depths, and a file that does not start its frames right after the last block.

use crate::codec::CodecId;
use crate::flac_metadata;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::vorbis_comment;

/// The `fLaC` marker and the first block header, `STREAMINFO` and the first frame's sync word `flac_probe` reads.
const PROBE_BYTES: usize = 4 + 4 + 34;
/// Largest metadata region read (8 MiB); a bigger one is left to ffprobe.
const MAX_METADATA_BYTES: u64 = 8 << 20;
/// Most metadata blocks walked.
const MAX_BLOCKS: usize = 256;
/// `flac_probe` accepts sample rates up to this.
const MAX_SAMPLE_RATE: u32 = 655_350;
/// The probe window ffprobe reads before the format is certain (`PROBE_BUF_MIN`).
const PROBE_WINDOW: u64 = 2048;
/// FLAC metadata block types.
const BLOCK_CUESHEET: u8 = 5;
const BLOCK_PICTURE: u8 = 6;
const BLOCK_VORBIS_COMMENT: u8 = 4;

/// `strtol(value, NULL, 0)` as FFmpeg uses it for the channel mask, as the unsigned value it is then compared as;
/// `None` for a value whose digits could overflow.
fn strtol_base0(text: &str) -> Option<u64> {
    let trimmed = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let (negative, rest) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let (radix, digits) = match rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
        Some(hex) if hex.starts_with(|c: char| c.is_ascii_hexdigit()) => (16, hex),
        _ if rest.starts_with('0') => (8, rest),
        _ => (10, rest),
    };
    let count = digits.chars().take_while(|c| c.is_digit(radix)).count();
    if count > 15 {
        return None;
    }
    let value = u64::from_str_radix(digits.get(..count).unwrap_or(""), radix).unwrap_or(0);
    Some(if negative { value.wrapping_neg() } else { value })
}

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The `av_channel_layout_default` name of a FLAC channel count, as measured on the reference decoder (1 to 8).
fn layout_name(channels: u8) -> Option<&'static str> {
    Some(match channels {
        1 => "mono",
        2 => "stereo",
        3 => "2.1",
        4 => "4.0",
        5 => "5.0",
        6 => "5.1",
        7 => "6.1",
        8 => "7.1",
        _ => return None,
    })
}

/// Read the bounded metadata and retain the bytes needed for the FLAC sample entry.
pub(crate) fn read_head(source: &mut dyn ByteSource) -> Result<(flac_metadata::FlacMetadata, Vec<u8>)> {
    let len = source.len();
    // The block headers give the size of the metadata region.
    let mut position = 4u64;
    let mut last = false;
    let mut blocks = 0usize;
    while !last {
        blocks += 1;
        if blocks > MAX_BLOCKS || position.saturating_add(4) > len {
            return unsupported("metadata blocks that run past the end or are too many");
        }
        let mut header = [0u8; 4];
        source.read_exact_at(position, &mut header)?;
        last = header[0] & 0x80 != 0;
        let size = (u64::from(header[1]) << 16) | (u64::from(header[2]) << 8) | u64::from(header[3]);
        position += 4 + size;
        if position > MAX_METADATA_BYTES {
            return unsupported("metadata above 8 MiB");
        }
    }
    if position.saturating_add(2) > len {
        return unsupported("no audio frame after the metadata");
    }
    let prefix_len = usize::try_from(position + 2).unwrap_or(usize::MAX);
    let mut prefix = vec![0u8; prefix_len];
    source.read_exact_at(0, &mut prefix)?;
    let Some(meta) = flac_metadata::parse(&prefix)? else {
        return unsupported("no fLaC marker");
    };
    if prefix.get(prefix_len - 2).copied() != Some(0xff) || prefix.get(prefix_len - 1).is_none_or(|b| b & 0xfe != 0xf8)
    {
        return unsupported("the audio frames do not start right after the metadata");
    }
    if usize::try_from(position).ok() != Some(meta.audio_offset) {
        return unsupported("the metadata walk disagrees with the block headers");
    }

    Ok((meta, prefix))
}

/// Probes a native FLAC file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a broken
/// metadata block; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let (meta, prefix) = read_head(source)?;
    let position = meta.audio_offset as u64;

    // `flac_probe`: score 100 only for a plausible STREAMINFO.
    let info = meta.streaminfo;
    let plausible = info.min_block_size >= 16
        && info.max_block_size >= info.min_block_size
        && info.sample_rate != 0
        && info.sample_rate <= MAX_SAMPLE_RATE;
    if !plausible || len < PROBE_BYTES as u64 {
        return unsupported("a STREAMINFO that ffprobe scores below 100");
    }
    if info.total_samples == 0 {
        return unsupported("a STREAMINFO without a sample count");
    }
    // ffprobe prints a start time only once the parser has emitted a packet, which takes a second frame header (a file
    // of one frame, or cut inside its second, prints none): serve only files with room for two frames of the largest size.
    let audio_bytes = len - position;
    if info.max_frame_size == 0
        || info.total_samples <= u64::from(info.max_block_size)
        || audio_bytes < 2 * u64::from(info.max_frame_size)
    {
        return unsupported("a file of fewer than two FLAC frames or one cut inside the second");
    }
    let (sample_fmt, bits) = match info.bits_per_sample {
        16 => ("s16", 16),
        24 => ("s32", 24),
        _ => return unsupported("a bit depth other than 16 or 24"),
    };
    let Some(channel_layout) = layout_name(info.channels) else {
        return unsupported("more than eight channels");
    };

    // The metadata blocks that carry more than the stream's fields.
    let mut tags: Vec<(String, String)> = Vec::new();
    let mut comment_blocks = 0;
    let mut offset = 4usize;
    for block in &meta.blocks {
        let payload = offset + 4;
        match block.block_type {
            BLOCK_PICTURE => return unsupported("an attached picture"),
            BLOCK_CUESHEET => return unsupported("a cue sheet (chapters)"),
            BLOCK_VORBIS_COMMENT => {
                comment_blocks += 1;
                if comment_blocks > 1 {
                    return unsupported("a second Vorbis comment block");
                }
                let Some(bytes) = prefix.get(payload..payload + block.length) else {
                    return unsupported("a comment block outside the metadata");
                };
                let Ok(comments) = vorbis_comment::parse(bytes) else {
                    return unsupported("a Vorbis comment block FFmpeg reads differently");
                };
                if !comments.tags.complete {
                    return unsupported("a Vorbis comment block with unreadable entries");
                }
                tags = comments.tags.entries;
            }
            _ => {}
        }
        offset = payload + block.length;
    }
    for (index, (key, _)) in tags.iter().enumerate() {
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("chapter")
            || lower == "metadata_block_picture"
            || lower.starts_with("replaygain_")
            || lower.starts_with("r128_")
        {
            return unsupported("a Vorbis comment FFmpeg turns into chapters, a picture or ReplayGain");
        }
        if tags
            .iter()
            .skip(index + 1)
            .any(|(other, _)| other.eq_ignore_ascii_case(key))
        {
            return unsupported("two Vorbis comment keys that FFmpeg's key conversion merges");
        }
    }

    // `WAVEFORMATEXTENSIBLE_CHANNEL_MASK`: a valid mask sets the layout and leaves the tags (`flac_read_header`).
    let mut channel_layout = channel_layout;
    if let Some(at) = tags
        .iter()
        .position(|(key, _)| key.eq_ignore_ascii_case("WAVEFORMATEXTENSIBLE_CHANNEL_MASK"))
    {
        let mask = tags.get(at).and_then(|(_, value)| strtol_base0(value));
        match mask {
            Some(mask) if mask != 0 && mask & !0x3ffff == 0 => {
                match crate::channel_layout::named(mask).filter(|_| u32::from(info.channels) == mask.count_ones()) {
                    Some(name) => channel_layout = name,
                    None => return unsupported("a channel mask that names no layout of the stream's channel count"),
                }
                tags.remove(at);
            }
            Some(_) => {}
            None => return unsupported("a channel mask value this reader does not parse"),
        }
    }

    // ID3v2 in front is caught above: the marker must be the first four bytes.
    let rate = u64::from(info.sample_rate);
    let samples = info.total_samples;
    let Some(duration_us) = TimeValue::new(samples, info.sample_rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = Rational { num: 1, den: rate };
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: CodecId::Flac,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(info.sample_rate),
        channels: Some(u32::from(info.channels)),
        channel_layout: Some(channel_layout),
        level: None,
        bits_per_raw_sample: Some(bits),
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue {
            ticks: samples,
            time_base,
        }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: None,
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: "FLAC (Free Lossless Audio Codec)",
            mime_codec_string: "flac".to_owned(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some(sample_fmt),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(samples),
            extradata_size: 34,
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
            container: Container::Flac,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(bit_rate),
            probe_score: Some(100),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags,
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: position.max(PROBE_WINDOW),
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    #[test]
    fn strtol_reads_the_bases_c_does() {
        for (text, value) in [
            ("0x3", Some(3)),
            ("3", Some(3)),
            ("03", Some(3)),
            ("010", Some(8)),
            (" 0x3f", Some(0x3f)),
            ("0", Some(0)),
            ("abc", Some(0)),
            ("-1", Some(u64::MAX)),
            ("12abc", Some(12)),
            ("0x", Some(0)),
            ("99999999999999999999", None),
        ] {
            assert_eq!(strtol_base0(text), value, "{text}");
        }
    }

    #[test]
    fn the_layouts_follow_the_reference_defaults() {
        assert_eq!(layout_name(6), Some("5.1"));
        assert_eq!(layout_name(9), None);
    }

    #[test]
    fn a_stereo_fixture_is_probed_and_short_input_is_refused() {
        let bytes = include_bytes!("../tests/fixtures/flac/flac_stereo_48k_16.flac");
        let probed = probe(&mut SliceSource::new(bytes)).unwrap();
        assert_eq!(probed.format.container, Container::Flac);
        assert_eq!(probed.streams.first().and_then(|s| s.sample_rate), Some(48_000));
        for cut in [0, 3, 4, 8, 20, 42, 100] {
            assert!(
                probe(&mut SliceSource::new(bytes.get(..cut).unwrap())).is_err(),
                "{cut}"
            );
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_the_marker_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..600)) {
            let mut data = b"fLaC".to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
