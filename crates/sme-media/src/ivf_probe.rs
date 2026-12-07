// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2010 Reimar Döffinger
// Copyright (c) 2010 David Conrad
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the IVF probe, 2026-10-30.
// Derived from: ffmpeg/libavformat/ivfdec.c @ 1041abdc962f

//! The IVF probe: what `ivf_read_header` makes of an IVF file with VP8, VP9 or AV1, with the fields ffprobe's decoders
//! and parsers add from the first frame.
//!
//! **Served:** a header whose frame count is the number of frames in the file, whose timestamps run 0, 1, 2, ... (the time
//! base is the frame duration), and whose first frame is a key frame the readers below model: VP8 (`vp8_frame_header.rs`: the
//! profile and the size), VP9 (`vp9_header.rs`: profile, depth, subsampling, range, colour space; the codec string by
//! `vpcc::vp9_level`) and AV1 (the sequence header OBU of the first temporal unit through `av1_config.rs`, which also gives
//! the extradata size). **Falls back** ([`Error::Unsupported`] with the reason): another fourcc, a frame count that differs
//! from the frames, other timestamps, a first frame that is not a key frame, VP9 in 4:4:0 or RGB, a frame size different from the
//! header's, a time base whose frame rate ffprobe estimates differently, and any frame the readers refuse.

use crate::av1_config;
use crate::codec::CodecId;
use crate::ivf_header;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::video_signal;
use crate::vp8_frame_header;
use crate::vp9_header;
use crate::vpcc::{self, Vpcc};

/// The IVF file header and a frame header.
const FILE_HEADER: u64 = 32;
const FRAME_HEADER: u64 = 12;
/// Most frames walked and largest first frame read.
const MAX_FRAMES: u32 = 1 << 20;
const MAX_FIRST_FRAME: u64 = 4 << 20;
/// ffprobe sets an average frame rate too when the frame rate is under 5 (measured: 1/4 sets it, 1/5 does not).
const SLOW_RATE: u64 = 5;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Probes an IVF file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < FILE_HEADER + FRAME_HEADER {
        return unsupported("a file too short for the IVF probe");
    }
    let mut head = [0u8; FILE_HEADER as usize];
    source.read_exact_at(0, &mut head)?;
    let Ok(header) = ivf_header::parse(&head) else {
        return unsupported("an IVF header or codec tag FFmpeg does not read");
    };
    if header.time_base_num == 0 || header.time_base_den == 0 || header.frame_count == 0 {
        return unsupported("a zero time base or frame count");
    }
    if header.frame_count > MAX_FRAMES {
        return unsupported("too many frames to walk");
    }

    // The frames: their timestamps and the first one.
    let mut position = FILE_HEADER;
    let mut first_frame: Option<Vec<u8>> = None;
    for index in 0..header.frame_count {
        if position + FRAME_HEADER > len {
            return unsupported("fewer frames in the file than the header says");
        }
        let mut frame = [0u8; FRAME_HEADER as usize];
        source.read_exact_at(position, &mut frame)?;
        let size = u64::from(u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]));
        let pts = u64::from_le_bytes([
            frame[4], frame[5], frame[6], frame[7], frame[8], frame[9], frame[10], frame[11],
        ]);
        if pts != u64::from(index) {
            return unsupported("timestamps other than 0, 1, 2, ...");
        }
        let body = position + FRAME_HEADER;
        if body + size > len {
            return unsupported("a frame that runs past the end of the file");
        }
        if index == 0 {
            if size == 0 || size > MAX_FIRST_FRAME {
                return unsupported("an empty or huge first frame");
            }
            let mut bytes = vec![0u8; usize::try_from(size).unwrap_or(0)];
            source.read_exact_at(body, &mut bytes)?;
            first_frame = Some(bytes);
        }
        position = body + size;
    }
    if position != len {
        return unsupported("bytes after the last frame the header counts");
    }
    let Some(first) = first_frame else {
        return unsupported("no frames");
    };

    // The frame rate ffprobe estimates from the timestamps: the time base's reciprocal when it is not 1/1.
    // FFmpeg keeps the time base reduced; a slow one makes it set an average frame rate as well (not modelled).
    let g = gcd(u64::from(header.time_base_den), u64::from(header.time_base_num));
    let (num, den) = (u64::from(header.time_base_num) / g, u64::from(header.time_base_den) / g);
    if den < num.saturating_mul(SLOW_RATE) {
        return unsupported("a slow time base (ffprobe sets an average frame rate)");
    }
    let g = gcd(den, num);
    let r_frame_rate = Rational {
        num: den / g,
        den: num / g,
    };
    let (width, height) = (u32::from(header.width), u32::from(header.height));

    let long_name;
    let codec;
    let profile: Option<String>;
    let pix_fmt: Option<String>;
    let mut level = Some(-99);
    let mut field_order = None;
    let mut color_range = None;
    let mut color_space = None;
    let mut color_transfer = None;
    let mut color_primaries = None;
    let mut sar = None;
    let mut mime: String;
    let coded = (width, height);
    let mut extradata_size = 0usize;
    match header.codec_name {
        "vp8" => {
            let Ok(frame) = vp8_frame_header::parse(&first) else {
                return unsupported("a VP8 frame header FFmpeg reads differently");
            };
            if !frame.key_frame
                || frame.width.map(u32::from) != Some(width)
                || frame.height.map(u32::from) != Some(height)
            {
                return unsupported("a first VP8 frame that is not a key frame of the header's size");
            }
            codec = CodecId::Vp8;
            long_name = "On2 VP8";
            profile = Some(frame.profile.to_string());
            pix_fmt = Some("yuv420p".to_owned());
            field_order = Some("progressive");
            mime = "vp8".to_owned();
        }
        "vp9" => {
            let Ok(frame) = vp9_header::parse_key_frame(&first) else {
                return unsupported("a first VP9 frame that is not a key frame this reader reads");
            };
            if frame.width != width || frame.height != height {
                return unsupported("a VP9 frame size different from the header's");
            }
            let (code, suffix) = match (frame.subsampling_x, frame.subsampling_y) {
                (true, true) => (1u8, ""),
                (true, false) => (2, "422"),
                (false, false) => (3, "444"),
                (false, true) => return unsupported("VP9 in 4:4:0"),
            };
            let depth = match frame.bit_depth {
                8 => "",
                10 => "10le",
                12 => "12le",
                _ => return unsupported("a VP9 depth FFmpeg has no format for"),
            };
            if matches!(frame.color_space, 0 | 3) {
                return unsupported("VP9 in RGB or with a reserved colour space");
            }
            let base = if suffix.is_empty() {
                "yuv420p"
            } else if suffix == "422" {
                "yuv422p"
            } else {
                "yuv444p"
            };
            pix_fmt = Some(format!("{base}{depth}"));
            let record = Vpcc {
                profile: frame.profile,
                level: 0,
                bit_depth: frame.bit_depth,
                chroma_subsampling: code,
                full_range: frame.full_range,
            };
            let signal = video_signal::vp9(
                video_signal::ContainerVideo::default(),
                Some(record),
                Some(frame),
                width,
                height,
            );
            if !signal.known {
                return unsupported("a VP9 frame whose colour fields this reader does not model");
            }
            color_range = signal.color_range;
            color_space = signal.color_space;
            color_transfer = signal.color_transfer;
            color_primaries = signal.color_primaries;
            codec = CodecId::Vp9;
            long_name = "Google VP9";
            profile = Some(format!("Profile {}", frame.profile));
            // `set_vp9_codec_str`: the level from the size; the average frame rate is 0/0, which decides by size alone.
            let level_code = vpcc::vp9_level(width, height, Some((0, 0)));
            mime = format!("vp09.{:02}.{:02}.{:02}", frame.profile, level_code, frame.bit_depth);
        }
        _ => {
            let Ok(units) = av1_config::obu_ranges(&first, 64) else {
                return unsupported("an AV1 temporal unit this reader does not walk");
            };
            let Some(&(_, from, to)) = units.iter().find(|(kind, ..)| *kind == 1) else {
                return unsupported("an AV1 first frame without a sequence header");
            };
            let obu = first.get(from..to).unwrap_or_default();
            let Ok(seq) = av1_config::parse_sequence_header_obu(obu) else {
                return unsupported("an AV1 sequence header FFmpeg reads differently");
            };
            // The extradata is the `av1C` record (4 bytes) and the sequence header OBU.
            let mut record = vec![
                0x81,
                (seq.profile << 5) | seq.level,
                (seq.tier << 7)
                    | (u8::from(seq.bit_depth >= 10) << 6)
                    | (u8::from(seq.bit_depth == 12) << 5)
                    | (u8::from(seq.monochrome) << 4)
                    | (u8::from(seq.chroma_subsampling_x) << 3)
                    | (u8::from(seq.chroma_subsampling_y) << 2)
                    | seq.chroma_sample_position,
                0,
            ];
            record.extend_from_slice(obu);
            let Some(config) = crate::codec_config::parse_av1(&record) else {
                return unsupported("an AV1 configuration this reader does not model");
            };
            if seq.operating_point_idc != 0 {
                return unsupported("an AV1 stream with scalability layers");
            }
            if seq.max_frame_width != width || seq.max_frame_height != height {
                return unsupported("an AV1 sequence header whose size is not the IVF header's");
            }
            let signal = video_signal::av1(video_signal::ContainerVideo::default(), Some(seq), width, height);
            if !signal.known {
                return unsupported("an AV1 stream whose colour fields this reader does not model");
            }
            codec = CodecId::Av1;
            long_name = "Alliance for Open Media AV1";
            profile = config.profile.map(str::to_owned);
            pix_fmt = config.pix_fmt.map(str::to_owned);
            level = config.level;
            color_range = signal.color_range;
            color_space = signal.color_space;
            color_transfer = signal.color_transfer;
            color_primaries = signal.color_primaries;
            sar = Some(Rational { num: 1, den: 1 });
            // The parser's extradata is the sequence header OBU itself.
            extradata_size = obu.len();
            mime = format!(
                "av01.{}.{:02}{}.{:02}",
                seq.profile,
                seq.level,
                if seq.tier != 0 { "H" } else { "M" },
                seq.bit_depth,
            );
            if seq.color_description_present {
                mime.push_str(&format!(
                    ".{}.{}{}{}.{:02}.{:02}.{:02}.{}",
                    u8::from(seq.monochrome),
                    u8::from(seq.chroma_subsampling_x),
                    u8::from(seq.chroma_subsampling_y),
                    seq.chroma_sample_position,
                    seq.color_primaries,
                    seq.transfer_characteristics,
                    seq.matrix_coefficients,
                    seq.color_range,
                ));
            }
        }
    }
    let dar = sar.and_then(|_| {
        let g = gcd(u64::from(width), u64::from(height)).max(1);
        (width > 0 && height > 0).then(|| Rational {
            num: u64::from(width) / g,
            den: u64::from(height) / g,
        })
    });

    let frames = u64::from(header.frame_count);
    let time_base = Rational { num, den };
    let duration = TimeValue {
        ticks: frames,
        time_base,
    };
    let Some(duration_us) = duration.in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Video,
        codec,
        profile,
        width: Some(width),
        height: Some(height),
        pix_fmt,
        sample_rate: None,
        channels: None,
        channel_layout: None,
        level,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: u32::from_le_bytes(
            head.get(8..12)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .unwrap_or_default(),
        ),
        r_frame_rate: Some(r_frame_rate),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(duration),
        language: None,
        disposition: Disposition::default(),
        bit_rate: None,
        nb_frames: Some(frames),
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: long_name,
            mime_codec_string: mime,
            coded_size: Some(coded),
            has_b_frames: Some(0),
            chroma_location: None,
            sample_fmt: None,
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(frames),
            extradata_size,
            audio_service_type: None,
        }),
        sample_aspect_ratio: sar,
        display_aspect_ratio: dar,
        field_order,
        color_range,
        color_space,
        color_transfer,
        color_primaries,
        video_signal_known: true,
        codec_private: Vec::new(),
    };
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Ivf,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(98),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: len.min(FILE_HEADER + FRAME_HEADER + MAX_FIRST_FRAME),
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const VP8: &[u8] = include_bytes!("../tests/fixtures/ivf/vp8_64.ivf");
    const VP9: &[u8] = include_bytes!("../tests/fixtures/ivf/vp9_64.ivf");
    const AV1: &[u8] = include_bytes!("../tests/fixtures/ivf/av1_64.ivf");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn each_codec_gives_the_fields_of_its_first_frame() {
        let vp8 = probed(VP8);
        let stream = vp8.streams.first().expect("one stream");
        assert_eq!(
            (stream.codec_tag_string(), stream.profile.as_deref()),
            ("VP80".to_owned(), Some("0"))
        );
        let vp9 = probed(VP9);
        let stream = vp9.streams.first().expect("one stream");
        assert_eq!(stream.profile.as_deref(), Some("Profile 0"));
        assert_eq!(
            stream.ffprobe_extra.as_ref().map(|e| e.mime_codec_string.as_str()),
            Some("vp09.00.10.08")
        );
        let av1 = probed(AV1);
        let stream = av1.streams.first().expect("one stream");
        assert_eq!((stream.profile.as_deref(), stream.level), (Some("Main"), Some(0)));
        assert_eq!(stream.ffprobe_extra.as_ref().map(|e| e.extradata_size), Some(13));
        assert_eq!(stream.r_frame_rate, Some(Rational { num: 25, den: 1 }));
        assert_eq!(av1.format.probe_score, Some(98));
    }

    #[test]
    fn a_wrong_frame_count_and_a_slow_time_base_are_unsupported() {
        let mut count = VP8.to_vec();
        count[24..28].copy_from_slice(&9u32.to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&count)),
            Err(Error::Unsupported(text)) if text.contains("fewer frames")
        ));
        let mut slow = VP8.to_vec();
        slow[16..20].copy_from_slice(&2u32.to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&slow)),
            Err(Error::Unsupported(text)) if text.contains("slow time base")
        ));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for bytes in [VP8, VP9, AV1] {
            for cut in 0..bytes.len().min(300) {
                let _ = probe(&mut SliceSource::new(bytes.get(..cut).unwrap_or_default()));
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn random_frames_after_the_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = VP9[..32].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
