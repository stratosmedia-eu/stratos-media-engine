// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006,2011 Konstantin Shishkov
// Copyright (c) 2007 Benjamin Zores <ben@geexbox.org>
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the WavPack probe, 2026-10-30.
// Derived from: ffmpeg/libavformat/wvdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/apetag.c @ 1041abdc962f

//! The WavPack probe: what `wv_probe`, `wv_read_header` and `ff_ape_parse_tag` make of a `.wv` file.
//!
//! **Served:** a file whose first block with samples gives an 8 to 32-bit integer or a float stream of a known rate (the
//! flags' table or a rate sub-block) and a channel mask that names a layout, with a total sample count and an optional APEv2
//! tag of text items at the end. The duration is the total sample count; the sample format is the decoder's (`s16p` up to
//! 16 bits, `s32p` above, `fltp` for float). **Falls back** ([`Error::Unsupported`] with the reason): DSD, an unknown total,
//! a file with an ID3v1 tag, an APE tag with a binary item (a cover) or an item that is empty or not UTF-8, an APE tag FFmpeg
//! refuses (it then reads none), and a mask that names no layout.

use crate::apetag;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::wavpack_header::{HEADER_SIZE, VERSIONS, first_block_is_consistent, parse_header, stream_params};

/// Most blocks without samples skipped before the first one with samples.
const MAX_EMPTY_BLOCKS: usize = 64;
/// Most blocks followed to the end of the first frame (one per channel pair or so; WavPack allows 4096 channels).
const MAX_FRAME_BLOCKS: usize = 256;
/// An ID3v1 tag's size.
const ID3V1_BYTES: u64 = 128;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes a WavPack file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len <= 32 {
        return unsupported("a file too short for the WavPack probe");
    }
    let mut position = 0u64;
    let mut first = None;
    for _ in 0..MAX_EMPTY_BLOCKS {
        if position + HEADER_SIZE as u64 > len {
            return unsupported("no block with samples");
        }
        let mut head = [0u8; HEADER_SIZE];
        source.read_exact_at(position, &mut head)?;
        let Ok(header) = parse_header(&head) else {
            return unsupported("a block header FFmpeg refuses");
        };
        if !VERSIONS.contains(&header.version) {
            return unsupported("a WavPack version FFmpeg does not read");
        }
        let body = position + HEADER_SIZE as u64;
        if body + u64::from(header.blocksize) > len {
            return unsupported("a block that runs past the end of the file");
        }
        if header.samples == 0 {
            position = body + u64::from(header.blocksize);
            continue;
        }
        let mut block = vec![0u8; usize::try_from(header.blocksize).unwrap_or(0)];
        source.read_exact_at(body, &mut block)?;
        first = Some((header, block, body));
        break;
    }
    let Some((header, block, body)) = first else {
        return unsupported("no block with samples");
    };
    // The first block of a file starts at 0; a stream whose first block is not the first of its file is left alone.
    let Ok(params) = stream_params(&header, &block) else {
        return unsupported("block parameters this reader does not model");
    };
    // The decoder gets a frame only when every block of it is there (up to the one with the final-block flag): a multichannel
    // file cut inside its first frame never decodes, and ffprobe then prints no sample format.
    let mut frame_end = body + u64::from(header.blocksize);
    let mut last = header;
    for _ in 0..MAX_FRAME_BLOCKS {
        if last.final_block {
            break;
        }
        if frame_end + HEADER_SIZE as u64 > len {
            return unsupported("the first frame is cut: its final block is not in the file");
        }
        let mut head = [0u8; HEADER_SIZE];
        source.read_exact_at(frame_end, &mut head)?;
        let Ok(next) = parse_header(&head) else {
            return unsupported("a block header FFmpeg refuses inside the first frame");
        };
        frame_end += HEADER_SIZE as u64 + u64::from(next.blocksize);
        if frame_end > len {
            return unsupported("the first frame is cut: its final block is not in the file");
        }
        last = next;
    }
    if !last.final_block {
        return unsupported("a first frame of more blocks than this reader follows");
    }
    if !first_block_is_consistent(&header, &block) {
        return unsupported("a first block whose sub-blocks do not fit its flags (the decoder would refuse it)");
    }
    if header.total_samples == 0xFFFF_FFFF || header.total_samples == 0 {
        return unsupported("a stream without a total sample count");
    }
    let Some(channel_layout) = crate::channel_layout::named(u64::from(params.channel_mask)) else {
        return unsupported("a channel mask that names no layout");
    };
    let channels = params.channel_mask.count_ones();

    // The tags: `ff_ape_parse_tag` at the end, else the ID3v1 tag `wv_read_header` falls back to (not modelled here).
    let tags = apetag::read_tail_tags(source, len)?;
    if tags.entries.is_empty() && len >= ID3V1_BYTES {
        let mut id3 = [0u8; 3];
        source.read_exact_at(len - ID3V1_BYTES, &mut id3)?;
        if &id3 == b"TAG" {
            return unsupported("an ID3v1 tag");
        }
    }

    let samples = u64::from(header.total_samples);
    let rate = params.rate;
    let Some(duration_us) = TimeValue::new(samples, rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = Rational {
        num: 1,
        den: u64::from(rate),
    };
    // The decoder's format: float is `fltp`, up to 16 bits `s16p`, else `s32p`.
    let sample_fmt = if params.float {
        "fltp"
    } else if params.bits <= 16 {
        "s16p"
    } else {
        "s32p"
    };
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: CodecId::WavPack,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(rate),
        channels: Some(channels),
        channel_layout: Some(channel_layout),
        level: None,
        bits_per_raw_sample: Some(params.bits),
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
            codec_long_name: crate::codec_long_name::long_name(&CodecId::WavPack).unwrap_or_default(),
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some(sample_fmt),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(samples),
            extradata_size: 2,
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
            container: Container::WavPack,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(100),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: tags.entries,
            tags_complete: tags.complete,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: (body + u64::from(header.blocksize)).saturating_add(HEADER_SIZE as u64),
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const STEREO: &[u8] = include_bytes!("../tests/fixtures/wavpack/wavpack_st_16.wv");
    const SURROUND: &[u8] = include_bytes!("../tests/fixtures/wavpack/wavpack_51_24.wv");
    const TAGGED: &[u8] = include_bytes!("../tests/fixtures/wavpack/ape_tagged.wv");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_reference_files_give_rate_layout_depth_and_the_total_as_duration() {
        let result = probed(SURROUND);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::WavPack, Some(100))
        );
        let stream = result.streams.first().expect("one stream");
        assert_eq!(stream.codec, CodecId::WavPack);
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.channel_layout),
            (Some(48_000), Some(6), Some("5.1"))
        );
        assert_eq!(stream.bits_per_raw_sample, Some(24));
        assert_eq!(stream.ffprobe_extra.as_ref().and_then(|e| e.sample_fmt), Some("s32p"));
        assert_eq!(stream.duration.map(|d| d.ticks), Some(9600));
        assert_eq!(
            probed(STEREO)
                .streams
                .first()
                .and_then(|s| s.ffprobe_extra.as_ref())
                .and_then(|e| e.sample_fmt),
            Some("s16p")
        );
    }

    #[test]
    fn ape_items_become_format_tags_in_file_order() {
        let keys: Vec<String> = probed(TAGGED).format.tags.into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["title", "artist", "encoder"]);
    }

    #[test]
    fn cut_files_and_other_data_are_unsupported_or_errors() {
        assert!(matches!(
            probe(&mut SliceSource::new(&STEREO[..HEADER_SIZE + 50])),
            Err(Error::Unsupported(text)) if text.contains("past the end")
        ));
        assert!(probe(&mut SliceSource::new(b"RIFF")).is_err());
        let mut flipped = STEREO.to_vec();
        flipped[0] = b'x';
        assert!(probe(&mut SliceSource::new(&flipped)).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for bytes in [STEREO, SURROUND, TAGGED] {
            for cut in 0..bytes.len().min(300) {
                let _ = probe(&mut SliceSource::new(bytes.get(..cut).unwrap_or_default()));
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = STEREO[..HEADER_SIZE].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
