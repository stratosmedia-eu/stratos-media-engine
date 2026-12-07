// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) The FFmpeg developers
// Copyright (c) 2007-2010 Stefano Sabatini
// Copyright (c) Stratos Contributors. Modified: Rust JSON and default probe writers.
// Derived from: jellyfin-ffmpeg/fftools/textformat/tf_default.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/fftools/ffprobe.c @ 7250de8375a4

//! The ffprobe JSON writer of the probe family (CLI-03): turns an
//! `sme_media` probe result into the JSON `ffprobe -print_format json -show_streams -show_chapters -show_format`
//! prints, in ffprobe's key order and layout (4-space indent, `tf_json.c`), so Jellyfin's parser reads it unchanged.
//!
//! Rules (CLI-02 J-01, J-02, J-04; checked against the reference build's output on the tiny fixtures,
//! `corpus/golden/fixtures-ffprobe/`):
//! - integers ffprobe holds as integers are JSON numbers (`index`, `width`, `channels`, `nb_streams`);
//! - rates, time bases, durations, sizes and bit rates are JSON strings (`"1/10240"`, `"0.200000"`, `"157160"`);
//! - a value SME does not know is **left out**, as ffprobe's JSON does for its optional fields (the Matroska stream
//!   `duration` is absent in the reference output, not `"N/A"`): J-03's "N/A" is not what the goldens show;
//! - strings are escaped as `tf_json.c` does.
//!
//! **The gate:** the writer only prints what the model holds. [`missing_fields`] names every field Jellyfin reads
//! that the result cannot give yet; `sme` answers a probe itself only when that list is empty and hands the command
//! to the configured ffprobe otherwise, so a server never sees a thinner answer than FFmpeg's.

use crate::args::CommandLine;
use sme_media::probe::{Container, ProbeResult, StreamInfo, StreamKind, TimeValue};
use std::fmt::Write as _;

/// Which sections the command asked for (`-show_streams`, `-show_chapters`, `-show_format`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sections {
    /// `-show_streams`.
    pub streams: bool,
    /// `-show_chapters`.
    pub chapters: bool,
    /// `-show_format`.
    pub format: bool,
}

impl Sections {
    /// The sections of a parsed ffprobe command.
    pub fn of(command: &CommandLine) -> Self {
        let has = |name: &str| command.global.iter().any(|o| o.name == name);
        Self {
            streams: has("show_streams"),
            chapters: has("show_chapters"),
            format: has("show_format"),
        }
    }
}

/// Facts about the input that are not in the probe result.
#[derive(Debug, Clone, Copy)]
pub struct InputFile<'a> {
    /// The input as written on the command line (ffprobe's `filename`).
    pub filename: &'a str,
    /// Its size in bytes.
    pub size: u64,
}

/// Fields ffprobe prints that the probe model cannot carry yet. Since Stratos uses `sme` as the front door for every
/// call, an answer must match ffprobe for every field it prints, not only those Jellyfin reads;
/// the continuous run found `codec_long_name` missing in served answers. Each entry leaves this
/// list when the writer prints it equal to the reference.
const NOT_IN_MODEL: &[&str] = &[];

/// The Jellyfin-read fields the answer would lack for this result and these sections; empty means `sme` can answer
/// the probe itself.
pub fn missing_fields(result: &ProbeResult, sections: Sections) -> Vec<&'static str> {
    let mut missing: Vec<&'static str> = NOT_IN_MODEL
        .iter()
        .copied()
        .filter(|field| {
            (sections.format && field.starts_with("format.")) || (sections.streams && field.starts_with("streams."))
        })
        .collect();
    if sections.chapters && !result.chapters_complete {
        missing.push("chapters");
    }
    if sections.format {
        let format = &result.format;
        if format.probe_score.is_none() {
            missing.push("format.probe_score");
        }
        if format.start_time.is_none() && format.container.has_start_time() {
            missing.push("format.start_time");
        }
        if !format.tags_complete {
            missing.push("format.tags");
        }
    }
    // Attachments also count towards `nb_streams` in a format-only request.
    if !result.format.attachments_complete {
        if sections.streams {
            missing.push("streams.attachments");
        } else if sections.format {
            missing.push("format.nb_streams");
        }
    }
    if sections.streams {
        for stream in &result.streams {
            if !stream.side_data_absent && !missing.contains(&"streams.side_data_list") {
                missing.push("streams.side_data_list");
            }
            if stream.kind == StreamKind::Audio
                && bits_per_sample(stream).is_none()
                && !missing.contains(&"streams.bits_per_sample")
            {
                missing.push("streams.bits_per_sample");
            }
            // An attachment of a MIME type with no codec name prints none.
            let codec_known = stream.codec_name() != "unknown" || stream.kind == StreamKind::Attachment;
            let checks: &[(bool, &'static str)] = &[
                (codec_known, "streams.codec_name"),
                (
                    stream.kind != StreamKind::Video
                        || stream.profile.is_some()
                        || matches!(
                            stream.codec,
                            sme_media::codec::CodecId::Png
                                | sme_media::codec::CodecId::Theora
                                | sme_media::codec::CodecId::Mpeg1Video
                        ),
                    "streams.profile",
                ),
                (
                    stream.kind != StreamKind::Video || stream.pix_fmt.is_some(),
                    "streams.pix_fmt",
                ),
                (
                    stream.kind != StreamKind::Audio || stream.profile.is_some() || !has_profiles(stream),
                    "streams.profile",
                ),
            ];
            let h264 = stream.codec == sme_media::codec::CodecId::H264;
            let record = &[
                (
                    stream.kind != StreamKind::Video || stream.level.is_some(),
                    "streams.level",
                ),
                (!h264 || stream.nal_length_size.is_some(), "streams.nal_length_size"),
                (
                    !h264 || stream.bits_per_raw_sample.is_some(),
                    "streams.bits_per_raw_sample",
                ),
            ];
            let rates = &[
                (stream.r_frame_rate.is_some(), "streams.r_frame_rate"),
                (stream.avg_frame_rate.is_some(), "streams.avg_frame_rate"),
            ];
            let more = &[
                (stream.tags_complete, "streams.tags"),
                // Every field ffprobe prints must be in the answer: a stream without them is left to ffprobe.
                (stream.ffprobe_extra.is_some(), "streams.ffprobe_fields"),
                // The aspect ratios, field order and colour come from the SPS and the container.
                (stream.video_signal_known, "streams.video_signal"),
                // For some audio codecs ffprobe works the bit rate out from the bitstream, which the probe does not.
                (stream.bit_rate_unstated_is_exact(), "streams.bit_rate"),
            ];
            for &(ok, field) in checks.iter().chain(rates).chain(record).chain(more) {
                if !ok && !missing.contains(&field) {
                    missing.push(field);
                }
            }
        }
    }
    missing
}

/// Audio codecs for which ffprobe prints a `profile` (AAC `LC`, DTS `DTS-HD MA`).
fn has_profiles(stream: &StreamInfo) -> bool {
    matches!(stream.codec_name(), "aac" | "dts")
}

/// ffprobe's `bits_per_sample` of an audio stream: 0 for the compressed codecs checked against the reference goldens
/// (AAC, Opus; `corpus/golden/fixtures-ffprobe/`), the raw bits per sample for PCM; `None` for every other codec
/// (not printed, and the gate counts it as missing).
fn bits_per_sample(stream: &StreamInfo) -> Option<u64> {
    if let Some(extra) = &stream.ffprobe_extra {
        if extra.bits_per_sample > 0 {
            return Some(u64::from(extra.bits_per_sample));
        }
    }
    matches!(
        stream.codec_name(),
        "aac"
            | "opus"
            | "ac3"
            | "eac3"
            | "mp2"
            | "mp3"
            | "dts"
            | "truehd"
            | "vorbis"
            | "speex"
            | "codec2"
            | "flac"
            | "alac"
            | "wavpack"
            | "tta"
            | "adpcm_adx"
            | "adpcm_psx"
            | "adpcm_ea_maxis_xa"
            | "atrac3"
            | "adpcm_thp"
            | "adpcm_thp_le"
            | "adpcm_ima_rad"
            | "wmav2"
            | "wmapro"
            | "qcelp"
            | "evrc"
            | "smv"
            | "4gv"
            | "twinvq"
            | "musepack7"
            | "musepack8"
            | "ape"
            | "tak"
            | "pcm_dvd"
    )
    .then_some(0)
}

/// The ffprobe JSON for `result`, with the sections asked for, ending in a newline like ffprobe's.
pub fn write_json(result: &ProbeResult, sections: Sections, input: InputFile<'_>) -> String {
    write_probe(Writer::default(), result, sections, input)
}

/// The default ffprobe writer with section wrappers and optional values.
pub fn write_default(result: &ProbeResult, sections: Sections, input: InputFile<'_>) -> String {
    write_probe(
        Writer {
            default_sections: Some(Vec::new()),
            ..Writer::default()
        },
        result,
        sections,
        input,
    )
}

fn write_probe(mut out: Writer, result: &ProbeResult, sections: Sections, input: InputFile<'_>) -> String {
    out.open('{');
    if sections.streams {
        out.key("streams");
        out.open('[');
        for stream in &result.streams {
            write_stream(&mut out, stream, result.format.container);
        }
        out.close(']');
    }
    if sections.chapters {
        out.key("chapters");
        out.open('[');
        for chapter in &result.chapters {
            write_chapter(&mut out, chapter);
        }
        out.close(']');
    }
    if sections.format {
        let format = &result.format;
        out.key("format");
        out.open('{');
        out.string("filename", input.filename);
        out.int("nb_streams", result.streams.len() as u64);
        out.int(
            "nb_programs",
            u64::from(matches!(format.container, Container::MpegTs { .. })),
        );
        out.int("nb_stream_groups", 0);
        out.string("format_name", format.format_name());
        if format.probe_score.is_some() {
            out.string("format_long_name", format.container.ffprobe_format_long_name());
        }
        if let Some(seconds) = format.start_time.and_then(|t| t.ffprobe_seconds()) {
            out.string("start_time", &seconds);
        }
        if let Some(seconds) = format.duration.and_then(|d| d.ffprobe_seconds()) {
            out.string("duration", &seconds);
        }
        out.string("size", &input.size.to_string());
        // ffprobe prints a bit rate only above zero (`fmt_ctx->bit_rate > 0`, else N/A, which JSON leaves out).
        if let Some(bit_rate) = format.bit_rate.filter(|&rate| rate > 0) {
            out.string("bit_rate", &bit_rate.to_string());
        }
        if let Some(score) = format.probe_score {
            out.int("probe_score", u64::from(score));
        }
        write_tags(&mut out, None, &format.tags);
        out.close('}');
    }
    out.close('}');
    if out.default_sections.is_none() {
        out.text.push('\n');
    }
    out.text
}

fn write_stream(out: &mut Writer, stream: &StreamInfo, container: Container) {
    out.open('{');
    out.int("index", stream.index as u64);
    // An attachment of a MIME type FFmpeg names no codec for has neither a codec name nor a long name.
    if stream.kind != StreamKind::Attachment || stream.codec_name() != "unknown" {
        out.string("codec_name", stream.codec_name());
    }
    let extra = stream.ffprobe_extra.as_ref();
    if let Some(extra) = extra.filter(|e| !e.codec_long_name.is_empty()) {
        out.string("codec_long_name", extra.codec_long_name);
    }
    out.optional("profile", stream.profile.as_deref(), "unknown");
    out.string("codec_type", stream.kind.name());
    out.string("codec_tag_string", &stream.codec_tag_string());
    out.string("codec_tag", &format!("0x{:04x}", stream.codec_tag));
    if let Some(extra) = extra.filter(|e| !e.mime_codec_string.is_empty()) {
        out.string("mime_codec_string", &extra.mime_codec_string);
    }
    if stream.kind == StreamKind::Subtitle {
        // The size the decoder reports for bitmap subtitles (PGS).
        if let (Some(width), Some(height)) = (stream.width, stream.height) {
            out.int("width", u64::from(width));
            out.int("height", u64::from(height));
        } else {
            out.optional("width", None, "N/A");
            out.optional("height", None, "N/A");
        }
    }
    if stream.kind == StreamKind::Video {
        if let Some(width) = stream.width {
            out.int("width", u64::from(width));
        }
        if let Some(height) = stream.height {
            out.int("height", u64::from(height));
        }
        if let Some((coded_width, coded_height)) = extra.and_then(|e| e.coded_size) {
            out.int("coded_width", u64::from(coded_width));
            out.int("coded_height", u64::from(coded_height));
        }
        if let Some(b_frames) = extra.and_then(|e| e.has_b_frames) {
            out.int("has_b_frames", u64::from(b_frames));
        }
        let ratio = stream
            .sample_aspect_ratio
            .map(|ratio| format!("{}:{}", ratio.num, ratio.den));
        out.optional("sample_aspect_ratio", ratio.as_deref(), "N/A");
        let ratio = stream
            .display_aspect_ratio
            .map(|ratio| format!("{}:{}", ratio.num, ratio.den));
        out.optional("display_aspect_ratio", ratio.as_deref(), "N/A");
        if let Some(pix_fmt) = &stream.pix_fmt {
            out.string("pix_fmt", pix_fmt);
        }
        if let Some(level) = stream.level {
            out.raw_int("level", i64::from(level));
        }
        for (key, value) in [
            ("color_range", stream.color_range),
            ("color_space", stream.color_space),
            ("color_transfer", stream.color_transfer),
            ("color_primaries", stream.color_primaries),
            ("chroma_location", extra.and_then(|e| e.chroma_location)),
            ("field_order", stream.field_order),
        ] {
            out.optional(
                key,
                value,
                if key == "chroma_location" {
                    "unspecified"
                } else {
                    "unknown"
                },
            );
        }
        // HEVC streams carry the (empty) multiview lists of FFmpeg 8 after the field order.
        if stream.codec == sme_media::codec::CodecId::Hevc && extra.is_some() {
            out.string("view_ids_available", "");
            out.string("view_pos_available", "");
        }
        // MPEG-4 Part 2: the decoder's exported options (`mpeg4videodec.c`:4070). `divx_packed` is `false` because the answer is
        // given only for a stream without a DivX user data marker (`mpeg4_vol_of`).
        if stream.codec == sme_media::codec::CodecId::Mpeg4 && extra.is_some() {
            let quarter = sme_media::mpeg4_vol::parse(&stream.codec_private).is_ok_and(|vol| vol.quarter_sample);
            out.string("quarter_sample", if quarter { "true" } else { "false" });
            out.string("divx_packed", "false");
        }
        // H.264 in length-prefixed units (`avcC`): `is_avc` and the prefix size, as text, in ffprobe's order.
        if let Some(size) = stream.nal_length_size {
            out.string("is_avc", if size == 0 { "false" } else { "true" });
            out.string("nal_length_size", &size.to_string());
        }
    }
    if stream.kind == StreamKind::Audio {
        if let Some(format) = extra.and_then(|e| e.sample_fmt) {
            out.string("sample_fmt", format);
        }
        if let Some(rate) = stream.sample_rate {
            out.string("sample_rate", &rate.to_string());
        }
        if let Some(channels) = stream.channels {
            out.int("channels", u64::from(channels));
        }
        if let Some(layout) = stream.channel_layout {
            out.string("channel_layout", layout);
        }
        if let Some(bits) = bits_per_sample(stream) {
            out.int("bits_per_sample", bits);
        }
        if let Some(extra) = extra {
            out.int("initial_padding", u64::from(extra.initial_padding));
            // ffprobe prints the downmix fields of an AC-3 or E-AC-3 stream as zeros whatever its bitstream says (measured
            // on files with and without mixing metadata).
            if matches!(
                stream.codec,
                sme_media::codec::CodecId::Ac3 | sme_media::codec::CodecId::Eac3
            ) {
                out.string("dmix_mode", "0");
                for key in ["ltrt_cmixlev", "ltrt_surmixlev", "loro_cmixlev", "loro_surmixlev"] {
                    out.string(key, "0.000000");
                }
            }
        }
    }
    if let Container::MpegTs { ts_id, packet_size } = container {
        out.string("ts_id", &ts_id.to_string());
        out.string("ts_packetsize", &packet_size.to_string());
    }
    if let Some(id) = extra.and_then(|e| e.id) {
        out.string("id", &format!("0x{id:x}"));
    }
    // Both rates are printed together before the time base; a video stream without them is not answered (the gate).
    if let (Some(real), Some(average)) = (stream.r_frame_rate, stream.avg_frame_rate) {
        out.string("r_frame_rate", &real.to_string());
        out.string("avg_frame_rate", &average.to_string());
    }
    out.string("time_base", &stream.time_base.to_string());
    if let Some(extra) = extra {
        if container.has_start_time() {
            out.int("start_pts", extra.start_pts);
            let scale = u32::try_from(stream.time_base.den).unwrap_or(1);
            if let Some(seconds) = TimeValue::new(extra.start_pts, scale).ffprobe_seconds() {
                out.string("start_time", &seconds);
            }
        }
        if let Some(duration_ts) = extra.duration_ts {
            out.int("duration_ts", duration_ts);
        } else {
            out.optional("duration_ts", None, "N/A");
        }
    }
    let duration = stream.duration.and_then(|d| d.ffprobe_seconds());
    out.optional("duration", duration.as_deref(), "N/A");
    let rate = stream.bit_rate.filter(|&rate| rate > 0).map(|rate| rate.to_string());
    out.optional("bit_rate", rate.as_deref(), "N/A");
    out.optional("max_bit_rate", None, "N/A");
    let bits = stream.bits_per_raw_sample.map(|bits| bits.to_string());
    out.optional("bits_per_raw_sample", bits.as_deref(), "N/A");
    let frames = stream.nb_frames.map(|frames| frames.to_string());
    out.optional("nb_frames", frames.as_deref(), "N/A");
    out.optional("nb_read_frames", None, "N/A");
    out.optional("nb_read_packets", None, "N/A");
    if let Some(extra) = extra.filter(|e| e.extradata_size > 0) {
        out.int("extradata_size", extra.extradata_size as u64);
    }
    out.key("disposition");
    out.open('{');
    let d = stream.disposition;
    if extra.is_some() {
        // All of ffprobe's keys in its order; the flags the model does not hold are 0 for the streams that have `extra`.
        for (key, value) in [
            ("default", d.default),
            ("dub", d.dub),
            ("original", d.original),
            ("comment", d.comment),
            ("lyrics", false),
            ("karaoke", false),
            ("forced", d.forced),
            ("hearing_impaired", d.hearing_impaired),
            ("visual_impaired", d.visual_impaired),
            ("clean_effects", false),
            ("attached_pic", d.attached_pic),
            ("timed_thumbnails", false),
            ("non_diegetic", false),
            ("captions", false),
            ("descriptions", false),
            ("metadata", false),
            ("dependent", false),
            ("still_image", false),
            ("multilayer", false),
        ] {
            out.int(key, u64::from(value));
        }
    } else {
        // The keys the model holds, in ffprobe's order.
        for (key, value) in [
            ("default", d.default),
            ("dub", d.dub),
            ("original", d.original),
            ("comment", d.comment),
            ("forced", d.forced),
            ("hearing_impaired", d.hearing_impaired),
            ("visual_impaired", d.visual_impaired),
            ("attached_pic", d.attached_pic),
        ] {
            out.int(key, u64::from(value));
        }
    }
    out.close('}');
    write_tags(out, stream.language.as_deref(), &stream.tags);
    let audio_service_type = extra.and_then(|e| e.audio_service_type);
    let has_side_data = !stream.side_data.is_empty() || audio_service_type.is_some();
    if has_side_data {
        out.key("side_data_list");
        out.open('[');
        if let Some(service_type) = audio_service_type {
            out.open('{');
            out.string("side_data_type", "Audio Service Type");
            out.int("service_type", u64::from(service_type));
            out.close('}');
        }
        for sd in &stream.side_data {
            match sd {
                sme_media::probe::SideData::CpbProperties {
                    max_bit_rate,
                    buffer_size,
                } => {
                    out.open('{');
                    out.string("side_data_type", "CPB properties");
                    out.int("max_bitrate", *max_bit_rate);
                    out.int("min_bitrate", 0);
                    out.int("avg_bitrate", 0);
                    out.int("buffer_size", *buffer_size);
                    out.raw_int("vbv_delay", -1);
                    out.close('}');
                }
                sme_media::probe::SideData::MasteringDisplay(md) => {
                    out.open('{');
                    out.string("side_data_type", "Mastering display metadata");
                    out.string("red_x", &format!("{}/{}", md.primaries[0][0], md.chroma_denominator));
                    out.string("red_y", &format!("{}/{}", md.primaries[0][1], md.chroma_denominator));
                    out.string("green_x", &format!("{}/{}", md.primaries[1][0], md.chroma_denominator));
                    out.string("green_y", &format!("{}/{}", md.primaries[1][1], md.chroma_denominator));
                    out.string("blue_x", &format!("{}/{}", md.primaries[2][0], md.chroma_denominator));
                    out.string("blue_y", &format!("{}/{}", md.primaries[2][1], md.chroma_denominator));
                    out.string(
                        "white_point_x",
                        &format!("{}/{}", md.white_point[0], md.chroma_denominator),
                    );
                    out.string(
                        "white_point_y",
                        &format!("{}/{}", md.white_point[1], md.chroma_denominator),
                    );
                    out.string(
                        "min_luminance",
                        &format!("{}/{}", md.min_luminance, md.min_luminance_denominator),
                    );
                    out.string(
                        "max_luminance",
                        &format!("{}/{}", md.max_luminance, md.max_luminance_denominator),
                    );
                    out.close('}');
                }
                sme_media::probe::SideData::MasteringDisplayRatios(md) => {
                    out.open('{');
                    out.string("side_data_type", "Mastering display metadata");
                    // ffprobe prints the primaries and the luminance groups only when the metadata has them.
                    if let (Some(primaries), Some(white)) = (&md.display_primaries, &md.white_point) {
                        for (name, value) in [
                            ("red_x", primaries[0][0]),
                            ("red_y", primaries[0][1]),
                            ("green_x", primaries[1][0]),
                            ("green_y", primaries[1][1]),
                            ("blue_x", primaries[2][0]),
                            ("blue_y", primaries[2][1]),
                            ("white_point_x", white[0]),
                            ("white_point_y", white[1]),
                        ] {
                            out.string(name, &value.to_string());
                        }
                    }
                    if let Some([min, max]) = &md.luminance {
                        out.string("min_luminance", &min.to_string());
                        out.string("max_luminance", &max.to_string());
                    }
                    out.close('}');
                }
                sme_media::probe::SideData::ContentLightLevel(cl) => {
                    out.open('{');
                    out.string("side_data_type", "Content light level metadata");
                    out.int("max_content", cl.max_content);
                    out.int("max_average", cl.max_average);
                    out.close('}');
                }
                sme_media::probe::SideData::FrameCropping(crop) => {
                    out.open('{');
                    out.string("side_data_type", "Frame Cropping");
                    out.int("crop_top", u64::from(crop.top));
                    out.int("crop_bottom", u64::from(crop.bottom));
                    out.int("crop_left", u64::from(crop.left));
                    out.int("crop_right", u64::from(crop.right));
                    out.close('}');
                }
                sme_media::probe::SideData::DoviConfiguration(dovi) => {
                    out.open('{');
                    out.string("side_data_type", "DOVI configuration record");
                    out.int("dv_version_major", u64::from(dovi.version_major));
                    out.int("dv_version_minor", u64::from(dovi.version_minor));
                    out.int("dv_profile", u64::from(dovi.profile));
                    out.int("dv_level", u64::from(dovi.level));
                    out.int("rpu_present_flag", u64::from(dovi.rpu_present));
                    out.int("el_present_flag", u64::from(dovi.enhancement_layer_present));
                    out.int("bl_present_flag", u64::from(dovi.base_layer_present));
                    out.int("dv_bl_signal_compatibility_id", u64::from(dovi.compatibility_id));
                    let compression = match dovi.metadata_compression {
                        0 => "none",
                        1 => "limited",
                        2 => "reserved",
                        3 => "extended",
                        _ => "unknown",
                    };
                    out.string("dv_md_compression", compression);
                    out.close('}');
                }
            }
        }
        out.close(']');
    }
    out.close('}');
}

fn write_chapter(out: &mut Writer, chapter: &sme_media::probe::Chapter) {
    out.open('{');
    out.raw_int("id", chapter.id);
    out.string("time_base", &chapter.time_base.to_string());
    out.int("start", chapter.start);
    let scale = u32::try_from(chapter.time_base.den).unwrap_or(1);
    let seconds = |ticks: u64| TimeValue::new(ticks, scale).ffprobe_seconds();
    if let Some(text) = seconds(chapter.start) {
        out.string("start_time", &text);
    }
    if let Some(end) = chapter.end {
        out.int("end", end);
        if let Some(text) = seconds(end) {
            out.string("end_time", &text);
        }
    }
    write_tags(out, None, &chapter.tags);
    out.close('}');
}

/// ffprobe prints `tags` only when there is one. In a stream's tags the language goes in after `creation_time` (which the
/// MP4 demuxer sets before it) and before the others, as the demuxers' order is; the file's tags (`language` is `None`)
/// keep the order of the model.
fn write_tags(out: &mut Writer, language: Option<&str>, tags: &[(String, String)]) {
    if language.is_none() && tags.is_empty() {
        return;
    }
    out.key("tags");
    out.open('{');
    let (first, rest): (Vec<_>, Vec<_>) = if language.is_some() {
        tags.iter().partition(|(key, _)| key == "creation_time")
    } else {
        (Vec::new(), tags.iter().collect())
    };
    for (key, value) in first {
        out.string(key, value);
    }
    if let Some(language) = language {
        out.string("language", language);
    }
    for (key, value) in rest {
        out.string(key, value);
    }
    out.close('}');
}

/// ffprobe's JSON layout: 4 spaces per level, `"key": value`, a comma before every item but the first of a level,
/// and an empty array as `[`, a blank line, `]` (as the reference prints `"chapters": [`).
#[derive(Default)]
struct Writer {
    text: String,
    /// Per open level: whether it has an item yet.
    levels: Vec<bool>,
    /// A key was written; the next value goes on its line.
    after_key: bool,
    default_sections: Option<Vec<&'static str>>,
    next_section: Option<&'static str>,
}

impl Writer {
    fn indent(&mut self) {
        for _ in 0..self.levels.len() {
            self.text.push_str("    ");
        }
    }

    /// Starts an item of the current level: the comma and newline before it, unless it follows its key.
    fn item(&mut self) {
        if self.after_key {
            self.after_key = false;
            return;
        }
        if let Some(has_items) = self.levels.last_mut() {
            if *has_items {
                self.text.push(',');
            }
            *has_items = true;
            self.text.push('\n');
            self.indent();
        }
    }

    fn key(&mut self, key: &str) {
        if self.default_sections.is_some() {
            self.next_section = Some(match key {
                "streams" => "STREAM",
                "chapters" => "CHAPTER",
                "format" => "FORMAT",
                "disposition" => "DISPOSITION:",
                "tags" => "TAG:",
                "side_data_list" => "SIDE_DATA",
                _ => "",
            });
            return;
        }
        self.item();
        escape_into(&mut self.text, key);
        self.text.push_str(": ");
        self.after_key = true;
    }

    fn open(&mut self, bracket: char) {
        if let Some(sections) = &mut self.default_sections {
            // An array supplies the section name to each of its children.
            let section = self
                .next_section
                .take()
                .unwrap_or_else(|| sections.last().copied().unwrap_or(""));
            sections.push(section);
            if bracket == '{' && !section.is_empty() && !section.ends_with(':') {
                let _ = writeln!(self.text, "[{section}]");
            }
            return;
        }
        self.item();
        self.text.push(bracket);
        self.levels.push(false);
    }

    fn close(&mut self, bracket: char) {
        if let Some(sections) = &mut self.default_sections {
            if let Some(section) = sections.pop()
                && bracket == '}'
                && !section.is_empty()
                && !section.ends_with(':')
            {
                let _ = writeln!(self.text, "[/{section}]");
            }
            return;
        }
        let had_items = self.levels.pop().unwrap_or(false);
        self.text.push('\n');
        if !had_items && bracket == ']' {
            self.text.push('\n');
        }
        self.indent();
        self.text.push(bracket);
    }

    fn optional(&mut self, key: &str, value: Option<&str>, default: &str) {
        if let Some(value) = value.or_else(|| self.default_sections.as_ref().map(|_| default)) {
            self.string(key, value);
        }
    }

    fn default_field(&mut self, key: &str, value: impl std::fmt::Display) -> bool {
        let Some(sections) = &self.default_sections else {
            return false;
        };
        let prefix = sections
            .last()
            .filter(|section| section.ends_with(':'))
            .copied()
            .unwrap_or("");
        let _ = writeln!(self.text, "{prefix}{key}={value}");
        true
    }

    fn string(&mut self, key: &str, value: &str) {
        if self.default_field(key, value) {
            return;
        }
        self.key(key);
        self.item();
        escape_into(&mut self.text, value);
    }

    fn raw_int(&mut self, key: &str, value: i64) {
        if self.default_field(key, value) {
            return;
        }
        self.key(key);
        self.item();
        let _ = write!(self.text, "{value}");
    }

    fn int(&mut self, key: &str, value: u64) {
        if self.default_field(key, value) {
            return;
        }
        self.key(key);
        self.item();
        let _ = write!(self.text, "{value}");
    }
}

/// Writes `value` as a JSON string the way `tf_json.c` escapes it: `\` `"` `\b` `\f` `\n` `\r` `\t`, other control
/// characters below 32 as `\u00xx`.
fn escape_into(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 32 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn escaped(value: &str) -> String {
        let mut out = String::new();
        escape_into(&mut out, value);
        out
    }

    #[test]
    fn escape_into_follows_tf_json() {
        assert_eq!(escaped("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(escaped("\u{08}\u{0C}\n\r\t"), r#""\b\f\n\r\t""#);
        assert_eq!(escaped("\u{01}\u{1F}é"), "\"\\u0001\\u001fé\"");
    }

    #[test]
    fn writer_lays_out_nested_objects_and_an_empty_array_like_ffprobe() {
        let mut w = Writer::default();
        w.open('{');
        w.key("a");
        w.open('[');
        w.close(']');
        w.key("b");
        w.open('{');
        w.int("n", 1);
        w.string("s", "x");
        w.close('}');
        w.close('}');
        assert_eq!(
            w.text,
            "{\n    \"a\": [\n\n    ],\n    \"b\": {\n        \"n\": 1,\n        \"s\": \"x\"\n    }\n}"
        );
    }
}
