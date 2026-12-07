// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: ported to Rust (the colour name tables), 2026-10-23.
// Derived from: ffmpeg/libavutil/pixdesc.c @ 1041abdc962f

//! What ffprobe prints for the aspect ratio, field order and colour of a video stream, combined from the container
//! and the H.264 SPS the way FFmpeg's demuxers and decoder do:
//!
//! - **colour**: the decoder exports the SPS's VUI (`h264_slice.c`: the range when the signal type is present, primaries,
//!   transfer and matrix when the colour description is), but the container's values (Matroska `Colour`, MP4 `colr`) win
//!   over it where it sets any ([`resolve`]);
//! - **sample aspect ratio**: the container's (MP4 `pasp`, Matroska display size) when it has one, otherwise the VUI's
//!   (`av_guess_sample_aspect_ratio`); the display aspect ratio is `width * sar : height * sar`, reduced;
//! - **field order**: progressive when the container says so, or when the SPS has only frames and no picture structure SEI.
//!
//! A stream whose answer depends on something not read (several SPS, a field-coded stream, a container box this reader does
//! not know) is [`VideoSignal::known`] `false`, and the `sme` program leaves it to ffprobe.

use crate::frame_rate::reduce;
use crate::h264_sps::Sps;
use crate::hevc_sps::Sps as HevcSps;
use crate::probe::Rational;

/// The fields of a stream as ffprobe prints them (`None`: ffprobe prints nothing, the value is unknown).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoSignal {
    /// `sample_aspect_ratio`.
    pub sample_aspect_ratio: Option<Rational>,
    /// `display_aspect_ratio`.
    pub display_aspect_ratio: Option<Rational>,
    /// `field_order` (`progressive`).
    pub field_order: Option<&'static str>,
    /// `color_range` (`tv`, `pc`).
    pub color_range: Option<&'static str>,
    /// `color_space`.
    pub color_space: Option<&'static str>,
    /// `color_transfer`.
    pub color_transfer: Option<&'static str>,
    /// `color_primaries`.
    pub color_primaries: Option<&'static str>,
    /// `true` when these seven are what ffprobe prints for the stream.
    pub known: bool,
}

/// What the container says about the stream (all optional; the numbers default to "unspecified").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContainerVideo {
    /// The sample aspect ratio (MP4 `pasp`, Matroska display size over pixel size).
    pub sample_aspect_ratio: Option<(u64, u64)>,
    /// `AVColorRange` number (0 unspecified, 1 limited, 2 full).
    pub color_range: u8,
    /// Primaries, transfer and matrix numbers; 2 is "unspecified".
    pub primaries: u8,
    /// Transfer characteristics number.
    pub transfer: u8,
    /// Matrix coefficients number.
    pub matrix: u8,
    /// The chroma sample location the container states (Matroska `ChromaSitingHorz`/`Vert`); `None` when it states none.
    pub chroma_location: Option<&'static str>,
    /// The container says the pictures are progressive.
    pub progressive: bool,
    /// The container has something this reader cannot apply (an interlaced flag, a `fiel` box, a cropped or stereo
    /// picture): the answer is then not known.
    pub unsupported: bool,
}

impl Default for ContainerVideo {
    fn default() -> Self {
        Self {
            sample_aspect_ratio: None,
            color_range: 0,
            primaries: 2,
            transfer: 2,
            matrix: 2,
            chroma_location: None,
            progressive: false,
            unsupported: false,
        }
    }
}

impl ContainerVideo {
    /// Whether the container sets any of primaries, transfer and matrix (the three travel together, see [`resolve`]).
    fn has_colour_description(&self) -> bool {
        (self.primaries, self.transfer, self.matrix) != (2, 2, 2)
    }
}

/// The colours ffprobe prints: the container's values win over the decoder's (`parameters_from_context`,
/// libavformat/demux.c:2588): the range when the container sets one; the three of primaries, transfer and matrix, all
/// together, when the container sets any of them (an unset one stays unspecified); the chroma location when it states one.
/// `decoder` is the range (0 for none) and the three numbers the decoder exports.
fn resolve(container: &ContainerVideo, decoder: (u8, (u8, u8, u8))) -> (u8, (u8, u8, u8)) {
    let range = if container.color_range != 0 {
        container.color_range
    } else {
        decoder.0
    };
    let triple = if container.has_colour_description() {
        (container.primaries, container.transfer, container.matrix)
    } else {
        decoder.1
    };
    (range, triple)
}

/// Whether `value` is a number of the colour property (`primaries`, `transfer` or `matrix`) that ffprobe can print: 2
/// ("unspecified") or one `av_color_*_name` knows.
pub fn colour_number_named(property: ColourProperty, value: u8) -> bool {
    value == 2
        || match property {
            ColourProperty::Primaries => primaries_name(value).is_some(),
            ColourProperty::Transfer => transfer_name(value).is_some(),
            ColourProperty::Matrix => space_name(value).is_some(),
        }
}

/// The number of a colour property from the name ffprobe prints; a missing name is 2 ("unspecified"), an unknown one `None`.
pub fn colour_number_of(property: ColourProperty, name: Option<&str>) -> Option<u8> {
    let Some(name) = name else { return Some(2) };
    let table: fn(u8) -> Option<&'static str> = match property {
        ColourProperty::Primaries => primaries_name,
        ColourProperty::Transfer => transfer_name,
        ColourProperty::Matrix => space_name,
    };
    (0u8..=255).find(|&n| table(n) == Some(name))
}

/// The three colour numbers of a colour description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourProperty {
    /// `color_primaries`.
    Primaries,
    /// `color_trc`.
    Transfer,
    /// `colorspace`.
    Matrix,
}

/// The pixel format the decoder reports: a full-range 8-bit YUV picture is the `yuvj` format (H.264 `get_pixel_format`,
/// h264_slice.c:882 to 906, from the range the VUI or else the container gives; HEVC `hevc/ps.c:952`, from the VUI only),
/// and 4:4:4 with RGB matrix coefficients is planar RGB, which is not answered (`known` turns false).
pub fn decoder_pix_fmt(
    codec: &crate::codec::CodecId,
    container: &ContainerVideo,
    extradata: &[u8],
    pix_fmt: Option<String>,
    known: &mut bool,
) -> Option<String> {
    let j = |name: &str| match name {
        "yuv420p" => Some("yuvj420p"),
        "yuv422p" => Some("yuvj422p"),
        "yuv444p" => Some("yuvj444p"),
        _ => None,
    };
    let current = pix_fmt.as_deref()?;
    match codec {
        crate::codec::CodecId::H264 => {
            let Some(sps) = crate::h264_sps::sps_of_avcc(extradata).ok().flatten() else {
                return pix_fmt;
            };
            let rgb = container.matrix == 0 || sps.vui.and_then(|v| v.colour).is_some_and(|c| c.2 == 0);
            if current == "yuv444p" && rgb {
                *known = false;
            }
            match j(current) {
                Some(full) if crate::video_signal::h264_decoder_full_range(container, &sps) => Some(full.to_owned()),
                _ => pix_fmt,
            }
        }
        crate::codec::CodecId::Hevc => {
            let full_range = crate::hevc_sps::sps_of_hvcc(extradata)
                .ok()
                .flatten()
                .and_then(|sps| sps.vui)
                .is_some_and(|v| v.common.video_signal_type_present && v.common.full_range);
            if current == "yuv420p" && full_range {
                Some("yuvj420p".to_owned())
            } else {
                pix_fmt
            }
        }
        _ => pix_fmt,
    }
}

/// Whether the H.264 decoder reports a full-range picture (`h264_slice.c:1118`: the VUI's range when it has a video signal
/// type, else the one the container handed over): 8-bit 4:2:0, 4:2:2 and 4:4:4 are then `yuvj420p`, `yuvj422p`, `yuvj444p`.
pub fn h264_decoder_full_range(container: &ContainerVideo, sps: &Sps) -> bool {
    match sps.vui {
        Some(vui) if vui.video_signal_type_present => vui.full_range,
        _ => container.color_range == 2,
    }
}

/// `av_color_primaries_name`; `None` for "unspecified" and for numbers FFmpeg has no name for.
fn primaries_name(value: u8) -> Option<&'static str> {
    Some(match value {
        1 => "bt709",
        4 => "bt470m",
        5 => "bt470bg",
        6 => "smpte170m",
        7 => "smpte240m",
        8 => "film",
        9 => "bt2020",
        10 => "smpte428",
        11 => "smpte431",
        12 => "smpte432",
        22 => "ebu3213",
        _ => return None,
    })
}

/// `av_color_transfer_name`.
fn transfer_name(value: u8) -> Option<&'static str> {
    Some(match value {
        1 => "bt709",
        4 => "bt470m",
        5 => "bt470bg",
        6 => "smpte170m",
        7 => "smpte240m",
        8 => "linear",
        9 => "log100",
        10 => "log316",
        11 => "iec61966-2-4",
        12 => "bt1361e",
        13 => "iec61966-2-1",
        14 => "bt2020-10",
        15 => "bt2020-12",
        16 => "smpte2084",
        17 => "smpte428",
        18 => "arib-std-b67",
        _ => return None,
    })
}

/// `av_color_space_name`.
fn space_name(value: u8) -> Option<&'static str> {
    Some(match value {
        0 => "gbr",
        1 => "bt709",
        4 => "fcc",
        5 => "bt470bg",
        6 => "smpte170m",
        7 => "smpte240m",
        8 => "ycgco",
        9 => "bt2020nc",
        10 => "bt2020c",
        11 => "smpte2085",
        12 => "chroma-derived-nc",
        13 => "chroma-derived-c",
        14 => "ictcp",
        15 => "ipt-c2",
        16 => "ycgco-re",
        17 => "ycgco-ro",
        _ => return None,
    })
}

/// Reduces `num:den` (the `av_reduce` of ffprobe with the limit `max`); `None` for a zero side.
fn reduced(num: u64, den: u64, max: u64) -> Option<Rational> {
    (num != 0 && den != 0).then(|| reduce(num, den, max))
}

/// Combines the container's values with the H.264 SPS for a picture of `width` x `height`.
pub fn h264(container: ContainerVideo, sps: Option<Sps>, width: u32, height: u32) -> VideoSignal {
    let Some(sps) = sps else {
        return VideoSignal::default();
    };
    if container.unsupported {
        return VideoSignal::default();
    }
    let mut decoder = (
        container.color_range,
        (container.primaries, container.transfer, container.matrix),
    );
    let mut codec_sar = None;
    let mut pic_struct = false;
    if let Some(vui) = sps.vui {
        if vui.video_signal_type_present {
            decoder.0 = if vui.full_range { 2 } else { 1 };
            if let Some(colour) = vui.colour {
                decoder.1 = colour;
            }
        }
        codec_sar = reduced(u64::from(vui.sar.0), u64::from(vui.sar.1), u64::from(i32::MAX as u32));
        pic_struct = vui.pic_struct_present;
    }
    let (range, (primaries, transfer, matrix)) = resolve(&container, decoder);
    let stream_sar = container
        .sample_aspect_ratio
        .and_then(|(n, d)| reduced(n, d, u64::from(i32::MAX as u32)));
    let sar = stream_sar.or(codec_sar);
    let dar = sar.and_then(|s| {
        reduced(
            u64::from(width).checked_mul(s.num)?,
            u64::from(height).checked_mul(s.den)?,
            1024 * 1024,
        )
    });
    // Frames only and no picture structure message: every picture has equal field order counts, which the parser reports
    // as progressive; otherwise the order depends on the slices and is not read.
    let progressive = container.progressive || (sps.frame_mbs_only && !pic_struct);
    VideoSignal {
        sample_aspect_ratio: sar,
        display_aspect_ratio: dar,
        field_order: progressive.then_some("progressive"),
        color_range: match range {
            1 => Some("tv"),
            2 => Some("pc"),
            _ => None,
        },
        color_space: space_name(matrix),
        color_transfer: transfer_name(transfer),
        color_primaries: primaries_name(primaries),
        known: progressive,
    }
}

/// The same for an HEVC stream: the decoder's `export_stream_params` exports the SPS's range, colours and sample
/// aspect ratio (an SPS without a colour description is "unspecified"; the range is limited unless the VUI says full),
/// but the container's colours and range win over them where it sets any ([`resolve`]). Field order is `progressive` when the VUI has no
/// field or frame/field information (a stream with either depends on the SEI messages, which are not read), and the
/// answer is not known for monochrome, a bit depth FFmpeg has no pixel format for, or RGB matrix coefficients (which turn
/// 4:4:4 into planar RGB).
pub fn hevc(container: ContainerVideo, sps: Option<HevcSps>, width: u32, height: u32) -> VideoSignal {
    let Some(sps) = sps else {
        return VideoSignal::default();
    };
    if container.unsupported {
        return VideoSignal::default();
    }
    let vui = sps.vui;
    let common = vui.map(|v| v.common);
    let full_range = common.is_some_and(|c| c.video_signal_type_present && c.full_range);
    let decoder_colour = common.and_then(|c| c.colour).unwrap_or((2, 2, 2));
    let (range, (primaries, transfer, matrix)) = resolve(&container, (if full_range { 2 } else { 1 }, decoder_colour));
    let codec_sar = common.and_then(|c| reduced(u64::from(c.sar.0), u64::from(c.sar.1), u64::from(i32::MAX as u32)));
    let stream_sar = container
        .sample_aspect_ratio
        .and_then(|(n, d)| reduced(n, d, u64::from(i32::MAX as u32)));
    let sar = stream_sar.or(codec_sar);
    let dar = sar.and_then(|s| {
        reduced(
            u64::from(width).checked_mul(s.num)?,
            u64::from(height).checked_mul(s.den)?,
            1024 * 1024,
        )
    });
    let structured = !container.progressive && vui.is_some_and(|v| v.field_seq || v.frame_field_info_present);
    let pix_fmt_exists = (1..=3).contains(&sps.chroma_format_idc) && matches!(sps.bit_depth, 8 | 10 | 12);
    let rgb = (matrix == 0 || decoder_colour.2 == 0) && sps.chroma_format_idc == 3;
    VideoSignal {
        sample_aspect_ratio: sar,
        display_aspect_ratio: dar,
        field_order: (!structured).then_some("progressive"),
        color_range: Some(if range == 2 { "pc" } else { "tv" }),
        color_space: space_name(matrix),
        color_transfer: transfer_name(transfer),
        color_primaries: primaries_name(primaries),
        known: !structured && pix_fmt_exists && !rgb,
    }
}

/// The same for an MJPEG stream. The decoder (`mjpegdec.c`) sets the colour space to `bt470bg` at start-up and the
/// range to full for the `yuvj*` formats, takes the sample aspect ratio from a JFIF APP0 densities, and calls every
/// picture progressive; the container's values win as for the other codecs ([`resolve`]). Not known: no frame header, a
/// gray picture (no sample measured), a frame whose size differs from the entry's (the decoder works out an interlaced
/// one from the heights, `ff_mjpeg_decode_sof`), or a chroma location the container states.
pub fn mjpeg(
    container: ContainerVideo,
    sof: Option<&crate::mjpeg_sof::MjpegSof>,
    width: u32,
    height: u32,
) -> VideoSignal {
    let Some(sof) = sof else {
        return VideoSignal::default();
    };
    if container.unsupported
        || container.chroma_location.is_some()
        || sof.pixel_format == "gray"
        || (u32::from(sof.width), u32::from(sof.height)) != (width, height)
    {
        return VideoSignal::default();
    }
    let range = match sof.color_range {
        crate::mjpeg_sof::ColorRange::Full => 2,
        crate::mjpeg_sof::ColorRange::Unspecified => 0,
    };
    let (range, (primaries, transfer, matrix)) = resolve(&container, (range, (2, 2, 5)));
    let codec_sar = sof
        .jfif_aspect
        .and_then(|(n, d)| reduced(u64::from(n), u64::from(d), u64::from(i32::MAX.unsigned_abs())));
    signal_of_codec_without_fields(
        container,
        codec_sar,
        width,
        height,
        Some("progressive"),
        (range, (primaries, transfer, matrix)),
    )
}

/// The same for an MPEG-4 Part 2 stream: the decoder exports the sample aspect ratio of the VOL, no range, no
/// colours and no field order (the container's `fiel` box can state a progressive one).
pub fn mpeg4(
    container: ContainerVideo,
    vol: Option<&crate::mpeg4_vol::VolHeader>,
    width: u32,
    height: u32,
) -> VideoSignal {
    let Some(vol) = vol else {
        return VideoSignal::default();
    };
    if container.unsupported || container.chroma_location.is_some() {
        return VideoSignal::default();
    }
    let codec_sar = vol.pixel_aspect_ratio.and_then(|r| {
        reduced(
            u64::from(r.numerator),
            u64::from(r.denominator),
            u64::from(i32::MAX.unsigned_abs()),
        )
    });
    signal_of_codec_without_fields(
        container,
        codec_sar,
        width,
        height,
        container.progressive.then_some("progressive"),
        resolve(&container, (0, (2, 2, 2))),
    )
}

/// The shared tail of [`mjpeg`] and [`mpeg4`]: the container's sample aspect ratio wins over the codec's.
fn signal_of_codec_without_fields(
    container: ContainerVideo,
    codec_sar: Option<Rational>,
    width: u32,
    height: u32,
    field_order: Option<&'static str>,
    colour: (u8, (u8, u8, u8)),
) -> VideoSignal {
    let (range, (primaries, transfer, matrix)) = colour;
    let stream_sar = container
        .sample_aspect_ratio
        .and_then(|(n, d)| reduced(n, d, u64::from(i32::MAX.unsigned_abs())));
    let sar = stream_sar.or(codec_sar);
    let dar = sar.and_then(|s| {
        reduced(
            u64::from(width).checked_mul(s.num)?,
            u64::from(height).checked_mul(s.den)?,
            1024 * 1024,
        )
    });
    VideoSignal {
        sample_aspect_ratio: sar,
        display_aspect_ratio: dar,
        field_order,
        color_range: match range {
            1 => Some("tv"),
            2 => Some("pc"),
            _ => None,
        },
        color_space: space_name(matrix),
        color_transfer: transfer_name(transfer),
        color_primaries: primaries_name(primaries),
        known: true,
    }
}

/// What ffprobe prints for the aspect ratio, field order and colour of an AV1 stream. The colours and the range come
/// from the sequence header in `av1C` (FFmpeg's AV1 parser sets them from it); without one, or with a `colr` box that
/// disagrees with it, a monochrome or RGB stream, a stated chroma sample position or a colour FFmpeg has no name for, the answer is not known.
pub fn av1(
    container: ContainerVideo,
    sequence: Option<crate::av1_config::Av1SequenceHeader>,
    width: u32,
    height: u32,
) -> VideoSignal {
    let Some(seq) = sequence else {
        return VideoSignal::default();
    };
    let named = |value: u8, name: fn(u8) -> Option<&'static str>| value == 2 || name(value).is_some();
    if container.unsupported
        || seq.monochrome
        || seq.matrix_coefficients == 0
        || seq.chroma_sample_position != 0
        || !named(seq.color_primaries, primaries_name)
        || !named(seq.transfer_characteristics, transfer_name)
        || !named(seq.matrix_coefficients, space_name)
    {
        return VideoSignal::default();
    }
    let colr_present =
        container.color_range != 0 || (container.primaries, container.transfer, container.matrix) != (2, 2, 2);
    let colr_agrees = (container.primaries, container.transfer, container.matrix)
        == (
            seq.color_primaries,
            seq.transfer_characteristics,
            seq.matrix_coefficients,
        )
        && (container.color_range == 0 || (container.color_range == 2) == (seq.color_range == 1));
    if colr_present && !colr_agrees {
        return VideoSignal::default();
    }
    let stream_sar = container
        .sample_aspect_ratio
        .and_then(|(n, d)| reduced(n, d, u64::from(i32::MAX.unsigned_abs())));
    let dar = stream_sar.and_then(|s| {
        reduced(
            u64::from(width).checked_mul(s.num)?,
            u64::from(height).checked_mul(s.den)?,
            1024 * 1024,
        )
    });
    VideoSignal {
        sample_aspect_ratio: stream_sar,
        display_aspect_ratio: dar,
        field_order: Some("progressive"),
        color_range: Some(if seq.color_range == 1 { "pc" } else { "tv" }),
        color_space: space_name(seq.matrix_coefficients),
        color_transfer: transfer_name(seq.transfer_characteristics),
        color_primaries: primaries_name(seq.color_primaries),
        known: true,
    }
}

/// What ffprobe prints for the aspect ratio, field order and colour of a VP9 stream: FFmpeg's decoder sets the colour
/// space and range from the first key frame's header and nothing else (no primaries, no transfer). The answer is known
/// only when that header agrees with `vpcC` (profile, bit depth, subsampling) and the track size, names a YUV colour
/// space, and no `colr` box adds colours (not measured).
pub fn vp9(
    container: ContainerVideo,
    record: Option<crate::vpcc::Vpcc>,
    frame: Option<crate::vp9_header::Vp9KeyFrame>,
    width: u32,
    height: u32,
) -> VideoSignal {
    let (Some(record), Some(frame)) = (record, frame) else {
        return VideoSignal::default();
    };
    let colr_present =
        container.color_range != 0 || (container.primaries, container.transfer, container.matrix) != (2, 2, 2);
    // vpcC chroma_subsampling: 0 and 1 are 4:2:0 (sited differently), 2 is 4:2:2, 3 is 4:4:4.
    let subsampling = match record.chroma_subsampling {
        0 | 1 => (true, true),
        2 => (true, false),
        3 => (false, false),
        _ => return VideoSignal::default(),
    };
    if container.unsupported
        || colr_present
        || matches!(frame.color_space, 0 | 3)
        || (frame.profile, frame.bit_depth) != (record.profile, record.bit_depth)
        || (frame.subsampling_x, frame.subsampling_y) != subsampling
        || (frame.width, frame.height) != (width, height)
    {
        return VideoSignal::default();
    }
    let stream_sar = container
        .sample_aspect_ratio
        .and_then(|(n, d)| reduced(n, d, u64::from(i32::MAX.unsigned_abs())));
    let dar = stream_sar.and_then(|s| {
        reduced(
            u64::from(width).checked_mul(s.num)?,
            u64::from(height).checked_mul(s.den)?,
            1024 * 1024,
        )
    });
    VideoSignal {
        sample_aspect_ratio: stream_sar,
        display_aspect_ratio: dar,
        field_order: Some("progressive"),
        color_range: Some(if frame.full_range { "pc" } else { "tv" }),
        color_space: space_name(frame.color_space),
        color_transfer: None,
        color_primaries: None,
        known: true,
    }
}

/// The numbers `colr` stores for the names ffprobe prints (the inverse of the name tables above); `None` when a name is
/// missing or unknown.
pub fn colour_numbers(primaries: Option<&str>, transfer: Option<&str>, space: Option<&str>) -> Option<(u16, u16, u16)> {
    let find = |name: Option<&str>, table: fn(u8) -> Option<&'static str>| {
        let name = name?;
        (0u8..=255).find(|&n| table(n) == Some(name)).map(u16::from)
    };
    Some((
        find(primaries, primaries_name)?,
        find(transfer, transfer_name)?,
        find(space, space_name)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::CodecId;

    /// codecs other than H.264 and HEVC, and a stream without a pixel format, pass through unchanged.
    #[test]
    fn decoder_pix_fmt_leaves_other_codecs_and_missing_formats_alone() {
        let mut known = true;
        let container = ContainerVideo {
            color_range: 2,
            ..ContainerVideo::default()
        };
        assert_eq!(
            decoder_pix_fmt(&CodecId::Av1, &container, &[], Some("yuv420p".to_owned()), &mut known).as_deref(),
            Some("yuv420p")
        );
        assert_eq!(decoder_pix_fmt(&CodecId::H264, &container, &[], None, &mut known), None);
        assert!(known);
    }

    /// without a readable SPS the H.264 pixel format is not changed (the signal is unknown anyway).
    #[test]
    fn decoder_pix_fmt_without_sps_keeps_the_record_format() {
        let mut known = true;
        assert_eq!(
            decoder_pix_fmt(
                &CodecId::H264,
                &ContainerVideo::default(),
                &[],
                Some("yuv420p".to_owned()),
                &mut known
            )
            .as_deref(),
            Some("yuv420p")
        );
    }
}
