// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Benjamin Zores <ben@geexbox.org>
// Copyright (c) Stratos Contributors. Modified: ported the Monkey's Audio probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/ape.c @ 1041abdc962f

//! Probe implementation for Monkey's Audio (APE).
//!
//! Maps FFmpeg's `ape_read_header` into `sme probe` through the header port in [`crate::ape_header`]: one or two channels
//! at the header's rate, 8, 16 or 24 bits (`u8p`, `s16p`, `s32p`), the stream duration `total_samples` in 1/rate ticks and
//! `nb_frames` the frame count. The packets are not read: their timestamps are fixed by the seek table.
//! Falls back to ffprobe for an APE tag at the end of the file, a compression level other than 2000, and a header the port
//! refuses.

use crate::ape_header::{self, ApeHeader};
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;

/// The last frame's size limit checked here: the reader's `INT_MAX - 3`, less the 3 bytes its alignment skip may add.
const LAST_FRAME_LIMIT: i64 = 0x7FFF_FFFF - 6;
/// The largest header read: the descriptor, the header and the seek table (four bytes per frame). A table that does not fit
/// goes to ffprobe.
const MAX_HEADER_BYTES: u64 = 64 * 1024;
/// The size of an APE tag footer, which sits at the end of the file (`ff_ape_parse_tag` reads it there).
const APE_FOOTER_BYTES: u64 = 32;
/// The codec extradata the reader keeps (`APE_EXTRADATA_SIZE`): the version, the compression and the format flags.
const EXTRADATA_BYTES: usize = 6;
/// The compression levels the reference answers (`fast`, `normal`, `high`, `extra high`, `insane`); other values are refused
/// by its decoder.
const SERVED_COMPRESSIONS: [u16; 5] = [1000, 2000, 3000, 4000, 5000];

/// The sample format ffprobe prints for the coded bits per sample.
fn sample_format(bits: u16) -> Option<&'static str> {
    match bits {
        8 => Some("u8p"),
        16 => Some("s16p"),
        24 => Some("s32p"),
        _ => None,
    }
}

/// Whether the file ends with an APE tag footer.
fn has_ape_footer(source: &mut dyn ByteSource, len: u64) -> Result<bool> {
    if len < APE_FOOTER_BYTES {
        return Ok(false);
    }
    let mut footer = [0u8; 8];
    source.read_exact_at(len - APE_FOOTER_BYTES, &mut footer)?;
    Ok(&footer == b"APETAGEX")
}

/// Probe a Monkey's Audio file using its header and seek table.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let mut prefix = vec![0u8; usize::try_from(len.min(MAX_HEADER_BYTES)).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    let header: ApeHeader =
        ape_header::parse(&prefix).map_err(|_| Error::Unsupported("an APE header this reader does not model"))?;
    if header.channels == 0 || header.channels > 2 {
        return Err(Error::Unsupported("an APE stream with other than one or two channels"));
    }
    let sample_fmt = sample_format(header.bits_per_sample)
        .ok_or(Error::Unsupported("an APE sample size this probe does not serve"))?;
    if !SERVED_COMPRESSIONS.contains(&header.compression_level) {
        return Err(Error::Unsupported("an APE compression level this probe does not serve"));
    }
    if header.total_samples == 0 || header.sample_rate == 0 || header.sample_rate > i32::MAX as u32 {
        return Err(Error::Unsupported("an APE file with no samples or an unusual rate"));
    }
    // The last frame's size is the rest of the file (less the WAV tail) or, when that is not positive,
    // `finalframeblocks * 8`; the reader refuses either above `INT_MAX - 3`. Both bounds are checked without the tail.
    let rest = i64::try_from(len)
        .unwrap_or(i64::MAX)
        .saturating_sub(header.last_frame_offset);
    let final_blocks_bytes = i64::from(header.final_frame_blocks) * 8;
    if rest > LAST_FRAME_LIMIT || final_blocks_bytes > LAST_FRAME_LIMIT {
        return Err(Error::Unsupported("an APE last frame near the reader's size limit"));
    }
    // The decoder refuses the extra-high level 5000 before version 3930 (`ape_decode_init`).
    if header.compression_level == 5000 && header.version < 3930 {
        return Err(Error::Unsupported(
            "an APE compression level the decoder refuses for this version",
        ));
    }
    if has_ape_footer(source, len)? {
        return Err(Error::Unsupported("an APE file with an APE tag"));
    }

    let time_base = Rational {
        num: 1,
        den: u64::from(header.sample_rate),
    };
    let ticks = header.total_samples;
    let duration = TimeValue { ticks, time_base };
    let duration_us = duration
        .in_units(1_000_000)
        .ok_or(Error::Unsupported("APE duration does not fit in microseconds"))?;
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;

    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: CodecId::Ape,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(header.sample_rate),
        channels: Some(u32::from(header.channels)),
        channel_layout: Some(if header.channels == 1 { "mono" } else { "stereo" }),
        level: None,
        bits_per_raw_sample: Some(u32::from(header.bits_per_sample)),
        nal_length_size: None,
        codec_tag: u32::from_le_bytes(*b"APE "),
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(duration),
        language: None,
        disposition: Disposition::default(),
        bit_rate: None,
        nb_frames: Some(u64::from(header.total_frames)),
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: "Monkey's Audio",
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some(sample_fmt),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(ticks),
            extradata_size: EXTRADATA_BYTES,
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

    let format = FormatInfo {
        container: Container::Ape,
        duration: Some(TimeValue::new(duration_us, 1_000_000)),
        bit_rate: Some(format_bit_rate).filter(|&rate| rate > 0),
        probe_score: Some(100),
        start_time: Some(TimeValue::new(0, 1_000_000)),
        tags: Vec::new(),
        tags_complete: true,
        attachments_complete: true,
    };

    Ok(ProbeResult {
        format,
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

    const MODERN_STEREO: &[u8] = include_bytes!("../tests/fixtures/ape_probe/modern_3990_stereo_44k.ape");

    #[test]
    fn modern_stereo_matches_the_reference() {
        // ffprobe: duration_ts=664552 (1/44100) duration=15.069206, nb_frames=10, sample_fmt s16p, codec_tag APE
        let result = probe(&mut SliceSource::new(MODERN_STEREO)).expect("probe");
        assert_eq!(result.format.container, Container::Ape);
        assert_eq!(result.format.format_name(), "ape");
        assert_eq!(
            result.format.duration.and_then(|d| d.ffprobe_seconds()),
            Some("15.069206".to_string())
        );
        let stream = &result.streams[0];
        assert_eq!(stream.codec, CodecId::Ape);
        assert_eq!(stream.nb_frames, Some(10));
        assert_eq!(stream.bits_per_raw_sample, Some(16));
        assert_eq!(stream.codec_tag, u32::from_le_bytes(*b"APE "));
        assert_eq!(stream.ffprobe_extra.as_ref().and_then(|e| e.sample_fmt), Some("s16p"));
    }

    #[test]
    fn sample_sizes_map_to_ffprobe_formats() {
        assert_eq!(sample_format(8), Some("u8p"));
        assert_eq!(sample_format(16), Some("s16p"));
        assert_eq!(sample_format(24), Some("s32p"));
        assert_eq!(sample_format(32), None);
    }

    #[test]
    fn an_ape_tag_and_a_cut_header_are_left_to_ffprobe() {
        let mut tagged = MODERN_STEREO.to_vec();
        tagged.extend_from_slice(b"APETAGEX");
        tagged.extend_from_slice(&[0; 24]);
        assert!(matches!(
            probe(&mut SliceSource::new(&tagged)),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            probe(&mut SliceSource::new(&MODERN_STEREO[..40])),
            Err(Error::Unsupported(_))
        ));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe(&mut SliceSource::new(&bytes));
        }
    }
}
